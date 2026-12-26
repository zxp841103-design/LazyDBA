// SQL 导出：单表 / 全库 → .sql 脚本（结构 DDL + 数据 INSERT）
// 结构尽量用数据库原生 DDL（MySQL SHOW CREATE TABLE / SQLite sqlite_master），
// PostgreSQL 无原生导出，用 pg_catalog 重建（含主键/唯一约束、索引、identity）。
use crate::db_connect::PoolManager;
use crate::model::{ConnectionConfig, DbKind};
use crate::schema::schema_tables_internal;
use crate::sync::{
  base_table_name, fetch_rows_page, generate_insert_sql, load_fk_edges, mysql_table_ident,
  mysql_table_ref_for_read, open_handle_pooled, open_sqlite, quote_ident, sort_tables_by_fk_order,
  table_ident_for_write, SyncHandle,
};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::State;

pub(crate) fn export_stage(cfg: &ConnectionConfig, dest: &Path) -> Result<tempfile::NamedTempFile, String> {
  let directory = dest.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
  if cfg.kind == DbKind::Sqlite && cfg.database != ":memory:" {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI;
    let conn = rusqlite::Connection::open_with_flags(&cfg.database, flags)
      .or_else(|error| if cfg.database.starts_with("file:") { rusqlite::Connection::open(&cfg.database) } else { Err(error) })
      .map_err(|error| error.to_string())?;
    if let Some(database) = conn.path().filter(|path| !path.is_empty()) {
      let absolute_dest = directory.canonicalize().map_err(|error| error.to_string())?
        .join(dest.file_name().ok_or("请选择导出文件")?);
      let canonical_db = Path::new(database)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(database));
      let db_str = canonical_db.to_string_lossy();
      for suffix in ["", "-wal", "-shm", "-journal"] {
        let protected = PathBuf::from(format!("{db_str}{suffix}"));
        if protected == absolute_dest || (dest.exists() && protected.exists() && same_file::is_same_file(&protected, dest).map_err(|error| error.to_string())?) {
          return Err("导出目标与当前 SQLite 数据库或日志文件相同，请选择其他文件".into());
        }
      }
    }
  }
  tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())
}

pub(crate) fn finish_export(file: tempfile::NamedTempFile, dest: &Path) -> Result<(), String> {
  file.as_file().sync_all().map_err(|error| format!("写入导出文件失败: {error}"))?;
  file.persist(dest).map_err(|error| format!("保存导出文件失败: {error}"))?;
  Ok(())
}

#[cfg(test)]
mod safety_tests {
  use super::*;

  #[test]
  fn abandoned_export_preserves_destination_and_database_alias_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("source.db");
    rusqlite::Connection::open(&database).unwrap().execute("CREATE TABLE items(id INTEGER)", []).unwrap();
    let cfg = ConnectionConfig { kind: DbKind::Sqlite, database: database.to_str().unwrap().to_owned(), ..Default::default() };
    let alias = dir.path().join("alias.csv");
    std::fs::hard_link(&database, &alias).unwrap();
    assert!(export_stage(&cfg, &alias).is_err());
    assert!(export_stage(&cfg, &dir.path().join("source.db-wal")).is_err());
    let dest = dir.path().join("dump.sql");
    std::fs::write(&dest, b"previous").unwrap();
    let mut staged = export_stage(&cfg, &dest).unwrap();
    staged.write_all(b"partial").unwrap();
    drop(staged);
    assert_eq!(std::fs::read(&dest).unwrap(), b"previous");
    let mut staged = export_stage(&cfg, &dest).unwrap();
    staged.write_all(b"complete").unwrap();
    finish_export(staged, &dest).unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), b"complete");
  }
}

fn default_true() -> bool {
  true
}

/// 导出内容选项
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlExportOptions {
  /// 包含表结构（CREATE TABLE / 索引）
  #[serde(default = "default_true")]
  pub include_structure: bool,
  /// 包含数据（INSERT，每表最多 10 万行）
  #[serde(default = "default_true")]
  pub include_data: bool,
  /// 建表语句前加 DROP TABLE IF EXISTS
  #[serde(default)]
  pub include_drop: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlExportResult {
  /// 成功导出的表数
  pub tables: usize,
  /// 导出的数据行总数
  pub rows: usize,
}

/// 按连接和表名直接获取完整建表 / 视图 DDL（用于工作台「DDL」面板）
#[tauri::command]
pub async fn db_table_ddl(
  pools: State<'_, PoolManager>,
  store: State<'_, crate::store::StoreState>,
  cfg: ConnectionConfig,
  table: String,
) -> Result<String, String> {
  let cfg = store.resolve_secrets(cfg);
  match cfg.kind {
    DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
      let pool = pools.get_mysql_pool(&cfg).await?;
      let (database, table_name) = mysql_table_ref_for_read(&cfg, &table, &pool).await?;
      let ident = mysql_table_ident(&database, &table_name);
      let row = sqlx::query(&format!("SHOW CREATE TABLE {ident}"))
        .fetch_one(&pool)
        .await
        .map_err(|e| format!("读取建表语句失败: {e}"))?;
      let ddl: String = row
        .try_get(1)
        .map_err(|e| format!("解析 SHOW CREATE TABLE 失败: {e}"))?;
      Ok(format!("{};", ddl.trim().trim_end_matches(';')))
    }
    DbKind::Postgres => {
      let pool = pools.get_postgres_pool(&cfg).await?;
      let name = base_table_name(&table);
      let view_def: Option<(String, String)> = sqlx::query_as(
        "SELECT schemaname::text, definition::text FROM pg_views \
         WHERE viewname = $1 AND schemaname NOT IN ('pg_catalog', 'information_schema') \
         ORDER BY (schemaname = 'public') DESC LIMIT 1",
      )
      .bind(name)
      .fetch_optional(&pool)
      .await
      .unwrap_or(None);
      if let Some((schema, def)) = view_def {
        let q_schema = quote_ident(DbKind::Postgres, &schema);
        let q_name = quote_ident(DbKind::Postgres, name);
        return Ok(format!(
          "CREATE OR REPLACE VIEW {q_schema}.{q_name} AS\n{};",
          def.trim().trim_end_matches(';')
        ));
      }
      pg_table_ddl(&pool, &table).await
    }
    DbKind::Sqlite => {
      let cfg_cloned = cfg.clone();
      let table_cloned = table.clone();
      tokio::task::spawn_blocking(move || sqlite_table_ddl(&cfg_cloned, &table_cloned))
        .await
        .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    DbKind::Mssql => crate::drivers_ext::mssql_table_ddl(&cfg, &table).await,
    DbKind::MongoDb => crate::drivers_ext::mongodb_table_ddl(&cfg, &table).await,
    DbKind::ClickHouse => crate::drivers_ext::clickhouse_table_ddl(&cfg, &table).await,
    DbKind::DuckDb => crate::drivers_ext::duckdb_table_ddl(&cfg, &table).await,
    DbKind::Redis => Err("Redis 不支持 DDL 查看".into()),
  }
}

/// 导出 SQL 脚本到本地文件；table 为 None 时执行全库全量导出（按外键拓扑顺序导出全部表结构+数据+视图+外键约束）
#[tauri::command]
pub async fn db_export_sql(
  pools: State<'_, PoolManager>,
  store: State<'_, crate::store::StoreState>,
  cfg: ConnectionConfig,
  table: Option<String>,
  opts: SqlExportOptions,
  dest_path: String,
) -> Result<SqlExportResult, String> {
  let cfg = store.resolve_secrets(cfg);
  if !(cfg.kind.is_mysql_compatible() || matches!(cfg.kind, DbKind::Postgres | DbKind::Sqlite)) {
    return Err(format!("{} 暂不支持全量 SQL 脚本导出，可使用 CSV 导出或原生备份工具", cfg.kind.display_name()));
  }
  if !opts.include_structure && !opts.include_data {
    return Err("请至少选择一项导出内容（结构 / 数据）".into());
  }

  let is_full_db = table.is_none();
  let (raw_tables, views): (Vec<String>, Vec<String>) = match table {
    Some(t) => (vec![t], vec![]),
    None => {
      let all = schema_tables_internal(&cfg, Some(&pools)).await?;
      let mut base = Vec::new();
      let mut vs = Vec::new();
      for t in all {
        if t.table_type.to_ascii_uppercase().contains("VIEW") {
          vs.push(t.name);
        } else {
          base.push(t.name);
        }
      }
      (base, vs)
    }
  };
  if raw_tables.is_empty() && views.is_empty() {
    return Err("没有可导出的表或视图".into());
  }

  let handle = open_handle_pooled(&pools, &cfg).await?;
  let tables = if is_full_db && raw_tables.len() > 1 {
    let fk_edges = load_fk_edges(&cfg, &handle, &raw_tables).await;
    sort_tables_by_fk_order(&raw_tables, &fk_edges)
  } else {
    raw_tables
  };

  let dest = Path::new(&dest_path);
  let mut file = export_stage(&cfg, dest)?;
  let mut writer = std::io::BufWriter::new(file.as_file_mut());
  writeln!(writer, "-- LazyDBA (懒人DBA) SQL 全量导出").map_err(|error| error.to_string())?;
  writeln!(writer, "-- 数据库: {}", cfg.database.trim()).map_err(|error| error.to_string())?;
  writeln!(writer, "-- 时间: {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S")).map_err(|error| error.to_string())?;
  writeln!(writer, "-- 包含: {}{}",
    if opts.include_structure { "结构" } else { "" },
    if opts.include_data { if opts.include_structure { " + 数据" } else { "数据" } } else { "" }
  ).map_err(|error| error.to_string())?;

  if is_full_db {
    match cfg.kind {
      DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
        writeln!(writer, "\nSET NAMES utf8mb4;\nSET FOREIGN_KEY_CHECKS = 0;").map_err(|e| e.to_string())?;
      }
      DbKind::Sqlite => {
        writeln!(writer, "\nPRAGMA foreign_keys = OFF;\nBEGIN TRANSACTION;").map_err(|e| e.to_string())?;
      }
      DbKind::Postgres => {
        writeln!(writer, "\nBEGIN;").map_err(|e| e.to_string())?;
      }
      _ => {}
    }
    if opts.include_drop {
      if opts.include_structure {
        for v in views.iter().rev() {
          writeln!(writer, "DROP VIEW IF EXISTS {};", table_ident_for_write(&cfg, v)?).map_err(|e| e.to_string())?;
        }
      }
      for t in tables.iter().rev() {
        writeln!(writer, "DROP TABLE IF EXISTS {};", table_ident_for_write(&cfg, t)?).map_err(|e| e.to_string())?;
      }
    }
  }

  let mut total_rows = 0;
  let mut deferred_pg_fks: Vec<String> = Vec::new();
  for tbl in &tables {
    let per_table_opts = SqlExportOptions {
      include_drop: !is_full_db && opts.include_drop,
      ..opts.clone()
    };
    let (rows_cnt, fks) = export_one_table(&cfg, &handle, tbl, &per_table_opts, is_full_db, &mut writer)
      .await
      .map_err(|error| format!("表 {tbl} 导出失败: {error}"))?;
    total_rows += rows_cnt;
    deferred_pg_fks.extend(fks);
  }

  // 全库 PostgreSQL 导出：所有表与数据落盘后统一追加外键约束
  if is_full_db && opts.include_structure && !deferred_pg_fks.is_empty() {
    writeln!(writer, "\n-- ───────────────────────────────────────────").map_err(|e| e.to_string())?;
    writeln!(writer, "-- 外键约束（全库数据导入完成后统一挂载）").map_err(|e| e.to_string())?;
    writeln!(writer, "-- ───────────────────────────────────────────").map_err(|e| e.to_string())?;
    for fk_sql in &deferred_pg_fks {
      writeln!(writer, "{fk_sql}").map_err(|e| e.to_string())?;
    }
  }

  // 全库结构导出：补充导出所有视图定义
  if is_full_db && opts.include_structure && !views.is_empty() {
    writeln!(writer, "\n-- ───────────────────────────────────────────").map_err(|e| e.to_string())?;
    writeln!(writer, "-- 视图（{} 个）", views.len()).map_err(|e| e.to_string())?;
    writeln!(writer, "-- ───────────────────────────────────────────").map_err(|e| e.to_string())?;
    for v in &views {
      if let Ok(vddl) = view_ddl(&cfg, &handle, v).await {
        writeln!(writer, "\n{vddl}").map_err(|e| e.to_string())?;
      }
    }
  }

  if is_full_db {
    match cfg.kind {
      DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
        writeln!(writer, "\nSET FOREIGN_KEY_CHECKS = 1;").map_err(|e| e.to_string())?;
      }
      DbKind::Sqlite => {
        writeln!(writer, "\nCOMMIT;\nPRAGMA foreign_keys = ON;").map_err(|e| e.to_string())?;
      }
      DbKind::Postgres => {
        writeln!(writer, "\nCOMMIT;").map_err(|e| e.to_string())?;
      }
      _ => {}
    }
  }

  writer.flush().map_err(|error| error.to_string())?;
  drop(writer);
  finish_export(file, dest)?;
  Ok(SqlExportResult { tables: tables.len(), rows: total_rows })
}

const EXPORT_PAGE_SIZE: i64 = 2000;

/// 导出单表：DROP（可选）→ DDL（可选）→ 分页流式 INSERT（可选，无 10 万行截断）；返回 (行数, 延迟外键 SQL)
async fn export_one_table<W: Write>(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
  opts: &SqlExportOptions,
  defer_pg_fks: bool,
  w: &mut W,
) -> Result<(usize, Vec<String>), String> {
  writeln!(w, "\n-- ───────────────────────────────────────────").map_err(|error| error.to_string())?;
  writeln!(w, "-- 表: {}", table.replace(['\n', '\r'], " ")).map_err(|error| error.to_string())?;
  writeln!(w, "-- ───────────────────────────────────────────").map_err(|error| error.to_string())?;

  if opts.include_drop {
    writeln!(
      w,
      "DROP TABLE IF EXISTS {};",
      table_ident_for_write(cfg, table)?
    )
    .map_err(|error| error.to_string())?;
  }

  let mut deferred_fks = Vec::new();
  if opts.include_structure {
    if defer_pg_fks && cfg.kind == DbKind::Postgres {
      if let SyncHandle::Postgres { pool, .. } = handle {
        let (ddl, fks) = pg_table_ddl_split_fks(pool, table).await?;
        writeln!(w, "{ddl}").map_err(|error| error.to_string())?;
        deferred_fks = fks;
      }
    } else {
      let ddl = table_ddl(cfg, handle, table).await?;
      writeln!(w, "{ddl}").map_err(|error| error.to_string())?;
    }
  }

  let mut rows_exported = 0usize;
  if opts.include_data {
    let mut offset: i64 = 0;
    loop {
      let page = fetch_rows_page(cfg, handle, table, EXPORT_PAGE_SIZE, offset).await?;
      if page.is_empty() {
        break;
      }
      let page_len = page.len();
      let sqls = generate_insert_sql(cfg, table, &page, &[])?;
      for s in &sqls {
        writeln!(w, "{s}").map_err(|error| error.to_string())?;
      }
      rows_exported += page_len;
      if (page_len as i64) < EXPORT_PAGE_SIZE {
        break;
      }
      offset += EXPORT_PAGE_SIZE;
    }
  }
  Ok((rows_exported, deferred_fks))
}

async fn view_ddl(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  view: &str,
) -> Result<String, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, view_name) = mysql_table_ref_for_read(cfg, view, pool).await?;
      let ident = mysql_table_ident(&database, &view_name);
      let row = sqlx::query(&format!("SHOW CREATE VIEW {ident}"))
        .fetch_one(pool)
        .await
        .map_err(|e| format!("读取视图定义失败: {e}"))?;
      let ddl: String = row.try_get(1).map_err(|e| format!("解析视图失败: {e}"))?;
      Ok(format!("{};", ddl.trim().trim_end_matches(';')))
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let name = base_table_name(view);
      let (schema, def): (String, String) = sqlx::query_as(
        "SELECT schemaname::text, definition::text FROM pg_views \
         WHERE viewname = $1 AND schemaname NOT IN ('pg_catalog', 'information_schema') \
         ORDER BY (schemaname = 'public') DESC LIMIT 1",
      )
      .bind(name)
      .fetch_one(pool)
      .await
      .map_err(|e| format!("读取视图定义失败: {e}"))?;
      Ok(format!(
        "CREATE OR REPLACE VIEW {}.{} AS\n{};",
        quote_ident(DbKind::Postgres, &schema),
        quote_ident(DbKind::Postgres, name),
        def.trim().trim_end_matches(';')
      ))
    }
    (DbKind::Sqlite, _) => {
      let cfg = cfg.clone();
      let view = view.to_string();
      tokio::task::spawn_blocking(move || sqlite_table_ddl(&cfg, &view))
        .await
        .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("不支持视图导出".into()),
  }
}

/// 按方言获取建表 DDL（完整语句，以分号结尾）
async fn table_ddl(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
) -> Result<String, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, table_name) = mysql_table_ref_for_read(cfg, table, pool).await?;
      let ident = mysql_table_ident(&database, &table_name);
      let row = sqlx::query(&format!("SHOW CREATE TABLE {ident}"))
        .fetch_one(pool)
        .await
        .map_err(|e| format!("读取建表语句失败: {e}"))?;
      let ddl: String = row
        .try_get(1)
        .map_err(|e| format!("解析 SHOW CREATE TABLE 失败: {e}"))?;
      Ok(format!("{};", ddl.trim().trim_end_matches(';')))
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => pg_table_ddl(pool, table).await,
    (DbKind::Sqlite, _) => {
      let cfg = cfg.clone();
      let table = table.to_string();
      tokio::task::spawn_blocking(move || sqlite_table_ddl(&cfg, &table))
        .await
        .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("连接类型与句柄不匹配，无法导出结构".into()),
  }
}

/// PostgreSQL：用 pg_catalog 重建 CREATE TABLE（列 + 主键/唯一约束 + 索引 + identity）
async fn pg_table_ddl(pool: &sqlx::PgPool, table: &str) -> Result<String, String> {
  let (mut ddl, fks) = pg_table_ddl_split_fks(pool, table).await?;
  for fk in &fks {
    ddl.push_str(&format!("\n-- 外键约束（如有需要请手动启用）: {fk}"));
  }
  Ok(ddl)
}

async fn pg_table_ddl_split_fks(pool: &sqlx::PgPool, table: &str) -> Result<(String, Vec<String>), String> {
  let name = base_table_name(table);
  let schema: String = sqlx::query_scalar(
    "SELECT table_schema::text FROM information_schema.tables \
     WHERE table_name = $1 AND table_schema NOT IN ('pg_catalog', 'information_schema') \
     ORDER BY (table_schema = 'public') DESC LIMIT 1",
  )
  .bind(name)
  .fetch_optional(pool)
  .await
  .map_err(|e| format!("查询表 schema 失败: {e}"))?
  .ok_or_else(|| format!("表「{name}」不存在"))?;

  let regclass = format!(
    "\"{}\".\"{}\"",
    schema.replace('"', "\"\""),
    name.replace('"', "\"\"")
  );

  // 列：名称 / 完整类型 / 非空 / 默认值 / identity
  // 注意：pg_attribute.attidentity 为 PostgreSQL 内部 `"char"` (1 字节) 类型，必须显式转 ::text 供 sqlx 解码为 String
  let cols: Vec<(String, String, bool, Option<String>, String)> = sqlx::query_as(
    "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
            pg_get_expr(d.adbin, d.adrelid), COALESCE(a.attidentity::text, '') \
     FROM pg_attribute a \
     LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
     WHERE a.attrelid = $1::regclass AND a.attnum > 0 AND NOT a.attisdropped \
     ORDER BY a.attnum",
  )
  .bind(&regclass)
  .fetch_all(pool)
  .await
  .map_err(|e| format!("读取列定义失败: {e}"))?;

  // 主键 / 唯一约束内嵌进 CREATE TABLE
  let constraints: Vec<(String,)> = sqlx::query_as(
    "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
     WHERE conrelid = $1::regclass AND contype IN ('p', 'u') \
     ORDER BY contype DESC, conname",
  )
  .bind(&regclass)
  .fetch_all(pool)
  .await
  .unwrap_or_default();

  // 外键：包含约束名，供全库导出时放在末尾统一挂载
  let fks: Vec<(String, String)> = sqlx::query_as(
    "SELECT conname::text, pg_get_constraintdef(oid) FROM pg_constraint \
     WHERE conrelid = $1::regclass AND contype = 'f' ORDER BY conname",
  )
  .bind(&regclass)
  .fetch_all(pool)
  .await
  .unwrap_or_default();

  let mut lines: Vec<String> = cols
    .iter()
    .map(|(cname, ctype, notnull, default, identity)| {
      let mut s = format!("  {} {}", quote_ident(DbKind::Postgres, cname), ctype);
      if identity == "a" {
        s.push_str(" GENERATED ALWAYS AS IDENTITY");
      } else if identity == "d" {
        s.push_str(" GENERATED BY DEFAULT AS IDENTITY");
      } else if let Some(d) = default {
        s.push_str(&format!(" DEFAULT {d}"));
      }
      if *notnull {
        s.push_str(" NOT NULL");
      }
      s
    })
    .collect();
  for (def,) in &constraints {
    lines.push(format!("  {def}"));
  }
  if lines.is_empty() {
    return Err(format!("表「{name}」没有列定义"));
  }

  let mut ddl = format!("CREATE TABLE {regclass} (\n{}\n);", lines.join(",\n"));
  let fk_sqls: Vec<String> = fks
    .into_iter()
    .map(|(conname, fk)| {
      format!(
        "ALTER TABLE {regclass} ADD CONSTRAINT {} {fk};",
        quote_ident(DbKind::Postgres, &conname)
      )
    })
    .collect();

  // 索引：跳过约束背后的同名索引
  let constraint_names: Vec<(String,)> =
    sqlx::query_as("SELECT conname::text FROM pg_constraint WHERE conrelid = $1::regclass")
      .bind(&regclass)
      .fetch_all(pool)
      .await
      .unwrap_or_default();
  let skip: HashSet<String> = constraint_names.into_iter().map(|(n,)| n).collect();
  let indexes: Vec<(String, String)> = sqlx::query_as(
    "SELECT indexname::text, indexdef::text FROM pg_indexes \
     WHERE schemaname = $1 AND tablename = $2 ORDER BY indexname",
  )
  .bind(&schema)
  .bind(name)
  .fetch_all(pool)
  .await
  .unwrap_or_default();
  for (iname, idef) in indexes {
    if skip.contains(&iname) {
      continue;
    }
    ddl.push_str(&format!("\n{idef};"));
  }
  Ok((ddl, fk_sqls))
}

/// SQLite：sqlite_master 原始建表 / 视图语句 + 显式索引
fn sqlite_table_ddl(cfg: &ConnectionConfig, table: &str) -> Result<String, String> {
  let conn = open_sqlite(cfg)?;
  let name = base_table_name(table);
  let ddl: String = conn
    .query_row(
      "SELECT sql FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?1",
      [name],
      |r| r.get::<_, String>(0),
    )
    .map_err(|e| format!("读取建表语句失败: {e}"))?;
  let mut out = format!("{};", ddl.trim().trim_end_matches(';'));

  let mut stmt = conn
    .prepare(
      "SELECT sql FROM sqlite_master WHERE type = 'index' AND tbl_name = ?1 AND sql IS NOT NULL ORDER BY name",
    )
    .map_err(|e| format!("查询索引失败: {e}"))?;
  let indexes: Vec<String> = stmt
    .query_map([name], |r| r.get::<_, String>(0))
    .map_err(|e| format!("读取索引失败: {e}"))?
    .filter_map(|r| r.ok())
    .collect();
  drop(stmt);
  for idx in indexes {
    out.push('\n');
    out.push_str(idx.trim().trim_end_matches(';'));
    out.push(';');
  }
  Ok(out)
}

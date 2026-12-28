// M5: 跨数据库表结构 + 数据同步
// 支持 MySQL / PostgreSQL / SQLite 互相迁移；配置仅引用已保存连接 id，密码不落盘到同步配置。
use crate::model::{ConnectionConfig, DbKind, SyncConfig};
use crate::db_connect::{open_mysql_pool, open_postgres_pool, PoolManager};
use crate::ssh::SshTunnel;
use crate::store::StoreState;
use rusqlite::types::ValueRef;
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use sqlx::{Column, Row, TypeInfo};
use sqlx::ValueRef as SqlxValueRef;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Semaphore;

static SYNC_RUNNING: AtomicBool = AtomicBool::new(false);
static SYNC_CANCELLED: AtomicBool = AtomicBool::new(false);

struct SyncRunGuard;

impl SyncRunGuard {
  fn acquire() -> Result<Self, String> {
    SYNC_RUNNING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
      .map(|_| {
        SYNC_CANCELLED.store(false, Ordering::Release);
        Self
      })
      .map_err(|_| "已有同步任务正在执行，请等待完成后重试".to_string())
  }
}

impl Drop for SyncRunGuard {
  fn drop(&mut self) {
    SYNC_CANCELLED.store(false, Ordering::Release);
    SYNC_RUNNING.store(false, Ordering::Release);
  }
}

/// 请求取消正在执行的同步任务（当前表事务提交后停止后续表）
#[tauri::command]
pub fn sync_cancel() -> bool {
  if SYNC_RUNNING.load(Ordering::Acquire) {
    SYNC_CANCELLED.store(true, Ordering::Release);
    true
  } else {
    false
  }
}

/// 单次同步单表内存直比模式行数阈值；超过后有主键的表自动切入 Keyset 主键游标流式同步
pub(crate) const MAX_SYNC_ROWS: i64 = 100_000;
/// 分批插入的行数
const INSERT_CHUNK_SIZE: usize = 200;
/// 流式同步默认单页游标读取行数
const STREAM_DEFAULT_PAGE_ROWS: usize = 1_000;
/// 流式同步动态缩容下限（超宽表时保证每页至少推进一定行数）
const STREAM_MIN_PAGE_ROWS: usize = 50;
/// 流式同步字节级内存预算（8 MiB）：用于自适应调整页大小与 DML 批次刷盘阈值
const STREAM_MEMORY_BUDGET_BYTES: usize = 8 * 1024 * 1024;
/// 流式同步预览保留的示例 DML 语句条数上限（避免前端渲染超大 DOM 卡顿/OOM）
const STREAM_PREVIEW_SAMPLE_SQL: usize = 120;
/// 主键批量反查单次最大 Key 数
const PK_LOOKUP_CHUNK_SIZE: usize = 250;
/// 预览 / 预检并发规划表数上限（复用连接池，避免压垮目标库）
const SYNC_PLAN_CONCURRENCY: usize = 6;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncTableResult {
  pub table: String,
  pub ok: bool,
  pub message: String,
  pub rows_synced: usize,
  pub duration_ms: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
  pub total_tables: usize,
  pub success_tables: usize,
  pub failed_tables: usize,
  pub not_run_tables: usize,
  /// 无变化直接跳过的表数（计入 success_tables）
  pub skipped_tables: usize,
  #[serde(default)]
  pub cancelled: bool,
  pub results: Vec<SyncTableResult>,
  pub started_at: String,
  pub duration_ms: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncHistoryEntry {
  pub id: String,
  pub config_id: String,
  pub config_name: String,
  pub source_name: String,
  pub target_name: String,
  pub tables: Vec<String>,
  pub report: SyncReport,
}

/// 同步连接句柄：仅持有可 Send 的资源；SQLite 每次操作临时打开文件
pub(crate) enum SyncHandle {
  MySql {
    pool: sqlx::MySqlPool,
    _tunnel: Option<SshTunnel>,
  },
  Postgres {
    pool: sqlx::PgPool,
    _tunnel: Option<SshTunnel>,
  },
  Sqlite,
}

#[derive(Debug, Clone, Serialize)]
struct SyncColumn {
  name: String,
  data_type: String,
  nullable: bool,
  is_pk: bool,
  default_value: Option<String>,
  extra: String,
}

// ──────────────────────────────────────────────────────────────────────────────
// 连接
// ──────────────────────────────────────────────────────────────────────────────

impl SyncHandle {
  /// 克隆底层连接池引用（供并发任务共享；SSH 隧道生命周期由外层 SyncHandle 或 PoolManager 保持）
  fn clone_pool_handle(&self) -> Self {
    match self {
      SyncHandle::MySql { pool, .. } => SyncHandle::MySql {
        pool: pool.clone(),
        _tunnel: None,
      },
      SyncHandle::Postgres { pool, .. } => SyncHandle::Postgres {
        pool: pool.clone(),
        _tunnel: None,
      },
      SyncHandle::Sqlite => SyncHandle::Sqlite,
    }
  }
}

pub(crate) async fn open_handle(cfg: &ConnectionConfig) -> Result<SyncHandle, String> {
  match cfg.kind {
    DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
      let conn = open_mysql_pool(cfg, SYNC_PLAN_CONCURRENCY as u32)
        .await
        .map_err(|e| format!("连接 {} 失败: {e}", cfg.kind.display_name()))?;
      Ok(SyncHandle::MySql {
        pool: conn.pool,
        _tunnel: conn._tunnel,
      })
    }
    DbKind::Postgres => {
      let conn = open_postgres_pool(cfg, SYNC_PLAN_CONCURRENCY as u32)
        .await
        .map_err(|e| format!("连接 PostgreSQL 失败: {e}"))?;
      Ok(SyncHandle::Postgres {
        pool: conn.pool,
        _tunnel: conn._tunnel,
      })
    }
    DbKind::Sqlite => Ok(SyncHandle::Sqlite),
    other => Err(format!("{} 暂不支持表结构/数据同步", other.display_name())),
  }
}

/// 优先从全局 PoolManager 复用热连接池（避免每次预览都重新握手 TCP/TLS/SSH 隧道）
pub(crate) async fn open_handle_pooled(pools: &PoolManager, cfg: &ConnectionConfig) -> Result<SyncHandle, String> {
  match cfg.kind {
    DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
      let pool = pools
        .get_mysql_pool(cfg)
        .await
        .map_err(|e| format!("连接 {} 失败: {e}", cfg.kind.display_name()))?;
      Ok(SyncHandle::MySql { pool, _tunnel: None })
    }
    DbKind::Postgres => {
      let pool = pools
        .get_postgres_pool(cfg)
        .await
        .map_err(|e| format!("连接 PostgreSQL 失败: {e}"))?;
      Ok(SyncHandle::Postgres { pool, _tunnel: None })
    }
    DbKind::Sqlite => Ok(SyncHandle::Sqlite),
    other => Err(format!("{} 暂不支持表结构/数据同步", other.display_name())),
  }
}

pub(crate) fn open_sqlite(cfg: &ConnectionConfig) -> Result<rusqlite::Connection, String> {
  rusqlite::Connection::open(&cfg.database).map_err(|e| format!("打开 SQLite 失败: {e}"))
}

// ──────────────────────────────────────────────────────────────────────────────
// 标识符与字面量
// ──────────────────────────────────────────────────────────────────────────────

pub(crate) fn quote_ident(kind: DbKind, name: &str) -> String {
  if kind.is_mysql_compatible() {
    format!("`{}`", name.replace('`', "``"))
  } else {
    format!("\"{}\"", name.replace('"', "\"\""))
  }
}

fn split_qualified_table(name: &str) -> Option<(&str, &str)> {
  let (database, table) = name.split_once('.')?;
  if database.trim().is_empty() || table.trim().is_empty() {
    None
  } else {
    Some((database, table))
  }
}

pub(crate) fn base_table_name(name: &str) -> &str {
  split_qualified_table(name).map(|(_, table)| table).unwrap_or(name)
}

pub(crate) fn mysql_table_ident(database: &str, table: &str) -> String {
  format!(
    "{}.{}",
    quote_ident(DbKind::MySql, database),
    quote_ident(DbKind::MySql, table)
  )
}

pub(crate) fn table_ident_for_write(cfg: &ConnectionConfig, table: &str) -> Result<String, String> {
  match cfg.kind {
    k if k.is_mysql_compatible() => {
      let configured_database = cfg.database.trim();
      if !configured_database.is_empty() {
        Ok(mysql_table_ident(configured_database, base_table_name(table)))
      } else if let Some((database, table_name)) = split_qualified_table(table) {
        Ok(mysql_table_ident(database, table_name))
      } else {
        Err(format!(
          "目标 MySQL 未配置默认数据库，请选择「数据库.表名」或在目标连接中填写默认数据库：{}",
          table
        ))
      }
    }
    DbKind::Postgres => Ok(format!("{}.{}", quote_ident(cfg.kind, "public"), quote_ident(cfg.kind, base_table_name(table)))),
    _ => Ok(quote_ident(cfg.kind, base_table_name(table))),
  }
}

pub(crate) async fn mysql_table_ref_for_read(
  cfg: &ConnectionConfig,
  table: &str,
  pool: &sqlx::MySqlPool,
) -> Result<(String, String), String> {
  let configured_database = cfg.database.trim();
  if !configured_database.is_empty() {
    return Ok((configured_database.to_string(), base_table_name(table).to_string()));
  }

  if let Some((database, table_name)) = split_qualified_table(table) {
    return Ok((database.to_string(), table_name.to_string()));
  }

  let row: Option<(String,)> = sqlx::query_as(
    "SELECT TABLE_SCHEMA FROM information_schema.TABLES \
     WHERE TABLE_NAME = ? AND TABLE_SCHEMA NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') \
     ORDER BY TABLE_SCHEMA LIMIT 1",
  )
  .bind(table)
  .fetch_optional(pool)
  .await
  .map_err(|e| format!("查询源表所属数据库失败: {e}"))?;

  let database = row
    .map(|(database,)| database)
    .ok_or_else(|| format!("源 MySQL 未配置默认数据库，且未找到表「{}」。请在源表列表中选择「数据库.表名」。", table))?;
  Ok((database, table.to_string()))
}

fn mysql_table_ref_for_write(cfg: &ConnectionConfig, table: &str) -> Result<(String, String), String> {
  let configured_database = cfg.database.trim();
  if !configured_database.is_empty() {
    Ok((configured_database.to_string(), base_table_name(table).to_string()))
  } else if let Some((database, table_name)) = split_qualified_table(table) {
    Ok((database.to_string(), table_name.to_string()))
  } else {
    Err(format!(
      "目标 MySQL 未配置默认数据库，请选择「数据库.表名」或在目标连接中填写默认数据库：{}",
      table
    ))
  }
}

pub(crate) fn text_literal(text: &str, kind: DbKind) -> String {
  let mut out = String::with_capacity(text.len() + 2);
  push_text_literal(&mut out, text, kind);
  out
}

fn push_text_literal(out: &mut String, text: &str, kind: DbKind) {
  if kind.is_mysql_compatible() && (text.contains('\\') || text.contains('\0')) {
    out.push_str("CONVERT(X'");
    out.push_str(&hex::encode(text.as_bytes()));
    out.push_str("' USING utf8mb4)");
    return;
  }
  out.push('\'');
  if text.contains('\'') {
    for ch in text.chars() {
      if ch == '\'' {
        out.push_str("''");
      } else {
        out.push(ch);
      }
    }
  } else {
    out.push_str(text);
  }
  out.push('\'');
}

fn push_sql_literal(out: &mut String, v: &serde_json::Value, kind: DbKind) {
  match v {
    serde_json::Value::Null => out.push_str("NULL"),
    serde_json::Value::Bool(b) => {
      if kind.is_mysql_compatible() {
        out.push(if *b { '1' } else { '0' });
      } else {
        out.push_str(if *b { "true" } else { "false" });
      }
    }
    serde_json::Value::Number(n) => {
      let _ = write!(out, "{n}");
    }
    serde_json::Value::String(s) => push_text_literal(out, s, kind),
    other => {
      let serialized = other.to_string();
      push_text_literal(out, &serialized, kind);
    }
  }
}

fn sql_literal(v: &serde_json::Value, kind: DbKind) -> String {
  let mut out = String::new();
  push_sql_literal(&mut out, v, kind);
  out
}

// ──────────────────────────────────────────────────────────────────────────────
// 类型映射
// ──────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
enum TypeCat {
  Int,
  Float,
  Decimal,
  Text,
  Bool,
  Blob,
  Date,
  Time,
  DateTime,
  Json,
  Uuid,
  Other,
}

fn categorize(src_kind: DbKind, src_type: &str) -> TypeCat {
  let raw = src_type.trim().to_lowercase();
  let base = raw.split('(').next().unwrap_or("").trim().to_string();
  let full = format!("{} {}", base, raw);

  if base.contains("tinyint")
    || base.contains("smallint")
    || base.contains("mediumint")
    || base.contains("int")
    || base.contains("serial")
    || base.contains("bigint")
  {
    TypeCat::Int
  } else if base.contains("float") || base.contains("double") || base.contains("real") {
    TypeCat::Float
  } else if base.contains("decimal") || base.contains("numeric") || base.contains("money") {
    TypeCat::Decimal
  } else if base.contains("bool") || base.contains("boolean") {
    TypeCat::Bool
  } else if base.contains("blob")
    || base.contains("bytea")
    || base.contains("binary")
    || base.contains("varbinary")
    || base.contains("bit")
  {
    TypeCat::Blob
  } else if base.contains("date") && !base.contains("time") {
    TypeCat::Date
  } else if base.contains("time") && !base.contains("timestamp") && !base.contains("datetime") {
    TypeCat::Time
  } else if base.contains("timestamp")
    || base.contains("datetime")
    || full.contains("timestamp without time zone")
  {
    TypeCat::DateTime
  } else if base.contains("json") {
    TypeCat::Json
  } else if base.contains("uuid") {
    TypeCat::Uuid
  } else if base.contains("char")
    || base.contains("text")
    || base.contains("enum")
    || base.contains("set")
    || base.contains("xml")
    || base.contains("tsvector")
    || base.contains("tsquery")
    || base.contains("hstore")
    || base.contains("name")
  {
    TypeCat::Text
  } else {
    match src_kind {
      DbKind::Sqlite => match base.as_str() {
        "integer" => TypeCat::Int,
        "real" => TypeCat::Float,
        "numeric" => TypeCat::Decimal,
        "blob" => TypeCat::Blob,
        _ => TypeCat::Text,
      },
      _ => TypeCat::Other,
    }
  }
}

fn mapped_type(src_kind: DbKind, src_type: &str, target_kind: DbKind) -> String {
  if src_kind == target_kind {
    return src_type.to_string();
  }
  let cat = categorize(src_kind, src_type);
  if cat == TypeCat::Decimal && (target_kind.is_mysql_compatible() || target_kind == DbKind::Postgres) {
    if let Some(start) = src_type.find('(') {
      if let Some(end) = src_type[start..].find(')') {
        return format!("DECIMAL{}", &src_type[start..=start + end]);
      }
    }
  }
  match target_kind {
    k if k.is_mysql_compatible() => match cat {
      TypeCat::Int => "BIGINT",
      TypeCat::Float => "DOUBLE",
      TypeCat::Decimal => "DECIMAL",
      TypeCat::Bool => "TINYINT(1)",
      TypeCat::Blob => "LONGBLOB",
      TypeCat::Date => "DATE",
      TypeCat::Time => "TIME",
      TypeCat::DateTime => "DATETIME",
      TypeCat::Json => "JSON",
      TypeCat::Uuid => "CHAR(36)",
      _ => "LONGTEXT",
    }
    .to_string(),
    DbKind::Postgres => match cat {
      TypeCat::Int => "BIGINT",
      TypeCat::Float => "DOUBLE PRECISION",
      TypeCat::Decimal => "NUMERIC",
      TypeCat::Bool => "BOOLEAN",
      TypeCat::Blob => "BYTEA",
      TypeCat::Date => "DATE",
      TypeCat::Time => "TIME",
      TypeCat::DateTime => "TIMESTAMP",
      TypeCat::Json => "JSONB",
      TypeCat::Uuid => "UUID",
      _ => "TEXT",
    }
    .to_string(),
    DbKind::Sqlite => match cat {
      TypeCat::Int | TypeCat::Bool => "INTEGER",
      TypeCat::Float => "REAL",
      TypeCat::Decimal => "NUMERIC",
      TypeCat::Blob => "BLOB",
      _ => "TEXT",
    }
    .to_string(),
    _ => "TEXT".to_string(),
  }
}

// ──────────────────────────────────────────────────────────────────────────────
// 表结构读取
// ──────────────────────────────────────────────────────────────────────────────

async fn mysql_columns(
  db: &str,
  table: &str,
  pool: &sqlx::MySqlPool,
) -> Result<Vec<SyncColumn>, String> {
  let rows: Vec<(String, String, String, Option<String>, Option<String>, String)> =
    sqlx::query_as(
      "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
    )
    .bind(db)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("读取 MySQL 列失败: {e}"))?;

  Ok(rows
    .into_iter()
    .map(|(name, data_type, nullable, col_key, default_value, extra)| SyncColumn {
      name,
      data_type,
      nullable: nullable == "YES",
      is_pk: col_key.as_deref().map(|k| k.contains('P')).unwrap_or(false),
      default_value,
      extra,
    })
    .collect())
}

async fn postgres_columns(
  table: &str,
  schema: &str,
  pool: &sqlx::PgPool,
) -> Result<Vec<SyncColumn>, String> {
  let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
    "SELECT c.column_name, pg_catalog.format_type(a.atttypid, a.atttypmod), c.is_nullable, c.column_default FROM information_schema.columns c JOIN pg_catalog.pg_namespace n ON n.nspname = c.table_schema JOIN pg_catalog.pg_class r ON r.relnamespace = n.oid AND r.relname = c.table_name JOIN pg_catalog.pg_attribute a ON a.attrelid = r.oid AND a.attname = c.column_name WHERE c.table_name = $1 AND c.table_schema = $2 ORDER BY c.ordinal_position",
  )
  .bind(table)
  .bind(schema)
  .fetch_all(pool)
  .await
  .map_err(|e| format!("读取 PostgreSQL 列失败: {e}"))?;

  let pk_rows: Vec<(String,)> = sqlx::query_as(
    "SELECT kcu.column_name FROM information_schema.table_constraints tc JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema AND tc.table_name = kcu.table_name WHERE tc.constraint_type = 'PRIMARY KEY' AND kcu.table_name = $1 AND kcu.table_schema = $2",
  )
  .bind(table)
  .bind(schema)
  .fetch_all(pool)
  .await
  .map_err(|e| format!("读取 PostgreSQL 主键失败: {e}"))?;

  let pk_set: HashSet<String> = pk_rows.into_iter().map(|(n,)| n).collect();
  Ok(rows
    .into_iter()
    .map(|(name, data_type, nullable, default_value)| SyncColumn {
      is_pk: pk_set.contains(&name),
      name,
      data_type,
      nullable: nullable == "YES",
      default_value,
      extra: String::new(),
    })
    .collect())
}

fn sqlite_columns(cfg: &ConnectionConfig, table: &str) -> Result<Vec<SyncColumn>, String> {
  let conn = open_sqlite(cfg)?;
  let mut stmt = conn
    .prepare(&format!("PRAGMA table_info({})", quote_ident(DbKind::Sqlite, table)))
    .map_err(|e| format!("读取 SQLite 列失败: {e}"))?;
  let mut rows = stmt.query([]).map_err(|e| format!("读取 SQLite 列失败: {e}"))?;
  let mut out = Vec::new();
  while let Some(row) = rows.next().map_err(|e| format!("读取 SQLite 列失败: {e}"))? {
    let name: String = row.get(1).map_err(|e| format!("读取列名失败: {e}"))?;
    let data_type: String = row.get(2).map_err(|e| format!("读取列类型失败: {e}"))?;
    let not_null: i64 = row.get(3).map_err(|e| format!("读取可空属性失败: {e}"))?;
    let default_value: Option<String> = row.get(4).map_err(|e| format!("读取默认值失败: {e}"))?;
    let pk: i64 = row.get(5).map_err(|e| format!("读取主键属性失败: {e}"))?;
    out.push(SyncColumn {
      name,
      data_type: if data_type.trim().is_empty() {
        "TEXT".to_string()
      } else {
        data_type
      },
      nullable: not_null == 0,
      is_pk: pk > 0,
      default_value,
      extra: String::new(),
    });
  }
  Ok(out)
}

async fn read_columns(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
) -> Result<Vec<SyncColumn>, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, table_name) = mysql_table_ref_for_read(cfg, table, pool).await?;
      mysql_columns(&database, &table_name, pool).await
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let (schema, table_name) = split_qualified_table(table).unwrap_or(("public", table));
      postgres_columns(table_name, schema, pool).await
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => {
      let cfg = cfg.clone();
      let table = base_table_name(table).to_string();
      tokio::task::spawn_blocking(move || sqlite_columns(&cfg, &table))
        .await
        .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("连接类型与句柄不匹配".into()),
  }
}

async fn table_exists(cfg: &ConnectionConfig, handle: &SyncHandle, table: &str) -> Result<bool, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, table_name) = mysql_table_ref_for_write(cfg, table)?;
      let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = ? AND table_name = ?",
      )
      .bind(&database)
      .bind(&table_name)
      .fetch_one(pool)
      .await
      .map_err(|e| format!("查询目标表失败: {e}"))?;
      Ok(n > 0)
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = $1 AND table_name = $2",
      )
      .bind("public")
      .bind(base_table_name(table))
      .fetch_one(pool)
      .await
      .map_err(|e| format!("查询目标表失败: {e}"))?;
      Ok(n > 0)
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => {
      let cfg = cfg.clone();
      let table = base_table_name(table).to_string();
      tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let n: i64 = conn
          .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?1",
            [&table],
            |row| row.get(0),
          )
          .map_err(|e| format!("查询目标表失败: {e}"))?;
        Ok(n > 0)
      })
      .await
      .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("连接类型与句柄不匹配".into()),
  }
}

/// 批量预加载的表结构元数据缓存（将 N 张表的 5N~6N 次元数据往返压缩为 1 次）
#[derive(Debug, Clone)]
struct TableMeta {
  exists: bool,
  columns: Vec<SyncColumn>,
  engine: Option<String>,
}

type SyncMetadataCache = HashMap<String, TableMeta>;

async fn preload_postgres_metadata(
  pool: &sqlx::PgPool,
  pairs: &[(String, String, String)], // (config_table_key, schema, table_name)
) -> Result<SyncMetadataCache, String> {
  if pairs.is_empty() {
    return Ok(HashMap::new());
  }
  let schemas: Vec<String> = pairs
    .iter()
    .map(|(_, s, _)| s.clone())
    .collect::<HashSet<_>>()
    .into_iter()
    .collect();
  let names: Vec<String> = pairs
    .iter()
    .map(|(_, _, t)| t.clone())
    .collect::<HashSet<_>>()
    .into_iter()
    .collect();

  type PgMetaRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<bool>,
  );

  let rows: Vec<PgMetaRow> = sqlx::query_as(
    "SELECT \
       n.nspname::text, \
       r.relname::text, \
       a.attname::text, \
       CASE WHEN a.attnum IS NOT NULL THEN pg_catalog.format_type(a.atttypid, a.atttypmod) ELSE NULL END, \
       CASE WHEN a.attnum IS NOT NULL THEN (NOT a.attnotnull) ELSE NULL END, \
       CASE WHEN a.attnum IS NOT NULL THEN pg_catalog.pg_get_expr(ad.adbin, ad.adrelid) ELSE NULL END, \
       CASE WHEN a.attnum IS NOT NULL THEN EXISTS ( \
         SELECT 1 FROM pg_catalog.pg_index i \
         WHERE i.indrelid = r.oid AND i.indisprimary AND a.attnum = ANY(i.indkey) \
       ) ELSE NULL END \
     FROM pg_catalog.pg_class r \
     JOIN pg_catalog.pg_namespace n ON n.oid = r.relnamespace \
     LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid = r.oid AND a.attnum > 0 AND NOT a.attisdropped \
     LEFT JOIN pg_catalog.pg_attrdef ad ON ad.adrelid = r.oid AND ad.adnum = a.attnum \
     WHERE r.relkind IN ('r', 'p', 'v', 'm', 'f') \
       AND n.nspname = ANY($1) \
       AND r.relname = ANY($2) \
     ORDER BY n.nspname, r.relname, a.attnum",
  )
  .bind(&schemas)
  .bind(&names)
  .fetch_all(pool)
  .await
  .map_err(|e| format!("批量读取 PostgreSQL 表结构失败: {e}"))?;

  let mut by_pair: HashMap<(String, String), TableMeta> = HashMap::new();
  for (schema, table_name, col_name, data_type, is_nullable, default_value, is_pk) in rows {
    let entry = by_pair
      .entry((schema, table_name))
      .or_insert_with(|| TableMeta {
        exists: true,
        columns: Vec::new(),
        engine: None,
      });
    if let (Some(name), Some(data_type)) = (col_name, data_type) {
      entry.columns.push(SyncColumn {
        name,
        data_type,
        nullable: is_nullable.unwrap_or(true),
        is_pk: is_pk.unwrap_or(false),
        default_value,
        extra: String::new(),
      });
    }
  }

  let mut cache = HashMap::with_capacity(pairs.len());
  for (key, schema, table_name) in pairs {
    let meta = by_pair
      .get(&(schema.clone(), table_name.clone()))
      .cloned()
      .unwrap_or_else(|| TableMeta {
        exists: false,
        columns: Vec::new(),
        engine: None,
      });
    cache.insert(key.clone(), meta);
  }
  Ok(cache)
}

async fn preload_mysql_metadata(
  pool: &sqlx::MySqlPool,
  pairs: &[(String, String, String)], // (config_table_key, database, table_name)
) -> Result<SyncMetadataCache, String> {
  if pairs.is_empty() {
    return Ok(HashMap::new());
  }
  let databases: Vec<String> = pairs
    .iter()
    .map(|(_, db, _)| db.clone())
    .collect::<HashSet<_>>()
    .into_iter()
    .collect();
  let names: Vec<String> = pairs
    .iter()
    .map(|(_, _, t)| t.clone())
    .collect::<HashSet<_>>()
    .into_iter()
    .collect();

  let db_placeholders = vec!["?"; databases.len()].join(", ");
  let tbl_placeholders = vec!["?"; names.len()].join(", ");

  let tables_sql = format!(
    "SELECT TABLE_SCHEMA, TABLE_NAME, ENGINE FROM information_schema.TABLES \
     WHERE TABLE_SCHEMA IN ({db_placeholders}) AND TABLE_NAME IN ({tbl_placeholders})"
  );
  let cols_sql = format!(
    "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA \
     FROM information_schema.COLUMNS \
     WHERE TABLE_SCHEMA IN ({db_placeholders}) AND TABLE_NAME IN ({tbl_placeholders}) \
     ORDER BY TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION"
  );

  let mut tables_q = sqlx::query_as::<_, (String, String, Option<String>)>(&tables_sql);
  for db in &databases {
    tables_q = tables_q.bind(db);
  }
  for name in &names {
    tables_q = tables_q.bind(name);
  }

  let mut cols_q = sqlx::query_as::<_, (String, String, String, String, String, Option<String>, Option<String>, String)>(&cols_sql);
  for db in &databases {
    cols_q = cols_q.bind(db);
  }
  for name in &names {
    cols_q = cols_q.bind(name);
  }

  let (table_rows, col_rows) = tokio::try_join!(
    async {
      tables_q
        .fetch_all(pool)
        .await
        .map_err(|e| format!("批量读取 MySQL 表信息失败: {e}"))
    },
    async {
      cols_q
        .fetch_all(pool)
        .await
        .map_err(|e| format!("批量读取 MySQL 列信息失败: {e}"))
    }
  )?;

  let mut by_pair: HashMap<(String, String), TableMeta> = HashMap::new();
  for (db, tbl, engine) in table_rows {
    by_pair.insert(
      (db, tbl),
      TableMeta {
        exists: true,
        columns: Vec::new(),
        engine,
      },
    );
  }
  for (db, tbl, name, data_type, nullable, col_key, default_value, extra) in col_rows {
    let entry = by_pair
      .entry((db, tbl))
      .or_insert_with(|| TableMeta {
        exists: true,
        columns: Vec::new(),
        engine: None,
      });
    entry.columns.push(SyncColumn {
      name,
      data_type,
      nullable: nullable == "YES",
      is_pk: col_key.as_deref().map(|k| k.contains('P')).unwrap_or(false),
      default_value,
      extra,
    });
  }

  let mut cache = HashMap::with_capacity(pairs.len());
  for (key, db, tbl) in pairs {
    let meta = by_pair
      .get(&(db.clone(), tbl.clone()))
      .cloned()
      .unwrap_or_else(|| TableMeta {
        exists: false,
        columns: Vec::new(),
        engine: None,
      });
    cache.insert(key.clone(), meta);
  }
  Ok(cache)
}

async fn preload_source_metadata(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  tables: &[String],
) -> Result<SyncMetadataCache, String> {
  match (cfg.kind, handle) {
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let pairs: Vec<(String, String, String)> = tables
        .iter()
        .map(|t| {
          let (schema, name) = split_qualified_table(t).unwrap_or(("public", t.as_str()));
          (t.clone(), schema.to_string(), name.to_string())
        })
        .collect();
      preload_postgres_metadata(pool, &pairs).await
    }
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let configured_db = cfg.database.trim();
      let mut pairs = Vec::new();
      for t in tables {
        if !configured_db.is_empty() {
          pairs.push((t.clone(), configured_db.to_string(), base_table_name(t).to_string()));
        } else if let Some((db, name)) = split_qualified_table(t) {
          pairs.push((t.clone(), db.to_string(), name.to_string()));
        }
      }
      preload_mysql_metadata(pool, &pairs).await
    }
    _ => Ok(HashMap::new()),
  }
}

async fn preload_target_metadata(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  tables: &[String],
) -> Result<SyncMetadataCache, String> {
  match (cfg.kind, handle) {
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let pairs: Vec<(String, String, String)> = tables
        .iter()
        .map(|t| (t.clone(), "public".to_string(), base_table_name(t).to_string()))
        .collect();
      preload_postgres_metadata(pool, &pairs).await
    }
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let mut pairs = Vec::new();
      for t in tables {
        if let Ok((db, name)) = mysql_table_ref_for_write(cfg, t) {
          pairs.push((t.clone(), db, name));
        }
      }
      preload_mysql_metadata(pool, &pairs).await
    }
    _ => Ok(HashMap::new()),
  }
}

/// 读取选中表之间的外键依赖边：(parent_base_name, child_base_name)，表示 parent 须先于 child 写入。
pub(crate) async fn load_fk_edges(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  tables: &[String],
) -> Vec<(String, String)> {
  if tables.len() <= 1 {
    return Vec::new();
  }
  let base_names: Vec<String> = tables
    .iter()
    .map(|t| base_table_name(t).to_string())
    .collect::<HashSet<_>>()
    .into_iter()
    .collect();
  match (cfg.kind, handle) {
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let rows: Result<Vec<(String, String)>, _> = sqlx::query_as(
        "SELECT parent.relname::text, child.relname::text \
         FROM pg_catalog.pg_constraint con \
         JOIN pg_catalog.pg_class child ON child.oid = con.conrelid \
         JOIN pg_catalog.pg_namespace cn ON cn.oid = child.relnamespace \
         JOIN pg_catalog.pg_class parent ON parent.oid = con.confrelid \
         WHERE con.contype = 'f' \
           AND cn.nspname NOT IN ('pg_catalog', 'information_schema') \
           AND child.relname = ANY($1) \
           AND parent.relname = ANY($1) \
           AND child.oid <> parent.oid",
      )
      .bind(&base_names)
      .fetch_all(pool)
      .await;
      rows.unwrap_or_default()
    }
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let db = cfg.database.trim();
      if db.is_empty() || base_names.is_empty() {
        return Vec::new();
      }
      let placeholders = vec!["?"; base_names.len()].join(", ");
      let sql = format!(
        "SELECT REFERENCED_TABLE_NAME, TABLE_NAME \
         FROM information_schema.KEY_COLUMN_USAGE \
         WHERE TABLE_SCHEMA = ? \
           AND REFERENCED_TABLE_NAME IS NOT NULL \
           AND TABLE_NAME IN ({placeholders}) \
           AND REFERENCED_TABLE_NAME IN ({placeholders}) \
           AND TABLE_NAME <> REFERENCED_TABLE_NAME"
      );
      let mut q = sqlx::query_as::<_, (String, String)>(&sql).bind(db);
      for name in &base_names {
        q = q.bind(name);
      }
      for name in &base_names {
        q = q.bind(name);
      }
      q.fetch_all(pool).await.unwrap_or_default()
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => {
      let cfg = cfg.clone();
      let base_set: HashSet<String> = base_names.iter().cloned().collect();
      tokio::task::spawn_blocking(move || {
        let Ok(conn) = open_sqlite(&cfg) else {
          return Vec::new();
        };
        let mut edges = Vec::new();
        for child in &base_names {
          let sql = format!("PRAGMA foreign_key_list({})", quote_ident(DbKind::Sqlite, child));
          let Ok(mut stmt) = conn.prepare(&sql) else {
            continue;
          };
          let Ok(mut rows) = stmt.query([]) else {
            continue;
          };
          while let Ok(Some(row)) = rows.next() {
            if let Ok(parent) = row.get::<_, String>(2) {
              if parent != *child && base_set.contains(&parent) {
                edges.push((parent, child.clone()));
              }
            }
          }
        }
        edges
      })
      .await
      .unwrap_or_default()
    }
    _ => Vec::new(),
  }
}

/// 按外键依赖做拓扑排序（父表在前、子表在后）；无依赖表保持原顺序，有环时安全回退不阻塞。
pub(crate) fn sort_tables_by_fk_order(tables: &[String], fk_edges: &[(String, String)]) -> Vec<String> {
  let n = tables.len();
  if n <= 1 || fk_edges.is_empty() {
    return tables.to_vec();
  }
  let mut idx_by_base: HashMap<&str, usize> = HashMap::with_capacity(n);
  for (i, t) in tables.iter().enumerate() {
    idx_by_base.insert(base_table_name(t), i);
  }
  let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
  let mut indegree: Vec<usize> = vec![0; n];
  let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();

  for (parent, child) in fk_edges {
    if let (Some(&p), Some(&c)) = (
      idx_by_base.get(parent.as_str()),
      idx_by_base.get(child.as_str()),
    ) {
      if p != c && seen_edges.insert((p, c)) {
        adj[p].push(c);
        indegree[c] += 1;
      }
    }
  }

  let mut heap: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
  for (i, &deg) in indegree.iter().enumerate() {
    if deg == 0 {
      heap.push(Reverse(i));
    }
  }

  let mut out: Vec<String> = Vec::with_capacity(n);
  let mut visited = vec![false; n];
  while let Some(Reverse(u)) = heap.pop() {
    visited[u] = true;
    out.push(tables[u].clone());
    for &v in &adj[u] {
      indegree[v] -= 1;
      if indegree[v] == 0 {
        heap.push(Reverse(v));
      }
    }
  }

  // 若存在循环外键，按原顺序补齐剩余表
  if out.len() < n {
    for (i, t) in tables.iter().enumerate() {
      if !visited[i] {
        out.push(t.clone());
      }
    }
  }
  out
}

// ──────────────────────────────────────────────────────────────────────────────
// DDL：建表 / 补列
// ──────────────────────────────────────────────────────────────────────────────

/// 生成 CREATE TABLE 语句（不执行，纳入同步计划）
fn create_table_sql(
  target: &ConnectionConfig,
  src_kind: DbKind,
  src_cols: &[SyncColumn],
  table: &str,
) -> Result<String, String> {
  let mut defs = Vec::new();
  for c in src_cols {
    let mut d = format!(
      "{} {}",
      quote_ident(target.kind, &c.name),
      mapped_type(src_kind, &c.data_type, target.kind)
    );
    if !c.nullable {
      d.push_str(" NOT NULL");
    }
    defs.push(d);
  }
  let pk: Vec<String> = src_cols
    .iter()
    .filter(|c| c.is_pk)
    .map(|c| quote_ident(target.kind, &c.name))
    .collect();
  if !pk.is_empty() {
    defs.push(format!("PRIMARY KEY ({})", pk.join(", ")));
  }
  Ok(format!(
    "CREATE TABLE {} ({}){}",
    table_ident_for_write(target, table)?,
    defs.join(", "),
    if target.kind.is_mysql_compatible() { " ENGINE=InnoDB" } else { "" }
  ))
}

/// 结构差异：补缺失列、改列类型/可空性、（可选）删除目标多余列。
/// SQLite 不支持修改列类型/可空性，该类差异自动跳过。
fn generate_structure_diff_sql(
  source: &ConnectionConfig,
  target: &ConnectionConfig,
  src_cols: &[SyncColumn],
  tgt_cols: &[SyncColumn],
  table: &str,
  drop_extra_columns: bool,
) -> Result<Vec<String>, String> {
  let tbl = table_ident_for_write(target, table)?;
  let mut sqls: Vec<String> = Vec::new();

  for c in src_cols {
    let mapped = mapped_type(source.kind, &c.data_type, target.kind);
    match tgt_cols.iter().find(|t| t.name == c.name) {
      None => {
        let mut d = format!(
          "ALTER TABLE {} ADD COLUMN {} {}",
          tbl,
          quote_ident(target.kind, &c.name),
          mapped
        );
        if !c.nullable {
          d.push_str(" NOT NULL");
        }
        sqls.push(format!("{d};"));
      }
      Some(tgt) => {
        let type_changed =
          categorize(source.kind, &c.data_type) != categorize(target.kind, &tgt.data_type)
          || (source.kind == target.kind && target.kind != DbKind::Sqlite
            && !c.data_type.eq_ignore_ascii_case(&tgt.data_type));
        let null_changed = c.nullable != tgt.nullable;
        if !type_changed && !null_changed {
          continue;
        }
        let col = quote_ident(target.kind, &c.name);
        match target.kind {
          k if k.is_mysql_compatible() => {
            if tgt.default_value.is_some() || !tgt.extra.is_empty() {
              return Err(format!("目标列 {} 含默认值或额外属性，自动 MODIFY 可能丢失这些属性，请手动对齐列定义", tgt.name));
            }
            let mut d = format!("ALTER TABLE {} MODIFY COLUMN {} {}", tbl, col, mapped);
            d.push_str(if c.nullable { " NULL" } else { " NOT NULL" });
            sqls.push(format!("{d};"));
          }
          DbKind::Postgres => {
            if type_changed {
              sqls.push(format!("ALTER TABLE {} ALTER COLUMN {} TYPE {};", tbl, col, mapped));
            }
            if null_changed {
              let act = if c.nullable { "DROP NOT NULL" } else { "SET NOT NULL" };
              sqls.push(format!("ALTER TABLE {} ALTER COLUMN {} {};", tbl, col, act));
            }
          }
          // SQLite 无法改列类型/可空性：跳过该差异
          _ => {}
        }
      }
    }
  }

  if drop_extra_columns {
    for tgt in tgt_cols {
      if !src_cols.iter().any(|c| c.name == tgt.name) {
        sqls.push(format!(
          "ALTER TABLE {} DROP COLUMN {};",
          tbl,
          quote_ident(target.kind, &tgt.name)
        ));
      }
    }
  }
  Ok(sqls)
}

// ──────────────────────────────────────────────────────────────────────────────
// 数据读写
// ──────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum MySqlColKind {
  Text,
  Int,
  Float,
  Decimal,
  Date,
  DateTime,
  Timestamp,
  Time,
  Json,
  Bool,
  Other,
}

fn classify_mysql_type(type_name: &str) -> MySqlColKind {
  match type_name.to_ascii_uppercase().as_str() {
    "VARCHAR" | "CHAR" | "TEXT" | "TINYTEXT" | "MEDIUMTEXT" | "LONGTEXT" | "ENUM" | "SET" => {
      MySqlColKind::Text
    }
    "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "INTEGER" | "BIGINT" | "YEAR" => {
      MySqlColKind::Int
    }
    "FLOAT" | "DOUBLE" => MySqlColKind::Float,
    "DECIMAL" | "NUMERIC" => MySqlColKind::Decimal,
    "DATE" => MySqlColKind::Date,
    "DATETIME" => MySqlColKind::DateTime,
    "TIMESTAMP" => MySqlColKind::Timestamp,
    "TIME" => MySqlColKind::Time,
    "JSON" => MySqlColKind::Json,
    "BOOLEAN" | "BOOL" => MySqlColKind::Bool,
    _ => MySqlColKind::Other,
  }
}

fn decode_mysql_cell_fallback(
  row: &sqlx::mysql::MySqlRow,
  idx: usize,
  name: &str,
) -> Result<serde_json::Value, String> {
  if let Ok(v) = row.try_get::<String, usize>(idx) {
    Ok(serde_json::Value::String(v))
  } else if let Ok(v) = row.try_get::<i64, usize>(idx) {
    Ok(serde_json::Value::Number(v.into()))
  } else if let Ok(v) = row.try_get::<chrono::NaiveDate, usize>(idx) {
    Ok(serde_json::Value::String(v.format("%Y-%m-%d").to_string()))
  } else if let Ok(v) = row.try_get::<chrono::NaiveDateTime, usize>(idx) {
    Ok(serde_json::Value::String(v.format("%Y-%m-%d %H:%M:%S%.f").to_string()))
  } else if let Ok(v) = row.try_get::<chrono::DateTime<chrono::Utc>, usize>(idx) {
    Ok(serde_json::Value::String(v.format("%Y-%m-%d %H:%M:%S%.f").to_string()))
  } else if let Ok(v) = row.try_get::<chrono::NaiveTime, usize>(idx) {
    Ok(serde_json::Value::String(v.format("%H:%M:%S%.f").to_string()))
  } else if let Ok(v) = row.try_get::<rust_decimal::Decimal, usize>(idx) {
    Ok(serde_json::Value::String(v.to_string()))
  } else if let Ok(v) = row.try_get::<serde_json::Value, usize>(idx) {
    Ok(v)
  } else if let Ok(v) = row.try_get::<f64, usize>(idx) {
    serde_json::Number::from_f64(v)
      .map(serde_json::Value::Number)
      .ok_or_else(|| format!("列 {name} 含非有限浮点数，无法安全同步"))
  } else if let Ok(v) = row.try_get::<bool, usize>(idx) {
    Ok(serde_json::Value::Bool(v))
  } else {
    Err(format!("无法无损解码 MySQL 列 {name}，已阻止同步，避免错误写入 NULL"))
  }
}

fn mysql_rows_to_json(rows: Vec<sqlx::mysql::MySqlRow>) -> Result<Vec<serde_json::Value>, String> {
  let Some(first) = rows.first() else {
    return Ok(Vec::new());
  };
  let schema: Vec<(usize, String, MySqlColKind)> = first
    .columns()
    .iter()
    .map(|col| (col.ordinal(), col.name().to_string(), classify_mysql_type(col.type_info().name())))
    .collect();

  let mut out = Vec::with_capacity(rows.len());
  for row in &rows {
    let mut map = serde_json::Map::new();
    for (idx, name, kind) in &schema {
      let raw = row.try_get_raw(*idx).map_err(|e| format!("读取列 {name} 失败: {e}"))?;
      let val = if raw.is_null() {
        serde_json::Value::Null
      } else {
        let fast = match kind {
          MySqlColKind::Text => row.try_get::<String, usize>(*idx).ok().map(serde_json::Value::String),
          MySqlColKind::Int => row.try_get::<i64, usize>(*idx).ok().map(|v| serde_json::Value::Number(v.into())),
          MySqlColKind::Float => match row.try_get::<f64, usize>(*idx) {
            Ok(v) => Some(
              serde_json::Number::from_f64(v)
                .map(serde_json::Value::Number)
                .ok_or_else(|| format!("列 {name} 含非有限浮点数，无法安全同步"))?,
            ),
            Err(_) => None,
          },
          MySqlColKind::Decimal => row
            .try_get::<rust_decimal::Decimal, usize>(*idx)
            .ok()
            .map(|v| serde_json::Value::String(v.to_string())),
          MySqlColKind::Date => row
            .try_get::<chrono::NaiveDate, usize>(*idx)
            .ok()
            .map(|v| serde_json::Value::String(v.format("%Y-%m-%d").to_string())),
          MySqlColKind::DateTime => row
            .try_get::<chrono::NaiveDateTime, usize>(*idx)
            .ok()
            .map(|v| serde_json::Value::String(v.format("%Y-%m-%d %H:%M:%S%.f").to_string())),
          MySqlColKind::Timestamp => row
            .try_get::<chrono::DateTime<chrono::Utc>, usize>(*idx)
            .ok()
            .map(|v| serde_json::Value::String(v.format("%Y-%m-%d %H:%M:%S%.f").to_string())),
          MySqlColKind::Time => row
            .try_get::<chrono::NaiveTime, usize>(*idx)
            .ok()
            .map(|v| serde_json::Value::String(v.format("%H:%M:%S%.f").to_string())),
          MySqlColKind::Json => row.try_get::<serde_json::Value, usize>(*idx).ok(),
          MySqlColKind::Bool => row.try_get::<bool, usize>(*idx).ok().map(serde_json::Value::Bool),
          MySqlColKind::Other => None,
        };
        match fast {
          Some(v) => v,
          None => decode_mysql_cell_fallback(row, *idx, name)?,
        }
      };
      map.insert(name.clone(), val);
    }
    out.push(serde_json::Value::Object(map));
  }
  Ok(out)
}

#[derive(Clone, Copy)]
enum PgColKind {
  Text,
  Int8,
  Int4,
  Int2,
  Date,
  Timestamp,
  Timestamptz,
  Time,
  Numeric,
  Uuid,
  Json,
  Float8,
  Float4,
  Bool,
  Other,
}

fn classify_pg_type(type_name: &str) -> PgColKind {
  match type_name.to_ascii_uppercase().as_str() {
    "TEXT" | "VARCHAR" | "BPCHAR" | "CHAR" | "NAME" | "CITEXT" => PgColKind::Text,
    "INT8" => PgColKind::Int8,
    "INT4" => PgColKind::Int4,
    "INT2" => PgColKind::Int2,
    "DATE" => PgColKind::Date,
    "TIMESTAMP" => PgColKind::Timestamp,
    "TIMESTAMPTZ" => PgColKind::Timestamptz,
    "TIME" => PgColKind::Time,
    "NUMERIC" => PgColKind::Numeric,
    "UUID" => PgColKind::Uuid,
    "JSON" | "JSONB" => PgColKind::Json,
    "FLOAT8" => PgColKind::Float8,
    "FLOAT4" => PgColKind::Float4,
    "BOOL" => PgColKind::Bool,
    _ => PgColKind::Other,
  }
}

/// 安全解码 PostgreSQL DATE / TIMESTAMP / TIMESTAMPTZ：
/// 避免 sqlx-postgres 在遇到 'infinity' / '-infinity' 或超范围年份时在 chrono 中触发
/// "`NaiveDateTime + TimeDelta` overflowed" panic。
pub(crate) fn decode_pg_temporal_safe(
  raw: &sqlx::postgres::PgValueRef<'_>,
  type_name: &str,
) -> Option<String> {
  use sqlx::postgres::PgValueFormat;
  match raw.format() {
    PgValueFormat::Text => raw.as_str().ok().map(|s| s.to_string()),
    PgValueFormat::Binary => {
      let bytes = raw.as_bytes().ok()?;
      let epoch_date = chrono::NaiveDate::from_ymd_opt(2000, 1, 1)?;
      let epoch_dt = epoch_date.and_hms_opt(0, 0, 0)?;
      match type_name {
        "DATE" if bytes.len() == 4 => {
          let days = i32::from_be_bytes(bytes.try_into().ok()?);
          if days == i32::MAX {
            Some("infinity".to_string())
          } else if days == i32::MIN {
            Some("-infinity".to_string())
          } else {
            epoch_date
              .checked_add_signed(chrono::TimeDelta::days(days as i64))
              .map(|d| d.format("%Y-%m-%d").to_string())
          }
        }
        "TIMESTAMP" if bytes.len() == 8 => {
          let us = i64::from_be_bytes(bytes.try_into().ok()?);
          if us == i64::MAX {
            Some("infinity".to_string())
          } else if us == i64::MIN {
            Some("-infinity".to_string())
          } else {
            epoch_dt
              .checked_add_signed(chrono::TimeDelta::microseconds(us))
              .map(|dt| dt.format("%Y-%m-%d %H:%M:%S%.f").to_string())
          }
        }
        "TIMESTAMPTZ" if bytes.len() == 8 => {
          let us = i64::from_be_bytes(bytes.try_into().ok()?);
          if us == i64::MAX {
            Some("infinity".to_string())
          } else if us == i64::MIN {
            Some("-infinity".to_string())
          } else {
            epoch_dt
              .checked_add_signed(chrono::TimeDelta::microseconds(us))
              .map(|dt| {
                let utc = chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(dt, chrono::Utc);
                utc.format("%Y-%m-%d %H:%M:%S%.f%:z").to_string()
              })
          }
        }
        _ => None,
      }
    }
  }
}

fn decode_pg_cell_fallback(
  row: &sqlx::postgres::PgRow,
  idx: usize,
  name: &str,
) -> Result<serde_json::Value, String> {
  if let Ok(raw) = row.try_get_raw(idx) {
    let type_name = raw.type_info().name().to_ascii_uppercase();
    if matches!(type_name.as_str(), "DATE" | "TIMESTAMP" | "TIMESTAMPTZ") {
      if let Some(s) = decode_pg_temporal_safe(&raw, &type_name) {
        return Ok(serde_json::Value::String(s));
      }
      return Err(format!("PostgreSQL 列 {name} 含超出可表示范围的时间值，已阻止同步"));
    }
  }
  if let Ok(v) = row.try_get::<String, usize>(idx) {
    Ok(serde_json::Value::String(v))
  } else if let Ok(v) = row.try_get::<i64, usize>(idx) {
    Ok(serde_json::Value::Number(v.into()))
  } else if let Ok(v) = row.try_get::<i32, usize>(idx) {
    Ok(serde_json::Value::Number(v.into()))
  } else if let Ok(v) = row.try_get::<i16, usize>(idx) {
    Ok(serde_json::Value::Number(v.into()))
  } else if let Ok(v) = row.try_get::<chrono::NaiveTime, usize>(idx) {
    Ok(serde_json::Value::String(v.format("%H:%M:%S%.f").to_string()))
  } else if let Ok(v) = row.try_get::<rust_decimal::Decimal, usize>(idx) {
    Ok(serde_json::Value::String(v.to_string()))
  } else if let Ok(v) = row.try_get::<uuid::Uuid, usize>(idx) {
    Ok(serde_json::Value::String(v.to_string()))
  } else if let Ok(v) = row.try_get::<serde_json::Value, usize>(idx) {
    Ok(v)
  } else if let Ok(v) = row.try_get::<f64, usize>(idx) {
    serde_json::Number::from_f64(v)
      .map(serde_json::Value::Number)
      .ok_or_else(|| format!("列 {name} 含非有限浮点数，无法安全同步"))
  } else if let Ok(v) = row.try_get::<f32, usize>(idx) {
    serde_json::Number::from_f64(v as f64)
      .map(serde_json::Value::Number)
      .ok_or_else(|| format!("列 {name} 含非有限浮点数，无法安全同步"))
  } else if let Ok(v) = row.try_get::<bool, usize>(idx) {
    Ok(serde_json::Value::Bool(v))
  } else {
    Err(format!("无法无损解码 PostgreSQL 列 {name}，已阻止同步，避免错误写入 NULL"))
  }
}

fn postgres_rows_to_json(rows: Vec<sqlx::postgres::PgRow>) -> Result<Vec<serde_json::Value>, String> {
  let Some(first) = rows.first() else {
    return Ok(Vec::new());
  };
  let schema: Vec<(usize, String, PgColKind)> = first
    .columns()
    .iter()
    .map(|col| (col.ordinal(), col.name().to_string(), classify_pg_type(col.type_info().name())))
    .collect();

  let mut out = Vec::with_capacity(rows.len());
  for row in &rows {
    let mut map = serde_json::Map::new();
    for (idx, name, kind) in &schema {
      let raw = row.try_get_raw(*idx).map_err(|e| format!("读取列 {name} 失败: {e}"))?;
      let val = if raw.is_null() {
        serde_json::Value::Null
      } else {
        let fast = match kind {
          PgColKind::Text => row.try_get::<String, usize>(*idx).ok().map(serde_json::Value::String),
          PgColKind::Int8 => row.try_get::<i64, usize>(*idx).ok().map(|v| serde_json::Value::Number(v.into())),
          PgColKind::Int4 => row.try_get::<i32, usize>(*idx).ok().map(|v| serde_json::Value::Number(v.into())),
          PgColKind::Int2 => row.try_get::<i16, usize>(*idx).ok().map(|v| serde_json::Value::Number(v.into())),
          PgColKind::Date => decode_pg_temporal_safe(&raw, "DATE").map(serde_json::Value::String),
          PgColKind::Timestamp => decode_pg_temporal_safe(&raw, "TIMESTAMP").map(serde_json::Value::String),
          PgColKind::Timestamptz => decode_pg_temporal_safe(&raw, "TIMESTAMPTZ").map(serde_json::Value::String),
          PgColKind::Time => row
            .try_get::<chrono::NaiveTime, usize>(*idx)
            .ok()
            .map(|v| serde_json::Value::String(v.format("%H:%M:%S%.f").to_string())),
          PgColKind::Numeric => row
            .try_get::<rust_decimal::Decimal, usize>(*idx)
            .ok()
            .map(|v| serde_json::Value::String(v.to_string())),
          PgColKind::Uuid => row
            .try_get::<uuid::Uuid, usize>(*idx)
            .ok()
            .map(|v| serde_json::Value::String(v.to_string())),
          PgColKind::Json => row.try_get::<serde_json::Value, usize>(*idx).ok(),
          PgColKind::Float8 => match row.try_get::<f64, usize>(*idx) {
            Ok(v) => Some(
              serde_json::Number::from_f64(v)
                .map(serde_json::Value::Number)
                .ok_or_else(|| format!("列 {name} 含非有限浮点数，无法安全同步"))?,
            ),
            Err(_) => None,
          },
          PgColKind::Float4 => match row.try_get::<f32, usize>(*idx) {
            Ok(v) => Some(
              serde_json::Number::from_f64(v as f64)
                .map(serde_json::Value::Number)
                .ok_or_else(|| format!("列 {name} 含非有限浮点数，无法安全同步"))?,
            ),
            Err(_) => None,
          },
          PgColKind::Bool => row.try_get::<bool, usize>(*idx).ok().map(serde_json::Value::Bool),
          PgColKind::Other => None,
        };
        match fast {
          Some(v) => v,
          None => decode_pg_cell_fallback(row, *idx, name)?,
        }
      };
      map.insert(name.clone(), val);
    }
    out.push(serde_json::Value::Object(map));
  }
  Ok(out)
}

fn sqlite_rows_to_json(cfg: &ConnectionConfig, table: &str, limit: i64) -> Result<Vec<serde_json::Value>, String> {
  let conn = open_sqlite(cfg)?;
  let table = base_table_name(table);
  let sql = format!(
    "SELECT * FROM {} LIMIT {}",
    quote_ident(DbKind::Sqlite, table),
    limit
  );
  let mut stmt = conn.prepare(&sql).map_err(|e| format!("读取 SQLite 数据失败: {e}"))?;
  let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
  let mut rows = stmt
    .query([])
    .map_err(|e| format!("读取 SQLite 数据失败: {e}"))?;
  let mut out = Vec::new();
  while let Some(row) = rows.next().map_err(|e| format!("读取 SQLite 数据失败: {e}"))? {
    let mut map = serde_json::Map::new();
    for (i, name) in names.iter().enumerate() {
      let val = match row.get_ref(i).map_err(|e| format!("读取单元格失败: {e}"))? {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(n) => serde_json::Value::Number(n.into()),
        ValueRef::Real(f) => serde_json::Number::from_f64(f)
          .map(serde_json::Value::Number)
          .ok_or_else(|| format!("SQLite 列 {name} 含非有限浮点数，无法安全同步"))?,
        ValueRef::Text(t) => serde_json::Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(_) => return Err(format!("SQLite 列 {name} 含二进制数据，当前同步不支持无损搬运，已阻止同步")),
      };
      map.insert(name.clone(), val);
    }
    out.push(serde_json::Value::Object(map));
  }
  Ok(out)
}

/// 专供 SQL 全量导出使用：配合 PostgreSQL simple query (文本协议) 读取行数据，
/// 可无损兼容数组 (text[]/int[])、自定义 ENUM、bytea (\x...)、inet、interval、infinity 等所有 PG 类型。
fn postgres_export_rows_to_json(rows: Vec<sqlx::postgres::PgRow>) -> Result<Vec<serde_json::Value>, String> {
  let Some(first) = rows.first() else {
    return Ok(Vec::new());
  };
  let schema: Vec<(usize, String, PgColKind)> = first
    .columns()
    .iter()
    .map(|col| (col.ordinal(), col.name().to_string(), classify_pg_type(col.type_info().name())))
    .collect();

  let mut out = Vec::with_capacity(rows.len());
  for row in &rows {
    let mut map = serde_json::Map::new();
    for (idx, name, kind) in &schema {
      let raw = row.try_get_raw(*idx).map_err(|e| format!("读取列 {name} 失败: {e}"))?;
      let val = if raw.is_null() {
        serde_json::Value::Null
      } else if let Ok(text) = raw.as_str() {
        match kind {
          PgColKind::Bool => match text {
            "t" | "true" | "TRUE" | "1" => serde_json::Value::Bool(true),
            "f" | "false" | "FALSE" | "0" => serde_json::Value::Bool(false),
            _ => serde_json::Value::String(text.to_string()),
          },
          PgColKind::Int2 | PgColKind::Int4 | PgColKind::Int8 => text
            .parse::<i64>()
            .map(|n| serde_json::Value::Number(n.into()))
            .unwrap_or_else(|_| serde_json::Value::String(text.to_string())),
          PgColKind::Float4 | PgColKind::Float8 => text
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(serde_json::Value::Number)
            .unwrap_or_else(|| serde_json::Value::String(text.to_string())),
          _ => serde_json::Value::String(text.to_string()),
        }
      } else {
        decode_pg_cell_fallback(row, *idx, name)?
      };
      map.insert(name.clone(), val);
    }
    out.push(serde_json::Value::Object(map));
  }
  Ok(out)
}

/// 分页流式读取单表数据（供全库导出使用，避免单表 10 万行截断与内存暴涨）
pub(crate) async fn fetch_rows_page(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
  limit: i64,
  offset: i64,
) -> Result<Vec<serde_json::Value>, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, table_name) = mysql_table_ref_for_read(cfg, table, pool).await?;
      let sql = format!(
        "SELECT * FROM {} LIMIT {} OFFSET {}",
        mysql_table_ident(&database, &table_name),
        limit,
        offset
      );
      let rows = sqlx::query(&sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("读取 MySQL 数据失败: {e}"))?;
      mysql_rows_to_json(rows)
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let (schema, table_name) = split_qualified_table(table).unwrap_or(("public", table));
      let sql = format!(
        r#"SELECT * FROM "{}"."{}" LIMIT {} OFFSET {}"#,
        schema.replace('"', "\"\""),
        table_name.replace('"', "\"\""),
        limit,
        offset
      );
      // 使用 simple query (文本协议) 读取全量导出数据，兼容数组/ENUM/bytea/自定义类型
      let rows = sqlx::Executor::fetch_all(pool, sqlx::raw_sql(&sql))
        .await
        .map_err(|e| format!("读取 PostgreSQL 数据失败: {e}"))?;
      postgres_export_rows_to_json(rows)
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => {
      let cfg = cfg.clone();
      let table = table.to_string();
      tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let table = base_table_name(&table);
        let sql = format!(
          "SELECT * FROM {} LIMIT {} OFFSET {}",
          quote_ident(DbKind::Sqlite, table),
          limit,
          offset
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("读取 SQLite 数据失败: {e}"))?;
        let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let mut rows = stmt.query([]).map_err(|e| format!("读取 SQLite 数据失败: {e}"))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| format!("读取 SQLite 数据失败: {e}"))? {
          let mut map = serde_json::Map::new();
          for (i, name) in names.iter().enumerate() {
            let val = match row.get_ref(i).map_err(|e| format!("读取单元格失败: {e}"))? {
              ValueRef::Null => serde_json::Value::Null,
              ValueRef::Integer(n) => serde_json::Value::Number(n.into()),
              ValueRef::Real(f) => serde_json::Number::from_f64(f)
                .map(serde_json::Value::Number)
                .ok_or_else(|| format!("SQLite 列 {name} 含非有限浮点数，无法安全导出"))?,
              ValueRef::Text(t) => serde_json::Value::String(String::from_utf8_lossy(t).into_owned()),
              ValueRef::Blob(_) => serde_json::Value::Null,
            };
            map.insert(name.clone(), val);
          }
          out.push(serde_json::Value::Object(map));
        }
        Ok(out)
      })
      .await
      .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("连接类型与句柄不匹配".into()),
  }
}

#[cfg(test)]
pub(crate) async fn fetch_rows(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
) -> Result<Vec<serde_json::Value>, String> {
  fetch_rows_limited(cfg, handle, table, MAX_SYNC_ROWS).await
}

async fn fetch_sync_rows_raw(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
) -> Result<Vec<serde_json::Value>, String> {
  let rows = fetch_rows_limited(cfg, handle, table, MAX_SYNC_ROWS + 1).await?;
  if rows.len() > MAX_SYNC_ROWS as usize {
    return Err(format!("表 {table} 超过单表 {MAX_SYNC_ROWS} 行安全上限，已阻止同步；不会使用截断数据生成写入或删除计划"));
  }
  Ok(rows)
}

#[cfg(test)]
async fn fetch_sync_rows(cfg: &ConnectionConfig, handle: &SyncHandle, table: &str) -> Result<Vec<serde_json::Value>, String> {
  ensure_complete_rows(fetch_rows_limited(cfg, handle, table, MAX_SYNC_ROWS + 1).await?, table)
}

async fn fetch_rows_limited(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
  limit: i64,
) -> Result<Vec<serde_json::Value>, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, table_name) = mysql_table_ref_for_read(cfg, table, pool).await?;
      let sql = format!(
        "SELECT * FROM {} LIMIT {}",
        mysql_table_ident(&database, &table_name),
        limit
      );
      let rows = sqlx::query(&sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("读取 MySQL 数据失败: {e}"))?;
      mysql_rows_to_json(rows)
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let (schema, table_name) = split_qualified_table(table).unwrap_or(("public", table));
      let sql = format!(
        r#"SELECT * FROM "{}"."{}" LIMIT {}"#,
        schema.replace('"', "\"\""),
        table_name.replace('"', "\"\""),
        limit
      );
      let rows = sqlx::query(&sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("读取 PostgreSQL 数据失败: {e}"))?;
      postgres_rows_to_json(rows)
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => {
      let cfg = cfg.clone();
      let table = table.to_string();
      tokio::task::spawn_blocking(move || sqlite_rows_to_json(&cfg, &table, limit))
        .await
        .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("连接类型与句柄不匹配".into()),
  }
}

#[cfg(test)]
fn ensure_complete_rows(mut rows: Vec<serde_json::Value>, table: &str) -> Result<Vec<serde_json::Value>, String> {
  if rows.len() > MAX_SYNC_ROWS as usize {
    return Err(format!("表 {table} 超过单表 {MAX_SYNC_ROWS} 行安全上限，已阻止同步；不会使用截断数据生成写入或删除计划"));
  }
  rows.sort_by_cached_key(|row| row.to_string());
  Ok(rows)
}

/// 一次 JSON 序列化同时完成确定性排序与 SHA256 指纹更新（避免对每行序列化两遍）
fn sort_and_hash_rows(
  rows: Vec<serde_json::Value>,
  table: &str,
  fingerprint: &mut ring::digest::Context,
) -> Result<Vec<serde_json::Value>, String> {
  if rows.len() > MAX_SYNC_ROWS as usize {
    return Err(format!("表 {table} 超过单表 {MAX_SYNC_ROWS} 行安全上限，已阻止同步；不会使用截断数据生成写入或删除计划"));
  }
  let mut keyed: Vec<(String, serde_json::Value)> = rows
    .into_iter()
    .map(|row| {
      let key = serde_json::to_string(&row).map_err(|e| e.to_string())?;
      Ok((key, row))
    })
    .collect::<Result<Vec<_>, String>>()?;
  keyed.sort_by(|a, b| a.0.cmp(&b.0));
  fingerprint.update(&(keyed.len() as u64).to_le_bytes());
  let mut sorted = Vec::with_capacity(keyed.len());
  for (key, row) in keyed {
    fingerprint.update(&(key.len() as u64).to_le_bytes());
    fingerprint.update(key.as_bytes());
    sorted.push(row);
  }
  Ok(sorted)
}

/// 同步执行进度事件（通过 sync-progress 事件推送给前端）
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncProgress {
  /// start | table | sql | table-done | done
  phase: String,
  table: Option<String>,
  table_index: usize,
  total_tables: usize,
  sql_index: Option<usize>,
  total_sqls: Option<usize>,
  sql: Option<String>,
  ok: Option<bool>,
  message: Option<String>,
  /// table-done 阶段：无变化被跳过的表
  skipped: Option<bool>,
}

impl SyncProgress {
  fn new(phase: &str, total_tables: usize) -> Self {
    Self {
      phase: phase.to_string(),
      table: None,
      table_index: 0,
      total_tables,
      sql_index: None,
      total_sqls: None,
      sql: None,
      ok: None,
      message: None,
      skipped: None,
    }
  }
}

fn emit_progress(app: &tauri::AppHandle, p: SyncProgress) {
  let _ = app.emit("sync-progress", p);
}

/// SQL 压平为单行并截断，供进度日志展示
fn truncate_sql(sql: &str) -> String {
  let flat: String = sql
    .chars()
    .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
    .collect();
  let head: String = flat.chars().take(300).collect();
  if flat.chars().count() > 300 {
    format!("{head}…")
  } else {
    head
  }
}

/// 批量执行同步计划 SQL：MySQL/PostgreSQL 复用同一连接池逐条执行（报错时附带失败 SQL）；
/// SQLite 拼接后一次 execute_batch，避免逐条重开文件的开销；
/// progress = (AppHandle, 表名, 表序号, 总表数)，有值时逐条推送 sync-progress 事件
async fn execute_sql_batch(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  sqls: &[String],
  progress: Option<(&tauri::AppHandle, &str, usize, usize)>,
) -> Result<(), String> {
  let pending: Vec<&String> = sqls.iter().filter(|s| !s.trim().is_empty()).collect();
  if pending.is_empty() {
    return Ok(());
  }
  // 每条语句执行前推送进度
  let emit_sql = |idx: usize| {
    if let Some((app, table, ti, tt)) = progress {
      let mut p = SyncProgress::new("sql", tt);
      p.table = Some(table.to_string());
      p.table_index = ti;
      p.sql_index = Some(idx + 1);
      p.total_sqls = Some(pending.len());
      p.sql = Some(truncate_sql(pending[idx]));
      emit_progress(app, p);
    }
  };
  match cfg.kind {
    k if k.is_mysql_compatible() => {
      if let SyncHandle::MySql { pool, .. } = handle {
        let mut connection = pool.acquire().await.map_err(|e| format!("获取目标连接失败: {e}"))?;
        let ddl_count = pending.iter().take_while(|sql| {
          let sql = sql.trim_start().to_ascii_uppercase();
          sql.starts_with("CREATE ") || sql.starts_with("ALTER ")
        }).count();
        for (idx, sql) in pending.iter().take(ddl_count).enumerate() {
          emit_sql(idx);
          sqlx::query(sql.as_str())
            .execute(&mut *connection)
            .await
            .map_err(|e| format!("MySQL 结构同步失败，已执行的 DDL 无法回滚，请核对目标结构：{e}"))?;
        }
        let mut transaction = sqlx::Connection::begin(&mut *connection).await.map_err(|e| format!("开启事务失败: {e}"))?;
        for (idx, sql) in pending.iter().enumerate().skip(ddl_count) {
          emit_sql(idx);
          if let Err(error) = sqlx::query(sql.as_str()).execute(&mut *transaction).await {
            transaction.rollback().await.map_err(|e| format!("写入失败: {error}；回滚失败: {e}，请人工核对目标数据"))?;
            return Err(format!("数据事务已回滚；MySQL DDL 不在回滚范围内：{error}"));
          }
        }
        transaction.commit().await.map_err(|e| format!("提交失败，提交状态未知，请核对目标数据后重新预览: {e}"))?;
        Ok(())
      } else {
        Err("连接类型错误".into())
      }
    }
    DbKind::Postgres => {
      if let SyncHandle::Postgres { pool, .. } = handle {
        let mut transaction = pool.begin().await.map_err(|e| format!("开启事务失败: {e}"))?;
        for (idx, sql) in pending.iter().enumerate() {
          emit_sql(idx);
          if let Err(error) = sqlx::query(sql.as_str()).execute(&mut *transaction).await {
            transaction.rollback().await.map_err(|e| format!("执行失败: {error}；回滚失败: {e}"))?;
            return Err(format!("单表事务已回滚: {error}"));
          }
        }
        transaction.commit().await.map_err(|e| format!("提交失败，提交状态未知，请重新预览: {e}"))?;
        Ok(())
      } else {
        Err("连接类型错误".into())
      }
    }
    DbKind::Sqlite => {
      let cfg = cfg.clone();
      let stmts: Vec<String> = pending.iter().map(|s| (*s).clone()).collect();
      let app2 = progress.map(|(app, _, _, _)| app.clone());
      let meta = progress.map(|(_, t, i, n)| (t.to_string(), i, n));
      tokio::task::spawn_blocking(move || {
        let mut conn = open_sqlite(&cfg)?;
        conn.pragma_update(None, "foreign_keys", "ON").map_err(|e| format!("开启外键检查失败: {e}"))?;
        let transaction = conn.transaction().map_err(|e| format!("开启事务失败: {e}"))?;
        // 同一连接上逐条 execute_batch：既保留一次开文件的性能，又能逐条推送进度
        for (idx, sql) in stmts.iter().enumerate() {
          if let (Some(app), Some((table, ti, tt))) = (&app2, &meta) {
            let mut p = SyncProgress::new("sql", *tt);
            p.table = Some(table.clone());
            p.table_index = *ti;
            p.sql_index = Some(idx + 1);
            p.total_sqls = Some(stmts.len());
            p.sql = Some(truncate_sql(sql));
            emit_progress(app, p);
          }
          transaction
            .execute_batch(sql)
            .map_err(|e| format!("单表事务执行失败，将回滚: {e}"))?;
        }
        transaction.commit().map_err(|e| format!("提交事务失败: {e}"))?;
        Ok(())
      })
      .await
      .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    other => Err(format!("{} 不支持该操作", other.display_name())),
  }
}

/// 生成一批 INSERT / UPSERT 语句（不执行），用于预览或批量执行
pub(crate) fn generate_insert_sql(
  target: &ConnectionConfig,
  table: &str,
  rows: &[serde_json::Value],
  pk: &[String],
) -> Result<Vec<String>, String> {
  let refs: Vec<&serde_json::Value> = rows.iter().collect();
  generate_insert_sql_refs(target, table, &refs, pk)
}

fn generate_insert_sql_refs(
  target: &ConnectionConfig,
  table: &str,
  rows: &[&serde_json::Value],
  pk: &[String],
) -> Result<Vec<String>, String> {
  if rows.is_empty() {
    return Ok(vec![]);
  }
  let cols: Vec<String> = rows[0]
    .as_object()
    .map(|o| o.keys().cloned().collect())
    .unwrap_or_default();
  if cols.is_empty() {
    return Err("数据行缺少列名".into());
  }

  let col_sql = cols
    .iter()
    .map(|c| quote_ident(target.kind, c))
    .collect::<Vec<_>>()
    .join(", ");
  let pk_sql = pk
    .iter()
    .map(|c| quote_ident(target.kind, c))
    .collect::<Vec<_>>()
    .join(", ");
  let table_ident = table_ident_for_write(target, table)?;

  let prefix = if target.kind == DbKind::Sqlite {
    format!("INSERT OR REPLACE INTO {} ({}) VALUES ", table_ident, col_sql)
  } else {
    format!("INSERT INTO {} ({}) VALUES ", table_ident, col_sql)
  };
  let suffix = if target.kind.is_mysql_compatible() && !pk_sql.is_empty() {
    let updates = cols
      .iter()
      .map(|c| format!("{} = VALUES({})", quote_ident(target.kind, c), quote_ident(target.kind, c)))
      .collect::<Vec<_>>()
      .join(", ");
    format!(" ON DUPLICATE KEY UPDATE {updates};")
  } else if target.kind == DbKind::Postgres && !pk_sql.is_empty() {
    let updates = cols
      .iter()
      .map(|c| format!("{} = EXCLUDED.{}", quote_ident(target.kind, c), quote_ident(target.kind, c)))
      .collect::<Vec<_>>()
      .join(", ");
    format!(" ON CONFLICT ({pk_sql}) DO UPDATE SET {updates};")
  } else {
    ";".to_string()
  };

  let mut sqls = Vec::with_capacity((rows.len() + INSERT_CHUNK_SIZE - 1) / INSERT_CHUNK_SIZE);
  for chunk in rows.chunks(INSERT_CHUNK_SIZE) {
    let mut sql = String::with_capacity(prefix.len() + suffix.len() + chunk.len() * cols.len() * 12);
    sql.push_str(&prefix);

    for (row_idx, row) in chunk.iter().enumerate() {
      if row_idx > 0 {
        sql.push_str(", ");
      }
      sql.push('(');
      let obj = row.as_object();
      for (col_idx, c) in cols.iter().enumerate() {
        if col_idx > 0 {
          sql.push_str(", ");
        }
        match obj.and_then(|o| o.get(c)) {
          Some(v) => push_sql_literal(&mut sql, v, target.kind),
          None => sql.push_str("NULL"),
        }
      }
      sql.push(')');
    }

    sql.push_str(&suffix);
    sqls.push(sql);
  }
  Ok(sqls)
}

fn apply_sync_target_database(mut target: ConnectionConfig, config: &SyncConfig) -> ConnectionConfig {
  if let Some(database) = config.target_database.as_ref().map(|db| db.trim()).filter(|db| !db.is_empty()) {
    target.database = database.to_string();
  }
  target
}

fn sync_data_enabled(config: &SyncConfig) -> bool {
  config.sync_mode != "structure"
}

fn connection_identity(config: &ConnectionConfig) -> serde_json::Value {
  serde_json::json!({
    "id": config.id,
    "kind": config.kind,
    "host": config.host,
    "port": config.port.or(config.kind.default_port()),
    "database": config.database,
    "username": config.username,
    "ssh": config.ssh.as_ref().filter(|ssh| ssh.enabled).map(|ssh| (&ssh.host, ssh.port, &ssh.user)),
  })
}

fn validate_sync_config(source: &ConnectionConfig, target: &ConnectionConfig, config: &SyncConfig) -> Result<(), String> {
  if !["structure", "data", "structureAndData"].contains(&config.sync_mode.as_str()) {
    return Err("无效的同步模式".into());
  }
  if config.tables.is_empty() || config.tables.iter().any(|table| table.trim().is_empty()) {
    return Err("请至少选择一张有效的源表".into());
  }
  let mut names = HashSet::new();
  for table in &config.tables {
    if !names.insert(base_table_name(table)) {
      return Err(format!("多张源表映射到同一个目标表 {}，请拆分同步任务", base_table_name(table)));
    }
  }
  let syncable = |k: DbKind| k.is_mysql_compatible() || matches!(k, DbKind::Postgres | DbKind::Sqlite);
  if !syncable(source.kind) || !syncable(target.kind) {
    return Err("同步当前支持 MySQL / MariaDB / TiDB / OceanBase / PostgreSQL / SQLite".into());
  }
  if target.read_only == Some(true) {
    return Err("目标连接处于只读模式，禁止作为数据同步目标".into());
  }
  let same_endpoint = source.kind == target.kind
    && source.host.trim().eq_ignore_ascii_case(target.host.trim())
    && source.port.or(source.kind.default_port()) == target.port.or(target.kind.default_port())
    && source.ssh.as_ref().filter(|ssh| ssh.enabled).map(|ssh| (&ssh.host, ssh.port, &ssh.user))
      == target.ssh.as_ref().filter(|ssh| ssh.enabled).map(|ssh| (&ssh.host, ssh.port, &ssh.user));
  let same_database = if source.kind == DbKind::Sqlite && target.kind == DbKind::Sqlite {
    let source_path = std::fs::canonicalize(&source.database).map_err(|e| format!("源 SQLite 文件无效: {e}"))?;
    match std::fs::metadata(&target.database) {
      Ok(_) => same_file::is_same_file(source_path, &target.database).map_err(|error| format!("校验目标文件失败: {error}"))?,
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
      Err(error) => return Err(format!("校验目标文件失败: {error}")),
    }
  } else {
    let database = target.database.trim();
    same_endpoint && config.tables.iter().any(|table| {
      let source_database = if source.database.trim().is_empty() {
        split_qualified_table(table).map(|(database, _)| database).unwrap_or("")
      } else { source.database.trim() };
      database == source_database
    })
  };
  if same_database {
    return Err("源和目标指向同一个数据库，已阻止自同步；请检查连接地址和目标数据库".into());
  }
  if config.sync_mode == "structure" && config.truncate_target {
    return Err("仅结构同步不能启用清空目标数据".into());
  }
  if sync_data_enabled(config) && !config.truncate_target
    && !config.insert_new && !config.update_changed && !config.delete_extra {
    return Err("请至少启用一项数据操作".into());
  }
  Ok(())
}

// ──────────────────────────────────────────────────────────────────────────────
// Tauri 命令：配置保存 + 执行同步
// ──────────────────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn sync_list(state: tauri::State<'_, StoreState>) -> Result<Vec<SyncConfig>, String> {
  state.sync_list()
}

#[tauri::command]
pub fn sync_upsert(
  state: tauri::State<'_, StoreState>,
  config: SyncConfig,
) -> Result<SyncConfig, String> {
  if config.name.trim().is_empty() {
    return Err("请填写配置名称".into());
  }
  let source = state.get(&config.source_id)?.ok_or_else(|| "找不到源连接".to_string())?;
  let target = state.get(&config.target_id)?.ok_or_else(|| "找不到目标连接".to_string())?;
  validate_sync_config(&source, &apply_sync_target_database(target, &config), &config)?;
  state.sync_upsert(&config)
}

#[tauri::command]
pub fn sync_delete(state: tauri::State<'_, StoreState>, id: String) -> Result<(), String> {
  state.sync_delete(&id)
}

#[tauri::command]
pub async fn sync_run(
  app: tauri::AppHandle,
  state: tauri::State<'_, StoreState>,
  pools: tauri::State<'_, PoolManager>,
  config: SyncConfig,
  expected_preview: Vec<SyncPreview>,
  confirm_destructive: bool,
) -> Result<SyncReport, String> {
  let _guard = SyncRunGuard::acquire()?;
  let started_at = chrono::Utc::now().to_rfc3339();
  let overall = Instant::now();
  let source = state
    .get(&config.source_id)?
    .ok_or_else(|| "找不到源连接，请先保存连接".to_string())?;
  let target = state
    .get(&config.target_id)?
    .ok_or_else(|| "找不到目标连接，请先保存连接".to_string())?;
  let target = apply_sync_target_database(target, &config);
  validate_sync_config(&source, &target, &config)?;

  let (src, tgt) = tokio::try_join!(
    open_handle_pooled(&pools, &source),
    open_handle_pooled(&pools, &target),
  )?;
  let plans = build_all_table_plans(
    &source,
    &target,
    &config,
    &src,
    &tgt,
    Some(&app),
    PlanProgressMode::Preflight,
    true,
  )
  .await?;
  if SYNC_CANCELLED.load(Ordering::Acquire) {
    return Err("同步任务已取消（尚未写入任何表）".into());
  }
  validate_preview(&plans, &expected_preview, confirm_destructive)?;
  let mut results = Vec::new();
  let mut skipped_tables = 0usize;
  let mut cancelled = false;

  let total_tables = plans.len();
  emit_progress(&app, SyncProgress::new("start", total_tables));

  for (idx, plan) in plans.iter().enumerate() {
    if SYNC_CANCELLED.load(Ordering::Acquire) {
      cancelled = true;
      break;
    }
    let table = &plan.table;
    let start = Instant::now();
    let mut item = SyncTableResult {
      table: table.clone(),
      ok: false,
      message: String::new(),
      rows_synced: 0,
      duration_ms: 0,
    };

    // 表开始：前端展示「对比数据、生成执行计划」阶段
    let mut p = SyncProgress::new("table", total_tables);
    p.table = Some(table.clone());
    p.table_index = idx;
    p.message = Some("执行已校验的同步计划…".to_string());
    emit_progress(&app, p);

    let outcome = async {
      // 大表 Keyset 流式同步路径：先执行结构 DDL，再按主键游标与字节预算分块流式写入
      if plan.streaming {
        let ddl_sqls: Vec<String> = plan
          .all_sql
          .iter()
          .take_while(|sql| {
            let u = sql.trim_start().to_ascii_uppercase();
            u.starts_with("CREATE ") || u.starts_with("ALTER ")
          })
          .cloned()
          .collect();
        if !ddl_sqls.is_empty() {
          execute_sql_batch(&target, &tgt, &ddl_sqls, Some((&app, table.as_str(), idx, total_tables)))
            .await?;
        }
        let target_table = if target.kind == DbKind::Postgres { base_table_name(table) } else { table.as_str() };
        let stream_stats = run_streaming_table_sync(
          &source,
          &target,
          &config,
          table,
          target_table,
          &src,
          &tgt,
          &plan.streaming_pk,
          !plan.will_create_table,
          STREAM_MEMORY_BUDGET_BYTES,
          StreamingMode::Execute {
            progress: Some((&app, table.as_str(), idx, total_tables)),
            check_cancel: true,
          },
        )
        .await?;
        let total_changed = stream_stats.new_rows + stream_stats.updated_rows + stream_stats.deleted_rows;
        let skipped = ddl_sqls.is_empty() && total_changed == 0;
        return Ok((total_changed, skipped));
      }

      // 与预览同一代码路径生成计划，保证「所见即所得」
      // 无任何变化：直接跳过，不进入执行阶段（也不推送 sql 进度）
      if plan.all_sql.iter().all(|s| s.trim().is_empty()) {
        return Ok((0usize, true));
      }
      execute_sql_batch(&target, &tgt, &plan.all_sql, Some((&app, table.as_str(), idx, total_tables)))
        .await?;
      Ok((plan.new_rows + plan.updated_rows + plan.deleted_rows, false))
    }
    .await;

    let mut item_skipped = false;
    match outcome {
      Ok((n, skipped)) => {
        item.ok = true;
        item.rows_synced = n;
        item_skipped = skipped;
        item.message = if skipped {
          skipped_tables += 1;
          "跳过（无变化）".to_string()
        } else if !sync_data_enabled(&config) {
          "结构同步完成".to_string()
        } else {
          "同步完成".to_string()
        };
      }
      Err(e) => item.message = e,
    }
    item.duration_ms = start.elapsed().as_millis();

    // 表完成：推送结果供前端日志展示
    let mut p = SyncProgress::new("table-done", total_tables);
    p.table = Some(table.clone());
    p.table_index = idx;
    p.ok = Some(item.ok);
    p.skipped = Some(item_skipped);
    p.message = Some(format!("{}（{} ms，{} 行）", item.message, item.duration_ms, item.rows_synced));
    emit_progress(&app, p);

    let failed = !item.ok;
    results.push(item);
    if failed { break; }
  }

  emit_progress(&app, SyncProgress::new("done", total_tables));

  let success_tables = results.iter().filter(|r| r.ok).count();
  let report = SyncReport {
    total_tables,
    not_run_tables: total_tables - results.len(),
    success_tables,
    failed_tables: results.len() - success_tables,
    skipped_tables,
    cancelled,
    results,
    started_at,
    duration_ms: overall.elapsed().as_millis(),
  };

  let history = SyncHistoryEntry {
    id: uuid::Uuid::new_v4().to_string(),
    config_id: config.id.clone(),
    config_name: if config.name.trim().is_empty() {
      "未命名同步".into()
    } else {
      config.name.clone()
    },
    source_name: source.name.clone(),
    target_name: if target.database.trim().is_empty() {
      target.name.clone()
    } else {
      format!("{} / {}", target.name, target.database.trim())
    },
    tables: config.tables.clone(),
    report: report.clone(),
  };
  let _ = state.sync_history_add(&history);

  // 同步操作同时记入目标库的分库审计日志
  let sync_rows: usize = report.results.iter().map(|r| r.rows_synced).sum();
  let sync_ok = report.failed_tables == 0 && !report.cancelled;
  let sync_err = report
    .results
    .iter()
    .find(|r| !r.ok)
    .map(|r| format!("{}: {}", r.table, r.message));
  let _ = state.sql_history_add(&crate::model::SqlHistoryEntry {
    conn_id: target.id.clone(),
    conn_name: target.name.clone(),
    db_kind: target.kind.as_str().to_string(),
    database: target.database.clone(),
    action: "sync".to_string(),
    sql: format!(
      "[SYNC] {} -> {} ({}) | tables: {} | ok: {}/{} | skipped: {} | rows: {}",
      source.name,
      target.name,
      config.sync_mode,
      config.tables.join(", "),
      report.success_tables,
      report.total_tables,
      report.skipped_tables,
      sync_rows
    ),
    ok: sync_ok,
    duration_ms: report.duration_ms as u64,
    row_count: sync_rows,
    error: sync_err,
    ..Default::default()
  });

  Ok(report)
}

#[tauri::command]
pub fn sync_history_list(
  state: tauri::State<'_, StoreState>,
  limit: Option<usize>,
) -> Result<Vec<SyncHistoryEntry>, String> {
  state.sync_history_list(limit)
}

#[tauri::command]
pub fn sync_history_clear(state: tauri::State<'_, StoreState>) -> Result<(), String> {
  state.sync_history_clear()
}

/// 定时自动同步无人值守执行入口（复用完整安全边界、并发锁、按表事务与历史记录）
pub(crate) async fn execute_scheduled_sync(
  store: &StoreState,
  config: &SyncConfig,
  schedule_name: &str,
  allow_destructive: bool,
) -> Result<SyncReport, String> {
  let _guard = SyncRunGuard::acquire()?;
  let started_at = chrono::Utc::now().to_rfc3339();
  let overall = Instant::now();
  let source = store
    .get(&config.source_id)?
    .ok_or_else(|| "找不到源连接，请检查连接配置".to_string())?;
  let target = store
    .get(&config.target_id)?
    .ok_or_else(|| "找不到目标连接，请检查连接配置".to_string())?;
  let target = apply_sync_target_database(target, config);
  validate_sync_config(&source, &target, config)?;

  let (src, tgt) = tokio::try_join!(open_handle(&source), open_handle(&target))?;
  let plans = build_all_table_plans(
    &source,
    &target,
    config,
    &src,
    &tgt,
    None,
    PlanProgressMode::None,
    true,
  )
  .await?;
  if plans.iter().any(|plan| !plan.warnings.is_empty()) && !allow_destructive {
    return Err("本次同步计划包含结构变更或删除/清空等风险操作，但该自动任务未勾选风险授权，已安全中止".into());
  }

  let mut results = Vec::new();
  let mut skipped_tables = 0usize;
  let mut cancelled = false;
  let total_tables = plans.len();

  for plan in &plans {
    if SYNC_CANCELLED.load(Ordering::Acquire) {
      cancelled = true;
      break;
    }
    let table = &plan.table;
    let start = Instant::now();
    let mut item = SyncTableResult {
      table: table.clone(),
      ok: false,
      message: String::new(),
      rows_synced: 0,
      duration_ms: 0,
    };

    let outcome = async {
      if plan.streaming {
        let ddl_sqls: Vec<String> = plan
          .all_sql
          .iter()
          .take_while(|sql| {
            let u = sql.trim_start().to_ascii_uppercase();
            u.starts_with("CREATE ") || u.starts_with("ALTER ")
          })
          .cloned()
          .collect();
        if !ddl_sqls.is_empty() {
          execute_sql_batch(&target, &tgt, &ddl_sqls, None).await?;
        }
        let target_table = if target.kind == DbKind::Postgres { base_table_name(table) } else { table.as_str() };
        let stream_stats = run_streaming_table_sync(
          &source,
          &target,
          config,
          table,
          target_table,
          &src,
          &tgt,
          &plan.streaming_pk,
          !plan.will_create_table,
          STREAM_MEMORY_BUDGET_BYTES,
          StreamingMode::Execute {
            progress: None,
            check_cancel: true,
          },
        )
        .await?;
        let total_changed = stream_stats.new_rows + stream_stats.updated_rows + stream_stats.deleted_rows;
        let skipped = ddl_sqls.is_empty() && total_changed == 0;
        return Ok((total_changed, skipped));
      }
      if plan.all_sql.iter().all(|s| s.trim().is_empty()) {
        return Ok((0usize, true));
      }
      execute_sql_batch(&target, &tgt, &plan.all_sql, None).await?;
      Ok((plan.new_rows + plan.updated_rows + plan.deleted_rows, false))
    }
    .await;

    match outcome {
      Ok((n, skipped)) => {
        item.ok = true;
        item.rows_synced = n;
        item.message = if skipped {
          skipped_tables += 1;
          "跳过（无变化）".to_string()
        } else if !sync_data_enabled(config) {
          "结构同步完成".to_string()
        } else {
          "同步完成".to_string()
        };
      }
      Err(e) => item.message = e,
    }
    item.duration_ms = start.elapsed().as_millis();
    let failed = !item.ok;
    results.push(item);
    if failed {
      break;
    }
  }

  let success_tables = results.iter().filter(|r| r.ok).count();
  let report = SyncReport {
    total_tables,
    not_run_tables: total_tables - results.len(),
    success_tables,
    failed_tables: results.len() - success_tables,
    skipped_tables,
    cancelled,
    results,
    started_at,
    duration_ms: overall.elapsed().as_millis(),
  };

  let cfg_label = if config.name.trim().is_empty() {
    "未命名同步"
  } else {
    config.name.trim()
  };
  let sched_label = if schedule_name.trim().is_empty() {
    format!("[自动] {cfg_label}")
  } else {
    format!("[自动] {} · {cfg_label}", schedule_name.trim())
  };
  let history = SyncHistoryEntry {
    id: uuid::Uuid::new_v4().to_string(),
    config_id: config.id.clone(),
    config_name: sched_label,
    source_name: source.name.clone(),
    target_name: if target.database.trim().is_empty() {
      target.name.clone()
    } else {
      format!("{} / {}", target.name, target.database.trim())
    },
    tables: config.tables.clone(),
    report: report.clone(),
  };
  let _ = store.sync_history_add(&history);

  Ok(report)
}

// ──────────────────────────────────────────────────────────────────────────────
// 数据对比：按主键匹配源/目标数据，按选项生成 INSERT / UPDATE / DELETE
// ──────────────────────────────────────────────────────────────────────────────

/// 数据同步选项开关（对齐 Navicat 数据同步）
struct DataSyncOpts {
  /// 插入新增行（主键在目标不存在）
  insert_new: bool,
  /// 更新值不一致的存量行
  update_changed: bool,
  /// 删除目标表中源表没有的多余行
  delete_extra: bool,
}

struct SyncSqlResult {
  sqls: Vec<String>,
  new_rows: usize,
  updated_rows: usize,
  deleted_rows: usize,
  unchanged_rows: usize,
}

/// 主键值拼接为对比 key
fn pk_key_of(pk: &[String], obj: &serde_json::Map<String, serde_json::Value>) -> String {
  if pk.len() == 1 {
    return serde_json::to_string(&[obj.get(&pk[0])]).unwrap();
  }
  serde_json::to_string(&pk.iter().map(|key| obj.get(key)).collect::<Vec<_>>()).unwrap()
}

#[cfg(test)]
fn validate_row_keys(rows: &[serde_json::Value], pk: &[String], side: &str) -> Result<(), String> {
  if pk.is_empty() { return Err("差异同步必须具备主键".into()); }
  let mut keys = HashSet::with_capacity(rows.len());
  for row in rows {
    let obj = row.as_object().ok_or_else(|| format!("{side}存在无效数据行"))?;
    if pk.iter().any(|key| obj.get(key).map_or(true, |value| value.is_null())) {
      return Err(format!("{side}主键缺失或为空，已阻止不安全的差异同步"));
    }
    if !keys.insert(pk_key_of(pk, obj)) {
      return Err(format!("{side}存在重复匹配键，无法安全同步"));
    }
  }
  Ok(())
}

/// 按主键生成分批 DELETE：单列主键用 IN (...)，复合主键用行值 IN ((...), ...)
fn generate_delete_sql(
  target: &ConnectionConfig,
  table: &str,
  pk: &[String],
  rows: &[&serde_json::Value],
) -> Result<Vec<String>, String> {
  if rows.is_empty() || pk.is_empty() {
    return Ok(vec![]);
  }
  let tbl = table_ident_for_write(target, table)?;
  let lit = |r: &&serde_json::Value, k: &String| {
    r.as_object()
      .and_then(|o| o.get(k))
      .map(|v| sql_literal(v, target.kind))
      .unwrap_or_else(|| "NULL".to_string())
  };
  let mut sqls = Vec::new();
  for chunk in rows.chunks(INSERT_CHUNK_SIZE) {
    if pk.len() == 1 {
      let vals = chunk.iter().map(|r| lit(r, &pk[0])).collect::<Vec<_>>().join(", ");
      sqls.push(format!(
        "DELETE FROM {} WHERE {} IN ({});",
        tbl,
        quote_ident(target.kind, &pk[0]),
        vals
      ));
    } else {
      let cols = pk
        .iter()
        .map(|k| quote_ident(target.kind, k))
        .collect::<Vec<_>>()
        .join(", ");
      let tuples = chunk
        .iter()
        .map(|r| format!("({})", pk.iter().map(|k| lit(r, k)).collect::<Vec<_>>().join(", ")))
        .collect::<Vec<_>>()
        .join(", ");
      sqls.push(format!("DELETE FROM {} WHERE ({}) IN ({});", tbl, cols, tuples));
    }
  }
  Ok(sqls)
}

/// 对比源行与目标行，按主键匹配，按选项生成 SQL：
/// - 目标无此 PK → INSERT（新增，分批）
/// - 目标有此 PK 但值不同 → UPDATE（变化）
/// - 目标有此 PK 而源没有 → DELETE（多余，可选）
/// - 目标有此 PK 且值相同 → 跳过
fn generate_data_sql(
  target: &ConnectionConfig,
  table: &str,
  source_rows: &[serde_json::Value],
  target_rows: &[serde_json::Value],
  pk: &[String],
  opts: &DataSyncOpts,
) -> Result<SyncSqlResult, String> {
  if pk.is_empty() {
    return Err("差异同步必须具备主键".into());
  }

  // 单遍校验目标表主键并建立索引（避免重复计算 pk_key_of 多次）
  let mut target_map: HashMap<String, usize> = HashMap::with_capacity(target_rows.len());
  for (idx, row) in target_rows.iter().enumerate() {
    let obj = row.as_object().ok_or_else(|| "目标表存在无效数据行".to_string())?;
    if pk.iter().any(|key| obj.get(key).map_or(true, |value| value.is_null())) {
      return Err("目标表主键缺失或为空，已阻止不安全的差异同步".into());
    }
    let key = pk_key_of(pk, obj);
    if target_map.insert(key, idx).is_some() {
      return Err("目标表存在重复匹配键，无法安全同步".into());
    }
  }

  let mut result = SyncSqlResult {
    sqls: vec![],
    new_rows: 0,
    updated_rows: 0,
    deleted_rows: 0,
    unchanged_rows: 0,
  };
  if source_rows.is_empty() && target_rows.is_empty() {
    return Ok(result);
  }
  let cols: Vec<String> = source_rows
    .first()
    .or_else(|| target_rows.first())
    .and_then(|r| r.as_object())
    .map(|o| o.keys().cloned().collect())
    .unwrap_or_default();
  if cols.is_empty() {
    return Err("数据行缺少列名".into());
  }
  let quoted_cols: Vec<String> = cols.iter().map(|c| quote_ident(target.kind, c)).collect();
  let quoted_pks: Vec<String> = pk.iter().map(|k| quote_ident(target.kind, k)).collect();
  let table_ident = table_ident_for_write(target, table)?;

  let mut seen_source: HashSet<String> = HashSet::with_capacity(source_rows.len());
  let mut target_matched = vec![false; target_rows.len()];
  let mut insert_rows: Vec<&serde_json::Value> = Vec::new();
  let mut update_sqls: Vec<String> = Vec::new();

  for row in source_rows {
    let obj = row.as_object().ok_or_else(|| "源表存在无效数据行".to_string())?;
    if pk.iter().any(|key| obj.get(key).map_or(true, |value| value.is_null())) {
      return Err("源表主键缺失或为空，已阻止不安全的差异同步".into());
    }
    let pk_key = pk_key_of(pk, obj);
    let target_idx = target_map.get(&pk_key).copied();
    if !seen_source.insert(pk_key) {
      return Err("源表存在重复匹配键，无法安全同步".into());
    }

    match target_idx {
      Some(t_idx) => {
        target_matched[t_idx] = true;
        let target_obj = target_rows[t_idx].as_object().unwrap();
        let mut set_buf = String::new();
        let mut changed_count = 0usize;
        for (col_idx, col) in cols.iter().enumerate() {
          let src_val = obj.get(col).unwrap_or(&serde_json::Value::Null);
          let tgt_val = target_obj.get(col).unwrap_or(&serde_json::Value::Null);
          if src_val != tgt_val {
            if opts.update_changed {
              if changed_count > 0 {
                set_buf.push_str(", ");
              }
              set_buf.push_str(&quoted_cols[col_idx]);
              set_buf.push_str(" = ");
              push_sql_literal(&mut set_buf, src_val, target.kind);
            }
            changed_count += 1;
          }
        }
        if changed_count == 0 {
          result.unchanged_rows += 1;
        } else if opts.update_changed {
          result.updated_rows += 1;
          let mut sql = String::with_capacity(table_ident.len() + set_buf.len() + 64);
          sql.push_str("UPDATE ");
          sql.push_str(&table_ident);
          sql.push_str(" SET ");
          sql.push_str(&set_buf);
          sql.push_str(" WHERE ");
          for (pk_i, k) in pk.iter().enumerate() {
            if pk_i > 0 {
              sql.push_str(" AND ");
            }
            sql.push_str(&quoted_pks[pk_i]);
            sql.push_str(" = ");
            let v = obj.get(k).unwrap_or(&serde_json::Value::Null);
            push_sql_literal(&mut sql, v, target.kind);
          }
          sql.push(';');
          update_sqls.push(sql);
        }
      }
      None => {
        if opts.insert_new {
          result.new_rows += 1;
          insert_rows.push(row);
        }
      }
    }
  }

  // 多余行：目标有而源没有（保持 target_rows 确定性顺序）
  let extra_rows: Vec<&serde_json::Value> = if opts.delete_extra {
    target_rows
      .iter()
      .enumerate()
      .filter_map(|(idx, r)| if !target_matched[idx] { Some(r) } else { None })
      .collect()
  } else {
    Vec::new()
  };
  result.deleted_rows = extra_rows.len();

  result.sqls = if insert_rows.is_empty() {
    vec![]
  } else {
    generate_insert_sql_refs(target, table, &insert_rows, &[])?
  };
  result.sqls.extend(update_sqls);
  if opts.delete_extra {
    result.sqls.extend(generate_delete_sql(target, table, pk, &extra_rows)?);
  }
  Ok(result)
}

// ──────────────────────────────────────────────────────────────────────────────
// SQL 预览：生成所有待执行 SQL（DDL + DELETE + INSERT + UPDATE），用户确认后执行
// ──────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncPreview {
  pub table: String,
  /// 所有待执行的 SQL 语句（按执行顺序）
  pub all_sql: Vec<String>,
  /// 目标表是否将新建
  pub will_create_table: bool,
  /// 目标表存量行数（表不存在为 0）
  pub target_row_count: i64,
  /// 源表行数
  pub source_row_count: usize,
  /// 新增行数
  pub new_rows: usize,
  /// 更新行数（存量不一致）
  pub updated_rows: usize,
  /// 删除行数（目标多余行）
  pub deleted_rows: usize,
  /// 未变化行数
  pub unchanged_rows: usize,
  pub warnings: Vec<String>,
  pub fingerprint: String,
  /// 是否启用大表 Keyset 主键游标流式同步（超过 10 万行时自动启用，all_sql 仅保留前 120 条示例）
  #[serde(default)]
  pub streaming: bool,
  /// 流式同步使用的主键游标列
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub streaming_pk: Vec<String>,
}

fn validate_preview(plans: &[SyncPreview], expected: &[SyncPreview], confirm_destructive: bool) -> Result<(), String> {
  if plans != expected {
    return Err("预览已过期：源数据、目标数据或结构已变化。未执行任何写入，请重新预览并确认".into());
  }
  if plans.iter().any(|plan| !plan.warnings.is_empty()) && !confirm_destructive {
    return Err("请先确认预览中的风险提示后再执行".into());
  }
  Ok(())
}

/// 统计目标表已有行数
async fn count_target_rows(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
) -> Result<i64, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, table_name) = mysql_table_ref_for_read(cfg, table, pool).await?;
      let sql = format!("SELECT COUNT(*) FROM {}", mysql_table_ident(&database, &table_name));
      sqlx::query_scalar(&sql)
        .fetch_one(pool)
        .await
        .map_err(|e| format!("统计 MySQL 行数失败: {e}"))
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let sql = format!(
        r#"SELECT COUNT(*) FROM "{}"."{}""#,
        "public",
        base_table_name(table).replace('"', "\"\"")
      );
      sqlx::query_scalar(&sql)
        .fetch_one(pool)
        .await
        .map_err(|e| format!("统计 PostgreSQL 行数失败: {e}"))
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => {
      let cfg = cfg.clone();
      let table = base_table_name(table).to_string();
      tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let sql = format!("SELECT COUNT(*) FROM {}", quote_ident(DbKind::Sqlite, &table));
        conn
          .query_row(&sql, [], |row| row.get(0))
          .map_err(|e| format!("统计 SQLite 行数失败: {e}"))
      })
      .await
      .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("连接类型与句柄不匹配".into()),
  }
}

/// 快速判断目标表是否非空（LIMIT 1，避免全表 COUNT(*) 扫描）
async fn target_has_any_row(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
) -> Result<bool, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, table_name) = mysql_table_ref_for_read(cfg, table, pool).await?;
      let sql = format!("SELECT 1 FROM {} LIMIT 1", mysql_table_ident(&database, &table_name));
      let row: Option<(i32,)> = sqlx::query_as(&sql)
        .fetch_optional(pool)
        .await
        .map_err(|e| format!("检查 MySQL 目标表行数失败: {e}"))?;
      Ok(row.is_some())
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let sql = format!(
        r#"SELECT 1 FROM "{}"."{}" LIMIT 1"#,
        "public",
        base_table_name(table).replace('"', "\"\"")
      );
      let row: Option<(i32,)> = sqlx::query_as(&sql)
        .fetch_optional(pool)
        .await
        .map_err(|e| format!("检查 PostgreSQL 目标表行数失败: {e}"))?;
      Ok(row.is_some())
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => {
      let cfg = cfg.clone();
      let table = base_table_name(table).to_string();
      tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let sql = format!("SELECT 1 FROM {} LIMIT 1", quote_ident(DbKind::Sqlite, &table));
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("检查 SQLite 目标表行数失败: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| format!("检查 SQLite 目标表行数失败: {e}"))?;
        Ok(rows.next().map_err(|e| format!("检查 SQLite 目标表行数失败: {e}"))?.is_some())
      })
      .await
      .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("连接类型与句柄不匹配".into()),
  }
}

/// 结构同步是否启用
fn sync_structure_enabled(config: &SyncConfig) -> bool {
  config.sync_mode != "data"
}

// ──────────────────────────────────────────────────────────────────────────────
// 大表 Keyset 主键游标流式同步引擎（字节级内存预算 + 单/复合主键 + MySQL/PG/SQLite）
// ──────────────────────────────────────────────────────────────────────────────

/// 估算单条 JSON 行的堆内存占用（字节），用于流式同步的字节级内存预算控制
fn estimate_json_bytes(v: &serde_json::Value) -> usize {
  match v {
    serde_json::Value::Null => 8,
    serde_json::Value::Bool(_) => 8,
    serde_json::Value::Number(_) => 16,
    serde_json::Value::String(s) => 24 + s.len(),
    serde_json::Value::Array(arr) => 24 + arr.iter().map(estimate_json_bytes).sum::<usize>(),
    serde_json::Value::Object(map) => {
      32 + map
        .iter()
        .map(|(k, val)| 24 + k.len() + estimate_json_bytes(val))
        .sum::<usize>()
    }
  }
}

/// 构造字典序 Keyset 游标条件：
/// 单主键：`k0 > v0`
/// 复合主键：`(k0 > v0) OR (k0 = v0 AND k1 > v1) OR ...`（跨 MySQL/PostgreSQL/SQLite 通用）
fn build_keyset_where_clause(kind: DbKind, pk: &[String], last_key: &[serde_json::Value]) -> String {
  let mut branches = Vec::with_capacity(pk.len());
  for i in 0..pk.len() {
    let mut parts = Vec::with_capacity(i + 1);
    for j in 0..i {
      parts.push(format!(
        "{} = {}",
        quote_ident(kind, &pk[j]),
        sql_literal(&last_key[j], kind)
      ));
    }
    parts.push(format!(
      "{} > {}",
      quote_ident(kind, &pk[i]),
      sql_literal(&last_key[i], kind)
    ));
    branches.push(format!("({})", parts.join(" AND ")));
  }
  branches.join(" OR ")
}

fn build_keyset_order_by(kind: DbKind, pk: &[String]) -> String {
  pk.iter()
    .map(|col| format!("{} ASC", quote_ident(kind, col)))
    .collect::<Vec<_>>()
    .join(", ")
}

fn build_pk_batch_where_clause(
  kind: DbKind,
  pk: &[String],
  keys: &[Vec<serde_json::Value>],
) -> String {
  if pk.len() == 1 {
    let vals = keys
      .iter()
      .map(|k| sql_literal(&k[0], kind))
      .collect::<Vec<_>>()
      .join(", ");
    format!("{} IN ({})", quote_ident(kind, &pk[0]), vals)
  } else {
    let clauses = keys
      .iter()
      .map(|k| {
        let cond = pk
          .iter()
          .enumerate()
          .map(|(i, col)| format!("{} = {}", quote_ident(kind, col), sql_literal(&k[i], kind)))
          .collect::<Vec<_>>()
          .join(" AND ");
        format!("({cond})")
      })
      .collect::<Vec<_>>()
      .join(" OR ");
    clauses
  }
}

fn extract_pk_values(
  row: &serde_json::Value,
  pk: &[String],
  table: &str,
) -> Result<Vec<serde_json::Value>, String> {
  let obj = row
    .as_object()
    .ok_or_else(|| format!("表 {table} 存在无效数据行"))?;
  let mut vals = Vec::with_capacity(pk.len());
  for col in pk {
    let val = obj
      .get(col)
      .ok_or_else(|| format!("表 {table} 缺少主键列 {col}，无法使用 Keyset 游标流式同步"))?;
    if val.is_null() {
      return Err(format!(
        "表 {table} 主键列 {col} 含 NULL 值，无法安全执行 Keyset 游标流式同步"
      ));
    }
    vals.push(val.clone());
  }
  Ok(vals)
}

async fn run_select_rows_for_sync(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  sql: &str,
) -> Result<Vec<serde_json::Value>, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let rows = sqlx::query(sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("流式读取 MySQL 数据失败: {e}"))?;
      mysql_rows_to_json(rows)
    }
    (DbKind::Postgres, SyncHandle::Postgres { pool, .. }) => {
      let rows = sqlx::query(sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("流式读取 PostgreSQL 数据失败: {e}"))?;
      postgres_rows_to_json(rows)
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => {
      let cfg = cfg.clone();
      let sql = sql.to_string();
      tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let mut stmt = conn
          .prepare(&sql)
          .map_err(|e| format!("流式读取 SQLite 数据失败: {e}"))?;
        let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let mut rows = stmt
          .query([])
          .map_err(|e| format!("流式读取 SQLite 数据失败: {e}"))?;
        let mut out = Vec::new();
        while let Some(row) = rows
          .next()
          .map_err(|e| format!("流式读取 SQLite 数据失败: {e}"))?
        {
          let mut map = serde_json::Map::new();
          for (i, name) in names.iter().enumerate() {
            let val = match row.get_ref(i).map_err(|e| format!("读取单元格失败: {e}"))? {
              ValueRef::Null => serde_json::Value::Null,
              ValueRef::Integer(n) => serde_json::Value::Number(n.into()),
              ValueRef::Real(f) => serde_json::Number::from_f64(f)
                .map(serde_json::Value::Number)
                .ok_or_else(|| format!("SQLite 列 {name} 含非有限浮点数，无法安全同步"))?,
              ValueRef::Text(t) => {
                serde_json::Value::String(String::from_utf8_lossy(t).into_owned())
              }
              ValueRef::Blob(_) => {
                return Err(format!(
                  "SQLite 列 {name} 含二进制数据，当前同步不支持无损搬运，已阻止同步"
                ));
              }
            };
            map.insert(name.clone(), val);
          }
          out.push(serde_json::Value::Object(map));
        }
        Ok(out)
      })
      .await
      .map_err(|e| format!("SQLite 任务失败: {e}"))?
    }
    _ => Err("连接类型与句柄不匹配".into()),
  }
}

async fn table_ident_for_read(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
) -> Result<String, String> {
  match (cfg.kind, handle) {
    (k, SyncHandle::MySql { pool, .. }) if k.is_mysql_compatible() => {
      let (database, table_name) = mysql_table_ref_for_read(cfg, table, pool).await?;
      Ok(mysql_table_ident(&database, &table_name))
    }
    (DbKind::Postgres, SyncHandle::Postgres { .. }) => {
      let (schema, table_name) = split_qualified_table(table).unwrap_or(("public", table));
      Ok(format!(
        r#""{}"."{}""#,
        schema.replace('"', "\"\""),
        table_name.replace('"', "\"\"")
      ))
    }
    (DbKind::Sqlite, SyncHandle::Sqlite) => Ok(quote_ident(DbKind::Sqlite, base_table_name(table))),
    _ => Err("连接类型与句柄不匹配".into()),
  }
}

async fn fetch_keyset_page(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
  select_cols: Option<&[String]>,
  pk: &[String],
  after_key: Option<&[serde_json::Value]>,
  limit: usize,
) -> Result<Vec<serde_json::Value>, String> {
  let table_ident = table_ident_for_read(cfg, handle, table).await?;
  let proj = match select_cols {
    Some(cols) if !cols.is_empty() => cols
      .iter()
      .map(|c| quote_ident(cfg.kind, c))
      .collect::<Vec<_>>()
      .join(", "),
    _ => "*".to_string(),
  };
  let where_sql = match after_key {
    Some(key) => format!(" WHERE {}", build_keyset_where_clause(cfg.kind, pk, key)),
    None => String::new(),
  };
  let order_sql = build_keyset_order_by(cfg.kind, pk);
  let sql = format!("SELECT {proj} FROM {table_ident}{where_sql} ORDER BY {order_sql} LIMIT {limit}");
  run_select_rows_for_sync(cfg, handle, &sql).await
}

async fn fetch_rows_by_pks(
  cfg: &ConnectionConfig,
  handle: &SyncHandle,
  table: &str,
  select_cols: Option<&[String]>,
  pk: &[String],
  keys: &[Vec<serde_json::Value>],
) -> Result<Vec<serde_json::Value>, String> {
  if keys.is_empty() {
    return Ok(Vec::new());
  }
  let table_ident = table_ident_for_read(cfg, handle, table).await?;
  let proj = match select_cols {
    Some(cols) if !cols.is_empty() => cols
      .iter()
      .map(|c| quote_ident(cfg.kind, c))
      .collect::<Vec<_>>()
      .join(", "),
    _ => "*".to_string(),
  };
  let mut all = Vec::with_capacity(keys.len());
  for chunk in keys.chunks(PK_LOOKUP_CHUNK_SIZE) {
    let where_sql = build_pk_batch_where_clause(cfg.kind, pk, chunk);
    let sql = format!("SELECT {proj} FROM {table_ident} WHERE {where_sql}");
    let part = run_select_rows_for_sync(cfg, handle, &sql).await?;
    all.extend(part);
  }
  Ok(all)
}

#[derive(Default)]
struct StreamingSyncStats {
  source_row_count: usize,
  new_rows: usize,
  updated_rows: usize,
  unchanged_rows: usize,
  deleted_rows: usize,
  sample_sqls: Vec<String>,
  chunks_flushed: usize,
}

enum StreamingMode<'a> {
  Preview {
    sample_limit: usize,
    fingerprint: &'a mut ring::digest::Context,
  },
  Execute {
    progress: Option<(&'a tauri::AppHandle, &'a str, usize, usize)>,
    check_cancel: bool,
  },
}

fn hash_stream_rows(rows: &[serde_json::Value], fingerprint: &mut ring::digest::Context) -> Result<(), String> {
  fingerprint.update(&(rows.len() as u64).to_le_bytes());
  for row in rows {
    let encoded = serde_json::to_string(row).map_err(|e| e.to_string())?;
    fingerprint.update(&(encoded.len() as u64).to_le_bytes());
    fingerprint.update(encoded.as_bytes());
  }
  Ok(())
}

/// 大表 Keyset 游标流式同步核心执行器：
/// - 严格受 `memory_budget_bytes` 字节预算约束，按行宽自适应调整每页行数并按字节阈值分批刷盘；
/// - 预览模式与执行模式共用同一游标算法，预览时实时累计 SHA-256 指纹与精确变更行数并仅保留有限示例 SQL；
/// - 执行模式每块之间检查取消标记并上报进度。
#[allow(clippy::too_many_arguments)]
async fn run_streaming_table_sync(
  source: &ConnectionConfig,
  target: &ConnectionConfig,
  config: &SyncConfig,
  table: &str,
  target_table: &str,
  src: &SyncHandle,
  tgt_handle: &SyncHandle,
  pk: &[String],
  target_exists: bool,
  memory_budget_bytes: usize,
  mut mode: StreamingMode<'_>,
) -> Result<StreamingSyncStats, String> {
  let budget = memory_budget_bytes.max(1024);
  let mut stats = StreamingSyncStats::default();
  let mut page_rows = STREAM_DEFAULT_PAGE_ROWS;
  let mut pending_sqls: Vec<String> = Vec::new();
  let mut pending_bytes: usize = 0;

  let flush_chunk = |pending: &mut Vec<String>,
                         pbytes: &mut usize,
                         stats: &mut StreamingSyncStats,
                         mode: &mut StreamingMode<'_>| {
    let batch = std::mem::take(pending);
    *pbytes = 0;
    if batch.is_empty() {
      return None;
    }
    stats.chunks_flushed += 1;
    match mode {
      StreamingMode::Preview { sample_limit, .. } => {
        for sql in batch {
          if stats.sample_sqls.len() < *sample_limit {
            stats.sample_sqls.push(sql);
          } else {
            break;
          }
        }
        None
      }
      StreamingMode::Execute { .. } => Some(batch),
    }
  };

  // 清空模式：先发出 DELETE FROM target
  if config.truncate_target && target_exists {
    let del_all = format!("DELETE FROM {};", table_ident_for_write(target, table)?);
    match &mut mode {
      StreamingMode::Preview { sample_limit, .. } => {
        if stats.sample_sqls.len() < *sample_limit {
          stats.sample_sqls.push(del_all);
        }
      }
      StreamingMode::Execute { progress, .. } => {
        execute_sql_batch(target, tgt_handle, &[del_all], *progress).await?;
      }
    }
  }

  // Pass 1：按主键 Keyset 游标流式扫描源表
  let mut cursor: Option<Vec<serde_json::Value>> = None;
  loop {
    if let StreamingMode::Execute { check_cancel: true, .. } = mode {
      if SYNC_CANCELLED.load(Ordering::Acquire) {
        return Err("同步任务已取消（已完成前置批次写入）".into());
      }
    }

    let requested_rows = page_rows;
    let page = fetch_keyset_page(source, src, table, None, pk, cursor.as_deref(), requested_rows).await?;
    if page.is_empty() {
      break;
    }

    let page_len = page.len();
    stats.source_row_count += page_len;
    let last_pk = extract_pk_values(&page[page_len - 1], pk, table)?;
    let page_bytes: usize = page.iter().map(estimate_json_bytes).sum();

    if let StreamingMode::Preview { fingerprint, .. } = &mut mode {
      hash_stream_rows(&page, fingerprint)?;
    }

    let chunk_sqls = if config.truncate_target || !target_exists {
      if config.truncate_target || config.insert_new {
        stats.new_rows += page_len;
        generate_insert_sql(target, table, &page, &[])?
      } else {
        Vec::new()
      }
    } else {
      let mut page_keys = Vec::with_capacity(page_len);
      for row in &page {
        page_keys.push(extract_pk_values(row, pk, table)?);
      }
      let mut matched_target =
        fetch_rows_by_pks(target, tgt_handle, target_table, None, pk, &page_keys).await?;
      if let StreamingMode::Preview { fingerprint, .. } = &mut mode {
        matched_target.sort_by_cached_key(|r| r.to_string());
        hash_stream_rows(&matched_target, fingerprint)?;
      }
      let diff = generate_data_sql(
        target,
        table,
        &page,
        &matched_target,
        pk,
        &DataSyncOpts {
          insert_new: config.insert_new,
          update_changed: config.update_changed,
          delete_extra: false,
        },
      )?;
      stats.new_rows += diff.new_rows;
      stats.updated_rows += diff.updated_rows;
      stats.unchanged_rows += diff.unchanged_rows;
      diff.sqls
    };

    for sql in chunk_sqls {
      pending_bytes += sql.len() + 32;
      pending_sqls.push(sql);
      if pending_sqls.len() >= INSERT_CHUNK_SIZE || pending_bytes >= budget {
        if let Some(batch) = flush_chunk(&mut pending_sqls, &mut pending_bytes, &mut stats, &mut mode) {
          let prog = match mode {
            StreamingMode::Execute { progress, .. } => progress,
            _ => None,
          };
          execute_sql_batch(target, tgt_handle, &batch, prog).await?;
        }
      }
    }

    // 根据本页实际平均行宽动态调整下一页行数，确保常驻内存严格控制在字节预算内
    if page_bytes > 0 {
      let avg_row = (page_bytes / page_len).max(64);
      page_rows = ((budget / 2) / avg_row).clamp(STREAM_MIN_PAGE_ROWS, STREAM_DEFAULT_PAGE_ROWS);
    }
    cursor = Some(last_pk);
    if page_len < requested_rows {
      break;
    }
  }

  // 刷出 Pass 1 残留批次
  if let Some(batch) = flush_chunk(&mut pending_sqls, &mut pending_bytes, &mut stats, &mut mode) {
    let prog = match mode {
      StreamingMode::Execute { progress, .. } => progress,
      _ => None,
    };
    execute_sql_batch(target, tgt_handle, &batch, prog).await?;
  }

  // Pass 2（仅当启用 delete_extra 且非清空模式时）：按主键游标流式扫描目标表 PK，删除源表不存在的多余行
  if target_exists && !config.truncate_target && config.delete_extra {
    let mut tgt_cursor: Option<Vec<serde_json::Value>> = None;
    let pk_page_size = STREAM_DEFAULT_PAGE_ROWS;
    loop {
      if let StreamingMode::Execute { check_cancel: true, .. } = mode {
        if SYNC_CANCELLED.load(Ordering::Acquire) {
          return Err("同步任务已取消（已完成前置批次写入）".into());
        }
      }
      let tgt_pk_rows = fetch_keyset_page(
        target,
        tgt_handle,
        target_table,
        Some(pk),
        pk,
        tgt_cursor.as_deref(),
        pk_page_size,
      )
      .await?;
      if tgt_pk_rows.is_empty() {
        break;
      }
      let page_len = tgt_pk_rows.len();
      let last_pk = extract_pk_values(&tgt_pk_rows[page_len - 1], pk, target_table)?;
      let mut keys = Vec::with_capacity(page_len);
      for row in &tgt_pk_rows {
        keys.push(extract_pk_values(row, pk, target_table)?);
      }
      let existing_src_rows = fetch_rows_by_pks(source, src, table, Some(pk), pk, &keys).await?;
      let src_key_set: HashSet<String> = existing_src_rows
        .iter()
        .filter_map(|r| r.as_object().map(|o| pk_key_of(pk, o)))
        .collect();
      let extra_rows: Vec<&serde_json::Value> = tgt_pk_rows
        .iter()
        .filter(|r| {
          r.as_object()
            .map(|o| !src_key_set.contains(&pk_key_of(pk, o)))
            .unwrap_or(false)
        })
        .collect();

      if !extra_rows.is_empty() {
        stats.deleted_rows += extra_rows.len();
        if let StreamingMode::Preview { fingerprint, .. } = &mut mode {
          let owned: Vec<serde_json::Value> = extra_rows.iter().map(|r| (*r).clone()).collect();
          hash_stream_rows(&owned, fingerprint)?;
        }
        let del_sqls = generate_delete_sql(target, table, pk, &extra_rows)?;
        for sql in del_sqls {
          pending_bytes += sql.len() + 32;
          pending_sqls.push(sql);
          if pending_sqls.len() >= INSERT_CHUNK_SIZE || pending_bytes >= budget {
            if let Some(batch) =
              flush_chunk(&mut pending_sqls, &mut pending_bytes, &mut stats, &mut mode)
            {
              let prog = match mode {
                StreamingMode::Execute { progress, .. } => progress,
                _ => None,
              };
              execute_sql_batch(target, tgt_handle, &batch, prog).await?;
            }
          }
        }
      }

      tgt_cursor = Some(last_pk);
      if page_len < pk_page_size {
        break;
      }
    }

    if let Some(batch) = flush_chunk(&mut pending_sqls, &mut pending_bytes, &mut stats, &mut mode) {
      let prog = match mode {
        StreamingMode::Execute { progress, .. } => progress,
        _ => None,
      };
      execute_sql_batch(target, tgt_handle, &batch, prog).await?;
    }
  }

  Ok(stats)
}

/// 生成单表完整同步计划（单元测试直接调用的无缓存入口）
#[cfg(test)]
async fn build_table_plan(
  source: &ConnectionConfig,
  target: &ConnectionConfig,
  config: &SyncConfig,
  table: &str,
  src: &SyncHandle,
  tgt_handle: &SyncHandle,
) -> Result<SyncPreview, String> {
  build_table_plan_with_meta(source, target, config, table, src, tgt_handle, None, None).await
}

/// 生成单表完整同步计划（DDL + DELETE + INSERT + UPDATE + 删除多余行）。
/// 预览与执行共用此函数，保证「所见即所得」；支持传入预加载元数据并并发拉取源/目标数据。
async fn build_table_plan_with_meta(
  source: &ConnectionConfig,
  target: &ConnectionConfig,
  config: &SyncConfig,
  table: &str,
  src: &SyncHandle,
  tgt_handle: &SyncHandle,
  src_meta: Option<&TableMeta>,
  tgt_meta: Option<&TableMeta>,
) -> Result<SyncPreview, String> {
  build_table_plan_with_limits(
    source,
    target,
    config,
    table,
    src,
    tgt_handle,
    src_meta,
    tgt_meta,
    MAX_SYNC_ROWS,
    STREAM_MEMORY_BUDGET_BYTES,
  )
  .await
}

#[allow(clippy::too_many_arguments)]
async fn build_table_plan_with_limits(
  source: &ConnectionConfig,
  target: &ConnectionConfig,
  config: &SyncConfig,
  table: &str,
  src: &SyncHandle,
  tgt_handle: &SyncHandle,
  src_meta: Option<&TableMeta>,
  tgt_meta: Option<&TableMeta>,
  stream_row_threshold: i64,
  stream_memory_budget_bytes: usize,
) -> Result<SyncPreview, String> {
  let target_table = if target.kind == DbKind::Postgres { base_table_name(table) } else { table };

  let (src_cols, exists, tgt_cols, tgt_engine) = match (src_meta, tgt_meta) {
    (Some(sm), Some(tm)) => (
      sm.columns.clone(),
      tm.exists,
      if tm.exists { tm.columns.clone() } else { vec![] },
      tm.engine.clone(),
    ),
    _ => {
      let (src_cols, (exists, tgt_cols, tgt_engine)) = tokio::try_join!(
        async {
          if let Some(sm) = src_meta {
            Ok(sm.columns.clone())
          } else {
            read_columns(source, src, table).await
          }
        },
        async {
          if let Some(tm) = tgt_meta {
            Ok((tm.exists, if tm.exists { tm.columns.clone() } else { vec![] }, tm.engine.clone()))
          } else {
            let exists = table_exists(target, tgt_handle, table).await?;
            let cols = if exists {
              read_columns(target, tgt_handle, target_table).await?
            } else {
              vec![]
            };
            Ok((exists, cols, None))
          }
        }
      )?;
      (src_cols, exists, tgt_cols, tgt_engine)
    }
  };

  if src_cols.is_empty() {
    return Err(format!("源表 {} 没有可同步的列", table));
  }

  if config.sync_mode == "data" && !exists {
    return Err(format!(
      "目标表 {} 不存在：数据同步要求目标表已存在，请先运行结构同步或选择「结构+数据」",
      table
    ));
  }

  let pk: Vec<String> = tgt_cols.iter().filter(|c| c.is_pk).map(|c| c.name.clone()).collect();
  let mut fingerprint = ring::digest::Context::new(&ring::digest::SHA256);
  fingerprint.update(&serde_json::to_vec(&(connection_identity(source), connection_identity(target), &src_cols, &tgt_cols)).map_err(|e| e.to_string())?);

  let mut all_sql: Vec<String> = Vec::new();
  let mut warnings = Vec::new();
  if sync_structure_enabled(config) {
    warnings.push("结构同步当前仅覆盖列定义及新建表主键；不完整复制索引、外键、默认值、触发器和自增属性，请核对 SQL。".into());
    if target.kind == DbKind::Sqlite && exists && src_cols.iter().any(|source_column| {
      tgt_cols.iter().any(|target_column| source_column.name == target_column.name
        && (categorize(source.kind, &source_column.data_type) != categorize(target.kind, &target_column.data_type)
          || source_column.nullable != target_column.nullable))
    }) {
      return Err("SQLite 存量列的类型或可空性不一致，当前不能安全修改，请手动迁移表结构后重试".into());
    }
    if target.kind.is_mysql_compatible() && !source.kind.is_mysql_compatible() && src_cols.iter().any(|column| {
      categorize(source.kind, &column.data_type) == TypeCat::Decimal && !column.data_type.contains('(')
    }) {
      return Err("源表含未指定精度的数值列，不能安全映射为 MySQL DECIMAL，请先明确精度和小数位".into());
    }
    if src_cols.iter().any(|column| column.extra.to_ascii_lowercase().contains("generated")) {
      return Err("源表含生成列，当前无法安全复制生成表达式，请手动迁移后使用数据同步".into());
    }
  }
  if target.kind.is_mysql_compatible() && sync_structure_enabled(config) {
    warnings.push("MySQL 兼容库结构变更会隐式提交，DDL 无法随数据事务一起回滚。请先备份目标结构。".into());
  }
  if config.drop_extra_columns && sync_structure_enabled(config) {
    warnings.push("已启用删除目标多余列，列中的数据将永久丢失。".into());
  }

  // 1. 结构同步：建表 / 结构差异
  if sync_structure_enabled(config) {
    if !exists {
      all_sql.push(format!("{};", create_table_sql(target, source.kind, &src_cols, table)?));
    } else {
      all_sql.extend(generate_structure_diff_sql(
        source,
        target,
        &src_cols,
        &tgt_cols,
        table,
        config.drop_extra_columns,
      )?);
    }
  }

  // 2. 数据同步
  let mut target_row_count: i64 = 0;
  let (mut source_row_count, mut new_rows, mut updated_rows, mut unchanged_rows, mut deleted_rows) =
    (0, 0, 0, 0, 0);
  let mut streaming = false;
  let mut streaming_pk: Vec<String> = Vec::new();
  let src_pk: Vec<String> = src_cols.iter().filter(|c| c.is_pk).map(|c| c.name.clone()).collect();
  if !sync_data_enabled(config) {
    if exists {
      target_row_count = count_target_rows(target, tgt_handle, target_table).await?;
    }
  } else {
    if src_cols.iter().any(|column| categorize(source.kind, &column.data_type) == TypeCat::Blob) {
      return Err(format!("源表 {table} 含二进制或位串列，当前不支持无损搬运，已阻止同步"));
    }
    if exists && target.kind.is_mysql_compatible() {
      let engine = match tgt_engine {
        Some(e) => Some(e),
        None => {
          if let SyncHandle::MySql { pool, .. } = tgt_handle {
            let (database, table_name) = mysql_table_ref_for_write(target, table)?;
            sqlx::query_scalar::<_, Option<String>>(
              "SELECT ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
            )
            .bind(database)
            .bind(table_name)
            .fetch_one(pool)
            .await
            .map_err(|e| format!("检查目标存储引擎失败: {e}"))?
          } else {
            None
          }
        }
      };
      if !engine.as_deref().map_or(false, |engine| engine.eq_ignore_ascii_case("InnoDB")) {
        return Err(format!("目标表 {table} 不使用 InnoDB，无法保证数据事务回滚，已阻止同步"));
      }
    }
    if exists && !config.truncate_target {
      let source_names: HashSet<&str> = src_cols.iter().map(|column| column.name.as_str()).collect();
      let target_names: HashSet<&str> = tgt_cols.iter().map(|column| column.name.as_str()).collect();
      if pk.iter().any(|key| !source_names.contains(key.as_str())) {
        return Err(format!("表 {table} 的源数据缺少目标主键列，请先对齐结构"));
      }
      if config.sync_mode == "data" && !source_names.is_subset(&target_names) {
        return Err(format!("表 {table} 的目标缺少源列，请先同步结构"));
      }
      if pk.is_empty() && target_has_any_row(target, tgt_handle, target_table).await? {
        return Err(format!("目标表 {table} 没有主键且已有数据，差异同步会重复追加。请设置主键或明确选择清空后全量同步"));
      }
    }

    // 先检查表规模：超过单表内存阈值时自动切换为 Keyset 主键游标流式同步（字节级内存预算）
    let (src_cnt, tgt_cnt) = if exists {
      tokio::try_join!(
        count_target_rows(source, src, table),
        count_target_rows(target, tgt_handle, target_table),
      )?
    } else {
      (count_target_rows(source, src, table).await?, 0)
    };

    if src_cnt > stream_row_threshold || tgt_cnt > stream_row_threshold {
      let cursor_pk = if exists && !pk.is_empty() {
        pk.clone()
      } else {
        src_pk.clone()
      };
      if cursor_pk.is_empty() {
        return Err(format!(
          "表 {table} 超过单表 {stream_row_threshold} 行且缺少主键，无法启用 Keyset 主键游标流式同步；请先为该表添加主键"
        ));
      }
      streaming = true;
      streaming_pk = cursor_pk.clone();
      target_row_count = tgt_cnt;
      fingerprint.update(b"STREAMING_V1");
      fingerprint.update(&src_cnt.to_le_bytes());
      fingerprint.update(&tgt_cnt.to_le_bytes());

      let s_stats = run_streaming_table_sync(
        source,
        target,
        config,
        table,
        target_table,
        src,
        tgt_handle,
        &cursor_pk,
        exists,
        stream_memory_budget_bytes,
        StreamingMode::Preview {
          sample_limit: STREAM_PREVIEW_SAMPLE_SQL,
          fingerprint: &mut fingerprint,
        },
      )
      .await?;

      source_row_count = s_stats.source_row_count;
      new_rows = s_stats.new_rows;
      updated_rows = s_stats.updated_rows;
      unchanged_rows = s_stats.unchanged_rows;
      deleted_rows = if config.truncate_target && exists {
        tgt_cnt as usize
      } else {
        s_stats.deleted_rows
      };
      all_sql.extend(s_stats.sample_sqls);

      if config.truncate_target {
        warnings.push(format!(
          "将清空目标表 {table} 的 {target_row_count} 行，并用源表 {source_row_count} 行按 Keyset 游标流式全量替换。"
        ));
      } else if deleted_rows > 0 {
        warnings.push(format!(
          "将删除目标表 {table} 中源表不存在的 {deleted_rows} 行（流式分块执行）。"
        ));
      }
    } else {
      // 小中型表：源表与目标表数据并发拉取（全量内存精确对比 + 完整 SQL 预览）
      let (raw_source_rows, raw_target_rows) = if exists {
        tokio::try_join!(
          fetch_sync_rows_raw(source, src, table),
          fetch_sync_rows_raw(target, tgt_handle, target_table),
        )?
      } else {
        (fetch_sync_rows_raw(source, src, table).await?, vec![])
      };
      let source_rows = sort_and_hash_rows(raw_source_rows, table, &mut fingerprint)?;
      let target_rows = sort_and_hash_rows(raw_target_rows, target_table, &mut fingerprint)?;
      source_row_count = source_rows.len();
      target_row_count = target_rows.len() as i64;

      if config.truncate_target {
        // 清空后全量插入：不再与存量对比（避免未变化行缺失 INSERT 导致丢数据）
        if exists {
          all_sql.push(format!("DELETE FROM {};", table_ident_for_write(target, table)?));
          deleted_rows = target_row_count as usize;
        }
        warnings.push(format!("将清空目标表 {table} 的 {target_row_count} 行，并用源表 {source_row_count} 行全量替换。"));
        all_sql.extend(generate_insert_sql(target, table, &source_rows, &[])?);
        new_rows = source_row_count;
      } else if !exists || pk.is_empty() {
        // 目标表将新建 / 无主键：无法逐行匹配，源数据全部作为新增
        if config.insert_new {
          all_sql.extend(generate_insert_sql(target, table, &source_rows, &[])?);
          new_rows = source_row_count;
        }
      } else {
        // 目标表存在且有主键：按主键对比源/目标数据
        let result = generate_data_sql(
          target,
          table,
          &source_rows,
          &target_rows,
          &pk,
          &DataSyncOpts {
            insert_new: config.insert_new,
            update_changed: config.update_changed,
            delete_extra: config.delete_extra,
          },
        )?;
        all_sql.extend(result.sqls);
        new_rows = result.new_rows;
        updated_rows = result.updated_rows;
        unchanged_rows = result.unchanged_rows;
        deleted_rows = result.deleted_rows;
        if deleted_rows > 0 {
          warnings.push(format!("将删除目标表 {table} 中源表不存在的 {deleted_rows} 行。"));
        }
      }
    }
  }

  Ok(SyncPreview {
    table: table.to_string(),
    all_sql,
    will_create_table: !exists,
    target_row_count,
    source_row_count,
    new_rows,
    updated_rows,
    deleted_rows,
    unchanged_rows,
    warnings,
    fingerprint: hex::encode(fingerprint.finish()),
    streaming,
    streaming_pk,
  })
}

#[derive(Clone, Copy)]
enum PlanProgressMode {
  None,
  Preview,
  Preflight,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncPreviewProgress {
  done: usize,
  total: usize,
  table: String,
}

/// 批量预加载元数据并并发生成全部表的同步计划（保持原始表顺序）
async fn build_all_table_plans(
  source: &ConnectionConfig,
  target: &ConnectionConfig,
  config: &SyncConfig,
  src: &SyncHandle,
  tgt: &SyncHandle,
  app: Option<&tauri::AppHandle>,
  progress_mode: PlanProgressMode,
  check_cancel: bool,
) -> Result<Vec<SyncPreview>, String> {
  let (src_meta, tgt_meta, src_fks, tgt_fks) = tokio::try_join!(
    preload_source_metadata(source, src, &config.tables),
    preload_target_metadata(target, tgt, &config.tables),
    async { Ok::<_, String>(load_fk_edges(source, src, &config.tables).await) },
    async { Ok::<_, String>(load_fk_edges(target, tgt, &config.tables).await) },
  )?;

  let mut fk_edges = tgt_fks;
  fk_edges.extend(src_fks);
  let ordered_tables = sort_tables_by_fk_order(&config.tables, &fk_edges);

  let total = ordered_tables.len();
  let source = Arc::new(source.clone());
  let target = Arc::new(target.clone());
  let config = Arc::new(config.clone());
  let src_meta = Arc::new(src_meta);
  let tgt_meta = Arc::new(tgt_meta);
  let sem = Arc::new(Semaphore::new(SYNC_PLAN_CONCURRENCY));
  let done_counter = Arc::new(AtomicUsize::new(0));
  let app_handle = app.cloned();

  let mut join_set: tokio::task::JoinSet<Result<(usize, SyncPreview), String>> = tokio::task::JoinSet::new();
  for (index, table) in ordered_tables.into_iter().enumerate() {
    let source = Arc::clone(&source);
    let target = Arc::clone(&target);
    let config = Arc::clone(&config);
    let src_meta = Arc::clone(&src_meta);
    let tgt_meta = Arc::clone(&tgt_meta);
    let src_conn = src.clone_pool_handle();
    let tgt_conn = tgt.clone_pool_handle();
    let sem = Arc::clone(&sem);
    let done_counter = Arc::clone(&done_counter);
    let app_handle = app_handle.clone();

    join_set.spawn(async move {
      let _permit = sem.acquire().await.map_err(|_| "并发调度器已关闭".to_string())?;
      if check_cancel && SYNC_CANCELLED.load(Ordering::Acquire) {
        return Err("同步任务已取消（尚未写入任何表）".into());
      }
      if let (Some(app), PlanProgressMode::Preflight) = (&app_handle, progress_mode) {
        let mut progress = SyncProgress::new("preflight", total);
        progress.table = Some(table.clone());
        progress.table_index = index;
        progress.message = Some("执行前校验预览与完整数据，尚未写入…".into());
        emit_progress(app, progress);
      }
      let plan = build_table_plan_with_meta(
        &source,
        &target,
        &config,
        &table,
        &src_conn,
        &tgt_conn,
        src_meta.get(&table),
        tgt_meta.get(&table),
      )
      .await?;
      let done = done_counter.fetch_add(1, Ordering::AcqRel) + 1;
      if let (Some(app), PlanProgressMode::Preview) = (&app_handle, progress_mode) {
        let _ = app.emit(
          "sync-preview-progress",
          SyncPreviewProgress {
            done,
            total,
            table,
          },
        );
      }
      Ok((index, plan))
    });
  }

  let mut ordered: Vec<(usize, SyncPreview)> = Vec::with_capacity(total);
  while let Some(joined) = join_set.join_next().await {
    match joined {
      Ok(Ok(item)) => ordered.push(item),
      Ok(Err(err)) => {
        join_set.abort_all();
        return Err(err);
      }
      Err(err) => {
        join_set.abort_all();
        return Err(format!("生成同步计划任务异常: {err}"));
      }
    }
  }
  ordered.sort_by_key(|(idx, _)| *idx);
  Ok(ordered.into_iter().map(|(_, plan)| plan).collect())
}

#[tauri::command]
pub async fn sync_preview(
  app: tauri::AppHandle,
  state: tauri::State<'_, StoreState>,
  pools: tauri::State<'_, PoolManager>,
  config: SyncConfig,
) -> Result<Vec<SyncPreview>, String> {
  let source = state
    .get(&config.source_id)?
    .ok_or_else(|| "找不到源连接".to_string())?;
  let target = state
    .get(&config.target_id)?
    .ok_or_else(|| "找不到目标连接".to_string())?;
  let target = apply_sync_target_database(target, &config);
  validate_sync_config(&source, &target, &config)?;

  let (src, tgt) = tokio::try_join!(
    open_handle_pooled(&pools, &source),
    open_handle_pooled(&pools, &target),
  )?;
  build_all_table_plans(
    &source,
    &target,
    &config,
    &src,
    &tgt,
    Some(&app),
    PlanProgressMode::Preview,
    false,
  )
  .await
}

#[cfg(test)]
mod tests;

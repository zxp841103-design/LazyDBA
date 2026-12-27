//! Schema 浏览模块 —— 获取数据库表结构与示例数据
//! 支持 MySQL / PostgreSQL / SQLite / Redis
use crate::db_connect::{
    open_mysql_pool, open_postgres_pool, redis_url_for_cfg, send_server_cancel, PoolManager,
    QueryManager, ServerCancelTarget,
};
use futures_util::TryStreamExt;
use crate::model::{ConnectionConfig, DbKind};
use serde::{Deserialize, Serialize};
use sqlx::{Row, Column};
use std::time::Duration;
use tauri::State;

/// 表信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    pub name: String,
    /// MySQL/Postgres 特有
    pub schema: Option<String>,
    /// 表类型：TABLE / VIEW / SYSTEM VIEW
    pub table_type: String,
    pub engine: Option<String>,
    pub comment: Option<String>,
}

/// 列信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub is_primary_key: bool,
    pub is_foreign_key: bool,
    pub default_value: Option<String>,
    pub extra: Option<String>,
}

/// 索引信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub is_unique: bool,
    pub is_primary: bool,
}

/// 外键信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
    pub on_update: Option<String>,
    pub on_delete: Option<String>,
}

/// 表详情
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDetail {
    pub table: TableInfo,
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
    #[serde(default)]
    pub foreign_keys: Vec<ForeignKeyInfo>,
}

/// 行预览结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowsResult {
    pub columns: Vec<ColDef>,
    pub rows: Vec<serde_json::Value>,
    pub total_rows: i64,
    pub fetched_rows: usize,
    /// 当前偏移量（从 0 开始）
    pub offset: i64,
    /// 每页行数
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColDef {
    pub name: String,
    pub data_type: String,
}

// ──────────────────────────────────────────────────────────────────────────────
// MySQL schema 查询
// ──────────────────────────────────────────────────────────────────────────────

const MYSQL_SYSTEM_SCHEMAS: &[&str] = &["information_schema", "mysql", "performance_schema", "sys"];

fn mysql_quote_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn mysql_qualified_table(database: &str, table: &str) -> String {
    if database.trim().is_empty() {
        mysql_quote_ident(table)
    } else {
        format!("{}.{}", mysql_quote_ident(database), mysql_quote_ident(table))
    }
}

fn mysql_display_name(database: &str, table: &str) -> String {
    format!("{}.{}", database, table)
}

fn mysql_split_display_name(table: &str) -> Option<(&str, &str)> {
    let (database, table_name) = table.split_once('.')?;
    if database.trim().is_empty() || table_name.trim().is_empty() {
        None
    } else {
        Some((database, table_name))
    }
}

async fn mysql_accessible_databases(pool: &sqlx::MySqlPool) -> Result<Vec<String>, String> {
    let rows: Vec<(String,)> = sqlx::query_as("SHOW DATABASES")
        .fetch_all(pool)
        .await
        .map_err(|e| format!("查询数据库列表失败: {}", e))?;

    let all_databases: Vec<String> = rows.into_iter().map(|(name,)| name).collect();
    let user_databases: Vec<String> = all_databases
        .iter()
        .filter(|name| !MYSQL_SYSTEM_SCHEMAS.contains(&name.as_str()))
        .cloned()
        .collect();

    if user_databases.is_empty() {
        Ok(all_databases)
    } else {
        Ok(user_databases)
    }
}

async fn mysql_tables(db: &str, pool: &sqlx::MySqlPool) -> Result<Vec<TableInfo>, String> {
    let rows: Vec<(String, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT TABLE_NAME, TABLE_SCHEMA, TABLE_TYPE, ENGINE, TABLE_COMMENT FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
    )
    .bind(db)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("查询表列表失败: {}", e))?;

    rows
        .into_iter()
        .map(|(name, schema, ttype, engine, comment)| {
            Ok(TableInfo {
                name,
                schema: Some(schema),
                table_type: ttype,
                engine,
                comment,
            })
        })
        .collect()
}

async fn mysql_all_accessible_tables(pool: &sqlx::MySqlPool) -> Result<Vec<TableInfo>, String> {
    let databases = mysql_accessible_databases(pool).await?;
    let mut tables = Vec::new();

    for database in databases {
        let database_tables = mysql_tables(&database, pool).await?;
        for mut table in database_tables {
            table.name = mysql_display_name(
                table.schema.as_deref().unwrap_or(database.as_str()),
                &table.name,
            );
            tables.push(table);
        }
    }

    tables.sort_by(|a, b| {
        a.schema
            .cmp(&b.schema)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(tables)
}

async fn mysql_table_ref(
    cfg: &ConnectionConfig,
    table: &str,
    pool: &sqlx::MySqlPool,
) -> Result<(String, String), String> {
    let configured_database = cfg.database.trim();
    if !configured_database.is_empty() {
        let table_name = mysql_split_display_name(table)
            .map(|(_, table_name)| table_name)
            .unwrap_or(table);
        return Ok((configured_database.to_string(), table_name.to_string()));
    }

    if let Some((database, table_name)) = mysql_split_display_name(table) {
        return Ok((database.to_string(), table_name.to_string()));
    }

    for database in mysql_accessible_databases(pool).await? {
        let exists: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? LIMIT 1",
        )
        .bind(&database)
        .bind(table)
        .fetch_optional(pool)
        .await
        .map_err(|e| format!("查询表所属数据库失败: {}", e))?;

        if exists.is_some() {
            return Ok((database, table.to_string()));
        }
    }

    Err(format!(
        "未配置默认数据库，且未找到表「{}」。请从列表中选择「数据库.表名」。",
        table
    ))
}

async fn mysql_columns(
    table: &str,
    database: &str,
    pool: &sqlx::MySqlPool,
) -> Result<Vec<ColumnInfo>, String> {
    let rows: Vec<(String, String, String, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
    )
    .bind(database)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("查询列失败: {}", e))?;

    rows
        .into_iter()
        .map(
            |(name, dtype, nullable, col_key, default_val, extra)| {
                Ok(ColumnInfo {
                    name,
                    data_type: dtype,
                    nullable: nullable == "YES",
                    is_primary_key: col_key.as_ref().map(|k| k.contains('P')).unwrap_or(false),
                    is_foreign_key: col_key.as_ref().map(|k| k.contains('U')).unwrap_or(false),
                    default_value: default_val,
                    extra,
                })
            },
        )
        .collect()
}

async fn mysql_indexes(
    table: &str,
    database: &str,
    pool: &sqlx::MySqlPool,
) -> Result<Vec<IndexInfo>, String> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT INDEX_NAME, COLUMN_NAME, NON_UNIQUE FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY INDEX_NAME, SEQ_IN_INDEX",
    )
    .bind(database)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("查询索引失败: {}", e))?;

    let mut map: std::collections::HashMap<String, IndexInfo> =
        std::collections::HashMap::new();
    for (idx_name, col_name, non_unique) in rows {
        let is_primary = idx_name == "PRIMARY";
        map.entry(idx_name.clone())
            .or_insert(IndexInfo {
                name: idx_name,
                columns: vec![],
                is_unique: non_unique == 0,
                is_primary,
            })
            .columns
            .push(col_name);
    }
    Ok(map.into_values().collect())
}

async fn mysql_foreign_keys(
    table: &str,
    database: &str,
    pool: &sqlx::MySqlPool,
) -> Result<Vec<ForeignKeyInfo>, String> {
    let rows: Vec<(String, String, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT kcu.CONSTRAINT_NAME, kcu.COLUMN_NAME, kcu.REFERENCED_TABLE_NAME, \
                kcu.REFERENCED_COLUMN_NAME, rc.UPDATE_RULE, rc.DELETE_RULE \
         FROM information_schema.KEY_COLUMN_USAGE kcu \
         LEFT JOIN information_schema.REFERENTIAL_CONSTRAINTS rc \
           ON rc.CONSTRAINT_SCHEMA = kcu.TABLE_SCHEMA \
          AND rc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME \
          AND rc.TABLE_NAME = kcu.TABLE_NAME \
         WHERE kcu.TABLE_SCHEMA = ? AND kcu.TABLE_NAME = ? \
           AND kcu.REFERENCED_TABLE_NAME IS NOT NULL \
         ORDER BY kcu.CONSTRAINT_NAME, kcu.ORDINAL_POSITION",
    )
    .bind(database)
    .bind(table)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let mut map: std::collections::BTreeMap<String, ForeignKeyInfo> = std::collections::BTreeMap::new();
    for (name, col, ref_table, ref_col, on_update, on_delete) in rows {
        let entry = map.entry(name.clone()).or_insert(ForeignKeyInfo {
            name,
            columns: vec![],
            referenced_table: ref_table,
            referenced_columns: vec![],
            on_update,
            on_delete,
        });
        entry.columns.push(col);
        entry.referenced_columns.push(ref_col);
    }
    Ok(map.into_values().collect())
}

fn mark_foreign_key_columns(columns: &mut [ColumnInfo], fks: &[ForeignKeyInfo]) {
    let fk_cols: std::collections::HashSet<&str> = fks
        .iter()
        .flat_map(|fk| fk.columns.iter().map(String::as_str))
        .collect();
    for col in columns.iter_mut() {
        col.is_foreign_key = fk_cols.contains(col.name.as_str());
    }
}

fn sanitize_where_clause(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(s) = raw else { return Ok(None) };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.contains(';') || trimmed.contains("--") || trimmed.contains("/*") || trimmed.contains("*/") {
        return Err("筛选条件不能包含分号或 SQL 注释".into());
    }
    let cleaned = if trimmed.as_bytes().len() >= 6
        && trimmed.as_bytes()[..6].eq_ignore_ascii_case(b"WHERE ")
    {
        trimmed[6..].trim()
    } else {
        trimmed
    };
    if cleaned.is_empty() {
        Ok(None)
    } else {
        Ok(Some(cleaned.to_string()))
    }
}

fn sanitize_order_dir(raw: Option<&str>) -> &'static str {
    if raw.is_some_and(|d| d.trim().eq_ignore_ascii_case("DESC")) {
        "DESC"
    } else {
        "ASC"
    }
}

async fn mysql_rows(
    table: &str,
    db: &str,
    page_size: i64,
    offset: i64,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    order_dir: Option<&str>,
    pool: &sqlx::MySqlPool,
) -> Result<RowsResult, String> {
    let qualified_table = mysql_qualified_table(db, table);
    let where_sql = sanitize_where_clause(where_clause)?
        .map(|w| format!(" WHERE {w}"))
        .unwrap_or_default();
    let order_sql = order_by
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| format!(" ORDER BY {} {}", mysql_quote_ident(c), sanitize_order_dir(order_dir)))
        .unwrap_or_default();

    let rows: Vec<serde_json::Value> = sqlx::query(&format!(
        "SELECT * FROM {qualified_table}{where_sql}{order_sql} LIMIT {page_size} OFFSET {offset}"
    ))
        .fetch_all(pool)
        .await
        .map_err(|e| format!("查询行失败: {}", e))?
        .into_iter()
        .map(|row| {
            let mut map = serde_json::Map::new();
            for col in row.columns() {
                let idx = col.ordinal();
                let name = col.name().to_string();
                let val: serde_json::Value = mysql_val_to_json(&row, idx);
                map.insert(name, val);
            }
            serde_json::Value::Object(map)
        })
        .collect();

    let columns: Vec<ColDef> = rows
        .first()
        .map(|r| {
            r.as_object()
                .unwrap()
                .keys()
                .map(|k| ColDef {
                    name: k.clone(),
                    data_type: "varchar".to_string(),
                })
                .collect()
        })
        .unwrap_or_default();

    let total_rows: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {qualified_table}{where_sql}"))
        .fetch_one(pool)
        .await
        .unwrap_or(0);

    Ok(RowsResult {
        total_rows,
        fetched_rows: rows.len(),
        offset,
        page_size,
        columns,
        rows,
    })
}

fn mysql_val_to_json(row: &sqlx::mysql::MySqlRow, idx: usize) -> serde_json::Value {
    // 尝试从最宽松的类型依次降级
    if let Ok(v) = row.try_get::<String, usize>(idx) {
        return serde_json::Value::String(v);
    }
    if let Ok(v) = row.try_get::<i64, usize>(idx) {
        return serde_json::Value::Number(v.into());
    }
    if let Ok(v) = row.try_get::<chrono::NaiveDate, usize>(idx) {
        return serde_json::Value::String(v.format("%Y-%m-%d").to_string());
    }
    if let Ok(v) = row.try_get::<chrono::NaiveDateTime, usize>(idx) {
        return serde_json::Value::String(v.format("%Y-%m-%d %H:%M:%S%.f").to_string());
    }
    if let Ok(v) = row.try_get::<chrono::NaiveTime, usize>(idx) {
        return serde_json::Value::String(v.format("%H:%M:%S%.f").to_string());
    }
    if let Ok(v) = row.try_get::<f64, usize>(idx) {
        return serde_json::Number::from_f64(v)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null);
    }
    if let Ok(v) = row.try_get::<bool, usize>(idx) {
        return serde_json::Value::Bool(v);
    }
    serde_json::Value::Null
}

// ──────────────────────────────────────────────────────────────────────────────
// PostgreSQL schema 查询
// ──────────────────────────────────────────────────────────────────────────────

async fn postgres_tables(schema: &str, pool: &sqlx::PgPool) -> Result<Vec<TableInfo>, String> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT t.table_name, t.table_schema, t.table_type FROM information_schema.tables t WHERE t.table_schema = $1 AND t.table_type IN ('BASE TABLE', 'VIEW') ORDER BY t.table_name",
    )
    .bind(schema)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("查询表列表失败: {}", e))?;

    rows
        .into_iter()
        .map(|(name, schema, ttype)| Ok(TableInfo {
            name,
            schema: Some(schema),
            table_type: ttype,
            engine: None,
            comment: None,
        }))
        .collect()
}

async fn postgres_columns(
    table: &str, schema: &str, pool: &sqlx::PgPool,
) -> Result<Vec<ColumnInfo>, String> {
    let rows: Vec<(String, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT c.column_name, c.data_type, c.is_nullable, c.column_default, c.is_identity FROM information_schema.columns c WHERE c.table_name = $1 AND c.table_schema = $2 ORDER BY c.ordinal_position",
    )
    .bind(table)
    .bind(schema)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("查询列失败: {}", e))?;

    // 主键列单独查
    let pk_rows: Vec<(String,)> = sqlx::query_as(
        "SELECT kcu.column_name FROM information_schema.table_constraints tc JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema WHERE tc.constraint_type = 'PRIMARY KEY' AND kcu.table_name = $1 AND kcu.table_schema = $2",
    )
    .bind(table)
    .bind(schema)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let pk_set: std::collections::HashSet<_> =
        pk_rows.into_iter().map(|(n,)| n).collect();

    rows.into_iter()
        .map(|(name, dtype, nullable, default_val, is_identity)| {
            let is_pk = pk_set.contains(&name);
            Ok(ColumnInfo {
                name,
                data_type: dtype,
                nullable: nullable == "YES",
                is_primary_key: is_pk,
                is_foreign_key: false,
                default_value: default_val,
                extra: is_identity,
            })
        })
        .collect()
}

async fn postgres_indexes(
    table: &str, schema: &str, pool: &sqlx::PgPool,
) -> Result<Vec<IndexInfo>, String> {
    let rows: Vec<(String, String, bool, bool)> = sqlx::query_as(
        "SELECT i.relname, a.attname, ix.indisunique, ix.indisprimary FROM pg_index ix JOIN pg_class i ON i.oid = ix.indexrelid JOIN pg_class t ON t.oid = ix.indrelid JOIN pg_namespace n ON n.oid = t.relnamespace JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(ix.indkey) WHERE t.relname = $1 AND n.nspname = $2 ORDER BY i.relname, a.attnum",
    )
    .bind(table)
    .bind(schema)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("查询索引失败: {}", e))?;

    let mut map: std::collections::HashMap<String, IndexInfo> =
        std::collections::HashMap::new();
    for (idx_name, col_name, is_unique, is_primary) in rows {
        map.entry(idx_name.clone())
            .or_insert(IndexInfo {
                name: idx_name,
                columns: vec![],
                is_unique,
                is_primary,
            })
            .columns
            .push(col_name);
    }
    Ok(map.into_values().collect())
}

fn pg_fk_action(code: &str) -> Option<String> {
    match code {
        "a" => Some("NO ACTION".into()),
        "r" => Some("RESTRICT".into()),
        "c" => Some("CASCADE".into()),
        "n" => Some("SET NULL".into()),
        "d" => Some("SET DEFAULT".into()),
        _ => None,
    }
}

async fn postgres_foreign_keys(
    table: &str,
    schema: &str,
    pool: &sqlx::PgPool,
) -> Result<Vec<ForeignKeyInfo>, String> {
    let rows: Vec<(String, String, String, String, String, String)> = sqlx::query_as(
        "SELECT con.conname, src_att.attname, ref_cls.relname, ref_att.attname, \
                con.confupdtype::text, con.confdeltype::text \
         FROM pg_constraint con \
         JOIN pg_class src_cls ON src_cls.oid = con.conrelid \
         JOIN pg_namespace src_ns ON src_ns.oid = src_cls.relnamespace \
         JOIN pg_class ref_cls ON ref_cls.oid = con.confrelid \
         JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY AS cols(src_num, ref_num, ord) ON TRUE \
         JOIN pg_attribute src_att ON src_att.attrelid = con.conrelid AND src_att.attnum = cols.src_num \
         JOIN pg_attribute ref_att ON ref_att.attrelid = con.confrelid AND ref_att.attnum = cols.ref_num \
         WHERE con.contype = 'f' AND src_cls.relname = $1 AND src_ns.nspname = $2 \
         ORDER BY con.conname, cols.ord",
    )
    .bind(table)
    .bind(schema)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let mut map: std::collections::BTreeMap<String, ForeignKeyInfo> = std::collections::BTreeMap::new();
    for (name, col, ref_table, ref_col, upd, del) in rows {
        let entry = map.entry(name.clone()).or_insert(ForeignKeyInfo {
            name,
            columns: vec![],
            referenced_table: ref_table,
            referenced_columns: vec![],
            on_update: pg_fk_action(&upd),
            on_delete: pg_fk_action(&del),
        });
        entry.columns.push(col);
        entry.referenced_columns.push(ref_col);
    }
    Ok(map.into_values().collect())
}

async fn postgres_rows(
    table: &str,
    schema: &str,
    page_size: i64,
    offset: i64,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    order_dir: Option<&str>,
    pool: &sqlx::PgPool,
) -> Result<RowsResult, String> {
    let q_schema = schema.replace('"', "\"\"");
    let q_table = table.replace('"', "\"\"");
    let where_sql = sanitize_where_clause(where_clause)?
        .map(|w| format!(" WHERE {w}"))
        .unwrap_or_default();
    let order_sql = order_by
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| format!(r#" ORDER BY "{}" {}"#, c.replace('"', "\"\""), sanitize_order_dir(order_dir)))
        .unwrap_or_default();

    let rows: Vec<serde_json::Value> = sqlx::query(&format!(
        r#"SELECT * FROM "{q_schema}"."{q_table}"{where_sql}{order_sql} LIMIT {page_size} OFFSET {offset}"#
    ))
    .fetch_all(pool)
    .await
    .map_err(|e| format!("查询行失败: {}", e))?
    .into_iter()
        .map(|row| {
            let mut map = serde_json::Map::new();
            for col in row.columns() {
                let idx = col.ordinal();
                let name = col.name().to_string();
                let val: serde_json::Value = postgres_val_to_json(&row, idx);
                map.insert(name, val);
            }
            serde_json::Value::Object(map)
        })
    .collect();

    let columns: Vec<ColDef> = rows
        .first()
        .map(|r| {
            r.as_object()
                .unwrap()
                .keys()
                .map(|k| ColDef {
                    name: k.clone(),
                    data_type: "varchar".to_string(),
                })
                .collect()
        })
        .unwrap_or_default();

    let total_rows: i64 =
        sqlx::query_scalar(&format!(r#"SELECT COUNT(*) FROM "{q_schema}"."{q_table}"{where_sql}"#))
            .fetch_one(pool)
            .await
            .unwrap_or(0);

    Ok(RowsResult {
        total_rows,
        fetched_rows: rows.len(),
        offset,
        page_size,
        columns,
        rows,
    })
}

fn postgres_val_to_json(row: &sqlx::postgres::PgRow, idx: usize) -> serde_json::Value {
    use sqlx::{TypeInfo as _, ValueRef as _};
    if let Ok(raw) = row.try_get_raw(idx) {
        if raw.is_null() {
            return serde_json::Value::Null;
        }
        let type_name = raw.type_info().name().to_ascii_uppercase();
        if matches!(type_name.as_str(), "DATE" | "TIMESTAMP" | "TIMESTAMPTZ") {
            return crate::sync::decode_pg_temporal_safe(&raw, &type_name)
                .map(serde_json::Value::String)
                .unwrap_or(serde_json::Value::Null);
        }
    }
    if let Ok(v) = row.try_get::<String, usize>(idx) {
        return serde_json::Value::String(v);
    }
    if let Ok(v) = row.try_get::<i64, usize>(idx) {
        return serde_json::Value::Number(v.into());
    }
    if let Ok(v) = row.try_get::<i32, usize>(idx) {
        return serde_json::Value::Number(v.into());
    }
    if let Ok(v) = row.try_get::<chrono::NaiveTime, usize>(idx) {
        return serde_json::Value::String(v.format("%H:%M:%S%.f").to_string());
    }
    if let Ok(v) = row.try_get::<f64, usize>(idx) {
        return serde_json::Number::from_f64(v)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null);
    }
    if let Ok(v) = row.try_get::<bool, usize>(idx) {
        return serde_json::Value::Bool(v);
    }
    serde_json::Value::Null
}

// ──────────────────────────────────────────────────────────────────────────────
// SQLite schema 查询（同步 rusqlite）
// ──────────────────────────────────────────────────────────────────────────────

fn sqlite_tables(conn: &rusqlite::Connection) -> Result<Vec<TableInfo>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name, type FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .map_err(|e| format!("查询表列表失败: {}", e))?;

    let rows = stmt
        .query_map([], |row| {
            Ok(TableInfo {
                name: row.get(0)?,
                schema: None,
                table_type: row.get::<_, String>(1).unwrap_or_else(|_| "TABLE".into()),
                engine: None,
                comment: None,
            })
        })
        .map_err(|e| format!("查询失败: {}", e))?;

    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("读取失败: {}", e))
}

fn sqlite_columns(table: &str, conn: &rusqlite::Connection) -> Result<Vec<ColumnInfo>, String> {
    let escaped = table.replace('"', "\"\"");
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info(\"{}\")", escaped))
        .map_err(|e| format!("PRAGMA 失败: {}", e))?;

    let rows = stmt
        .query_map([], |row| {
            Ok(ColumnInfo {
                name: row.get(1).unwrap_or_default(),
                data_type: row.get::<_, String>(2).unwrap_or_else(|_| "TEXT".into()),
                nullable: row.get::<_, i64>(3).map(|v| v == 0).unwrap_or(true),
                is_primary_key: row.get::<_, i64>(5).map(|v| v > 0).unwrap_or(false),
                is_foreign_key: false,
                default_value: row.get(4).ok(),
                extra: None,
            })
        })
        .map_err(|e| format!("读取列失败: {}", e))?;

    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("列遍历失败: {}", e))
}

fn sqlite_indexes(
    table: &str, conn: &rusqlite::Connection,
) -> Result<Vec<IndexInfo>, String> {
    let escaped = table.replace('"', "\"\"");
    let mut stmt = conn
        .prepare(&format!("PRAGMA index_list(\"{}\")", escaped))
        .map_err(|e| format!("PRAGMA 失败: {}", e))?;

    let idx_list: Vec<(String, bool)> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(1).unwrap_or_default(),
                row.get::<_, i32>(2).map(|v| v != 0).unwrap_or(false),
            ))
        })
        .map_err(|e| format!("查询失败: {}", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("遍历失败: {}", e))?;

    let mut indexes = Vec::new();
    for (idx_name, is_unique) in idx_list {
        let escaped_idx = idx_name.replace('"', "\"\"");
        let mut ci = conn
            .prepare(&format!("PRAGMA index_info(\"{}\")", escaped_idx))
            .map_err(|e| format!("PRAGMA index_info 失败: {}", e))?;
        let cols: Vec<String> = ci
            .query_map([], |r| r.get(2))
            .map_err(|e| format!("读取索引列失败: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("遍历失败: {}", e))?;

        indexes.push(IndexInfo {
            name: idx_name.clone(),
            columns: cols,
            is_unique,
            is_primary: idx_name.starts_with("sqlite_autoindex"),
        });
    }
    Ok(indexes)
}

fn sqlite_foreign_keys(
    table: &str,
    conn: &rusqlite::Connection,
) -> Result<Vec<ForeignKeyInfo>, String> {
    let escaped = table.replace('"', "\"\"");
    let mut stmt = conn
        .prepare(&format!("PRAGMA foreign_key_list(\"{}\")", escaped))
        .map_err(|e| format!("PRAGMA foreign_key_list 失败: {}", e))?;

    let rows: Vec<(i64, String, String, Option<String>, String, String)> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0).unwrap_or(0),
                row.get::<_, String>(2).unwrap_or_default(),
                row.get::<_, String>(3).unwrap_or_default(),
                row.get::<_, Option<String>>(4).ok().flatten(),
                row.get::<_, String>(5).unwrap_or_default(),
                row.get::<_, String>(6).unwrap_or_default(),
            ))
        })
        .map_err(|e| format!("读取外键失败: {}", e))?
        .filter_map(|r| r.ok())
        .collect();

    let mut map: std::collections::BTreeMap<i64, ForeignKeyInfo> = std::collections::BTreeMap::new();
    for (id, ref_table, from_col, to_col, on_update, on_delete) in rows {
        let entry = map.entry(id).or_insert(ForeignKeyInfo {
            name: format!("fk_{}_{}", table, id),
            columns: vec![],
            referenced_table: ref_table,
            referenced_columns: vec![],
            on_update: if on_update.is_empty() { None } else { Some(on_update) },
            on_delete: if on_delete.is_empty() { None } else { Some(on_delete) },
        });
        entry.columns.push(from_col);
        if let Some(tc) = to_col {
            entry.referenced_columns.push(tc);
        }
    }
    Ok(map.into_values().collect())
}

fn sqlite_rows(
    table: &str,
    page_size: i64,
    offset: i64,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    order_dir: Option<&str>,
    conn: &rusqlite::Connection,
) -> Result<RowsResult, String> {
    let escaped = table.replace('"', "\"\"");
    let where_sql = sanitize_where_clause(where_clause)?
        .map(|w| format!(" WHERE {w}"))
        .unwrap_or_default();
    let order_sql = order_by
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| format!(r#" ORDER BY "{}" {}"#, c.replace('"', "\"\""), sanitize_order_dir(order_dir)))
        .unwrap_or_default();

    let mut stmt = conn
        .prepare(&format!("SELECT * FROM \"{escaped}\"{where_sql}{order_sql} LIMIT {page_size} OFFSET {offset}"))
        .map_err(|e| format!("查询失败: {}", e))?;

    let total_rows: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM \"{escaped}\"{where_sql}"),
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let column_names: Vec<String> = stmt
        .column_names()
        .iter()
        .map(|n| n.to_string())
        .collect();

    let columns: Vec<ColDef> = column_names
        .iter()
        .map(|n| ColDef {
            name: n.clone(),
            data_type: "TEXT".to_string(),
        })
        .collect();

    let mut rows_out = Vec::new();
    let mut iter = stmt.query([]).map_err(|e| format!("查询失败: {}", e))?;
    while let Some(row) = iter.next().map_err(|e| format!("行读取失败: {}", e))? {
        let mut map = serde_json::Map::new();
        for (i, col) in columns.iter().enumerate() {
            let val = match row.get_ref(i) {
                Ok(rusqlite::types::ValueRef::Null) => serde_json::Value::Null,
                Ok(rusqlite::types::ValueRef::Integer(i)) => {
                    serde_json::Value::Number(i.into())
                }
                Ok(rusqlite::types::ValueRef::Real(f)) => {
                    serde_json::Number::from_f64(f)
                        .map(serde_json::Value::Number)
                        .unwrap_or(serde_json::Value::Null)
                }
                Ok(rusqlite::types::ValueRef::Text(s)) => {
                    serde_json::Value::String(String::from_utf8_lossy(s).to_string())
                }
                Ok(rusqlite::types::ValueRef::Blob(b)) => {
                    serde_json::Value::String(format!("<blob: {} bytes>", b.len()))
                }
                Err(_) => serde_json::Value::Null,
            };
            map.insert(col.name.clone(), val);
        }
        rows_out.push(serde_json::Value::Object(map));
    }

    Ok(RowsResult {
        total_rows,
        fetched_rows: rows_out.len(),
        offset,
        page_size,
        columns,
        rows: rows_out,
    })
}

// ──────────────────────────────────────────────────────────────────────────────
// Redis schema 查询（KEYS + TYPE）
// ──────────────────────────────────────────────────────────────────────────────

fn redis_keys(url: &str, pattern: &str) -> Result<Vec<TableInfo>, String> {
    let client =
        redis::Client::open(url).map_err(|e| e.to_string())?;
    let mut con = client.get_connection().map_err(|e| e.to_string())?;

    let pattern = if pattern.is_empty() { "*" } else { pattern };
    // 使用非阻塞 SCAN 迭代（上限 1000 个 Key），避免阻塞生产 Redis
    let mut cursor: u64 = 0;
    let mut keys: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        let (next_cursor, batch): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pattern)
            .arg("COUNT")
            .arg(200)
            .query(&mut con)
            .map_err(|e| format!("SCAN 失败: {}", e))?;
        for k in batch {
            if seen.insert(k.clone()) {
                keys.push(k);
                if keys.len() >= 1000 {
                    break;
                }
            }
        }
        cursor = next_cursor;
        if cursor == 0 || keys.len() >= 1000 {
            break;
        }
    }
    keys.sort();

    keys
        .into_iter()
        .map(|key| {
            let key_type: String = redis::cmd("TYPE")
                .arg(&key)
                .query(&mut con)
                .unwrap_or_default();
            Ok(TableInfo {
                name: key,
                schema: None,
                table_type: format!("redis:{key_type}"),
                engine: None,
                comment: None,
            })
        })
        .collect()
}

/// Redis Key 结构化详情
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisKeyDetail {
    pub key: String,
    pub key_type: String,
    /// TTL（秒）：-1=永不过期，-2=键不存在，>=0=剩余秒数
    pub ttl: i64,
    pub size: usize,
    pub value: serde_json::Value,
}

/// 获取 Redis Key 的完整结构化值与 TTL
#[tauri::command]
pub async fn redis_key_detail(
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    key: String,
) -> Result<RedisKeyDetail, String> {
    let cfg = store.resolve_secrets(cfg);
    let (url, _tunnel) = redis_url_for_cfg(&cfg).await?;
    tokio::task::spawn_blocking(move || {
        let client = redis::Client::open(url).map_err(|e| e.to_string())?;
        let mut con = client.get_connection().map_err(|e| e.to_string())?;
        let key_type: String = redis::cmd("TYPE")
            .arg(&key)
            .query(&mut con)
            .map_err(|e| format!("读取 TYPE 失败: {e}"))?;
        let ttl: i64 = redis::cmd("TTL").arg(&key).query(&mut con).map_err(|error| error.to_string())?;

        let (size, value) = match key_type.as_str() {
            "string" => {
                let s: String = redis::cmd("GET").arg(&key).query(&mut con).map_err(|error| error.to_string())?;
                (s.len(), serde_json::Value::String(s))
            }
            "hash" => {
                let pairs: Vec<(String, String)> =
                    redis::cmd("HGETALL").arg(&key).query(&mut con).map_err(|error| error.to_string())?;
                let mut entries: Vec<serde_json::Value> = pairs
                    .into_iter()
                    .map(|(f, v)| serde_json::json!({ "field": f, "value": v }))
                    .collect();
                entries.sort_by(|a, b| a["field"].as_str().cmp(&b["field"].as_str()));
                (entries.len(), serde_json::Value::Array(entries))
            }
            "list" => {
                let items: Vec<String> = redis::cmd("LRANGE")
                    .arg(&key)
                    .arg(0)
                    .arg(499)
                    .query(&mut con)
                    .map_err(|error| error.to_string())?;
                let total: usize = redis::cmd("LLEN").arg(&key).query(&mut con).map_err(|error| error.to_string())?;
                (total, serde_json::json!(items))
            }
            "set" => {
                let mut items: Vec<String> =
                    redis::cmd("SMEMBERS").arg(&key).query(&mut con).map_err(|error| error.to_string())?;
                items.sort();
                (items.len(), serde_json::json!(items))
            }
            "zset" => {
                let pairs: Vec<(String, f64)> = redis::cmd("ZRANGE")
                    .arg(&key)
                    .arg(0)
                    .arg(499)
                    .arg("WITHSCORES")
                    .query(&mut con)
                    .map_err(|error| error.to_string())?;
                let total: usize = redis::cmd("ZCARD").arg(&key).query(&mut con).map_err(|error| error.to_string())?;
                let entries: Vec<serde_json::Value> = pairs
                    .into_iter()
                    .map(|(m, s)| serde_json::json!({ "member": m, "score": s }))
                    .collect();
                (total, serde_json::Value::Array(entries))
            }
            _ => (0, serde_json::Value::Null),
        };

        Ok(RedisKeyDetail {
            key,
            key_type,
            ttl,
            size,
            value,
        })
    })
    .await
    .map_err(|e| format!("读取 Redis Key 异常: {e}"))?
}

/// 更新 Redis Key 的值与 TTL（遵守只读模式）
#[tauri::command]
pub async fn redis_key_update(
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    key: String,
    key_type: String,
    original: serde_json::Value,
    value: serde_json::Value,
    ttl: Option<i64>,
) -> Result<(), String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止修改 Redis Key".into());
    }
    let (url, _tunnel) = redis_url_for_cfg(&cfg).await?;
    tokio::task::spawn_blocking(move || {
        let client = redis::Client::open(url).map_err(|e| e.to_string())?;
        let mut con = client.get_connection().map_err(|e| e.to_string())?;

        if !matches!(key_type.as_str(), "string" | "list" | "hash" | "set" | "zset") {
            return Err("该类型只支持查看".into());
        }
        if ttl.is_some_and(|seconds| seconds != -1 && !(1..=i64::from(i32::MAX)).contains(&seconds)) {
            return Err("TTL 必须为正整数或 -1".into());
        }
        redis::Script::new(include_str!("redis_replace.lua"))
            .key(&key)
            .key(format!("__dbconnector_edit_{}", uuid::Uuid::new_v4()))
            .arg(key_type)
            .arg(original.to_string())
            .arg(value.to_string())
            .arg(ttl.map(|seconds| seconds.to_string()).unwrap_or_default())
            .invoke::<i64>(&mut con)
            .map_err(|error| error.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| format!("更新 Redis Key 异常: {e}"))?
}

/// 删除 Redis Key（遵守只读模式）
#[tauri::command]
pub async fn redis_key_delete(
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    key: String,
) -> Result<bool, String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止删除 Redis Key".into());
    }
    let (url, _tunnel) = redis_url_for_cfg(&cfg).await?;
    tokio::task::spawn_blocking(move || {
        let client = redis::Client::open(url).map_err(|e| e.to_string())?;
        let mut con = client.get_connection().map_err(|e| e.to_string())?;
        let deleted: i64 = redis::cmd("DEL")
            .arg(&key)
            .query(&mut con)
            .map_err(|e| format!("DEL 失败: {e}"))?;
        Ok(deleted > 0)
    })
    .await
    .map_err(|e| format!("删除 Redis Key 异常: {e}"))?
}

fn redis_rows(key: &str, page_size: i64, offset: i64, url: &str) -> Result<RowsResult, String> {
    let client =
        redis::Client::open(url).map_err(|e| e.to_string())?;
    let mut con = client.get_connection().map_err(|e| e.to_string())?;

    let key_type: String = redis::cmd("TYPE")
        .arg(key)
        .query(&mut con)
        .unwrap_or_default();

    match key_type.as_str() {
        "string" => {
            let val: String =
                redis::cmd("GET").arg(key).query(&mut con).unwrap_or_default();
            Ok(RowsResult {
                columns: vec![
                    ColDef { name: "key".into(), data_type: "string".into() },
                    ColDef { name: "value".into(), data_type: "string".into() },
                ],
                rows: vec![serde_json::json!({ "key": key, "value": val })],
                total_rows: 1,
                fetched_rows: 1,
                offset: 0,
                page_size,
            })
        }
        "list" => {
            // LRANGE: start=offset, end=offset+page_size-1
            let vals: Vec<String> = redis::cmd("LRANGE")
                .arg(key)
                .arg(offset)
                .arg(offset.saturating_add(page_size).saturating_sub(1))
                .query(&mut con)
                .unwrap_or_default();
            let fetched = vals.len();
            let total: i64 = redis::cmd("LLEN").arg(key).query(&mut con).unwrap_or(0);
            let rows: Vec<serde_json::Value> = vals
                .into_iter()
                .enumerate()
                .map(|(i, v)| serde_json::json!({ "key": key, "index": offset as i64 + i as i64, "value": v }))
                .collect();
            Ok(RowsResult {
                columns: vec![
                    ColDef { name: "key".into(), data_type: "string".into() },
                    ColDef { name: "index".into(), data_type: "integer".into() },
                    ColDef { name: "value".into(), data_type: "string".into() },
                ],
                rows,
                total_rows: total,
                fetched_rows: fetched,
                offset,
                page_size,
            })
        }
        "set" => {
            let all: Vec<String> = redis::cmd("SMEMBERS")
                .arg(key)
                .query(&mut con)
                .unwrap_or_default();
            let total = all.len() as i64;
            let fetched = all.len().saturating_sub(offset as usize).min(page_size as usize);
            let rows: Vec<serde_json::Value> = all
                .into_iter()
                .skip(offset as usize)
                .take(page_size as usize)
                .map(|m| serde_json::json!({ "key": key, "member": m }))
                .collect();
            Ok(RowsResult {
                columns: vec![
                    ColDef { name: "key".into(), data_type: "string".into() },
                    ColDef { name: "member".into(), data_type: "string".into() },
                ],
                rows,
                total_rows: total,
                fetched_rows: fetched,
                offset,
                page_size,
            })
        }
        "zset" => {
            let vals: Vec<(String, f64)> = redis::cmd("ZRANGE")
                .arg(key)
                .arg(offset)
                .arg(offset.saturating_add(page_size).saturating_sub(1))
                .arg("WITHSCORES")
                .query(&mut con)
                .unwrap_or_default();
            let fetched = vals.len();
            let total: i64 = redis::cmd("ZCARD")
                .arg(key)
                .query(&mut con)
                .unwrap_or(0);
            let rows: Vec<serde_json::Value> = vals
                .into_iter()
                .map(|(m, s)| serde_json::json!({ "key": key, "member": m, "score": s }))
                .collect();
            Ok(RowsResult {
                columns: vec![
                    ColDef { name: "key".into(), data_type: "string".into() },
                    ColDef { name: "member".into(), data_type: "string".into() },
                    ColDef { name: "score".into(), data_type: "double".into() },
                ],
                rows,
                total_rows: total,
                fetched_rows: fetched,
                offset,
                page_size,
            })
        }
        "hash" => {
            let all: Vec<(String, String)> = redis::cmd("HGETALL")
                .arg(key)
                .query(&mut con)
                .unwrap_or_default();
            let total = all.len() as i64;
            let fetched = all.len().saturating_sub(offset as usize).min(page_size as usize);
            let rows: Vec<serde_json::Value> = all
                .into_iter()
                .skip(offset as usize)
                .take(page_size as usize)
                .map(|(f, v)| serde_json::json!({ "key": key, "field": f, "value": v }))
                .collect();
            Ok(RowsResult {
                columns: vec![
                    ColDef { name: "key".into(), data_type: "string".into() },
                    ColDef { name: "field".into(), data_type: "string".into() },
                    ColDef { name: "value".into(), data_type: "string".into() },
                ],
                rows,
                total_rows: total,
                fetched_rows: fetched,
                offset,
                page_size,
            })
        }
        _ => Ok(RowsResult {
            columns: vec![],
            rows: vec![],
            total_rows: 0,
            fetched_rows: 0,
            offset,
            page_size,
        }),
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// Tauri 命令
// ──────────────────────────────────────────────────────────────────────────────

/// 获取数据库表/键列表
#[tauri::command]
pub async fn db_databases(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
) -> Result<Vec<String>, String> {
    let cfg = store.resolve_secrets(cfg);
    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(&cfg).await?;
            mysql_accessible_databases(&pool).await
        }
        DbKind::Postgres => {
            let pool = pools.get_postgres_pool(&cfg).await?;
            let databases: Vec<String> = sqlx::query_scalar(
                "SELECT datname FROM pg_database WHERE datallowconn AND NOT datistemplate AND has_database_privilege(datname, 'CONNECT') ORDER BY datname",
            )
                .fetch_all(&pool)
                .await
                .map_err(|e| format!("查询可访问数据库失败: {}", e))?;
            Ok(databases)
        }
        DbKind::Sqlite | DbKind::DuckDb => Ok(vec![cfg.database.trim().to_string()]),
        DbKind::Redis => Ok(vec![]),
        DbKind::Mssql => crate::drivers_ext::mssql_databases(&cfg).await,
        DbKind::MongoDb => crate::drivers_ext::mongodb_databases(&cfg).await,
        DbKind::ClickHouse => crate::drivers_ext::clickhouse_databases(&cfg).await,
    }
}

pub(crate) async fn schema_tables_internal(
    cfg: &ConnectionConfig,
    pools: Option<&PoolManager>,
) -> Result<Vec<TableInfo>, String> {
    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let db = cfg.database.trim();
            if let Some(pm) = pools {
                let pool = pm.get_mysql_pool(cfg).await?;
                if db.is_empty() {
                    mysql_all_accessible_tables(&pool).await
                } else {
                    mysql_tables(db, &pool).await
                }
            } else {
                let conn = open_mysql_pool(cfg, 1).await?;
                if db.is_empty() {
                    mysql_all_accessible_tables(&conn.pool).await
                } else {
                    mysql_tables(db, &conn.pool).await
                }
            }
        }
        crate::model::DbKind::Postgres => {
            let (_owned, pool) = if let Some(pm) = pools {
                (None, pm.get_postgres_pool(cfg).await?)
            } else {
                let conn = open_postgres_pool(cfg, 1).await?;
                let p = conn.pool.clone();
                (Some(conn), p)
            };

            // 动态获取可访问的 schema（避免写死 public）
            let schemas: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT table_schema FROM information_schema.tables \
                 WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
                 ORDER BY table_schema",
            )
            .fetch_all(&pool)
            .await
            .map_err(|error| format!("查询数据库对象失败: {error}"))?;

            let target_schema = if schemas.contains(&"public".to_string()) {
                "public".to_string()
            } else if let Some(first) = schemas.first() {
                first.clone()
            } else {
                return Ok(vec![]);
            };

            postgres_tables(&target_schema, &pool).await
        }
        crate::model::DbKind::Sqlite => {
            let conn = rusqlite::Connection::open(&cfg.database)
                .map_err(|e| crate::error_diag::diagnose_db_error(cfg, &e.to_string(), false).to_user_message())?;
            sqlite_tables(&conn)
        }
        crate::model::DbKind::Redis => {
            let via_ssh = crate::db_connect::ssh_enabled(cfg);
            let (url, _tunnel) = redis_url_for_cfg(cfg).await?;
            redis_keys(&url, "*")
                .map_err(|e| crate::error_diag::diagnose_db_error(cfg, &e, via_ssh).to_user_message())
        }
        DbKind::Mssql => crate::drivers_ext::mssql_tables(cfg).await,
        DbKind::MongoDb => crate::drivers_ext::mongodb_tables(cfg).await,
        DbKind::ClickHouse => crate::drivers_ext::clickhouse_tables(cfg).await,
        DbKind::DuckDb => crate::drivers_ext::duckdb_tables(cfg).await,
    }
}

/// 获取数据库表/键列表
#[tauri::command]
pub async fn db_schema_tables(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
) -> Result<Vec<TableInfo>, String> {
    let cfg = store.resolve_secrets(cfg);
    schema_tables_internal(&cfg, Some(&pools)).await
}

/// 获取表结构详情（Tauri 命令入口）
#[tauri::command]
pub async fn db_table_info(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    table: String,
) -> Result<TableDetail, String> {
    let cfg = store.resolve_secrets(cfg);
    table_info_internal(&pools, &cfg, &table).await
}

pub(crate) async fn table_info_internal(
    pools: &PoolManager,
    cfg: &ConnectionConfig,
    table: &str,
) -> Result<TableDetail, String> {
    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(cfg).await?;
            let (db, table_name) = mysql_table_ref(cfg, table, &pool).await?;

            let row: Option<(String, String, String, Option<String>, Option<String>)> =
                sqlx::query_as(
                    "SELECT TABLE_NAME, TABLE_SCHEMA, TABLE_TYPE, ENGINE, TABLE_COMMENT FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
                )
                .bind(&db)
                .bind(&table_name)
                .fetch_optional(&pool)
                .await
                .map_err(|e| format!("查询失败: {}", e))?;

            let (tname, tschema, ttype, engine, comment) =
                row.ok_or_else(|| format!("表 {}.{} 不存在", db, table_name))?;

            let table_info = TableInfo {
                name: if cfg.database.trim().is_empty() {
                    mysql_display_name(&tschema, &tname)
                } else {
                    tname.clone()
                },
                schema: Some(tschema),
                table_type: ttype,
                engine,
                comment,
            };

            let mut columns = mysql_columns(&table_name, &db, &pool).await?;
            let indexes = mysql_indexes(&table_name, &db, &pool).await?;
            let foreign_keys = mysql_foreign_keys(&table_name, &db, &pool).await?;
            mark_foreign_key_columns(&mut columns, &foreign_keys);

            Ok(TableDetail {
                table: table_info,
                columns,
                indexes,
                foreign_keys,
            })
        }
        crate::model::DbKind::Postgres => {
            let db = cfg.database.trim();
            let pool = pools.get_postgres_pool(cfg).await?;

            // 在所有用户 schema 中查找该表（优先 public）
            let row: Option<(String, String, String)> = sqlx::query_as(
                "SELECT table_name, table_schema, table_type FROM information_schema.tables \
                 WHERE table_name = $1 AND table_schema NOT IN ('pg_catalog', 'information_schema') \
                 ORDER BY (table_schema = 'public') DESC \
                 LIMIT 1",
            )
            .bind(table)
            .fetch_optional(&pool)
            .await
            .map_err(|e| format!("查询失败: {}", e))?;

            let (tname, tschema, ttype) =
                row.ok_or_else(|| format!("表「{}」不存在于数据库「{}」中", table, db))?;

            let table_info = TableInfo {
                name: tname,
                schema: Some(tschema.clone()),
                table_type: ttype,
                engine: None,
                comment: None,
            };

            let mut columns = postgres_columns(table, &tschema, &pool).await?;
            let indexes = postgres_indexes(table, &tschema, &pool).await?;
            let foreign_keys = postgres_foreign_keys(table, &tschema, &pool).await?;
            mark_foreign_key_columns(&mut columns, &foreign_keys);

            Ok(TableDetail {
                table: table_info,
                columns,
                indexes,
                foreign_keys,
            })
        }
        crate::model::DbKind::Sqlite => {
            let conn = rusqlite::Connection::open(&cfg.database)
                .map_err(|e| format!("打开失败: {}", e))?;

            let tables = sqlite_tables(&conn)?;
            let table_info = tables
                .into_iter()
                .find(|t| t.name == table)
                .ok_or_else(|| format!("表 {} 不存在", table))?;

            let mut columns = sqlite_columns(table, &conn)?;
            let indexes = sqlite_indexes(table, &conn)?;
            let foreign_keys = sqlite_foreign_keys(table, &conn)?;
            mark_foreign_key_columns(&mut columns, &foreign_keys);

            Ok(TableDetail {
                table: table_info,
                columns,
                indexes,
                foreign_keys,
            })
        }
        crate::model::DbKind::Redis => Ok(TableDetail {
            table: TableInfo {
                name: table.to_string(),
                schema: None,
                table_type: "redis:key".to_string(),
                engine: None,
                comment: None,
            },
            columns: vec![],
            indexes: vec![],
            foreign_keys: vec![],
        }),
        DbKind::Mssql => crate::drivers_ext::mssql_table_info(cfg, table).await,
        DbKind::MongoDb => crate::drivers_ext::mongodb_table_info(cfg, table).await,
        DbKind::ClickHouse => crate::drivers_ext::clickhouse_table_info(cfg, table).await,
        DbKind::DuckDb => crate::drivers_ext::duckdb_table_info(cfg, table).await,
    }
}

/// 批量加载当前数据库所有非视图表的列、索引与外键信息（供 ER 图视图使用，最多 120 张表）
#[tauri::command]
pub async fn db_schema_er(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
) -> Result<Vec<TableDetail>, String> {
    let cfg = store.resolve_secrets(cfg);
    if matches!(cfg.kind, DbKind::Redis | DbKind::MongoDb) {
        return Err(format!("{} 不支持关系型 ER 图", cfg.kind.display_name()));
    }
    let all_tables = schema_tables_internal(&cfg, Some(&pools)).await?;
    let tables: Vec<TableInfo> = all_tables
        .into_iter()
        .filter(|t| !t.table_type.to_ascii_uppercase().contains("VIEW"))
        .take(120)
        .collect();

    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(&cfg).await?;
            let mut details = Vec::with_capacity(tables.len());
            for t in tables {
                let db = t.schema.clone().unwrap_or_else(|| cfg.database.clone());
                let raw_name = mysql_split_display_name(&t.name)
                    .map(|(_, n)| n.to_string())
                    .unwrap_or_else(|| t.name.clone());
                let mut columns = mysql_columns(&raw_name, &db, &pool).await.unwrap_or_default();
                let indexes = mysql_indexes(&raw_name, &db, &pool).await.unwrap_or_default();
                let foreign_keys = mysql_foreign_keys(&raw_name, &db, &pool).await.unwrap_or_default();
                mark_foreign_key_columns(&mut columns, &foreign_keys);
                details.push(TableDetail {
                    table: t,
                    columns,
                    indexes,
                    foreign_keys,
                });
            }
            Ok(details)
        }
        DbKind::Postgres => {
            let pool = pools.get_postgres_pool(&cfg).await?;
            let mut details = Vec::with_capacity(tables.len());
            for t in tables {
                let schema = t.schema.clone().unwrap_or_else(|| "public".into());
                let mut columns = postgres_columns(&t.name, &schema, &pool).await.unwrap_or_default();
                let indexes = postgres_indexes(&t.name, &schema, &pool).await.unwrap_or_default();
                let foreign_keys = postgres_foreign_keys(&t.name, &schema, &pool).await.unwrap_or_default();
                mark_foreign_key_columns(&mut columns, &foreign_keys);
                details.push(TableDetail {
                    table: t,
                    columns,
                    indexes,
                    foreign_keys,
                });
            }
            Ok(details)
        }
        DbKind::Sqlite => {
            let path = cfg.database.clone();
            tokio::task::spawn_blocking(move || {
                let conn = rusqlite::Connection::open(&path)
                    .map_err(|e| format!("打开失败: {}", e))?;
                let mut details = Vec::with_capacity(tables.len());
                for t in tables {
                    let mut columns = sqlite_columns(&t.name, &conn).unwrap_or_default();
                    let indexes = sqlite_indexes(&t.name, &conn).unwrap_or_default();
                    let foreign_keys = sqlite_foreign_keys(&t.name, &conn).unwrap_or_default();
                    mark_foreign_key_columns(&mut columns, &foreign_keys);
                    details.push(TableDetail {
                        table: t,
                        columns,
                        indexes,
                        foreign_keys,
                    });
                }
                Ok(details)
            })
            .await
            .map_err(|e| format!("加载 ER 数据失败: {e}"))?
        }
        DbKind::Mssql | DbKind::ClickHouse | DbKind::DuckDb => {
            let mut details = Vec::with_capacity(tables.len());
            for t in tables {
                if let Ok(d) = table_info_internal(&pools, &cfg, &t.name).await {
                    details.push(d);
                }
            }
            Ok(details)
        }
        DbKind::Redis | DbKind::MongoDb => Ok(vec![]),
    }
}

async fn table_rows_internal(
    pools: &PoolManager,
    cfg: &ConnectionConfig,
    table: &str,
    page_size: i64,
    offset: i64,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    order_dir: Option<&str>,
) -> Result<RowsResult, String> {
    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(cfg).await?;
            let (db, table_name) = mysql_table_ref(cfg, table, &pool).await?;
            mysql_rows(&table_name, &db, page_size, offset, where_clause, order_by, order_dir, &pool).await
        }
        crate::model::DbKind::Postgres => {
            let pool = pools.get_postgres_pool(cfg).await?;

            // 先查该表属于哪个 schema
            let schema: Option<String> = sqlx::query_scalar(
                "SELECT table_schema FROM information_schema.tables \
                 WHERE table_name = $1 AND table_schema NOT IN ('pg_catalog', 'information_schema') \
                 ORDER BY (table_schema = 'public') DESC LIMIT 1",
            )
            .bind(table)
            .fetch_optional(&pool)
            .await
            .map_err(|e| format!("查询表 schema 失败: {}", e))?;

            let schema = schema.unwrap_or_else(|| "public".to_string());
            postgres_rows(table, &schema, page_size, offset, where_clause, order_by, order_dir, &pool).await
        }
        crate::model::DbKind::Sqlite => {
            let conn = rusqlite::Connection::open(&cfg.database)
                .map_err(|e| format!("打开失败: {}", e))?;
            sqlite_rows(table, page_size, offset, where_clause, order_by, order_dir, &conn)
        }
        crate::model::DbKind::Redis => {
            let (url, _tunnel) = redis_url_for_cfg(cfg).await?;
            redis_rows(table, page_size, offset, &url)
        }
        DbKind::Mssql => {
            crate::drivers_ext::mssql_table_rows(cfg, table, page_size, offset, where_clause, order_by, order_dir).await
        }
        DbKind::MongoDb => {
            crate::drivers_ext::mongodb_table_rows(cfg, table, page_size, offset, where_clause, order_by, order_dir).await
        }
        DbKind::ClickHouse => {
            crate::drivers_ext::clickhouse_table_rows(cfg, table, page_size, offset, where_clause, order_by, order_dir).await
        }
        DbKind::DuckDb => {
            crate::drivers_ext::duckdb_table_rows(cfg, table, page_size, offset, where_clause, order_by, order_dir).await
        }
    }
}

/// 获取表行预览（分页 + 可选 WHERE 筛选与排序）
#[tauri::command]
pub async fn db_table_rows(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    table: String,
    page_size: Option<i64>,
    offset: Option<i64>,
    where_clause: Option<String>,
    order_by: Option<String>,
    order_dir: Option<String>,
) -> Result<RowsResult, String> {
    let cfg = store.resolve_secrets(cfg);
    let page_size = page_size.unwrap_or(100).max(1).min(1000);
    let offset = offset.unwrap_or(0).max(0);
    table_rows_internal(
        &pools,
        &cfg,
        &table,
        page_size,
        offset,
        where_clause.as_deref(),
        order_by.as_deref(),
        order_dir.as_deref(),
    )
    .await
}

fn validate_row_change_statements(statements: &[String], kind: DbKind) -> Result<(), String> {
    use sqlparser::ast::Statement;
    use sqlparser::dialect::{Dialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};
    let dialect: &dyn Dialect = match kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => &MySqlDialect {},
        DbKind::Postgres => &PostgreSqlDialect {},
        DbKind::Sqlite => &SQLiteDialect {},
        other => return Err(format!("{} 暂不支持表格行内编辑，请在查询编辑器中执行语句", other.display_name())),
    };
    if statements.is_empty() { return Err("没有可提交的数据变更".into()); }
    for sql in statements {
        let parsed = sqlparser::parser::Parser::parse_sql(dialect, sql).map_err(|error| error.to_string())?;
        let allowed = match parsed.as_slice() {
            [Statement::Insert(_)] => true,
            [Statement::Update { selection, .. }] => selection.is_some(),
            [Statement::Delete(delete)] => delete.selection.is_some(),
            _ => false,
        };
        if !allowed { return Err("行编辑只允许单条 INSERT 或带 WHERE 的 UPDATE/DELETE".into()); }
    }
    Ok(())
}

fn single_row(affected: u64) -> Result<u64, String> {
    if affected != 1 {
        return Err(format!("单行编辑影响了 {affected} 行，事务已中止，请刷新数据后再编辑"));
    }
    Ok(affected)
}

fn apply_sqlite_row_changes(path: &str, statements: &[String]) -> Result<u64, String> {
    let mut conn = rusqlite::Connection::open(path).map_err(|e| format!("打开 SQLite 失败: {e}"))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|e| format!("启用外键失败: {e}"))?;
    let tx = conn.transaction().map_err(|e| format!("开启事务失败: {e}"))?;
    let mut affected = 0u64;
    for stmt in statements {
        let n = tx
            .execute(stmt, [])
            .map_err(|e| format!("数据变更失败，事务已回滚：{e}"))?;
        affected += single_row(n as u64)?;
    }
    tx.commit().map_err(|e| format!("提交事务失败: {e}"))?;
    Ok(affected)
}

/// 事务化提交表数据行内编辑（INSERT / UPDATE / DELETE）
#[tauri::command]
pub async fn db_apply_row_changes(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    statements: Vec<String>,
) -> Result<u64, String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止修改表数据".into());
    }
    validate_row_change_statements(&statements, cfg.kind)?;

    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(&cfg).await?;
            let mut tx = pool.begin().await.map_err(|e| format!("开启事务失败: {e}"))?;
            let mut affected = 0u64;
            for stmt in &statements {
                let res = sqlx::query(stmt)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| format!("数据变更失败，事务已回滚：{e}"))?;
                affected += single_row(res.rows_affected())?;
            }
            tx.commit().await.map_err(|e| format!("提交事务失败: {e}"))?;
            Ok(affected)
        }
        DbKind::Postgres => {
            let pool = pools.get_postgres_pool(&cfg).await?;
            let mut tx = pool.begin().await.map_err(|e| format!("开启事务失败: {e}"))?;
            let mut affected = 0u64;
            for stmt in &statements {
                let res = sqlx::query(stmt)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| format!("数据变更失败，事务已回滚：{e}"))?;
                affected += single_row(res.rows_affected())?;
            }
            tx.commit().await.map_err(|e| format!("提交事务失败: {e}"))?;
            Ok(affected)
        }
        DbKind::Sqlite => {
            let path = cfg.database.clone();
            tokio::task::spawn_blocking(move || apply_sqlite_row_changes(&path, &statements))
                .await
                .map_err(|e| format!("执行异常: {e}"))?
        }
        other => Err(format!("{} 暂不支持关系表行内编辑", other.display_name())),
    }
}

pub const DEFAULT_QUERY_MAX_ROWS: usize = 5_000;
pub const HARD_QUERY_MAX_ROWS: usize = 100_000;

/// 通用 SQL 执行结果（支持大结果集安全截断与多语句多结果集）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbExecuteResult {
    pub columns: Vec<String>,
    pub rows: Vec<serde_json::Value>,
    pub row_count: usize,
    pub duration_ms: u128,
    /// 结果是否因触达单次查询行数上限而被安全截断
    #[serde(default)]
    pub truncated: bool,
    /// 本次生效的行数上限
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<usize>,
    /// 多语句执行时对应的 SQL 文本
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    /// 多语句顺序执行返回的全部结果集（单语句为 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_sets: Option<Vec<DbExecuteResult>>,
}

impl DbExecuteResult {
    pub fn simple(
        columns: Vec<String>,
        rows: Vec<serde_json::Value>,
        row_count: usize,
        duration_ms: u128,
    ) -> Self {
        Self {
            columns,
            rows,
            row_count,
            duration_ms,
            truncated: false,
            max_rows: None,
            statement: None,
            result_sets: None,
        }
    }

    pub fn apply_row_limit(&mut self, max_rows: usize) {
        self.max_rows = Some(max_rows);
        if self.rows.len() > max_rows {
            self.rows.truncate(max_rows);
            self.row_count = self.rows.len();
            self.truncated = true;
        }
    }
}

const REDIS_READ_COMMANDS: &[&str] = &[
    "GET", "MGET", "STRLEN", "GETRANGE", "HGET", "HMGET", "HGETALL", "HKEYS", "HVALS", "HLEN",
    "HEXISTS", "LRANGE", "LLEN", "LINDEX", "SMEMBERS", "SCARD", "SISMEMBER", "ZRANGE", "ZREVRANGE",
    "ZCARD", "ZSCORE", "ZCOUNT", "TYPE", "TTL", "PTTL", "EXISTS", "KEYS", "SCAN", "DBSIZE", "INFO",
    "PING", "ECHO", "TIME",
];

/// 剥离 SQL 开头的空白、行注释（--）与块注释（/* ... */）
fn strip_leading_sql_comments(sql: &str) -> &str {
    let mut s = sql;
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map(|(_, after)| after).unwrap_or("");
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map(|(_, after)| after).unwrap_or("");
        } else {
            return s;
        }
    }
}

fn is_read_only_statement(st: &sqlparser::ast::Statement) -> bool {
    use sqlparser::ast::{SetExpr, Statement};
    match st {
        Statement::Query(q) => {
            // 禁止 SELECT ... INTO 新表
            if let SetExpr::Select(sel) = q.body.as_ref() {
                if sel.into.is_some() {
                    return false;
                }
            }
            // 禁止 PostgreSQL 数据修改 CTE（如 WITH d AS (DELETE ...) SELECT ...）
            if let Some(with) = &q.with {
                for cte in &with.cte_tables {
                    if let SetExpr::Select(sel) = cte.query.body.as_ref() {
                        if sel.into.is_some() {
                            return false;
                        }
                    }
                }
            }
            true
        }
        Statement::Explain { analyze, statement, .. } => {
            // EXPLAIN ANALYZE 会实际执行内部语句，必须校验内部语句只读
            if *analyze {
                is_read_only_statement(statement)
            } else {
                true
            }
        }
        Statement::ExplainTable { .. }
        | Statement::ShowTables { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowVariable { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowFunctions { .. } => true,
        Statement::Pragma { name, is_eq: false, .. } => matches!(
            name.to_string().to_ascii_lowercase().as_str(),
            "table_info" | "table_xinfo" | "index_list" | "index_info" | "index_xinfo"
            | "foreign_key_list" | "database_list" | "compile_options"
        ),
        _ => false,
    }
}

fn is_connection_broken_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("broken pipe")
        || lower.contains("connection reset")
        || lower.contains("connection refused")
        || lower.contains("connection closed")
        || lower.contains("unexpected eof")
        || lower.contains("pool closed")
        || lower.contains("server has gone away")
        || lower.contains("io error")
}

/// 判断语句是否为只读操作（用于连接只读模式后端强拦截）
pub fn is_read_only_sql(sql: &str, kind: DbKind) -> bool {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return true;
    }
    if kind == DbKind::Redis {
        let cmd = trimmed.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
        return REDIS_READ_COMMANDS.contains(&cmd.as_str());
    }

    if kind == DbKind::MongoDb {
        let lower = trimmed.to_ascii_lowercase();
        if lower == "show dbs"
            || lower == "show databases"
            || lower == "show collections"
            || lower == "show tables"
            || (lower.starts_with("db.") && lower.contains(".find("))
        {
            return true;
        }
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(first_key) = map.keys().next() {
                return matches!(
                    first_key.to_ascii_lowercase().as_str(),
                    "ping" | "find" | "count" | "distinct" | "aggregate" | "listcollections" | "listdatabases" | "dbstats" | "collstats" | "explain"
                );
            }
        }
        return false;
    }

    let s = strip_leading_sql_comments(trimmed);
    let upper = s.to_ascii_uppercase();

    let dialect: Box<dyn sqlparser::dialect::Dialect> = match kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            Box::new(sqlparser::dialect::MySqlDialect {})
        }
        DbKind::Postgres => Box::new(sqlparser::dialect::PostgreSqlDialect {}),
        DbKind::Mssql => Box::new(sqlparser::dialect::MsSqlDialect {}),
        DbKind::ClickHouse => Box::new(sqlparser::dialect::ClickHouseDialect {}),
        DbKind::DuckDb => Box::new(sqlparser::dialect::DuckDbDialect {}),
        _ => Box::new(sqlparser::dialect::SQLiteDialect {}),
    };
    if let Ok(stmts) = sqlparser::parser::Parser::parse_sql(dialect.as_ref(), trimmed) {
        if !stmts.is_empty() {
            return stmts.iter().all(is_read_only_statement);
        }
    }

    // sqlparser 无法解析的方言只读语法兜底（如 SHOW INDEX / PRAGMA table_info）
    if upper.starts_with("SHOW ")
        || upper.starts_with("DESCRIBE ")
        || upper.starts_with("DESC ")
    {
        return !upper.contains(';');
    }
    if upper.starts_with("EXPLAIN ") && !upper.contains("ANALYZE") {
        return !upper.contains(';');
    }
    if kind == DbKind::Sqlite {
        if let Some((pragma, argument)) = upper.trim_end_matches(';').split_once('(') {
            let metadata = matches!(pragma.trim_end(), "PRAGMA TABLE_INFO" | "PRAGMA TABLE_XINFO"
                | "PRAGMA INDEX_LIST" | "PRAGMA INDEX_INFO" | "PRAGMA INDEX_XINFO" | "PRAGMA FOREIGN_KEY_LIST");
            return metadata && argument.strip_suffix(')').is_some_and(|name| {
                !name.is_empty() && name.chars().all(|letter| letter.is_alphanumeric() || letter == '_')
            });
        }
    }
    false
}

/// 取消正在执行的查询
#[tauri::command]
pub async fn db_cancel_query(
    queries: State<'_, QueryManager>,
    query_id: String,
) -> Result<bool, String> {
    Ok(queries.cancel(&query_id).await)
}

fn is_read_statement(sql: &str) -> bool {
    let stripped = strip_leading_sql_comments(sql);
    let upper = stripped.to_ascii_uppercase();
    upper.starts_with("SELECT")
        || upper.starts_with("SHOW")
        || upper.starts_with("DESCRIBE")
        || upper.starts_with("DESC ")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("PRAGMA")
        || upper.starts_with("WITH")
        || upper.starts_with("VALUES")
        || upper.starts_with("TABLE")
}

/// 通用 SQL 执行（MySQL / PostgreSQL / SQLite / Redis / 扩展引擎）
/// 支持只读拦截、服务端真实取消、超时自动中断、大查询行数上限保护与多语句多结果集
#[tauri::command]
pub async fn db_execute(
    pools: State<'_, PoolManager>,
    queries: State<'_, QueryManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    sql: String,
    query_id: Option<String>,
    timeout_secs: Option<u64>,
    max_rows: Option<usize>,
) -> Result<DbExecuteResult, String> {
    let cfg = store.resolve_secrets(cfg);
    let sql = sql.trim();
    if sql.is_empty() {
        return Err("SQL 语句不能为空".into());
    }

    let effective_max_rows = max_rows
        .unwrap_or(DEFAULT_QUERY_MAX_ROWS)
        .clamp(1, HARD_QUERY_MAX_ROWS);

    // 对关系型/SQL 引擎拆分多条语句；Redis / MongoDB 保持整条命令原样执行
    let statements: Vec<String> = if matches!(cfg.kind, DbKind::Redis | DbKind::MongoDb) {
        vec![sql.to_string()]
    } else {
        let split = crate::import::split_sql_statements(sql);
        if split.is_empty() {
            vec![sql.to_string()]
        } else {
            split
        }
    };

    if cfg.read_only == Some(true) {
        for stmt in &statements {
            if !is_read_only_sql(stmt, cfg.kind) {
                return Err("当前连接处于只读模式，已拦截写操作".into());
            }
        }
    }

    let timeout = Duration::from_secs(timeout_secs.unwrap_or(60).clamp(1, 600));
    let qid_owned = query_id.filter(|s| !s.is_empty());
    let cancel_rx = match qid_owned.as_deref() {
        Some(qid) => Some(queries.register(qid).await),
        None => None,
    };

    let exec_fut = async {
        let total_started = std::time::Instant::now();
        let mut results: Vec<DbExecuteResult> = Vec::with_capacity(statements.len());

        for stmt in &statements {
            let is_read = is_read_statement(stmt);
            let mut single = match cfg.kind {
                DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
                    mysql_execute(
                        &pools,
                        &queries,
                        qid_owned.as_deref(),
                        &cfg,
                        stmt,
                        is_read,
                        effective_max_rows,
                    )
                    .await?
                }
                DbKind::Postgres => {
                    postgres_execute(
                        &pools,
                        &queries,
                        qid_owned.as_deref(),
                        &cfg,
                        stmt,
                        is_read,
                        effective_max_rows,
                    )
                    .await?
                }
                DbKind::Redis => redis_execute(&cfg, stmt).await?,
                DbKind::Sqlite => {
                    sqlite_execute(
                        &queries,
                        qid_owned.as_deref(),
                        &cfg,
                        stmt,
                        is_read,
                        effective_max_rows,
                    )
                    .await?
                }
                DbKind::Mssql => {
                    let mut r =
                        crate::drivers_ext::mssql_execute(&cfg, stmt, timeout.as_secs()).await?;
                    r.apply_row_limit(effective_max_rows);
                    r
                }
                DbKind::MongoDb => {
                    let mut r =
                        crate::drivers_ext::mongodb_execute(&cfg, stmt, timeout.as_secs()).await?;
                    r.apply_row_limit(effective_max_rows);
                    r
                }
                DbKind::ClickHouse => {
                    let mut r =
                        crate::drivers_ext::clickhouse_execute(&cfg, stmt, timeout.as_secs())
                            .await?;
                    r.apply_row_limit(effective_max_rows);
                    r
                }
                DbKind::DuckDb => {
                    let mut r =
                        crate::drivers_ext::duckdb_execute(&cfg, stmt, timeout.as_secs()).await?;
                    r.apply_row_limit(effective_max_rows);
                    r
                }
            };
            single.statement = Some(stmt.clone());
            results.push(single);
        }

        if results.len() == 1 {
            let mut only = results.remove(0);
            only.statement = None;
            Ok(only)
        } else {
            let primary = results
                .iter()
                .find(|r| !r.columns.is_empty() && r.columns.as_slice() != ["affected_rows"])
                .or_else(|| results.last())
                .cloned()
                .unwrap_or_else(|| DbExecuteResult::simple(vec![], vec![], 0, 0));
            let any_truncated = results.iter().any(|r| r.truncated);
            Ok(DbExecuteResult {
                columns: primary.columns,
                rows: primary.rows,
                row_count: primary.row_count,
                duration_ms: total_started.elapsed().as_millis(),
                truncated: any_truncated,
                max_rows: Some(effective_max_rows),
                statement: primary.statement,
                result_sets: Some(results),
            })
        }
    };

    let result = match cancel_rx {
        Some(rx) => {
            tokio::select! {
                res = exec_fut => res,
                _ = rx => Err("查询已取消（已向数据库服务端发送终止指令）。若涉及写入，请刷新核对结果".into()),
                _ = tokio::time::sleep(timeout) => {
                    if let Some(qid) = qid_owned.as_deref() {
                        if let Some(target) = queries.take_server_target(qid).await {
                            send_server_cancel(target).await;
                        }
                    }
                    Err(format!("查询超时（{}秒，已尝试向服务端取消查询）。若涉及写入，请刷新核对结果", timeout.as_secs()))
                }
            }
        }
        None => {
            tokio::select! {
                res = exec_fut => res,
                _ = tokio::time::sleep(timeout) => Err(format!("查询超时（{}秒）。若涉及写入，请刷新核对执行结果后再重试", timeout.as_secs())),
            }
        }
    };

    if let Some(qid) = qid_owned.as_deref() {
        queries.finish(qid).await;
    }
    if let Err(ref err) = result {
        if is_connection_broken_error(err) {
            pools.disconnect(&cfg.id).await;
        }
    }
    result
}

// ──────────────────────────────────────────────────────────────────────────────
// MySQL 通用执行（支持 CONNECTION_ID 服务端取消与流式行数上限保护）
// ──────────────────────────────────────────────────────────────────────────────

async fn mysql_execute(
    pools: &PoolManager,
    queries: &QueryManager,
    query_id: Option<&str>,
    cfg: &ConnectionConfig,
    sql: &str,
    is_read: bool,
    max_rows: usize,
) -> Result<DbExecuteResult, String> {
    use sqlx::Connection;
    use std::time::Instant;

    let started = Instant::now();
    let pool = pools.get_mysql_pool(cfg).await?;
    let mut connection = pool.acquire().await.map_err(|error| error.to_string())?;
    connection.close_on_drop();

    // 获取当前会话 CONNECTION_ID 并注册服务端取消目标（KILL QUERY <id>）
    if let Some(qid) = query_id {
        if let Ok(conn_id) = sqlx::query_scalar::<_, u64>("SELECT CONNECTION_ID()")
            .fetch_one(&mut *connection)
            .await
        {
            queries
                .set_server_target(
                    qid,
                    ServerCancelTarget::MySql {
                        pool: pool.clone(),
                        conn_id,
                    },
                )
                .await;
        }
    }

    if is_read || cfg.read_only == Some(true) {
        let mut columns: Vec<String> = Vec::new();
        let mut json_rows: Vec<serde_json::Value> = Vec::new();
        let mut truncated = false;

        if cfg.read_only == Some(true) {
            let mut transaction = connection
                .begin_with("START TRANSACTION READ ONLY")
                .await
                .map_err(|error| error.to_string())?;
            {
                let mut stream = sqlx::query(sql).fetch(&mut *transaction);
                while let Some(row) = stream
                    .try_next()
                    .await
                    .map_err(|error| error.to_string())?
                {
                    if columns.is_empty() {
                        columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                    }
                    if json_rows.len() >= max_rows {
                        truncated = true;
                        break;
                    }
                    let mut map = serde_json::Map::new();
                    for col in row.columns() {
                        let idx = col.ordinal();
                        let name = col.name().to_string();
                        map.insert(name, mysql_val_to_json(&row, idx));
                    }
                    json_rows.push(serde_json::Value::Object(map));
                }
            }
            let _ = transaction.rollback().await;
        } else {
            let mut stream = sqlx::query(sql).fetch(&mut *connection);
            while let Some(row) = stream
                .try_next()
                .await
                .map_err(|error| format!("查询失败: {error}"))?
            {
                if columns.is_empty() {
                    columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                }
                if json_rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                let mut map = serde_json::Map::new();
                for col in row.columns() {
                    let idx = col.ordinal();
                    let name = col.name().to_string();
                    map.insert(name, mysql_val_to_json(&row, idx));
                }
                json_rows.push(serde_json::Value::Object(map));
            }
        }

        Ok(DbExecuteResult {
            row_count: json_rows.len(),
            columns,
            rows: json_rows,
            duration_ms: started.elapsed().as_millis(),
            truncated,
            max_rows: Some(max_rows),
            statement: None,
            result_sets: None,
        })
    } else {
        let affected = sqlx::query(sql)
            .execute(&mut *connection)
            .await
            .map_err(|e| format!("执行失败: {}", e))?
            .rows_affected();
        Ok(DbExecuteResult::simple(
            vec!["affected_rows".into()],
            vec![serde_json::json!({ "affected_rows": affected })],
            0,
            started.elapsed().as_millis(),
        ))
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// PostgreSQL 通用执行（支持 pg_cancel_backend 服务端取消与流式行数上限保护）
// ──────────────────────────────────────────────────────────────────────────────

async fn postgres_execute(
    pools: &PoolManager,
    queries: &QueryManager,
    query_id: Option<&str>,
    cfg: &ConnectionConfig,
    sql: &str,
    is_read: bool,
    max_rows: usize,
) -> Result<DbExecuteResult, String> {
    use sqlx::Connection;
    use std::time::Instant;

    let started = Instant::now();
    let pool = pools.get_postgres_pool(cfg).await?;
    let mut connection = pool.acquire().await.map_err(|error| error.to_string())?;
    connection.close_on_drop();

    // 获取当前会话 PID 并注册服务端取消目标（pg_cancel_backend）
    if let Some(qid) = query_id {
        if let Ok(pid) = sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
            .fetch_one(&mut *connection)
            .await
        {
            queries
                .set_server_target(
                    qid,
                    ServerCancelTarget::Postgres {
                        pool: pool.clone(),
                        pid,
                    },
                )
                .await;
        }
    }

    if is_read || cfg.read_only == Some(true) {
        let mut columns: Vec<String> = Vec::new();
        let mut json_rows: Vec<serde_json::Value> = Vec::new();
        let mut truncated = false;

        if cfg.read_only == Some(true) {
            let mut transaction = connection
                .begin_with("BEGIN READ ONLY")
                .await
                .map_err(|error| error.to_string())?;
            {
                let mut stream = sqlx::query(sql).fetch(&mut *transaction);
                while let Some(row) = stream
                    .try_next()
                    .await
                    .map_err(|error| error.to_string())?
                {
                    if columns.is_empty() {
                        columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                    }
                    if json_rows.len() >= max_rows {
                        truncated = true;
                        break;
                    }
                    let mut map = serde_json::Map::new();
                    for col in row.columns() {
                        let idx = col.ordinal();
                        let name = col.name().to_string();
                        map.insert(name, postgres_val_to_json(&row, idx));
                    }
                    json_rows.push(serde_json::Value::Object(map));
                }
            }
            let _ = transaction.rollback().await;
        } else {
            let mut stream = sqlx::query(sql).fetch(&mut *connection);
            while let Some(row) = stream
                .try_next()
                .await
                .map_err(|error| format!("查询失败: {error}"))?
            {
                if columns.is_empty() {
                    columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                }
                if json_rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                let mut map = serde_json::Map::new();
                for col in row.columns() {
                    let idx = col.ordinal();
                    let name = col.name().to_string();
                    map.insert(name, postgres_val_to_json(&row, idx));
                }
                json_rows.push(serde_json::Value::Object(map));
            }
        }

        Ok(DbExecuteResult {
            row_count: json_rows.len(),
            columns,
            rows: json_rows,
            duration_ms: started.elapsed().as_millis(),
            truncated,
            max_rows: Some(max_rows),
            statement: None,
            result_sets: None,
        })
    } else {
        let affected = sqlx::query(sql)
            .execute(&mut *connection)
            .await
            .map_err(|e| format!("执行失败: {}", e))?
            .rows_affected();
        Ok(DbExecuteResult::simple(
            vec!["affected_rows".into()],
            vec![serde_json::json!({ "affected_rows": affected })],
            0,
            started.elapsed().as_millis(),
        ))
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// SQLite 通用执行（支持 InterruptHandle 中断与流式行数上限保护）
// ──────────────────────────────────────────────────────────────────────────────

async fn sqlite_execute(
    queries: &QueryManager,
    query_id: Option<&str>,
    cfg: &ConnectionConfig,
    sql: &str,
    is_read: bool,
    max_rows: usize,
) -> Result<DbExecuteResult, String> {
    let path = cfg.database.clone();
    let sql = sql.to_string();
    let read_only = cfg.read_only == Some(true);
    let (handle_tx, handle_rx) = tokio::sync::oneshot::channel::<rusqlite::InterruptHandle>();

    let join = tokio::task::spawn_blocking(move || {
        use rusqlite::{types::Value as SqlValue, OpenFlags};
        use std::time::Instant;

        let started = Instant::now();
        let conn = if read_only && path != ":memory:" && !path.starts_with("file:") {
            rusqlite::Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        } else {
            rusqlite::Connection::open(&path)
        }
        .map_err(|e| format!("打开 SQLite 失败: {e}"))?;

        let _ = handle_tx.send(conn.get_interrupt_handle());

        if read_only {
            conn.pragma_update(None, "query_only", true)
                .map_err(|error| error.to_string())?;
        }
        if is_read {
            let mut stmt = conn.prepare(&sql).map_err(|e| format!("SQL 解析失败: {e}"))?;
            let columns: Vec<String> = stmt.column_names().iter().map(|c| c.to_string()).collect();
            let mut rows = Vec::new();
            let mut truncated = false;
            let mut iter = stmt
                .query_map([], |row| {
                    let mut map = serde_json::Map::new();
                    for (i, col) in columns.iter().enumerate() {
                        let v = row.get::<_, SqlValue>(i)?;
                        let jv = match v {
                            SqlValue::Null => serde_json::Value::Null,
                            SqlValue::Integer(n) => serde_json::Value::from(n),
                            SqlValue::Real(f) => serde_json::Value::from(f),
                            SqlValue::Text(s) => serde_json::Value::String(s),
                            SqlValue::Blob(b) => {
                                serde_json::Value::String(format!("<blob: {} bytes>", b.len()))
                            }
                        };
                        map.insert(col.clone(), jv);
                    }
                    Ok(serde_json::Value::Object(map))
                })
                .map_err(|e| format!("查询失败: {e}"))?;
            while let Some(r) = iter.next() {
                if rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                rows.push(r.map_err(|e| format!("行读取失败: {e}"))?);
            }
            Ok(DbExecuteResult {
                row_count: rows.len(),
                columns,
                rows,
                duration_ms: started.elapsed().as_millis(),
                truncated,
                max_rows: Some(max_rows),
                statement: None,
                result_sets: None,
            })
        } else {
            conn.execute_batch(&sql)
                .map_err(|e| format!("执行失败: {e}"))?;
            let affected = conn.changes();
            Ok(DbExecuteResult::simple(
                vec!["affected_rows".into()],
                vec![serde_json::json!({ "affected_rows": affected })],
                0,
                started.elapsed().as_millis(),
            ))
        }
    });

    if let Some(qid) = query_id {
        if let Ok(ih) = handle_rx.await {
            queries
                .set_server_target(qid, ServerCancelTarget::Sqlite(ih))
                .await;
        }
    }

    join.await.map_err(|e| format!("执行任务异常: {e}"))?
}

// ──────────────────────────────────────────────────────────────────────────────
// Redis 通用执行
// ──────────────────────────────────────────────────────────────────────────────

async fn redis_execute(cfg: &ConnectionConfig, sql: &str) -> Result<DbExecuteResult, String> {
    use std::time::Instant;

    let started = Instant::now();
    let (url, _tunnel) = redis_url_for_cfg(cfg).await?;
    let client = redis::Client::open(url).map_err(|e| e.to_string())?;
    let mut con = client.get_connection().map_err(|e| e.to_string())?;

    // 简单解析：把 "COMMAND arg1 arg2" 拆成 parts
    let parts: Vec<&str> = sql.split_whitespace().collect();
    if parts.is_empty() {
        return Err("Redis 命令不能为空".into());
    }

    let _cmd_name = parts[0].to_uppercase(); // 保留备用
    let args: &[&str] = &parts[1..];

    let mut cmd = redis::cmd(parts[0]);
    for arg in args {
        cmd.arg(arg);
    }
    let result: Result<redis::Value, _> = cmd.query(&mut con);

    let (columns, rows) = match result {
        Ok(redis::Value::Array(items)) => {
            let json_items: Vec<serde_json::Value> = items
                .into_iter()
                .map(redis_value_to_json)
                .collect();
            (
                vec!["result".into()],
                json_items
                    .into_iter()
                    .map(|v| serde_json::json!({ "result": v }))
                    .collect(),
            )
        }
        Ok(redis::Value::SimpleString(s)) => {
            (vec!["result".into()], vec![serde_json::json!({ "result": s })])
        }
        Ok(redis::Value::Okay) => {
            (vec!["result".into()], vec![serde_json::json!({ "result": "OK" })])
        }
        Ok(redis::Value::Int(i)) => {
            (vec!["result".into()], vec![serde_json::json!({ "result": i })])
        }
        Ok(redis::Value::Nil) => {
            (vec!["result".into()], vec![serde_json::json!({ "result": serde_json::Value::Null })])
        }
        Ok(redis::Value::BulkString(b)) => {
            let s = String::from_utf8_lossy(&b).to_string();
            (vec!["result".into()], vec![serde_json::json!({ "result": s })])
        }
        Ok(v) => {
            let js = redis_value_to_json(v);
            (vec!["result".into()], vec![serde_json::json!({ "result": js })])
        }
        Err(e) => return Err(format!("Redis 命令执行失败: {}", e)),
    };

    let count = rows.len();
    Ok(DbExecuteResult::simple(
        columns,
        rows,
        count,
        started.elapsed().as_millis(),
    ))
}

fn redis_value_to_json(v: redis::Value) -> serde_json::Value {
    match v {
        redis::Value::Nil => serde_json::Value::Null,
        redis::Value::Int(i) => serde_json::Value::Number(i.into()),
        redis::Value::BulkString(b) => {
            serde_json::Value::String(String::from_utf8_lossy(&b).to_string())
        }
        redis::Value::SimpleString(s) => serde_json::Value::String(s),
        redis::Value::Okay => serde_json::Value::String("OK".to_string()),
        redis::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(redis_value_to_json).collect())
        }
        redis::Value::Map(kvs) => serde_json::Value::Object({
            let mut m = serde_json::Map::new();
            for (k, val) in kvs {
                if let serde_json::Value::String(ks) = redis_value_to_json(k) {
                    m.insert(ks, redis_value_to_json(val));
                }
            }
            m
        }),
        _ => serde_json::Value::String(format!("{:?}", v)),
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// CSV 导出
// ──────────────────────────────────────────────────────────────────────────────

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// 将 RowsResult 导出为 CSV 字符串
fn rows_to_csv(result: &RowsResult) -> String {
    let mut lines = Vec::new();
    let headers: Vec<&str> = result.columns.iter().map(|c| c.name.as_str()).collect();
    lines.push(headers.join(","));
    for row in &result.rows {
        let cells: Vec<String> = result
            .columns
            .iter()
            .map(|c| {
                let val = row.get(&c.name);
                let s = match val {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(v) => v.to_string(),
                    None => String::new(),
                };
                csv_escape(&s)
            })
            .collect();
        lines.push(cells.join(","));
    }
    lines.join("\n")
}

/// 导出表数据为 CSV 文件
#[tauri::command]
pub async fn db_export_csv(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    table: String,
    dest_path: String,
) -> Result<usize, String> {
    let cfg = store.resolve_secrets(cfg);
    let result = table_rows_internal(&pools, &cfg, &table, 100_000, 0, None, None, None)
        .await
        .map_err(|e| format!("查询导出数据失败: {}", e))?;
    let csv_content = rows_to_csv(&result);
    let dest = std::path::Path::new(&dest_path);
    let mut file = crate::export::export_stage(&cfg, dest)?;
    std::io::Write::write_all(&mut file, csv_content.as_bytes()).map_err(|error| error.to_string())?;
    crate::export::finish_export(file, dest)?;
    Ok(result.rows.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_sql_guard_blocks_writes_and_allows_reads() {
        assert!(is_read_only_sql("SELECT * FROM users", DbKind::MySql));
        assert!(is_read_only_sql("-- comment\nSELECT 1", DbKind::Postgres));
        assert!(is_read_only_sql("SHOW TABLES", DbKind::MySql));
        assert!(is_read_only_sql("PRAGMA table_info(users)", DbKind::Sqlite));
        assert!(is_read_only_sql("GET mykey", DbKind::Redis));

        assert!(!is_read_only_sql("DELETE FROM users", DbKind::MySql));
        assert!(!is_read_only_sql("UPDATE users SET name='x'", DbKind::Postgres));
        assert!(!is_read_only_sql("DROP TABLE users", DbKind::Sqlite));
        assert!(!is_read_only_sql("SELECT 1; DELETE FROM users", DbKind::MySql));
        assert!(!is_read_only_sql("WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d", DbKind::Postgres));
        assert!(!is_read_only_sql("EXPLAIN ANALYZE DELETE FROM users", DbKind::Postgres));
        assert!(is_read_only_sql("EXPLAIN ANALYZE SELECT * FROM users", DbKind::Postgres));
        assert!(!is_read_only_sql("SELECT * INTO new_tbl FROM users", DbKind::Postgres));
        assert!(!is_read_only_sql("SET mykey 123", DbKind::Redis));
        assert!(!is_read_only_sql("FLUSHALL", DbKind::Redis));
        assert_eq!(strip_leading_sql_comments("-- header\n/* block */\nSELECT 1"), "SELECT 1");
    }

    #[test]
    fn where_filter_and_sqlite_row_changes_work_atomically() {
        assert_eq!(sanitize_where_clause(Some("WHERE id > 1")).unwrap().as_deref(), Some("id > 1"));
        assert!(sanitize_where_clause(Some("1=1; DROP TABLE users")).is_err());
        assert!(validate_row_change_statements(&["DELETE FROM users".into()], DbKind::Sqlite).is_err());
        assert!(validate_row_change_statements(&["UPDATE users SET a=1".into()], DbKind::Sqlite).is_err());

        let path = std::env::temp_dir().join(format!("dbconnector-rows-{}.db", uuid::Uuid::new_v4()));
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES(1, 'a'), (2, 'b');").unwrap();

        let filtered = sqlite_rows("items", 10, 0, Some("id = 2"), Some("id"), Some("DESC"), &conn).unwrap();
        assert_eq!(filtered.total_rows, 1);
        assert_eq!(filtered.rows[0]["name"], "b");

        let affected = apply_sqlite_row_changes(
            path.to_str().unwrap(),
            &[
                "INSERT INTO \"items\" (\"id\", \"name\") VALUES (3, 'c');".into(),
                "UPDATE \"items\" SET \"name\" = 'a2' WHERE \"id\" = 1;".into(),
                "DELETE FROM \"items\" WHERE \"id\" = 2;".into(),
            ],
        )
        .unwrap();
        assert_eq!(affected, 3);
        for change in ["DELETE FROM items WHERE id < 0", "UPDATE items SET name = 'changed' WHERE id > 0"] {
            assert!(apply_sqlite_row_changes(path.to_str().unwrap(), &[
                "INSERT INTO items VALUES(99, 'temporary')".into(), change.into()
            ]).is_err());
            assert_eq!(conn.query_row("SELECT count(*) FROM items WHERE id=99", [], |row| row.get::<_, u64>(0)).unwrap(), 0);
        }

        // 事务回滚测试：第二条违反主键唯一约束时第一条也回滚
        assert!(apply_sqlite_row_changes(
            path.to_str().unwrap(),
            &[
                "INSERT INTO \"items\" (\"id\", \"name\") VALUES (99, 'temp');".into(),
                "INSERT INTO \"items\" (\"id\", \"name\") VALUES (1, 'dup');".into(),
            ],
        )
        .is_err());
        let after = sqlite_rows("items", 10, 0, None, Some("id"), Some("ASC"), &conn).unwrap();
        assert_eq!(after.total_rows, 2);
        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn sqlite_foreign_keys_mark_columns_and_relations() {
        let path = std::env::temp_dir().join(format!("dbconnector-fk-{}.db", uuid::Uuid::new_v4()));
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE orders (
               id INTEGER PRIMARY KEY,
               user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE ON UPDATE NO ACTION,
               amount REAL
             );",
        )
        .unwrap();

        let mut cols = sqlite_columns("orders", &conn).unwrap();
        let fks = sqlite_foreign_keys("orders", &conn).unwrap();
        mark_foreign_key_columns(&mut cols, &fks);
        assert_eq!(fks.len(), 1);
        assert_eq!(fks[0].referenced_table, "users");
        assert_eq!(fks[0].columns, vec!["user_id"]);
        assert_eq!(fks[0].referenced_columns, vec!["id"]);
        assert_eq!(fks[0].on_delete.as_deref(), Some("CASCADE"));
        assert!(cols.iter().find(|c| c.name == "user_id").unwrap().is_foreign_key);
        assert!(!cols.iter().find(|c| c.name == "amount").unwrap().is_foreign_key);

        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn sqlite_execute_enforces_max_rows_and_sets_truncated_flag() {
        let path = std::env::temp_dir().join(format!("lazydba-cap-{}.db", uuid::Uuid::new_v4()));
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE nums (id INTEGER PRIMARY KEY);
                 INSERT INTO nums VALUES (1),(2),(3),(4),(5),(6),(7);",
            )
            .unwrap();
        }
        let cfg = ConnectionConfig {
            kind: DbKind::Sqlite,
            database: path.to_string_lossy().to_string(),
            ..Default::default()
        };
        let qm = QueryManager::new();
        let res = sqlite_execute(&qm, None, &cfg, "SELECT id FROM nums ORDER BY id", true, 3)
            .await
            .unwrap();
        assert_eq!(res.row_count, 3);
        assert_eq!(res.rows.len(), 3);
        assert!(res.truncated);
        assert_eq!(res.max_rows, Some(3));

        let full = sqlite_execute(&qm, None, &cfg, "SELECT id FROM nums ORDER BY id", true, 10)
            .await
            .unwrap();
        assert_eq!(full.row_count, 7);
        assert!(!full.truncated);

        let _ = std::fs::remove_file(path);
    }
}

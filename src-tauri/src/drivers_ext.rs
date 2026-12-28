//! P1 / P2 主流数据库扩展驱动（纯 Rust / 零 OpenSSL / 零 C++ 静态编译膨胀）
//! - SQL Server (MSSQL): tiberius + tokio-util + rustls
//! - MongoDB: 官方 mongodb 驱动 + rustls-tls
//! - ClickHouse: reqwest HTTP(S) + FORMAT JSON
//! - DuckDB: 本地 duckdb CLI JSON 桥接（免去 45MB C++ 静态编译体积）

use crate::db_connect::{default_port, endpoint_for_cfg, ssh_enabled};
use crate::error_diag::diagnose_db_error;
use crate::model::{ConnectionConfig, DbKind};
use crate::schema::{
    ColDef, ColumnInfo, DbExecuteResult, ForeignKeyInfo, IndexInfo, RowsResult, TableDetail,
    TableInfo,
};
use futures_util::TryStreamExt;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};
use tiberius::{AuthMethod, Client, ColumnData, Config as MssqlConfig, EncryptionLevel};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

// ═══════════════════════════════════════════════════════════════════════════════
// 共用工具
// ═══════════════════════════════════════════════════════════════════════════════

fn strip_leading_comments(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(rest) = sql.strip_prefix("--") {
            sql = rest.split_once('\n').map(|(_, r)| r).unwrap_or("");
        } else if let Some(rest) = sql.strip_prefix("/*") {
            sql = rest.split_once("*/").map(|(_, r)| r).unwrap_or("");
        } else {
            return sql;
        }
    }
}

fn is_sql_read_only(sql: &str) -> bool {
    let head = strip_leading_comments(sql)
        .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(
        head.as_str(),
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "PRAGMA" | "WITH" | "VALUES"
    )
}

fn escape_sql_str(s: &str) -> String {
    s.replace('\'', "''")
}

fn quote_mssql_ident(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

fn quote_double_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn quote_backtick_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn split_schema_table<'a>(raw: &'a str, default_schema: &'a str) -> (&'a str, &'a str) {
    if let Some((s, t)) = raw.split_once('.') {
        (s.trim(), t.trim())
    } else {
        (default_schema, raw.trim())
    }
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ═══════════════════════════════════════════════════════════════════════════════
// 1. SQL Server (MSSQL) — tiberius (纯 Rust TDS + rustls)
// ═══════════════════════════════════════════════════════════════════════════════

async fn connect_mssql_endpoint(
    cfg: &ConnectionConfig,
    host: &str,
    port: u16,
) -> Result<Client<Compat<TcpStream>>, String> {
    let mut tcfg = MssqlConfig::new();
    tcfg.host(host);
    tcfg.port(port);

    let db = cfg.database.trim();
    if !db.is_empty() {
        tcfg.database(db);
    }

    let user = cfg
        .username
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or("sa");
    let pass = cfg.password.as_deref().unwrap_or("");
    tcfg.authentication(AuthMethod::sql_server(user, pass));

    match cfg.effective_ssl_mode() {
        "disable" => {
            tcfg.encryption(EncryptionLevel::NotSupported);
        }
        "verify-ca" | "verify-full" => {
            tcfg.encryption(EncryptionLevel::Required);
        }
        _ => {
            // prefer / require: 启用 TLS 加密并信任自签名/企业内网证书
            tcfg.encryption(EncryptionLevel::Required);
            tcfg.trust_cert();
        }
    }

    let tcp = tokio::time::timeout(
        Duration::from_secs(6),
        TcpStream::connect((host, port)),
    )
    .await
    .map_err(|_| "SQL Server TCP 连接超时（6秒）".to_string())?
    .map_err(|e| format!("SQL Server TCP 连接失败: {e}"))?;
    let _ = tcp.set_nodelay(true);

    tokio::time::timeout(
        Duration::from_secs(8),
        Client::connect(tcfg, tcp.compat_write()),
    )
    .await
    .map_err(|_| "SQL Server TDS 握手超时（8秒）".to_string())?
    .map_err(|e| format!("SQL Server 登录失败: {e}"))
}

fn mssql_col_to_json(data: &ColumnData<'_>) -> Value {
    match data {
        ColumnData::U8(Some(v)) => Value::from(*v),
        ColumnData::I16(Some(v)) => Value::from(*v),
        ColumnData::I32(Some(v)) => Value::from(*v),
        ColumnData::I64(Some(v)) => Value::from(*v),
        ColumnData::F32(Some(v)) => serde_json::Number::from_f64(*v as f64)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ColumnData::F64(Some(v)) => serde_json::Number::from_f64(*v)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ColumnData::Bit(Some(v)) => Value::Bool(*v),
        ColumnData::String(Some(v)) => Value::String(v.to_string()),
        ColumnData::Guid(Some(v)) => Value::String(v.to_string()),
        ColumnData::Numeric(Some(v)) => Value::String(v.to_string()),
        ColumnData::Binary(Some(v)) => Value::String(format!("0x{}", hex::encode(v.as_ref()))),
        ColumnData::Xml(Some(v)) => Value::String(v.to_string()),
        ColumnData::DateTime(Some(v)) => Value::String(format!("{v:?}")),
        ColumnData::SmallDateTime(Some(v)) => Value::String(format!("{v:?}")),
        ColumnData::DateTime2(Some(v)) => Value::String(format!("{v:?}")),
        ColumnData::Date(Some(v)) => Value::String(format!("{v:?}")),
        ColumnData::Time(Some(v)) => Value::String(format!("{v:?}")),
        ColumnData::DateTimeOffset(Some(v)) => Value::String(format!("{v:?}")),
        _ => Value::Null,
    }
}

pub async fn test_mssql_endpoint(
    cfg: &ConnectionConfig,
    host: &str,
    port: u16,
) -> Result<(), String> {
    let mut client = connect_mssql_endpoint(cfg, host, port).await?;
    let _ = client
        .simple_query("SELECT 1")
        .await
        .map_err(|e| format!("SQL Server 测试查询失败: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("SQL Server 读取测试结果失败: {e}"))?;
    Ok(())
}

pub async fn test_mssql(cfg: &ConnectionConfig) -> Result<(), String> {
    let endpoint = endpoint_for_cfg(cfg).await?;
    test_mssql_endpoint(cfg, &endpoint.host, endpoint.port).await
}

pub async fn mssql_databases(cfg: &ConnectionConfig) -> Result<Vec<String>, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let mut client = connect_mssql_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let rows = client
        .simple_query("SELECT name FROM sys.databases WHERE state = 0 ORDER BY name")
        .await
        .map_err(|e| format!("查询 SQL Server 数据库列表失败: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("读取 SQL Server 数据库列表失败: {e}"))?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        if let Some(name) = r.get::<&str, usize>(0) {
            out.push(name.to_string());
        }
    }
    Ok(out)
}

pub async fn mssql_tables(cfg: &ConnectionConfig) -> Result<Vec<TableInfo>, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let mut client = connect_mssql_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let rows = client
        .simple_query(
            "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE FROM INFORMATION_SCHEMA.TABLES \
             ORDER BY TABLE_SCHEMA, TABLE_NAME",
        )
        .await
        .map_err(|e| format!("查询 SQL Server 表列表失败: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("读取 SQL Server 表列表失败: {e}"))?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let schema = r.get::<&str, usize>(0).unwrap_or("dbo").to_string();
        let name = r.get::<&str, usize>(1).unwrap_or("").to_string();
        let table_type = r.get::<&str, usize>(2).unwrap_or("BASE TABLE").to_string();
        let display_name = if schema.eq_ignore_ascii_case("dbo") {
            name
        } else {
            format!("{schema}.{name}")
        };
        out.push(TableInfo {
            name: display_name,
            schema: Some(schema),
            table_type,
            engine: Some("SQL Server".into()),
            comment: None,
        });
    }
    Ok(out)
}

pub async fn mssql_table_info(cfg: &ConnectionConfig, table: &str) -> Result<TableDetail, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let mut client = connect_mssql_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let (schema, tname) = split_schema_table(table, "dbo");
    let s_esc = escape_sql_str(schema);
    let t_esc = escape_sql_str(tname);

    // 主键列集合
    let pk_sql = format!(
        "SELECT kcu.COLUMN_NAME \
         FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS tc \
         JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE kcu \
           ON tc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME AND tc.TABLE_SCHEMA = kcu.TABLE_SCHEMA \
         WHERE tc.CONSTRAINT_TYPE = 'PRIMARY KEY' \
           AND tc.TABLE_SCHEMA = '{s_esc}' AND tc.TABLE_NAME = '{t_esc}'"
    );
    let pk_rows = client
        .simple_query(&pk_sql)
        .await
        .map_err(|e| format!("查询主键失败: {e}"))?
        .into_first_result()
        .await
        .unwrap_or_default();
    let pk_set: BTreeSet<String> = pk_rows
        .iter()
        .filter_map(|r| r.get::<&str, usize>(0).map(|s| s.to_string()))
        .collect();

    // 列信息
    let col_sql = format!(
        "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, COLUMN_DEFAULT, \
                CHARACTER_MAXIMUM_LENGTH, NUMERIC_PRECISION, NUMERIC_SCALE \
         FROM INFORMATION_SCHEMA.COLUMNS \
         WHERE TABLE_SCHEMA = '{s_esc}' AND TABLE_NAME = '{t_esc}' \
         ORDER BY ORDINAL_POSITION"
    );
    let col_rows = client
        .simple_query(&col_sql)
        .await
        .map_err(|e| format!("查询列信息失败: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("读取列信息失败: {e}"))?;

    let mut columns = Vec::with_capacity(col_rows.len());
    for r in col_rows {
        let name = r.get::<&str, usize>(0).unwrap_or("").to_string();
        let base_type = r.get::<&str, usize>(1).unwrap_or("").to_string();
        let nullable = r.get::<&str, usize>(2).unwrap_or("YES").eq_ignore_ascii_case("YES");
        let default_value = r.get::<&str, usize>(3).map(|s| s.to_string());
        let char_len = r.get::<i32, usize>(4);
        let num_prec = r.get::<u8, usize>(5);
        let num_scale = r.get::<i32, usize>(6);

        let data_type = if let Some(len) = char_len {
            if len == -1 {
                format!("{base_type}(MAX)")
            } else {
                format!("{base_type}({len})")
            }
        } else if matches!(base_type.as_str(), "decimal" | "numeric") {
            match (num_prec, num_scale) {
                (Some(p), Some(s)) => format!("{base_type}({p},{s})"),
                _ => base_type,
            }
        } else {
            base_type
        };

        let is_pk = pk_set.contains(&name);
        columns.push(ColumnInfo {
            name,
            data_type,
            nullable,
            is_primary_key: is_pk,
            is_foreign_key: false,
            default_value,
            extra: None,
        });
    }

    // 索引
    let idx_sql = format!(
        "SELECT i.name, i.is_unique, i.is_primary_key, c.name AS col_name \
         FROM sys.indexes i \
         JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
         JOIN sys.columns c ON ic.object_id = c.object_id AND ic.column_id = c.column_id \
         WHERE i.object_id = OBJECT_ID('{s_esc}.{t_esc}') AND i.name IS NOT NULL \
         ORDER BY i.name, ic.key_ordinal"
    );
    let mut indexes: Vec<IndexInfo> = Vec::new();
    if let Ok(stream) = client.simple_query(&idx_sql).await {
        if let Ok(rows) = stream.into_first_result().await {
            for r in rows {
                let idx_name = r.get::<&str, usize>(0).unwrap_or("").to_string();
                let is_unique = r.get::<bool, usize>(1).unwrap_or(false);
                let is_primary = r.get::<bool, usize>(2).unwrap_or(false);
                let col_name = r.get::<&str, usize>(3).unwrap_or("").to_string();
                if let Some(existing) = indexes.iter_mut().find(|i| i.name == idx_name) {
                    existing.columns.push(col_name);
                } else {
                    indexes.push(IndexInfo {
                        name: idx_name,
                        columns: vec![col_name],
                        is_unique,
                        is_primary,
                    });
                }
            }
        }
    }

    // 外键
    let fk_sql = format!(
        "SELECT fk.name, pc.name, OBJECT_NAME(fk.referenced_object_id), rc.name \
         FROM sys.foreign_keys fk \
         JOIN sys.foreign_key_columns fkc ON fk.object_id = fkc.constraint_object_id \
         JOIN sys.columns pc ON fkc.parent_object_id = pc.object_id AND fkc.parent_column_id = pc.column_id \
         JOIN sys.columns rc ON fkc.referenced_object_id = rc.object_id AND fkc.referenced_column_id = rc.column_id \
         WHERE fk.parent_object_id = OBJECT_ID('{s_esc}.{t_esc}') \
         ORDER BY fk.name, fkc.constraint_column_id"
    );
    let mut foreign_keys: Vec<ForeignKeyInfo> = Vec::new();
    if let Ok(stream) = client.simple_query(&fk_sql).await {
        if let Ok(rows) = stream.into_first_result().await {
            for r in rows {
                let fk_name = r.get::<&str, usize>(0).unwrap_or("").to_string();
                let pcol = r.get::<&str, usize>(1).unwrap_or("").to_string();
                let ref_tbl = r.get::<&str, usize>(2).unwrap_or("").to_string();
                let rcol = r.get::<&str, usize>(3).unwrap_or("").to_string();
                if let Some(col) = columns.iter_mut().find(|c| c.name == pcol) {
                    col.is_foreign_key = true;
                }
                if let Some(existing) = foreign_keys.iter_mut().find(|f| f.name == fk_name) {
                    existing.columns.push(pcol);
                    existing.referenced_columns.push(rcol);
                } else {
                    foreign_keys.push(ForeignKeyInfo {
                        name: fk_name,
                        columns: vec![pcol],
                        referenced_table: ref_tbl,
                        referenced_columns: vec![rcol],
                        on_update: None,
                        on_delete: None,
                    });
                }
            }
        }
    }

    Ok(TableDetail {
        table: TableInfo {
            name: table.to_string(),
            schema: Some(schema.to_string()),
            table_type: "BASE TABLE".into(),
            engine: Some("SQL Server".into()),
            comment: None,
        },
        columns,
        indexes,
        foreign_keys,
    })
}

pub async fn mssql_table_ddl(cfg: &ConnectionConfig, table: &str) -> Result<String, String> {
    let detail = mssql_table_info(cfg, table).await?;
    let schema = detail.table.schema.as_deref().unwrap_or("dbo");
    let (_, tname) = split_schema_table(table, schema);
    let mut lines: Vec<String> = Vec::new();
    let mut pks: Vec<String> = Vec::new();
    for c in &detail.columns {
        let null_str = if c.nullable { "NULL" } else { "NOT NULL" };
        let def_str = c
            .default_value
            .as_deref()
            .map(|d| format!(" DEFAULT {d}"))
            .unwrap_or_default();
        lines.push(format!(
            "  {} {} {}{}",
            quote_mssql_ident(&c.name),
            c.data_type,
            null_str,
            def_str
        ));
        if c.is_primary_key {
            pks.push(quote_mssql_ident(&c.name));
        }
    }
    if !pks.is_empty() {
        lines.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }
    Ok(format!(
        "CREATE TABLE {}.{} (\n{}\n);",
        quote_mssql_ident(schema),
        quote_mssql_ident(tname),
        lines.join(",\n")
    ))
}

pub async fn mssql_table_rows(
    cfg: &ConnectionConfig,
    table: &str,
    page_size: i64,
    offset: i64,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    order_dir: Option<&str>,
) -> Result<RowsResult, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let mut client = connect_mssql_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;

    let (schema, tname) = split_schema_table(table, "dbo");
    let fq = format!("{}.{}", quote_mssql_ident(schema), quote_mssql_ident(tname));
    let where_sql = where_clause
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|w| format!(" WHERE {w}"))
        .unwrap_or_default();

    let count_sql = format!("SELECT COUNT_BIG(*) FROM {fq}{where_sql}");
    let count_rows = client
        .simple_query(&count_sql)
        .await
        .map_err(|e| format!("统计行数失败: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("读取行数失败: {e}"))?;
    let total_rows = count_rows
        .first()
        .and_then(|r| r.get::<i64, usize>(0))
        .unwrap_or(0);

    let dir = match order_dir.map(|d| d.to_ascii_uppercase()).as_deref() {
        Some("DESC") => "DESC",
        _ => "ASC",
    };
    let order_sql = match order_by.map(str::trim).filter(|s| !s.is_empty()) {
        Some(col) => format!(" ORDER BY {} {}", quote_mssql_ident(col), dir),
        None => " ORDER BY (SELECT NULL)".to_string(),
    };

    let data_sql = format!(
        "SELECT * FROM {fq}{where_sql}{order_sql} OFFSET {offset} ROWS FETCH NEXT {page_size} ROWS ONLY"
    );
    let data_rows = client
        .simple_query(&data_sql)
        .await
        .map_err(|e| format!("查询数据失败: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("读取数据失败: {e}"))?;

    let mut col_defs: Vec<ColDef> = Vec::new();
    let mut rows_out: Vec<Value> = Vec::with_capacity(data_rows.len());
    for (idx, r) in data_rows.iter().enumerate() {
        if idx == 0 {
            for col in r.columns() {
                col_defs.push(ColDef {
                    name: col.name().to_string(),
                    data_type: format!("{:?}", col.column_type()),
                });
            }
        }
        let mut obj = Map::new();
        for (i, col) in r.columns().iter().enumerate() {
            let v = r
                .try_get::<&str, usize>(i)
                .ok()
                .flatten()
                .map(|s| Value::String(s.to_string()))
                .unwrap_or_else(|| {
                    r.cells()
                        .nth(i)
                        .map(|(_, d)| mssql_col_to_json(d))
                        .unwrap_or(Value::Null)
                });
            obj.insert(col.name().to_string(), v);
        }
        rows_out.push(Value::Object(obj));
    }

    let fetched = rows_out.len();
    Ok(RowsResult {
        columns: col_defs,
        rows: rows_out,
        total_rows,
        fetched_rows: fetched,
        offset,
        page_size,
    })
}

pub async fn mssql_execute(
    cfg: &ConnectionConfig,
    sql: &str,
    timeout_secs: u64,
) -> Result<DbExecuteResult, String> {
    if cfg.read_only == Some(true) && !is_sql_read_only(sql) {
        return Err("当前连接处于只读模式，已拦截 SQL Server 写操作".into());
    }
    let started = Instant::now();
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let mut client = connect_mssql_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;

    let fut = async {
        let res = client
            .simple_query(sql)
            .await
            .map_err(|e| format!("SQL Server 执行失败: {e}"))?
            .into_first_result()
            .await
            .map_err(|e| format!("SQL Server 读取结果失败: {e}"))?;

        let mut columns: Vec<String> = Vec::new();
        let mut rows_out: Vec<Value> = Vec::with_capacity(res.len());
        for (idx, r) in res.iter().enumerate() {
            if idx == 0 {
                columns = r.columns().iter().map(|c| c.name().to_string()).collect();
            }
            let mut obj = Map::new();
            for (col, data) in r.cells() {
                obj.insert(col.name().to_string(), mssql_col_to_json(data));
            }
            rows_out.push(Value::Object(obj));
        }
        Ok::<_, String>((columns, rows_out))
    };

    let (columns, rows) = tokio::time::timeout(Duration::from_secs(timeout_secs), fut)
        .await
        .map_err(|_| format!("SQL Server 查询超时（{timeout_secs} 秒）"))??;

    let row_count = rows.len();
    Ok(DbExecuteResult::simple(
        columns,
        rows,
        row_count,
        started.elapsed().as_millis(),
    ))
}

// ═══════════════════════════════════════════════════════════════════════════════
// 2. MongoDB — 官方纯 Rust 驱动 (rustls-tls)
// ═══════════════════════════════════════════════════════════════════════════════

pub fn mongodb_uri(cfg: &ConnectionConfig, host: &str, port: u16) -> String {
    let user = cfg.username.as_deref().map(str::trim).unwrap_or("");
    let pass = cfg.password.as_deref().unwrap_or("");
    let auth = if !user.is_empty() {
        format!(
            "{}:{}@",
            url_encode_component(user),
            url_encode_component(pass)
        )
    } else {
        String::new()
    };
    let db = cfg.database.trim();
    let db_seg = if db.is_empty() { "" } else { db };
    let mut params = vec!["connectTimeoutMS=6000".to_string(), "serverSelectionTimeoutMS=6000".to_string()];
    if !user.is_empty() && db.is_empty() {
        params.push("authSource=admin".to_string());
    }
    match cfg.effective_ssl_mode() {
        "disable" => {}
        "verify-ca" | "verify-full" => {
            params.push("tls=true".to_string());
        }
        _ => {
            params.push("tls=true".to_string());
            params.push("tlsAllowInvalidCertificates=true".to_string());
        }
    }
    if cfg.effective_ssl_mode() != "disable" {
        if let Some(ca) = cfg.ssl_ca_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            params.push(format!("tlsCAFile={}", url_encode_component(ca)));
        }
        if let Some(cert) = cfg.ssl_cert_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            params.push(format!("tlsCertificateKeyFile={}", url_encode_component(cert)));
        }
    }
    format!("mongodb://{auth}{host}:{port}/{db_seg}?{}", params.join("&"))
}

async fn connect_mongodb_endpoint(
    cfg: &ConnectionConfig,
    host: &str,
    port: u16,
) -> Result<mongodb::Client, String> {
    if cfg.effective_ssl_mode() != "disable" {
        if let Some(ca) = cfg.ssl_ca_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !std::path::Path::new(ca).is_file() {
                return Err(format!("[db_tls] CA 根证书文件不存在或不可读：{ca}"));
            }
        }
        if let Some(cert) = cfg.ssl_cert_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !std::path::Path::new(cert).is_file() {
                return Err(format!("[db_tls] 客户端证书文件不存在或不可读：{cert}"));
            }
        }
    }
    let uri = mongodb_uri(cfg, host, port);
    let mut opts = mongodb::options::ClientOptions::parse(&uri)
        .await
        .map_err(|e| format!("解析 MongoDB 连接配置失败: {e}"))?;
    opts.direct_connection = Some(true);
    mongodb::Client::with_options(opts).map_err(|e| format!("初始化 MongoDB 客户端失败: {e}"))
}

fn bson_doc_to_json_map(doc: &mongodb::bson::Document) -> Map<String, Value> {
    let val = serde_json::to_value(doc).unwrap_or(Value::Object(Map::new()));
    match val {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

pub async fn test_mongodb_endpoint(
    cfg: &ConnectionConfig,
    host: &str,
    port: u16,
) -> Result<(), String> {
    let client = connect_mongodb_endpoint(cfg, host, port).await?;
    let db_name = if cfg.database.trim().is_empty() {
        "admin"
    } else {
        cfg.database.trim()
    };
    tokio::time::timeout(
        Duration::from_secs(6),
        client
            .database(db_name)
            .run_command(mongodb::bson::doc! { "ping": 1 }),
    )
    .await
    .map_err(|_| "MongoDB PING 超时（6秒）".to_string())?
    .map_err(|e| format!("MongoDB PING 失败: {e}"))?;
    Ok(())
}

pub async fn test_mongodb(cfg: &ConnectionConfig) -> Result<(), String> {
    let endpoint = endpoint_for_cfg(cfg).await?;
    test_mongodb_endpoint(cfg, &endpoint.host, endpoint.port).await
}

pub async fn mongodb_databases(cfg: &ConnectionConfig) -> Result<Vec<String>, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let client = connect_mongodb_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let mut names = client
        .list_database_names()
        .await
        .map_err(|e| format!("获取 MongoDB 数据库列表失败: {e}"))?;
    names.sort();
    Ok(names)
}

pub async fn mongodb_tables(cfg: &ConnectionConfig) -> Result<Vec<TableInfo>, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let client = connect_mongodb_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let db_name = if cfg.database.trim().is_empty() {
        "test"
    } else {
        cfg.database.trim()
    };
    let mut names = client
        .database(db_name)
        .list_collection_names()
        .await
        .map_err(|e| format!("获取 MongoDB 集合列表失败: {e}"))?;
    names.sort();
    Ok(names
        .into_iter()
        .map(|name| TableInfo {
            name,
            schema: Some(db_name.to_string()),
            table_type: "COLLECTION".into(),
            engine: Some("MongoDB".into()),
            comment: None,
        })
        .collect())
}

pub async fn mongodb_table_info(
    cfg: &ConnectionConfig,
    collection: &str,
) -> Result<TableDetail, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let client = connect_mongodb_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let db_name = if cfg.database.trim().is_empty() {
        "test"
    } else {
        cfg.database.trim()
    };
    let coll = client
        .database(db_name)
        .collection::<mongodb::bson::Document>(collection);

    // 抽样最多 50 条文档推导字段结构
    let mut field_types: std::collections::BTreeMap<String, BTreeSet<String>> =
        std::collections::BTreeMap::new();
    let mut cursor = coll
        .find(mongodb::bson::doc! {})
        .limit(50)
        .await
        .map_err(|e| format!("抽样 MongoDB 集合失败: {e}"))?;
    while let Some(doc) = cursor
        .try_next()
        .await
        .map_err(|e| format!("读取文档失败: {e}"))?
    {
        for (k, v) in doc.iter() {
            let tname = format!("{:?}", v.element_type());
            field_types.entry(k.clone()).or_default().insert(tname);
        }
    }

    let mut columns: Vec<ColumnInfo> = Vec::with_capacity(field_types.len());
    if let Some(id_types) = field_types.remove("_id") {
        columns.push(ColumnInfo {
            name: "_id".into(),
            data_type: id_types.into_iter().collect::<Vec<_>>().join(" | "),
            nullable: false,
            is_primary_key: true,
            is_foreign_key: false,
            default_value: None,
            extra: Some("ObjectId / PK".into()),
        });
    }
    for (k, types) in field_types {
        columns.push(ColumnInfo {
            name: k,
            data_type: types.into_iter().collect::<Vec<_>>().join(" | "),
            nullable: true,
            is_primary_key: false,
            is_foreign_key: false,
            default_value: None,
            extra: None,
        });
    }

    // 读取集合索引
    let mut indexes: Vec<IndexInfo> = Vec::new();
    if let Ok(mut idx_cursor) = coll.list_indexes().await {
        while let Ok(Some(idx)) = idx_cursor.try_next().await {
            let name = idx
                .options
                .as_ref()
                .and_then(|o| o.name.clone())
                .unwrap_or_else(|| "unnamed".into());
            let is_unique = idx
                .options
                .as_ref()
                .and_then(|o| o.unique)
                .unwrap_or(false)
                || name == "_id_";
            let cols: Vec<String> = idx.keys.keys().cloned().collect();
            indexes.push(IndexInfo {
                is_primary: name == "_id_",
                name,
                columns: cols,
                is_unique,
            });
        }
    }

    Ok(TableDetail {
        table: TableInfo {
            name: collection.to_string(),
            schema: Some(db_name.to_string()),
            table_type: "COLLECTION".into(),
            engine: Some("MongoDB".into()),
            comment: None,
        },
        columns,
        indexes,
        foreign_keys: vec![],
    })
}

pub async fn mongodb_table_ddl(
    cfg: &ConnectionConfig,
    collection: &str,
) -> Result<String, String> {
    let detail = mongodb_table_info(cfg, collection).await?;
    let mut lines = vec![format!(
        "// MongoDB Collection: {}.{}",
        detail.table.schema.as_deref().unwrap_or("test"),
        collection
    )];
    lines.push(format!("db.createCollection({collection:?});"));
    for idx in &detail.indexes {
        if idx.is_primary {
            continue;
        }
        let keys: Vec<String> = idx.columns.iter().map(|c| format!("{c:?}: 1")).collect();
        let opts = if idx.is_unique {
            format!(", {{ name: {:?}, unique: true }}", idx.name)
        } else {
            format!(", {{ name: {:?} }}", idx.name)
        };
        lines.push(format!(
            "db.getCollection({collection:?}).createIndex({{ {} }}{opts});",
            keys.join(", ")
        ));
    }
    Ok(lines.join("\n"))
}

pub async fn mongodb_table_rows(
    cfg: &ConnectionConfig,
    collection: &str,
    page_size: i64,
    offset: i64,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    order_dir: Option<&str>,
) -> Result<RowsResult, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let client = connect_mongodb_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let db_name = if cfg.database.trim().is_empty() {
        "test"
    } else {
        cfg.database.trim()
    };
    let coll = client
        .database(db_name)
        .collection::<mongodb::bson::Document>(collection);

    let filter: mongodb::bson::Document = match where_clause.map(str::trim).filter(|s| !s.is_empty()) {
        Some(json_str) => {
            let val: Value = serde_json::from_str(json_str)
                .map_err(|e| format!("MongoDB 筛选条件需为合法 JSON（例如 {{\"status\": \"active\"}}）：{e}"))?;
            mongodb::bson::to_document(&val).map_err(|e| format!("转换筛选条件失败: {e}"))?
        }
        None => mongodb::bson::doc! {},
    };

    let total_rows = if filter.is_empty() {
        coll.estimated_document_count().await.unwrap_or(0) as i64
    } else {
        coll.count_documents(filter.clone()).await.unwrap_or(0) as i64
    };

    let mut find = coll
        .find(filter)
        .skip(offset.max(0) as u64)
        .limit(page_size.max(1));
    if let Some(col) = order_by.map(str::trim).filter(|s| !s.is_empty()) {
        let dir = if order_dir.is_some_and(|d| d.eq_ignore_ascii_case("DESC")) {
            -1
        } else {
            1
        };
        let mut sort_doc = mongodb::bson::Document::new();
        sort_doc.insert(col, dir);
        find = find.sort(sort_doc);
    }

    let mut cursor = find
        .await
        .map_err(|e| format!("查询 MongoDB 集合失败: {e}"))?;
    let mut raw_rows: Vec<Value> = Vec::new();
    let mut keys = BTreeSet::new();
    while let Some(doc) = cursor
        .try_next()
        .await
        .map_err(|e| format!("读取 MongoDB 文档失败: {e}"))?
    {
        let map = bson_doc_to_json_map(&doc);
        for k in map.keys() {
            keys.insert(k.clone());
        }
        raw_rows.push(Value::Object(map));
    }

    let mut col_defs = Vec::with_capacity(keys.len());
    if keys.remove("_id") {
        col_defs.push(ColDef {
            name: "_id".into(),
            data_type: "BSON".into(),
        });
    }
    for k in keys {
        col_defs.push(ColDef {
            name: k,
            data_type: "BSON".into(),
        });
    }

    let fetched = raw_rows.len();
    Ok(RowsResult {
        columns: col_defs,
        rows: raw_rows,
        total_rows,
        fetched_rows: fetched,
        offset,
        page_size,
    })
}

fn is_mongodb_write_command(cmd: &mongodb::bson::Document) -> bool {
    let Some(first_key) = cmd.keys().next() else {
        return false;
    };
    matches!(
        first_key.to_ascii_lowercase().as_str(),
        "insert"
            | "update"
            | "delete"
            | "findandmodify"
            | "bulkwrite"
            | "create"
            | "drop"
            | "dropdatabase"
            | "createindexes"
            | "dropindexes"
            | "renamecollection"
            | "collmod"
    )
}

pub async fn mongodb_execute(
    cfg: &ConnectionConfig,
    input: &str,
    timeout_secs: u64,
) -> Result<DbExecuteResult, String> {
    let started = Instant::now();
    let trimmed = input.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err("MongoDB 命令不能为空".into());
    }

    // 友好快捷语法：`show dbs` / `show collections` / `db.col.find({...})`
    let lower = trimmed.to_ascii_lowercase();
    if lower == "show dbs" || lower == "show databases" {
        let dbs = mongodb_databases(cfg).await?;
        let rows: Vec<Value> = dbs
            .into_iter()
            .map(|d| {
                let mut m = Map::new();
                m.insert("database".into(), Value::String(d));
                Value::Object(m)
            })
            .collect();
        let row_count = rows.len();
        return Ok(DbExecuteResult::simple(
            vec!["database".into()],
            rows,
            row_count,
            started.elapsed().as_millis(),
        ));
    }
    if lower == "show collections" || lower == "show tables" {
        let cols = mongodb_tables(cfg).await?;
        let rows: Vec<Value> = cols
            .into_iter()
            .map(|c| {
                let mut m = Map::new();
                m.insert("collection".into(), Value::String(c.name));
                Value::Object(m)
            })
            .collect();
        let row_count = rows.len();
        return Ok(DbExecuteResult::simple(
            vec!["collection".into()],
            rows,
            row_count,
            started.elapsed().as_millis(),
        ));
    }

    // 解析 db.<collection>.find({...}) 简写
    if let Some(rest) = trimmed.strip_prefix("db.") {
        if let Some((coll_name, call)) = rest.split_once('.') {
            if let Some(inner) = call.strip_prefix("find(").and_then(|s| s.strip_suffix(')')) {
                let filter_str = inner.trim();
                let res = mongodb_table_rows(
                    cfg,
                    coll_name.trim(),
                    200,
                    0,
                    if filter_str.is_empty() { None } else { Some(filter_str) },
                    None,
                    None,
                )
                .await?;
                return Ok(DbExecuteResult::simple(
                    res.columns.into_iter().map(|c| c.name).collect(),
                    res.rows,
                    res.fetched_rows,
                    started.elapsed().as_millis(),
                ));
            }
        }
    }

    // 标准 MongoDB JSON 命令对象，如 {"find": "users", "filter": {}, "limit": 50} 或 {"ping": 1}
    let val: Value = serde_json::from_str(trimmed).map_err(|e| {
        format!(
            "MongoDB 查询需为 JSON 命令（如 {{\"find\": \"users\", \"limit\": 20}}）或快捷语法（show collections / db.users.find({{}})）：{e}"
        )
    })?;
    let cmd_doc = mongodb::bson::to_document(&val)
        .map_err(|e| format!("转换 MongoDB 命令失败: {e}"))?;

    if cfg.read_only == Some(true) && is_mongodb_write_command(&cmd_doc) {
        return Err("当前连接处于只读模式，已拦截 MongoDB 写命令".into());
    }

    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let client = connect_mongodb_endpoint(cfg, &endpoint.host, endpoint.port)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let db_name = if cfg.database.trim().is_empty() {
        "admin"
    } else {
        cfg.database.trim()
    };

    let result_doc = tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        client.database(db_name).run_command(cmd_doc),
    )
    .await
    .map_err(|_| format!("MongoDB 命令执行超时（{timeout_secs} 秒）"))?
    .map_err(|e| format!("MongoDB 命令执行失败: {e}"))?;

    // 如果返回 cursor.firstBatch，展开为表格行
    let json_val = serde_json::to_value(&result_doc).unwrap_or(Value::Null);
    if let Some(batch) = json_val
        .get("cursor")
        .and_then(|c| c.get("firstBatch"))
        .and_then(|b| b.as_array())
    {
        let mut rows = Vec::with_capacity(batch.len());
        let mut keys = BTreeSet::new();
        for item in batch {
            if let Value::Object(m) = item {
                for k in m.keys() {
                    keys.insert(k.clone());
                }
                rows.push(Value::Object(m.clone()));
            }
        }
        let mut cols = Vec::with_capacity(keys.len());
        if keys.remove("_id") {
            cols.push("_id".into());
        }
        cols.extend(keys);
        let row_count = rows.len();
        return Ok(DbExecuteResult::simple(
            cols,
            rows,
            row_count,
            started.elapsed().as_millis(),
        ));
    }

    let mut row = Map::new();
    row.insert("result".into(), json_val);
    Ok(DbExecuteResult::simple(
        vec!["result".into()],
        vec![Value::Object(row)],
        1,
        started.elapsed().as_millis(),
    ))
}

// ═══════════════════════════════════════════════════════════════════════════════
// 3. ClickHouse — HTTP(S) 接口 (reqwest + rustls-tls + FORMAT JSON)
// ═══════════════════════════════════════════════════════════════════════════════

fn clickhouse_client(cfg: &ConnectionConfig, timeout_secs: u64) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(timeout_secs));
    if matches!(cfg.effective_ssl_mode(), "prefer" | "require") {
        builder = builder.danger_accept_invalid_certs(true);
    }
    if cfg.effective_ssl_mode() != "disable" {
        if let Some(ca) = cfg.ssl_ca_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let bytes = std::fs::read(ca)
                .map_err(|e| format!("[db_tls] 读取 CA 根证书失败（{ca}）: {e}"))?;
            let cert = reqwest::Certificate::from_pem(&bytes)
                .map_err(|e| format!("[db_tls] 解析 CA 根证书 PEM 失败: {e}"))?;
            builder = builder.add_root_certificate(cert);
        }
        if let Some(cert_path) = cfg.ssl_cert_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let mut pem = std::fs::read(cert_path)
                .map_err(|e| format!("[db_tls] 读取客户端证书失败（{cert_path}）: {e}"))?;
            if let Some(key_path) = cfg.ssl_key_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if key_path != cert_path {
                    let key_bytes = std::fs::read(key_path)
                        .map_err(|e| format!("[db_tls] 读取客户端私钥失败（{key_path}）: {e}"))?;
                    if !pem.ends_with(b"\n") {
                        pem.push(b'\n');
                    }
                    pem.extend_from_slice(&key_bytes);
                }
            }
            let identity = reqwest::Identity::from_pem(&pem)
                .map_err(|e| format!("[db_tls] 解析客户端 mTLS 证书/私钥失败: {e}"))?;
            builder = builder.identity(identity);
        }
    }
    builder
        .build()
        .map_err(|e| format!("初始化 ClickHouse HTTP 客户端失败: {e}"))
}

fn clickhouse_base_url(cfg: &ConnectionConfig, host: &str, port: u16) -> String {
    let scheme = if cfg.effective_ssl_mode() == "disable" {
        "http"
    } else {
        "https"
    };
    let db = cfg.database.trim();
    if db.is_empty() {
        format!("{scheme}://{host}:{port}/")
    } else {
        format!(
            "{scheme}://{host}:{port}/?database={}",
            url_encode_component(db)
        )
    }
}

async fn clickhouse_http_query(
    cfg: &ConnectionConfig,
    host: &str,
    port: u16,
    sql: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let client = clickhouse_client(cfg, timeout_secs)?;
    let url = clickhouse_base_url(cfg, host, port);
    let mut req = client.post(&url).body(sql.to_string());
    if let Some(user) = cfg.username.as_deref().filter(|u| !u.trim().is_empty()) {
        req = req.header("X-ClickHouse-User", user.trim());
    }
    if let Some(pass) = cfg.password.as_deref().filter(|p| !p.is_empty()) {
        req = req.header("X-ClickHouse-Key", pass);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("ClickHouse HTTP 请求失败: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取 ClickHouse 响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!("ClickHouse HTTP {}: {}", status.as_u16(), text.trim()));
    }
    Ok(text)
}

fn parse_clickhouse_json(body: &str) -> Result<(Vec<ColDef>, Vec<Map<String, Value>>), String> {
    if body.trim().is_empty() {
        return Ok((vec![], vec![]));
    }
    let parsed: Value = serde_json::from_str(body)
        .map_err(|e| format!("解析 ClickHouse JSON 响应失败: {e}"))?;
    let cols: Vec<ColDef> = parsed
        .get("meta")
        .and_then(|m| m.as_array())
        .map(|arr| {
            arr.iter()
                .map(|c| ColDef {
                    name: c.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    data_type: c.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    let rows: Vec<Map<String, Value>> = parsed
        .get("data")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_object().cloned())
                .collect()
        })
        .unwrap_or_default();
    Ok((cols, rows))
}

pub async fn test_clickhouse_endpoint(
    cfg: &ConnectionConfig,
    host: &str,
    port: u16,
) -> Result<(), String> {
    let _ = clickhouse_http_query(cfg, host, port, "SELECT 1", 6).await?;
    Ok(())
}

pub async fn test_clickhouse(cfg: &ConnectionConfig) -> Result<(), String> {
    let endpoint = endpoint_for_cfg(cfg).await?;
    test_clickhouse_endpoint(cfg, &endpoint.host, endpoint.port).await
}

pub async fn clickhouse_databases(cfg: &ConnectionConfig) -> Result<Vec<String>, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let body = clickhouse_http_query(cfg, &endpoint.host, endpoint.port, "SHOW DATABASES FORMAT JSON", 15)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let (_, rows) = parse_clickhouse_json(&body)?;
    Ok(rows
        .into_iter()
        .filter_map(|r| r.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect())
}

pub async fn clickhouse_tables(cfg: &ConnectionConfig) -> Result<Vec<TableInfo>, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let db = if cfg.database.trim().is_empty() {
        "default"
    } else {
        cfg.database.trim()
    };
    let sql = format!(
        "SELECT database, name, engine, comment FROM system.tables \
         WHERE database = '{}' ORDER BY name FORMAT JSON",
        escape_sql_str(db)
    );
    let body = clickhouse_http_query(cfg, &endpoint.host, endpoint.port, &sql, 15)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let (_, rows) = parse_clickhouse_json(&body)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let engine = r
                .get("engine")
                .and_then(|v| v.as_str())
                .unwrap_or("MergeTree")
                .to_string();
            let table_type = if engine.to_ascii_uppercase().contains("VIEW") {
                "VIEW".to_string()
            } else {
                "BASE TABLE".to_string()
            };
            TableInfo {
                name: r.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                schema: r.get("database").and_then(|v| v.as_str()).map(|s| s.to_string()),
                table_type,
                engine: Some(engine),
                comment: r
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
            }
        })
        .collect())
}

pub async fn clickhouse_table_info(
    cfg: &ConnectionConfig,
    table: &str,
) -> Result<TableDetail, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let default_db = if cfg.database.trim().is_empty() {
        "default"
    } else {
        cfg.database.trim()
    };
    let (db, tname) = split_schema_table(table, default_db);
    let sql = format!(
        "SELECT name, type, default_kind, default_expression, is_in_primary_key, is_in_sorting_key \
         FROM system.columns \
         WHERE database = '{}' AND table = '{}' ORDER BY position FORMAT JSON",
        escape_sql_str(db),
        escape_sql_str(tname)
    );
    let body = clickhouse_http_query(cfg, &endpoint.host, endpoint.port, &sql, 15)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let (_, rows) = parse_clickhouse_json(&body)?;

    let mut columns = Vec::with_capacity(rows.len());
    let mut pk_cols = Vec::new();
    for r in rows {
        let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let dtype = r.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let nullable = dtype.starts_with("Nullable(");
        let is_pk = r
            .get("is_in_primary_key")
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            == 1;
        if is_pk {
            pk_cols.push(name.clone());
        }
        let default_expr = r
            .get("default_expression")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let extra = r
            .get("default_kind")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        columns.push(ColumnInfo {
            name,
            data_type: dtype,
            nullable,
            is_primary_key: is_pk,
            is_foreign_key: false,
            default_value: default_expr,
            extra,
        });
    }

    let indexes = if pk_cols.is_empty() {
        vec![]
    } else {
        vec![IndexInfo {
            name: "PRIMARY".into(),
            columns: pk_cols,
            is_unique: false,
            is_primary: true,
        }]
    };

    Ok(TableDetail {
        table: TableInfo {
            name: tname.to_string(),
            schema: Some(db.to_string()),
            table_type: "BASE TABLE".into(),
            engine: Some("ClickHouse".into()),
            comment: None,
        },
        columns,
        indexes,
        foreign_keys: vec![],
    })
}

pub async fn clickhouse_table_ddl(
    cfg: &ConnectionConfig,
    table: &str,
) -> Result<String, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let default_db = if cfg.database.trim().is_empty() {
        "default"
    } else {
        cfg.database.trim()
    };
    let (db, tname) = split_schema_table(table, default_db);
    let sql = format!(
        "SHOW CREATE TABLE {}.{} FORMAT TSVRaw",
        quote_backtick_ident(db),
        quote_backtick_ident(tname)
    );
    let body = clickhouse_http_query(cfg, &endpoint.host, endpoint.port, &sql, 15)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    Ok(format!("{};", body.trim().trim_end_matches(';')))
}

pub async fn clickhouse_table_rows(
    cfg: &ConnectionConfig,
    table: &str,
    page_size: i64,
    offset: i64,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    order_dir: Option<&str>,
) -> Result<RowsResult, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let default_db = if cfg.database.trim().is_empty() {
        "default"
    } else {
        cfg.database.trim()
    };
    let (db, tname) = split_schema_table(table, default_db);
    let fq = format!("{}.{}", quote_backtick_ident(db), quote_backtick_ident(tname));
    let where_sql = where_clause
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|w| format!(" WHERE {w}"))
        .unwrap_or_default();
    let order_sql = order_by
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|col| {
            let dir = if order_dir.is_some_and(|d| d.eq_ignore_ascii_case("DESC")) {
                "DESC"
            } else {
                "ASC"
            };
            format!(" ORDER BY {} {dir}", quote_backtick_ident(col))
        })
        .unwrap_or_default();

    let count_sql = format!("SELECT count() AS cnt FROM {fq}{where_sql} FORMAT JSON");
    let count_body = clickhouse_http_query(cfg, &endpoint.host, endpoint.port, &count_sql, 20)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let (_, count_rows) = parse_clickhouse_json(&count_body)?;
    let total_rows = count_rows
        .first()
        .and_then(|r| r.get("cnt"))
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
        })
        .unwrap_or(0);

    let data_sql = format!(
        "SELECT * FROM {fq}{where_sql}{order_sql} LIMIT {page_size} OFFSET {offset} FORMAT JSON"
    );
    let data_body = clickhouse_http_query(cfg, &endpoint.host, endpoint.port, &data_sql, 30)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;
    let (cols, rows) = parse_clickhouse_json(&data_body)?;
    let fetched = rows.len();

    Ok(RowsResult {
        columns: cols,
        rows: rows.into_iter().map(Value::Object).collect(),
        total_rows,
        fetched_rows: fetched,
        offset,
        page_size,
    })
}

pub async fn clickhouse_execute(
    cfg: &ConnectionConfig,
    sql: &str,
    timeout_secs: u64,
) -> Result<DbExecuteResult, String> {
    if cfg.read_only == Some(true) && !is_sql_read_only(sql) {
        return Err("当前连接处于只读模式，已拦截 ClickHouse 写操作".into());
    }
    let started = Instant::now();
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;

    let trimmed = sql.trim().trim_end_matches(';').trim();
    let is_read = is_sql_read_only(trimmed);
    let has_format = trimmed.to_ascii_uppercase().contains(" FORMAT ");
    let exec_sql = if is_read && !has_format {
        format!("{trimmed} FORMAT JSON")
    } else {
        trimmed.to_string()
    };

    let body = clickhouse_http_query(cfg, &endpoint.host, endpoint.port, &exec_sql, timeout_secs)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e, via_ssh).to_user_message())?;

    if is_read && !has_format {
        let (cols, rows) = parse_clickhouse_json(&body)?;
        let row_count = rows.len();
        Ok(DbExecuteResult::simple(
            cols.into_iter().map(|c| c.name).collect(),
            rows.into_iter().map(Value::Object).collect(),
            row_count,
            started.elapsed().as_millis(),
        ))
    } else {
        let mut row = Map::new();
        row.insert(
            "result".into(),
            Value::String(if body.trim().is_empty() {
                "OK".into()
            } else {
                body.trim().to_string()
            }),
        );
        Ok(DbExecuteResult::simple(
            vec!["result".into()],
            vec![Value::Object(row)],
            1,
            started.elapsed().as_millis(),
        ))
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// 4. DuckDB — 本地 CLI JSON 桥接（无需捆绑 45MB C++ 静态库）
// ═══════════════════════════════════════════════════════════════════════════════

fn run_duckdb_cli_json(
    db_path: &str,
    sql: &str,
    read_only: bool,
) -> Result<Vec<Map<String, Value>>, String> {
    let trimmed_path = db_path.trim();
    if trimmed_path.is_empty() {
        return Err("DuckDB 数据库文件路径不能为空（可填写 .duckdb 路径或 :memory:）".into());
    }
    let mut cmd = std::process::Command::new("duckdb");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if read_only && trimmed_path != ":memory:" {
        cmd.arg("-readonly");
    }
    cmd.arg("-json").arg(trimmed_path).arg("-c").arg(sql);

    let output = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "未检测到本地 `duckdb` CLI，请先安装后重试（Windows: `winget install DuckDB.cli` / macOS: `brew install duckdb` / Linux: https://duckdb.org/docs/installation/）".to_string()
        } else {
            format!("调用 DuckDB CLI 失败: {e}")
        }
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Err(if !stderr.is_empty() { stderr } else { stdout });
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if stdout.is_empty() {
        return Ok(vec![]);
    }
    // DuckDB -json 输出 JSON 数组（多语句时可能输出多个数组，取最后一个非空结果）
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&stdout) {
        return Ok(arr
            .into_iter()
            .filter_map(|v| v.as_object().cloned())
            .collect());
    }
    // 兼容按行输出
    let mut rows = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(t) {
            rows = arr
                .into_iter()
                .filter_map(|v| v.as_object().cloned())
                .collect();
        } else if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(t) {
            rows.push(obj);
        }
    }
    Ok(rows)
}

pub fn test_duckdb(cfg: &ConnectionConfig) -> Result<(), String> {
    let _ = run_duckdb_cli_json(&cfg.database, "SELECT 1 AS ok;", cfg.read_only == Some(true))?;
    Ok(())
}

pub async fn duckdb_tables(cfg: &ConnectionConfig) -> Result<Vec<TableInfo>, String> {
    let path = cfg.database.clone();
    let ro = cfg.read_only == Some(true);
    let rows = tokio::task::spawn_blocking(move || {
        run_duckdb_cli_json(
            &path,
            "SELECT table_schema, table_name, table_type FROM information_schema.tables \
             WHERE table_schema NOT IN ('information_schema', 'pg_catalog') \
             ORDER BY table_schema, table_name;",
            ro,
        )
    })
    .await
    .map_err(|e| format!("DuckDB 任务异常: {e}"))??;

    Ok(rows
        .into_iter()
        .map(|r| {
            let schema = r
                .get("table_schema")
                .and_then(|v| v.as_str())
                .unwrap_or("main")
                .to_string();
            let name = r
                .get("table_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let ttype = r
                .get("table_type")
                .and_then(|v| v.as_str())
                .unwrap_or("BASE TABLE")
                .to_string();
            let display = if schema == "main" {
                name
            } else {
                format!("{schema}.{name}")
            };
            TableInfo {
                name: display,
                schema: Some(schema),
                table_type: ttype,
                engine: Some("DuckDB".into()),
                comment: None,
            }
        })
        .collect())
}

pub async fn duckdb_table_info(cfg: &ConnectionConfig, table: &str) -> Result<TableDetail, String> {
    let path = cfg.database.clone();
    let ro = cfg.read_only == Some(true);
    let (schema, tname) = split_schema_table(table, "main");
    let schema_owned = schema.to_string();
    let tname_owned = tname.to_string();
    let sql = format!(
        "PRAGMA table_info('{}.{}');",
        escape_sql_str(&schema_owned),
        escape_sql_str(&tname_owned)
    );
    let rows = tokio::task::spawn_blocking(move || run_duckdb_cli_json(&path, &sql, ro))
        .await
        .map_err(|e| format!("DuckDB 任务异常: {e}"))??;

    let mut columns = Vec::with_capacity(rows.len());
    for r in rows {
        let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let data_type = r.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let notnull = r.get("notnull").and_then(|v| v.as_bool()).unwrap_or(false);
        let pk = r.get("pk").and_then(|v| v.as_bool()).unwrap_or(false);
        let default_value = r
            .get("dflt_value")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        columns.push(ColumnInfo {
            name,
            data_type,
            nullable: !notnull,
            is_primary_key: pk,
            is_foreign_key: false,
            default_value,
            extra: None,
        });
    }

    Ok(TableDetail {
        table: TableInfo {
            name: table.to_string(),
            schema: Some(schema_owned),
            table_type: "BASE TABLE".into(),
            engine: Some("DuckDB".into()),
            comment: None,
        },
        columns,
        indexes: vec![],
        foreign_keys: vec![],
    })
}

pub async fn duckdb_table_ddl(cfg: &ConnectionConfig, table: &str) -> Result<String, String> {
    let path = cfg.database.clone();
    let ro = cfg.read_only == Some(true);
    let (schema, tname) = split_schema_table(table, "main");
    let sql = format!(
        "SELECT sql FROM duckdb_tables() WHERE schema_name = '{}' AND table_name = '{}' \
         UNION ALL \
         SELECT sql FROM duckdb_views() WHERE schema_name = '{}' AND view_name = '{}' LIMIT 1;",
        escape_sql_str(schema),
        escape_sql_str(tname),
        escape_sql_str(schema),
        escape_sql_str(tname)
    );
    let rows = tokio::task::spawn_blocking(move || run_duckdb_cli_json(&path, &sql, ro))
        .await
        .map_err(|e| format!("DuckDB 任务异常: {e}"))??;
    rows.first()
        .and_then(|r| r.get("sql"))
        .and_then(|v| v.as_str())
        .map(|s| format!("{};", s.trim().trim_end_matches(';')))
        .ok_or_else(|| format!("未找到 DuckDB 对象「{table}」的建表语句"))
}

pub async fn duckdb_table_rows(
    cfg: &ConnectionConfig,
    table: &str,
    page_size: i64,
    offset: i64,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    order_dir: Option<&str>,
) -> Result<RowsResult, String> {
    let path = cfg.database.clone();
    let ro = cfg.read_only == Some(true);
    let (schema, tname) = split_schema_table(table, "main");
    let fq = format!("{}.{}", quote_double_ident(schema), quote_double_ident(tname));
    let where_sql = where_clause
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|w| format!(" WHERE {w}"))
        .unwrap_or_default();
    let order_sql = order_by
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|col| {
            let dir = if order_dir.is_some_and(|d| d.eq_ignore_ascii_case("DESC")) {
                "DESC"
            } else {
                "ASC"
            };
            format!(" ORDER BY {} {dir}", quote_double_ident(col))
        })
        .unwrap_or_default();

    let count_sql = format!("SELECT COUNT(*) AS cnt FROM {fq}{where_sql};");
    let data_sql = format!("SELECT * FROM {fq}{where_sql}{order_sql} LIMIT {page_size} OFFSET {offset};");

    let (count_rows, data_rows) = tokio::task::spawn_blocking(move || {
        let c = run_duckdb_cli_json(&path, &count_sql, ro)?;
        let d = run_duckdb_cli_json(&path, &data_sql, ro)?;
        Ok::<_, String>((c, d))
    })
    .await
    .map_err(|e| format!("DuckDB 任务异常: {e}"))??;

    let total_rows = count_rows
        .first()
        .and_then(|r| r.get("cnt"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let columns: Vec<ColDef> = data_rows
        .first()
        .map(|first| {
            first
                .keys()
                .map(|k| ColDef {
                    name: k.clone(),
                    data_type: "ANY".into(),
                })
                .collect()
        })
        .unwrap_or_default();
    let fetched = data_rows.len();

    Ok(RowsResult {
        columns,
        rows: data_rows.into_iter().map(Value::Object).collect(),
        total_rows,
        fetched_rows: fetched,
        offset,
        page_size,
    })
}

pub async fn duckdb_execute(
    cfg: &ConnectionConfig,
    sql: &str,
    timeout_secs: u64,
) -> Result<DbExecuteResult, String> {
    if cfg.read_only == Some(true) && !is_sql_read_only(sql) {
        return Err("当前连接处于只读模式，已拦截 DuckDB 写操作".into());
    }
    let started = Instant::now();
    let path = cfg.database.clone();
    let sql_owned = sql.to_string();
    let ro = cfg.read_only == Some(true);

    let rows = tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        tokio::task::spawn_blocking(move || run_duckdb_cli_json(&path, &sql_owned, ro)),
    )
    .await
    .map_err(|_| format!("DuckDB 执行超时（{timeout_secs} 秒）"))?
    .map_err(|e| format!("DuckDB 任务异常: {e}"))??;

    let columns: Vec<String> = rows
        .first()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let row_count = rows.len();

    Ok(DbExecuteResult::simple(
        columns,
        rows.into_iter().map(Value::Object).collect(),
        row_count,
        started.elapsed().as_millis(),
    ))
}

#[allow(dead_code)]
pub fn default_port_ext(kind: &DbKind) -> u16 {
    default_port(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_mongodb_uri_with_ssl_modes() {
        let mut cfg = ConnectionConfig {
            kind: DbKind::MongoDb,
            host: "10.0.0.12".into(),
            port: Some(27017),
            database: "shop".into(),
            username: Some("admin".into()),
            password: Some("p@ss!".into()),
            ssl_mode: Some("require".into()),
            ..Default::default()
        };
        let uri = mongodb_uri(&cfg, "10.0.0.12", 27017);
        assert!(uri.starts_with("mongodb://admin:p%40ss%21@10.0.0.12:27017/shop?"));
        assert!(uri.contains("tls=true"));
        assert!(uri.contains("tlsAllowInvalidCertificates=true"));

        cfg.ssl_mode = Some("verify-full".into());
        cfg.ssl_ca_path = Some("/etc/ssl/ca.pem".into());
        cfg.ssl_cert_path = Some("/etc/ssl/client.pem".into());
        let strict = mongodb_uri(&cfg, "10.0.0.12", 27017);
        assert!(strict.contains("tls=true"));
        assert!(!strict.contains("tlsAllowInvalidCertificates=true"));
        assert!(strict.contains("tlsCAFile=%2Fetc%2Fssl%2Fca.pem"));
        assert!(strict.contains("tlsCertificateKeyFile=%2Fetc%2Fssl%2Fclient.pem"));
    }

    #[test]
    fn builds_clickhouse_url_with_ssl_modes() {
        let mut cfg = ConnectionConfig {
            kind: DbKind::ClickHouse,
            database: "analytics".into(),
            ssl_mode: Some("disable".into()),
            ..Default::default()
        };
        assert_eq!(
            clickhouse_base_url(&cfg, "127.0.0.1", 8123),
            "http://127.0.0.1:8123/?database=analytics"
        );
        cfg.ssl_mode = Some("require".into());
        assert_eq!(
            clickhouse_base_url(&cfg, "127.0.0.1", 8443),
            "https://127.0.0.1:8443/?database=analytics"
        );
        cfg.ssl_ca_path = Some("/nonexistent/lazydba_missing_ch_ca.pem".into());
        let err = clickhouse_client(&cfg, 5).unwrap_err();
        assert!(err.contains("[db_tls]"));
    }
}

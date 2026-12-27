//! 实时服务器会话与活动监控模块（MySQL 兼容系 SHOW FULL PROCESSLIST / PostgreSQL pg_stat_activity）
//! 支持只读模式保护、严格整数 ID 校验防注入、以及一键取消查询（KILL QUERY / pg_cancel_backend）与终止会话（KILL / pg_terminate_backend）
use crate::db_connect::PoolManager;
use crate::model::{ConnectionConfig, DbKind, SqlHistoryEntry};
use crate::store::StoreState;
use serde::{Deserialize, Serialize};
use sqlx::{Column, Row};
use tauri::State;

/// 单条数据库活跃会话 / 进程信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessInfo {
    pub id: String,
    pub user: String,
    pub host: String,
    pub database: String,
    pub command: String,
    pub state: String,
    pub duration_secs: f64,
    pub wait_event: String,
    pub sql: String,
    pub is_self: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillKind {
    Query,
    Session,
}

/// 严格校验待终止的进程 ID（纯正整数）与操作类型（query / session），彻底阻断 SQL 注入
pub fn parse_kill_target(process_id: &str, kill_type: &str) -> Result<(u64, KillKind), String> {
    let trimmed_id = process_id.trim();
    if trimmed_id.is_empty() || !trimmed_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("无效的会话 ID：「{}」（必须为正整数）", process_id));
    }
    let id = trimmed_id
        .parse::<u64>()
        .map_err(|_| format!("无效的会话 ID：「{}」", process_id))?;
    if id == 0 {
        return Err("会话 ID 不能为 0".to_string());
    }
    let kind = match kill_type.trim().to_ascii_lowercase().as_str() {
        "query" | "cancel" => KillKind::Query,
        "session" | "connection" | "terminate" => KillKind::Session,
        other => {
            return Err(format!(
                "不支持的终止类型：「{}」（仅支持 query 或 session）",
                other
            ));
        }
    };
    Ok((id, kind))
}

fn mysql_cell_string(row: &sqlx::mysql::MySqlRow, idx: usize) -> String {
    if let Ok(Some(v)) = row.try_get::<Option<String>, _>(idx) {
        return v;
    }
    if let Ok(Some(bytes)) = row.try_get::<Option<Vec<u8>>, _>(idx) {
        return String::from_utf8_lossy(&bytes).to_string();
    }
    if let Ok(Some(n)) = row.try_get::<Option<i64>, _>(idx) {
        return n.to_string();
    }
    if let Ok(Some(n)) = row.try_get::<Option<u64>, _>(idx) {
        return n.to_string();
    }
    String::new()
}

fn mysql_col_index(row: &sqlx::mysql::MySqlRow, names: &[&str]) -> Option<usize> {
    for (idx, col) in row.columns().iter().enumerate() {
        let col_lower = col.name().to_ascii_lowercase();
        if names.iter().any(|n| *n == col_lower) {
            return Some(idx);
        }
    }
    None
}

/// 获取数据库实时活动会话列表（MySQL 兼容系 & PostgreSQL）
#[tauri::command]
pub async fn db_process_list(
    pools: State<'_, PoolManager>,
    store: State<'_, StoreState>,
    cfg: ConnectionConfig,
) -> Result<Vec<ProcessInfo>, String> {
    let cfg = store.resolve_secrets(cfg);
    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            mysql_process_list(&pools, &cfg).await
        }
        DbKind::Postgres => postgres_process_list(&pools, &cfg).await,
        other => Err(format!(
            "{} 暂不支持实时会话监控（当前支持 MySQL / MariaDB / TiDB / OceanBase / PostgreSQL）",
            other.display_name()
        )),
    }
}

async fn mysql_process_list(
    pools: &PoolManager,
    cfg: &ConnectionConfig,
) -> Result<Vec<ProcessInfo>, String> {
    let pool = pools.get_mysql_pool(cfg).await?;
    let mut conn = pool.acquire().await.map_err(|e| format!("获取连接失败: {e}"))?;

    let self_id: u64 = sqlx::query_scalar::<_, u64>("SELECT CONNECTION_ID()")
        .fetch_one(&mut *conn)
        .await
        .unwrap_or(0);

    let rows = sqlx::query("SHOW FULL PROCESSLIST")
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| format!("查询 SHOW FULL PROCESSLIST 失败: {e}"))?;

    let mut list = Vec::with_capacity(rows.len());
    for row in &rows {
        let id_str = mysql_col_index(row, &["id"])
            .map(|i| mysql_cell_string(row, i))
            .unwrap_or_default();
        let user = mysql_col_index(row, &["user"])
            .map(|i| mysql_cell_string(row, i))
            .unwrap_or_default();
        let host = mysql_col_index(row, &["host"])
            .map(|i| mysql_cell_string(row, i))
            .unwrap_or_default();
        let database = mysql_col_index(row, &["db", "database"])
            .map(|i| mysql_cell_string(row, i))
            .unwrap_or_default();
        let command = mysql_col_index(row, &["command"])
            .map(|i| mysql_cell_string(row, i))
            .unwrap_or_default();
        let duration_secs = mysql_col_index(row, &["time"])
            .and_then(|i| mysql_cell_string(row, i).parse::<f64>().ok())
            .unwrap_or(0.0);
        let state = mysql_col_index(row, &["state"])
            .map(|i| mysql_cell_string(row, i))
            .unwrap_or_default();
        let sql = mysql_col_index(row, &["info"])
            .map(|i| mysql_cell_string(row, i))
            .unwrap_or_default();
        let is_self = self_id > 0 && id_str.parse::<u64>().ok() == Some(self_id);

        list.push(ProcessInfo {
            id: id_str,
            user,
            host,
            database,
            command,
            state,
            duration_secs,
            wait_event: String::new(),
            sql,
            is_self,
        });
    }

    // 活跃查询优先，其次按耗时降序
    list.sort_by(|a, b| {
        let a_active = !a.command.eq_ignore_ascii_case("sleep") && !a.sql.trim().is_empty();
        let b_active = !b.command.eq_ignore_ascii_case("sleep") && !b.sql.trim().is_empty();
        b_active
            .cmp(&a_active)
            .then_with(|| {
                b.duration_secs
                    .partial_cmp(&a.duration_secs)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    Ok(list)
}

async fn postgres_process_list(
    pools: &PoolManager,
    cfg: &ConnectionConfig,
) -> Result<Vec<ProcessInfo>, String> {
    let pool = pools.get_postgres_pool(cfg).await?;
    let mut conn = pool.acquire().await.map_err(|e| format!("获取连接失败: {e}"))?;

    let sql = r#"
        SELECT
            pid::text AS id,
            COALESCE(usename, '') AS username,
            COALESCE(client_addr::text, 'local') AS host,
            COALESCE(datname, '') AS database_name,
            COALESCE(backend_type, '') AS command,
            COALESCE(state, '') AS state,
            COALESCE(
                EXTRACT(EPOCH FROM (clock_timestamp() - COALESCE(query_start, xact_start, backend_start)))::float8,
                0.0
            ) AS duration_secs,
            CASE
                WHEN wait_event_type IS NOT NULL AND wait_event IS NOT NULL THEN wait_event_type || ':' || wait_event
                ELSE COALESCE(wait_event, '')
            END AS wait_event,
            COALESCE(query, '') AS query_text,
            (pid = pg_backend_pid()) AS is_self
        FROM pg_stat_activity
        ORDER BY
            CASE WHEN state = 'active' THEN 0 WHEN state LIKE 'idle in transaction%' THEN 1 ELSE 2 END,
            duration_secs DESC
        LIMIT 500
    "#;

    let rows = sqlx::query(sql)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| format!("查询 pg_stat_activity 失败: {e}"))?;

    let mut list = Vec::with_capacity(rows.len());
    for row in rows {
        list.push(ProcessInfo {
            id: row.try_get::<String, _>(0).unwrap_or_default(),
            user: row.try_get::<String, _>(1).unwrap_or_default(),
            host: row.try_get::<String, _>(2).unwrap_or_default(),
            database: row.try_get::<String, _>(3).unwrap_or_default(),
            command: row.try_get::<String, _>(4).unwrap_or_default(),
            state: row.try_get::<String, _>(5).unwrap_or_default(),
            duration_secs: row.try_get::<f64, _>(6).unwrap_or(0.0).max(0.0),
            wait_event: row.try_get::<String, _>(7).unwrap_or_default(),
            sql: row.try_get::<String, _>(8).unwrap_or_default(),
            is_self: row.try_get::<bool, _>(9).unwrap_or(false),
        });
    }

    Ok(list)
}

/// 终止指定数据库会话或取消其正在运行的查询
#[tauri::command]
pub async fn db_kill_process(
    pools: State<'_, PoolManager>,
    store: State<'_, StoreState>,
    cfg: ConnectionConfig,
    process_id: String,
    kill_type: String,
) -> Result<String, String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，已拦截终止会话/查询操作".to_string());
    }

    let (pid, kind) = parse_kill_target(&process_id, &kill_type)?;
    let started = std::time::Instant::now();

    let (audit_sql, message) = match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(&cfg).await?;
            let stmt = match kind {
                KillKind::Query => format!("KILL QUERY {}", pid),
                KillKind::Session => format!("KILL {}", pid),
            };
            sqlx::query(&stmt)
                .execute(&pool)
                .await
                .map_err(|e| format!("执行 {} 失败: {}", stmt, e))?;
            let msg = match kind {
                KillKind::Query => format!("已发送取消查询指令：{}", stmt),
                KillKind::Session => format!("已终止会话连接：{}", stmt),
            };
            (stmt, msg)
        }
        DbKind::Postgres => {
            let pid_i32 = i32::try_from(pid)
                .map_err(|_| format!("PostgreSQL PID 超出范围：{}", pid))?;
            let pool = pools.get_postgres_pool(&cfg).await?;
            let (fn_name, stmt) = match kind {
                KillKind::Query => (
                    "pg_cancel_backend",
                    format!("SELECT pg_cancel_backend({})", pid_i32),
                ),
                KillKind::Session => (
                    "pg_terminate_backend",
                    format!("SELECT pg_terminate_backend({})", pid_i32),
                ),
            };
            let ok: bool = sqlx::query_scalar(&format!("SELECT {}( $1 )", fn_name))
                .bind(pid_i32)
                .fetch_one(&pool)
                .await
                .map_err(|e| format!("执行 {}({}) 失败: {}", fn_name, pid_i32, e))?;
            let msg = if ok {
                format!("已成功执行 {}({})", fn_name, pid_i32)
            } else {
                format!(
                    "{}({}) 返回 false（目标进程可能已结束或权限不足）",
                    fn_name, pid_i32
                )
            };
            (stmt, msg)
        }
        other => {
            return Err(format!(
                "{} 暂不支持终止会话操作",
                other.display_name()
            ));
        }
    };

    // 记录审计日志
    let _ = store.sql_history_add(&SqlHistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        conn_id: cfg.id.clone(),
        conn_name: cfg.name.clone(),
        db_kind: cfg.kind.as_str().to_string(),
        database: cfg.database.clone(),
        action: "maintenance".to_string(),
        sql: audit_sql,
        ok: true,
        duration_ms: started.elapsed().as_millis() as u64,
        row_count: 0,
        error: None,
        executed_at: chrono::Utc::now().to_rfc3339(),
    });

    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_kill_target_validates_strict_numeric_id_and_kind() {
        assert_eq!(parse_kill_target("42", "query").unwrap(), (42, KillKind::Query));
        assert_eq!(parse_kill_target(" 9981 ", "session").unwrap(), (9981, KillKind::Session));
        assert!(parse_kill_target("0", "query").is_err());
        assert!(parse_kill_target("-5", "query").is_err());
        assert!(parse_kill_target("42; DROP TABLE users", "session").is_err());
        assert!(parse_kill_target("abc", "query").is_err());
        assert!(parse_kill_target("42", "drop").is_err());
    }
}

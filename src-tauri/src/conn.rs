// M2+M3: 连接测试 —— 对 MySQL / PostgreSQL / SQLite / Redis 做真实连通性检查
// M3: 当连接启用 SSH 时，先建立隧道，再通过转发端口连接数据库
use crate::db_connect::{
    default_port, endpoint_for_cfg, mysql_connect_options, postgres_connect_options, redis_url,
    ssh_enabled,
};
use crate::error_diag::{diagnose_db_error, diagnose_prefixed_error, ErrorDiagnosis};
use crate::model::{ConnectionConfig, DbKind};
use crate::ssh::{build_ssh_auth, SshTunnelManager};
use crate::store::StoreState;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// 连接测试结果
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnTestResult {
    pub ok: bool,
    pub duration_ms: u64,
    pub via_ssh: bool,
    pub local_port: Option<u16>,
    /// 错误分类码：ssh_net | ssh_protocol | ssh_auth | ssh_tunnel | db_net | db_tls | db_auth | db_permission | db_not_found | database
    pub error_stage: Option<String>,
    /// 中文结论标签（如「数据库网络不通」「SSH 认证失败」「数据库用户名或密码错误」「无访问权限」）
    pub error_category: Option<String>,
    /// 面向用户的明确错误原因
    pub error: Option<String>,
    /// 针对性排查建议
    pub suggestions: Vec<String>,
    /// 底层驱动/网络原始错误信息
    pub raw_error: Option<String>,
}

impl ConnTestResult {
    pub fn ok(duration_ms: u64, via_ssh: bool, local_port: Option<u16>) -> Self {
        Self {
            ok: true,
            duration_ms,
            via_ssh,
            local_port,
            error_stage: None,
            error_category: None,
            error: None,
            suggestions: vec![],
            raw_error: None,
        }
    }

    pub fn from_diag(duration_ms: u64, via_ssh: bool, diag: ErrorDiagnosis) -> Self {
        Self {
            ok: false,
            duration_ms,
            via_ssh,
            local_port: None,
            error_stage: Some(diag.stage),
            error_category: Some(diag.category),
            error: Some(diag.summary),
            suggestions: diag.suggestions,
            raw_error: Some(diag.raw_error),
        }
    }

    pub fn err(
        duration_ms: u64,
        via_ssh: bool,
        cfg: &ConnectionConfig,
        error: String,
        locale: Option<&str>,
    ) -> Self {
        let diag = diagnose_prefixed_error(&error, cfg, via_ssh).localize(locale, cfg, via_ssh);
        Self::from_diag(duration_ms, via_ssh, diag)
    }
}

#[tauri::command]
pub async fn conn_test(
    app: AppHandle,
    cfg: ConnectionConfig,
    locale: Option<String>,
) -> ConnTestResult {
    let cfg = app.state::<StoreState>().resolve_secrets(cfg);
    let started = Instant::now();

    // M3: 是否启用 SSH 隧道
    let via_ssh = ssh_enabled(&cfg);

    if via_ssh {
        let result = test_via_ssh(&app, &cfg).await;
        let duration_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(local_port) => ConnTestResult::ok(duration_ms, true, Some(local_port)),
            Err(e) => ConnTestResult::err(duration_ms, true, &cfg, e, locale.as_deref()),
        }
    } else {
        let result = match cfg.kind {
            DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
                test_mysql(&cfg).await
            }
            DbKind::Postgres => test_postgres(&cfg).await,
            DbKind::Sqlite => test_sqlite(&cfg),
            DbKind::Redis => test_redis(&cfg).await,
            DbKind::Mssql => crate::drivers_ext::test_mssql(&cfg).await,
            DbKind::MongoDb => crate::drivers_ext::test_mongodb(&cfg).await,
            DbKind::ClickHouse => crate::drivers_ext::test_clickhouse(&cfg).await,
            DbKind::DuckDb => crate::drivers_ext::test_duckdb(&cfg),
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(()) => ConnTestResult::ok(duration_ms, false, None),
            Err(e) => ConnTestResult::from_diag(
                duration_ms,
                false,
                diagnose_db_error(&cfg, &e, false).localize(locale.as_deref(), &cfg, false),
            ),
        }
    }
}

/// 通过 SSH 隧道测试数据库连通性
async fn test_via_ssh(app: &AppHandle, cfg: &ConnectionConfig) -> Result<u16, String> {
    let ssh_cfg = cfg.ssh.as_ref().ok_or("[ssh_auth] SSH 配置缺失".to_string())?;

    // 构建 SSH 认证方式
    let auth = build_ssh_auth(ssh_cfg)?;

    // 获取 SSH 隧道管理器
    let ssh_manager = app.state::<Arc<SshTunnelManager>>();

    let tunnel = ssh_manager
        .open_tunnel(
            cfg.id.clone(),
            &ssh_cfg.host,
            ssh_cfg.port,
            &ssh_cfg.user,
            auth,
            &cfg.host,
            cfg.port.unwrap_or_else(|| default_port(&cfg.kind)),
        )
        .await?;
    let local_port = tunnel.local_port;

    // 通过转发端口测试数据库（连接 127.0.0.1:local_port，SSH 隧道透明转发）
    // 保留数据库原生错误文本，交由 diagnose_db_error(..., via_ssh=true) 精确区分密码错 / 权限不足 / 网络不通 / TLS
    let test_result = match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            test_mysql_at(cfg, "127.0.0.1", local_port)
                .await
                .map_err(|e| if e.starts_with('[') { e } else { format!("[database] {}", e) })
        }
        DbKind::Postgres => {
            test_postgres_at(cfg, "127.0.0.1", local_port)
                .await
                .map_err(|e| if e.starts_with('[') { e } else { format!("[database] {}", e) })
        }
        DbKind::Redis => {
            match redis_url(cfg, "127.0.0.1", local_port) {
                Ok(url) => test_redis_url(&url).await.map_err(|e| format!("[database] {}", e)),
                Err(error) => Err(error),
            }
        }
        DbKind::Mssql => crate::drivers_ext::test_mssql_endpoint(cfg, "127.0.0.1", local_port)
            .await
            .map_err(|e| format!("[database] {}", e)),
        DbKind::MongoDb => crate::drivers_ext::test_mongodb_endpoint(cfg, "127.0.0.1", local_port)
            .await
            .map_err(|e| format!("[database] {}", e)),
        DbKind::ClickHouse => {
            crate::drivers_ext::test_clickhouse_endpoint(cfg, "127.0.0.1", local_port)
                .await
                .map_err(|e| format!("[database] {}", e))
        }
        DbKind::Sqlite | DbKind::DuckDb => Err(format!(
            "[ssh_tunnel] {} 为本地文件数据库，不支持 SSH 隧道（无网络连接）",
            cfg.kind.display_name()
        )),
    };

    // 测试完成后关闭隧道（释放端口和后台任务），避免资源泄漏
    ssh_manager.close_tunnel(&cfg.id).await;

    test_result?;
    Ok(local_port)
}

// ─── 直接连接（无 SSH）────────────────────────────────────────────────────────

async fn test_mysql(cfg: &ConnectionConfig) -> Result<(), String> {
    let endpoint = endpoint_for_cfg(cfg).await?;
    test_mysql_at(cfg, &endpoint.host, endpoint.port).await
}

async fn test_mysql_at(cfg: &ConnectionConfig, host: &str, port: u16) -> Result<(), String> {
    let connect_opts = mysql_connect_options(cfg, host, port)?;
    let options = sqlx::mysql::MySqlPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5));
    tokio::time::timeout(Duration::from_secs(6), options.connect_with(connect_opts))
        .await
        .map_err(|_| "MySQL 连接超时（6秒）".to_string())?
        .map_err(|e| format!("MySQL 连接失败: {}", e))?;
    Ok(())
}

async fn test_postgres(cfg: &ConnectionConfig) -> Result<(), String> {
    let endpoint = endpoint_for_cfg(cfg).await?;
    test_postgres_at(cfg, &endpoint.host, endpoint.port).await
}

async fn test_postgres_at(cfg: &ConnectionConfig, host: &str, port: u16) -> Result<(), String> {
    let connect_opts = postgres_connect_options(cfg, host, port)?;
    let options = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5));
    tokio::time::timeout(Duration::from_secs(6), options.connect_with(connect_opts))
        .await
        .map_err(|_| "PostgreSQL 连接超时（6秒）".to_string())?
        .map_err(|e| format!("PostgreSQL 连接失败: {}", e))?;
    Ok(())
}

fn test_sqlite(cfg: &ConnectionConfig) -> Result<(), String> {
    let path = cfg.database.trim();
    if path.is_empty() {
        return Err("SQLite 文件路径不能为空".into());
    }
    if path == ":memory:" {
        return Ok(());
    }
    if path.starts_with("file:") {
        rusqlite::Connection::open(path).map_err(|e| format!("SQLite 打开失败: {}", e))?;
    } else {
        rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| format!("SQLite 打开失败: {}", e))?;
    }
    Ok(())
}

async fn test_redis(cfg: &ConnectionConfig) -> Result<(), String> {
    let endpoint = endpoint_for_cfg(cfg).await?;
    let url = redis_url(cfg, &endpoint.host, endpoint.port)?;
    test_redis_url(&url).await
}

async fn test_redis_url(url: &str) -> Result<(), String> {
    let client = redis::Client::open(url).map_err(|e| format!("Redis 配置无效: {}", e))?;
    let mut con = tokio::time::timeout(Duration::from_secs(5), client.get_multiplexed_async_connection())
        .await
        .map_err(|_| "Redis 连接超时".to_string())?
        .map_err(|e| format!("Redis 连接失败: {}", e))?;
    let pong = tokio::time::timeout(Duration::from_secs(3), redis::cmd("PING").query_async::<String>(&mut con))
        .await
        .map_err(|_| "Redis PING 超时".to_string())?
        .map_err(|e| format!("Redis PING 失败: {}", e))?;
    if pong.to_uppercase() != "PONG" {
        return Err(format!("Redis 响应异常: {}", pong));
    }
    Ok(())
}

// ─── 辅助函数 ────────────────────────────────────────────────────────────────

/// 仅测试 SSH 连通性 + 认证（不建立端口转发，不连接数据库）
#[tauri::command]
pub async fn conn_ssh_test(
    app: AppHandle,
    cfg: ConnectionConfig,
    locale: Option<String>,
) -> ConnTestResult {
    let cfg = app.state::<StoreState>().resolve_secrets(cfg);
    let started = Instant::now();
    let ssh_cfg = match cfg.ssh.as_ref() {
        Some(s) if s.enabled => s,
        _ => {
            return ConnTestResult::err(
                0,
                true,
                &cfg,
                "[ssh_auth] SSH 未启用".to_string(),
                locale.as_deref(),
            )
        }
    };

    let auth = match build_ssh_auth(ssh_cfg) {
        Ok(a) => a,
        Err(e) => {
            return ConnTestResult::err(
                started.elapsed().as_millis() as u64,
                true,
                &cfg,
                e,
                locale.as_deref(),
            )
        }
    };

    let result = SshTunnelManager::test_ssh(
        &ssh_cfg.host,
        ssh_cfg.port,
        &ssh_cfg.user,
        auth,
    )
    .await;

    let duration_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(()) => ConnTestResult::ok(duration_ms, true, None),
        Err(e) => ConnTestResult::err(duration_ms, true, &cfg, e, locale.as_deref()),
    }
}

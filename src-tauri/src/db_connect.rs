use crate::error_diag::diagnose_db_error;
use crate::model::{ConnectionConfig, DbKind};
use crate::ssh::{build_ssh_auth, open_ssh_tunnel_internal, SshAuthMethod, SshTunnel};
use ring::digest::{digest, SHA256};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, Mutex};

const POOL_IDLE_TTL: Duration = Duration::from_secs(600);
const CACHED_POOL_MAX_CONNS: u32 = 6;

enum CachedPoolKind {
    MySql(sqlx::MySqlPool),
    Postgres(sqlx::PgPool),
}

struct CachedPool {
    fingerprint: String,
    last_used: Instant,
    pool: CachedPoolKind,
    _tunnel: Option<SshTunnel>,
}

/// 常驻连接池与 SSH 隧道缓存管理器（按连接 + 库复用，空闲自动淘汰）
#[derive(Default)]
pub struct PoolManager {
    pools: Mutex<HashMap<String, CachedPool>>,
}

impl PoolManager {
    pub fn new() -> Self {
        Self::default()
    }

    fn cache_key(cfg: &ConnectionConfig) -> String {
        let id = if cfg.id.trim().is_empty() {
            format!("anon:{}:{}", cfg.host.trim(), cfg.port.unwrap_or_else(|| default_port(&cfg.kind)))
        } else {
            cfg.id.clone()
        };
        format!("{}|{}|{}", id, cfg.kind.as_str(), cfg.database.trim())
    }

    fn config_fingerprint(cfg: &ConnectionConfig) -> String {
        let ssh_part = cfg
            .ssh
            .as_ref()
            .map(|s| {
                format!(
                    "{}:{}:{}:{}:{:?}:{}:{}",
                    s.enabled,
                    s.host.trim(),
                    s.port,
                    s.user.trim(),
                    s.auth,
                    s.password.as_deref().unwrap_or(""),
                    s.key_path.as_deref().unwrap_or("")
                )
            })
            .unwrap_or_default();
        let raw = format!(
            "{:?}|{}|{:?}|{}|{}|{}|{:?}|{}|{}",
            cfg.kind,
            cfg.host.trim(),
            cfg.port,
            cfg.database.trim(),
            cfg.username.as_deref().unwrap_or(""),
            cfg.password.as_deref().unwrap_or(""),
            cfg.ssl,
            cfg.effective_ssl_mode(),
            ssh_part
        );
        hex::encode(digest(&SHA256, raw.as_bytes()).as_ref())
    }

    fn evict_expired(map: &mut HashMap<String, CachedPool>) {
        let now = Instant::now();
        map.retain(|_, entry| now.duration_since(entry.last_used) < POOL_IDLE_TTL);
    }

    pub async fn get_mysql_pool(&self, cfg: &ConnectionConfig) -> Result<sqlx::MySqlPool, String> {
        let key = Self::cache_key(cfg);
        let fp = Self::config_fingerprint(cfg);
        {
            let mut map = self.pools.lock().await;
            Self::evict_expired(&mut map);
            if let Some(entry) = map.get_mut(&key) {
                if entry.fingerprint == fp {
                    if let CachedPoolKind::MySql(pool) = &entry.pool {
                        if !pool.is_closed() {
                            entry.last_used = Instant::now();
                            return Ok(pool.clone());
                        }
                    }
                }
            }
            map.remove(&key);
        }

        let opened = open_mysql_pool(cfg, CACHED_POOL_MAX_CONNS).await?;
        let pool = opened.pool.clone();
        let mut map = self.pools.lock().await;
        map.insert(
            key,
            CachedPool {
                fingerprint: fp,
                last_used: Instant::now(),
                pool: CachedPoolKind::MySql(opened.pool),
                _tunnel: opened._tunnel,
            },
        );
        Ok(pool)
    }

    pub async fn get_postgres_pool(&self, cfg: &ConnectionConfig) -> Result<sqlx::PgPool, String> {
        let key = Self::cache_key(cfg);
        let fp = Self::config_fingerprint(cfg);
        {
            let mut map = self.pools.lock().await;
            Self::evict_expired(&mut map);
            if let Some(entry) = map.get_mut(&key) {
                if entry.fingerprint == fp {
                    if let CachedPoolKind::Postgres(pool) = &entry.pool {
                        if !pool.is_closed() {
                            entry.last_used = Instant::now();
                            return Ok(pool.clone());
                        }
                    }
                }
            }
            map.remove(&key);
        }

        let opened = open_postgres_pool(cfg, CACHED_POOL_MAX_CONNS).await?;
        let pool = opened.pool.clone();
        let mut map = self.pools.lock().await;
        map.insert(
            key,
            CachedPool {
                fingerprint: fp,
                last_used: Instant::now(),
                pool: CachedPoolKind::Postgres(opened.pool),
                _tunnel: opened._tunnel,
            },
        );
        Ok(pool)
    }

    /// 主动释放某个连接 ID 关联的全部连接池与 SSH 隧道
    pub async fn disconnect(&self, conn_id: &str) {
        if conn_id.trim().is_empty() {
            return;
        }
        let prefix = format!("{}|", conn_id);
        let removed: Vec<CachedPool> = {
            let mut map = self.pools.lock().await;
            let keys: Vec<String> = map
                .keys()
                .filter(|k| k.starts_with(&prefix))
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        for item in removed {
            match item.pool {
                CachedPoolKind::MySql(p) => p.close().await,
                CachedPoolKind::Postgres(p) => p.close().await,
            }
            drop(item._tunnel);
        }
    }
}

/// 活跃查询取消管理器（按前端传入的 queryId 管理取消信号）
#[derive(Default)]
pub struct QueryManager {
    active: Mutex<HashMap<String, oneshot::Sender<()>>>,
}

impl QueryManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn register(&self, query_id: &str) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        let mut map = self.active.lock().await;
        map.insert(query_id.to_string(), tx);
        rx
    }

    pub async fn cancel(&self, query_id: &str) -> bool {
        let tx = {
            let mut map = self.active.lock().await;
            map.remove(query_id)
        };
        if let Some(tx) = tx {
            let _ = tx.send(());
            true
        } else {
            false
        }
    }

    pub async fn finish(&self, query_id: &str) {
        let mut map = self.active.lock().await;
        map.remove(query_id);
    }
}

pub struct DbEndpoint {
    pub host: String,
    pub port: u16,
    pub tunnel: Option<SshTunnel>,
}

pub struct DbPool<T> {
    pub pool: T,
    pub _tunnel: Option<SshTunnel>,
}

pub fn default_port(kind: &DbKind) -> u16 {
    kind.default_port().unwrap_or(0)
}

pub fn ssh_enabled(cfg: &ConnectionConfig) -> bool {
    cfg.ssh.as_ref().map(|s| s.enabled).unwrap_or(false)
}

pub fn ssh_auth(cfg: &ConnectionConfig) -> Result<Option<SshAuthMethod>, String> {
    let Some(ssh) = cfg.ssh.as_ref() else {
        return Ok(None);
    };
    if !ssh.enabled {
        return Ok(None);
    }
    build_ssh_auth(ssh).map(Some)
}

pub fn required_ssh_auth(cfg: &ConnectionConfig) -> Result<SshAuthMethod, String> {
    ssh_auth(cfg)?.ok_or_else(|| "[auth] SSH 认证配置缺失".to_string())
}

pub async fn endpoint_for_cfg(cfg: &ConnectionConfig) -> Result<DbEndpoint, String> {
    let host = cfg.host.trim();
    let port = cfg.port.unwrap_or_else(|| default_port(&cfg.kind));

    if ssh_enabled(cfg) {
        if cfg.kind.is_local_file() {
            return Err(format!(
                "[tunnel] {} 为本地文件数据库，不支持 SSH 隧道（无网络连接）",
                cfg.kind.display_name()
            ));
        }
        let auth = required_ssh_auth(cfg)?;
        let ssh = cfg
            .ssh
            .as_ref()
            .ok_or_else(|| "[auth] SSH 配置缺失".to_string())?;
        let tunnel =
            open_ssh_tunnel_internal(&ssh.host, ssh.port, &ssh.user, auth, host, port).await?;
        Ok(DbEndpoint {
            host: "127.0.0.1".to_string(),
            port: tunnel.local_port,
            tunnel: Some(tunnel),
        })
    } else {
        Ok(DbEndpoint {
            host: host.to_string(),
            port,
            tunnel: None,
        })
    }
}

pub async fn open_mysql_pool(
    cfg: &ConnectionConfig,
    max_connections: u32,
) -> Result<DbPool<sqlx::MySqlPool>, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let url = mysql_url(cfg, &endpoint.host, endpoint.port);
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(6))
        .connect(&url)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e.to_string(), via_ssh).to_user_message())?;

    Ok(DbPool {
        pool,
        _tunnel: endpoint.tunnel,
    })
}

pub async fn open_postgres_pool(
    cfg: &ConnectionConfig,
    max_connections: u32,
) -> Result<DbPool<sqlx::PgPool>, String> {
    let via_ssh = ssh_enabled(cfg);
    let endpoint = endpoint_for_cfg(cfg).await?;
    let url = postgres_url(cfg, &endpoint.host, endpoint.port);
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(6))
        .connect(&url)
        .await
        .map_err(|e| diagnose_db_error(cfg, &e.to_string(), via_ssh).to_user_message())?;

    Ok(DbPool {
        pool,
        _tunnel: endpoint.tunnel,
    })
}

pub async fn redis_url_for_cfg(
    cfg: &ConnectionConfig,
) -> Result<(String, Option<SshTunnel>), String> {
    let endpoint = endpoint_for_cfg(cfg).await?;
    Ok((redis_url(cfg, &endpoint.host, endpoint.port)?, endpoint.tunnel))
}

pub fn mysql_url(cfg: &ConnectionConfig, host: &str, port: u16) -> String {
    format!(
        "mysql://{}:{}@{}:{}/{}?connect_timeout=5{}&allow-user-variables=true&statement-cache-capacity=0",
        url_encode(username_for_cfg(cfg)),
        url_encode(cfg.password.as_deref().unwrap_or("")),
        host,
        port,
        url_encode(cfg.database.trim()),
        mysql_ssl_query(cfg)
    )
}

pub fn postgres_url(cfg: &ConnectionConfig, host: &str, port: u16) -> String {
    format!(
        "postgres://{}:{}@{}:{}/{}?sslmode={}&connect_timeout=5",
        url_encode(username_for_cfg(cfg)),
        url_encode(cfg.password.as_deref().unwrap_or("")),
        host,
        port,
        url_encode(cfg.database.trim()),
        postgres_sslmode(cfg)
    )
}

pub fn redis_url(cfg: &ConnectionConfig, host: &str, port: u16) -> Result<String, String> {
    let database = match cfg.database.trim() {
        "" => 0,
        value => value.parse::<u32>().map_err(|_| "Redis 数据库编号必须是非负整数")?,
    };
    Ok(if cfg.username.as_ref().is_some_and(|u| !u.is_empty())
        && cfg.password.as_ref().is_some_and(|p| !p.is_empty())
    {
        format!(
            "redis://{}:{}@{}:{}/{database}",
            url_encode(cfg.username.as_ref().unwrap()),
            url_encode(cfg.password.as_ref().unwrap()),
            host,
            port
        )
    } else if cfg.password.as_ref().is_some_and(|p| !p.is_empty()) {
        format!(
            "redis://:{}@{}:{}/{database}",
            url_encode(cfg.password.as_ref().unwrap()),
            host,
            port
        )
    } else {
        format!("redis://{}:{}/{database}", host, port)
    })
}

fn mysql_ssl_query(cfg: &ConnectionConfig) -> &'static str {
    match cfg.effective_ssl_mode() {
        "disable" => "&ssl-mode=DISABLED",
        "prefer" => "&ssl-mode=PREFERRED",
        "require" => "&ssl-mode=REQUIRED",
        "verify-ca" => "&ssl-mode=VERIFY_CA",
        "verify-full" => "&ssl-mode=VERIFY_IDENTITY",
        _ => "&ssl-mode=DISABLED",
    }
}

fn postgres_sslmode(cfg: &ConnectionConfig) -> &'static str {
    match cfg.effective_ssl_mode() {
        "disable" => "disable",
        "prefer" => "prefer",
        "require" => "require",
        "verify-ca" => "verify-ca",
        "verify-full" => "verify-full",
        _ => "disable",
    }
}

fn username_for_cfg(cfg: &ConnectionConfig) -> &str {
    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            cfg.username.as_deref().filter(|u| !u.is_empty()).unwrap_or("root")
        }
        DbKind::Postgres => cfg
            .username
            .as_deref()
            .filter(|u| !u.is_empty())
            .unwrap_or("postgres"),
        DbKind::Mssql => cfg
            .username
            .as_deref()
            .filter(|u| !u.is_empty())
            .unwrap_or("sa"),
        DbKind::ClickHouse => cfg
            .username
            .as_deref()
            .filter(|u| !u.is_empty())
            .unwrap_or("default"),
        _ => cfg.username.as_deref().unwrap_or(""),
    }
}

fn url_encode(s: &str) -> String {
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

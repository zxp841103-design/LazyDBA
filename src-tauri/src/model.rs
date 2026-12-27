// M2: 连接配置数据模型 —— 与前端 src/types/connection.ts 契约对齐
// 该结构同时也是"导出/导入 JSON"的数据结构。
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 支持的数据库类型
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DbKind {
  MySql,
  MariaDb,
  TiDb,
  OceanBase,
  Postgres,
  Sqlite,
  Redis,
  Mssql,
  MongoDb,
  ClickHouse,
  DuckDb,
}

impl DbKind {
  #[allow(dead_code)]
  pub fn as_str(&self) -> &'static str {
    match self {
      DbKind::MySql => "mysql",
      DbKind::MariaDb => "mariadb",
      DbKind::TiDb => "tidb",
      DbKind::OceanBase => "oceanbase",
      DbKind::Postgres => "postgres",
      DbKind::Sqlite => "sqlite",
      DbKind::Redis => "redis",
      DbKind::Mssql => "mssql",
      DbKind::MongoDb => "mongodb",
      DbKind::ClickHouse => "clickhouse",
      DbKind::DuckDb => "duckdb",
    }
  }

  pub fn display_name(&self) -> &'static str {
    match self {
      DbKind::MySql => "MySQL",
      DbKind::MariaDb => "MariaDB",
      DbKind::TiDb => "TiDB",
      DbKind::OceanBase => "OceanBase",
      DbKind::Postgres => "PostgreSQL",
      DbKind::Sqlite => "SQLite",
      DbKind::Redis => "Redis",
      DbKind::Mssql => "SQL Server",
      DbKind::MongoDb => "MongoDB",
      DbKind::ClickHouse => "ClickHouse",
      DbKind::DuckDb => "DuckDB",
    }
  }

  /// 是否兼容 MySQL 协议（MySQL / MariaDB / TiDB / OceanBase）
  pub fn is_mysql_compatible(&self) -> bool {
    matches!(
      self,
      DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase
    )
  }

  /// 是否为本地文件型数据库（无需网络主机/端口与 SSH 隧道）
  pub fn is_local_file(&self) -> bool {
    matches!(self, DbKind::Sqlite | DbKind::DuckDb)
  }

  pub fn default_port(&self) -> Option<u16> {
    match self {
      DbKind::MySql | DbKind::MariaDb => Some(3306),
      DbKind::TiDb => Some(4000),
      DbKind::OceanBase => Some(2881),
      DbKind::Postgres => Some(5432),
      DbKind::Redis => Some(6379),
      DbKind::Mssql => Some(1433),
      DbKind::MongoDb => Some(27017),
      DbKind::ClickHouse => Some(8123),
      DbKind::Sqlite | DbKind::DuckDb => None,
    }
  }
}

/// SSH 认证方式
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SshAuth {
  Password,
  Key,
  Agent,
}

/// 可选 SSH 隧道配置
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SshConfig {
  pub enabled: bool,
  pub host: String,
  pub port: u16,
  pub user: String,
  pub auth: Option<SshAuth>,
  /// auth=password 时使用
  pub password: Option<String>,
  /// auth=key 时的私钥路径
  pub key_path: Option<String>,
}

/// 单个连接配置条目
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConnectionConfig {
  pub id: String,
  pub name: String,
  /// 分组名称（空串表示未分组）
  pub group: Option<String>,
  pub kind: DbKind,
  pub host: String,
  pub port: Option<u16>,
  /// 库名 / SQLite 则为本机文件路径
  pub database: String,
  pub username: Option<String>,
  /// 存库时加密；导出 JSON 时写入占位标记而非明文
  pub password: Option<String>,
  pub ssl: Option<bool>,
  /// 细粒度 SSL/TLS 校验模式：disable | prefer | require | verify-ca | verify-full
  /// 未设置时自动兼容旧版 `ssl` 布尔开关
  pub ssl_mode: Option<String>,
  /// 自定义 CA 根证书路径（PEM，用于 verify-ca / verify-full）
  pub ssl_ca_path: Option<String>,
  /// 客户端 mTLS 证书路径（PEM，可选）
  pub ssl_cert_path: Option<String>,
  /// 客户端 mTLS 私钥路径（PEM，可选）
  pub ssl_key_path: Option<String>,
  pub ssh: Option<SshConfig>,
  /// 环境标签：dev / test / prod
  pub env: Option<String>,
  /// 只读模式：禁止执行写 SQL 与表结构修改
  pub read_only: Option<bool>,
  pub created_at: String,
  pub updated_at: String,
}

impl Default for ConnectionConfig {
  fn default() -> Self {
    Self {
      id: String::new(),
      name: String::new(),
      group: None,
      kind: DbKind::MySql,
      host: String::new(),
      port: None,
      database: String::new(),
      username: None,
      password: None,
      ssl: Some(false),
      ssl_mode: None,
      ssl_ca_path: None,
      ssl_cert_path: None,
      ssl_key_path: None,
      ssh: None,
      env: None,
      read_only: Some(false),
      created_at: String::new(),
      updated_at: String::new(),
    }
  }
}

impl ConnectionConfig {
  /// 生成新连接：补全 id 与时间戳、默认端口
  pub fn with_defaults(mut self) -> Self {
    let now = chrono::Utc::now().to_rfc3339();
    if self.id.is_empty() {
      self.id = Uuid::new_v4().to_string();
    }
    if self.created_at.is_empty() {
      self.created_at = now.clone();
    }
    if self.updated_at.is_empty() {
      self.updated_at = now;
    }
    if self.port.is_none() {
      self.port = self.kind.default_port();
    }
    self
  }

  /// 统一解析生效的 SSL/TLS 模式（兼容旧版 `ssl: bool`）
  pub fn effective_ssl_mode(&self) -> &'static str {
    if let Some(mode) = self.ssl_mode.as_deref().map(str::trim) {
      match mode.to_ascii_lowercase().as_str() {
        "disable" | "disabled" => return "disable",
        "prefer" | "preferred" => return "prefer",
        "require" | "required" => return "require",
        "verify-ca" | "verify_ca" => return "verify-ca",
        "verify-full" | "verify_full" | "verify-identity" | "verify_identity" => {
          return "verify-full"
        }
        _ => {}
      }
    }
    if self.ssl == Some(true) {
      "require"
    } else {
      "disable"
    }
  }

  /// 导出前脱敏：密码以占位标记替代明文（安全导出）
  pub fn to_export_safe(&self) -> Self {
    let mut c = self.clone();
    if c.password.is_some() {
      c.password = Some("********".into());
    }
    if let Some(ssh) = c.ssh.as_mut() {
      if ssh.password.is_some() {
        ssh.password = Some("********".into());
      }
    }
    c
  }

  /// 导入时把占位密码还原为 None（避免误存占位符）
  pub fn from_import_sanitize(&mut self) {
    if self.password.as_deref() == Some("********") {
      self.password = None;
    }
    if let Some(ssh) = self.ssh.as_mut() {
      if ssh.password.as_deref() == Some("********") {
        ssh.password = None;
      }
    }
  }
}

/// 导出/导入 JSON 的文件结构（带 schema 版本，便于向后兼容）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConnectionExportFile {
  pub schema: u32,
  pub exported_at: String,
  pub connections: Vec<ConnectionConfig>,
}

impl Default for ConnectionExportFile {
  fn default() -> Self {
    Self {
      schema: 1,
      exported_at: chrono::Utc::now().to_rfc3339(),
      connections: Vec::new(),
    }
  }
}

/// 数据同步配置：源/目标连接 + 需要同步的表
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncConfig {
  pub id: String,
  pub name: String,
  /// 源连接 id
  pub source_id: String,
  /// 目标连接 id
  pub target_id: String,
  /// 同步页选择的目标数据库；为空时使用目标连接自身配置
  pub target_database: Option<String>,
  /// 需要同步的表（源表名）
  pub tables: Vec<String>,
  /// 同步范围：structure / data / structureAndData
  pub sync_mode: String,
  /// 数据同步前是否清空目标表已有数据
  pub truncate_target: bool,
  /// 数据同步：插入新增行（主键在目标表不存在），默认开
  #[serde(default = "default_true")]
  pub insert_new: bool,
  /// 数据同步：更新值不一致的存量行，默认开
  #[serde(default = "default_true")]
  pub update_changed: bool,
  /// 数据同步：删除目标表中源表没有的多余行（危险操作，默认关）
  #[serde(default)]
  pub delete_extra: bool,
  /// 结构同步：删除目标表中源表没有的多余列（危险操作，默认关）
  #[serde(default)]
  pub drop_extra_columns: bool,
  pub created_at: String,
  pub updated_at: String,
}

fn default_true() -> bool {
  true
}

impl Default for SyncConfig {
  fn default() -> Self {
    Self {
      id: String::new(),
      name: String::new(),
      source_id: String::new(),
      target_id: String::new(),
      target_database: None,
      tables: Vec::new(),
      sync_mode: "structureAndData".to_string(),
      truncate_target: false,
      insert_new: true,
      update_changed: true,
      delete_extra: false,
      drop_extra_columns: false,
      created_at: String::new(),
      updated_at: String::new(),
    }
  }
}

impl SyncConfig {
  /// 补全 id 与时间戳
  pub fn with_defaults(mut self) -> Self {
    let now = chrono::Utc::now().to_rfc3339();
    if self.id.is_empty() {
      self.id = Uuid::new_v4().to_string();
    }
    if self.created_at.is_empty() {
      self.created_at = now.clone();
    }
    if self.updated_at.is_empty() {
      self.updated_at = now;
    }
    self
  }
}

/// 数据同步自动定时任务（对标 Navicat 批处理定时任务）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncSchedule {
  pub id: String,
  /// 自动任务名称
  pub name: String,
  /// 关联的 SyncConfig id
  pub sync_config_id: String,
  /// 是否启用
  pub enabled: bool,
  /// 调度周期类型：once | interval | daily | weekly | monthly
  pub schedule_kind: String,
  /// 固定间隔分钟数（schedule_kind = interval）
  pub interval_minutes: Option<u32>,
  /// 本地执行时刻 "HH:MM"（daily / weekly / monthly）
  pub time_of_day: Option<String>,
  /// 每周执行日（1=周一 .. 7=周日，schedule_kind = weekly）
  pub weekdays: Vec<u8>,
  /// 每月执行日（1..=31，schedule_kind = monthly）
  pub day_of_month: Option<u8>,
  /// 单次执行时间（本地 "YYYY-MM-DDTHH:MM" 或 RFC3339，schedule_kind = once）
  pub run_at: Option<String>,
  /// 显式授权自动任务执行含结构变更 / 清空 / 删除等风险提示的同步计划
  pub allow_destructive: bool,
  /// 下次计划执行时间（RFC3339 UTC）
  pub next_run_at: Option<String>,
  /// 上次触发时间（RFC3339 UTC）
  pub last_run_at: Option<String>,
  /// 上次执行状态：running | ok | error | skipped
  pub last_status: Option<String>,
  /// 上次执行结果摘要或报错
  pub last_message: Option<String>,
  pub created_at: String,
  pub updated_at: String,
}

impl Default for SyncSchedule {
  fn default() -> Self {
    Self {
      id: String::new(),
      name: String::new(),
      sync_config_id: String::new(),
      enabled: true,
      schedule_kind: "daily".to_string(),
      interval_minutes: Some(60),
      time_of_day: Some("02:00".to_string()),
      weekdays: vec![1, 2, 3, 4, 5],
      day_of_month: Some(1),
      run_at: None,
      allow_destructive: false,
      next_run_at: None,
      last_run_at: None,
      last_status: None,
      last_message: None,
      created_at: String::new(),
      updated_at: String::new(),
    }
  }
}

impl SyncSchedule {
  pub fn with_defaults(mut self) -> Self {
    let now = chrono::Utc::now().to_rfc3339();
    if self.id.is_empty() {
      self.id = Uuid::new_v4().to_string();
    }
    if self.created_at.is_empty() {
      self.created_at = now.clone();
    }
    self.updated_at = now;
    self
  }
}

/// 持久化 SQL / 操作审计历史条目（支持分库记录与按动作过滤）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SqlHistoryEntry {
  pub id: String,
  pub conn_id: String,
  pub conn_name: String,
  pub db_kind: String,
  pub database: String,
  /// 操作类型：query | write | ddl | sync | import | export | maintenance
  pub action: String,
  pub sql: String,
  pub ok: bool,
  pub duration_ms: u64,
  pub row_count: usize,
  pub error: Option<String>,
  pub executed_at: String,
}

impl Default for SqlHistoryEntry {
  fn default() -> Self {
    Self {
      id: String::new(),
      conn_id: String::new(),
      conn_name: String::new(),
      db_kind: String::new(),
      database: String::new(),
      action: String::new(),
      sql: String::new(),
      ok: true,
      duration_ms: 0,
      row_count: 0,
      error: None,
      executed_at: String::new(),
    }
  }
}

/// 分库审计日志目录统计（按连接 + 数据库分桶）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogBucket {
  pub conn_id: String,
  pub conn_name: String,
  pub db_kind: String,
  pub database: String,
  pub count: usize,
  pub last_executed_at: String,
  pub file_path: String,
}

impl SqlHistoryEntry {
  pub fn with_defaults(mut self) -> Self {
    if self.id.is_empty() {
      self.id = Uuid::new_v4().to_string();
    }
    if self.executed_at.is_empty() {
      self.executed_at = chrono::Utc::now().to_rfc3339();
    }
    self
  }
}

/// 保存的 SQL 查询（对标 Navicat 的「查询」收藏）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SavedQuery {
  pub id: String,
  pub name: String,
  /// 绑定的连接 id（为空表示全局通用片段）
  pub conn_id: String,
  pub database: String,
  pub sql: String,
  pub created_at: String,
  pub updated_at: String,
}

impl Default for SavedQuery {
  fn default() -> Self {
    Self {
      id: String::new(),
      name: String::new(),
      conn_id: String::new(),
      database: String::new(),
      sql: String::new(),
      created_at: String::new(),
      updated_at: String::new(),
    }
  }
}

impl SavedQuery {
  pub fn with_defaults(mut self) -> Self {
    let now = chrono::Utc::now().to_rfc3339();
    if self.id.is_empty() {
      self.id = Uuid::new_v4().to_string();
    }
    if self.created_at.is_empty() {
      self.created_at = now.clone();
    }
    self.updated_at = now;
    self
  }
}

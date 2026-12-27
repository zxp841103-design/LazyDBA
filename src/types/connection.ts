// 统一数据源连接模型 —— 这是"导出 JSON"的数据结构，也是前后端共享的契约类型。
// M2 时将据此开发连接管理器与持久化。

/** 支持的数据库类型 */
export type DbKind =
  | "mysql"
  | "mariadb"
  | "tidb"
  | "oceanbase"
  | "postgres"
  | "sqlite"
  | "redis"
  | "mssql"
  | "mongodb"
  | "clickhouse"
  | "duckdb";

/** SSL / TLS 校验模式 */
export type SslMode = "disable" | "prefer" | "require" | "verify-ca" | "verify-full";

export const ALL_DB_KINDS: DbKind[] = [
  "mysql",
  "mariadb",
  "tidb",
  "oceanbase",
  "postgres",
  "sqlite",
  "redis",
  "mssql",
  "mongodb",
  "clickhouse",
  "duckdb",
];

export const DB_KIND_META: Record<
  DbKind,
  { label: string; short: string; defaultPort?: number; defaultUsername?: string }
> = {
  mysql: { label: "MySQL", short: "MySQL", defaultPort: 3306, defaultUsername: "root" },
  mariadb: { label: "MariaDB", short: "MariaDB", defaultPort: 3306, defaultUsername: "root" },
  tidb: { label: "TiDB", short: "TiDB", defaultPort: 4000, defaultUsername: "root" },
  oceanbase: { label: "OceanBase", short: "OB", defaultPort: 2881, defaultUsername: "root" },
  postgres: { label: "PostgreSQL", short: "PG", defaultPort: 5432, defaultUsername: "postgres" },
  sqlite: { label: "SQLite", short: "SQLite" },
  redis: { label: "Redis", short: "Redis", defaultPort: 6379, defaultUsername: "default" },
  mssql: { label: "SQL Server", short: "MSSQL", defaultPort: 1433, defaultUsername: "sa" },
  mongodb: { label: "MongoDB", short: "Mongo", defaultPort: 27017, defaultUsername: "admin" },
  clickhouse: { label: "ClickHouse", short: "CH", defaultPort: 8123, defaultUsername: "default" },
  duckdb: { label: "DuckDB", short: "DuckDB" },
};

export function isMysqlCompatible(kind: DbKind): boolean {
  return kind === "mysql" || kind === "mariadb" || kind === "tidb" || kind === "oceanbase";
}

export function isLocalFileDb(kind: DbKind): boolean {
  return kind === "sqlite" || kind === "duckdb";
}

export function hasMultipleDatabases(kind: DbKind): boolean {
  return (
    isMysqlCompatible(kind) ||
    kind === "postgres" ||
    kind === "mssql" ||
    kind === "mongodb" ||
    kind === "clickhouse"
  );
}

export function supportsRelationalEdit(kind: DbKind): boolean {
  return isMysqlCompatible(kind) || kind === "postgres" || kind === "sqlite";
}

export function effectiveSslMode(cfg: Pick<ConnectionConfig, "ssl" | "sslMode">): SslMode {
  if (cfg.sslMode) return cfg.sslMode;
  return cfg.ssl ? "require" : "disable";
}

/** 环境标签 */
export type EnvTag = "dev" | "test" | "prod";

/** SSH 认证方式 */
export type SshAuth = "password" | "key" | "agent";

/** 可选 SSH 隧道配置 */
export interface SshConfig {
  enabled: boolean;
  host: string;
  port: number;
  user: string;
  auth: SshAuth;
  /** auth=password 时使用 */
  password?: string;
  /** auth=key 时的私钥路径 */
  keyPath?: string;
}

/** 单个连接配置条目 */
export interface ConnectionConfig {
  id: string;
  /** 展示名称 */
  name: string;
  /** 分组名称（空串或 undefined 表示未分组） */
  group?: string;
  kind: DbKind;
  host: string;
  port?: number;
  /** 库名 / SQLite 则为本机文件路径 */
  database: string;
  username?: string;
  /** 存库时加密；导出 JSON / 传输给前端时写入占位标记而非明文 */
  password?: string;
  ssl?: boolean;
  /** 细粒度 SSL/TLS 校验模式 */
  sslMode?: SslMode;
  /** 自定义 CA 根证书路径（PEM） */
  sslCaPath?: string;
  /** 客户端 mTLS 证书路径（PEM） */
  sslCertPath?: string;
  /** 客户端 mTLS 私钥路径（PEM） */
  sslKeyPath?: string;
  ssh?: SshConfig;
  /** 环境标签：dev / test / prod */
  env?: EnvTag;
  /** 只读模式：禁止执行写 SQL 与表结构修改 */
  readOnly?: boolean;
  createdAt: string;
  updatedAt: string;
}

/** 导出/导入 JSON 的文件结构（带 schema 版本，便于向后兼容） */
export interface ConnectionExportFile {
  schema: 1;
  exportedAt: string;
  connections: ConnectionConfig[];
}

/** 依 kind 返回默认端口 */
export function defaultPort(kind: DbKind): number | undefined {
  return DB_KIND_META[kind]?.defaultPort;
}

export function defaultUsername(kind: DbKind): string | undefined {
  return DB_KIND_META[kind]?.defaultUsername;
}

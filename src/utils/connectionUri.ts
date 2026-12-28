// 数据库连接 URI 一键解析器（支持 MySQL / MariaDB / TiDB / OceanBase / PostgreSQL / SQLite / Redis / MSSQL / MongoDB / ClickHouse / DuckDB）
import type { ConnectionConfig, DbKind, SslMode } from "../types/connection.ts";
import { defaultPort } from "../types/connection.ts";

export interface ParsedConnectionUri {
  kind: DbKind;
  name: string;
  host: string;
  port?: number;
  database: string;
  username?: string;
  password?: string;
  ssl: boolean;
  sslMode: SslMode;
  sslCaPath?: string;
  sslCertPath?: string;
  sslKeyPath?: string;
}

function normalizeSslMode(raw?: string | null): SslMode | undefined {
  if (!raw) return undefined;
  switch (raw.trim().toLowerCase()) {
    case "disable":
    case "disabled":
    case "false":
    case "0":
    case "off":
      return "disable";
    case "prefer":
    case "preferred":
      return "prefer";
    case "require":
    case "required":
    case "true":
    case "1":
    case "on":
      return "require";
    case "verify-ca":
    case "verify_ca":
      return "verify-ca";
    case "verify-full":
    case "verify_full":
    case "verify-identity":
    case "verify_identity":
      return "verify-full";
    default:
      return undefined;
  }
}

function decodeComponent(raw: string): string {
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

/**
 * 解析数据库连接字符串（URI），返回可直接合并到 ConnectionConfig 表单的字段。
 * 解析失败时抛出可读错误信息。
 */
export function parseConnectionUri(
  input: string,
  locale: "zh" | "en" = "zh",
): ParsedConnectionUri {
  const en = locale === "en";
  const trimmed = input.trim();
  if (!trimmed) {
    throw new Error(en ? "Connection URI cannot be empty" : "连接字符串不能为空");
  }

  // SQLite / DuckDB 本地文件快速识别
  const lower = trimmed.toLowerCase();
  if (lower.startsWith("sqlite://") || lower.startsWith("sqlite3://")) {
    const rawPath = trimmed.replace(/^sqlite3?:\/\//i, "").split("?")[0];
    const dbPath = decodeComponent(rawPath);
    const base = dbPath.split(/[\\/]/).filter(Boolean).pop() || "sqlite";
    return {
      kind: "sqlite",
      name: base,
      host: "",
      port: undefined,
      database: dbPath,
      ssl: false,
      sslMode: "disable",
    };
  }
  if (lower.startsWith("duckdb://")) {
    const rawPath = trimmed.replace(/^duckdb:\/\//i, "").split("?")[0];
    const dbPath = decodeComponent(rawPath);
    const base = dbPath.split(/[\\/]/).filter(Boolean).pop() || "duckdb";
    return {
      kind: "duckdb",
      name: base,
      host: "",
      port: undefined,
      database: dbPath,
      ssl: false,
      sslMode: "disable",
    };
  }

  const schemeMatch = /^([a-zA-Z][a-zA-Z0-9+.-]*):\/\//.exec(trimmed);
  if (!schemeMatch) {
    throw new Error(
      en
        ? "Unrecognized connection URI scheme (e.g. postgres://user:pass@host:5432/db or mysql://...)"
        : "未识别的连接 URI 协议头（示例：postgres://user:pass@host:5432/db 或 mysql://...）",
    );
  }

  const scheme = schemeMatch[1].toLowerCase();
  let kind: DbKind;
  let defaultSslMode: SslMode = "disable";
  switch (scheme) {
    case "mysql":
    case "mysql2":
      kind = "mysql";
      break;
    case "mariadb":
      kind = "mariadb";
      break;
    case "tidb":
      kind = "tidb";
      break;
    case "oceanbase":
      kind = "oceanbase";
      break;
    case "postgres":
    case "postgresql":
      kind = "postgres";
      break;
    case "redis":
      kind = "redis";
      break;
    case "rediss":
      kind = "redis";
      defaultSslMode = "require";
      break;
    case "mongodb":
    case "mongodb+srv":
      kind = "mongodb";
      if (scheme === "mongodb+srv") defaultSslMode = "require";
      break;
    case "mssql":
    case "sqlserver":
      kind = "mssql";
      break;
    case "clickhouse":
      kind = "clickhouse";
      break;
    case "clickhouses":
    case "https":
      kind = "clickhouse";
      defaultSslMode = "require";
      break;
    default:
      throw new Error(en ? `Unsupported URI scheme: ${scheme}://` : `不支持的协议类型：${scheme}://`);
  }

  // 使用标准 URL 解析（先将自定义协议临时替换为 http:// 保证 hostname/port/pathname 解析一致）
  const normalizedUrl = "http://" + trimmed.slice(schemeMatch[0].length);
  let parsed: URL;
  try {
    parsed = new URL(normalizedUrl);
  } catch {
    throw new Error(
      en
        ? "Invalid connection URI format; check hostname, port, or URL-encoded special characters"
        : "连接 URI 格式不正确，请检查主机名、端口或特殊字符编码",
    );
  }

  const host = decodeComponent(parsed.hostname);
  if (!host) {
    throw new Error(en ? "Missing hostname in connection URI" : "连接 URI 中缺少主机名（host）");
  }

  const port = parsed.port ? Number(parsed.port) : defaultPort(kind);
  if (port !== undefined && (!Number.isInteger(port) || port <= 0 || port > 65535)) {
    throw new Error(
      en ? `Invalid port in connection URI: ${parsed.port}` : `连接 URI 中的端口无效：${parsed.port}`,
    );
  }

  const username = parsed.username ? decodeComponent(parsed.username) : undefined;
  const password = parsed.password ? decodeComponent(parsed.password) : undefined;
  const rawDb = parsed.pathname.replace(/^\/+/, "");
  const database = rawDb ? decodeComponent(rawDb) : kind === "redis" ? "0" : "";

  // 解析常见 TLS/SSL 查询参数（大小写不敏感）
  const params = new Map<string, string>();
  parsed.searchParams.forEach((v, k) => {
    params.set(k.toLowerCase(), v);
  });

  const sslModeFromParam =
    normalizeSslMode(params.get("sslmode")) ??
    normalizeSslMode(params.get("ssl-mode")) ??
    normalizeSslMode(params.get("ssl_mode")) ??
    normalizeSslMode(params.get("ssl")) ??
    normalizeSslMode(params.get("tls")) ??
    normalizeSslMode(params.get("encrypt"));

  const sslMode: SslMode = sslModeFromParam ?? defaultSslMode;
  const sslCaPath =
    params.get("sslrootcert") ?? params.get("sslca") ?? params.get("ssl-ca") ?? params.get("tlscafile") ?? undefined;
  const sslCertPath =
    params.get("sslcert") ?? params.get("ssl-cert") ?? params.get("tlscertificatekeyfile") ?? undefined;
  const sslKeyPath = params.get("sslkey") ?? params.get("ssl-key") ?? undefined;

  const derivedName = database && database !== "0" ? `${host}/${database}` : host;

  return {
    kind,
    name: derivedName,
    host,
    port,
    database,
    username,
    password,
    ssl: sslMode !== "disable",
    sslMode,
    sslCaPath: sslCaPath?.trim() || undefined,
    sslCertPath: sslCertPath?.trim() || undefined,
    sslKeyPath: sslKeyPath?.trim() || undefined,
  };
}

/** 将解析结果合并到现有表单状态，保留已有 id / 分组 / SSH 配置 */
export function applyParsedUriToForm(
  form: ConnectionConfig,
  parsed: ParsedConnectionUri,
): ConnectionConfig {
  return {
    ...form,
    kind: parsed.kind,
    name: form.name.trim() ? form.name : parsed.name,
    host: parsed.host,
    port: parsed.port,
    database: parsed.database,
    username: parsed.username ?? form.username,
    password: parsed.password !== undefined ? parsed.password : form.password,
    ssl: parsed.ssl,
    sslMode: parsed.sslMode,
    sslCaPath: parsed.sslCaPath ?? form.sslCaPath,
    sslCertPath: parsed.sslCertPath ?? form.sslCertPath,
    sslKeyPath: parsed.sslKeyPath ?? form.sslKeyPath,
  };
}

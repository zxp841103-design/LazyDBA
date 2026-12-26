import type { DbKind, EnvTag } from "../types/connection";
import type { TableInfo } from "../services/backend";
import type { SyncMode } from "../types/sync";
import type { Locale } from "../i18n";

export interface ConnDiagState {
  targetName: string;
  stage: string;
  category: string;
  summary: string;
  suggestions: string[];
  rawError?: string;
  viaSsh?: boolean;
}

/** 清洗后端错误信息：去掉 [stage] 前缀，便于用户直接阅读 */
export function cleanErr(e: unknown): string {
  const s = String(e);
  return s
    .replace(
      /^\[(net|ssh_net|ssh_protocol|auth|ssh_auth|tunnel|ssh_tunnel|database|db_net|db_tls|db_auth|db_permission|db_not_found)\]\s*/,
      "",
    )
    .trim();
}

export function diagStageBadge(
  stage: string,
  locale: Locale = "zh",
): { label: string; tone: "net" | "ssh" | "auth" | "perm" | "other" } {
  const en = locale === "en";
  switch (stage) {
    case "ssh_net":
    case "net":
      return { label: en ? "SSH Unreachable" : "SSH 网络不通", tone: "ssh" };
    case "ssh_protocol":
      return { label: en ? "SSH Handshake Failed" : "SSH 协议失败", tone: "ssh" };
    case "ssh_auth":
    case "auth":
      return { label: en ? "SSH Auth Failed" : "SSH 认证失败", tone: "ssh" };
    case "ssh_tunnel":
    case "tunnel":
      return { label: en ? "SSH Tunnel Failed" : "SSH 隧道失败", tone: "ssh" };
    case "db_net":
      return { label: en ? "Network Unreachable" : "网络不通", tone: "net" };
    case "db_auth":
      return { label: en ? "Auth Failed" : "用户名/密码错误", tone: "auth" };
    case "db_permission":
      return { label: en ? "Permission Denied" : "无访问权限", tone: "perm" };
    case "db_tls":
      return { label: en ? "SSL/TLS Failed" : "SSL/TLS 失败", tone: "perm" };
    case "db_not_found":
      return { label: en ? "DB / File Not Found" : "库/文件不存在", tone: "other" };
    default:
      return { label: en ? "Connection Failed" : "连接失败", tone: "other" };
  }
}

/** 检测高危 SQL（逐条语句检查），返回风险提示文案；无风险返回 null */
export function detectHighRiskSql(
  sql: string,
  kind: DbKind,
  env?: EnvTag,
  locale: Locale = "zh",
): string | null {
  const en = locale === "en";
  const stripped = sql
    .replace(/--[^\n]*/g, " ")
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .trim();
  if (!stripped) return null;

  if (kind === "redis") {
    const cmd = stripped.toUpperCase().split(/\s+/)[0] ?? "";
    if (["FLUSHDB", "FLUSHALL", "SHUTDOWN", "CONFIG"].includes(cmd)) {
      return en
        ? `High-risk Redis command detected: "${cmd}"`
        : `即将执行高危 Redis 命令「${cmd}」`;
    }
    if (env === "prod" && ["DEL", "UNLINK", "SET", "HSET", "HDEL", "EXPIRE", "RENAME"].includes(cmd)) {
      return en
        ? `Production environment (PROD): about to run write command "${cmd}"`
        : `当前为生产环境（PROD），即将执行写命令「${cmd}」`;
    }
    return null;
  }

  if (kind === "mongodb") {
    if (/\b(drop|dropDatabase|delete|remove|findAndModify|update|insert|bulkWrite)\b/i.test(stripped)) {
      if (/\b(drop|dropDatabase)\b/i.test(stripped)) {
        return en
          ? "MongoDB drop collection/database command detected; data will be permanently deleted"
          : "检测到 MongoDB 删除集合/数据库命令，将永久删除数据";
      }
      if (env === "prod") {
        return en
          ? "Production environment (PROD): about to execute a MongoDB write command"
          : "当前为生产环境（PROD），即将执行 MongoDB 写命令";
      }
    }
    return null;
  }

  const statements = stripped
    .split(";")
    .map((s) => s.trim())
    .filter(Boolean);

  for (const stmt of statements) {
    if (/\bDROP\s+(TABLE|DATABASE|SCHEMA|INDEX)\b/i.test(stmt)) {
      return en
        ? "DROP statement detected; database objects will be permanently deleted"
        : "检测到 DROP 语句，将永久删除数据库对象";
    }
    if (/\bTRUNCATE\s+(TABLE\s+)?\S+/i.test(stmt)) {
      return en
        ? "TRUNCATE statement detected; all rows in the table will be removed"
        : "检测到 TRUNCATE 语句，将清空整张表数据";
    }
    if (/^DELETE\s+FROM\b/i.test(stmt) && !/\bWHERE\b/i.test(stmt)) {
      return en
        ? "DELETE without WHERE clause detected; all rows will be deleted"
        : "检测到无 WHERE 条件的 DELETE 语句，将删除全表数据";
    }
    if (/^UPDATE\s+\S+/i.test(stmt) && !/\bWHERE\b/i.test(stmt)) {
      return en
        ? "UPDATE without WHERE clause detected; all rows will be modified"
        : "检测到无 WHERE 条件的 UPDATE 语句，将修改全表数据";
    }
    if (env === "prod") {
      const isReadOnlyStmt =
        /^(SELECT|SHOW|DESCRIBE|DESC|PRAGMA)\b/i.test(stmt) ||
        (/^EXPLAIN\b/i.test(stmt) && !/\bANALYZE\b/i.test(stmt)) ||
        (/^WITH\b/i.test(stmt) && !/\b(INSERT|UPDATE|DELETE|DROP|ALTER|TRUNCATE|CREATE)\b/i.test(stmt));
      if (!isReadOnlyStmt) {
        return en
          ? "Production environment (PROD): about to execute a non-read-only SQL statement"
          : "当前为生产环境（PROD），即将执行非只读 SQL 语句";
      }
    }
  }
  return null;
}

export function envBadgeLabel(env?: EnvTag): string {
  if (env === "prod") return "PROD";
  if (env === "test") return "TEST";
  if (env === "dev") return "DEV";
  return "";
}

export function isSyncTable(t: TableInfo): boolean {
  const type = t.tableType.toLowerCase();
  return type === "table" || type === "base table" || type === "view";
}

export function syncModeLabel(mode?: SyncMode, locale: Locale = "zh"): string {
  const en = locale === "en";
  switch (mode ?? "structureAndData") {
    case "structure":
      return en ? "Structure Only" : "结构同步";
    case "data":
      return en ? "Data Only" : "数据同步";
    default:
      return en ? "Structure + Data" : "结构+数据";
  }
}

export function tableBaseName(name: string): string {
  const idx = name.indexOf(".");
  return idx >= 0 ? name.slice(idx + 1) : name;
}

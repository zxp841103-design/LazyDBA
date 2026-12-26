// SQL 格式化、标识符引用与结果集导出工具（零外部依赖，保护字符串与注释）
import type { DbKind } from "../types/connection";

function isMysqlCompat(kind: DbKind): boolean {
  return kind === "mysql" || kind === "mariadb" || kind === "tidb" || kind === "oceanbase";
}

export function quoteIdent(kind: DbKind, name: string): string {
  if (isMysqlCompat(kind) || kind === "clickhouse") return `\`${name.replace(/`/g, "``")}\``;
  if (kind === "mssql") return `[${name.replace(/\]/g, "]]")}]`;
  return `"${name.replace(/"/g, '""')}"`;
}

export function sqlLiteral(val: unknown, kind?: DbKind): string {
  if (val === null || val === undefined) return "NULL";
  if (typeof val === "number") return Number.isFinite(val) ? String(val) : "NULL";
  if (typeof val === "boolean") return val ? "TRUE" : "FALSE";
  const s = typeof val === "object" ? JSON.stringify(val) : String(val);
  if (kind && isMysqlCompat(kind) && /[\\\0]/.test(s)) {
    const encoded = Array.from(new TextEncoder().encode(s), (byte) => byte.toString(16).padStart(2, "0")).join("");
    return `CONVERT(X'${encoded}' USING utf8mb4)`;
  }
  return `'${s.replace(/'/g, "''")}'`;
}

const MAJOR_CLAUSES = [
  "LEFT OUTER JOIN",
  "RIGHT OUTER JOIN",
  "FULL OUTER JOIN",
  "LEFT JOIN",
  "RIGHT JOIN",
  "INNER JOIN",
  "CROSS JOIN",
  "FULL JOIN",
  "ORDER BY",
  "GROUP BY",
  "UNION ALL",
  "INSERT INTO",
  "DELETE FROM",
  "CREATE TABLE",
  "ALTER TABLE",
  "DROP TABLE",
  "ON DUPLICATE KEY UPDATE",
  "ON CONFLICT",
  "SELECT",
  "FROM",
  "WHERE",
  "HAVING",
  "LIMIT",
  "OFFSET",
  "VALUES",
  "UPDATE",
  "SET",
  "JOIN",
  "UNION",
  "RETURNING",
];

const SUB_CLAUSES = ["AND", "OR"];

const UPPER_KEYWORDS = new Set([
  "SELECT", "DISTINCT", "FROM", "WHERE", "AND", "OR", "NOT", "IN", "IS", "NULL",
  "LIKE", "ILIKE", "BETWEEN", "EXISTS", "CASE", "WHEN", "THEN", "ELSE", "END",
  "AS", "ON", "JOIN", "LEFT", "RIGHT", "INNER", "OUTER", "FULL", "CROSS",
  "GROUP", "BY", "ORDER", "ASC", "DESC", "HAVING", "LIMIT", "OFFSET",
  "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE", "TABLE",
  "ALTER", "DROP", "INDEX", "UNIQUE", "PRIMARY", "KEY", "FOREIGN", "REFERENCES",
  "DEFAULT", "AUTO_INCREMENT", "AUTOINCREMENT", "UNION", "ALL", "WITH",
  "EXPLAIN", "ANALYZE", "RETURNING", "CONFLICT", "DO", "NOTHING", "TRUE", "FALSE",
  "COUNT", "SUM", "AVG", "MIN", "MAX", "COALESCE", "CAST", "TRUNCATE",
]);

/** 轻量 SQL 美化格式化器：保护引号、反引号与注释，规范关键字大小写与子句换行 */
export function formatSql(sql: string): string {
  const src = sql.trim();
  if (!src) return sql;

  // 1. 提取字面量与注释为占位符，避免破坏内容
  const tokens: string[] = [];
  const placeholder = (i: number) => `__SQL_TOK_${i}__`;
  let masked = "";
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    const next = src[i + 1];
    // 行注释
    if (ch === "-" && next === "-") {
      const end = src.indexOf("\n", i);
      const slice = end === -1 ? src.slice(i) : src.slice(i, end);
      tokens.push(slice);
      masked += ` ${placeholder(tokens.length - 1)}\n`;
      i = end === -1 ? src.length : end + 1;
      continue;
    }
    // 块注释
    if (ch === "/" && next === "*") {
      const end = src.indexOf("*/", i + 2);
      const slice = end === -1 ? src.slice(i) : src.slice(i, end + 2);
      tokens.push(slice);
      masked += ` ${placeholder(tokens.length - 1)} `;
      i = end === -1 ? src.length : end + 2;
      continue;
    }
    // 单引号 / 双引号 / 反引号
    if (ch === "'" || ch === '"' || ch === "`") {
      let j = i + 1;
      while (j < src.length) {
        if (src[j] === "\\" && ch === "'") {
          j += 2;
          continue;
        }
        if (src[j] === ch) {
          if (src[j + 1] === ch) {
            j += 2;
            continue;
          }
          j++;
          break;
        }
        j++;
      }
      tokens.push(src.slice(i, j));
      masked += placeholder(tokens.length - 1);
      i = j;
      continue;
    }
    masked += ch;
    i++;
  }

  // 2. 折叠多余空白并大写常见 SQL 关键字
  let out = masked
    .replace(/\r\n/g, "\n")
    .replace(/[ \t]+/g, " ")
    .replace(/\n\s+/g, "\n")
    .replace(/\b([a-zA-Z_]+)\b/g, (m) => (UPPER_KEYWORDS.has(m.toUpperCase()) ? m.toUpperCase() : m));

  // 3. 在主子句前换行（按长词优先匹配）
  for (const clause of MAJOR_CLAUSES) {
    const re = new RegExp(`(?<!^|\\n)\\s+\\b(${clause.replace(/ /g, "\\s+")})\\b`, "g");
    out = out.replace(re, `\n$1`);
  }
  for (const sub of SUB_CLAUSES) {
    const re = new RegExp(`(?<!^|\\n)\\s+\\b(${sub})\\b`, "g");
    out = out.replace(re, `\n  $1`);
  }

  // 分号后空行分隔多语句
  out = out.replace(/;\s*(?=\S)/g, ";\n\n");

  // 清理多余空行与行尾空格
  out = out
    .split("\n")
    .map((line) => line.trimEnd())
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();

  // 4. 还原字面量与注释
  out = out.replace(/__SQL_TOK_(\d+)__/g, (_, idx) => tokens[Number(idx)] ?? "");
  return out;
}

/** 将行集合转换为 CSV 文本（RFC-4180） */
export function rowsToCsvText(columns: string[], rows: Record<string, unknown>[]): string {
  const esc = (v: unknown): string => {
    if (v === null || v === undefined) return "";
    const s = typeof v === "object" ? JSON.stringify(v) : String(v);
    return /[",\n\r]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
  };
  const header = columns.map(esc).join(",");
  const body = rows.map((r) => columns.map((c) => esc(r[c])).join(","));
  return [header, ...body].join("\n");
}

/** 将行集合转换为 INSERT SQL 语句 */
export function rowsToInsertSql(
  kind: DbKind,
  tableName: string,
  columns: string[],
  rows: Record<string, unknown>[],
): string {
  const tbl = quoteIdent(kind, tableName || "table_name");
  const cols = columns.map((c) => quoteIdent(kind, c)).join(", ");
  return rows
    .map((r) => {
      const vals = columns.map((c) => sqlLiteral(r[c], kind)).join(", ");
      return `INSERT INTO ${tbl} (${cols}) VALUES (${vals});`;
    })
    .join("\n");
}

/** 构造 EXPLAIN 语句 */
export function buildExplainSql(kind: DbKind, sql: string): string {
  const trimmed = sql.trim().replace(/;+\s*$/, "");
  if (/^EXPLAIN\b/i.test(trimmed)) return trimmed;
  if (kind === "sqlite") return `EXPLAIN QUERY PLAN ${trimmed}`;
  return `EXPLAIN ${trimmed}`;
}

/** 尝试将值解析为美化 JSON 字符串（失败返回 null） */
export function tryFormatJson(val: unknown): string | null {
  if (val === null || val === undefined) return null;
  if (typeof val === "object") {
    try {
      return JSON.stringify(val, null, 2);
    } catch {
      return null;
    }
  }
  if (typeof val === "string") {
    const t = val.trim();
    if ((t.startsWith("{") && t.endsWith("}")) || (t.startsWith("[") && t.endsWith("]"))) {
      try {
        return JSON.stringify(JSON.parse(t), null, 2);
      } catch {
        return null;
      }
    }
  }
  return null;
}

/** 通过浏览器下载或 Tauri 保存对话框导出文本文件 */
export async function saveTextFile(
  defaultName: string,
  filterName: string,
  extensions: string[],
  content: string,
): Promise<string | null> {
  const isTauri = typeof (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ !== "undefined";
  if (isTauri) {
    const { save } = await import("@tauri-apps/plugin-dialog");
    const { writeTextFile } = await import("@tauri-apps/plugin-fs");
    const path = await save({
      defaultPath: defaultName,
      filters: [{ name: filterName, extensions }],
    });
    if (!path) return null;
    await writeTextFile(path, content);
    return path;
  }
  const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = defaultName;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
  return defaultName;
}

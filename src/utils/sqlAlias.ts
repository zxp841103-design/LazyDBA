// SQL 表别名提取工具：解析 FROM / JOIN / UPDATE / INTO 中的表名与别名，支撑 CodeMirror 6 `alias.col` 智能补全

const SQL_CLAUSE_KEYWORDS = new Set([
  "ON", "WHERE", "GROUP", "ORDER", "HAVING", "LIMIT", "OFFSET", "UNION", "EXCEPT", "INTERSECT",
  "SET", "VALUES", "INNER", "LEFT", "RIGHT", "FULL", "OUTER", "CROSS", "NATURAL", "JOIN",
  "USING", "INTO", "AS", "FROM", "SELECT", "RETURNING", "FOR", "WINDOW", "QUALIFY",
]);

function stripIdentQuotes(raw: string): string {
  const s = raw.trim();
  if (
    (s.startsWith('"') && s.endsWith('"')) ||
    (s.startsWith("`") && s.endsWith("`")) ||
    (s.startsWith("[") && s.endsWith("]"))
  ) {
    return s.slice(1, -1);
  }
  return s;
}

/**
 * 从 SQL 文本中提取 `别名(小写) -> 实际表名(去引号、保留裸表名)` 映射。
 * 示例：`SELECT u.id FROM public.users u JOIN orders AS o ON u.id = o.user_id`
 * 返回：`{ u: "users", users: "users", o: "orders", orders: "orders" }`
 */
export function extractSqlTableAliases(sql: string): Record<string, string> {
  const aliases: Record<string, string> = {};
  // 屏蔽字符串字面量和注释，避免误识别
  const cleaned = sql
    .replace(/--[^\n]*/g, " ")
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .replace(/'(?:''|\\.|[^'\\])*'/g, "''");

  const re =
    /\b(?:FROM|JOIN|UPDATE|INTO)\s+((?:[`"\[]?[\w$-]+[`"\]]?\.)?[`"\[]?[\w$-]+[`"\]]?)(?:\s+(?:AS\s+)?([`"\[]?[A-Za-z_][\w$]*[`"\]]?))?/gi;

  let match: RegExpExecArray | null;
  while ((match = re.exec(cleaned)) !== null) {
    const rawTable = match[1];
    const parts = rawTable.split(".");
    const baseTable = stripIdentQuotes(parts[parts.length - 1]);
    if (!baseTable) continue;

    aliases[baseTable.toLowerCase()] = baseTable;

    const rawAlias = match[2];
    if (rawAlias) {
      const alias = stripIdentQuotes(rawAlias);
      if (alias && !SQL_CLAUSE_KEYWORDS.has(alias.toUpperCase())) {
        aliases[alias.toLowerCase()] = baseTable;
      }
    }
  }
  return aliases;
}

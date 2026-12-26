// SQL 语法检查：仅做语法解析（sqlparser，Apache-2.0），不连接数据库。
// 前端防抖后调用，用于在编辑器下方提示语法错误。
use serde::Serialize;
use sqlparser::dialect::{
  ClickHouseDialect, Dialect, DuckDbDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect,
  SQLiteDialect,
};
use sqlparser::parser::Parser;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlSyntaxIssue {
  /// 解析器原始错误信息
  pub message: String,
  /// 错误行号（1 起，解析器提供时）
  pub line: Option<usize>,
  /// 错误列号（1 起，解析器提供时）
  pub column: Option<usize>,
}

/// 按连接方言解析 SQL；语法正确（或空语句）返回空列表
#[tauri::command]
pub fn sql_check(kind: String, sql: String) -> Vec<SqlSyntaxIssue> {
  let dialect: Box<dyn Dialect> = match kind.as_str() {
    "mysql" | "mariadb" | "tidb" | "oceanbase" => Box::new(MySqlDialect {}),
    "postgres" => Box::new(PostgreSqlDialect {}),
    "sqlite" => Box::new(SQLiteDialect {}),
    "mssql" => Box::new(MsSqlDialect {}),
    "clickhouse" => Box::new(ClickHouseDialect {}),
    "duckdb" => Box::new(DuckDbDialect {}),
    // Redis / MongoDB 等非 SQL 语法，不检查
    _ => return vec![],
  };
  let sql = sql.trim();
  if sql.is_empty() {
    return vec![];
  }
  match Parser::parse_sql(dialect.as_ref(), sql) {
    Ok(_) => vec![],
    Err(e) => {
      let message = e.to_string();
      let (line, column) = parse_location(&message);
      vec![SqlSyntaxIssue { message, line, column }]
    }
  }
}

/// 从错误信息中提取 "Line: x, Column: y" 位置（跨 sqlparser 版本稳定）
fn parse_location(msg: &str) -> (Option<usize>, Option<usize>) {
  let num_after = |key: &str| {
    msg.split(key)
      .nth(1)
      .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
      .and_then(|s| s.parse::<usize>().ok())
  };
  (num_after("Line: "), num_after("Column: "))
}

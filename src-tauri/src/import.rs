// 数据导入：CSV 导入到指定表 + 本地 .sql 脚本文件执行
// 支持 MySQL / PostgreSQL / SQLite；严格受只读模式保护。
use crate::db_connect::PoolManager;
use crate::model::{ConnectionConfig, DbKind};
use crate::sync::{quote_ident, text_literal};
use serde::Serialize;
use std::time::Instant;
use tauri::State;

const MAX_IMPORT_ROWS: usize = 100_000;
const IMPORT_CHUNK_SIZE: usize = 200;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub statements: usize,
    pub rows: usize,
    pub duration_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CsvCell {
    value: String,
    quoted: bool,
}

/// RFC-4180 兼容 CSV 解析器（支持 BOM、双引号转义、字段内换行）
fn parse_csv(input: &str) -> Result<(Vec<String>, Vec<Vec<CsvCell>>), String> {
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut rows: Vec<Vec<CsvCell>> = Vec::new();
    let mut current_row: Vec<CsvCell> = Vec::new();
    let mut current_field = String::new();
    let mut in_quotes = false;
    let mut was_quoted = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    current_field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                current_field.push(ch);
            }
        } else {
            match ch {
                '"' if current_field.is_empty() && !was_quoted => {
                    in_quotes = true;
                    was_quoted = true;
                }
                ',' => {
                    current_row.push(CsvCell {
                        value: std::mem::take(&mut current_field),
                        quoted: was_quoted,
                    });
                    was_quoted = false;
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    current_row.push(CsvCell {
                        value: std::mem::take(&mut current_field),
                        quoted: was_quoted,
                    });
                    was_quoted = false;
                    if !(current_row.len() == 1 && !current_row[0].quoted && current_row[0].value.is_empty()) {
                        rows.push(std::mem::take(&mut current_row));
                    } else {
                        current_row.clear();
                    }
                }
                '\n' => {
                    current_row.push(CsvCell {
                        value: std::mem::take(&mut current_field),
                        quoted: was_quoted,
                    });
                    was_quoted = false;
                    if !(current_row.len() == 1 && !current_row[0].quoted && current_row[0].value.is_empty()) {
                        rows.push(std::mem::take(&mut current_row));
                    } else {
                        current_row.clear();
                    }
                }
                _ => current_field.push(ch),
            }
        }
    }

    if in_quotes {
        return Err("CSV 格式错误：存在未闭合的双引号".into());
    }
    if !current_field.is_empty() || was_quoted || !current_row.is_empty() {
        current_row.push(CsvCell {
            value: current_field,
            quoted: was_quoted,
        });
        if !(current_row.len() == 1 && !current_row[0].quoted && current_row[0].value.is_empty()) {
            rows.push(current_row);
        }
    }

    if rows.is_empty() {
        return Err("CSV 文件为空".into());
    }
    let headers: Vec<String> = rows
        .remove(0)
        .into_iter()
        .map(|c| c.value.trim().to_string())
        .collect();
    if headers.is_empty() || headers.iter().any(|h| h.is_empty()) {
        return Err("CSV 首行表头不能为空".into());
    }
    if rows.len() > MAX_IMPORT_ROWS {
        return Err(format!("CSV 行数（{}）超过单次导入上限（{} 行）", rows.len(), MAX_IMPORT_ROWS));
    }
    for (idx, row) in rows.iter().enumerate() {
        if row.len() != headers.len() {
            return Err(format!(
                "CSV 第 {} 行列数（{}）与表头列数（{}）不一致",
                idx + 2,
                row.len(),
                headers.len()
            ));
        }
    }
    Ok((headers, rows))
}

fn csv_cell_sql_literal(cell: &CsvCell, kind: DbKind) -> String {
    if !cell.quoted && (cell.value.is_empty() || cell.value.eq_ignore_ascii_case("NULL")) {
        "NULL".to_string()
    } else {
        text_literal(&cell.value, kind)
    }
}

fn build_csv_insert_batches(
    cfg: &ConnectionConfig,
    table_ident: &str,
    headers: &[String],
    rows: &[Vec<CsvCell>],
) -> Result<Vec<String>, String> {
    let cols = headers
        .iter()
        .map(|h| quote_ident(cfg.kind, h))
        .collect::<Vec<_>>()
        .join(", ");

    let mut batches = Vec::new();
    for chunk in rows.chunks(IMPORT_CHUNK_SIZE) {
        let values = chunk
            .iter()
            .map(|r| {
                let items = r.iter().map(|cell| csv_cell_sql_literal(cell, cfg.kind)).collect::<Vec<_>>().join(", ");
                format!("({items})")
            })
            .collect::<Vec<_>>()
            .join(", ");
        batches.push(format!("INSERT INTO {table_ident} ({cols}) VALUES {values};"));
    }
    Ok(batches)
}

/// 引号与注释感知的 SQL 脚本拆句器（支持 '--'、'/* */'、单双反引号及 PG $$ 块）
pub(crate) fn split_sql_statements(input: &str) -> Vec<String> {
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut start = 0usize;
    let mut out = Vec::new();

    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut in_dollar = false;

    while i < len {
        let b = bytes[i];
        let next = if i + 1 < len { bytes[i + 1] } else { 0 };

        if in_line_comment {
            if b == b'\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if in_block_comment {
            if b == b'*' && next == b'/' {
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if in_single {
            if b == b'\\' && i + 1 < len {
                i += 2;
                continue;
            }
            if b == b'\'' {
                if next == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if next == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            if b == b'`' {
                if next == b'`' {
                    i += 2;
                    continue;
                }
                in_backtick = false;
            }
            i += 1;
            continue;
        }
        if in_dollar {
            if b == b'$' && next == b'$' {
                in_dollar = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        if b == b'-' && next == b'-' {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && next == b'*' {
            in_block_comment = true;
            i += 2;
            continue;
        }
        if b == b'\'' {
            in_single = true;
            i += 1;
            continue;
        }
        if b == b'"' {
            in_double = true;
            i += 1;
            continue;
        }
        if b == b'`' {
            in_backtick = true;
            i += 1;
            continue;
        }
        if b == b'$' && next == b'$' {
            in_dollar = true;
            i += 2;
            continue;
        }
        if b == b';' {
            let chunk = text[start..i].trim();
            if has_executable_sql(chunk) {
                out.push(chunk.to_string());
            }
            start = i + 1;
            i += 1;
            continue;
        }
        i += 1;
    }

    let tail = text[start..].trim();
    if has_executable_sql(tail) {
        out.push(tail.to_string());
    }
    out
}

fn has_executable_sql(stmt: &str) -> bool {
    let mut s = stmt;
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map(|(_, after)| after).unwrap_or("");
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map(|(_, after)| after).unwrap_or("");
        } else {
            return !s.is_empty();
        }
    }
}

fn apply_sqlite_statements_tx(path: &str, statements: &[String]) -> Result<(), String> {
    let mut conn = rusqlite::Connection::open(path).map_err(|e| format!("打开 SQLite 失败: {e}"))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|e| format!("启用外键失败: {e}"))?;
    let tx = conn.transaction().map_err(|e| format!("开启事务失败: {e}"))?;
    for (idx, stmt) in statements.iter().enumerate() {
        tx.execute_batch(stmt)
            .map_err(|e| format!("第 {} 条语句执行失败，事务已回滚：{e}", idx + 1))?;
    }
    tx.commit().map_err(|e| format!("提交事务失败: {e}"))?;
    Ok(())
}

fn managed_script(mut statements: Vec<String>, kind: DbKind) -> Result<Vec<String>, String> {
    use sqlparser::dialect::{Dialect, PostgreSqlDialect, SQLiteDialect};
    use sqlparser::tokenizer::{Token, Tokenizer};
    if kind.is_mysql_compatible() { return Ok(statements); }
    let dialect: &dyn Dialect = if kind == DbKind::Postgres { &PostgreSqlDialect {} } else { &SQLiteDialect {} };
    let mut outer_begin = false;
    let mut outer_commit = false;
    for (index, statement) in statements.iter().enumerate() {
        let tokens = Tokenizer::new(dialect, statement).tokenize().map_err(|error| error.to_string())?;
        let mut tokens = tokens.iter().filter(|token| !matches!(token, Token::Whitespace(_)));
        let Some(Token::Word(first)) = tokens.next() else { continue };
        let head = first.value.to_ascii_uppercase();
        if !matches!(head.as_str(), "BEGIN" | "START" | "COMMIT" | "END" | "ROLLBACK" | "ABORT" | "PREPARE" | "SAVEPOINT" | "RELEASE") { continue; }
        if head == "PREPARE" && !matches!(tokens.clone().next(), Some(Token::Word(word)) if word.value.eq_ignore_ascii_case("TRANSACTION")) { continue; }
        let rest: Vec<_> = tokens.map(|token| token.to_string().to_ascii_uppercase()).collect();
        let simple = rest.is_empty() || rest == ["TRANSACTION"] || rest == ["WORK"];
        if index == 0 && simple && (head == "BEGIN" || (head == "START" && rest == ["TRANSACTION"])) {
            outer_begin = true;
        } else if index + 1 == statements.len() && simple && matches!(head.as_str(), "COMMIT" | "END") && outer_begin {
            outer_commit = true;
        } else {
            return Err(format!("第 {} 条语句包含独立事务控制，请将脚本整理为一个完整事务后导入", index + 1));
        }
    }
    if outer_begin && !outer_commit { return Err("导入脚本的事务未闭合".into()); }
    if outer_commit {
        statements.pop();
        statements.remove(0);
    }
    Ok(statements)
}

/// 从本地 CSV 文件导入数据到指定表（单事务批量插入）
#[tauri::command]
pub async fn db_import_csv(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    table: String,
    source_path: String,
) -> Result<ImportResult, String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止导入 CSV".into());
    }
    if !(cfg.kind.is_mysql_compatible() || matches!(cfg.kind, DbKind::Postgres | DbKind::Sqlite)) {
        return Err(format!("{} 暂不支持 CSV 直接导入", cfg.kind.display_name()));
    }
    let started = Instant::now();
    let content = std::fs::read_to_string(&source_path)
        .map_err(|e| format!("读取 CSV 文件失败: {e}"))?;
    let (headers, rows) = parse_csv(&content)?;
    if rows.is_empty() {
        return Ok(ImportResult {
            statements: 0,
            rows: 0,
            duration_ms: started.elapsed().as_millis(),
        });
    }
    let total_rows = rows.len();
    let detail = crate::schema::table_info_internal(&pools, &cfg, &table).await?;
    let table_ident = match detail.table.schema {
        Some(schema) if cfg.kind != DbKind::Sqlite => {
            let name = if cfg.kind.is_mysql_compatible() && cfg.database.trim().is_empty() {
                table.strip_prefix(&format!("{schema}.")).unwrap_or(&table)
            } else { &table };
            format!("{}.{}", quote_ident(cfg.kind, &schema), quote_ident(cfg.kind, name))
        }
        _ => quote_ident(cfg.kind, &table),
    };
    let batches = build_csv_insert_batches(&cfg, &table_ident, &headers, &rows)?;
    let stmt_count = batches.len();

    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(&cfg).await?;
            let mut tx = pool.begin().await.map_err(|e| format!("开启事务失败: {e}"))?;
            for (idx, sql) in batches.iter().enumerate() {
                sqlx::query(sql)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| format!("第 {} 批写入失败，事务已回滚：{e}", idx + 1))?;
            }
            tx.commit().await.map_err(|e| format!("提交事务失败: {e}"))?;
        }
        DbKind::Postgres => {
            let pool = pools.get_postgres_pool(&cfg).await?;
            let mut tx = pool.begin().await.map_err(|e| format!("开启事务失败: {e}"))?;
            for (idx, sql) in batches.iter().enumerate() {
                sqlx::query(sql)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| format!("第 {} 批写入失败，事务已回滚：{e}", idx + 1))?;
            }
            tx.commit().await.map_err(|e| format!("提交事务失败: {e}"))?;
        }
        DbKind::Sqlite => {
            let path = cfg.database.clone();
            tokio::task::spawn_blocking(move || apply_sqlite_statements_tx(&path, &batches))
                .await
                .map_err(|e| format!("导入任务异常: {e}"))??;
        }
        _ => unreachable!(),
    }

    Ok(ImportResult {
        statements: stmt_count,
        rows: total_rows,
        duration_ms: started.elapsed().as_millis(),
    })
}

/// 执行本地 .sql 脚本文件（PG/SQLite 事务执行；MySQL 逐条执行）
#[tauri::command]
pub async fn db_import_sql_file(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    source_path: String,
) -> Result<ImportResult, String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止导入 SQL 脚本".into());
    }
    if !(cfg.kind.is_mysql_compatible() || matches!(cfg.kind, DbKind::Postgres | DbKind::Sqlite)) {
        return Err(format!("{} 暂不支持 SQL 脚本文件导入", cfg.kind.display_name()));
    }
    let started = Instant::now();
    let content = std::fs::read_to_string(&source_path)
        .map_err(|e| format!("读取 SQL 文件失败: {e}"))?;
    let statements = managed_script(split_sql_statements(&content), cfg.kind)?;
    if statements.is_empty() {
        return Err("SQL 文件中没有可执行语句".into());
    }
    let stmt_count = statements.len();
    let mut total_rows = 0usize;

    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(&cfg).await?;
            let mut connection = pool.acquire().await.map_err(|error| error.to_string())?;
            connection.close_on_drop();
            for (idx, sql) in statements.iter().enumerate() {
                let res = sqlx::query(sql)
                    .execute(&mut *connection)
                    .await
                    .map_err(|e| format!("第 {}/{} 条语句失败，前 {idx} 条可能已提交，请核对后再重试：{e}", idx + 1, stmt_count))?;
                total_rows += res.rows_affected() as usize;
            }
        }
        DbKind::Postgres => {
            let pool = pools.get_postgres_pool(&cfg).await?;
            let mut tx = pool.begin().await.map_err(|e| format!("开启事务失败: {e}"))?;
            for (idx, sql) in statements.iter().enumerate() {
                let res = sqlx::query(sql)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| format!("第 {}/{} 条语句失败，事务已回滚：{e}", idx + 1, stmt_count))?;
                total_rows += res.rows_affected() as usize;
            }
            tx.commit().await.map_err(|e| format!("提交事务失败: {e}"))?;
        }
        DbKind::Sqlite => {
            let path = cfg.database.clone();
            tokio::task::spawn_blocking(move || apply_sqlite_statements_tx(&path, &statements))
                .await
                .map_err(|e| format!("执行任务异常: {e}"))??;
        }
        _ => unreachable!(),
    }

    Ok(ImportResult {
        statements: stmt_count,
        rows: total_rows,
        duration_ms: started.elapsed().as_millis(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_import_keeps_one_commit_boundary() {
        let wrapped = split_sql_statements("BEGIN; INSERT INTO items VALUES(1); COMMIT;");
        assert_eq!(managed_script(wrapped, DbKind::Sqlite).unwrap().len(), 1);
        let early = split_sql_statements("INSERT INTO items VALUES(1); /* checkpoint */ COMMIT; INSERT INTO items VALUES(2)");
        assert!(managed_script(early, DbKind::Postgres).is_err());
        assert!(managed_script(vec!["BEGIN".into()], DbKind::Sqlite).is_err());
    }

    #[test]
    fn csv_parser_handles_bom_quotes_and_newlines() {
        let csv = "\u{feff}id,name,note\r\n1,\"Alice, \"\"A\"\"\",\"line1\nline2\"\r\n2,,\"\"\r\n";
        let (headers, rows) = parse_csv(csv).unwrap();
        assert_eq!(headers, vec!["id", "name", "note"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][1].value, "Alice, \"A\"");
        assert_eq!(rows[0][2].value, "line1\nline2");
        assert_eq!(csv_cell_sql_literal(&rows[1][1], DbKind::Sqlite), "NULL");
        assert_eq!(csv_cell_sql_literal(&rows[1][2], DbKind::Sqlite), "''");
    }

    #[test]
    fn sql_splitter_respects_strings_comments_and_dollar_quotes() {
        let script = "-- comment; ignored\nINSERT INTO t VALUES ('a;b');\n/* block ; */\nCREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql;\n";
        let stmts = split_sql_statements(script);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].contains("'a;b'"));
        assert!(stmts[1].contains("RETURN 1;"));
    }

    #[test]
    fn sqlite_csv_and_sql_import_roundtrip_and_rollback() {
        let path = std::env::temp_dir().join(format!("dbconnector-import-{}.db", uuid::Uuid::new_v4()));
        let cfg = ConnectionConfig {
            kind: DbKind::Sqlite,
            database: path.to_string_lossy().to_string(),
            ..Default::default()
        };
        let init = split_sql_statements("CREATE TABLE users(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO users VALUES (1, 'init');");
        apply_sqlite_statements_tx(&cfg.database, &init).unwrap();

        let (headers, rows) = parse_csv("id,name\n2,Bob\n3,Carol\n").unwrap();
        let batches = build_csv_insert_batches(&cfg, "users", &headers, &rows).unwrap();
        apply_sqlite_statements_tx(&cfg.database, &batches).unwrap();

        // 含主键冲突的批次必须整体回滚
        let (h2, r2) = parse_csv("id,name\n4,Dave\n1,Dup\n").unwrap();
        let bad_batches = build_csv_insert_batches(&cfg, "users", &h2, &r2).unwrap();
        assert!(apply_sqlite_statements_tx(&cfg.database, &bad_batches).is_err());

        let conn = rusqlite::Connection::open(&path).unwrap();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 3);
        drop(conn);
        let _ = std::fs::remove_file(path);
    }
}

//! 数据安全与审计脱敏辅助模块
//! 1. 屏蔽连接串 URL 中的明文密码（mysql://user:pass@host -> mysql://user:***@host）
//! 2. 屏蔽 SQL / Redis 审计日志中的凭据字面量（IDENTIFIED BY / PASSWORD / AUTH）
//! 3. 自动归类审计操作类型（query / write / ddl / sync / import / export / maintenance）

/// 脱敏文本中出现的数据库连接串密码（支持 mysql/postgres/redis/mongodb/http/https/sqlserver 等协议）
pub fn redact_secret_urls(input: &str) -> String {
    let schemes = [
        "mysql://",
        "postgres://",
        "postgresql://",
        "redis://",
        "rediss://",
        "mongodb://",
        "mongodb+srv://",
        "sqlserver://",
        "http://",
        "https://",
    ];

    let mut out = input.to_string();
    for scheme in schemes {
        let mut search_from = 0usize;
        while let Some(rel) = out[search_from..].to_ascii_lowercase().find(scheme) {
            let start = search_from + rel;
            let after_scheme = start + scheme.len();
            // 找到该 URL token 的结束位置（空白、引号、尖括号、中文标点等）
            let rest = &out[after_scheme..];
            let token_end = rest
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '\'' | '"' | '`' | '<' | '>' | ')' | ']' | ',' | ';')
                })
                .unwrap_or(rest.len());
            let authority_end = rest[..token_end]
                .find(['/', '?', '#'])
                .unwrap_or(token_end);
            let authority = &rest[..authority_end];
            if let Some(at_pos) = authority.rfind('@') {
                let userinfo = &authority[..at_pos];
                if let Some(colon_pos) = userinfo.find(':') {
                    let pwd_start = after_scheme + colon_pos + 1;
                    let pwd_end = after_scheme + at_pos;
                    if pwd_end > pwd_start && &out[pwd_start..pwd_end] != "***" {
                        out.replace_range(pwd_start..pwd_end, "***");
                        search_from = pwd_start + 3;
                        continue;
                    }
                }
            }
            search_from = after_scheme + token_end;
        }
    }
    out
}

/// 脱敏审计日志中的 SQL / Redis 命令（隐藏明文密码与凭据 URL）
pub fn sanitize_audit_sql(sql: &str) -> String {
    let mut s = redact_secret_urls(sql);

    // 1. Redis AUTH 命令脱敏（支持 `AUTH secret` 与 `AUTH username secret`）
    // 按字节前缀匹配，避免对含中文等多字节 UTF-8 字符的 SQL（如 `-- 加载...`）做字节切片时触发 char boundary panic
    let trimmed = s.trim_start();
    let trimmed_bytes = trimmed.as_bytes();
    if trimmed_bytes.len() >= 5
        && (trimmed_bytes[..5].eq_ignore_ascii_case(b"AUTH ")
            || trimmed_bytes[..5].eq_ignore_ascii_case(b"AUTH\t"))
    {
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() == 2 {
            return "AUTH ***".to_string();
        } else if parts.len() >= 3 {
            return format!("AUTH {} ***", parts[1]);
        }
    }

    // 2. SQL 密码字面量脱敏（IDENTIFIED BY '...', PASSWORD '...', PASSWORD = '...', SECRET '...'）
    for kw in [
        "IDENTIFIED BY",
        "PASSWORD =",
        "PASSWORD=",
        "WITH PASSWORD",
        "ENCRYPTED PASSWORD",
        "UNENCRYPTED PASSWORD",
        "PASSWORD",
    ] {
        s = redact_quoted_after_keyword(&s, kw);
    }

    s
}

/// 在不区分大小写匹配 `keyword` 后，将紧随其后的单/双引号字符串字面量替换为 `'***'`
fn redact_quoted_after_keyword(input: &str, keyword: &str) -> String {
    let kw_upper = keyword.to_ascii_uppercase();
    let mut out = input.to_string();
    let mut offset = 0usize;

    while offset < out.len() {
        let upper_slice = out[offset..].to_ascii_uppercase();
        let Some(pos) = upper_slice.find(&kw_upper) else {
            break;
        };
        let match_start = offset + pos;
        // 确保关键字左侧是边界（避免命中 MYPASSWORD 之类标识符）
        let left_ok = if match_start == 0 {
            true
        } else {
            out[..match_start]
                .chars()
                .next_back()
                .map(|c| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(true)
        };
        let after_kw = match_start + kw_upper.len();
        if !left_ok {
            offset = after_kw;
            continue;
        }

        // 跳过空白与可选的 `=`
        let mut cursor = after_kw;
        let bytes = out.as_bytes();
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'=' {
            cursor += 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
        }

        if cursor < bytes.len() && (bytes[cursor] == b'\'' || bytes[cursor] == b'"') {
            let quote_ch = bytes[cursor] as char;
            let mut end = out.len();
            let mut chars = out[cursor + 1..].char_indices().peekable();
            while let Some((rel_idx, ch)) = chars.next() {
                if ch == '\\' {
                    // 跳过被转义的完整 UTF-8 字符
                    let _ = chars.next();
                    continue;
                }
                if ch == quote_ch {
                    // SQL 双写引号转义 '' 或 ""
                    if chars.peek().is_some_and(|(_, next_ch)| *next_ch == quote_ch) {
                        let _ = chars.next();
                        continue;
                    }
                    end = cursor + 1 + rel_idx + ch.len_utf8();
                    break;
                }
            }
            let replacement = if quote_ch == '\'' { "'***'" } else { "\"***\"" };
            out.replace_range(cursor..end, replacement);
            offset = cursor + replacement.len();
        } else {
            offset = after_kw;
        }
    }

    out
}

/// 根据 SQL / 命令首关键字归类审计操作类型
pub fn classify_sql_action(sql: &str, explicit: Option<&str>) -> String {
    if let Some(act) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return act.to_ascii_lowercase();
    }
    let stripped = strip_leading_sql_comments(sql);
    let first = stripped
        .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();

    match first.as_str() {
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "PRAGMA" | "WITH" | "VALUES"
        | "TABLE" | "GET" | "MGET" | "HGET" | "HGETALL" | "LRANGE" | "SMEMBERS" | "ZRANGE"
        | "KEYS" | "SCAN" | "TYPE" | "TTL" | "PTTL" | "PING" | "INFO" | "DBSIZE" | "EXISTS"
        | "FIND" | "COUNT" | "AGGREGATE" => "query".to_string(),
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" | "GRANT" | "REVOKE" | "COMMENT" => {
            "ddl".to_string()
        }
        "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "MERGE" | "UPSERT" | "SET" | "DEL"
        | "UNLINK" | "HSET" | "HDEL" | "LPUSH" | "RPUSH" | "SADD" | "SREM" | "ZADD" | "ZREM"
        | "EXPIRE" | "FLUSHDB" | "FLUSHALL" => "write".to_string(),
        _ => "query".to_string(),
    }
}

fn strip_leading_sql_comments(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(rest) = sql.strip_prefix("--") {
            sql = rest.split_once('\n').map(|(_, r)| r).unwrap_or("");
        } else if let Some(rest) = sql.strip_prefix("/*") {
            sql = rest.split_once("*/").map(|(_, r)| r).unwrap_or("");
        } else {
            return sql;
        }
    }
}

/// 将连接 ID / 库名转换为安全的文件系统路径片段（避免路径穿越和非法字符）
pub fn safe_audit_segment(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let mut out = String::with_capacity(trimmed.len().min(64));
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= 64 {
            break;
        }
    }
    if out.chars().all(|c| c == '_') {
        fallback.to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_database_url_passwords() {
        let msg = "failed to connect to postgres://admin:s3cr3t!@10.0.0.8:5432/prod?sslmode=require";
        assert_eq!(
            redact_secret_urls(msg),
            "failed to connect to postgres://admin:***@10.0.0.8:5432/prod?sslmode=require"
        );
        assert_eq!(
            redact_secret_urls("redis://:myPass@127.0.0.1:6379/0"),
            "redis://:***@127.0.0.1:6379/0"
        );
        assert_eq!(
            redact_secret_urls("mongodb+srv://ops:p%40ss@cluster.example.net/app"),
            "mongodb+srv://ops:***@cluster.example.net/app"
        );
    }

    #[test]
    fn sanitizes_sql_and_redis_credentials() {
        assert_eq!(
            sanitize_audit_sql("ALTER USER 'app'@'%' IDENTIFIED BY 'SuperSecret123!';"),
            "ALTER USER 'app'@'%' IDENTIFIED BY '***';"
        );
        assert_eq!(
            sanitize_audit_sql("CREATE ROLE bob WITH LOGIN PASSWORD 'pg_secret';"),
            "CREATE ROLE bob WITH LOGIN PASSWORD '***';"
        );
        assert_eq!(sanitize_audit_sql("AUTH topsecret"), "AUTH ***");
        assert_eq!(sanitize_audit_sql("AUTH default topsecret"), "AUTH default ***");
        assert_eq!(
            sanitize_audit_sql("SELECT id, name FROM users WHERE id = 1"),
            "SELECT id, name FROM users WHERE id = 1"
        );
    }

    #[test]
    fn handles_multibyte_utf8_sql_without_panicking() {
        // 复现崩溃用例：字节偏移 5 恰好落在中文字符 '加' (bytes 3..6) 内部
        assert_eq!(
            sanitize_audit_sql("-- 加载当前数据库的表/对象"),
            "-- 加载当前数据库的表/对象"
        );
        assert_eq!(
            sanitize_audit_sql("中文注释 SELECT '测试'"),
            "中文注释 SELECT '测试'"
        );
        assert_eq!(
            sanitize_audit_sql("ALTER USER '测试'@'%' IDENTIFIED BY '密\\码123';"),
            "ALTER USER '测试'@'%' IDENTIFIED BY '***';"
        );
        // 未闭合引号 + 反斜杠后跟中文字符
        assert_eq!(
            sanitize_audit_sql("CREATE ROLE u PASSWORD '密码\\中文"),
            "CREATE ROLE u PASSWORD '***'"
        );
        assert_eq!(
            redact_secret_urls("连接失败：postgres://admin:密码!@10.0.0.1:5432/库名"),
            "连接失败：postgres://admin:***@10.0.0.1:5432/库名"
        );
    }

    #[test]
    fn classifies_sql_actions_accurately() {
        assert_eq!(classify_sql_action("/* note */ SELECT * FROM orders", None), "query");
        assert_eq!(classify_sql_action("UPDATE orders SET status = 1", None), "write");
        assert_eq!(classify_sql_action("ALTER TABLE orders ADD COLUMN x INT", None), "ddl");
        assert_eq!(classify_sql_action("SELECT 1", Some("sync")), "sync");
    }

    #[test]
    fn sanitizes_audit_path_segments() {
        let seg = safe_audit_segment("../../etc/passwd", "default");
        assert!(!seg.contains(".."));
        assert!(!seg.contains('/'));
        assert_eq!(seg, "______etc_passwd");
        assert_eq!(safe_audit_segment("", "_default"), "_default");
        assert_eq!(safe_audit_segment("...", "_default"), "_default");
        assert_eq!(safe_audit_segment("orders_prod", "_default"), "orders_prod");
    }
}

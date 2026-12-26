use crate::db_connect::PoolManager;
use crate::model::{ConnectionConfig, DbKind};
use tauri::State;

fn apply_sqlite(path: &str, statements: &[String]) -> Result<(), String> {
    let mut connection = rusqlite::Connection::open(path).map_err(|error| error.to_string())?;
    connection.execute_batch("PRAGMA foreign_keys = ON;").map_err(|error| error.to_string())?;
    let transaction = connection.transaction().map_err(|error| error.to_string())?;
    for statement in statements {
        transaction.execute(statement, []).map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())
}

fn is_allowed_ddl(sql: &str) -> bool {
    let upper = sql.trim_start().to_ascii_uppercase();
    upper.starts_with("ALTER TABLE ")
        || upper.starts_with("CREATE TABLE ")
        || upper.starts_with("CREATE INDEX ")
        || upper.starts_with("CREATE UNIQUE INDEX ")
        || upper.starts_with("DROP INDEX ")
        || upper.starts_with("DROP TABLE ")
        || upper.starts_with("TRUNCATE TABLE ")
        || upper.starts_with("RENAME TABLE ")
}

fn quote_ident(kind: DbKind, name: &str) -> String {
    if kind.is_mysql_compatible() {
        format!("`{}`", name.replace('`', "``"))
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

fn qualified_table(kind: DbKind, cfg: &ConnectionConfig, table: &str) -> String {
    if kind.is_mysql_compatible() {
        if !cfg.database.trim().is_empty() {
            return format!("{}.{}", quote_ident(kind, cfg.database.trim()), quote_ident(kind, table));
        }
        if let Some((db, tbl)) = table.split_once('.') {
            if !db.trim().is_empty() && !tbl.trim().is_empty() {
                return format!("{}.{}", quote_ident(kind, db), quote_ident(kind, tbl));
            }
        }
    }
    quote_ident(kind, table)
}

async fn run_ddl_statements(
    pools: &PoolManager,
    cfg: &ConnectionConfig,
    statements: &[String],
) -> Result<(), String> {
    match cfg.kind {
        DbKind::Postgres => {
            let pool = pools.get_postgres_pool(cfg).await?;
            let mut transaction = pool.begin().await.map_err(|error| error.to_string())?;
            for statement in statements {
                sqlx::query(statement)
                    .execute(&mut *transaction)
                    .await
                    .map_err(|error| format!("DDL 执行失败，事务将回滚：{error}"))?;
            }
            transaction.commit().await.map_err(|error| error.to_string())
        }
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(cfg).await?;
            for (index, statement) in statements.iter().enumerate() {
                sqlx::query(statement)
                    .execute(&pool)
                    .await
                    .map_err(|error| format!("第 {} 条变更失败，之前 {} 条可能已生效；请刷新表结构后重新编辑：{error}", index + 1, index))?;
            }
            Ok(())
        }
        DbKind::Sqlite => {
            let path = cfg.database.clone();
            let stmts = statements.to_vec();
            tokio::task::spawn_blocking(move || apply_sqlite(&path, &stmts))
                .await
                .map_err(|error| format!("执行异常：{error}"))?
        }
        other => Err(format!("{} 暂不支持可视化表结构 DDL 编辑，请在查询窗口执行语句", other.display_name())),
    }
}

#[tauri::command]
pub async fn db_apply_structure(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    statements: Vec<String>,
) -> Result<(), String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止修改表结构".into());
    }
    if statements.is_empty() || statements.iter().any(|sql| !sql.trim_start().to_ascii_uppercase().starts_with("ALTER TABLE ")) {
        return Err("只能执行非空的 ALTER TABLE 结构变更".into());
    }
    run_ddl_statements(&pools, &cfg, &statements).await
}

/// 执行受控 DDL（新建表、创建/删除索引、表结构变更等）
#[tauri::command]
pub async fn db_exec_ddl(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    statements: Vec<String>,
) -> Result<(), String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止执行 DDL 操作".into());
    }
    if statements.is_empty() || statements.iter().any(|sql| !is_allowed_ddl(sql)) {
        return Err("仅允许执行受控的 CREATE/ALTER/DROP/TRUNCATE/RENAME DDL 语句".into());
    }
    run_ddl_statements(&pools, &cfg, &statements).await
}

fn build_maintenance_sql(
    cfg: &ConnectionConfig,
    action: &str,
    table: &str,
    new_name: Option<&str>,
    schema: Option<&str>,
) -> Result<String, String> {
    let table_trimmed = table;
    if table.trim().is_empty() {
        return Err("表名不能为空".into());
    }
    let tbl = if cfg.kind == DbKind::Postgres {
        let schema = schema.ok_or("无法确认目标表所属 schema")?;
        format!("{}.{}", quote_ident(cfg.kind, schema), quote_ident(cfg.kind, table))
    } else { qualified_table(cfg.kind, cfg, table) };
    match action {
        "truncate" => match cfg.kind {
            DbKind::Sqlite => Ok(format!("DELETE FROM {};", quote_ident(DbKind::Sqlite, table_trimmed))),
            k if k.is_mysql_compatible() || k == DbKind::Postgres => Ok(format!("TRUNCATE TABLE {tbl};")),
            other => Err(format!("{} 不支持清空表操作", other.display_name())),
        },
        "drop" => match cfg.kind {
            k if k.is_mysql_compatible() || matches!(k, DbKind::Postgres | DbKind::Sqlite) => {
                Ok(format!("DROP TABLE {tbl};"))
            }
            other => Err(format!("{} 不支持删除表操作", other.display_name())),
        },
        "rename" => {
            let next = new_name.map(str::trim).filter(|s| !s.is_empty()).ok_or("新表名不能为空")?;
            if next.contains('.') {
                return Err("新表名不能包含点号".into());
            }
            match cfg.kind {
                k if k.is_mysql_compatible() => {
                    let target = if !cfg.database.trim().is_empty() {
                        format!("{}.{}", quote_ident(k, cfg.database.trim()), quote_ident(k, next))
                    } else if let Some((db, _)) = table_trimmed.split_once('.') {
                        format!("{}.{}", quote_ident(k, db), quote_ident(k, next))
                    } else {
                        quote_ident(k, next)
                    };
                    Ok(format!("RENAME TABLE {tbl} TO {target};"))
                }
                DbKind::Postgres | DbKind::Sqlite => {
                    Ok(format!("ALTER TABLE {tbl} RENAME TO {};", quote_ident(cfg.kind, next)))
                }
                other => Err(format!("{} 不支持重命名表操作", other.display_name())),
            }
        }
        other => Err(format!("不支持的表维护操作：{other}")),
    }
}

/// 表对象维护（清空表 / 删除表 / 重命名表），返回实际执行的 SQL 便于记入日志
#[tauri::command]
pub async fn db_table_maintenance(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    action: String,
    table: String,
    new_name: Option<String>,
) -> Result<String, String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止执行表维护操作".into());
    }
    let schema = if cfg.kind == DbKind::Postgres {
        crate::schema::table_info_internal(&pools, &cfg, &table).await?.table.schema
    } else { None };
    let sql = build_maintenance_sql(&cfg, &action, &table, new_name.as_deref(), schema.as_deref())?;
    run_ddl_statements(&pools, &cfg, &[sql.clone()]).await?;
    Ok(sql)
}

/// 新建数据库（MySQL / PostgreSQL）
#[tauri::command]
pub async fn db_create_database(
    pools: State<'_, PoolManager>,
    store: State<'_, crate::store::StoreState>,
    cfg: ConnectionConfig,
    name: String,
    charset: Option<String>,
) -> Result<String, String> {
    let cfg = store.resolve_secrets(cfg);
    if cfg.read_only == Some(true) {
        return Err("当前连接处于只读模式，禁止创建数据库".into());
    }
    let db_name = name.trim();
    if db_name.is_empty() {
        return Err("数据库名不能为空".into());
    }
    if db_name.contains(';') || db_name.contains('`') || db_name.contains('"') {
        return Err("数据库名包含非法字符".into());
    }
    match cfg.kind {
        DbKind::MySql | DbKind::MariaDb | DbKind::TiDb | DbKind::OceanBase => {
            let pool = pools.get_mysql_pool(&cfg).await?;
            let cs = charset.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("utf8mb4");
            let sql = format!(
                "CREATE DATABASE {} DEFAULT CHARACTER SET {};",
                quote_ident(cfg.kind, db_name),
                cs
            );
            sqlx::query(&sql)
                .execute(&pool)
                .await
                .map_err(|e| format!("创建数据库失败：{e}"))?;
            Ok(sql)
        }
        DbKind::Postgres => {
            let mut admin_cfg = cfg.clone();
            if admin_cfg.database.trim().is_empty() {
                admin_cfg.database = "postgres".into();
            }
            let pool = pools.get_postgres_pool(&admin_cfg).await?;
            let sql = format!("CREATE DATABASE {};", quote_ident(DbKind::Postgres, db_name));
            sqlx::query(&sql)
                .execute(&pool)
                .await
                .map_err(|e| format!("创建数据库失败：{e}"))?;
            Ok(sql)
        }
        _ => Err("当前数据库类型不支持新建数据库命令".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_structure_changes_are_atomic() {
        let path = std::env::temp_dir().join(format!("structure-{}.db", uuid::Uuid::new_v4()));
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection.execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY, title TEXT); INSERT INTO sample VALUES(1, 'keep');").unwrap();
        apply_sqlite(path.to_str().unwrap(), &["ALTER TABLE sample ADD COLUMN enabled INTEGER DEFAULT 1".into(), "ALTER TABLE sample RENAME COLUMN title TO name".into()]).unwrap();
        assert_eq!(connection.query_row("SELECT name FROM sample", [], |row| row.get::<_, String>(0)).unwrap(), "keep");
        assert!(apply_sqlite(path.to_str().unwrap(), &["ALTER TABLE sample ADD COLUMN rollback_test TEXT".into(), "ALTER TABLE sample DROP COLUMN missing".into()]).is_err());
        assert!(connection.prepare("SELECT rollback_test FROM sample").is_err());
        apply_sqlite(path.to_str().unwrap(), &["ALTER TABLE sample DROP COLUMN enabled".into()]).unwrap();
        drop(connection);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ddl_guard_and_sqlite_maintenance_work() {
        assert!(is_allowed_ddl("CREATE TABLE demo (id INTEGER PRIMARY KEY)"));
        assert!(is_allowed_ddl("CREATE UNIQUE INDEX idx_demo_name ON demo (name)"));
        assert!(is_allowed_ddl("DROP INDEX idx_demo_name"));
        assert!(!is_allowed_ddl("SELECT * FROM demo"));
        assert!(!is_allowed_ddl("DELETE FROM demo"));

        let path = std::env::temp_dir().join(format!("ddl-maint-{}.db", uuid::Uuid::new_v4()));
        let cfg = ConnectionConfig {
            kind: DbKind::Sqlite,
            database: path.to_string_lossy().to_string(),
            ..Default::default()
        };
        apply_sqlite(
            path.to_str().unwrap(),
            &[
                "CREATE TABLE orders (id INTEGER PRIMARY KEY, code TEXT NOT NULL);".into(),
                "CREATE UNIQUE INDEX idx_orders_code ON orders (code);".into(),
            ],
        )
        .unwrap();

        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("INSERT INTO orders VALUES (1, 'A001')", []).unwrap();
        let trunc_sql = build_maintenance_sql(&cfg, "truncate", "orders", None, None).unwrap();
        apply_sqlite(path.to_str().unwrap(), &[trunc_sql]).unwrap();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);

        let rename_sql = build_maintenance_sql(&cfg, "rename", "orders", Some("orders_v2"), None).unwrap();
        apply_sqlite(path.to_str().unwrap(), &[rename_sql]).unwrap();
        let drop_sql = build_maintenance_sql(&cfg, "drop", "orders_v2", None, None).unwrap();
        apply_sqlite(path.to_str().unwrap(), &[drop_sql]).unwrap();
        assert!(conn.prepare("SELECT * FROM orders_v2").is_err());
        drop(conn);
        let _ = std::fs::remove_file(path);
    }
}

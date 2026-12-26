// M1: SQLite 连接与查询（占位核心，后续 M2 扩展为多库驱动层）
use rusqlite::{Connection, types::Value as SqlValue};
use serde::Serialize;
use std::sync::Mutex;
use std::time::Instant;
use tauri::State;

/// 应用持有的 SQLite 连接（M1 单连接；M2 将替换为连接池管理器）
pub struct SqliteState(pub Mutex<Option<Connection>>);

/// 查询结果统一结构（前端 AG Grid 消费）
#[derive(Serialize, Clone)]
pub struct QueryResult {
  pub columns: Vec<String>,
  pub rows: Vec<serde_json::Value>,
  pub row_count: usize,
  pub duration_ms: u128,
}

fn sql_value_to_json(v: SqlValue) -> serde_json::Value {
  match v {
    SqlValue::Null => serde_json::Value::Null,
    SqlValue::Integer(i) => serde_json::Value::from(i),
    SqlValue::Real(f) => serde_json::Value::from(f),
    SqlValue::Text(s) => serde_json::Value::String(s),
    SqlValue::Blob(b) => serde_json::Value::String(format!("<blob: {} bytes>", b.len())),
  }
}

/// 打开/切换 SQLite 数据库（path 可为 "file:demo.db?mode=rwc" 或内存 ":memory:"）
#[tauri::command]
pub fn sqlite_open(state: State<SqliteState>, path: String) -> Result<String, String> {
  let conn = Connection::open(&path).map_err(|e| format!("打开数据库失败: {e}"))?;
  {
    let mut guard = state.0.lock().map_err(|_| "连接锁获取失败")?;
    *guard = Some(conn);
  }
  Ok(format!("已打开数据库: {path}"))
}

#[tauri::command]
pub fn sqlite_query(state: State<SqliteState>, sql: String) -> Result<QueryResult, String> {
  let started = Instant::now();
  let guard = state.0.lock().map_err(|_| "连接锁获取失败")?;
  let conn = guard.as_ref().ok_or_else(|| "尚未打开数据库，请先执行打开")?;

  let trimmed = sql.trim_start();
  // 读取型语句返回结果集；其余(DDL/DML)执行并返回影响行
  let is_read = trimmed
    .to_ascii_uppercase()
    .starts_with("SELECT")
    || trimmed.to_ascii_uppercase().starts_with("PRAGMA")
    || trimmed.to_ascii_uppercase().starts_with("WITH");

  if is_read {
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("SQL 解析失败: {e}"))?;
    let columns: Vec<String> = stmt.column_names().iter().map(|c| c.to_string()).collect();
    let rows: Vec<serde_json::Value> = {
      let mut out = Vec::new();
      let iter = stmt.query_map([], |row| {
        let mut map = serde_json::Map::new();
        for (i, col) in columns.iter().enumerate() {
          let v = row.get::<_, SqlValue>(i).map_err(|e| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e)))?;
          map.insert(col.clone(), sql_value_to_json(v));
        }
        Ok(map)
      }).map_err(|e| format!("查询失败: {e}"))?;
      for r in iter {
        out.push(serde_json::Value::Object(r.map_err(|e| format!("行读取失败: {e}"))?));
      }
      out
    };
    Ok(QueryResult {
      row_count: rows.len(),
      columns,
      rows,
      duration_ms: started.elapsed().as_millis(),
    })
  } else {
    conn.execute_batch(&sql).map_err(|e| format!("执行失败: {e}"))?;
    let affected = conn.changes();
    Ok(QueryResult {
      row_count: 0,
      columns: vec!["受影响行数".into()],
      rows: vec![serde_json::json!({ "受影响行数": affected })],
      duration_ms: started.elapsed().as_millis(),
    })
  }
}

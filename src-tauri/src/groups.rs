use crate::model::ConnectionConfig;
use crate::store::StoreState;
use std::collections::BTreeSet;

fn valid_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name == "__ungrouped__" || name == "未分组" {
        return Err("请输入有效的分组名称，不能使用保留名称".into());
    }
    Ok(name)
}

#[tauri::command]
pub fn group_list(state: tauri::State<'_, StoreState>) -> Result<Vec<String>, String> {
    let db = state.db.lock().map_err(|_| "存储锁获取失败")?;
    let mut stmt = db.prepare("SELECT name FROM connection_groups").map_err(|e| e.to_string())?;
    let names = stmt.query_map([], |row| row.get::<_, String>(0)).map_err(|e| e.to_string())?;
    let mut groups = BTreeSet::new();
    for name in names {
        groups.insert(name.map_err(|e| e.to_string())?);
    }
    drop(stmt);
    drop(db);
    for cfg in state.list()? {
        if let Some(group) = cfg.group.filter(|name| !name.trim().is_empty()) {
            groups.insert(group.trim().to_string());
        }
    }
    let db = state.db.lock().map_err(|_| "存储锁获取失败")?;
    for group in &groups {
        db.execute("INSERT OR IGNORE INTO connection_groups(name) VALUES (?1)", [group]).map_err(|e| e.to_string())?;
    }
    Ok(groups.into_iter().collect())
}

pub(crate) fn update_group(state: &StoreState, name: &str, ids: &[String], original: Option<&str>, remove: bool) -> Result<(), String> {
    let name = valid_name(name)?;
    let mut db = state.db.lock().map_err(|_| "存储锁获取失败")?;
    let tx = db.transaction().map_err(|e| e.to_string())?;
    let mut stmt = tx.prepare("SELECT id, data FROM connections").map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
    let mut configs = Vec::new();
    for row in rows {
        let (id, data) = row.map_err(|e| e.to_string())?;
        let cfg: ConnectionConfig = serde_json::from_str(&data).map_err(|e| e.to_string())?;
        configs.push((id, cfg));
    }
    drop(stmt);
    if ids.iter().any(|id| !configs.iter().any(|(saved, _)| saved == id)) {
        return Err("部分连接已被删除，请刷新后重试".into());
    }
    if original.is_some() && !remove {
        let exists = tx.query_row("SELECT EXISTS(SELECT 1 FROM connection_groups WHERE name = ?1)", [name], |row| row.get::<_, bool>(0)).map_err(|e| e.to_string())?;
        if exists || configs.iter().any(|(_, cfg)| cfg.group.as_deref().unwrap_or("").trim() == name) {
            return Err("分组名称已存在".into());
        }
    }
    for (id, mut cfg) in configs {
        let matches = original.map(|old| cfg.group.as_deref().unwrap_or("").trim() == old.trim()).unwrap_or_else(|| ids.contains(&id));
        if matches {
            cfg.group = if remove { None } else { Some(name.to_string()) };
            cfg.updated_at = chrono::Utc::now().to_rfc3339();
            let data = serde_json::to_string(&cfg).map_err(|e| e.to_string())?;
            tx.execute("UPDATE connections SET data = ?1, updated_at = ?2 WHERE id = ?3", rusqlite::params![data, cfg.updated_at, id]).map_err(|e| e.to_string())?;
        }
    }
    if let Some(old) = original {
        tx.execute("DELETE FROM connection_groups WHERE name = ?1", [old.trim()]).map_err(|e| e.to_string())?;
    }
    if !remove {
        tx.execute("INSERT OR IGNORE INTO connection_groups(name) VALUES (?1)", [name]).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn group_save(state: tauri::State<'_, StoreState>, name: String, ids: Vec<String>) -> Result<(), String> {
    update_group(&state, &name, &ids, None, false)
}

#[tauri::command]
pub fn group_rename(state: tauri::State<'_, StoreState>, original: String, name: String) -> Result<(), String> {
    update_group(&state, &name, &[], Some(&original), false)
}

#[tauri::command]
pub fn group_delete(state: tauri::State<'_, StoreState>, name: String) -> Result<(), String> {
    update_group(&state, &name, &[], Some(&name), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_persist_and_batch_changes_preserve_passwords() {
        let path = std::env::temp_dir().join(format!("dbconnector-groups-{}.db", uuid::Uuid::new_v4()));
        let store = StoreState::open(&path).unwrap();
        let cfg = store.upsert(&ConnectionConfig { password: Some("secret".into()), ..Default::default() }).unwrap();
        let second = store.upsert(&ConnectionConfig::default()).unwrap();
        update_group(&store, "空分组", &[], None, false).unwrap();
        update_group(&store, "开发", &[cfg.id.clone(), second.id.clone()], None, false).unwrap();
        assert_eq!(store.get(&second.id).unwrap().unwrap().group.as_deref(), Some("开发"));
        assert!(update_group(&store, "空分组", &[], Some("开发"), false).is_err());
        assert!(update_group(&store, "失败", &["missing".into()], None, false).is_err());
        assert_eq!(store.get(&cfg.id).unwrap().unwrap().group.as_deref(), Some("开发"));
        update_group(&store, "测试", &[], Some("开发"), false).unwrap();
        assert_eq!(store.get(&cfg.id).unwrap().unwrap().password.as_deref(), Some("secret"));
        drop(store);
        let store = StoreState::open(&path).unwrap();
        assert_eq!(store.db.lock().unwrap().query_row("SELECT COUNT(*) FROM connection_groups", [], |row| row.get::<_, usize>(0)).unwrap(), 2);
        update_group(&store, "测试", &[], Some("测试"), true).unwrap();
        assert!(store.get(&cfg.id).unwrap().unwrap().group.is_none());
        drop(store);
        std::fs::remove_file(path).unwrap();
    }
}

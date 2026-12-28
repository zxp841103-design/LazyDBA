// 库入口：注册命令、托管状态、启动应用
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod conn;
mod groups;
mod structure;
mod db_connect;
mod drivers_ext;
mod error_diag;
mod export;
mod import;
mod model;
mod navicat;
mod scheduler;
mod schema;
mod security;
mod sqlcheck;
mod store;
mod ssh;
mod sync;

use conn::{conn_ssh_test, conn_test};
use db_connect::{PoolManager, QueryManager};
use export::{db_export_sql, db_table_ddl};
use import::{db_import_csv, db_import_sql_file};
use model::{AuditLogBucket, ConnectionConfig, ConnectionExportFile, SavedQuery, SqlHistoryEntry};
use schema::{
    db_apply_row_changes, db_cancel_query, db_databases, db_execute, db_export_csv,
    db_schema_er, db_schema_tables, db_table_info, db_table_rows, redis_key_delete,
    redis_key_detail, redis_key_update,
};
use navicat::navicat_import;
use sqlcheck::sql_check;
use ssh::SshTunnelManager;
use store::StoreState;
use sync::{sync_cancel, sync_delete, sync_history_clear, sync_history_list, sync_list, sync_preview, sync_run, sync_upsert};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime, WindowEvent};

const MAIN_TRAY_ID: &str = "main-tray";
static APP_EXITING: AtomicBool = AtomicBool::new(false);

fn restore_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn hide_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

fn build_tray_menu<R: Runtime>(app: &AppHandle<R>, is_en: bool) -> tauri::Result<Menu<R>> {
    let show_item = MenuItem::with_id(
        app,
        "tray_show",
        if is_en { "Show LazyDBA" } else { "显示主窗口" },
        true,
        None::<&str>,
    )?;
    let hide_item = MenuItem::with_id(
        app,
        "tray_hide",
        if is_en { "Minimize to Tray" } else { "最小化到托盘" },
        true,
        None::<&str>,
    )?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(
        app,
        "tray_quit",
        if is_en { "Quit LazyDBA" } else { "退出 LazyDBA" },
        true,
        None::<&str>,
    )?;
    Menu::with_items(app, &[&show_item, &hide_item, &sep, &quit_item])
}

/// 主动隐藏主窗口到系统托盘
#[tauri::command]
fn app_hide_to_tray(app: AppHandle) {
    hide_main_window(&app);
}

/// 同步系统托盘右键菜单语言（中/英切换）
#[tauri::command]
fn app_set_tray_locale(app: AppHandle, locale: String) -> Result<(), String> {
    let is_en = locale.trim().to_ascii_lowercase().starts_with("en");
    if let Some(tray) = app.tray_by_id(MAIN_TRAY_ID) {
        let menu = build_tray_menu(&app, is_en).map_err(|e| e.to_string())?;
        tray.set_menu(Some(menu)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 返回当前应用版本号
#[tauri::command]
fn app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LatestReleaseInfo {
    current_version: String,
    latest_version: String,
    has_update: bool,
    release_url: String,
    notes: String,
    published_at: String,
}

fn compare_semver_newer(latest: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim()
            .trim_start_matches(['v', 'V'])
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let a = parse(latest);
    let b = parse(current);
    let len = a.len().max(b.len());
    for i in 0..len {
        let av = *a.get(i).unwrap_or(&0);
        let bv = *b.get(i).unwrap_or(&0);
        if av != bv {
            return av > bv;
        }
    }
    false
}

/// 查询 GitHub Releases 最新版本（供未签名社区版在未配置签名公钥时回退检查更新）
#[tauri::command]
async fn app_check_github_release() -> Result<LatestReleaseInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent(format!("LazyDBA/{current}"))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))?;
    let resp = client
        .get("https://api.github.com/repos/zxp841103-design/LazyDBA/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("无法连接 GitHub Releases: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub Releases 返回 HTTP {}", resp.status()));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 Release 信息失败: {e}"))?;
    let tag = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    let release_url = body
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/zxp841103-design/LazyDBA/releases")
        .to_string();
    let notes = body
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let published_at = body
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let has_update = !latest.is_empty() && compare_semver_newer(&latest, &current);
    Ok(LatestReleaseInfo {
        current_version: current,
        latest_version: if latest.is_empty() { tag } else { latest },
        has_update,
        release_url,
        notes,
        published_at,
    })
}

/// 连通性自检命令
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! 后端已就绪 🌙", name)
}

/// 列出全部连接（脱敏：密码字段仅返回占位符，避免明文暴露给前端 WebView）
#[tauri::command]
fn conn_list(state: tauri::State<'_, StoreState>) -> Result<Vec<ConnectionConfig>, String> {
    state.list_masked()
}

/// 按 id 获取单个连接（脱敏）
#[tauri::command]
fn conn_get(state: tauri::State<'_, StoreState>, id: String) -> Result<Option<ConnectionConfig>, String> {
    state.get_masked(&id)
}

/// 新增或更新连接（密码加密存储；返回脱敏配置；同步释放旧连接池）
#[tauri::command]
async fn conn_upsert(
    state: tauri::State<'_, StoreState>,
    pools: tauri::State<'_, PoolManager>,
    cfg: ConnectionConfig,
) -> Result<ConnectionConfig, String> {
    let saved = state.upsert(&cfg)?;
    pools.disconnect(&saved.id).await;
    Ok(saved.to_export_safe())
}

/// 后端安全复制连接（保留原密码不经前端传输）
#[tauri::command]
fn conn_duplicate(
    state: tauri::State<'_, StoreState>,
    id: String,
    custom_name: Option<String>,
) -> Result<ConnectionConfig, String> {
    state.duplicate(&id, custom_name.as_deref())
}

/// 删除连接（同时释放连接池与 SSH 隧道）
#[tauri::command]
async fn conn_delete(
    state: tauri::State<'_, StoreState>,
    pools: tauri::State<'_, PoolManager>,
    id: String,
) -> Result<(), String> {
    pools.disconnect(&id).await;
    state.delete(&id)
}

/// 主动断开某个连接的常驻连接池与 SSH 隧道（关闭 Tab 时调用）
#[tauri::command]
async fn conn_disconnect(pools: tauri::State<'_, PoolManager>, id: String) -> Result<(), String> {
    pools.disconnect(&id).await;
    Ok(())
}

/// 列出持久化 SQL / 操作审计历史（支持按连接 / 数据库 / 操作类型过滤）
#[tauri::command]
fn sql_history_list(
    state: tauri::State<'_, StoreState>,
    limit: Option<usize>,
    conn_id: Option<String>,
    database: Option<String>,
    action: Option<String>,
) -> Result<Vec<SqlHistoryEntry>, String> {
    state.sql_history_list_filtered(
        limit,
        conn_id.as_deref(),
        database.as_deref(),
        action.as_deref(),
    )
}

/// 追加一条 SQL / 操作审计历史（自动脱敏并按库写入本地 JSONL）
#[tauri::command]
fn sql_history_add(
    state: tauri::State<'_, StoreState>,
    entry: SqlHistoryEntry,
) -> Result<SqlHistoryEntry, String> {
    state.sql_history_add(&entry)
}

/// 清空持久化审计历史（支持按指定连接 / 数据库清理，或清空全部）
#[tauri::command]
fn sql_history_clear(
    state: tauri::State<'_, StoreState>,
    conn_id: Option<String>,
    database: Option<String>,
) -> Result<(), String> {
    state.sql_history_clear_scoped(conn_id.as_deref(), database.as_deref())
}

/// 获取分库审计日志桶列表（按连接 + 数据库汇总统计与本地文件路径）
#[tauri::command]
fn audit_log_buckets(state: tauri::State<'_, StoreState>) -> Result<Vec<AuditLogBucket>, String> {
    state.audit_log_buckets()
}

/// 导出分库审计日志（jsonl 或 csv）
#[tauri::command]
fn audit_log_export(
    state: tauri::State<'_, StoreState>,
    conn_id: Option<String>,
    database: Option<String>,
    action: Option<String>,
    format: String,
    dest_path: String,
) -> Result<usize, String> {
    state.audit_log_export(
        conn_id.as_deref(),
        database.as_deref(),
        action.as_deref(),
        &format,
        &dest_path,
    )
}

/// 列出保存的 SQL 查询（按连接过滤，含全局片段）
#[tauri::command]
fn saved_query_list(
    state: tauri::State<'_, StoreState>,
    conn_id: Option<String>,
) -> Result<Vec<SavedQuery>, String> {
    state.saved_query_list(conn_id.as_deref())
}

/// 新增或更新保存的 SQL 查询
#[tauri::command]
fn saved_query_upsert(
    state: tauri::State<'_, StoreState>,
    query: SavedQuery,
) -> Result<SavedQuery, String> {
    state.saved_query_upsert(&query)
}

/// 删除保存的 SQL 查询
#[tauri::command]
fn saved_query_delete(state: tauri::State<'_, StoreState>, id: String) -> Result<(), String> {
    state.saved_query_delete(&id)
}

/// 导出全部连接为 JSON（密码脱敏）
#[tauri::command]
fn conn_export_json(state: tauri::State<'_, StoreState>) -> Result<ConnectionExportFile, String> {
    state.export_json()
}

/// 从 JSON 导入连接
#[tauri::command]
fn conn_import_json(state: tauri::State<'_, StoreState>, json: String) -> Result<usize, String> {
    state.import_json(&json)
}

/// 辅助：从 AppHandle 获取应用数据目录
fn app_data_dir<R: Runtime>(app: &AppHandle<R>) -> std::path::PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
}

/// 一次性兼容迁移：若从旧 identifier（com.dbconnector.desktop / com.dbconnector.app）升级到 com.lazydba.desktop，
/// 且新目录尚无 connections.db（或新库为空而旧库有数据），则自动复制旧库、主密钥与 known_hosts（保留旧文件不动）。
fn migrate_legacy_data_dir(data_dir: &std::path::Path) {
    let Some(parent) = data_dir.parent() else {
        return;
    };
    let new_db = data_dir.join("connections.db");
    if new_db.exists() {
        let new_has_data = rusqlite::Connection::open(&new_db)
            .ok()
            .and_then(|c| {
                let conns: i64 = c.query_row("SELECT COUNT(*) FROM connections", [], |r| r.get(0)).unwrap_or(0);
                let syncs: i64 = c.query_row("SELECT COUNT(*) FROM sync_configs", [], |r| r.get(0)).unwrap_or(0);
                Some(conns + syncs > 0)
            })
            .unwrap_or(true);
        if new_has_data {
            return;
        }
    }

    let legacy_candidates = ["com.dbconnector.desktop", "com.dbconnector.app"];
    for legacy_name in legacy_candidates {
        let legacy_dir = parent.join(legacy_name);
        if legacy_dir == data_dir {
            continue;
        }
        let legacy_db = legacy_dir.join("connections.db");
        if !legacy_db.exists() {
            continue;
        }
        let legacy_has_data = rusqlite::Connection::open(&legacy_db)
            .ok()
            .and_then(|c| {
                let conns: i64 = c.query_row("SELECT COUNT(*) FROM connections", [], |r| r.get(0)).unwrap_or(0);
                let syncs: i64 = c.query_row("SELECT COUNT(*) FROM sync_configs", [], |r| r.get(0)).unwrap_or(0);
                Some(conns + syncs > 0)
            })
            .unwrap_or(false);
        if !legacy_has_data {
            continue;
        }
        let _ = std::fs::create_dir_all(data_dir);
        for name in [
            "connections.db",
            "connections.db-wal",
            "connections.db-shm",
            ".master.key",
            "ssh_known_hosts.json",
        ] {
            let src = legacy_dir.join(name);
            let dst = data_dir.join(name);
            if src.exists() && (!dst.exists() || name.starts_with("connections.db")) {
                let _ = std::fs::copy(&src, &dst);
            }
        }
        break;
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            // 仅当构建配置包含有效的签名公钥（plugins.updater.pubkey）时注册自动更新插件，
            // 避免本地/社区未签名构建因缺少 plugins.updater 配置而在启动阶段 panic
            let has_updater_cfg = app
                .config()
                .plugins
                .0
                .get("updater")
                .and_then(|v| v.get("pubkey"))
                .and_then(|v| v.as_str())
                .is_some_and(|k| !k.trim().is_empty());
            if has_updater_cfg {
                app.handle()
                    .plugin(tauri_plugin_updater::Builder::new().build())?;
            }
            // 初始化连接配置持久化存储（自动兼容迁移旧目录）
            let data_dir = app_data_dir(&app.handle());
            std::fs::create_dir_all(&data_dir).ok();
            let crash_log = data_dir.join("crash.log");
            let prev_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let ts = chrono::Utc::now().to_rfc3339();
                let safe_info = security::redact_secret_urls(&info.to_string());
                let line = format!("[{ts}] PANIC: {safe_info}\n");
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&crash_log)
                    .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
                prev_hook(info);
            }));
            migrate_legacy_data_dir(&data_dir);
            ssh::init_known_hosts_dir(&data_dir);
            let store = StoreState::open(&data_dir.join("connections.db"))
                .expect("无法初始化连接存储");
            app.manage(store);

            // 初始化 SSH 隧道管理器
            app.manage(Arc::new(SshTunnelManager::new()));

            // 初始化连接池缓存与查询取消管理器
            app.manage(PoolManager::new());
            app.manage(QueryManager::new());

            // 启动数据同步定时任务后台调度器
            scheduler::start_sync_scheduler(app.handle().clone());

            // 初始化系统托盘（支持最小化/关闭到托盘、左键单击唤醒、右键退出）
            let tray_menu = build_tray_menu(app.handle(), false)?;
            let mut tray_builder = TrayIconBuilder::with_id(MAIN_TRAY_ID)
                .menu(&tray_menu)
                .tooltip("LazyDBA · 懒人DBA")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "tray_show" => restore_main_window(app),
                    "tray_hide" => hide_main_window(app),
                    "tray_quit" => {
                        APP_EXITING.store(true, Ordering::Release);
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| match event {
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                    | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    } => {
                        restore_main_window(tray.app_handle());
                    }
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            let _ = tray_builder.build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    if !APP_EXITING.load(Ordering::Acquire) {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
                WindowEvent::Resized(_) => {
                    // 点击系统最小化按钮时自动收起至托盘（隐藏任务栏占位）
                    if window.is_visible().unwrap_or(false)
                        && window.is_minimized().unwrap_or(false)
                    {
                        let _ = window.hide();
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            greet,
            app_version,
            app_check_github_release,
            app_hide_to_tray,
            app_set_tray_locale,
            conn_list,
            groups::group_list,
            groups::group_save,
            groups::group_rename,
            groups::group_delete,
            structure::db_apply_structure,
            structure::db_exec_ddl,
            structure::db_table_maintenance,
            structure::db_create_database,
            conn_get,
            conn_upsert,
            conn_duplicate,
            conn_delete,
            conn_disconnect,
            conn_export_json,
            conn_import_json,
            conn_test,
            conn_ssh_test,
            db_databases,
            db_schema_tables,
            db_schema_er,
            db_table_info,
            db_table_ddl,
            db_table_rows,
            db_apply_row_changes,
            redis_key_detail,
            redis_key_update,
            redis_key_delete,
            db_execute,
            db_cancel_query,
            activity::db_process_list,
            activity::db_kill_process,
            db_export_csv,
            navicat_import,
            sync_list,
            sync_upsert,
            sync_delete,
            sync_preview,
            sync_run,
            sync_cancel,
            sync_history_list,
            sync_history_clear,
            scheduler::sync_schedule_list,
            scheduler::sync_schedule_upsert,
            scheduler::sync_schedule_toggle,
            scheduler::sync_schedule_delete,
            scheduler::sync_schedule_run_now,
            sql_check,
            sql_history_list,
            sql_history_add,
            sql_history_clear,
            audit_log_buckets,
            audit_log_export,
            saved_query_list,
            saved_query_upsert,
            saved_query_delete,
            db_export_sql,
            db_import_csv,
            db_import_sql_file,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                restore_main_window(app);
            }
            let _ = (app, event);
        });
}

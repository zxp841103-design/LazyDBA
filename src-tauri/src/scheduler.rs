//! 数据同步自动定时调度器（对标 Navicat 自动化/批处理定时任务）
//! 支持：固定间隔（分钟）、每天、每周（多选星期）、每月（几号，自动月末钳位）、单次定时。
//! 应用运行期间在后台按 10 秒精度轮询到期任务，执行结果写入 sync_history 并推送事件到前端。

use crate::model::SyncSchedule;
use crate::store::StoreState;
use crate::sync::{execute_scheduled_sync, SyncReport};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

const TICK_INTERVAL_SECS: u64 = 10;

/// 推送给前端的定时任务状态变更事件
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncScheduleEvent {
  pub schedule_id: String,
  pub schedule_name: String,
  pub status: String,
  pub message: String,
}

fn emit_schedule_event(app: &AppHandle, schedule: &SyncSchedule, status: &str, message: &str) {
  let _ = app.emit(
    "sync-schedule-updated",
    SyncScheduleEvent {
      schedule_id: schedule.id.clone(),
      schedule_name: schedule.name.clone(),
      status: status.to_string(),
      message: message.to_string(),
    },
  );
}

fn parse_time_of_day(raw: Option<&str>) -> Result<(u32, u32), String> {
  let s = raw.map(str::trim).filter(|v| !v.is_empty()).ok_or("请设置执行时间（HH:MM）")?;
  let (h_str, m_str) = s.split_once(':').ok_or("时间格式应为 HH:MM，例如 02:30")?;
  let h: u32 = h_str.parse().map_err(|_| "小时格式无效")?;
  let m: u32 = m_str.parse().map_err(|_| "分钟格式无效")?;
  if h > 23 || m > 59 {
    return Err("时间超出范围（00:00 ~ 23:59）".into());
  }
  Ok((h, m))
}

fn parse_once_datetime(raw: Option<&str>) -> Result<DateTime<Utc>, String> {
  let s = raw.map(str::trim).filter(|v| !v.is_empty()).ok_or("请设置单次执行的日期和时间")?;
  if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
    return Ok(dt.with_timezone(&Utc));
  }
  // 兼容 HTML datetime-local："YYYY-MM-DDTHH:MM" 或 "YYYY-MM-DDTHH:MM:SS"
  let naive = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M")
    .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S"))
    .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M"))
    .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
    .map_err(|_| "单次执行时间格式无效，请选择有效日期和时间")?;
  local_naive_to_utc(naive)
}

fn local_naive_to_utc(naive: NaiveDateTime) -> Result<DateTime<Utc>, String> {
  Local
    .from_local_datetime(&naive)
    .earliest()
    .or_else(|| Local.from_local_datetime(&naive).latest())
    .map(|dt| dt.with_timezone(&Utc))
    .ok_or_else(|| "无法将本地时间转换为 UTC".to_string())
}

fn days_in_month(year: i32, month: u32) -> u32 {
  let (next_y, next_m) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
  let first_this = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
  let first_next = NaiveDate::from_ymd_opt(next_y, next_m, 1).unwrap();
  (first_next - first_this).num_days() as u32
}

/// 校验调度规则并计算在 `after_utc` 之后的下一次计划触发时间（返回 UTC）
pub fn compute_next_run(
  schedule: &SyncSchedule,
  after_utc: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, String> {
  match schedule.schedule_kind.as_str() {
    "once" => {
      let target = parse_once_datetime(schedule.run_at.as_deref())?;
      if target <= after_utc {
        Ok(None)
      } else {
        Ok(Some(target))
      }
    }
    "interval" => {
      let mins = schedule.interval_minutes.unwrap_or(0);
      if mins == 0 || mins > 43_200 {
        return Err("间隔分钟数需在 1 ~ 43200（30 天）之间".into());
      }
      Ok(Some(after_utc + Duration::minutes(mins as i64)))
    }
    "daily" => {
      let (h, m) = parse_time_of_day(schedule.time_of_day.as_deref())?;
      let now_local = after_utc.with_timezone(&Local);
      let time = NaiveTime::from_hms_opt(h, m, 0).ok_or("无效的执行时间")?;
      let today = now_local.date_naive().and_time(time);
      let today_utc = local_naive_to_utc(today)?;
      if today_utc > after_utc {
        Ok(Some(today_utc))
      } else {
        let tomorrow = (now_local.date_naive() + Duration::days(1)).and_time(time);
        Ok(Some(local_naive_to_utc(tomorrow)?))
      }
    }
    "weekly" => {
      let (h, m) = parse_time_of_day(schedule.time_of_day.as_deref())?;
      let mut days: Vec<u8> = schedule
        .weekdays
        .iter()
        .copied()
        .filter(|d| (1..=7).contains(d))
        .collect();
      days.sort_unstable();
      days.dedup();
      if days.is_empty() {
        return Err("每周任务请至少选择一个星期日（周一至周日）".into());
      }
      let now_local = after_utc.with_timezone(&Local);
      let time = NaiveTime::from_hms_opt(h, m, 0).ok_or("无效的执行时间")?;
      for offset in 0..=7i64 {
        let candidate_date = now_local.date_naive() + Duration::days(offset);
        let wd = candidate_date.weekday().number_from_monday() as u8;
        if !days.contains(&wd) {
          continue;
        }
        let candidate_utc = local_naive_to_utc(candidate_date.and_time(time))?;
        if candidate_utc > after_utc {
          return Ok(Some(candidate_utc));
        }
      }
      Err("无法计算下一次每周执行时间".into())
    }
    "monthly" => {
      let (h, m) = parse_time_of_day(schedule.time_of_day.as_deref())?;
      let target_day = schedule.day_of_month.unwrap_or(0);
      if !(1..=31).contains(&target_day) {
        return Err("每月执行日需在 1 ~ 31 之间".into());
      }
      let now_local = after_utc.with_timezone(&Local);
      let time = NaiveTime::from_hms_opt(h, m, 0).ok_or("无效的执行时间")?;
      let mut year = now_local.year();
      let mut month = now_local.month();
      for _ in 0..14 {
        let clamped_day = (target_day as u32).min(days_in_month(year, month));
        let date = NaiveDate::from_ymd_opt(year, month, clamped_day).ok_or("日期无效")?;
        let candidate_utc = local_naive_to_utc(date.and_time(time))?;
        if candidate_utc > after_utc {
          return Ok(Some(candidate_utc));
        }
        if month == 12 {
          year += 1;
          month = 1;
        } else {
          month += 1;
        }
      }
      Err("无法计算下一次每月执行时间".into())
    }
    other => Err(format!("不支持的调度周期类型：{other}")),
  }
}

fn format_report_summary(report: &SyncReport) -> String {
  let rows: usize = report.results.iter().map(|r| r.rows_synced).sum();
  if report.failed_tables > 0 {
    let first_err = report
      .results
      .iter()
      .find(|r| !r.ok)
      .map(|r| format!("{}：{}", r.table, r.message))
      .unwrap_or_default();
    format!(
      "成功 {} / 失败 {} / 未执行 {} 张表（{} ms）{}",
      report.success_tables,
      report.failed_tables,
      report.not_run_tables,
      report.duration_ms,
      if first_err.is_empty() { String::new() } else { format!(" · {first_err}") }
    )
  } else if report.skipped_tables == report.total_tables {
    format!("全部 {} 张表无变化，已跳过（{} ms）", report.total_tables, report.duration_ms)
  } else {
    format!(
      "成功 {} 张表（跳过 {}），同步 {} 行（{} ms）",
      report.success_tables, report.skipped_tables, rows, report.duration_ms
    )
  }
}

/// 真正执行一条定时同步任务并持久化状态，返回更新后的任务与报告
async fn run_schedule_once(
  app: Option<&AppHandle>,
  store: &StoreState,
  mut schedule: SyncSchedule,
  advance_next_run: bool,
) -> (SyncSchedule, Result<SyncReport, String>) {
  let now = Utc::now();
  schedule.last_run_at = Some(now.to_rfc3339());
  schedule.last_status = Some("running".into());
  schedule.last_message = Some("正在后台执行自动同步…".into());
  let _ = store.sync_schedule_upsert(&schedule);
  if let Some(a) = app {
    emit_schedule_event(a, &schedule, "running", "正在后台执行自动同步…");
  }

  let outcome: Result<SyncReport, String> = match store.sync_get(&schedule.sync_config_id) {
    Ok(Some(cfg)) => {
      execute_scheduled_sync(store, &cfg, &schedule.name, schedule.allow_destructive).await
    }
    Ok(None) => Err("关联的同步配置已被删除，请重新指定同步配置".into()),
    Err(e) => Err(e),
  };

  let finished_at = Utc::now();
  match &outcome {
    Ok(report) => {
      let summary = format_report_summary(report);
      schedule.last_status = Some(if report.failed_tables == 0 { "ok" } else { "error" }.into());
      schedule.last_message = Some(summary);
    }
    Err(e) => {
      schedule.last_status = Some("error".into());
      schedule.last_message = Some(e.clone());
    }
  }

  if advance_next_run {
    if schedule.schedule_kind == "once" {
      schedule.enabled = false;
      schedule.next_run_at = None;
    } else if schedule.enabled {
      schedule.next_run_at = compute_next_run(&schedule, finished_at)
        .ok()
        .flatten()
        .map(|dt| dt.to_rfc3339());
    }
  }

  let saved = store.sync_schedule_upsert(&schedule).unwrap_or(schedule);
  if let Some(a) = app {
    emit_schedule_event(
      a,
      &saved,
      saved.last_status.as_deref().unwrap_or("ok"),
      saved.last_message.as_deref().unwrap_or(""),
    );
  }
  (saved, outcome)
}

/// 应用启动时校正历史任务状态（修复异常退出残留 running，并重算关机期间过期的周期任务）
fn reconcile_schedules_on_startup(store: &StoreState) {
  let Ok(list) = store.sync_schedule_list() else {
    return;
  };
  let now = Utc::now();
  for mut item in list {
    let mut dirty = false;
    if item.last_status.as_deref() == Some("running") {
      item.last_status = Some("error".into());
      item.last_message = Some("上次执行因应用退出中断".into());
      dirty = true;
    }
    if item.enabled {
      let needs_recalc = match item.next_run_at.as_deref().and_then(|s| DateTime::parse_from_rfc3339(s).ok()) {
        Some(dt) => dt.with_timezone(&Utc) <= now,
        None => true,
      };
      if needs_recalc {
        if item.schedule_kind == "once" {
          item.enabled = false;
          item.next_run_at = None;
          item.last_status = Some("skipped".into());
          item.last_message = Some("单次任务预定时间已过（应用当时未运行），已自动停用".into());
        } else if let Ok(next) = compute_next_run(&item, now) {
          item.next_run_at = next.map(|dt| dt.to_rfc3339());
        }
        dirty = true;
      }
    }
    if dirty {
      let _ = store.sync_schedule_upsert(&item);
    }
  }
}

/// 启动后台自动同步调度守护任务（在 Tauri setup 中调用）
pub fn start_sync_scheduler(app: AppHandle) {
  {
    let store = app.state::<StoreState>();
    reconcile_schedules_on_startup(&store);
  }

  tauri::async_runtime::spawn(async move {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(TICK_INTERVAL_SECS));
    // 跳过启动瞬间第一次 tick，等待完整周期开始轮询
    ticker.tick().await;
    loop {
      ticker.tick().await;
      let due: Vec<SyncSchedule> = {
        let store = app.state::<StoreState>();
        let now = Utc::now();
        store
          .sync_schedule_list()
          .unwrap_or_default()
          .into_iter()
          .filter(|s| {
            s.enabled
              && s.last_status.as_deref() != Some("running")
              && s
                .next_run_at
                .as_deref()
                .and_then(|ts| DateTime::parse_from_rfc3339(ts).ok())
                .map(|dt| dt.with_timezone(&Utc) <= now)
                .unwrap_or(false)
          })
          .collect()
      };

      for sched in due {
        // 再次确认任务仍处于启用态（防止排队期间被用户停用或删除）
        let latest = {
          let store = app.state::<StoreState>();
          store.sync_schedule_get(&sched.id).ok().flatten()
        };
        let Some(latest) = latest else { continue };
        if !latest.enabled {
          continue;
        }
        let store = app.state::<StoreState>();
        let _ = run_schedule_once(Some(&app), &store, latest, true).await;
      }
    }
  });
}

// ──────────────────────────────────────────────────────────────────────────────
// Tauri 命令
// ──────────────────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn sync_schedule_list(state: tauri::State<'_, StoreState>) -> Result<Vec<SyncSchedule>, String> {
  state.sync_schedule_list()
}

#[tauri::command]
pub fn sync_schedule_upsert(
  state: tauri::State<'_, StoreState>,
  mut schedule: SyncSchedule,
) -> Result<SyncSchedule, String> {
  if schedule.name.trim().is_empty() {
    return Err("请填写自动任务名称".into());
  }
  if schedule.sync_config_id.trim().is_empty() {
    return Err("请选择要执行的同步配置".into());
  }
  if state.sync_get(&schedule.sync_config_id)?.is_none() {
    return Err("所选同步配置不存在，请先保存同步配置".into());
  }

  // 保留既有运行状态字段，避免编辑周期时把历史执行摘要抹掉
  if !schedule.id.is_empty() {
    if let Some(old) = state.sync_schedule_get(&schedule.id)? {
      if schedule.last_run_at.is_none() {
        schedule.last_run_at = old.last_run_at;
      }
      if schedule.last_status.is_none() {
        schedule.last_status = old.last_status;
      }
      if schedule.last_message.is_none() {
        schedule.last_message = old.last_message;
      }
      if schedule.created_at.is_empty() {
        schedule.created_at = old.created_at;
      }
    }
  }

  let now = Utc::now();
  let computed = compute_next_run(&schedule, now)?;
  if schedule.enabled {
    if schedule.schedule_kind == "once" && computed.is_none() {
      return Err("单次定时任务的执行时间必须晚于当前时间".into());
    }
    schedule.next_run_at = computed.map(|dt| dt.to_rfc3339());
  } else {
    schedule.next_run_at = None;
  }

  state.sync_schedule_upsert(&schedule)
}

#[tauri::command]
pub fn sync_schedule_toggle(
  state: tauri::State<'_, StoreState>,
  id: String,
  enabled: bool,
) -> Result<SyncSchedule, String> {
  let mut schedule = state
    .sync_schedule_get(&id)?
    .ok_or_else(|| "找不到该定时任务".to_string())?;
  schedule.enabled = enabled;
  if enabled {
    let next = compute_next_run(&schedule, Utc::now())?;
    if schedule.schedule_kind == "once" && next.is_none() {
      return Err("该单次任务的设定时间已过，请先编辑修改新的未来执行时间后再启用".into());
    }
    schedule.next_run_at = next.map(|dt| dt.to_rfc3339());
  } else {
    schedule.next_run_at = None;
  }
  state.sync_schedule_upsert(&schedule)
}

#[tauri::command]
pub fn sync_schedule_delete(state: tauri::State<'_, StoreState>, id: String) -> Result<(), String> {
  state.sync_schedule_delete(&id)
}

/// 立即测试运行一次自动任务（不影响原周期计划，执行结果写入历史并更新状态）
#[tauri::command]
pub async fn sync_schedule_run_now(
  app: AppHandle,
  state: tauri::State<'_, StoreState>,
  id: String,
) -> Result<SyncReport, String> {
  let schedule = state
    .sync_schedule_get(&id)?
    .ok_or_else(|| "找不到该定时任务".to_string())?;
  let (_, result) = run_schedule_once(Some(&app), &state, schedule, false).await;
  result
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::model::{ConnectionConfig, DbKind, SyncConfig};

  #[test]
  fn interval_daily_weekly_monthly_once_next_run_calculations() {
    let base = Utc::now();

    let interval = SyncSchedule {
      schedule_kind: "interval".into(),
      interval_minutes: Some(15),
      ..Default::default()
    };
    let next = compute_next_run(&interval, base).unwrap().unwrap();
    assert_eq!((next - base).num_minutes(), 15);

    let daily = SyncSchedule {
      schedule_kind: "daily".into(),
      time_of_day: Some("03:15".into()),
      ..Default::default()
    };
    let next_daily = compute_next_run(&daily, base).unwrap().unwrap();
    assert!(next_daily > base);
    assert!(next_daily <= base + Duration::hours(25));

    let weekly = SyncSchedule {
      schedule_kind: "weekly".into(),
      weekdays: vec![1, 3, 5],
      time_of_day: Some("04:00".into()),
      ..Default::default()
    };
    let next_weekly = compute_next_run(&weekly, base).unwrap().unwrap();
    assert!(next_weekly > base);
    let wd = next_weekly.with_timezone(&Local).weekday().number_from_monday() as u8;
    assert!([1, 3, 5].contains(&wd));

    let future_once = SyncSchedule {
      schedule_kind: "once".into(),
      run_at: Some((base + Duration::hours(2)).to_rfc3339()),
      ..Default::default()
    };
    assert!(compute_next_run(&future_once, base).unwrap().is_some());

    let past_once = SyncSchedule {
      schedule_kind: "once".into(),
      run_at: Some((base - Duration::hours(2)).to_rfc3339()),
      ..Default::default()
    };
    assert!(compute_next_run(&past_once, base).unwrap().is_none());
  }

  #[test]
  fn monthly_clamps_day_31_to_february_end() {
    assert_eq!(days_in_month(2026, 2), 28);
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(2026, 4), 30);

    let feb_start = Local.with_ymd_and_hms(2026, 2, 1, 0, 0, 0).unwrap().with_timezone(&Utc);
    let monthly = SyncSchedule {
      schedule_kind: "monthly".into(),
      day_of_month: Some(31),
      time_of_day: Some("08:30".into()),
      ..Default::default()
    };
    let next = compute_next_run(&monthly, feb_start).unwrap().unwrap().with_timezone(&Local);
    assert_eq!(next.year(), 2026);
    assert_eq!(next.month(), 2);
    assert_eq!(next.day(), 28);
  }

  #[test]
  fn scheduled_sync_runs_sqlite_end_to_end_and_respects_destructive_guard() {
    let dir = std::env::temp_dir();
    let tag = uuid::Uuid::new_v4();
    let store_path = dir.join(format!("sched-store-{tag}.db"));
    let src_path = dir.join(format!("sched-src-{tag}.db"));
    let tgt_path = dir.join(format!("sched-tgt-{tag}.db"));

    let src_conn = rusqlite::Connection::open(&src_path).unwrap();
    src_conn
      .execute_batch(
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);
         INSERT INTO users VALUES (1, 'Alice'), (2, 'Bob');",
      )
      .unwrap();
    drop(src_conn);

    let tgt_conn = rusqlite::Connection::open(&tgt_path).unwrap();
    tgt_conn
      .execute_batch(
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);
         INSERT INTO users VALUES (1, 'Alice-Old');",
      )
      .unwrap();
    drop(tgt_conn);

    let store = StoreState::open(&store_path).unwrap();
    let src_cfg = store
      .upsert(&ConnectionConfig {
        name: "源库".into(),
        kind: DbKind::Sqlite,
        database: src_path.to_string_lossy().to_string(),
        ..Default::default()
      })
      .unwrap();
    let tgt_cfg = store
      .upsert(&ConnectionConfig {
        name: "目标库".into(),
        kind: DbKind::Sqlite,
        database: tgt_path.to_string_lossy().to_string(),
        ..Default::default()
      })
      .unwrap();

    // 1. 仅数据增量同步（无破坏性警告），allow_destructive=false 也能正常执行
    let sync_cfg = store
      .sync_upsert(&SyncConfig {
        name: "用户增量".into(),
        source_id: src_cfg.id.clone(),
        target_id: tgt_cfg.id.clone(),
        tables: vec!["users".into()],
        sync_mode: "data".into(),
        truncate_target: false,
        insert_new: true,
        update_changed: true,
        delete_extra: false,
        ..Default::default()
      })
      .unwrap();

    let sched = store
      .sync_schedule_upsert(&SyncSchedule {
        name: "每小时用户同步".into(),
        sync_config_id: sync_cfg.id.clone(),
        enabled: true,
        schedule_kind: "interval".into(),
        interval_minutes: Some(60),
        allow_destructive: false,
        ..Default::default()
      })
      .unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let (updated_sched, outcome) = rt.block_on(run_schedule_once(None, &store, sched, true));
    let report = outcome.expect("scheduled incremental sync should succeed");
    assert_eq!(report.success_tables, 1);
    assert_eq!(report.failed_tables, 0);
    assert_eq!(updated_sched.last_status.as_deref(), Some("ok"));
    assert!(updated_sched.next_run_at.is_some());

    // 确认目标库已更新为 2 行且写入同步历史
    let check_conn = rusqlite::Connection::open(&tgt_path).unwrap();
    let count: i64 = check_conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 2);
    let hist = store.sync_history_list(Some(10)).unwrap();
    assert_eq!(hist.len(), 1);
    assert!(hist[0].config_name.contains("[自动]"));

    // 2. 开启清空目标（高危），若未授权 allow_destructive=false 必须阻断
    let destructive_cfg = store
      .sync_upsert(&SyncConfig {
        name: "清空覆盖".into(),
        source_id: src_cfg.id.clone(),
        target_id: tgt_cfg.id.clone(),
        tables: vec!["users".into()],
        sync_mode: "data".into(),
        truncate_target: true,
        insert_new: true,
        ..Default::default()
      })
      .unwrap();
    let blocked_sched = store
      .sync_schedule_upsert(&SyncSchedule {
        name: "未授权清空任务".into(),
        sync_config_id: destructive_cfg.id.clone(),
        enabled: true,
        schedule_kind: "interval".into(),
        interval_minutes: Some(60),
        allow_destructive: false,
        ..Default::default()
      })
      .unwrap();
    let (blocked_after, blocked_outcome) = rt.block_on(run_schedule_once(None, &store, blocked_sched, true));
    assert!(blocked_outcome.is_err());
    assert_eq!(blocked_after.last_status.as_deref(), Some("error"));

    drop(check_conn);
    let _ = std::fs::remove_file(store_path);
    let _ = std::fs::remove_file(src_path);
    let _ = std::fs::remove_file(tgt_path);
  }
}

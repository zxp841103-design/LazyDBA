// 数据同步自动定时任务面板（对标 Navicat 自动化定时任务）
// 支持：固定间隔（分钟）、每天、每周（多选星期）、每月（指定日）、单次定时；
// 启用状态下由 Rust 后端守护任务按时自动触发并归档到同步历史。
import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CalendarClock,
  CheckCircle2,
  Clock,
  Loader2,
  Pause,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Save,
  Trash2,
  X,
} from "lucide-react";
import { useLocale } from "../i18n/context";
import { backend } from "../services/backend";
import type { ConnectionConfig } from "../types/connection";
import {
  blankSyncSchedule,
  type SyncConfig,
  type SyncReport,
  type SyncSchedule,
  type SyncScheduleKind,
} from "../types/sync";

interface SyncSchedulePanelProps {
  syncConfigs: SyncConfig[];
  connections: ConnectionConfig[];
  schedules: SyncSchedule[];
  busy: boolean;
  /** 从某条同步配置一键打开新建定时弹窗 */
  quickCreateForConfigId: string | null;
  onQuickCreateConsumed: () => void;
  onReload: () => Promise<void>;
  onReportReady: (report: SyncReport, cfg: SyncConfig | null) => void;
  onNotice: (kind: "info" | "error", text: string) => void;
}

const WEEKDAY_LABELS: {
  day: number;
  short: string;
  full: string;
  shortEn: string;
  fullEn: string;
}[] = [
  { day: 1, short: "一", full: "周一", shortEn: "Mon", fullEn: "Mon" },
  { day: 2, short: "二", full: "周二", shortEn: "Tue", fullEn: "Tue" },
  { day: 3, short: "三", full: "周三", shortEn: "Wed", fullEn: "Wed" },
  { day: 4, short: "四", full: "周四", shortEn: "Thu", fullEn: "Thu" },
  { day: 5, short: "五", full: "周五", shortEn: "Fri", fullEn: "Fri" },
  { day: 6, short: "六", full: "周六", shortEn: "Sat", fullEn: "Sat" },
  { day: 7, short: "日", full: "周日", shortEn: "Sun", fullEn: "Sun" },
];

const INTERVAL_PRESETS = [
  { labelZh: "5 分钟", labelEn: "5 min", value: 5 },
  { labelZh: "15 分钟", labelEn: "15 min", value: 15 },
  { labelZh: "30 分钟", labelEn: "30 min", value: 30 },
  { labelZh: "1 小时", labelEn: "1 hr", value: 60 },
  { labelZh: "6 小时", labelEn: "6 hr", value: 360 },
  { labelZh: "12 小时", labelEn: "12 hr", value: 720 },
];

const KIND_OPTIONS: { value: SyncScheduleKind; labelZh: string; labelEn: string }[] = [
  { value: "interval", labelZh: "固定间隔", labelEn: "Interval" },
  { value: "daily", labelZh: "每天", labelEn: "Daily" },
  { value: "weekly", labelZh: "每周", labelEn: "Weekly" },
  { value: "monthly", labelZh: "每月", labelEn: "Monthly" },
  { value: "once", labelZh: "单次定时", labelEn: "Once" },
];

function configHasRiskWarnings(cfg?: SyncConfig): boolean {
  if (!cfg) return false;
  return (
    cfg.syncMode !== "data" ||
    cfg.truncateTarget ||
    !!cfg.deleteExtra ||
    !!cfg.dropExtraColumns
  );
}

function describeSchedule(s: SyncSchedule, locale: string): string {
  const time = s.timeOfDay || "00:00";
  switch (s.scheduleKind) {
    case "interval": {
      const m = s.intervalMinutes ?? 60;
      if (m % 60 === 0 && m >= 60) {
        const hrs = m / 60;
        return locale === "en"
          ? `Every ${hrs} ${hrs === 1 ? "hour" : "hours"}`
          : `每隔 ${hrs} 小时`;
      }
      return locale === "en"
        ? `Every ${m} ${m === 1 ? "minute" : "minutes"}`
        : `每隔 ${m} 分钟`;
    }
    case "daily":
      return locale === "en" ? `Daily at ${time}` : `每天 ${time}`;
    case "weekly": {
      const names = [...s.weekdays]
        .sort((a, b) => a - b)
        .map((d) => {
          const w = WEEKDAY_LABELS.find((item) => item.day === d);
          if (!w) return String(d);
          return locale === "en" ? w.shortEn : w.short;
        });
      return locale === "en"
        ? `Weekly (${names.join(", ")}) at ${time}`
        : `每周${names.join("、")} ${time}`;
    }
    case "monthly":
      return locale === "en"
        ? `Monthly on day ${s.dayOfMonth ?? 1} at ${time}`
        : `每月 ${s.dayOfMonth ?? 1} 号 ${time}`;
    case "once":
      return s.runAt
        ? locale === "en"
          ? `Once · ${s.runAt.replace("T", " ").slice(0, 16)}`
          : `单次 · ${s.runAt.replace("T", " ").slice(0, 16)}`
        : locale === "en"
          ? "One-time"
          : "单次定时";
    default:
      return s.scheduleKind;
  }
}

function formatRelativeTime(iso: string | undefined, locale: string): string {
  if (!iso) return "—";
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  const local = dt.toLocaleString();
  const diffSec = Math.round((dt.getTime() - Date.now()) / 1000);
  if (diffSec < -60) return local;
  if (diffSec <= 0) return locale === "en" ? `${local} (due now)` : `${local}（即将执行）`;
  if (diffSec < 60) return locale === "en" ? `${local} (in ${diffSec}s)` : `${local}（${diffSec} 秒后）`;
  const diffMin = Math.round(diffSec / 60);
  if (diffMin < 60) {
    return locale === "en" ? `${local} (in ~${diffMin} min)` : `${local}（约 ${diffMin} 分钟后）`;
  }
  const diffHour = Math.round(diffMin / 60);
  if (diffHour < 48) {
    return locale === "en" ? `${local} (in ~${diffHour} hr)` : `${local}（约 ${diffHour} 小时后）`;
  }
  const diffDay = Math.round(diffHour / 24);
  return locale === "en" ? `${local} (in ~${diffDay} d)` : `${local}（约 ${diffDay} 天后）`;
}

export default function SyncSchedulePanel({
  syncConfigs,
  connections,
  schedules,
  busy,
  quickCreateForConfigId,
  onQuickCreateConsumed,
  onReload,
  onReportReady,
  onNotice,
}: SyncSchedulePanelProps) {
  const { tr, locale } = useLocale();
  const [modalForm, setModalForm] = useState<SyncSchedule | null>(null);
  const [saving, setSaving] = useState(false);
  const [runningId, setRunningId] = useState<string | null>(null);
  const [formError, setFormError] = useState("");

  const configMap = useMemo(() => {
    const m = new Map<string, SyncConfig>();
    for (const c of syncConfigs) m.set(c.id, c);
    return m;
  }, [syncConfigs]);

  const connNameMap = useMemo(() => {
    const m = new Map<string, string>();
    for (const c of connections) m.set(c.id, c.name || c.kind);
    return m;
  }, [connections]);

  useEffect(() => {
    if (!quickCreateForConfigId) return;
    const cfg = configMap.get(quickCreateForConfigId);
    const defaultName = cfg
      ? locale === "en"
        ? `Schedule · ${cfg.name || "Untitled Sync"}`
        : `定时 · ${cfg.name || "未命名同步"}`
      : tr("定时同步任务", "Scheduled Sync Task");
    setModalForm({
      ...blankSyncSchedule(quickCreateForConfigId, defaultName),
      allowDestructive: false,
    });
    setFormError("");
    onQuickCreateConsumed();
  }, [quickCreateForConfigId, configMap, onQuickCreateConsumed, locale, tr]);

  function openNewModal() {
    const firstId = syncConfigs[0]?.id ?? "";
    const firstCfg = syncConfigs[0];
    setModalForm(
      blankSyncSchedule(
        firstId,
        firstCfg
          ? locale === "en"
            ? `Schedule · ${firstCfg.name || "Untitled Sync"}`
            : `定时 · ${firstCfg.name || "未命名同步"}`
          : "",
      ),
    );
    setFormError("");
  }

  function openEditModal(item: SyncSchedule) {
    setModalForm({
      ...item,
      weekdays: item.weekdays?.length ? [...item.weekdays] : [1, 2, 3, 4, 5],
      intervalMinutes: item.intervalMinutes ?? 60,
      timeOfDay: item.timeOfDay ?? "02:00",
      dayOfMonth: item.dayOfMonth ?? 1,
    });
    setFormError("");
  }

  async function handleSave() {
    if (!modalForm || saving) return;
    const selectedCfg = configMap.get(modalForm.syncConfigId);
    if (!modalForm.name.trim()) {
      setFormError(tr("请输入自动任务名称", "Please enter a schedule name"));
      return;
    }
    if (!modalForm.syncConfigId) {
      setFormError(tr("请选择要定时执行的同步配置", "Please select a sync configuration"));
      return;
    }
    if (configHasRiskWarnings(selectedCfg) && !modalForm.allowDestructive) {
      setFormError(
        tr(
          "所选同步配置包含结构变更或清空/删除操作，请先勾选下方风险授权确认",
          "The selected sync configuration includes schema changes or truncate/delete operations. Please check the risk authorization box below first.",
        ),
      );
      return;
    }
    setSaving(true);
    setFormError("");
    try {
      await backend.syncScheduleUpsert(modalForm);
      setModalForm(null);
      await onReload();
      onNotice(
        "info",
        locale === "en"
          ? `Schedule "${modalForm.name.trim()}" saved`
          : `自动任务「${modalForm.name.trim()}」已保存`,
      );
    } catch (e) {
      setFormError(String(e));
    } finally {
      setSaving(false);
    }
  }

  async function handleToggle(item: SyncSchedule) {
    try {
      const updated = await backend.syncScheduleToggle(item.id, !item.enabled);
      await onReload();
      onNotice(
        "info",
        updated.enabled
          ? locale === "en"
            ? `Enabled schedule "${updated.name}"`
            : `已启用自动任务「${updated.name}」`
          : locale === "en"
            ? `Paused schedule "${updated.name}"`
            : `已暂停自动任务「${updated.name}」`,
      );
    } catch (e) {
      onNotice(
        "error",
        locale === "en" ? `Failed to toggle schedule: ${e}` : `切换任务状态失败: ${e}`,
      );
    }
  }

  async function handleDelete(item: SyncSchedule) {
    if (
      !window.confirm(
        locale === "en"
          ? `Delete scheduled sync task "${item.name}"?`
          : `确认删除自动同步任务「${item.name}」？`,
      )
    ) {
      return;
    }
    try {
      await backend.syncScheduleDelete(item.id);
      await onReload();
      onNotice(
        "info",
        locale === "en" ? `Deleted schedule "${item.name}"` : `已删除自动任务「${item.name}」`,
      );
    } catch (e) {
      onNotice("error", locale === "en" ? `Failed to delete: ${e}` : `删除失败: ${e}`);
    }
  }

  async function handleRunNow(item: SyncSchedule) {
    if (runningId || busy) return;
    setRunningId(item.id);
    try {
      const report = await backend.syncScheduleRunNow(item.id);
      const cfg = configMap.get(item.syncConfigId) ?? null;
      onReportReady(report, cfg);
      await onReload();
      onNotice(
        report.failedTables === 0 ? "info" : "error",
        locale === "en"
          ? `Schedule "${item.name}" finished: ${report.successTables} succeeded, ${report.failedTables} failed`
          : `定时任务「${item.name}」执行完成：成功 ${report.successTables} 张表，失败 ${report.failedTables} 张表`,
      );
    } catch (e) {
      await onReload();
      onNotice(
        "error",
        locale === "en" ? `Failed to run scheduled task: ${e}` : `执行定时任务失败: ${e}`,
      );
    } finally {
      setRunningId(null);
    }
  }

  const activeCount = schedules.filter((s) => s.enabled).length;
  const selectedModalConfig = modalForm ? configMap.get(modalForm.syncConfigId) : undefined;
  const needsRiskAuth = configHasRiskWarnings(selectedModalConfig);

  return (
    <section className="panel sync-schedule-panel">
      <div className="page-head">
        <div>
          <h2 style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <CalendarClock size={18} />
            {tr("自动定时任务", "Scheduled Tasks")}
            {activeCount > 0 && (
              <span className="sync-stat ok">
                {locale === "en" ? `${activeCount} active` : `运行中 ${activeCount}`}
              </span>
            )}
          </h2>
          <p className="muted">
            {tr(
              "按设定的时间与周期在后台自动触发数据同步（应用运行期间每 10 秒检查到期任务，执行结果自动归档至历史记录）。",
              "Automatically triggers data sync in the background on schedule (checks due tasks every 10 seconds while the app is running; results are archived to history).",
            )}
          </p>
        </div>
        <div className="row">
          <button className="btn" onClick={() => void onReload()} disabled={busy || !!runningId}>
            <RefreshCw size={14} />
            {tr("刷新", "Refresh")}
          </button>
          <button
            className="btn primary"
            onClick={openNewModal}
            disabled={busy || syncConfigs.length === 0}
            title={
              syncConfigs.length === 0
                ? tr("请先在上方新建至少一个同步配置", "Create at least one sync configuration above first")
                : tr("新建自动同步任务", "Create scheduled sync task")
            }
          >
            <Plus size={14} />
            {tr("新建自动任务", "New Schedule")}
          </button>
        </div>
      </div>

      {schedules.length === 0 ? (
        <div className="empty" style={{ padding: "26px 16px" }}>
          <CalendarClock size={26} />
          <p>
            {syncConfigs.length === 0
              ? tr(
                  "请先创建并保存一个同步配置，即可为其设定定时自动同步任务。",
                  "Create and save a sync configuration first to set up automated schedules for it.",
                )
              : tr(
                  "还没有设置自动同步任务，点击「新建自动任务」或在同步配置右侧点击时钟图标添加。",
                  "No scheduled sync tasks yet. Click \"New Schedule\" or the clock icon on a sync configuration to add one.",
                )}
          </p>
        </div>
      ) : (
        <div className="conn-list">
          {schedules.map((item) => {
            const cfg = configMap.get(item.syncConfigId);
            const isRunning = item.lastStatus === "running" || runningId === item.id;
            const routeText = cfg
              ? locale === "en"
                ? `${connNameMap.get(cfg.sourceId) ?? "?"} → ${connNameMap.get(cfg.targetId) ?? "?"} (${cfg.tables.length} ${cfg.tables.length === 1 ? "table" : "tables"})`
                : `${connNameMap.get(cfg.sourceId) ?? "?"} → ${connNameMap.get(cfg.targetId) ?? "?"}（${cfg.tables.length} 张表）`
              : tr("关联同步配置已不存在", "Linked sync configuration no longer exists");
            return (
              <div className={`conn-row schedule-row ${item.enabled ? "" : "schedule-paused"}`} key={item.id}>
                <div className="conn-main">
                  <button
                    className={`schedule-switch ${item.enabled ? "on" : ""}`}
                    role="switch"
                    aria-checked={item.enabled}
                    title={
                      item.enabled
                        ? tr("点击暂停自动任务", "Click to pause schedule")
                        : tr("点击启用自动任务", "Click to enable schedule")
                    }
                    disabled={isRunning}
                    onClick={() => void handleToggle(item)}
                  >
                    <span className="schedule-switch-thumb" />
                  </button>
                  <div className="conn-text">
                    <div className="conn-name" style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                      <span>{item.name}</span>
                      <span className="schedule-cycle-badge">
                        <Clock size={11} />
                        {describeSchedule(item, locale)}
                      </span>
                      {isRunning ? (
                        <span className="sync-status sync-status-skip">
                          <Loader2 className="spin" size={11} />
                          {tr("执行中", "Running")}
                        </span>
                      ) : item.lastStatus === "ok" ? (
                        <span className="sync-status sync-status-ok">
                          <CheckCircle2 size={11} />
                          {tr("上次成功", "Last succeeded")}
                        </span>
                      ) : item.lastStatus === "error" ? (
                        <span className="sync-status sync-status-fail">
                          <AlertTriangle size={11} />
                          {tr("上次失败", "Last failed")}
                        </span>
                      ) : !item.enabled ? (
                        <span className="badge-muted">{tr("已暂停", "Paused")}</span>
                      ) : (
                        <span className="badge-info">{tr("待触发", "Pending")}</span>
                      )}
                    </div>
                    <div className="conn-detail">
                      <span>
                        {tr("配置：", "Config: ")}
                        {cfg ? cfg.name : tr("已删除", "Deleted")} · {routeText}
                      </span>
                    </div>
                    <div className="schedule-meta-line">
                      <span>
                        {tr("下次执行：", "Next run: ")}
                        <strong>
                          {item.enabled
                            ? formatRelativeTime(item.nextRunAt, locale)
                            : tr("已暂停", "Paused")}
                        </strong>
                      </span>
                      {item.lastRunAt && (
                        <span>
                          {tr("上次触发：", "Last run: ")}
                          {new Date(item.lastRunAt).toLocaleString()}
                          {item.lastMessage ? ` · ${item.lastMessage}` : ""}
                        </span>
                      )}
                    </div>
                  </div>
                </div>

                <div className="conn-actions">
                  <button
                    className="icon-btn"
                    title={tr("立即执行一次（测试定时任务）", "Run once now (test schedule)")}
                    disabled={busy || isRunning || !cfg}
                    onClick={() => void handleRunNow(item)}
                  >
                    {isRunning ? <Loader2 className="spin" size={15} /> : <Play size={15} />}
                  </button>
                  <button
                    className="icon-btn"
                    title={item.enabled ? tr("暂停", "Pause") : tr("启用", "Enable")}
                    disabled={isRunning}
                    onClick={() => void handleToggle(item)}
                  >
                    {item.enabled ? <Pause size={15} /> : <CalendarClock size={15} />}
                  </button>
                  <button
                    className="icon-btn"
                    title={tr("编辑定时规则", "Edit schedule")}
                    disabled={isRunning}
                    onClick={() => openEditModal(item)}
                  >
                    <Pencil size={15} />
                  </button>
                  <button
                    className="icon-btn danger"
                    title={tr("删除定时任务", "Delete schedule")}
                    disabled={isRunning}
                    onClick={() => void handleDelete(item)}
                  >
                    <Trash2 size={15} />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* ─── 新建 / 编辑自动任务弹窗 ─── */}
      {modalForm && (
        <div className="modal-overlay" onClick={() => !saving && setModalForm(null)}>
          <div
            className="modal-box schedule-modal"
            role="dialog"
            aria-modal="true"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="modal-header">
              <h2>
                <CalendarClock size={17} />
                {modalForm.id
                  ? tr("编辑自动同步任务", "Edit Scheduled Sync Task")
                  : tr("新建自动同步任务", "New Scheduled Sync Task")}
              </h2>
              <button className="icon-btn" disabled={saving} onClick={() => setModalForm(null)}>
                <X size={16} />
              </button>
            </div>

            <div className="modal-body">
              <div className="form-grid">
                <label className="field span-2">
                  {tr("任务名称 *", "Task Name *")}
                  <input
                    autoFocus
                    value={modalForm.name}
                    placeholder={tr("例如：每日凌晨 2 点业务表同步", "e.g., Daily 2:00 AM business table sync")}
                    onChange={(e) => {
                      setModalForm({ ...modalForm, name: e.target.value });
                      setFormError("");
                    }}
                  />
                </label>

                <label className="field span-2">
                  {tr("关联同步配置 *", "Sync Configuration *")}
                  <select
                    value={modalForm.syncConfigId}
                    onChange={(e) => {
                      const nextId = e.target.value;
                      const cfg = configMap.get(nextId);
                      setModalForm((prev) =>
                        prev
                          ? {
                              ...prev,
                              syncConfigId: nextId,
                              name: prev.name.trim()
                                ? prev.name
                                : cfg
                                  ? locale === "en"
                                    ? `Schedule · ${cfg.name}`
                                    : `定时 · ${cfg.name}`
                                  : prev.name,
                            }
                          : prev,
                      );
                      setFormError("");
                    }}
                  >
                    <option value="">{tr("请选择已保存的同步配置", "Select a saved sync configuration")}</option>
                    {syncConfigs.map((c) => (
                      <option key={c.id} value={c.id}>
                        {c.name || tr("未命名", "Untitled")}
                        {locale === "en"
                          ? ` (${connNameMap.get(c.sourceId) ?? "?"} → ${connNameMap.get(c.targetId) ?? "?"} · ${c.tables.length} ${c.tables.length === 1 ? "table" : "tables"})`
                          : `（${connNameMap.get(c.sourceId) ?? "?"} → ${connNameMap.get(c.targetId) ?? "?"} · ${c.tables.length} 张表）`}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              <div className="schedule-kind-section">
                <div className="field-label">{tr("执行周期", "Schedule Frequency")}</div>
                <div className="schedule-kind-tabs">
                  {KIND_OPTIONS.map((opt) => (
                    <button
                      key={opt.value}
                      type="button"
                      className={`schedule-kind-tab ${modalForm.scheduleKind === opt.value ? "active" : ""}`}
                      onClick={() => {
                        setModalForm({ ...modalForm, scheduleKind: opt.value });
                        setFormError("");
                      }}
                    >
                      {locale === "en" ? opt.labelEn : opt.labelZh}
                    </button>
                  ))}
                </div>

                {/* 1. 固定间隔 */}
                {modalForm.scheduleKind === "interval" && (
                  <div className="schedule-rule-box">
                    <div className="schedule-presets">
                      {INTERVAL_PRESETS.map((p) => (
                        <button
                          key={p.value}
                          type="button"
                          className={`btn xs ${(modalForm.intervalMinutes ?? 60) === p.value ? "primary" : ""}`}
                          onClick={() => setModalForm({ ...modalForm, intervalMinutes: p.value })}
                        >
                          {locale === "en" ? p.labelEn : p.labelZh}
                        </button>
                      ))}
                    </div>
                    <label className="field" style={{ marginTop: 8 }}>
                      {tr("自定义间隔（分钟，1 ~ 43200）", "Custom interval (minutes, 1–43200)")}
                      <input
                        type="number"
                        min={1}
                        max={43200}
                        value={modalForm.intervalMinutes ?? 60}
                        onChange={(e) =>
                          setModalForm({
                            ...modalForm,
                            intervalMinutes: Math.max(1, parseInt(e.target.value, 10) || 1),
                          })
                        }
                      />
                    </label>
                  </div>
                )}

                {/* 2. 每天 */}
                {modalForm.scheduleKind === "daily" && (
                  <div className="schedule-rule-box">
                    <label className="field">
                      {tr("每天执行时刻（本地时间）", "Daily execution time (local time)")}
                      <input
                        type="time"
                        value={modalForm.timeOfDay ?? "02:00"}
                        onChange={(e) => setModalForm({ ...modalForm, timeOfDay: e.target.value })}
                      />
                    </label>
                  </div>
                )}

                {/* 3. 每周 */}
                {modalForm.scheduleKind === "weekly" && (
                  <div className="schedule-rule-box">
                    <div className="field-label" style={{ marginBottom: 6 }}>
                      {tr("选择星期（可多选）", "Days of week (multi-select)")}
                    </div>
                    <div className="weekday-picker">
                      {WEEKDAY_LABELS.map((w) => {
                        const checked = modalForm.weekdays.includes(w.day);
                        return (
                          <button
                            key={w.day}
                            type="button"
                            className={`weekday-pill ${checked ? "active" : ""}`}
                            onClick={() => {
                              const next = checked
                                ? modalForm.weekdays.filter((d) => d !== w.day)
                                : [...modalForm.weekdays, w.day].sort((a, b) => a - b);
                              setModalForm({ ...modalForm, weekdays: next });
                            }}
                          >
                            {locale === "en" ? w.fullEn : w.full}
                          </button>
                        );
                      })}
                    </div>
                    <label className="field" style={{ marginTop: 10 }}>
                      {tr("执行时刻（本地时间）", "Execution time (local time)")}
                      <input
                        type="time"
                        value={modalForm.timeOfDay ?? "02:00"}
                        onChange={(e) => setModalForm({ ...modalForm, timeOfDay: e.target.value })}
                      />
                    </label>
                  </div>
                )}

                {/* 4. 每月 */}
                {modalForm.scheduleKind === "monthly" && (
                  <div className="schedule-rule-box">
                    <div className="form-grid">
                      <label className="field">
                        {tr("每月几号（1 ~ 31）", "Day of month (1–31)")}
                        <input
                          type="number"
                          min={1}
                          max={31}
                          value={modalForm.dayOfMonth ?? 1}
                          onChange={(e) =>
                            setModalForm({
                              ...modalForm,
                              dayOfMonth: Math.min(31, Math.max(1, parseInt(e.target.value, 10) || 1)),
                            })
                          }
                        />
                      </label>
                      <label className="field">
                        {tr("执行时刻（本地时间）", "Execution time (local time)")}
                        <input
                          type="time"
                          value={modalForm.timeOfDay ?? "02:00"}
                          onChange={(e) => setModalForm({ ...modalForm, timeOfDay: e.target.value })}
                        />
                      </label>
                    </div>
                    <p className="muted" style={{ fontSize: 11.5, marginTop: 6 }}>
                      {tr(
                        "若设定为 29~31 号，遇到小月或二月时将自动在该月最后一天执行。",
                        "If set to 29–31, shorter months or February will automatically run on the last day of the month.",
                      )}
                    </p>
                  </div>
                )}

                {/* 5. 单次定时 */}
                {modalForm.scheduleKind === "once" && (
                  <div className="schedule-rule-box">
                    <label className="field">
                      {tr(
                        "指定执行日期与时间（本地时间，执行完成后自动停用）",
                        "Run date & time (local time; automatically disabled after execution)",
                      )}
                      <input
                        type="datetime-local"
                        value={(modalForm.runAt ?? "").slice(0, 16)}
                        onChange={(e) => setModalForm({ ...modalForm, runAt: e.target.value })}
                      />
                    </label>
                  </div>
                )}
              </div>

              <div className="schedule-summary-preview">
                <Clock size={14} />
                <span>
                  {tr("计划规则：", "Schedule rule: ")}
                  <strong>{describeSchedule(modalForm, locale)}</strong>
                </span>
              </div>

              <label className="field check-field" style={{ marginTop: 10 }}>
                <input
                  type="checkbox"
                  checked={modalForm.enabled}
                  onChange={(e) => setModalForm({ ...modalForm, enabled: e.target.checked })}
                />
                {tr("保存后立即启用此自动任务", "Enable this scheduled task immediately after saving")}
              </label>

              {needsRiskAuth && (
                <div className="sync-risk-panel" style={{ marginTop: 10 }}>
                  <strong>{tr("无人值守风险授权", "Unattended Execution Risk Authorization")}</strong>
                  <p style={{ margin: "4px 0 8px", fontSize: 12 }}>
                    {locale === "en" ? (
                      <>
                        The selected sync configuration enables{" "}
                        {[
                          selectedModalConfig?.syncMode !== "data" && '"Schema Sync"',
                          selectedModalConfig?.truncateTarget && '"Truncate Target"',
                          selectedModalConfig?.deleteExtra && '"Delete Extra Rows"',
                          selectedModalConfig?.dropExtraColumns && '"Drop Extra Columns"',
                        ]
                          .filter(Boolean)
                          .join(", ")}
                        . Scheduled tasks run unattended in the background—please verify the sync
                        direction and back up the target database.
                      </>
                    ) : (
                      <>
                        所选同步配置启用了
                        {selectedModalConfig?.syncMode !== "data" ? "「结构同步」" : ""}
                        {selectedModalConfig?.truncateTarget ? "「清空目标表」" : ""}
                        {selectedModalConfig?.deleteExtra ? "「删除多余行」" : ""}
                        {selectedModalConfig?.dropExtraColumns ? "「删除多余列」" : ""}
                        。定时任务将在无人值守时自动执行，请务必核对同步方向并做好目标库备份。
                      </>
                    )}
                  </p>
                  <label className="check-field">
                    <input
                      type="checkbox"
                      checked={modalForm.allowDestructive}
                      onChange={(e) => {
                        setModalForm({ ...modalForm, allowDestructive: e.target.checked });
                        setFormError("");
                      }}
                    />
                    {tr(
                      "我已确认方向与风险，授权后台定时任务自动执行",
                      "I have verified the direction and risks, and authorize unattended background execution",
                    )}
                  </label>
                </div>
              )}

              {formError && (
                <p className="group-error" role="alert" style={{ marginTop: 8 }}>
                  {formError}
                </p>
              )}
            </div>

            <div className="modal-footer">
              <button className="btn" disabled={saving} onClick={() => setModalForm(null)}>
                {tr("取消", "Cancel")}
              </button>
              <button className="btn primary" disabled={saving} onClick={() => void handleSave()}>
                <Save size={14} />
                {saving ? tr("保存中…", "Saving…") : tr("保存任务", "Save Task")}
              </button>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}

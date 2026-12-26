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

const WEEKDAY_LABELS: { day: number; short: string; full: string }[] = [
  { day: 1, short: "一", full: "周一" },
  { day: 2, short: "二", full: "周二" },
  { day: 3, short: "三", full: "周三" },
  { day: 4, short: "四", full: "周四" },
  { day: 5, short: "五", full: "周五" },
  { day: 6, short: "六", full: "周六" },
  { day: 7, short: "日", full: "周日" },
];

const INTERVAL_PRESETS = [
  { label: "5 分钟", value: 5 },
  { label: "15 分钟", value: 15 },
  { label: "30 分钟", value: 30 },
  { label: "1 小时", value: 60 },
  { label: "6 小时", value: 360 },
  { label: "12 小时", value: 720 },
];

const KIND_OPTIONS: { value: SyncScheduleKind; label: string }[] = [
  { value: "interval", label: "固定间隔" },
  { value: "daily", label: "每天" },
  { value: "weekly", label: "每周" },
  { value: "monthly", label: "每月" },
  { value: "once", label: "单次定时" },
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

function describeSchedule(s: SyncSchedule): string {
  const time = s.timeOfDay || "00:00";
  switch (s.scheduleKind) {
    case "interval": {
      const m = s.intervalMinutes ?? 60;
      if (m % 60 === 0 && m >= 60) {
        return `每隔 ${m / 60} 小时`;
      }
      return `每隔 ${m} 分钟`;
    }
    case "daily":
      return `每天 ${time}`;
    case "weekly": {
      const names = [...s.weekdays]
        .sort((a, b) => a - b)
        .map((d) => WEEKDAY_LABELS.find((w) => w.day === d)?.short ?? String(d));
      return `每周${names.join("、")} ${time}`;
    }
    case "monthly":
      return `每月 ${s.dayOfMonth ?? 1} 号 ${time}`;
    case "once":
      return s.runAt ? `单次 · ${s.runAt.replace("T", " ").slice(0, 16)}` : "单次定时";
    default:
      return s.scheduleKind;
  }
}

function formatRelativeTime(iso?: string): string {
  if (!iso) return "—";
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  const local = dt.toLocaleString();
  const diffSec = Math.round((dt.getTime() - Date.now()) / 1000);
  if (diffSec < -60) return local;
  if (diffSec <= 0) return `${local}（即将执行）`;
  if (diffSec < 60) return `${local}（${diffSec} 秒后）`;
  const diffMin = Math.round(diffSec / 60);
  if (diffMin < 60) return `${local}（约 ${diffMin} 分钟后）`;
  const diffHour = Math.round(diffMin / 60);
  if (diffHour < 48) return `${local}（约 ${diffHour} 小时后）`;
  const diffDay = Math.round(diffHour / 24);
  return `${local}（约 ${diffDay} 天后）`;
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
    const defaultName = cfg ? `定时 · ${cfg.name || "未命名同步"}` : "定时同步任务";
    setModalForm({
      ...blankSyncSchedule(quickCreateForConfigId, defaultName),
      allowDestructive: false,
    });
    setFormError("");
    onQuickCreateConsumed();
  }, [quickCreateForConfigId, configMap, onQuickCreateConsumed]);

  function openNewModal() {
    const firstId = syncConfigs[0]?.id ?? "";
    const firstCfg = syncConfigs[0];
    setModalForm(
      blankSyncSchedule(firstId, firstCfg ? `定时 · ${firstCfg.name || "未命名同步"}` : ""),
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
      setFormError("请输入自动任务名称");
      return;
    }
    if (!modalForm.syncConfigId) {
      setFormError("请选择要定时执行的同步配置");
      return;
    }
    if (configHasRiskWarnings(selectedCfg) && !modalForm.allowDestructive) {
      setFormError("所选同步配置包含结构变更或清空/删除操作，请先勾选下方风险授权确认");
      return;
    }
    setSaving(true);
    setFormError("");
    try {
      await backend.syncScheduleUpsert(modalForm);
      setModalForm(null);
      await onReload();
      onNotice("info", `自动任务「${modalForm.name.trim()}」已保存`);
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
          ? `已启用自动任务「${updated.name}」`
          : `已暂停自动任务「${updated.name}」`,
      );
    } catch (e) {
      onNotice("error", `切换任务状态失败: ${e}`);
    }
  }

  async function handleDelete(item: SyncSchedule) {
    if (!window.confirm(`确认删除自动同步任务「${item.name}」？`)) return;
    try {
      await backend.syncScheduleDelete(item.id);
      await onReload();
      onNotice("info", `已删除自动任务「${item.name}」`);
    } catch (e) {
      onNotice("error", `删除失败: ${e}`);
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
        `定时任务「${item.name}」执行完成：成功 ${report.successTables} 张表，失败 ${report.failedTables} 张表`,
      );
    } catch (e) {
      await onReload();
      onNotice("error", `执行定时任务失败: ${e}`);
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
            自动定时任务
            {activeCount > 0 && <span className="sync-stat ok">运行中 {activeCount}</span>}
          </h2>
          <p className="muted">
            按设定的时间与周期在后台自动触发数据同步（应用运行期间每 10 秒检查到期任务，执行结果自动归档至历史记录）。
          </p>
        </div>
        <div className="row">
          <button className="btn" onClick={() => void onReload()} disabled={busy || !!runningId}>
            <RefreshCw size={14} />
            刷新
          </button>
          <button
            className="btn primary"
            onClick={openNewModal}
            disabled={busy || syncConfigs.length === 0}
            title={syncConfigs.length === 0 ? "请先在上方新建至少一个同步配置" : "新建自动同步任务"}
          >
            <Plus size={14} />
            新建自动任务
          </button>
        </div>
      </div>

      {schedules.length === 0 ? (
        <div className="empty" style={{ padding: "26px 16px" }}>
          <CalendarClock size={26} />
          <p>
            {syncConfigs.length === 0
              ? "请先创建并保存一个同步配置，即可为其设定定时自动同步任务。"
              : "还没有设置自动同步任务，点击「新建自动任务」或在同步配置右侧点击时钟图标添加。"}
          </p>
        </div>
      ) : (
        <div className="conn-list">
          {schedules.map((item) => {
            const cfg = configMap.get(item.syncConfigId);
            const isRunning = item.lastStatus === "running" || runningId === item.id;
            const routeText = cfg
              ? `${connNameMap.get(cfg.sourceId) ?? "?"} → ${connNameMap.get(cfg.targetId) ?? "?"}（${cfg.tables.length} 张表）`
              : "关联同步配置已不存在";
            return (
              <div className={`conn-row schedule-row ${item.enabled ? "" : "schedule-paused"}`} key={item.id}>
                <div className="conn-main">
                  <button
                    className={`schedule-switch ${item.enabled ? "on" : ""}`}
                    role="switch"
                    aria-checked={item.enabled}
                    title={item.enabled ? "点击暂停自动任务" : "点击启用自动任务"}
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
                        {describeSchedule(item)}
                      </span>
                      {isRunning ? (
                        <span className="sync-status sync-status-skip">
                          <Loader2 className="spin" size={11} />
                          执行中
                        </span>
                      ) : item.lastStatus === "ok" ? (
                        <span className="sync-status sync-status-ok">
                          <CheckCircle2 size={11} />
                          上次成功
                        </span>
                      ) : item.lastStatus === "error" ? (
                        <span className="sync-status sync-status-fail">
                          <AlertTriangle size={11} />
                          上次失败
                        </span>
                      ) : !item.enabled ? (
                        <span className="badge-muted">已暂停</span>
                      ) : (
                        <span className="badge-info">待触发</span>
                      )}
                    </div>
                    <div className="conn-detail">
                      <span>配置：{cfg ? cfg.name : "已删除"} · {routeText}</span>
                    </div>
                    <div className="schedule-meta-line">
                      <span>
                        下次执行：
                        <strong>{item.enabled ? formatRelativeTime(item.nextRunAt) : "已暂停"}</strong>
                      </span>
                      {item.lastRunAt && (
                        <span>
                          上次触发：{new Date(item.lastRunAt).toLocaleString()}
                          {item.lastMessage ? ` · ${item.lastMessage}` : ""}
                        </span>
                      )}
                    </div>
                  </div>
                </div>

                <div className="conn-actions">
                  <button
                    className="icon-btn"
                    title="立即执行一次（测试定时任务）"
                    disabled={busy || isRunning || !cfg}
                    onClick={() => void handleRunNow(item)}
                  >
                    {isRunning ? <Loader2 className="spin" size={15} /> : <Play size={15} />}
                  </button>
                  <button
                    className="icon-btn"
                    title={item.enabled ? "暂停" : "启用"}
                    disabled={isRunning}
                    onClick={() => void handleToggle(item)}
                  >
                    {item.enabled ? <Pause size={15} /> : <CalendarClock size={15} />}
                  </button>
                  <button
                    className="icon-btn"
                    title="编辑定时规则"
                    disabled={isRunning}
                    onClick={() => openEditModal(item)}
                  >
                    <Pencil size={15} />
                  </button>
                  <button
                    className="icon-btn danger"
                    title="删除定时任务"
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
                {modalForm.id ? "编辑自动同步任务" : "新建自动同步任务"}
              </h2>
              <button className="icon-btn" disabled={saving} onClick={() => setModalForm(null)}>
                <X size={16} />
              </button>
            </div>

            <div className="modal-body">
              <div className="form-grid">
                <label className="field span-2">
                  任务名称 *
                  <input
                    autoFocus
                    value={modalForm.name}
                    placeholder="例如：每日凌晨 2 点业务表同步"
                    onChange={(e) => {
                      setModalForm({ ...modalForm, name: e.target.value });
                      setFormError("");
                    }}
                  />
                </label>

                <label className="field span-2">
                  关联同步配置 *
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
                                  ? `定时 · ${cfg.name}`
                                  : prev.name,
                            }
                          : prev,
                      );
                      setFormError("");
                    }}
                  >
                    <option value="">请选择已保存的同步配置</option>
                    {syncConfigs.map((c) => (
                      <option key={c.id} value={c.id}>
                        {c.name || "未命名"}（{connNameMap.get(c.sourceId) ?? "?"} → {connNameMap.get(c.targetId) ?? "?"} · {c.tables.length} 张表）
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              <div className="schedule-kind-section">
                <div className="field-label">执行周期</div>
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
                      {opt.label}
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
                          {p.label}
                        </button>
                      ))}
                    </div>
                    <label className="field" style={{ marginTop: 8 }}>
                      自定义间隔（分钟，1 ~ 43200）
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
                      每天执行时刻（本地时间）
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
                      选择星期（可多选）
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
                            {w.full}
                          </button>
                        );
                      })}
                    </div>
                    <label className="field" style={{ marginTop: 10 }}>
                      执行时刻（本地时间）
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
                        每月几号（1 ~ 31）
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
                        执行时刻（本地时间）
                        <input
                          type="time"
                          value={modalForm.timeOfDay ?? "02:00"}
                          onChange={(e) => setModalForm({ ...modalForm, timeOfDay: e.target.value })}
                        />
                      </label>
                    </div>
                    <p className="muted" style={{ fontSize: 11.5, marginTop: 6 }}>
                      若设定为 29~31 号，遇到小月或二月时将自动在该月最后一天执行。
                    </p>
                  </div>
                )}

                {/* 5. 单次定时 */}
                {modalForm.scheduleKind === "once" && (
                  <div className="schedule-rule-box">
                    <label className="field">
                      指定执行日期与时间（本地时间，执行完成后自动停用）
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
                <span>计划规则：<strong>{describeSchedule(modalForm)}</strong></span>
              </div>

              <label className="field check-field" style={{ marginTop: 10 }}>
                <input
                  type="checkbox"
                  checked={modalForm.enabled}
                  onChange={(e) => setModalForm({ ...modalForm, enabled: e.target.checked })}
                />
                保存后立即启用此自动任务
              </label>

              {needsRiskAuth && (
                <div className="sync-risk-panel" style={{ marginTop: 10 }}>
                  <strong>无人值守风险授权</strong>
                  <p style={{ margin: "4px 0 8px", fontSize: 12 }}>
                    所选同步配置启用了
                    {selectedModalConfig?.syncMode !== "data" ? "「结构同步」" : ""}
                    {selectedModalConfig?.truncateTarget ? "「清空目标表」" : ""}
                    {selectedModalConfig?.deleteExtra ? "「删除多余行」" : ""}
                    {selectedModalConfig?.dropExtraColumns ? "「删除多余列」" : ""}
                    。定时任务将在无人值守时自动执行，请务必核对同步方向并做好目标库备份。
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
                    我已确认方向与风险，授权后台定时任务自动执行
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
                取消
              </button>
              <button className="btn primary" disabled={saving} onClick={() => void handleSave()}>
                <Save size={14} />
                {saving ? "保存中…" : "保存任务"}
              </button>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}

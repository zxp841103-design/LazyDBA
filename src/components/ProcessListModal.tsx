// 实时服务器活动会话监控弹窗（MySQL SHOW FULL PROCESSLIST / PostgreSQL pg_stat_activity + 一键取消查询/终止会话）
import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  OctagonX,
  RefreshCw,
  Search,
  Square,
  X,
} from "lucide-react";
import { backend, type ProcessInfo } from "../services/backend";
import type { ConnectionConfig } from "../types/connection";
import { useLocale } from "../i18n/context";
import { cleanErr } from "../utils/sqlSafety";

interface ProcessListModalProps {
  cfg: ConnectionConfig;
  onClose: () => void;
  onNotice?: (kind: "info" | "error", text: string) => void;
}

function isProcessActive(p: ProcessInfo): boolean {
  const cmd = p.command.toLowerCase();
  const st = p.state.toLowerCase();
  if (cmd === "sleep" || cmd === "daemon") return false;
  if (st === "idle") return false;
  return Boolean(p.sql.trim()) || st === "active" || st.startsWith("idle in transaction");
}

function formatDuration(secs: number): string {
  if (!Number.isFinite(secs) || secs < 0) return "0s";
  if (secs < 1) return `${Math.round(secs * 1000)}ms`;
  if (secs < 60) return `${secs.toFixed(1)}s`;
  const m = Math.floor(secs / 60);
  const s = Math.round(secs % 60);
  if (m < 60) return `${m}m ${s}s`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m`;
}

export default function ProcessListModal({ cfg, onClose, onNotice }: ProcessListModalProps) {
  const { tr, locale } = useLocale();
  const isEn = locale === "en";
  const [items, setItems] = useState<ProcessInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [activeOnly, setActiveOnly] = useState(false);
  const [autoRefreshSecs, setAutoRefreshSecs] = useState<number>(0);
  const [killingId, setKillingId] = useState<string | null>(null);
  const [lastUpdated, setLastUpdated] = useState<string>("");

  const readOnly = cfg.readOnly === true;

  const loadList = useCallback(async (silent = false) => {
    if (!silent) setLoading(true);
    setError(null);
    try {
      const list = await backend.dbProcessList(cfg);
      setItems(list);
      setLastUpdated(new Date().toLocaleTimeString());
    } catch (e) {
      setError(cleanErr(e));
    } finally {
      if (!silent) setLoading(false);
    }
  }, [cfg]);

  useEffect(() => {
    void loadList(false);
  }, [loadList]);

  useEffect(() => {
    if (autoRefreshSecs <= 0) return;
    const timer = window.setInterval(() => {
      void loadList(true);
    }, autoRefreshSecs * 1000);
    return () => window.clearInterval(timer);
  }, [autoRefreshSecs, loadList]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const filtered = useMemo(() => {
    const kw = filter.trim().toLowerCase();
    return items.filter((p) => {
      if (activeOnly && !isProcessActive(p)) return false;
      if (!kw) return true;
      return (
        p.id.toLowerCase().includes(kw) ||
        p.user.toLowerCase().includes(kw) ||
        p.host.toLowerCase().includes(kw) ||
        p.database.toLowerCase().includes(kw) ||
        p.state.toLowerCase().includes(kw) ||
        p.waitEvent.toLowerCase().includes(kw) ||
        p.sql.toLowerCase().includes(kw)
      );
    });
  }, [items, filter, activeOnly]);

  const activeCount = useMemo(() => items.filter(isProcessActive).length, [items]);
  const slowCount = useMemo(
    () => items.filter((p) => isProcessActive(p) && p.durationSecs >= 5).length,
    [items],
  );

  async function handleKill(proc: ProcessInfo, killType: "query" | "session") {
    if (readOnly || killingId) return;
    const actionText =
      killType === "query"
        ? isEn
          ? `cancel the running query for process #${proc.id}`
          : `取消会话 #${proc.id} 当前正在执行的查询`
        : isEn
          ? `TERMINATE session #${proc.id} (will forcibly disconnect client)`
          : `强制终止会话 #${proc.id}（将直接断开客户端连接）`;
    const previewSql = proc.sql.trim() ? `\n\nSQL:\n${proc.sql.trim().slice(0, 260)}` : "";
    const envWarn = cfg.env === "prod" ? (isEn ? "\n\n⚠️ PRODUCTION CONNECTION!" : "\n\n⚠️ 当前为生产环境连接！") : "";
    const confirmed = window.confirm(
      isEn
        ? `Are you sure you want to ${actionText}?${envWarn}${previewSql}`
        : `确认要${actionText}吗？${envWarn}${previewSql}`,
    );
    if (!confirmed) return;

    setKillingId(`${proc.id}:${killType}`);
    try {
      const msg = await backend.dbKillProcess(cfg, proc.id, killType);
      onNotice?.("info", msg);
      await loadList(true);
    } catch (e) {
      const errText = cleanErr(e);
      setError(errText);
      onNotice?.("error", errText);
    } finally {
      setKillingId(null);
    }
  }

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal modal-xl processlist-modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Activity size={16} />
            <h3>
              {tr("实时活动会话监控", "Server Activity & Processlist")}
              <span className="muted" style={{ fontWeight: 400, marginLeft: 8, fontSize: "0.82rem" }}>
                {cfg.name || cfg.host}
                {cfg.database ? ` · ${cfg.database}` : ""}
              </span>
            </h3>
          </div>
          <button className="icon-btn" onClick={onClose} title={tr("关闭 (Esc)", "Close (Esc)")}>
            <X size={16} />
          </button>
        </div>

        <div className="processlist-toolbar">
          <div className="processlist-stats">
            <span className="badge">
              {isEn ? `Total: ${items.length}` : `总会话: ${items.length}`}
            </span>
            <span className="badge badge-active">
              {isEn ? `Active: ${activeCount}` : `活跃查询: ${activeCount}`}
            </span>
            {slowCount > 0 && (
              <span className="badge badge-warn">
                <AlertTriangle size={11} />
                {isEn ? `Slow (≥5s): ${slowCount}` : `慢查询 (≥5s): ${slowCount}`}
              </span>
            )}
            {readOnly && (
              <span className="badge badge-readonly">
                {tr("只读连接（禁止 Kill）", "Read-only (Kill disabled)")}
              </span>
            )}
          </div>

          <div className="processlist-controls">
            <div className="result-search-box">
              <Search size={12} />
              <input
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                placeholder={tr("搜索 SQL / 用户 / 库 / 状态…", "Filter SQL / user / DB / state…")}
              />
              {filter && (
                <button className="icon-btn" onClick={() => setFilter("")}>
                  <X size={11} />
                </button>
              )}
            </div>

            <label className="check-inline">
              <input
                type="checkbox"
                checked={activeOnly}
                onChange={(e) => setActiveOnly(e.target.checked)}
              />
              {tr("仅看活跃", "Active only")}
            </label>

            <select
              className="compact-select"
              value={autoRefreshSecs}
              onChange={(e) => setAutoRefreshSecs(Number(e.target.value))}
              title={tr("自动刷新间隔", "Auto-refresh interval")}
            >
              <option value={0}>{tr("手动刷新", "Manual")}</option>
              <option value={3}>{tr("每 3 秒", "Every 3s")}</option>
              <option value={5}>{tr("每 5 秒", "Every 5s")}</option>
              <option value={10}>{tr("每 10 秒", "Every 10s")}</option>
            </select>

            <button
              className="btn xs"
              onClick={() => void loadList(false)}
              disabled={loading}
            >
              <RefreshCw size={12} className={loading ? "spin" : ""} />
              {tr("刷新", "Refresh")}
            </button>
          </div>
        </div>

        {error && (
          <div className="notice notice-error" style={{ margin: "0 16px 10px" }}>
            <AlertTriangle size={14} />
            <span>{error}</span>
          </div>
        )}

        <div className="table-wrap processlist-table-wrap">
          <table>
            <thead>
              <tr>
                <th style={{ width: 72 }}>ID / PID</th>
                <th style={{ width: 100 }}>{tr("用户", "User")}</th>
                <th style={{ width: 120 }}>{tr("客户端", "Client")}</th>
                <th style={{ width: 100 }}>{tr("数据库", "DB")}</th>
                <th style={{ width: 110 }}>{tr("状态", "State")}</th>
                <th style={{ width: 82 }}>{tr("耗时", "Time")}</th>
                <th>{tr("当前 SQL / 等待事件", "SQL / Wait Event")}</th>
                <th style={{ width: 152 }}>{tr("操作", "Actions")}</th>
              </tr>
            </thead>
            <tbody>
              {filtered.length === 0 ? (
                <tr>
                  <td colSpan={8} style={{ textAlign: "center", padding: "28px 12px" }} className="muted">
                    {loading
                      ? tr("正在加载实时会话…", "Loading server activity…")
                      : tr("暂无匹配的数据库会话", "No matching sessions")}
                  </td>
                </tr>
              ) : (
                filtered.map((p) => {
                  const active = isProcessActive(p);
                  const isVerySlow = active && p.durationSecs >= 30;
                  const isSlow = active && p.durationSecs >= 5 && !isVerySlow;
                  return (
                    <tr
                      key={p.id}
                      className={
                        isVerySlow
                          ? "proc-row-danger"
                          : isSlow
                            ? "proc-row-warn"
                            : p.isSelf
                              ? "proc-row-self"
                              : ""
                      }
                    >
                      <td className="mono">
                        {p.id}
                        {p.isSelf && (
                          <span className="pill-self" title={tr("当前监控连接", "Current monitor session")}>
                            self
                          </span>
                        )}
                      </td>
                      <td className="mono">{p.user || "-"}</td>
                      <td className="mono" title={p.host}>{p.host || "-"}</td>
                      <td className="mono">{p.database || "-"}</td>
                      <td>
                        <span className={`proc-state ${active ? "is-active" : ""}`}>
                          {p.state || p.command || "-"}
                        </span>
                        {p.waitEvent && (
                          <div className="proc-wait mono" title={p.waitEvent}>
                            {p.waitEvent}
                          </div>
                        )}
                      </td>
                      <td className={`mono ${isVerySlow ? "text-danger" : isSlow ? "text-warn" : ""}`}>
                        {formatDuration(p.durationSecs)}
                      </td>
                      <td className="mono proc-sql-cell" title={p.sql}>
                        {p.sql.trim() || <span className="muted">—</span>}
                      </td>
                      <td>
                        <div className="proc-actions">
                          <button
                            className="btn xs"
                            disabled={readOnly || p.isSelf || Boolean(killingId)}
                            onClick={() => void handleKill(p, "query")}
                            title={
                              p.isSelf
                                ? tr("不可中断当前监控连接", "Cannot cancel current session")
                                : tr("仅取消正在运行的 SQL（保留连接）", "Cancel running query only")
                            }
                          >
                            <Square size={11} />
                            {tr("停查询", "Cancel")}
                          </button>
                          <button
                            className="btn xs danger"
                            disabled={readOnly || p.isSelf || Boolean(killingId)}
                            onClick={() => void handleKill(p, "session")}
                            title={
                              p.isSelf
                                ? tr("不可断开当前监控连接", "Cannot terminate current session")
                                : tr("强制断开此客户端会话", "Terminate client session")
                            }
                          >
                            <OctagonX size={11} />
                            Kill
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })
              )}
            </tbody>
          </table>
        </div>

        <div className="modal-foot" style={{ justifyContent: "space-between" }}>
          <span className="muted" style={{ fontSize: "0.78rem" }}>
            {lastUpdated
              ? isEn
                ? `Last updated: ${lastUpdated} · Showing ${filtered.length} of ${items.length}`
                : `最后刷新：${lastUpdated} · 显示 ${filtered.length} / ${items.length} 条会话`
              : ""}
          </span>
          <button className="btn" onClick={onClose}>
            {tr("关闭", "Close")}
          </button>
        </div>
      </div>
    </div>
  );
}

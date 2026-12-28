import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Copy,
  Download,
  Eye,
  Loader2,
  Play,
  Table,
  X,
} from "lucide-react";
import { useLocale } from "../i18n/context";
import type { ConnectionConfig } from "../types/connection";
import type { SyncConfig, SyncPreview } from "../types/sync";

export interface SyncPreviewState {
  config: SyncConfig;
  previews: SyncPreview[];
  loading: boolean;
  progress?: { done: number; total: number; table: string } | null;
  error: string | null;
}

interface SyncPreviewModalProps {
  syncPreview: SyncPreviewState;
  connections: ConnectionConfig[];
  syncConnName: (id: string) => string;
  previewSqlLimit: number;
  setPreviewSqlLimit: React.Dispatch<React.SetStateAction<number>>;
  copiedPreviewTable: string | null;
  syncRiskConfirmed: boolean;
  setSyncRiskConfirmed: (v: boolean) => void;
  busy: boolean;
  onCopySql: (table: string, sqls: string[]) => void;
  onDownloadSql: (table: string, sqls: string[]) => void;
  onClose: () => void;
  onConfirm: () => void;
}

export function SyncPreviewModal({
  syncPreview,
  connections,
  syncConnName,
  previewSqlLimit,
  copiedPreviewTable,
  syncRiskConfirmed,
  setSyncRiskConfirmed,
  busy,
  onCopySql,
  onDownloadSql,
  onClose,
  onConfirm,
}: SyncPreviewModalProps) {
  const { tr, locale } = useLocale();
  const [onlyChanged, setOnlyChanged] = useState(false);
  const [expandedTables, setExpandedTables] = useState<Record<string, boolean>>({});
  const [tableSqlLimits, setTableSqlLimits] = useState<Record<string, number>>({});

  // 每次新预览加载完成时：默认展开有 SQL 变更的表、折叠无变更的表
  useEffect(() => {
    if (syncPreview.loading) return;
    const nextExpanded: Record<string, boolean> = {};
    for (const p of syncPreview.previews) {
      nextExpanded[p.table] = p.allSql.length > 0;
    }
    setExpandedTables(nextExpanded);
    setTableSqlLimits({});
  }, [syncPreview.loading, syncPreview.previews]);

  const stats = useMemo(() => {
    let changedTables = 0;
    let totalSql = 0;
    let totalNew = 0;
    let totalUpdated = 0;
    let totalDeleted = 0;
    for (const p of syncPreview.previews) {
      if (p.allSql.length > 0) changedTables += 1;
      totalSql += p.allSql.length;
      totalNew += p.newRows;
      totalUpdated += p.updatedRows;
      totalDeleted += p.deletedRows;
    }
    return {
      totalTables: syncPreview.previews.length,
      changedTables,
      unchangedTables: syncPreview.previews.length - changedTables,
      totalSql,
      totalNew,
      totalUpdated,
      totalDeleted,
    };
  }, [syncPreview.previews]);

  // 去重合并各表相同的通用提示（例如 20 张表同一条结构同步提示），保留表级高危提示逐条列出
  const groupedWarnings = useMemo(() => {
    const byMsg = new Map<string, string[]>();
    for (const p of syncPreview.previews) {
      for (const w of p.warnings) {
        const list = byMsg.get(w) ?? [];
        list.push(p.table);
        byMsg.set(w, list);
      }
    }
    const items: { key: string; text: string }[] = [];
    for (const [msg, tables] of byMsg.entries()) {
      if (tables.length === 1) {
        items.push({
          key: `${tables[0]}:${msg}`,
          text: locale === "en" ? `${tables[0]}: ${msg}` : `${tables[0]}：${msg}`,
        });
      } else {
        items.push({
          key: `all:${msg}`,
          text: locale === "en" ? `${tables.length} tables: ${msg}` : `共 ${tables.length} 张表：${msg}`,
        });
      }
    }
    return items;
  }, [syncPreview.previews, locale]);

  const visiblePreviews = useMemo(
    () =>
      onlyChanged
        ? syncPreview.previews.filter((p) => p.allSql.length > 0)
        : syncPreview.previews,
    [onlyChanged, syncPreview.previews],
  );

  function toggleTable(table: string) {
    setExpandedTables((prev) => ({ ...prev, [table]: !prev[table] }));
  }

  function setAllExpanded(expanded: boolean) {
    const next: Record<string, boolean> = {};
    for (const p of syncPreview.previews) {
      next[p.table] = expanded;
    }
    setExpandedTables(next);
  }

  function handleDownloadAllSql() {
    const chunks: string[] = [];
    for (const p of syncPreview.previews) {
      if (p.allSql.length === 0) continue;
      chunks.push(`-- ============================================`);
      chunks.push(
        `-- Table: ${p.table} (SQL: ${p.allSql.length}, +${p.newRows} ~${p.updatedRows} -${p.deletedRows})`,
      );
      chunks.push(`-- ============================================`);
      chunks.push(...p.allSql);
      chunks.push("");
    }
    if (chunks.length > 0) {
      onDownloadSql(syncPreview.config.name || "sync_all", chunks);
    }
  }

  return (
    <div className="modal-overlay" onClick={onClose}>
      <div
        className="modal-box sync-preview-modal"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2>
            <Eye size={17} />
            {tr("SQL 预览确认", "SQL Preview & Confirmation")}
          </h2>
          <button className="icon-btn" onClick={onClose}>
            <X size={17} />
          </button>
        </div>

        <div className="modal-body">
          {syncPreview.loading ? (
            <div className="loading-hint">
              <Loader2 className="spin" size={20} />
              {syncPreview.progress && syncPreview.progress.total > 0
                ? locale === "en"
                  ? `Generating SQL preview (${syncPreview.progress.done}/${syncPreview.progress.total})${syncPreview.progress.table ? `: ${syncPreview.progress.table}` : "…"}`
                  : `正在生成 SQL 预览（${syncPreview.progress.done}/${syncPreview.progress.total}）${syncPreview.progress.table ? `：${syncPreview.progress.table}` : "…"}`
                : tr("正在读取表结构并生成 SQL 预览…", "Reading table schemas and generating SQL preview…")}
            </div>
          ) : syncPreview.error ? (
            <div className="notice error">
              <AlertTriangle size={15} />
              {syncPreview.error}
            </div>
          ) : (
            <>
              <p className="modal-desc">
                {tr(
                  "请仔细核对以下 SQL，确认无误后点击「执行同步」。",
                  "Review the SQL statements below carefully, then click \"Run Sync\" to proceed.",
                )}
                {syncPreview.previews.some((p) => p.willCreateTable) && (
                  <span className="badge-muted" style={{ marginLeft: 8 }}>
                    {tr("部分表将在目标库新建", "Some tables will be created in target")}
                  </span>
                )}
              </p>
              <div className="sync-safety-summary">
                <strong>
                  {syncConnName(syncPreview.config.sourceId)} →{" "}
                  {syncConnName(syncPreview.config.targetId)}
                </strong>
                <span>
                  {tr("目标数据库：", "Target database: ")}
                  {syncPreview.config.targetDatabase ||
                    connections.find(
                      (connection) => connection.id === syncPreview.config.targetId,
                    )?.database ||
                    tr("连接默认库", "Connection default")}
                </span>
                <span>
                  {tr(
                    "≤100,000 行采用内存全量比对预览；超过 100,000 行的有主键大表自动切入 Keyset 主键游标流式同步（8 MiB 字节级内存预算）。首张失败后停止后续表。",
                    "Tables ≤100,000 rows use full in-memory diff preview; larger tables with a primary key automatically switch to Keyset streaming sync (8 MiB memory budget). Stops on first failed table.",
                  )}
                </span>
                <span>
                  {tr(
                    "执行前重新校验预览；请在维护窗口操作，校验后的并发写入不受快照保护。",
                    "Preview is re-validated before execution. Run during a maintenance window; concurrent writes after validation are not snapshot-protected.",
                  )}
                </span>
                <strong>
                  {locale === "en"
                    ? `Planned: +${stats.totalNew.toLocaleString()} insert · ~${stats.totalUpdated.toLocaleString()} update · -${stats.totalDeleted.toLocaleString()} delete (${stats.totalSql.toLocaleString()} SQL statements)`
                    : `计划新增 ${stats.totalNew.toLocaleString()} 行 · 更新 ${stats.totalUpdated.toLocaleString()} 行 · 删除 ${stats.totalDeleted.toLocaleString()} 行（共 ${stats.totalSql.toLocaleString()} 条 SQL）`}
                </strong>
              </div>

              {groupedWarnings.length > 0 && (
                <div className="sync-risk-panel" role="alert">
                  <strong>{tr("风险确认 · 请先备份目标数据库", "Risk Confirmation · Back Up Target Database First")}</strong>
                  <ul>
                    {groupedWarnings.map((item) => (
                      <li key={item.key}>{item.text}</li>
                    ))}
                  </ul>
                  <label className="check-field">
                    <input
                      type="checkbox"
                      checked={syncRiskConfirmed}
                      onChange={(event) => setSyncRiskConfirmed(event.target.checked)}
                    />
                    {tr(
                      "我已核对同步方向、目标数据库及上述不可逆风险",
                      "I have verified the sync direction, target database, and the irreversible risks above",
                    )}
                  </label>
                </div>
              )}

              <div className="sync-preview-toolbar">
                <span className="sync-preview-toolbar-summary">
                  {locale === "en" ? (
                    <>
                      {stats.totalTables} {stats.totalTables === 1 ? "table" : "tables"} total:{" "}
                      <strong>{stats.changedTables}</strong> changed, {stats.unchangedTables}{" "}
                      unchanged
                    </>
                  ) : (
                    <>
                      共 {stats.totalTables} 张表：有变更{" "}
                      <strong>{stats.changedTables}</strong> 张，无变更{" "}
                      {stats.unchangedTables} 张
                    </>
                  )}
                </span>
                <div className="sync-preview-toolbar-actions">
                  <button
                    className={`btn xs ${!onlyChanged ? "primary" : ""}`}
                    onClick={() => setOnlyChanged(false)}
                  >
                    {tr("全部表", "All tables")} ({stats.totalTables})
                  </button>
                  <button
                    className={`btn xs ${onlyChanged ? "primary" : ""}`}
                    onClick={() => setOnlyChanged(true)}
                  >
                    {tr("仅看有变更", "Changed only")} ({stats.changedTables})
                  </button>
                  <button className="btn xs" onClick={() => setAllExpanded(true)}>
                    {tr("全部展开", "Expand all")}
                  </button>
                  <button className="btn xs" onClick={() => setAllExpanded(false)}>
                    {tr("全部折叠", "Collapse all")}
                  </button>
                  {stats.totalSql > 0 && (
                    <button className="btn xs" onClick={handleDownloadAllSql}>
                      <Download size={12} />
                      {tr("下载全部 SQL", "Download All SQL")}
                    </button>
                  )}
                </div>
              </div>

              {!syncPreview.previews.some((preview) => preview.allSql.length > 0) && (
                <p className="muted">
                  {tr("没有需要执行的变更，无需同步。", "No changes to apply. Sync is not needed.")}
                </p>
              )}

              <div className="sync-preview-list">
                {visiblePreviews.map((p) => {
                  const totalSql = p.allSql.length;
                  const isExpanded = !!expandedTables[p.table];
                  const displayLimit = tableSqlLimits[p.table] ?? Math.min(previewSqlLimit, 200);
                  const truncated = totalSql > displayLimit;
                  const displaySql = truncated ? p.allSql.slice(0, displayLimit) : p.allSql;
                  const ddlCount = p.allSql.filter((s) => {
                    const up = s.trimStart().toUpperCase();
                    return up.startsWith("CREATE ") || up.startsWith("ALTER ");
                  }).length;

                  return (
                    <div className="sync-preview-item" key={p.table}>
                      <div
                        className="sync-preview-table-head clickable"
                        onClick={() => toggleTable(p.table)}
                      >
                        {isExpanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                        <Table size={13} />
                        <span className="mono">{p.table}</span>
                        <span className="badge-muted">
                          {p.willCreateTable ? tr("将新建", "New") : tr("已存在", "Existing")}
                        </span>
                        {!p.willCreateTable && (
                          <span className="badge-muted">
                            {locale === "en"
                              ? `Target ${p.targetRowCount.toLocaleString()} rows`
                              : `存量 ${p.targetRowCount.toLocaleString()} 行`}
                          </span>
                        )}
                        <span className="badge-muted">
                          {locale === "en"
                            ? `Source ${p.sourceRowCount.toLocaleString()} rows`
                            : `源 ${p.sourceRowCount.toLocaleString()} 行`}
                        </span>
                        {totalSql === 0 ? (
                          <span className="badge-muted">{tr("无变更", "Unchanged")}</span>
                        ) : (
                          <span className="sync-preview-head-stats">
                            {ddlCount > 0 && (
                              <span className="sync-preview-chip ddl">DDL {ddlCount}</span>
                            )}
                            {p.newRows > 0 && (
                              <span className="sync-preview-chip ins">
                                +{p.newRows.toLocaleString()}
                              </span>
                            )}
                            {p.updatedRows > 0 && (
                              <span className="sync-preview-chip upd">
                                ~{p.updatedRows.toLocaleString()}
                              </span>
                            )}
                            {p.deletedRows > 0 && (
                              <span className="sync-preview-chip del">
                                −{p.deletedRows.toLocaleString()}
                              </span>
                            )}
                            <span className="badge-muted">
                              {locale === "en" ? `${totalSql} SQL` : `${totalSql} 条 SQL`}
                            </span>
                          </span>
                        )}
                        <span
                          style={{ marginLeft: "auto", display: "flex", gap: 4 }}
                          onClick={(e) => e.stopPropagation()}
                        >
                          <button
                            className="icon-btn"
                            title={tr("复制该表全量 SQL", "Copy all SQL for this table")}
                            disabled={totalSql === 0}
                            onClick={() => onCopySql(p.table, p.allSql)}
                          >
                            {copiedPreviewTable === p.table ? (
                              <CheckCircle2 size={13} />
                            ) : (
                              <Copy size={13} />
                            )}
                          </button>
                          <button
                            className="icon-btn"
                            title={tr("下载该表全量 SQL（.sql）", "Download all SQL for this table (.sql)")}
                            disabled={totalSql === 0}
                            onClick={() => onDownloadSql(p.table, p.allSql)}
                          >
                            <Download size={13} />
                          </button>
                        </span>
                      </div>

                      {isExpanded && (
                        <div className="sync-preview-sql">
                          {totalSql === 0 ? (
                            <div className="muted" style={{ fontSize: 12, padding: "4px 2px" }}>
                              {locale === "en"
                                ? `Schema and data are identical (${p.unchangedRows.toLocaleString()} unchanged rows). This table will be skipped.`
                                : `结构与数据完全一致（未变 ${p.unchangedRows.toLocaleString()} 行），执行时将跳过该表。`}
                            </div>
                          ) : (
                            <>
                              {(p.newRows > 0 ||
                                p.updatedRows > 0 ||
                                p.deletedRows > 0 ||
                                p.unchangedRows > 0) && (
                                <div className="sync-preview-stats">
                                  {p.newRows > 0 && (
                                    <span className="sync-preview-chip ins">
                                      {locale === "en"
                                        ? `+Insert ${p.newRows.toLocaleString()} rows`
                                        : `+新增 ${p.newRows.toLocaleString()} 行`}
                                    </span>
                                  )}
                                  {p.updatedRows > 0 && (
                                    <span className="sync-preview-chip upd">
                                      {locale === "en"
                                        ? `~Update ${p.updatedRows.toLocaleString()} rows`
                                        : `~更新 ${p.updatedRows.toLocaleString()} 行`}
                                    </span>
                                  )}
                                  {p.deletedRows > 0 && (
                                    <span className="sync-preview-chip del">
                                      {locale === "en"
                                        ? `−Delete ${p.deletedRows.toLocaleString()} rows`
                                        : `−删除 ${p.deletedRows.toLocaleString()} 行`}
                                    </span>
                                  )}
                                  {p.unchangedRows > 0 && (
                                    <span className="muted">
                                      {locale === "en"
                                        ? `Unchanged ${p.unchangedRows.toLocaleString()} rows`
                                        : `未变 ${p.unchangedRows.toLocaleString()} 行`}
                                    </span>
                                  )}
                                  {p.streaming && (
                                    <span className="badge badge-active" title={tr("大表 Keyset 主键游标流式同步（预览仅展示前 120 条示例 SQL，执行时流式写入全部数据）", "Large-table Keyset streaming sync (preview shows first 120 sample SQL statements; execution streams all rows within memory budget)")}>
                                      {tr("Keyset 流式大表", "Keyset Streaming")}
                                    </span>
                                  )}
                                </div>
                              )}
                              {displaySql.map((sql, i) => {
                                const cls = sql.startsWith("DELETE")
                                  ? "truncate-sql"
                                  : sql.startsWith("UPDATE")
                                  ? "update-sql"
                                  : sql.startsWith("INSERT")
                                  ? "insert-sql"
                                  : "";
                                return (
                                  <div className={`sql-line ${cls}`.trim()} key={i}>
                                    <pre>{sql}</pre>
                                  </div>
                                );
                              })}
                              {truncated && (
                                <div className="sync-preview-more">
                                  <span>
                                    {locale === "en"
                                      ? `Showing ${displaySql.length.toLocaleString()} / ${totalSql.toLocaleString()} SQL statements`
                                      : `当前表已显示 ${displaySql.length.toLocaleString()} / ${totalSql.toLocaleString()} 条 SQL`}
                                  </span>
                                  <button
                                    className="btn xs"
                                    onClick={() =>
                                      setTableSqlLimits((prev) => ({
                                        ...prev,
                                        [p.table]: displayLimit + 500,
                                      }))
                                    }
                                  >
                                    {tr("再加载 500 条", "Load 500 more")}
                                  </button>
                                  <button
                                    className="btn xs"
                                    onClick={() =>
                                      setTableSqlLimits((prev) => ({
                                        ...prev,
                                        [p.table]: totalSql,
                                      }))
                                    }
                                  >
                                    {locale === "en"
                                      ? `Show all (${totalSql})`
                                      : `显示该表全部 (${totalSql})`}
                                  </button>
                                  <button
                                    className="btn xs"
                                    onClick={() => onDownloadSql(p.table, p.allSql)}
                                  >
                                    {tr("下载完整 SQL", "Download full SQL")}
                                  </button>
                                </div>
                              )}
                            </>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            </>
          )}
        </div>

        <div className="modal-footer">
          <button className="btn" onClick={onClose}>
            {tr("取消", "Cancel")}
          </button>
          <button
            className="btn primary"
            onClick={onConfirm}
            disabled={
              busy ||
              syncPreview.loading ||
              !!syncPreview.error ||
              !syncPreview.previews.some((preview) => preview.allSql.length > 0) ||
              (syncPreview.previews.some((preview) => preview.warnings.length > 0) &&
                !syncRiskConfirmed)
            }
          >
            <Play size={15} />
            {tr("执行同步", "Run Sync")}
          </button>
        </div>
      </div>
    </div>
  );
}

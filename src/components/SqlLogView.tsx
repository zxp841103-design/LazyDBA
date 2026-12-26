import { CornerDownLeft, Database, Download, FileText, ShieldCheck, Trash2 } from "lucide-react";
import type { AuditLogBucket } from "../services/backend";
import type { Locale } from "../i18n";

export interface SqlLogEntry {
  id: string;
  connId?: string;
  timestamp: Date;
  connectionName: string;
  dbKind: string;
  database?: string;
  action?: string;
  sql: string;
  success: boolean;
  rowCount?: number;
  durationMs?: number;
  error?: string;
}

const ACTION_OPTIONS = [
  { key: "all", zh: "全部操作", en: "All" },
  { key: "query", zh: "查询", en: "Query" },
  { key: "write", zh: "写入", en: "Write" },
  { key: "ddl", zh: "结构 DDL", en: "DDL" },
  { key: "sync", zh: "同步", en: "Sync" },
  { key: "import", zh: "导入", en: "Import" },
  { key: "export", zh: "导出", en: "Export" },
  { key: "maintenance", zh: "维护", en: "Maint" },
] as const;

function actionLabel(action: string | undefined, locale: Locale): string {
  const found = ACTION_OPTIONS.find((o) => o.key === (action ?? "query").toLowerCase());
  if (found) return locale === "en" ? found.en : found.zh;
  return action || (locale === "en" ? "Query" : "查询");
}

interface Props {
  entries: SqlLogEntry[];
  buckets: AuditLogBucket[];
  selectedBucketKey: string;
  onSelectBucket: (key: string) => void;
  actionFilter: string;
  onActionFilterChange: (action: string) => void;
  filter: string;
  onFilterChange: (val: string) => void;
  onClear: (scope: "selected" | "all") => void;
  onExport?: (format: "jsonl" | "csv") => void;
  onLoadToEditor?: (sql: string) => void;
  locale?: Locale;
}

export function auditBucketKey(connId: string, database: string): string {
  return `${connId}:::${database}`;
}

export default function SqlLogView({
  entries,
  buckets,
  selectedBucketKey,
  onSelectBucket,
  actionFilter,
  onActionFilterChange,
  filter,
  onFilterChange,
  onClear,
  onExport,
  onLoadToEditor,
  locale = "zh",
}: Props) {
  const isEn = locale === "en";
  const activeBucket = buckets.find(
    (b) => auditBucketKey(b.connId, b.database) === selectedBucketKey,
  );

  const filtered = entries.filter((e) => {
    if (selectedBucketKey !== "all") {
      if (auditBucketKey(e.connId ?? "", e.database ?? "") !== selectedBucketKey) {
        return false;
      }
    }
    if (actionFilter !== "all") {
      if ((e.action ?? "query").toLowerCase() !== actionFilter) {
        return false;
      }
    }
    if (!filter.trim()) return true;
    const q = filter.toLowerCase();
    return (
      e.sql.toLowerCase().includes(q) ||
      e.connectionName.toLowerCase().includes(q) ||
      (e.database ?? "").toLowerCase().includes(q) ||
      (e.error ?? "").toLowerCase().includes(q)
    );
  });

  return (
    <section className="panel sqllog-panel">
      <div className="page-head">
        <div>
          <h2>{isEn ? "Per-Database Audit Logs" : "分库本地审计日志"}</h2>
          <p className="muted">
            <ShieldCheck size={13} style={{ verticalAlign: "-2px", marginRight: 4 }} />
            {isEn
              ? `${filtered.length} / ${entries.length} records · Passwords auto-redacted · Persisted per database as JSONL.`
              : `共 ${filtered.length} / ${entries.length} 条记录 · 已自动脱敏凭据字面量 · 按「连接 / 数据库」独立落盘 JSONL。`}
          </p>
        </div>
        <div className="row" style={{ flexWrap: "wrap" }}>
          <input
            type="text"
            className="sqllog-filter"
            placeholder={isEn ? "Filter SQL / connection / database / error…" : "筛选 SQL / 连接 / 库名 / 错误…"}
            value={filter}
            onChange={(e) => onFilterChange(e.target.value)}
          />
          {onExport && (
            <>
              <button
                className="btn"
                onClick={() => onExport("jsonl")}
                disabled={filtered.length === 0}
                title={isEn ? "Export current view as JSONL" : "导出当前范围审计日志为 JSONL"}
              >
                <Download size={14} />
                JSONL
              </button>
              <button
                className="btn"
                onClick={() => onExport("csv")}
                disabled={filtered.length === 0}
                title={isEn ? "Export current view as CSV" : "导出当前范围审计日志为 CSV"}
              >
                <Download size={14} />
                CSV
              </button>
            </>
          )}
          {selectedBucketKey !== "all" && (
            <button
              className="btn"
              onClick={() => onClear("selected")}
              disabled={filtered.length === 0}
            >
              <Trash2 size={14} />
              {isEn ? "Clear This DB" : "清空当前库"}
            </button>
          )}
          <button
            className="btn"
            onClick={() => onClear("all")}
            disabled={entries.length === 0}
          >
            <Trash2 size={14} />
            {isEn ? "Clear All" : "清空全部"}
          </button>
        </div>
      </div>

      {/* 分库选择 + 操作类型筛选栏 */}
      <div className="audit-toolbar">
        <div className="audit-buckets">
          <button
            type="button"
            className={`audit-bucket-chip ${selectedBucketKey === "all" ? "active" : ""}`}
            onClick={() => onSelectBucket("all")}
          >
            <Database size={12} />
            <span>{isEn ? "All Databases" : "全部数据库"}</span>
            <span className="audit-bucket-count">{entries.length}</span>
          </button>
          {buckets.map((b) => {
            const key = auditBucketKey(b.connId, b.database);
            const active = selectedBucketKey === key;
            return (
              <button
                type="button"
                key={key}
                className={`audit-bucket-chip ${active ? "active" : ""}`}
                onClick={() => onSelectBucket(key)}
                title={b.filePath}
              >
                {b.dbKind && <span className={`db-dot ${b.dbKind}`} />}
                <span>
                  {b.connName || b.connId || "—"}
                  {b.database ? ` / ${b.database}` : ""}
                </span>
                <span className="audit-bucket-count">{b.count}</span>
              </button>
            );
          })}
        </div>

        <div className="audit-actions">
          {ACTION_OPTIONS.map((opt) => (
            <button
              type="button"
              key={opt.key}
              className={`audit-action-chip ${actionFilter === opt.key ? "active" : ""}`}
              onClick={() => onActionFilterChange(opt.key)}
            >
              {isEn ? opt.en : opt.zh}
            </button>
          ))}
        </div>

        {activeBucket && (
          <div className="audit-file-hint muted">
            {isEn ? "Local audit file: " : "本库审计文件："}
            <code>{activeBucket.filePath}</code>
          </div>
        )}
      </div>

      {filtered.length === 0 ? (
        <div className="empty">
          <FileText size={28} />
          <p>
            {filter || selectedBucketKey !== "all" || actionFilter !== "all"
              ? isEn
                ? "No matching audit records"
                : "当前筛选条件下没有匹配的审计记录"
              : isEn
                ? "No audit records yet. Operations will be logged automatically per database."
                : "还没有审计日志记录，执行查询、修改、同步或导入导出后会自动分库记录。"}
          </p>
        </div>
      ) : (
        <div className="sqllog-list">
          {filtered.map((entry) => (
            <div key={entry.id} className={`sqllog-entry ${entry.success ? "ok" : "fail"}`}>
              <div className="sqllog-entry-head">
                <span className="sqllog-time">{entry.timestamp.toLocaleString()}</span>
                <span className="sqllog-conn">
                  {entry.connectionName}
                  {entry.database ? ` · ${entry.database}` : ""}
                </span>
                <span className={`audit-action-badge action-${(entry.action ?? "query").toLowerCase()}`}>
                  {actionLabel(entry.action, locale)}
                </span>
                <span className={`sqllog-status ${entry.success ? "ok" : "fail"}`}>
                  {entry.success ? (isEn ? "OK" : "成功") : isEn ? "FAIL" : "失败"}
                </span>
                {entry.durationMs !== undefined && (
                  <span className="sqllog-meta">{entry.durationMs} ms</span>
                )}
                {entry.rowCount !== undefined && (
                  <span className="sqllog-meta">
                    {entry.rowCount} {isEn ? "rows" : "行"}
                  </span>
                )}
                {onLoadToEditor && (
                  <button
                    className="btn xs"
                    style={{ marginLeft: "auto" }}
                    title={isEn ? "Load into SQL editor" : "载入该 SQL 到当前工作台编辑器"}
                    onClick={() => onLoadToEditor(entry.sql)}
                  >
                    <CornerDownLeft size={12} />
                    {isEn ? "Load" : "载入编辑器"}
                  </button>
                )}
              </div>
              <pre className="sqllog-sql">{entry.sql}</pre>
              {entry.error && <div className="sqllog-error">{entry.error}</div>}
            </div>
          ))}
        </div>
      )}
    </section>
  );
}

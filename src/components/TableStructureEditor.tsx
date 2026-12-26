import { useEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  Code2,
  Columns,
  Copy,
  Eye,
  Key,
  Link2,
  Loader2,
  Plus,
  RefreshCw,
  Save,
  SquareTerminal,
  Trash2,
  Undo2,
  X,
} from "lucide-react";
import { backend, type ColumnInfo, type IndexInfo, type TableDetail } from "../services/backend";
import { isMysqlCompatible, supportsRelationalEdit, type ConnectionConfig } from "../types/connection";
import { quoteIdent } from "../utils/sqlFormat";

export interface StructureColumn extends ColumnInfo {
  draftId: string;
  original?: ColumnInfo;
  removed?: boolean;
}

export type StructureSubTab = "columns" | "indexes" | "foreignKeys" | "ddl";

interface Props {
  cfg: ConnectionConfig;
  detail: TableDetail;
  draft?: StructureColumn[];
  initialSubTab?: StructureSubTab;
  onDraft: (columns: StructureColumn[] | undefined) => void;
  onReload: () => Promise<void>;
  onLog: (sql: string, success: boolean, error?: string) => void;
  onLoadSql?: (sql: string) => void;
  operation?: "saving" | "refresh";
  onOperation: (operation: "saving" | "refresh" | undefined) => void;
}

function tableTargetSql(cfg: ConnectionConfig, detail: TableDetail): string {
  const schema = detail.table.schema;
  const rawName =
    isMysqlCompatible(cfg.kind) && !cfg.database.trim() && schema && detail.table.name.startsWith(`${schema}.`)
      ? detail.table.name.slice(schema.length + 1)
      : detail.table.name;
  return schema && cfg.kind !== "sqlite"
    ? `${quoteIdent(cfg.kind, schema)}.${quoteIdent(cfg.kind, rawName)}`
    : quoteIdent(cfg.kind, rawName);
}

function statementsFor(cfg: ConnectionConfig, detail: TableDetail, columns: StructureColumn[]): string[] {
  const quote = (name: string) => quoteIdent(cfg.kind, name);
  const table = tableTargetSql(cfg, detail);
  const live = columns.filter((column) => !column.removed);
  if (!live.length) throw new Error("至少保留一个字段。");
  const names = new Set<string>();
  for (const column of live) {
    if (!column.name.trim() || !column.dataType.trim()) throw new Error("字段名称和类型不能为空。");
    const name = cfg.kind === "postgres" ? column.name : column.name.toLowerCase();
    if (names.has(name)) throw new Error(`字段名称重复：${column.name}`);
    names.add(name);
  }
  const statements: string[] = [];
  for (const column of columns) {
    const original = column.original;
    const alter = `ALTER TABLE ${table}`;
    if (column.removed) {
      if (original) statements.push(`${alter} DROP COLUMN ${quote(original.name)};`);
      continue;
    }
    if (!original) {
      statements.push(
        `${alter} ADD COLUMN ${quote(column.name)} ${column.dataType}${column.nullable ? "" : " NOT NULL"}${column.defaultValue?.trim() ? ` DEFAULT ${column.defaultValue.trim()}` : ""};`,
      );
      continue;
    }
    const name = quote(original.name);
    if (cfg.kind === "postgres") {
      if (column.dataType !== original.dataType) statements.push(`${alter} ALTER COLUMN ${name} TYPE ${column.dataType};`);
      if (column.nullable !== original.nullable) statements.push(`${alter} ALTER COLUMN ${name} ${column.nullable ? "DROP" : "SET"} NOT NULL;`);
    } else if (column.dataType !== original.dataType || column.nullable !== original.nullable) {
      throw new Error("此数据库的已有字段不支持在此直接修改类型和可空属性，请使用 SQL 编辑器。");
    }
    if ((column.defaultValue ?? "") !== (original.defaultValue ?? "")) {
      if (cfg.kind === "sqlite") throw new Error("SQLite 不支持直接修改已有字段默认值。");
      statements.push(
        `${alter} ALTER COLUMN ${name} ${column.defaultValue?.trim() ? `SET DEFAULT ${column.defaultValue.trim()}` : "DROP DEFAULT"};`,
      );
    }
    if (column.name !== original.name) {
      if (columns.some((other) => other.original?.name === column.name && other.draftId !== column.draftId))
        throw new Error("不能直接使用其他已有字段的名称，请分步重命名。");
      statements.push(`${alter} RENAME COLUMN ${name} TO ${quote(column.name)};`);
    }
  }
  return statements;
}

export default function TableStructureEditor({
  cfg,
  detail,
  draft,
  initialSubTab = "columns",
  onDraft,
  onReload,
  onLog,
  onLoadSql,
  operation,
  onOperation,
}: Props) {
  const [subTab, setSubTab] = useState<StructureSubTab>(initialSubTab);
  const [preview, setPreview] = useState<string[] | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const [error, setError] = useState("");
  const previewRef = useRef<HTMLDivElement>(null);

  // DDL 视图状态
  const [ddlText, setDdlText] = useState<string | null>(null);
  const [ddlLoading, setDdlLoading] = useState(false);
  const [ddlError, setDdlError] = useState("");
  const [ddlCopied, setDdlCopied] = useState(false);

  // 新增索引弹窗状态
  const [newIndexOpen, setNewIndexOpen] = useState(false);
  const [indexName, setIndexName] = useState("");
  const [indexUnique, setIndexUnique] = useState(false);
  const [indexCols, setIndexCols] = useState<string[]>([]);
  const [indexBusy, setIndexBusy] = useState(false);
  const [indexError, setIndexError] = useState("");

  useEffect(() => {
    setSubTab(initialSubTab);
  }, [initialSubTab, detail.table.name]);

  useEffect(() => {
    setDdlText(null);
    setDdlError("");
  }, [detail.table.name, cfg.database]);

  async function loadDdl() {
    if (cfg.kind === "redis") return;
    setDdlLoading(true);
    setDdlError("");
    try {
      const ddl = await backend.dbTableDdl(cfg, detail.table.name);
      setDdlText(ddl);
    } catch (e) {
      setDdlError(String(e));
    } finally {
      setDdlLoading(false);
    }
  }

  useEffect(() => {
    if (subTab === "ddl" && ddlText === null && !ddlLoading && !ddlError && cfg.kind !== "redis") {
      void loadDdl();
    }
  }, [subTab, ddlText, ddlLoading, ddlError, cfg.kind]);

  const saving = operation === "saving";
  const requiresRefresh = operation === "refresh";

  useEffect(() => {
    if (!preview) return;
    const previous = document.activeElement as HTMLElement | null;
    previewRef.current?.querySelector<HTMLInputElement>('input[type="checkbox"]')?.focus();
    return () => previous?.focus();
  }, [!!preview]);

  const columns: StructureColumn[] =
    draft ?? detail.columns.map((column, index) => ({ ...column, draftId: String(index), original: column }));
  const readOnly =
    !!cfg.readOnly ||
    !supportsRelationalEdit(cfg.kind) ||
    detail.table.tableType.toUpperCase().includes("VIEW");
  let statements: string[] = [];
  let validation = "";
  if (!readOnly) {
    try {
      statements = statementsFor(cfg, detail, columns);
    } catch (issue) {
      validation = String(issue).replace(/^Error: /, "");
    }
  }

  const change = (id: string, patch: Partial<StructureColumn>) => {
    onDraft(columns.map((column) => (column.draftId === id ? { ...column, ...patch } : column)));
    setError("");
  };

  const reload = async () => {
    onOperation("saving");
    try {
      await onReload();
      onDraft(undefined);
      onOperation(undefined);
      setError("");
      setDdlText(null);
    } catch (issue) {
      setError(`刷新失败：${issue}`);
      onOperation("refresh");
    }
  };

  const apply = async () => {
    if (!preview || !confirmed || saving || requiresRefresh) return;
    onOperation("saving");
    setError("");
    try {
      await backend.dbApplyStructure(cfg, preview);
      onLog(preview.join("\n"), true);
    } catch (issue) {
      onLog(preview.join("\n"), false, String(issue));
      setError(String(issue));
      onOperation("refresh");
      setPreview(null);
      return;
    }
    setPreview(null);
    onDraft(undefined);
    setDdlText(null);
    try {
      await onReload();
      onOperation(undefined);
    } catch (issue) {
      setError(`变更已保存，但刷新失败，请勿重复执行：${issue}`);
      onOperation("refresh");
    }
  };

  function buildCreateIndexSql(): string {
    const tbl = tableTargetSql(cfg, detail);
    const name = indexName.trim();
    const colsSql = indexCols.map((c) => quoteIdent(cfg.kind, c)).join(", ");
    const uniq = indexUnique ? "UNIQUE " : "";
    return `CREATE ${uniq}INDEX ${quoteIdent(cfg.kind, name)} ON ${tbl} (${colsSql});`;
  }

  async function handleCreateIndex() {
    if (!indexName.trim() || indexCols.length === 0 || indexBusy) return;
    const sql = buildCreateIndexSql();
    setIndexBusy(true);
    setIndexError("");
    try {
      await backend.dbExecDdl(cfg, [sql]);
      onLog(sql, true);
      setNewIndexOpen(false);
      setIndexName("");
      setIndexCols([]);
      setIndexUnique(false);
      setDdlText(null);
      await onReload();
    } catch (e) {
      const msg = String(e);
      onLog(sql, false, msg);
      setIndexError(msg);
    } finally {
      setIndexBusy(false);
    }
  }

  async function handleDropIndex(idx: IndexInfo) {
    if (readOnly || idx.isPrimary || indexBusy) return;
    const tbl = tableTargetSql(cfg, detail);
    const qIdx = quoteIdent(cfg.kind, idx.name);
    const sql =
      isMysqlCompatible(cfg.kind)
        ? `ALTER TABLE ${tbl} DROP INDEX ${qIdx};`
        : cfg.kind === "postgres" && detail.table.schema
          ? `DROP INDEX ${quoteIdent("postgres", detail.table.schema)}.${qIdx};`
          : `DROP INDEX ${qIdx};`;
    if (!window.confirm(`确认删除索引「${idx.name}」？\n\n将执行：\n${sql}`)) return;
    setIndexBusy(true);
    setIndexError("");
    try {
      await backend.dbExecDdl(cfg, [sql]);
      onLog(sql, true);
      setDdlText(null);
      await onReload();
    } catch (e) {
      const msg = String(e);
      onLog(sql, false, msg);
      setIndexError(msg);
    } finally {
      setIndexBusy(false);
    }
  }

  const foreignKeys = detail.foreignKeys ?? [];

  return (
    <div className="structure-editor">
      {/* Navicat 风格子标签栏：字段 / 索引 / 外键 / DDL */}
      <div className="structure-subtabs">
        <button
          className={`structure-subtab ${subTab === "columns" ? "active" : ""}`}
          onClick={() => setSubTab("columns")}
        >
          <Columns size={13} />
          字段
          <span className="tab-badge">{columns.filter((c) => !c.removed).length}</span>
        </button>
        <button
          className={`structure-subtab ${subTab === "indexes" ? "active" : ""}`}
          onClick={() => setSubTab("indexes")}
        >
          <Key size={13} />
          索引
          <span className="tab-badge">{detail.indexes.length}</span>
        </button>
        <button
          className={`structure-subtab ${subTab === "foreignKeys" ? "active" : ""}`}
          onClick={() => setSubTab("foreignKeys")}
        >
          <Link2 size={13} />
          外键
          <span className="tab-badge">{foreignKeys.length}</span>
        </button>
        {cfg.kind !== "redis" && (
          <button
            className={`structure-subtab ${subTab === "ddl" ? "active" : ""}`}
            onClick={() => setSubTab("ddl")}
          >
            <Code2 size={13} />
            DDL
          </button>
        )}
      </div>

      {/* ─── 字段子标签 ─── */}
      {subTab === "columns" && (
        <>
          <div className="structure-toolbar">
            <strong>字段 · {columns.filter((column) => !column.removed).length}</strong>
            {!readOnly && (
              <>
                <button
                  className="btn xs"
                  disabled={saving || requiresRefresh}
                  onClick={() =>
                    onDraft([
                      ...columns,
                      {
                        draftId: crypto.randomUUID(),
                        name: "",
                        dataType: isMysqlCompatible(cfg.kind) ? "VARCHAR(255)" : "TEXT",
                        nullable: true,
                        isPrimaryKey: false,
                        isForeignKey: false,
                      },
                    ])
                  }
                >
                  <Plus size={13} />
                  添加字段
                </button>
                <button
                  className="btn xs"
                  disabled={!draft || saving}
                  onClick={() => {
                    if (window.confirm("确认放弃当前表尚未保存的结构修改？")) {
                      onDraft(undefined);
                      setError("");
                    }
                  }}
                >
                  <Undo2 size={13} />
                  撤销修改
                </button>
                <button
                  className="btn primary xs"
                  disabled={!statements.length || !!validation || saving || requiresRefresh}
                  onClick={() => {
                    setPreview(statements);
                    setConfirmed(false);
                  }}
                >
                  <Save size={13} />
                  预览并保存{statements.length ? ` (${statements.length})` : ""}
                </button>
              </>
            )}
            <button
              className="btn xs"
              disabled={saving}
              onClick={() => {
                if (!draft || window.confirm("刷新会放弃当前修改，是否继续？")) void reload();
              }}
            >
              <RefreshCw size={13} />
              刷新
            </button>
          </div>
          <p className="structure-help">
            {readOnly
              ? cfg.readOnly
                ? "当前连接处于只读模式，禁止修改表结构。"
                : "当前对象仅支持查看。"
              : isMysqlCompatible(cfg.kind)
                ? "支持添加、删除、重命名字段和修改默认值；已有字段的类型与可空属性只读，避免覆盖注释、排序规则和生成列定义。"
                : cfg.kind === "sqlite"
                  ? "支持添加、删除和重命名字段；SQLite 已有字段的类型、可空和默认值只读。"
                  : "支持添加、删除字段，以及修改名称、类型、可空和默认值。类型转换或约束不兼容时，数据库将拒绝变更。"}{" "}
            默认值填写 SQL 表达式（如 0、'文本'、CURRENT_TIMESTAMP），清空表示移除默认值。
          </p>
          {(validation || error) && (
            <p className="group-error" role="alert">
              {error || validation}
            </p>
          )}
          {requiresRefresh && (
            <p className="group-error" role="alert">
              执行结果需要重新核对，请先点击「刷新」获取最新表结构，再重新编辑。刷新将清除旧草稿。
            </p>
          )}
          <div className="table-wrap">
            <table className="info-table structure-table">
              <thead>
                <tr>
                  <th>状态</th>
                  <th>字段名</th>
                  <th>类型</th>
                  <th>可空</th>
                  <th>默认值</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {columns.map((column) => {
                  const disabled = readOnly || saving || requiresRefresh || column.removed;
                  const definitionLocked = !!column.original && cfg.kind !== "postgres";
                  const generated =
                    !!column.original?.extra && /generated|auto_increment|YES/i.test(column.original.extra);
                  return (
                    <tr
                      key={column.draftId}
                      className={column.removed ? "structure-removed" : !column.original ? "structure-added" : ""}
                    >
                      <td>
                        <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                          {column.isPrimaryKey ? <Key size={13} style={{ color: "#d97706" }} /> : null}
                          {column.isForeignKey ? <Link2 size={13} style={{ color: "#0284c7" }} /> : null}
                          {column.removed
                            ? "待删除"
                            : !column.original
                              ? "新增"
                              : column.name !== column.original.name ||
                                  column.dataType !== column.original.dataType ||
                                  column.nullable !== column.original.nullable ||
                                  (column.defaultValue ?? "") !== (column.original.defaultValue ?? "")
                                ? "已修改"
                                : ""}
                        </span>
                      </td>
                      <td>
                        <input
                          className="edit-input"
                          aria-label="字段名"
                          value={column.name}
                          disabled={disabled}
                          onChange={(event) => change(column.draftId, { name: event.target.value })}
                        />
                      </td>
                      <td>
                        <input
                          className="edit-input"
                          aria-label={`${column.name || "新字段"}的类型`}
                          value={column.dataType}
                          disabled={disabled || definitionLocked || generated}
                          onChange={(event) => change(column.draftId, { dataType: event.target.value })}
                        />
                      </td>
                      <td>
                        <input
                          type="checkbox"
                          aria-label={`${column.name || "新字段"}允许为空`}
                          checked={column.nullable}
                          disabled={disabled || definitionLocked || column.isPrimaryKey || generated}
                          onChange={(event) => change(column.draftId, { nullable: event.target.checked })}
                        />
                      </td>
                      <td>
                        <input
                          className="edit-input"
                          aria-label={`${column.name || "新字段"}的默认值`}
                          value={column.defaultValue ?? ""}
                          disabled={disabled || (!!column.original && cfg.kind === "sqlite") || generated}
                          placeholder="无默认值"
                          onChange={(event) => change(column.draftId, { defaultValue: event.target.value })}
                        />
                      </td>
                      <td>
                        {!readOnly && (
                          <button
                            className="icon-btn"
                            title={column.removed ? "恢复字段" : "删除字段"}
                            aria-label={`${column.removed ? "恢复" : "删除"}字段 ${column.name}`}
                            disabled={saving || requiresRefresh || column.isPrimaryKey}
                            onClick={() =>
                              column.original
                                ? change(column.draftId, { removed: !column.removed })
                                : onDraft(columns.filter((item) => item.draftId !== column.draftId))
                            }
                          >
                            {column.removed ? <Undo2 size={13} /> : <Trash2 size={13} />}
                          </button>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </>
      )}

      {/* ─── 索引子标签（支持查看、新建、删除索引）─── */}
      {subTab === "indexes" && (
        <div>
          <div className="structure-toolbar">
            <strong>索引 · {detail.indexes.length}</strong>
            {!readOnly && (
              <button
                className="btn xs primary"
                disabled={indexBusy}
                onClick={() => {
                  setIndexError("");
                  setIndexName(`idx_${detail.table.name.replace(/\./g, "_")}_`);
                  setIndexCols(detail.columns[0] ? [detail.columns[0].name] : []);
                  setIndexUnique(false);
                  setNewIndexOpen(true);
                }}
              >
                <Plus size={13} />
                新建索引
              </button>
            )}
            <button className="btn xs" disabled={saving || indexBusy} onClick={() => void reload()}>
              <RefreshCw size={13} />
              刷新
            </button>
          </div>
          {indexError && (
            <p className="group-error" role="alert">
              {indexError}
            </p>
          )}
          {detail.indexes.length === 0 ? (
            <div className="empty-hint" style={{ padding: 28 }}>
              <Key size={22} />
              <p>当前表暂无索引</p>
            </div>
          ) : (
            <div className="table-wrap">
              <table className="info-table">
                <thead>
                  <tr>
                    <th>索引名称</th>
                    <th>包含列</th>
                    <th>类型</th>
                    {!readOnly && <th style={{ width: 64 }}>操作</th>}
                  </tr>
                </thead>
                <tbody>
                  {detail.indexes.map((idx) => (
                    <tr key={idx.name}>
                      <td className="mono">{idx.name}</td>
                      <td className="mono">{idx.columns.join(", ")}</td>
                      <td>
                        {idx.isPrimary ? (
                          <span className="badge-primary">主键</span>
                        ) : idx.isUnique ? (
                          <span className="badge-info">唯一</span>
                        ) : (
                          <span className="badge-muted">普通</span>
                        )}
                      </td>
                      {!readOnly && (
                        <td>
                          <button
                            className="icon-btn danger"
                            disabled={idx.isPrimary || indexBusy}
                            title={idx.isPrimary ? "主键索引不可直接删除" : `删除索引 ${idx.name}`}
                            onClick={() => void handleDropIndex(idx)}
                          >
                            <Trash2 size={13} />
                          </button>
                        </td>
                      )}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      )}

      {/* ─── 外键子标签 ─── */}
      {subTab === "foreignKeys" && (
        <div>
          <div className="structure-toolbar">
            <strong>外键约束 · {foreignKeys.length}</strong>
            <button className="btn xs" disabled={saving} onClick={() => void reload()}>
              <RefreshCw size={13} />
              刷新
            </button>
          </div>
          {foreignKeys.length === 0 ? (
            <div className="empty-hint" style={{ padding: 28 }}>
              <Link2 size={22} />
              <p>当前表未定义外键约束</p>
            </div>
          ) : (
            <div className="table-wrap">
              <table className="info-table">
                <thead>
                  <tr>
                    <th>约束名</th>
                    <th>本表列</th>
                    <th>引用表</th>
                    <th>引用列</th>
                    <th>ON UPDATE</th>
                    <th>ON DELETE</th>
                  </tr>
                </thead>
                <tbody>
                  {foreignKeys.map((fk) => (
                    <tr key={fk.name}>
                      <td className="mono">{fk.name}</td>
                      <td className="mono">{fk.columns.join(", ")}</td>
                      <td className="mono">{fk.referencedTable}</td>
                      <td className="mono">{fk.referencedColumns.join(", ")}</td>
                      <td className="mono">{fk.onUpdate || "—"}</td>
                      <td className="mono">{fk.onDelete || "—"}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      )}

      {/* ─── DDL 子标签 ─── */}
      {subTab === "ddl" && (
        <div>
          <div className="structure-toolbar">
            <strong>DDL 定义 · {detail.table.name}</strong>
            <button
              className="btn xs"
              disabled={!ddlText}
              onClick={() => {
                if (!ddlText) return;
                void navigator.clipboard.writeText(ddlText);
                setDdlCopied(true);
                setTimeout(() => setDdlCopied(false), 1500);
              }}
            >
              {ddlCopied ? <Check size={13} /> : <Copy size={13} />}
              {ddlCopied ? "已复制" : "复制 DDL"}
            </button>
            {onLoadSql && (
              <button
                className="btn xs"
                disabled={!ddlText}
                onClick={() => ddlText && onLoadSql(ddlText)}
              >
                <SquareTerminal size={13} />
                载入 SQL 编辑器
              </button>
            )}
            <button className="btn xs" disabled={ddlLoading} onClick={() => void loadDdl()}>
              <RefreshCw size={13} />
              刷新
            </button>
          </div>
          {ddlLoading ? (
            <div className="loading-hint" style={{ padding: 24 }}>
              <Loader2 className="spin" size={16} />
              正在读取 DDL…
            </div>
          ) : ddlError ? (
            <p className="group-error" role="alert">
              读取 DDL 失败：{ddlError}
            </p>
          ) : (
            <pre className="structure-sql ddl-code-block">{ddlText || "-- 暂无 DDL"}</pre>
          )}
        </div>
      )}

      {/* ─── 字段变更预览弹窗 ─── */}
      {preview && (
        <div className="modal-overlay">
          <div
            ref={previewRef}
            className="modal-box structure-preview"
            role="dialog"
            aria-modal="true"
            aria-labelledby="structure-preview-title"
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.stopPropagation();
                if (!saving) setPreview(null);
              }
              if (event.key === "Tab") {
                const controls = Array.from(
                  event.currentTarget.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled)"),
                );
                const first = controls[0];
                const last = controls[controls.length - 1];
                if (event.shiftKey && document.activeElement === first) {
                  event.preventDefault();
                  last?.focus();
                } else if (!event.shiftKey && document.activeElement === last) {
                  event.preventDefault();
                  first?.focus();
                } else if (!controls.length) event.preventDefault();
              }
            }}
          >
            <div className="modal-header">
              <h2 id="structure-preview-title">
                <Eye size={17} />
                确认表结构变更
              </h2>
              <button className="icon-btn" aria-label="关闭预览" disabled={saving} onClick={() => setPreview(null)}>
                <X size={16} />
              </button>
            </div>
            <div className="modal-body">
              <p className="structure-warning">
                <AlertTriangle size={16} />
                删除字段将永久丢失该列数据。请先备份。
                {isMysqlCompatible(cfg.kind)
                  ? "MySQL 兼容库 DDL 可能逐条提交，失败时可能部分生效。"
                  : "变更在事务中执行，失败将回滚。"}
              </p>
              <p className="muted">
                {cfg.name} / {detail.table.schema ? `${detail.table.schema}.` : ""}
                {detail.table.name}
              </p>
              <pre className="structure-sql">{preview.join("\n\n")}</pre>
              <label className="structure-confirm">
                <input
                  autoFocus
                  type="checkbox"
                  checked={confirmed}
                  disabled={saving}
                  onChange={(event) => setConfirmed(event.target.checked)}
                />
                我已检查 SQL，了解结构和数据变更风险
              </label>
            </div>
            <div className="modal-footer">
              <button className="btn" disabled={saving} onClick={() => setPreview(null)}>
                返回编辑
              </button>
              <button className="btn primary" disabled={!confirmed || saving} onClick={() => void apply()}>
                <Check size={14} />
                {saving ? "执行中…" : "确认执行"}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* ─── 新建索引弹窗 ─── */}
      {newIndexOpen && (
        <div className="modal-overlay" onClick={() => !indexBusy && setNewIndexOpen(false)}>
          <div className="modal-box" style={{ width: "min(500px, 100%)" }} onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>
                <Key size={16} />
                新建索引 · {detail.table.name}
              </h2>
              <button className="icon-btn" disabled={indexBusy} onClick={() => setNewIndexOpen(false)}>
                <X size={16} />
              </button>
            </div>
            <div className="modal-body">
              <label className="field">
                索引名称 *
                <input
                  autoFocus
                  value={indexName}
                  onChange={(e) => setIndexName(e.target.value)}
                  placeholder="例如：idx_users_email"
                />
              </label>
              <label className="field check-field" style={{ marginTop: 10 }}>
                <input
                  type="checkbox"
                  checked={indexUnique}
                  onChange={(e) => setIndexUnique(e.target.checked)}
                />
                唯一索引（UNIQUE）
              </label>
              <div style={{ marginTop: 10 }}>
                <div className="muted" style={{ fontSize: 12, marginBottom: 6 }}>
                  选择索引列（按勾选顺序组合）：
                </div>
                <div className="index-col-picker">
                  {detail.columns.map((c) => {
                    const orderIdx = indexCols.indexOf(c.name);
                    const checked = orderIdx >= 0;
                    return (
                      <label key={c.name} className={`index-col-chip ${checked ? "active" : ""}`}>
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={(e) => {
                            if (e.target.checked) setIndexCols((prev) => [...prev, c.name]);
                            else setIndexCols((prev) => prev.filter((item) => item !== c.name));
                          }}
                        />
                        <span className="mono">{c.name}</span>
                        {checked && <span className="tab-badge">{orderIdx + 1}</span>}
                      </label>
                    );
                  })}
                </div>
              </div>
              {indexName.trim() && indexCols.length > 0 && (
                <pre className="structure-sql" style={{ marginTop: 12 }}>
                  {buildCreateIndexSql()}
                </pre>
              )}
              {indexError && (
                <p className="group-error" role="alert" style={{ marginTop: 8 }}>
                  {indexError}
                </p>
              )}
            </div>
            <div className="modal-footer">
              <button className="btn" disabled={indexBusy} onClick={() => setNewIndexOpen(false)}>
                取消
              </button>
              <button
                className="btn primary"
                disabled={indexBusy || !indexName.trim() || indexCols.length === 0}
                onClick={() => void handleCreateIndex()}
              >
                <Check size={14} />
                {indexBusy ? "创建中…" : "确认创建"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

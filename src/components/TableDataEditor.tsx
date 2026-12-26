import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Check,
  Code2,
  Copy,
  Download,
  Eye,
  FileJson,
  Filter,
  Plus,
  Save,
  SlidersHorizontal,
  Trash2,
  Undo2,
  Upload,
  X,
} from "lucide-react";
import { backend, type RowsResult, type TableDetail } from "../services/backend";
import {
  isMysqlCompatible,
  supportsRelationalEdit,
  type ConnectionConfig,
  type DbKind,
} from "../types/connection";
import { quoteIdent, rowsToCsvText, rowsToInsertSql, sqlLiteral } from "../utils/sqlFormat";
import { useLocale } from "../i18n/context";
import CellViewerModal from "./CellViewerModal";

interface Props {
  cfg: ConnectionConfig;
  tableName: string;
  detail: TableDetail | null;
  tableRows: RowsResult;
  currentPage: number;
  pageSize: number;
  onPageSizeChange?: (nextSize: number) => Promise<void>;
  busy: boolean;
  whereClause: string;
  orderBy: string;
  orderDir: "ASC" | "DESC";
  onApplyQuery: (whereClause: string, orderBy: string, orderDir: "ASC" | "DESC") => Promise<void>;
  onPageChange: (page: number) => Promise<void>;
  onReload: () => Promise<void>;
  onExportCsv: () => Promise<void>;
  onExportSql: () => void;
  onImportCsv?: () => Promise<void>;
  onLog: (sql: string, success: boolean, error?: string, rowCount?: number) => void;
  onNotice?: (kind: "info" | "error", text: string) => void;
}

function qualifiedTable(cfg: ConnectionConfig, detail: TableDetail | null, tableName: string): string {
  const schema = detail?.table.schema;
  const rawName =
    isMysqlCompatible(cfg.kind) && !cfg.database.trim() && schema && tableName.startsWith(`${schema}.`)
      ? tableName.slice(schema.length + 1)
      : tableName;
  if (schema && cfg.kind !== "sqlite") {
    return `${quoteIdent(cfg.kind, schema)}.${quoteIdent(cfg.kind, rawName)}`;
  }
  return quoteIdent(cfg.kind, rawName);
}

function parseDraftInput(raw: string, dataType?: string): unknown {
  const lowerType = (dataType ?? "").toLowerCase();
  if (/int|numeric|decimal|float|double|real|serial/.test(lowerType)) {
    const trimmed = raw.trim();
    if (/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(trimmed)) return trimmed;
  }
  if (/bool/.test(lowerType)) {
    const trimmed = raw.trim().toLowerCase();
    if (trimmed === "true" || trimmed === "1") return true;
    if (trimmed === "false" || trimmed === "0") return false;
  }
  return raw;
}

function formatCell(v: unknown): string {
  if (v === null || v === undefined) return "NULL";
  if (typeof v === "object") return JSON.stringify(v);
  return String(v);
}

type CellDraft = { isNull: boolean; text: string };
type NewRowDraft = { id: string; values: Record<string, CellDraft> };

type FilterOp =
  | "="
  | "!="
  | ">"
  | ">="
  | "<"
  | "<="
  | "LIKE"
  | "NOT LIKE"
  | "IN"
  | "IS NULL"
  | "IS NOT NULL";

interface FilterRule {
  id: string;
  logic: "AND" | "OR";
  column: string;
  op: FilterOp;
  value: string;
}

const FILTER_OPS: FilterOp[] = [
  "=",
  "!=",
  ">",
  ">=",
  "<",
  "<=",
  "LIKE",
  "NOT LIKE",
  "IN",
  "IS NULL",
  "IS NOT NULL",
];

function buildWhereFromRules(kind: DbKind, rules: FilterRule[], colTypeMap: Map<string, string>): string {
  const parts: string[] = [];
  for (const r of rules) {
    if (!r.column) continue;
    const colSql = quoteIdent(kind, r.column);
    let expr = "";
    if (r.op === "IS NULL" || r.op === "IS NOT NULL") {
      expr = `${colSql} ${r.op}`;
    } else if (r.op === "IN") {
      const items = r.value
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean)
        .map((s) => sqlLiteral(parseDraftInput(s, colTypeMap.get(r.column)), kind));
      if (items.length === 0) continue;
      expr = `${colSql} IN (${items.join(", ")})`;
    } else if (r.op === "LIKE" || r.op === "NOT LIKE") {
      const val = r.value.includes("%") ? r.value : `%${r.value}%`;
      expr = `${colSql} ${r.op} ${sqlLiteral(val, kind)}`;
    } else {
      if (r.value.trim() === "") continue;
      expr = `${colSql} ${r.op} ${sqlLiteral(parseDraftInput(r.value, colTypeMap.get(r.column)), kind)}`;
    }
    if (parts.length === 0) parts.push(expr);
    else parts.push(`${r.logic} ${expr}`);
  }
  return parts.join(" ");
}

export default function TableDataEditor({
  cfg,
  tableName,
  detail,
  tableRows,
  currentPage,
  pageSize,
  onPageSizeChange,
  busy,
  whereClause,
  orderBy,
  orderDir,
  onApplyQuery,
  onPageChange,
  onReload,
  onExportCsv,
  onExportSql,
  onImportCsv,
  onLog,
  onNotice,
}: Props) {
  const { tr, locale } = useLocale();
  const [filterInput, setFilterInput] = useState(whereClause);
  const [wizardOpen, setWizardOpen] = useState(false);
  const [filterRules, setFilterRules] = useState<FilterRule[]>([]);
  const [editedCells, setEditedCells] = useState<Record<number, Record<string, CellDraft>>>({});
  const [deletedRows, setDeletedRows] = useState<Set<number>>(new Set());
  const [newRows, setNewRows] = useState<NewRowDraft[]>([]);
  const [editingCell, setEditingCell] = useState<{ rowKey: string; col: string } | null>(null);
  const [previewSql, setPreviewSql] = useState<string[] | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [inspectCell, setInspectCell] = useState<{
    title: string;
    value: unknown;
    editable: boolean;
    rowIdx?: number;
    col?: string;
  } | null>(null);
  const [rowCtx, setRowCtx] = useState<{ x: number; y: number; rowIdx: number; col: string } | null>(null);

  useEffect(() => {
    setFilterInput(whereClause);
  }, [whereClause, tableName]);

  // 切表或翻页时清空草稿
  useEffect(() => {
    setEditedCells({});
    setDeletedRows(new Set());
    setNewRows([]);
    setEditingCell(null);
    setPreviewSql(null);
    setError("");
    setRowCtx(null);
  }, [tableName, currentPage, tableRows]);

  useEffect(() => {
    if (!rowCtx) return;
    const close = () => setRowCtx(null);
    window.addEventListener("click", close);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("resize", close);
    };
  }, [rowCtx]);

  const columns = useMemo(() => {
    if (tableRows.columns.length > 0) return tableRows.columns;
    return (detail?.columns ?? []).map((c) => ({ name: c.name, dataType: c.dataType }));
  }, [tableRows.columns, detail]);

  const colTypeMap = useMemo(() => {
    const m = new Map<string, string>();
    for (const c of detail?.columns ?? []) m.set(c.name, c.dataType);
    return m;
  }, [detail]);

  const pkCols = useMemo(
    () => (detail?.columns ?? []).filter((c) => c.isPrimaryKey).map((c) => c.name),
    [detail],
  );

  const isView = detail?.table.tableType.toUpperCase().includes("VIEW") ?? false;
  const canEdit = !cfg.readOnly && supportsRelationalEdit(cfg.kind) && !isView && pkCols.length > 0;
  const canFilter = cfg.kind !== "redis";

  const hasChanges =
    Object.keys(editedCells).length > 0 || deletedRows.size > 0 || newRows.length > 0;

  function buildStatements(): string[] {
    const tbl = qualifiedTable(cfg, detail, tableName);
    const stmts: string[] = [];

    // 1. DELETE
    for (const rowIdx of Array.from(deletedRows).sort((a, b) => a - b)) {
      const orig = tableRows.rows[rowIdx];
      if (!orig) continue;
      const conds = pkCols.map((pk) => {
        const v = orig[pk];
        if (v === null || v === undefined) {
          throw new Error(
            locale === "en"
              ? `Row ${rowIdx + 1} primary key ${pk} is NULL; cannot safely target for deletion`
              : `第 ${rowIdx + 1} 行主键 ${pk} 为 NULL，无法安全定位删除`,
          );
        }
        if (typeof v === "number" && Number.isInteger(v) && !Number.isSafeInteger(v))
          throw new Error(tr("主键超过可安全表示的整数范围，无法定位此行", "Primary key exceeds safe integer range; cannot target this row"));
        return `${quoteIdent(cfg.kind, pk)} = ${sqlLiteral(v, cfg.kind)}`;
      });
      stmts.push(`DELETE FROM ${tbl} WHERE ${conds.join(" AND ")};`);
    }

    // 2. UPDATE
    for (const [idxStr, colMap] of Object.entries(editedCells)) {
      const rowIdx = Number(idxStr);
      if (deletedRows.has(rowIdx)) continue;
      const orig = tableRows.rows[rowIdx];
      if (!orig) continue;
      const sets = Object.entries(colMap).map(([col, draft]) => {
        const val = draft.isNull ? null : parseDraftInput(draft.text, colTypeMap.get(col));
        return `${quoteIdent(cfg.kind, col)} = ${sqlLiteral(val, cfg.kind)}`;
      });
      if (sets.length === 0) continue;
      const conds = pkCols.map((pk) => {
        const v = orig[pk];
        if (v === null || v === undefined) {
          throw new Error(
            locale === "en"
              ? `Row ${rowIdx + 1} primary key ${pk} is NULL; cannot safely target for update`
              : `第 ${rowIdx + 1} 行主键 ${pk} 为 NULL，无法安全定位更新`,
          );
        }
        if (typeof v === "number" && Number.isInteger(v) && !Number.isSafeInteger(v))
          throw new Error(tr("主键超过可安全表示的整数范围，无法定位此行", "Primary key exceeds safe integer range; cannot target this row"));
        return `${quoteIdent(cfg.kind, pk)} = ${sqlLiteral(v, cfg.kind)}`;
      });
      stmts.push(`UPDATE ${tbl} SET ${sets.join(", ")} WHERE ${conds.join(" AND ")};`);
    }

    // 3. INSERT
    for (const nr of newRows) {
      const colNames: string[] = [];
      const vals: string[] = [];
      for (const c of columns) {
        const draft = nr.values[c.name];
        if (!draft) continue;
        if (draft.isNull) {
          colNames.push(quoteIdent(cfg.kind, c.name));
          vals.push("NULL");
        } else if (draft.text !== "") {
          colNames.push(quoteIdent(cfg.kind, c.name));
          vals.push(sqlLiteral(parseDraftInput(draft.text, colTypeMap.get(c.name)), cfg.kind));
        }
      }
      if (colNames.length === 0) {
        throw new Error(tr("新增行至少需要填写一个字段值", "New row must have at least one field value"));
      }
      stmts.push(`INSERT INTO ${tbl} (${colNames.join(", ")}) VALUES (${vals.join(", ")});`);
    }

    return stmts;
  }

  function openPreview() {
    setError("");
    try {
      const stmts = buildStatements();
      if (stmts.length === 0) return;
      setPreviewSql(stmts);
    } catch (e) {
      setError(String(e).replace(/^Error:\s*/, ""));
    }
  }

  async function confirmApply() {
    if (!previewSql || saving) return;
    setSaving(true);
    setError("");
    try {
      const affected = await backend.dbApplyRowChanges(cfg, previewSql);
      onLog(previewSql.join("\n"), true, undefined, affected);
      setPreviewSql(null);
      setEditedCells({});
      setDeletedRows(new Set());
      setNewRows([]);
      await onReload();
    } catch (e) {
      onLog(previewSql.join("\n"), false, String(e));
      setError(String(e));
      setPreviewSql(null);
    } finally {
      setSaving(false);
    }
  }

  function handleSort(col: string) {
    if (!canFilter || busy) return;
    const nextDir: "ASC" | "DESC" = orderBy === col && orderDir === "ASC" ? "DESC" : "ASC";
    void onApplyQuery(filterInput, col, nextDir);
  }

  function addNewRow(seedRow?: Record<string, unknown>) {
    const values: Record<string, CellDraft> = {};
    for (const c of columns) {
      if (seedRow) {
        // 复制行时，如果是单列主键且看起来像自增 ID，默认留空避免冲突
        const isSinglePk = pkCols.length === 1 && pkCols[0] === c.name;
        const v = seedRow[c.name];
        if (isSinglePk) {
          values[c.name] = { isNull: false, text: "" };
        } else if (v === null || v === undefined) {
          values[c.name] = { isNull: true, text: "" };
        } else {
          values[c.name] = { isNull: false, text: formatCell(v) };
        }
      } else {
        values[c.name] = { isNull: false, text: "" };
      }
    }
    setNewRows((prev) => [...prev, { id: crypto.randomUUID(), values }]);
  }

  function toggleWizard() {
    setWizardOpen((open) => {
      const next = !open;
      if (next && filterRules.length === 0 && columns.length > 0) {
        setFilterRules([
          {
            id: crypto.randomUUID(),
            logic: "AND",
            column: columns[0].name,
            op: "=",
            value: "",
          },
        ]);
      }
      return next;
    });
  }

  function applyWizardRules() {
    const built = buildWhereFromRules(cfg.kind, filterRules, colTypeMap);
    setFilterInput(built);
    void onApplyQuery(built, orderBy, orderDir);
  }

  async function copyToClipboard(text: string, label: string) {
    try {
      await navigator.clipboard.writeText(text);
      onNotice?.("info", locale === "en" ? `Copied ${label}` : `已复制${label}`);
    } catch {
      onNotice?.("error", tr("无法写入剪贴板", "Failed to write to clipboard"));
    }
  }

  const totalPages = Math.max(1, Math.ceil((tableRows.totalRows ?? 0) / pageSize));

  return (
    <>
      {canFilter && (
        <>
          <div className="data-filter-bar">
            <Filter size={13} className="muted" />
            <input
              className="data-filter-input mono"
              placeholder={tr("快速 WHERE 筛选，例如：status = 1 AND id > 10（回车应用）", "Quick WHERE filter, e.g. status = 1 AND id > 10 (Enter to apply)")}
              value={filterInput}
              onChange={(e) => setFilterInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  void onApplyQuery(filterInput, orderBy, orderDir);
                }
              }}
            />
            <button
              className={`btn xs ${wizardOpen ? "primary" : ""}`}
              disabled={busy || columns.length === 0}
              onClick={toggleWizard}
              title={tr("打开 Navicat 风格可视化筛选向导", "Open visual filter wizard")}
            >
              <SlidersHorizontal size={12} />
              {tr("筛选向导", "Filter Wizard")}
            </button>
            <button
              className="btn xs"
              disabled={busy}
              onClick={() => void onApplyQuery(filterInput, orderBy, orderDir)}
            >
              {tr("筛选", "Filter")}
            </button>
            {(whereClause || orderBy) && (
              <button
                className="btn xs"
                disabled={busy}
                onClick={() => {
                  setFilterInput("");
                  setFilterRules([]);
                  void onApplyQuery("", "", "ASC");
                }}
              >
                <X size={12} />
                {tr("重置", "Reset")}
              </button>
            )}
          </div>

          {wizardOpen && (
            <div className="filter-wizard-box">
              {filterRules.map((rule, idx) => (
                <div key={rule.id} className="filter-wizard-row">
                  {idx === 0 ? (
                    <span className="filter-logic-tag">WHERE</span>
                  ) : (
                    <select
                      className="filter-logic-select"
                      value={rule.logic}
                      onChange={(e) =>
                        setFilterRules((prev) =>
                          prev.map((r) =>
                            r.id === rule.id ? { ...r, logic: e.target.value as "AND" | "OR" } : r,
                          ),
                        )
                      }
                    >
                      <option value="AND">AND</option>
                      <option value="OR">OR</option>
                    </select>
                  )}
                  <select
                    value={rule.column}
                    onChange={(e) =>
                      setFilterRules((prev) =>
                        prev.map((r) => (r.id === rule.id ? { ...r, column: e.target.value } : r)),
                      )
                    }
                  >
                    {columns.map((c) => (
                      <option key={c.name} value={c.name}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                  <select
                    value={rule.op}
                    onChange={(e) =>
                      setFilterRules((prev) =>
                        prev.map((r) =>
                          r.id === rule.id ? { ...r, op: e.target.value as FilterOp } : r,
                        ),
                      )
                    }
                  >
                    {FILTER_OPS.map((op) => (
                      <option key={op} value={op}>
                        {op}
                      </option>
                    ))}
                  </select>
                  {rule.op !== "IS NULL" && rule.op !== "IS NOT NULL" && (
                    <input
                      className="mono"
                      value={rule.value}
                      placeholder={rule.op === "IN" ? tr("逗号分隔，如 1, 2, 3", "Comma-separated, e.g. 1, 2, 3") : tr("条件值", "Value")}
                      onChange={(e) =>
                        setFilterRules((prev) =>
                          prev.map((r) => (r.id === rule.id ? { ...r, value: e.target.value } : r)),
                        )
                      }
                      onKeyDown={(e) => {
                        if (e.key === "Enter") applyWizardRules();
                      }}
                    />
                  )}
                  <button
                    className="icon-btn"
                    title={tr("移除条件", "Remove condition")}
                    onClick={() => setFilterRules((prev) => prev.filter((r) => r.id !== rule.id))}
                  >
                    <X size={12} />
                  </button>
                </div>
              ))}
              <div className="filter-wizard-actions">
                <button
                  className="btn xs"
                  onClick={() =>
                    setFilterRules((prev) => [
                      ...prev,
                      {
                        id: crypto.randomUUID(),
                        logic: "AND",
                        column: columns[0]?.name ?? "",
                        op: "=",
                        value: "",
                      },
                    ])
                  }
                >
                  <Plus size={12} />
                  {tr("添加条件", "Add Condition")}
                </button>
                <button className="btn xs primary" disabled={busy} onClick={applyWizardRules}>
                  <Check size={12} />
                  {tr("应用筛选", "Apply Filter")}
                </button>
              </div>
            </div>
          )}
        </>
      )}

      <div className="rows-meta">
        <span>
          {locale === "en"
            ? `${tableRows.totalRows.toLocaleString()} rows, Page ${currentPage} / ${totalPages.toLocaleString()}`
            : `共 ${tableRows.totalRows.toLocaleString()} 行，第 ${currentPage} / ${totalPages.toLocaleString()} 页`}
          {canEdit && <span className="muted" style={{ marginLeft: 8 }}>{tr("双击编辑 · 右键更多操作", "Double-click to edit · Right-click for more")}</span>}
          {!canEdit && supportsRelationalEdit(cfg.kind) && !cfg.readOnly && !isView && (
            <span className="muted" style={{ marginLeft: 8 }}>{tr("无主键表不支持行内编辑（右键可复制/查看详情）", "Inline editing requires a primary key (right-click to copy/inspect)")}</span>
          )}
        </span>
        <div style={{ display: "flex", gap: "6px", alignItems: "center", flexWrap: "wrap" }}>
          {canEdit && (
            <>
              <button className="btn xs" disabled={busy || saving} onClick={() => addNewRow()}>
                <Plus size={12} />
                {tr("新增行", "Add Row")}
              </button>
              {hasChanges && (
                <>
                  <button
                    className="btn xs"
                    disabled={saving}
                    onClick={() => {
                      setEditedCells({});
                      setDeletedRows(new Set());
                      setNewRows([]);
                      setError("");
                    }}
                  >
                    <Undo2 size={12} />
                    {tr("撤销", "Undo")}
                  </button>
                  <button className="btn primary xs" disabled={saving} onClick={openPreview}>
                    <Save size={12} />
                    {tr("预览并保存", "Preview & Save")}
                  </button>
                </>
              )}
            </>
          )}
          {onImportCsv && !cfg.readOnly && supportsRelationalEdit(cfg.kind) && !isView && (
            <button
              className="btn page-btn"
              onClick={() => void onImportCsv()}
              disabled={busy || saving}
              title={tr("从本地 CSV 文件导入数据到当前表", "Import data from a local CSV file into this table")}
            >
              <Upload size={12} />
              {tr("导入 CSV", "Import CSV")}
            </button>
          )}
          <button
            className="btn page-btn"
            style={{ background: "#10b981", color: "#fff", border: "none" }}
            onClick={() => void onExportCsv()}
          >
            <Download size={12} />
            {tr("导出 CSV", "Export CSV")}
          </button>
          {supportsRelationalEdit(cfg.kind) && (
            <button
              className="btn page-btn"
              style={{ background: "#0ea5e9", color: "#fff", border: "none" }}
              title={tr("导出当前表为 SQL 脚本", "Export current table as SQL script")}
              onClick={onExportSql}
            >
              <Download size={12} />
              {tr("导出 SQL", "Export SQL")}
            </button>
          )}
          {onPageSizeChange && (
            <select
              className="page-size-select"
              value={pageSize}
              disabled={busy}
              title={tr("每页显示行数", "Rows per page")}
              onChange={(e) => void onPageSizeChange(Number(e.target.value))}
            >
              {[50, 100, 200, 500, 1000].map((n) => (
                <option key={n} value={n}>
                  {locale === "en" ? `${n} / page` : `${n} 行/页`}
                </option>
              ))}
            </select>
          )}
          <div className="pagination">
            <button
              className="btn page-btn"
              onClick={() => void onPageChange(currentPage - 1)}
              disabled={currentPage <= 1 || busy}
            >
              {tr("← 上一页", "← Prev")}
            </button>
            <input
              type="number"
              className="page-input"
              value={currentPage}
              min={1}
              max={totalPages}
              onChange={(e) => {
                const v = parseInt(e.target.value, 10);
                if (!Number.isNaN(v) && v >= 1) {
                  void onPageChange(v);
                }
              }}
            />
            <button
              className="btn page-btn"
              onClick={() => void onPageChange(currentPage + 1)}
              disabled={currentPage >= totalPages || busy}
            >
              {tr("下一页 →", "Next →")}
            </button>
          </div>
        </div>
      </div>

      {error && (
        <p className="group-error" role="alert">
          {error}
        </p>
      )}

      <div className="table-wrap">
        <table>
          <thead>
            <tr>
              {canEdit && <th style={{ width: 38 }}>{tr("操作", "Actions")}</th>}
              {columns.map((c) => (
                <th
                  key={c.name}
                  className={canFilter ? "sortable-th" : undefined}
                  onClick={() => handleSort(c.name)}
                  title={canFilter ? (locale === "en" ? `Sort by ${c.name}` : `按 ${c.name} 排序`) : undefined}
                >
                  <span>{c.name}</span>
                  {orderBy === c.name &&
                    (orderDir === "ASC" ? <ArrowUp size={11} /> : <ArrowDown size={11} />)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {newRows.map((nr) => (
              <tr key={nr.id} className="row-inserted">
                {canEdit && (
                  <td>
                    <button
                      className="icon-btn"
                      title={tr("移除新增行", "Remove new row")}
                      onClick={() => setNewRows((prev) => prev.filter((item) => item.id !== nr.id))}
                    >
                      <X size={13} />
                    </button>
                  </td>
                )}
                {columns.map((c) => {
                  const cell = nr.values[c.name] ?? { isNull: false, text: "" };
                  return (
                    <td key={c.name} className="mono cell-editing">
                      <div className="inline-cell-editor">
                        <input
                          className="edit-input"
                          value={cell.isNull ? "" : cell.text}
                          placeholder={cell.isNull ? "NULL" : tr("留空使用默认", "Leave blank for default")}
                          disabled={cell.isNull}
                          onChange={(e) =>
                            setNewRows((prev) =>
                              prev.map((item) =>
                                item.id === nr.id
                                  ? {
                                      ...item,
                                      values: {
                                        ...item.values,
                                        [c.name]: { isNull: false, text: e.target.value },
                                      },
                                    }
                                  : item,
                              ),
                            )
                          }
                        />
                        <label className="null-toggle" title={tr("设为 NULL", "Set to NULL")}>
                          <input
                            type="checkbox"
                            checked={cell.isNull}
                            onChange={(e) =>
                              setNewRows((prev) =>
                                prev.map((item) =>
                                  item.id === nr.id
                                    ? {
                                        ...item,
                                        values: {
                                          ...item.values,
                                          [c.name]: {
                                            isNull: e.target.checked,
                                            text: cell.text,
                                          },
                                        },
                                      }
                                    : item,
                                ),
                              )
                            }
                          />
                          NULL
                        </label>
                      </div>
                    </td>
                  );
                })}
              </tr>
            ))}

            {tableRows.rows.map((row, rowIdx) => {
              const isDeleted = deletedRows.has(rowIdx);
              const rowEdits = editedCells[rowIdx] ?? {};
              return (
                <tr key={rowIdx} className={isDeleted ? "row-deleted" : undefined}>
                  {canEdit && (
                    <td>
                      <button
                        className="icon-btn"
                        title={isDeleted ? tr("撤销删除", "Undo delete") : tr("删除该行", "Delete row")}
                        onClick={() =>
                          setDeletedRows((prev) => {
                            const next = new Set(prev);
                            if (next.has(rowIdx)) next.delete(rowIdx);
                            else next.add(rowIdx);
                            return next;
                          })
                        }
                      >
                        {isDeleted ? <Undo2 size={13} /> : <Trash2 size={13} />}
                      </button>
                    </td>
                  )}
                  {columns.map((c) => {
                    const draft = rowEdits[c.name];
                    const isEditing =
                      editingCell?.rowKey === String(rowIdx) && editingCell?.col === c.name;
                    const effectiveIsNull = draft
                      ? draft.isNull
                      : row[c.name] === null || row[c.name] === undefined;
                    const displayVal = draft
                      ? draft.isNull
                        ? "NULL"
                        : draft.text
                      : formatCell(row[c.name]);

                    if (isEditing && canEdit && !isDeleted) {
                      const current: CellDraft = draft ?? {
                        isNull: row[c.name] === null || row[c.name] === undefined,
                        text:
                          row[c.name] === null || row[c.name] === undefined
                            ? ""
                            : formatCell(row[c.name]),
                      };
                      const updateCell = (nextDraft: CellDraft) => {
                        setEditedCells((prev) => ({
                          ...prev,
                          [rowIdx]: { ...(prev[rowIdx] ?? {}), [c.name]: nextDraft },
                        }));
                      };
                      return (
                        <td key={c.name} className="mono cell-editing">
                          <div className="inline-cell-editor">
                            <input
                              autoFocus
                              className="edit-input"
                              value={current.isNull ? "" : current.text}
                              placeholder={current.isNull ? "NULL" : ""}
                              disabled={current.isNull}
                              onChange={(e) =>
                                updateCell({ isNull: false, text: e.target.value })
                              }
                              onKeyDown={(e) => {
                                if (e.key === "Enter" || e.key === "Escape") {
                                  setEditingCell(null);
                                }
                              }}
                            />
                            <label className="null-toggle" title={tr("设为 NULL", "Set to NULL")}>
                              <input
                                type="checkbox"
                                checked={current.isNull}
                                onChange={(e) =>
                                  updateCell({
                                    isNull: e.target.checked,
                                    text: current.text,
                                  })
                                }
                              />
                              NULL
                            </label>
                            <button
                              className="icon-btn"
                              title={tr("在大窗口编辑", "Edit in large modal")}
                              onClick={() => {
                                setEditingCell(null);
                                setInspectCell({
                                  title:
                                    locale === "en"
                                      ? `${tableName}.${c.name} · Row ${rowIdx + 1}`
                                      : `${tableName}.${c.name} · 第 ${rowIdx + 1} 行`,
                                  value: current.isNull ? null : current.text,
                                  editable: true,
                                  rowIdx,
                                  col: c.name,
                                });
                              }}
                            >
                              <Eye size={12} />
                            </button>
                            <button
                              className="icon-btn"
                              title={tr("完成", "Done")}
                              onClick={() => setEditingCell(null)}
                            >
                              <Check size={12} />
                            </button>
                          </div>
                        </td>
                      );
                    }

                    return (
                      <td
                        key={c.name}
                        className={`mono ${draft ? "cell-dirty" : ""} ${effectiveIsNull ? "cell-null" : ""}`}
                        title={
                          canEdit
                            ? locale === "en"
                              ? `${displayVal} (Double-click to edit, right-click for more)`
                              : `${displayVal}（双击编辑，右键更多操作）`
                            : locale === "en"
                              ? `${displayVal} (Double-click to inspect)`
                              : `${displayVal}（双击查看详情）`
                        }
                        onDoubleClick={() => {
                          if (canEdit && !isDeleted) {
                            setEditingCell({ rowKey: String(rowIdx), col: c.name });
                          } else {
                            setInspectCell({
                              title:
                                locale === "en"
                                  ? `${tableName}.${c.name} · Row ${rowIdx + 1}`
                                  : `${tableName}.${c.name} · 第 ${rowIdx + 1} 行`,
                              value: row[c.name],
                              editable: false,
                            });
                          }
                        }}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          setRowCtx({ x: e.clientX, y: e.clientY, rowIdx, col: c.name });
                        }}
                      >
                        {displayVal}
                      </td>
                    );
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {/* ─── 数据行/单元格右键菜单（对标 Navicat）─── */}
      {rowCtx && tableRows.rows[rowCtx.rowIdx] && (() => {
        const row = tableRows.rows[rowCtx.rowIdx];
        const col = rowCtx.col;
        const draft = editedCells[rowCtx.rowIdx]?.[col];
        const val = draft ? (draft.isNull ? null : draft.text) : row[col];
        const colNames = columns.map((c) => c.name);
        return (
          <div
            className="ctx-menu"
            style={{
              left: Math.min(rowCtx.x, window.innerWidth - 210),
              top: Math.min(rowCtx.y, window.innerHeight - 280),
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              onClick={() => {
                setInspectCell({
                  title:
                    locale === "en"
                      ? `${tableName}.${col} · Row ${rowCtx.rowIdx + 1}`
                      : `${tableName}.${col} · 第 ${rowCtx.rowIdx + 1} 行`,
                  value: val,
                  editable: canEdit && !deletedRows.has(rowCtx.rowIdx),
                  rowIdx: rowCtx.rowIdx,
                  col,
                });
                setRowCtx(null);
              }}
            >
              <Eye size={13} />
              {canEdit ? tr("查看 / 编辑单元格详情", "View / Edit Cell") : tr("查看单元格详情 / JSON", "Inspect Cell / JSON")}
            </button>
            <button
              onClick={() => {
                void copyToClipboard(formatCell(val), tr("单元格值", "cell value"));
                setRowCtx(null);
              }}
            >
              <Copy size={13} />
              {tr("复制单元格值", "Copy Cell Value")}
            </button>
            {canEdit && !deletedRows.has(rowCtx.rowIdx) && (
              <button
                onClick={() => {
                  setEditedCells((prev) => ({
                    ...prev,
                    [rowCtx.rowIdx]: {
                      ...(prev[rowCtx.rowIdx] ?? {}),
                      [col]: { isNull: true, text: "" },
                    },
                  }));
                  setRowCtx(null);
                }}
              >
                <X size={13} />
                {tr("将单元格设为 NULL", "Set Cell to NULL")}
              </button>
            )}
            <div className="ctx-sep" />
            <button
              onClick={() => {
                void copyToClipboard(rowsToInsertSql(cfg.kind, tableName, colNames, [row]), "INSERT SQL");
                setRowCtx(null);
              }}
            >
              <Code2 size={13} />
              {tr("复制整行为 INSERT SQL", "Copy Row as INSERT SQL")}
            </button>
            <button
              onClick={() => {
                void copyToClipboard(JSON.stringify(row, null, 2), tr("该行 JSON", "row JSON"));
                setRowCtx(null);
              }}
            >
              <FileJson size={13} />
              {tr("复制整行为 JSON", "Copy Row as JSON")}
            </button>
            <button
              onClick={() => {
                void copyToClipboard(rowsToCsvText(colNames, [row]), tr("该行 CSV", "row CSV"));
                setRowCtx(null);
              }}
            >
              <Download size={13} />
              {tr("复制整行为 CSV", "Copy Row as CSV")}
            </button>
            {canEdit && (
              <>
                <div className="ctx-sep" />
                <button
                  onClick={() => {
                    addNewRow(row);
                    setRowCtx(null);
                  }}
                >
                  <Plus size={13} />
                  {tr("复制该行并新增", "Duplicate Row")}
                </button>
              </>
            )}
          </div>
        );
      })()}

      {inspectCell && (
        <CellViewerModal
          title={inspectCell.title}
          value={inspectCell.value}
          editable={inspectCell.editable}
          onSave={
            inspectCell.editable && inspectCell.rowIdx !== undefined && inspectCell.col
              ? (next) => {
                  const rIdx = inspectCell.rowIdx!;
                  const colName = inspectCell.col!;
                  setEditedCells((prev) => ({
                    ...prev,
                    [rIdx]: { ...(prev[rIdx] ?? {}), [colName]: next },
                  }));
                }
              : undefined
          }
          onClose={() => setInspectCell(null)}
        />
      )}

      {previewSql && (
        <div className="modal-overlay">
          <div className="modal-box structure-preview" role="dialog" aria-modal="true">
            <div className="modal-header">
              <h2>
                <Eye size={17} />
                {locale === "en"
                  ? `Confirm Data Changes (${previewSql.length} statements)`
                  : `确认提交数据变更（${previewSql.length} 条）`}
              </h2>
              <button
                className="icon-btn"
                disabled={saving}
                onClick={() => setPreviewSql(null)}
              >
                <X size={16} />
              </button>
            </div>
            <div className="modal-body">
              <p className="structure-warning">
                <AlertTriangle size={16} />
                {tr(
                  "所有变更将在单个事务中原子执行，任一条失败将全部回滚。请仔细核对以下 SQL：",
                  "All changes will execute atomically in a single transaction and roll back if any statement fails. Please review the SQL below carefully:",
                )}
              </p>
              <pre className="structure-sql">{previewSql.join("\n")}</pre>
            </div>
            <div className="modal-footer">
              <button className="btn" disabled={saving} onClick={() => setPreviewSql(null)}>
                {tr("返回编辑", "Back to Edit")}
              </button>
              <button
                className="btn primary"
                disabled={saving}
                onClick={() => void confirmApply()}
              >
                <Check size={14} />
                {saving ? tr("提交中…", "Applying…") : tr("确认提交", "Confirm & Apply")}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}

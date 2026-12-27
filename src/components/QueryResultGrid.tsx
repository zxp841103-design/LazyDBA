// SQL 查询结果网格（对标 Navicat 查询结果视图：结果内搜索、单元格详情/JSON 查看、导出 CSV/JSON/INSERT、右键复制）
import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Code2,
  Copy,
  Download,
  Eye,
  FileJson,
  Search,
  X,
} from "lucide-react";
import type { QueryResult } from "../services/backend";
import type { DbKind } from "../types/connection";
import { useLocale } from "../i18n/context";
import {
  rowsToCsvText,
  rowsToInsertSql,
  saveTextFile,
} from "../utils/sqlFormat";
import CellViewerModal from "./CellViewerModal";

interface QueryResultGridProps {
  result: QueryResult;
  kind: DbKind;
  defaultTableName?: string;
  onNotice?: (kind: "info" | "error", text: string) => void;
}

function formatCell(v: unknown): string {
  if (v === null || v === undefined) return "NULL";
  if (typeof v === "object") return JSON.stringify(v);
  return String(v);
}

export default function QueryResultGrid({
  result,
  kind,
  defaultTableName,
  onNotice,
}: QueryResultGridProps) {
  const { tr, locale } = useLocale();
  const [activeSetIdx, setActiveSetIdx] = useState(0);
  const [filter, setFilter] = useState("");
  const [inspectCell, setInspectCell] = useState<{ title: string; value: unknown } | null>(null);
  const [ctx, setCtx] = useState<{ x: number; y: number; row: Record<string, unknown>; col: string } | null>(null);
  const [copiedFlag, setCopiedFlag] = useState(false);

  const resultSets = useMemo(
    () => (result.resultSets && result.resultSets.length > 1 ? result.resultSets : null),
    [result],
  );
  const activeResult = resultSets ? resultSets[Math.min(activeSetIdx, resultSets.length - 1)] : result;

  useEffect(() => {
    setActiveSetIdx(0);
    setFilter("");
    setCtx(null);
  }, [result]);

  useEffect(() => {
    if (!ctx) return;
    const close = () => setCtx(null);
    window.addEventListener("click", close);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("resize", close);
    };
  }, [ctx]);

  const filteredRows = useMemo(() => {
    const kw = filter.trim().toLowerCase();
    if (!kw) return activeResult.rows;
    return activeResult.rows.filter((row) =>
      activeResult.columns.some((col) => formatCell(row[col]).toLowerCase().includes(kw)),
    );
  }, [activeResult, filter]);

  async function copyText(text: string, label: string) {
    try {
      await navigator.clipboard.writeText(text);
      onNotice?.("info", locale === "en" ? `Copied ${label}` : `已复制${label}`);
    } catch {
      onNotice?.("error", tr("无法写入剪贴板", "Failed to write to clipboard"));
    }
  }

  async function exportResult(format: "csv" | "json" | "sql") {
    try {
      const base = defaultTableName || "query_result";
      if (format === "csv") {
        const csv = rowsToCsvText(activeResult.columns, filteredRows);
        const saved = await saveTextFile(`${base}.csv`, tr("CSV 文件", "CSV File"), ["csv"], csv);
        if (saved) {
          onNotice?.(
            "info",
            locale === "en"
              ? `Exported ${filteredRows.length} rows to CSV`
              : `已导出 ${filteredRows.length} 行结果到 CSV`,
          );
        }
      } else if (format === "json") {
        const json = JSON.stringify(filteredRows, null, 2);
        const saved = await saveTextFile(`${base}.json`, tr("JSON 文件", "JSON File"), ["json"], json);
        if (saved) {
          onNotice?.(
            "info",
            locale === "en"
              ? `Exported ${filteredRows.length} rows to JSON`
              : `已导出 ${filteredRows.length} 行结果到 JSON`,
          );
        }
      } else {
        const sql = rowsToInsertSql(kind, base, activeResult.columns, filteredRows);
        const saved = await saveTextFile(`${base}-insert.sql`, tr("SQL 脚本", "SQL Script"), ["sql"], sql);
        if (saved) {
          onNotice?.(
            "info",
            locale === "en"
              ? `Exported ${filteredRows.length} INSERT SQL statements`
              : `已导出 ${filteredRows.length} 条 INSERT SQL`,
          );
        }
      }
    } catch (e) {
      onNotice?.("error", locale === "en" ? `Export failed: ${e}` : `导出失败：${e}`);
    }
  }

  return (
    <div className="sql-result">
      {resultSets && (
        <div className="result-set-tabs" role="tablist">
          {resultSets.map((rs, idx) => (
            <button
              key={idx}
              role="tab"
              aria-selected={idx === activeSetIdx}
              className={`result-set-tab ${idx === activeSetIdx ? "active" : ""}`}
              title={rs.statement || undefined}
              onClick={() => {
                setActiveSetIdx(idx);
                setFilter("");
              }}
            >
              <span>{locale === "en" ? `Result ${idx + 1}` : `结果 ${idx + 1}`}</span>
              <span className="tab-badge">{rs.rowCount}</span>
              {rs.truncated && <AlertTriangle size={11} className="text-warn" />}
            </button>
          ))}
        </div>
      )}

      {activeResult.truncated && (
        <div className="result-truncated-banner">
          <AlertTriangle size={13} />
          <span>
            {locale === "en"
              ? `Result truncated at ${(activeResult.maxRows ?? activeResult.rowCount).toLocaleString()} rows to protect memory. Add a LIMIT clause or raise the row cap in the toolbar.`
              : `为防止大结果集占满内存，本次结果已在 ${(activeResult.maxRows ?? activeResult.rowCount).toLocaleString()} 行处安全截断。可添加 LIMIT 或调高上方「行数上限」。`}
          </span>
        </div>
      )}

      <div className="sql-result-meta">
        <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
          <CheckCircle2 size={13} />
          {locale === "en"
            ? `${activeResult.rowCount.toLocaleString()} ${activeResult.rowCount === 1 ? "row" : "rows"}${filter.trim() ? ` (${filteredRows.length.toLocaleString()} shown)` : ""}, ${activeResult.durationMs} ms`
            : `${activeResult.rowCount.toLocaleString()} 行${filter.trim() ? `（筛选显示 ${filteredRows.length.toLocaleString()} 行）` : ""}，耗时 ${activeResult.durationMs} ms`}
        </span>

        {activeResult.rows.length > 0 && (
          <div className="sql-result-actions">
            <div className="result-search-box">
              <Search size={12} />
              <input
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                placeholder={tr("结果内搜索…", "Search results…")}
              />
              {filter && (
                <button className="icon-btn" onClick={() => setFilter("")}>
                  <X size={11} />
                </button>
              )}
            </div>
            <button
              className="btn xs"
              title={tr("复制当前结果集为 JSON", "Copy current results as JSON")}
              onClick={() => {
                void copyText(JSON.stringify(filteredRows, null, 2), tr("结果 JSON", "result JSON"));
                setCopiedFlag(true);
                setTimeout(() => setCopiedFlag(false), 1400);
              }}
            >
              {copiedFlag ? <Check size={12} /> : <Copy size={12} />}
              {tr("复制 JSON", "Copy JSON")}
            </button>
            <button className="btn xs" onClick={() => void exportResult("csv")}>
              <Download size={12} />
              CSV
            </button>
            <button className="btn xs" onClick={() => void exportResult("json")}>
              <FileJson size={12} />
              JSON
            </button>
            {kind !== "redis" && (
              <button className="btn xs" onClick={() => void exportResult("sql")}>
                <Code2 size={12} />
                INSERT
              </button>
            )}
          </div>
        )}
      </div>

      {activeResult.rows.length > 0 && (
        <div className="table-wrap">
          <table>
            <thead>
              <tr>
                <th className="row-num-th">#</th>
                {activeResult.columns.map((c) => (
                  <th key={c}>{c}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {filteredRows.map((row, i) => (
                <tr key={i}>
                  <td className="row-num-td mono">{i + 1}</td>
                  {activeResult.columns.map((c) => {
                    const raw = row[c];
                    const isNull = raw === null || raw === undefined;
                    const text = formatCell(raw);
                    return (
                      <td
                        key={c}
                        className={`mono ${isNull ? "cell-null" : ""}`}
                        title={
                          locale === "en"
                            ? `${text} (Double-click to inspect, right-click for actions)`
                            : `${text}（双击查看详情，右键更多操作）`
                        }
                        onDoubleClick={() =>
                          setInspectCell({
                            title: locale === "en" ? `${c} · Row ${i + 1}` : `${c} · 第 ${i + 1} 行`,
                            value: raw,
                          })
                        }
                        onContextMenu={(e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          setCtx({ x: e.clientX, y: e.clientY, row, col: c });
                        }}
                      >
                        {text}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {ctx && (
        <div
          className="ctx-menu"
          style={{
            left: Math.min(ctx.x, window.innerWidth - 200),
            top: Math.min(ctx.y, window.innerHeight - 220),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            onClick={() => {
              setInspectCell({ title: ctx.col, value: ctx.row[ctx.col] });
              setCtx(null);
            }}
          >
            <Eye size={13} />
            {tr("查看单元格详情 / JSON", "Inspect cell / JSON")}
          </button>
          <button
            onClick={() => {
              void copyText(formatCell(ctx.row[ctx.col]), tr("单元格值", "cell value"));
              setCtx(null);
            }}
          >
            <Copy size={13} />
            {tr("复制单元格值", "Copy cell value")}
          </button>
          <div className="ctx-sep" />
          <button
            onClick={() => {
              void copyText(JSON.stringify(ctx.row, null, 2), tr("该行 JSON", "row JSON"));
              setCtx(null);
            }}
          >
            <FileJson size={13} />
            {tr("复制该行为 JSON", "Copy row as JSON")}
          </button>
          {kind !== "redis" && (
            <button
              onClick={() => {
                void copyText(
                  rowsToInsertSql(kind, defaultTableName || "table_name", activeResult.columns, [ctx.row]),
                  "INSERT SQL",
                );
                setCtx(null);
              }}
            >
              <Code2 size={13} />
              {tr("复制该行为 INSERT SQL", "Copy row as INSERT SQL")}
            </button>
          )}
          <button
            onClick={() => {
              void copyText(rowsToCsvText(activeResult.columns, [ctx.row]), tr("该行 CSV", "row CSV"));
              setCtx(null);
            }}
          >
            <Download size={13} />
            {tr("复制该行为 CSV", "Copy row as CSV")}
          </button>
        </div>
      )}

      {inspectCell && (
        <CellViewerModal
          title={inspectCell.title}
          value={inspectCell.value}
          onClose={() => setInspectCell(null)}
        />
      )}
    </div>
  );
}

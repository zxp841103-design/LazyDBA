// ER 关系图查看器（对标 Navicat「模型 / ER 图」）
// 自动读取当前库所有表、字段与外键关系，支持拖拽表节点、缩放、高亮关联与导出 SVG
import { useEffect, useMemo, useRef, useState } from "react";
import {
  Download,
  GitBranch,
  Key,
  Link2,
  Loader2,
  Maximize2,
  RefreshCw,
  Search,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { useLocale } from "../i18n/context";
import { backend, type TableDetail } from "../services/backend";
import type { ConnectionConfig } from "../types/connection";
import { saveTextFile } from "../utils/sqlFormat";

interface ErDiagramModalProps {
  cfg: ConnectionConfig;
  onClose: () => void;
  onSelectTable: (tableName: string) => void;
}

interface NodePos {
  x: number;
  y: number;
}

const NODE_W = 248;
const HEADER_H = 34;
const ROW_H = 23;
const MAX_VISIBLE_COLS = 16;

function nodeHeight(detail: TableDetail): number {
  const count = Math.min(detail.columns.length, MAX_VISIBLE_COLS);
  const extra = detail.columns.length > MAX_VISIBLE_COLS ? ROW_H : 0;
  return HEADER_H + Math.max(1, count) * ROW_H + extra + 10;
}

function autoLayout(details: TableDetail[]): Record<string, NodePos> {
  const colsPerRow = Math.max(2, Math.ceil(Math.sqrt(details.length)));
  const gapX = 86;
  const gapY = 54;
  // 按被引用次数排序，核心主表排前面
  const refCount = new Map<string, number>();
  for (const d of details) {
    for (const fk of d.foreignKeys ?? []) {
      refCount.set(fk.referencedTable, (refCount.get(fk.referencedTable) ?? 0) + 1);
    }
  }
  const sorted = [...details].sort(
    (a, b) =>
      (refCount.get(b.table.name) ?? 0) - (refCount.get(a.table.name) ?? 0) ||
      a.table.name.localeCompare(b.table.name),
  );

  const positions: Record<string, NodePos> = {};
  const colBottoms = new Array<number>(colsPerRow).fill(36);
  sorted.forEach((d, i) => {
    const colIdx = i % colsPerRow;
    const x = 36 + colIdx * (NODE_W + gapX);
    const y = colBottoms[colIdx];
    positions[d.table.name] = { x, y };
    colBottoms[colIdx] = y + nodeHeight(d) + gapY;
  });
  return positions;
}

export default function ErDiagramModal({ cfg, onClose, onSelectTable }: ErDiagramModalProps) {
  const { tr, locale } = useLocale();
  const [details, setDetails] = useState<TableDetail[]>([]);
  const [positions, setPositions] = useState<Record<string, NodePos>>({});
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [zoom, setZoom] = useState(1);
  const [search, setSearch] = useState("");
  const [selectedTable, setSelectedTable] = useState<string | null>(null);
  const dragging = useRef<{ table: string; startX: number; startY: number; origX: number; origY: number } | null>(null);
  const svgRef = useRef<SVGSVGElement>(null);

  async function loadEr() {
    setLoading(true);
    setError("");
    try {
      const list = await backend.dbSchemaEr(cfg);
      setDetails(list);
      setPositions(autoLayout(list));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void loadEr();
  }, [cfg.id, cfg.database]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const tableMap = useMemo(() => {
    const m = new Map<string, TableDetail>();
    for (const d of details) {
      m.set(d.table.name, d);
      const base = d.table.name.includes(".") ? d.table.name.split(".").pop()! : d.table.name;
      if (!m.has(base)) m.set(base, d);
    }
    return m;
  }, [details]);

  const edges = useMemo(() => {
    const list: {
      id: string;
      fromTable: string;
      fromCol: string;
      toTable: string;
      toCol: string;
      label: string;
    }[] = [];
    for (const d of details) {
      for (const fk of d.foreignKeys ?? []) {
        const target = tableMap.get(fk.referencedTable);
        if (!target) continue;
        list.push({
          id: `${d.table.name}:${fk.name}`,
          fromTable: d.table.name,
          fromCol: fk.columns[0] ?? "",
          toTable: target.table.name,
          toCol: fk.referencedColumns[0] ?? "",
          label: `${fk.columns.join(",")} → ${fk.referencedTable}(${fk.referencedColumns.join(",")})`,
        });
      }
    }
    return list;
  }, [details, tableMap]);

  const relatedTables = useMemo(() => {
    const set = new Set<string>();
    if (!selectedTable) return set;
    set.add(selectedTable);
    for (const e of edges) {
      if (e.fromTable === selectedTable || e.toTable === selectedTable) {
        set.add(e.fromTable);
        set.add(e.toTable);
      }
    }
    return set;
  }, [selectedTable, edges]);

  const canvasSize = useMemo(() => {
    let maxX = 960;
    let maxY = 620;
    for (const d of details) {
      const p = positions[d.table.name];
      if (!p) continue;
      maxX = Math.max(maxX, p.x + NODE_W + 80);
      maxY = Math.max(maxY, p.y + nodeHeight(d) + 80);
    }
    return { width: maxX, height: maxY };
  }, [details, positions]);

  function colYOffset(detail: TableDetail, colName: string): number {
    const idx = detail.columns.findIndex((c) => c.name === colName);
    const clamped = idx < 0 ? 0 : Math.min(idx, MAX_VISIBLE_COLS - 1);
    return HEADER_H + clamped * ROW_H + ROW_H / 2 + 4;
  }

  async function exportSvg() {
    const svg = svgRef.current;
    if (!svg) return;
    const serializer = new XMLSerializer();
    const content = `<?xml version="1.0" encoding="UTF-8"?>\n${serializer.serializeToString(svg)}`;
    await saveTextFile(
      `${cfg.database || cfg.name || "schema"}-er.svg`,
      tr("SVG 矢量图", "SVG Vector Image"),
      ["svg"],
      content,
    );
  }

  return (
    <div className="modal-overlay" onClick={onClose}>
      <div
        className="modal-box er-modal"
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2>
            <GitBranch size={17} />
            {tr("ER 关系图", "ER Diagram")} · {cfg.database || cfg.name}
            <span className="badge-muted">
              {locale === "en"
                ? `${details.length} ${details.length === 1 ? "table" : "tables"} · ${edges.length} ${edges.length === 1 ? "foreign key" : "foreign keys"}`
                : `${details.length} 张表 · ${edges.length} 条外键`}
            </span>
          </h2>
          <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
            <div className="er-search-box">
              <Search size={12} />
              <input
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={tr("高亮表名…", "Highlight table…")}
              />
            </div>
            <button className="btn xs" onClick={() => setZoom((z) => Math.max(0.4, Number((z - 0.1).toFixed(2))))} title={tr("缩小", "Zoom out")}>
              <ZoomOut size={13} />
            </button>
            <span className="mono" style={{ fontSize: 11, minWidth: 40, textAlign: "center" }}>
              {Math.round(zoom * 100)}%
            </span>
            <button className="btn xs" onClick={() => setZoom((z) => Math.min(1.8, Number((z + 0.1).toFixed(2))))} title={tr("放大", "Zoom in")}>
              <ZoomIn size={13} />
            </button>
            <button className="btn xs" onClick={() => { setPositions(autoLayout(details)); setZoom(1); setSelectedTable(null); }} title={tr("重置布局", "Reset layout")}>
              <Maximize2 size={13} />
              {tr("重置", "Reset")}
            </button>
            <button className="btn xs" onClick={() => void loadEr()} disabled={loading}>
              <RefreshCw size={13} />
              {tr("刷新", "Refresh")}
            </button>
            <button className="btn xs primary" onClick={() => void exportSvg()} disabled={details.length === 0}>
              <Download size={13} />
              {tr("导出 SVG", "Export SVG")}
            </button>
            <button className="icon-btn" onClick={onClose}>
              <X size={16} />
            </button>
          </div>
        </div>

        <div
          className="er-canvas-wrap"
          onPointerMove={(e) => {
            const drag = dragging.current;
            if (!drag) return;
            const dx = (e.clientX - drag.startX) / zoom;
            const dy = (e.clientY - drag.startY) / zoom;
            setPositions((prev) => ({
              ...prev,
              [drag.table]: {
                x: Math.max(12, Math.round(drag.origX + dx)),
                y: Math.max(12, Math.round(drag.origY + dy)),
              },
            }));
          }}
          onPointerUp={() => {
            dragging.current = null;
          }}
        >
          {loading ? (
            <div className="loading-hint" style={{ padding: 48 }}>
              <Loader2 className="spin" size={20} />
              {tr("正在分析表结构与外键关系…", "Analyzing table schemas and foreign keys…")}
            </div>
          ) : error ? (
            <p className="group-error" style={{ margin: 20 }}>
              {error}
            </p>
          ) : details.length === 0 ? (
            <div className="empty-hint" style={{ padding: 48 }}>
              <GitBranch size={28} />
              <p>{tr("当前数据库暂无表对象", "No tables found in this database")}</p>
            </div>
          ) : (
            <svg
              ref={svgRef}
              className="er-svg"
              width={canvasSize.width * zoom}
              height={canvasSize.height * zoom}
              viewBox={`0 0 ${canvasSize.width} ${canvasSize.height}`}
              onClick={() => setSelectedTable(null)}
            >
              <defs>
                <marker
                  id="er-arrow"
                  viewBox="0 0 10 10"
                  refX="9"
                  refY="5"
                  markerWidth="7"
                  markerHeight="7"
                  orient="auto-start-reverse"
                >
                  <path d="M 0 1 L 10 5 L 0 9 z" fill="#0f6e56" />
                </marker>
                <marker
                  id="er-arrow-muted"
                  viewBox="0 0 10 10"
                  refX="9"
                  refY="5"
                  markerWidth="7"
                  markerHeight="7"
                  orient="auto-start-reverse"
                >
                  <path d="M 0 1 L 10 5 L 0 9 z" fill="#94a3b8" />
                </marker>
              </defs>

              {/* 外键连线 */}
              {edges.map((edge) => {
                const fromDetail = tableMap.get(edge.fromTable);
                const toDetail = tableMap.get(edge.toTable);
                const p1 = positions[edge.fromTable];
                const p2 = positions[edge.toTable];
                if (!fromDetail || !toDetail || !p1 || !p2) return null;

                const fromLeft = p1.x > p2.x + NODE_W / 2;
                const x1 = fromLeft ? p1.x : p1.x + NODE_W;
                const y1 = p1.y + colYOffset(fromDetail, edge.fromCol);
                const x2 = fromLeft ? p2.x + NODE_W : p2.x;
                const y2 = p2.y + colYOffset(toDetail, edge.toCol);
                const dx = Math.max(48, Math.abs(x2 - x1) * 0.45);
                const cx1 = fromLeft ? x1 - dx : x1 + dx;
                const cx2 = fromLeft ? x2 + dx : x2 - dx;
                const highlighted =
                  !selectedTable ||
                  edge.fromTable === selectedTable ||
                  edge.toTable === selectedTable;

                return (
                  <g key={edge.id} opacity={highlighted ? 1 : 0.22}>
                    <path
                      d={`M ${x1} ${y1} C ${cx1} ${y1}, ${cx2} ${y2}, ${x2} ${y2}`}
                      fill="none"
                      stroke={highlighted ? "#0f6e56" : "#94a3b8"}
                      strokeWidth={highlighted ? 2 : 1.4}
                      markerEnd={highlighted ? "url(#er-arrow)" : "url(#er-arrow-muted)"}
                    >
                      <title>{edge.label}</title>
                    </path>
                  </g>
                );
              })}

              {/* 表节点 */}
              {details.map((d) => {
                const pos = positions[d.table.name] ?? { x: 30, y: 30 };
                const h = nodeHeight(d);
                const kw = search.trim().toLowerCase();
                const matchesSearch = !kw || d.table.name.toLowerCase().includes(kw);
                const dimmed =
                  (selectedTable && !relatedTables.has(d.table.name)) ||
                  (kw && !matchesSearch);
                const visibleCols = d.columns.slice(0, MAX_VISIBLE_COLS);

                return (
                  <g
                    key={d.table.name}
                    transform={`translate(${pos.x}, ${pos.y})`}
                    opacity={dimmed ? 0.28 : 1}
                    style={{ cursor: "grab" }}
                    onClick={(e) => {
                      e.stopPropagation();
                      setSelectedTable(d.table.name);
                    }}
                    onDoubleClick={(e) => {
                      e.stopPropagation();
                      onSelectTable(d.table.name);
                      onClose();
                    }}
                    onPointerDown={(e) => {
                      e.stopPropagation();
                      dragging.current = {
                        table: d.table.name,
                        startX: e.clientX,
                        startY: e.clientY,
                        origX: pos.x,
                        origY: pos.y,
                      };
                    }}
                  >
                    <rect
                      x={0}
                      y={0}
                      width={NODE_W}
                      height={h}
                      rx={8}
                      fill="var(--er-card-bg, #ffffff)"
                      stroke={selectedTable === d.table.name ? "#0f6e56" : "var(--er-card-border, #cbd5e1)"}
                      strokeWidth={selectedTable === d.table.name ? 2.2 : 1.2}
                    />
                    <path
                      d={`M 0 8 Q 0 0 8 0 L ${NODE_W - 8} 0 Q ${NODE_W} 0 ${NODE_W} 8 L ${NODE_W} ${HEADER_H} L 0 ${HEADER_H} Z`}
                      fill={selectedTable === d.table.name ? "#0f6e56" : "#1e293b"}
                    />
                    <text
                      x={12}
                      y={21}
                      fill="#ffffff"
                      fontSize={12.5}
                      fontWeight={600}
                      fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
                    >
                      {d.table.name.length > 26 ? `${d.table.name.slice(0, 25)}…` : d.table.name}
                    </text>

                    {visibleCols.map((col, idx) => {
                      const y = HEADER_H + idx * ROW_H + 17;
                      return (
                        <g key={col.name}>
                          {col.isPrimaryKey ? (
                            <text x={10} y={y} fontSize={10} fill="#d97706" fontWeight={700}>
                              PK
                            </text>
                          ) : col.isForeignKey ? (
                            <text x={10} y={y} fontSize={10} fill="#0284c7" fontWeight={700}>
                              FK
                            </text>
                          ) : (
                            <circle cx={15} cy={y - 3.5} r={2} fill="#94a3b8" />
                          )}
                          <text
                            x={32}
                            y={y}
                            fontSize={11.5}
                            fill="var(--er-text, #1e293b)"
                            fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
                          >
                            {col.name.length > 17 ? `${col.name.slice(0, 16)}…` : col.name}
                          </text>
                          <text
                            x={NODE_W - 10}
                            y={y}
                            textAnchor="end"
                            fontSize={10.5}
                            fill="#64748b"
                            fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
                          >
                            {col.dataType.length > 12 ? `${col.dataType.slice(0, 11)}…` : col.dataType}
                          </text>
                        </g>
                      );
                    })}
                    {d.columns.length > MAX_VISIBLE_COLS && (
                      <text
                        x={12}
                        y={HEADER_H + MAX_VISIBLE_COLS * ROW_H + 16}
                        fontSize={10.5}
                        fill="#64748b"
                      >
                        {locale === "en"
                          ? `… ${d.columns.length - MAX_VISIBLE_COLS} more ${d.columns.length - MAX_VISIBLE_COLS === 1 ? "column" : "columns"}`
                          : `… 还有 ${d.columns.length - MAX_VISIBLE_COLS} 个字段`}
                      </text>
                    )}
                  </g>
                );
              })}
            </svg>
          )}
        </div>

        <div className="modal-footer" style={{ justifyContent: "space-between" }}>
          <span className="muted" style={{ fontSize: 12, display: "inline-flex", alignItems: "center", gap: 12 }}>
            <span><Key size={11} style={{ verticalAlign: "middle", color: "#d97706" }} /> {tr("PK 主键", "PK Primary Key")}</span>
            <span><Link2 size={11} style={{ verticalAlign: "middle", color: "#0284c7" }} /> {tr("FK 外键", "FK Foreign Key")}</span>
            <span>{tr("拖拽节点调整位置 · 单击高亮关联 · 双击跳转至该表", "Drag nodes to reposition · Click to highlight relations · Double-click to open table")}</span>
          </span>
          <button className="btn" onClick={onClose}>
            {tr("关闭", "Close")}
          </button>
        </div>
      </div>
    </div>
  );
}

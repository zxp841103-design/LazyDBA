import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeftRight,
  Clock,
  Moon,
  Search,
  Server,
  Sun,
  Table,
} from "lucide-react";
import type { ConnectionConfig } from "../types/connection";
import type { TableInfo } from "../services/backend";

export interface PaletteItem {
  id: string;
  group: string;
  label: string;
  hint?: string;
  kind: "conn" | "table" | "action";
  onSelect: () => void;
}

interface Props {
  open: boolean;
  onClose: () => void;
  connections: ConnectionConfig[];
  activeTables: TableInfo[];
  activeConnName?: string;
  theme: "light" | "dark";
  onOpenConnection: (cfg: ConnectionConfig) => void;
  onSelectTable: (table: string) => void;
  onSwitchView: (view: "connections" | "query" | "sync" | "sqllog") => void;
  onToggleTheme: () => void;
}

export default function CommandPalette({
  open,
  onClose,
  connections,
  activeTables,
  activeConnName,
  theme,
  onOpenConnection,
  onSelectTable,
  onSwitchView,
  onToggleTheme,
}: Props) {
  const [query, setQuery] = useState("");
  const [activeIdx, setActiveIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setQuery("");
      setActiveIdx(0);
      requestAnimationFrame(() => inputRef.current?.focus());
    }
  }, [open]);

  const items = useMemo<PaletteItem[]>(() => {
    const all: PaletteItem[] = [
      {
        id: "act:theme",
        group: "快捷操作",
        label: theme === "dark" ? "切换到浅色主题 (Light)" : "切换到深色主题 (Dark)",
        hint: "主题",
        kind: "action",
        onSelect: onToggleTheme,
      },
      {
        id: "act:connections",
        group: "快捷操作",
        label: "前往连接管理",
        hint: "视图",
        kind: "action",
        onSelect: () => onSwitchView("connections"),
      },
      {
        id: "act:sync",
        group: "快捷操作",
        label: "前往跨库数据同步",
        hint: "视图",
        kind: "action",
        onSelect: () => onSwitchView("sync"),
      },
      {
        id: "act:sqllog",
        group: "快捷操作",
        label: "前往 SQL 执行日志",
        hint: "视图",
        kind: "action",
        onSelect: () => onSwitchView("sqllog"),
      },
      ...connections.map((cfg): PaletteItem => ({
        id: `conn:${cfg.id}`,
        group: "连接",
        label: cfg.name || cfg.host || cfg.database || cfg.kind,
        hint: `${cfg.kind.toUpperCase()}${cfg.env ? ` · ${cfg.env.toUpperCase()}` : ""}${cfg.readOnly ? " · 只读" : ""}`,
        kind: "conn",
        onSelect: () => onOpenConnection(cfg),
      })),
      ...activeTables.map((t): PaletteItem => ({
        id: `tbl:${t.name}`,
        group: activeConnName ? `当前对象 · ${activeConnName}` : "当前对象",
        label: t.name,
        hint: t.tableType,
        kind: "table",
        onSelect: () => onSelectTable(t.name),
      })),
    ];

    const q = query.trim().toLowerCase();
    if (!q) return all.slice(0, 40);
    return all
      .filter((it) => `${it.label} ${it.hint ?? ""} ${it.group}`.toLowerCase().includes(q))
      .slice(0, 40);
  }, [connections, activeTables, activeConnName, theme, query]);

  useEffect(() => {
    setActiveIdx(0);
  }, [query]);

  if (!open) return null;

  function trigger(item: PaletteItem | undefined) {
    if (!item) return;
    onClose();
    item.onSelect();
  }

  return (
    <div className="modal-overlay cmd-palette-overlay" onClick={onClose}>
      <div
        className="cmd-palette"
        role="dialog"
        aria-modal="true"
        aria-label="全局命令面板"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="cmd-palette-head">
          <Search size={15} className="muted" />
          <input
            ref={inputRef}
            className="cmd-palette-input"
            placeholder="搜索连接、当前库表/Key、视图或切换主题…（↑↓ 选择，Enter 跳转，Esc 关闭）"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                onClose();
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                setActiveIdx((i) => (items.length ? (i + 1) % items.length : 0));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setActiveIdx((i) => (items.length ? (i - 1 + items.length) % items.length : 0));
              } else if (e.key === "Enter") {
                e.preventDefault();
                trigger(items[activeIdx]);
              }
            }}
          />
          <kbd className="cmd-kbd">ESC</kbd>
        </div>
        <div className="cmd-palette-list">
          {items.length === 0 ? (
            <div className="cmd-palette-empty">未找到匹配项</div>
          ) : (
            items.map((item, idx) => (
              <button
                key={item.id}
                className={`cmd-palette-item ${idx === activeIdx ? "active" : ""}`}
                onMouseEnter={() => setActiveIdx(idx)}
                onClick={() => trigger(item)}
              >
                <span className="cmd-palette-icon">
                  {item.kind === "conn" ? (
                    <Server size={13} />
                  ) : item.kind === "table" ? (
                    <Table size={13} />
                  ) : item.id === "act:theme" ? (
                    theme === "dark" ? <Sun size={13} /> : <Moon size={13} />
                  ) : item.id === "act:sync" ? (
                    <ArrowLeftRight size={13} />
                  ) : (
                    <Clock size={13} />
                  )}
                </span>
                <span className="cmd-palette-label">{item.label}</span>
                <span className="cmd-palette-group">{item.group}</span>
                {item.hint && <span className="cmd-palette-hint">{item.hint}</span>}
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}

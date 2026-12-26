// SQL 编辑器：行号栏 + 防抖语法检查 + 智能自动补全 + IDE 快捷键（Tab 缩进 / Ctrl+/ 注释 / 括号引号自动闭合 / 光标行列）
import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, Loader2 } from "lucide-react";
import { backend } from "../services/backend";
import type { DbKind } from "../types/connection";
import type { Locale } from "../i18n";
import { useLocale } from "../i18n/context";

interface SqlSyntaxIssue {
  message: string;
  line?: number;
  column?: number;
}

interface CompletionItem {
  label: string;
  kind: "keyword" | "table" | "column" | "snippet";
  detail?: string;
  insertText?: string;
}

interface SqlEditorProps {
  value: string;
  onChange: (v: string) => void;
  /** Ctrl/Cmd + Enter 执行（若有选中文本则优先传入选中文本） */
  onSubmit: (selectedSql?: string) => void;
  /** Ctrl/Cmd + Shift + F 格式化 */
  onFormat?: () => void;
  /** 选中文本变化回调 */
  onSelectionChange?: (selectedSql: string) => void;
  placeholder?: string;
  /** 当前连接类型：决定解析方言与引号风格；redis 不检查不补全 */
  kind: DbKind;
  /** 表名列表（补全源） */
  tables?: string[];
  /** 当前打开表的列名（补全源，无则为空） */
  columns?: string[];
  locale?: Locale;
}

const KEYWORDS_COMMON = [
  "SELECT", "DISTINCT", "FROM", "WHERE", "GROUP BY", "ORDER BY", "HAVING",
  "LIMIT", "OFFSET", "INSERT INTO", "VALUES", "UPDATE", "SET", "DELETE FROM",
  "CREATE TABLE", "ALTER TABLE", "DROP TABLE", "TRUNCATE TABLE",
  "ADD COLUMN", "DROP COLUMN", "PRIMARY KEY", "NOT NULL", "NULL", "DEFAULT",
  "AND", "OR", "NOT", "IN", "LIKE", "BETWEEN", "IS", "EXISTS",
  "JOIN", "LEFT JOIN", "RIGHT JOIN", "INNER JOIN", "ON", "AS",
  "ASC", "DESC", "UNION", "UNION ALL", "CASE", "WHEN", "THEN", "ELSE", "END",
  "COUNT", "SUM", "AVG", "MAX", "MIN", "COALESCE", "NULLIF",
  "BEGIN", "COMMIT", "ROLLBACK", "WITH", "EXPLAIN",
];

const KEYWORDS_PG = [
  "ILIKE", "RETURNING", "DISTINCT ON", "ON CONFLICT", "DO UPDATE", "DO NOTHING",
  "LATERAL", "SIMILAR TO", "CAST", "INTERVAL", "JSONB", "JSON", "UUID", "BOOLEAN",
  "SERIAL", "BIGSERIAL", "TEXT", "NUMERIC", "TIMESTAMP", "TIMESTAMPTZ", "ARRAY",
  "ANY", "SOME", "FETCH FIRST", "ONLY", "NOW()", "CURRENT_TIMESTAMP",
  "GENERATE_SERIES", "STRING_AGG", "ARRAY_AGG", "DATE_TRUNC", "GREATEST",
  "LEAST", "EXTRACT", "TO_CHAR", "TO_DATE",
];

const KEYWORDS_MYSQL = [
  "ON DUPLICATE KEY UPDATE", "IFNULL", "NOW()", "AUTO_INCREMENT", "ENGINE",
  "UNSIGNED", "TINYINT", "DATETIME", "CONCAT", "IF", "GROUP_CONCAT", "DATE_FORMAT",
];

const KEYWORDS_SQLITE = [
  "AUTOINCREMENT", "IFNULL", "INTEGER", "REAL", "BLOB", "PRAGMA", "STRFTIME",
];

const SNIPPETS_COMMON: CompletionItem[] = [
  { label: "SELECT * FROM … LIMIT 100;", kind: "snippet", insertText: "SELECT * FROM  LIMIT 100;" },
  { label: "SELECT COUNT(*) FROM …", kind: "snippet", insertText: "SELECT COUNT(*) FROM " },
  { label: "WITH cte AS (…)", kind: "snippet", insertText: "WITH cte AS (\n  SELECT *\n  FROM \n)\nSELECT * FROM cte;" },
];

const SNIPPETS_PG: CompletionItem[] = [
  { label: "ON CONFLICT (…) DO UPDATE SET …", kind: "snippet", insertText: "ON CONFLICT () DO UPDATE SET " },
  { label: "ON CONFLICT (…) DO NOTHING", kind: "snippet", insertText: "ON CONFLICT () DO NOTHING" },
  { label: "RETURNING *", kind: "snippet", insertText: "RETURNING *" },
  { label: "ILIKE '%…%'", kind: "snippet", insertText: "ILIKE '%%'" },
  { label: ":: type cast", kind: "snippet", insertText: "::" },
];

const MAX_ITEMS = 30;

const AUTO_CLOSE_PAIRS: Record<string, string> = {
  "(": ")",
  "'": "'",
  '"': '"',
  "`": "`",
};

function tokenBefore(text: string, caret: number): { token: string; start: number } {
  let start = caret;
  while (start > 0 && /[\w.$]/.test(text[start - 1])) start--;
  if (start > 0 && (text[start - 1] === '"' || text[start - 1] === "`")) start--;
  return { token: text.slice(start, caret), start };
}

function tableContext(text: string, tokenStart: number): boolean {
  return /(?:FROM|JOIN|INTO|UPDATE|TABLE)\s+$/i.test(text.slice(0, tokenStart));
}

function quoteIdent(kind: DbKind, name: string): string {
  const plain = /^[A-Za-z_][A-Za-z0-9_$]*$/.test(name);
  switch (kind) {
    case "postgres":
      return `"${name.replace(/"/g, '""')}"`;
    case "mysql":
      return plain ? name : `\`${name.replace(/`/g, "``")}\``;
    case "sqlite":
      return plain ? name : `"${name.replace(/"/g, '""')}"`;
    default:
      return name;
  }
}

function keywordsFor(kind: DbKind): string[] {
  switch (kind) {
    case "postgres":
      return [...KEYWORDS_COMMON, ...KEYWORDS_PG];
    case "mysql":
      return [...KEYWORDS_COMMON, ...KEYWORDS_MYSQL];
    case "sqlite":
      return [...KEYWORDS_COMMON, ...KEYWORDS_SQLITE];
    default:
      return KEYWORDS_COMMON;
  }
}

function snippetsFor(kind: DbKind): CompletionItem[] {
  return kind === "postgres" ? [...SNIPPETS_COMMON, ...SNIPPETS_PG] : SNIPPETS_COMMON;
}

function kindChar(kind: CompletionItem["kind"]): string {
  switch (kind) {
    case "table": return "T";
    case "column": return "C";
    case "snippet": return "S";
    default: return "K";
  }
}

function caretLineCol(text: string, pos: number): { line: number; col: number } {
  const before = text.slice(0, pos);
  const lastNl = before.lastIndexOf("\n");
  const line = before.split("\n").length;
  const col = lastNl < 0 ? pos + 1 : pos - lastNl;
  return { line, col };
}

export default function SqlEditor({
  value,
  onChange,
  onSubmit,
  onFormat,
  onSelectionChange,
  placeholder,
  kind,
  tables = [],
  columns = [],
  locale: localeProp,
}: SqlEditorProps) {
  const { locale: ctxLocale } = useLocale();
  const activeLocale = localeProp ?? ctxLocale;
  const [issues, setIssues] = useState<SqlSyntaxIssue[] | null>(null);
  const [checking, setChecking] = useState(false);
  const lastChecked = useRef<string | null>(null);

  useEffect(() => {
    if (!value.trim() || kind === "redis") {
      lastChecked.current = value;
      setIssues(null);
      setChecking(false);
      return;
    }
    const timer = setTimeout(() => {
      if (lastChecked.current === value) return;
      lastChecked.current = value;
      setChecking(true);
      backend
        .sqlCheck(kind, value)
        .then((r) => setIssues(r))
        .catch(() => setIssues(null))
        .finally(() => setChecking(false));
    }, 400);
    return () => clearTimeout(timer);
  }, [value, kind]);

  const taRef = useRef<HTMLTextAreaElement>(null);
  const gutterRef = useRef<HTMLDivElement>(null);
  const mirrorRef = useRef<HTMLDivElement>(null);
  const [caret, setCaret] = useState(0);
  const [open, setOpen] = useState(false);
  const [manualOpen, setManualOpen] = useState(false);
  const [active, setActive] = useState(0);
  const [pos, setPos] = useState({ top: 0, left: 0 });

  const lineCount = useMemo(() => Math.max(1, value.split("\n").length), [value]);
  const { line: curLine, col: curCol } = useMemo(() => caretLineCol(value, caret), [value, caret]);

  const syncCaret = () => {
    const ta = taRef.current;
    if (ta) setCaret(ta.selectionStart);
  };

  const { token, start: tokenStart } = tokenBefore(value, caret);
  const isTableCtx = tableContext(value, tokenStart);

  const items: CompletionItem[] = (() => {
    if (kind === "redis" || (token.length === 0 && !manualOpen)) return [];
    const q = token.replace(/^["`]/, "").toLowerCase();
    const pool: CompletionItem[] = [];
    if (isTableCtx) {
      for (const t of tables) pool.push({ label: t, kind: "table", insertText: quoteIdent(kind, t) });
    } else {
      for (const c of columns) pool.push({ label: c, kind: "column", insertText: quoteIdent(kind, c) });
      pool.push(...snippetsFor(kind));
      for (const k of keywordsFor(kind)) pool.push({ label: k, kind: "keyword" });
      for (const t of tables) pool.push({ label: t, kind: "table", insertText: quoteIdent(kind, t) });
    }
    const seen = new Set<string>();
    const dedup = pool.filter((it) => {
      const key = `${it.kind}:${it.label}`;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
    if (!q) return dedup.slice(0, MAX_ITEMS);
    const prefix = dedup.filter((it) => it.label.toLowerCase().startsWith(q));
    const rest = dedup.filter(
      (it) => !it.label.toLowerCase().startsWith(q) && it.label.toLowerCase().includes(q),
    );
    return [...prefix, ...rest].slice(0, MAX_ITEMS);
  })();

  useEffect(() => {
    const ta = taRef.current;
    const mirror = mirrorRef.current;
    if (!ta || !mirror || (token.length === 0 && !manualOpen) || items.length === 0) {
      setOpen(false);
      return;
    }
    const style = getComputedStyle(ta);
    mirror.style.font = style.font;
    mirror.style.lineHeight = style.lineHeight;
    mirror.style.letterSpacing = style.letterSpacing;
    mirror.style.padding = style.padding;
    mirror.style.boxSizing = "border-box";
    mirror.style.width = `${ta.clientWidth}px`;
    mirror.textContent = value.slice(0, caret);
    const marker = document.createElement("span");
    marker.textContent = "\u200b";
    mirror.appendChild(marker);
    const lineH = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.5;
    const gutterW = gutterRef.current?.offsetWidth ?? 0;
    let top = ta.offsetTop + marker.offsetTop - ta.scrollTop + lineH + 4;
    let left = gutterW + marker.offsetLeft - ta.scrollLeft;
    const wrapW = ta.parentElement?.clientWidth ?? ta.clientWidth;
    left = Math.max(gutterW, Math.min(left, wrapW - 280));
    if (top + 240 > ta.clientHeight) top = Math.max(4, ta.offsetTop + marker.offsetTop - ta.scrollTop - 240);
    setPos({ top, left });
    setOpen(true);
    setActive(0);
  }, [token, items.length, caret, value, manualOpen]);

  function accept(item: CompletionItem) {
    const ta = taRef.current;
    const insert = item.insertText ?? item.label;
    const next = value.slice(0, tokenStart) + insert + value.slice(caret);
    onChange(next);
    setOpen(false);
    setManualOpen(false);
    const nc = tokenStart + insert.length;
    requestAnimationFrame(() => {
      if (!ta) return;
      ta.focus();
      ta.setSelectionRange(nc, nc);
      setCaret(nc);
    });
  }

  function applySelectionEdit(nextValue: string, selStart: number, selEnd: number) {
    const ta = taRef.current;
    onChange(nextValue);
    requestAnimationFrame(() => {
      if (!ta) return;
      ta.focus();
      ta.setSelectionRange(selStart, selEnd);
      setCaret(selStart);
    });
  }

  function handleToggleComment(ta: HTMLTextAreaElement) {
    const start = ta.selectionStart;
    const end = ta.selectionEnd;
    const lineStart = value.lastIndexOf("\n", start - 1) + 1;
    const nextNl = value.indexOf("\n", end);
    const lineEnd = nextNl === -1 ? value.length : nextNl;
    const block = value.slice(lineStart, lineEnd);
    const lines = block.split("\n");
    const allCommented = lines.every((l) => l.trim() === "" || /^\s*--/.test(l));
    const transformed = lines.map((l) => {
      if (l.trim() === "") return l;
      return allCommented ? l.replace(/^(\s*)--\s?/, "$1") : `-- ${l}`;
    });
    const replaced = transformed.join("\n");
    const next = value.slice(0, lineStart) + replaced + value.slice(lineEnd);
    applySelectionEdit(next, lineStart, lineStart + replaced.length);
  }

  function handleIndent(ta: HTMLTextAreaElement, outdent: boolean) {
    const start = ta.selectionStart;
    const end = ta.selectionEnd;
    if (!outdent && start === end) {
      const next = value.slice(0, start) + "  " + value.slice(end);
      applySelectionEdit(next, start + 2, start + 2);
      return;
    }
    const lineStart = value.lastIndexOf("\n", start - 1) + 1;
    const nextNl = value.indexOf("\n", end);
    const lineEnd = nextNl === -1 ? value.length : nextNl;
    const lines = value.slice(lineStart, lineEnd).split("\n");
    const transformed = lines.map((l) =>
      outdent ? l.replace(/^( {1,2}|\t)/, "") : `  ${l}`,
    );
    const replaced = transformed.join("\n");
    const next = value.slice(0, lineStart) + replaced + value.slice(lineEnd);
    applySelectionEdit(next, lineStart, lineStart + replaced.length);
  }

  const issue = issues?.[0];
  const isEn = activeLocale === "en";

  return (
    <div className="sql-editor-wrap">
      <div className="sql-editor-body">
        <div ref={gutterRef} className="sql-gutter" aria-hidden="true">
          {Array.from({ length: lineCount }, (_, idx) => (
            <div
              key={idx + 1}
              className={`sql-gutter-line ${idx + 1 === curLine ? "active" : ""}`}
            >
              {idx + 1}
            </div>
          ))}
        </div>
        <textarea
          ref={taRef}
          className="sql-area"
          value={value}
          placeholder={placeholder}
          spellCheck={false}
          onScroll={(e) => {
            if (gutterRef.current) {
              gutterRef.current.scrollTop = e.currentTarget.scrollTop;
            }
          }}
          onChange={(e) => {
            setManualOpen(false);
            onChange(e.target.value);
            setCaret(e.target.selectionStart);
            onSelectionChange?.("");
          }}
          onClick={(e) => {
            setManualOpen(false);
            syncCaret();
            const ta = e.currentTarget;
            onSelectionChange?.(
              ta.selectionStart !== ta.selectionEnd
                ? ta.value.slice(ta.selectionStart, ta.selectionEnd).trim()
                : "",
            );
          }}
          onKeyUp={(e) => {
            syncCaret();
            const ta = e.currentTarget;
            onSelectionChange?.(
              ta.selectionStart !== ta.selectionEnd
                ? ta.value.slice(ta.selectionStart, ta.selectionEnd).trim()
                : "",
            );
          }}
          onSelect={(e) => {
            syncCaret();
            const ta = e.currentTarget;
            onSelectionChange?.(
              ta.selectionStart !== ta.selectionEnd
                ? ta.value.slice(ta.selectionStart, ta.selectionEnd).trim()
                : "",
            );
          }}
          onBlur={() =>
            setTimeout(() => {
              setOpen(false);
              setManualOpen(false);
            }, 120)
          }
          onKeyDown={(e) => {
            const ta = e.currentTarget;
            // Ctrl/Cmd + Enter 执行
            if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
              e.preventDefault();
              const sel =
                ta.selectionStart !== ta.selectionEnd
                  ? ta.value.slice(ta.selectionStart, ta.selectionEnd).trim()
                  : "";
              onSubmit(sel || undefined);
              return;
            }
            // Ctrl/Cmd + / 切换行注释
            if ((e.ctrlKey || e.metaKey) && e.key === "/" && kind !== "redis") {
              e.preventDefault();
              handleToggleComment(ta);
              return;
            }
            // Ctrl/Cmd + Shift + F 格式化 SQL
            if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "f" && onFormat) {
              e.preventDefault();
              onFormat();
              return;
            }
            // Ctrl + Space 手动唤起补全
            if (e.ctrlKey && e.code === "Space" && kind !== "redis") {
              e.preventDefault();
              setManualOpen(true);
              return;
            }
            // 自动补全导航
            if (open && items.length > 0) {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setActive((i) => (i + 1) % items.length);
                return;
              }
              if (e.key === "ArrowUp") {
                e.preventDefault();
                setActive((i) => (i - 1 + items.length) % items.length);
                return;
              }
              if (e.key === "Enter" || e.key === "Tab") {
                e.preventDefault();
                accept(items[active]);
                return;
              }
              if (e.key === "Escape") {
                setOpen(false);
                setManualOpen(false);
                return;
              }
            }
            // Tab / Shift+Tab 缩进与反缩进
            if (e.key === "Tab") {
              e.preventDefault();
              handleIndent(ta, e.shiftKey);
              return;
            }
            // 括号与引号自动闭合 / 包裹选中文本
            if (!e.ctrlKey && !e.metaKey && !e.altKey && AUTO_CLOSE_PAIRS[e.key]) {
              const close = AUTO_CLOSE_PAIRS[e.key];
              const start = ta.selectionStart;
              const end = ta.selectionEnd;
              if (start !== end) {
                e.preventDefault();
                const wrapped = e.key + value.slice(start, end) + close;
                const next = value.slice(0, start) + wrapped + value.slice(end);
                applySelectionEdit(next, start + 1, end + 1);
              } else if (e.key === "(") {
                e.preventDefault();
                const next = value.slice(0, start) + "()" + value.slice(end);
                applySelectionEdit(next, start + 1, start + 1);
              }
            }
          }}
        />
      </div>
      {/* 光标坐标测量镜像（不可见） */}
      <div ref={mirrorRef} className="sql-caret-mirror" aria-hidden="true" />
      {open && items.length > 0 && (
        <div className="sql-popup" style={{ top: pos.top, left: pos.left }}>
          {items.map((it, i) => (
            <div
              key={`${it.kind}:${it.label}`}
              className={`sql-popup-item ${i === active ? "active" : ""}`}
              onMouseEnter={() => setActive(i)}
              onMouseDown={(e) => {
                e.preventDefault();
                accept(it);
              }}
            >
              <span className={`sql-popup-kind ${it.kind}`}>{kindChar(it.kind)}</span>
              <span className="sql-popup-label">{it.label}</span>
              {it.detail && <span className="sql-popup-detail">{it.detail}</span>}
            </div>
          ))}
        </div>
      )}
      <div
        className={`sql-syntax-bar ${
          issue ? "error" : checking ? "muted" : issues && issues.length === 0 && value.trim() ? "ok" : "muted"
        }`}
        role={issue ? "alert" : undefined}
      >
        {issue ? (
          <>
            <AlertTriangle size={13} />
            <span>
              {isEn
                ? `Syntax error${issue.line ? ` (Ln ${issue.line}, Col ${issue.column})` : ""}: ${issue.message}`
                : `语法错误${issue.line ? `（第 ${issue.line} 行, 第 ${issue.column} 列）` : ""}：${issue.message}`}
            </span>
          </>
        ) : checking ? (
          <>
            <Loader2 className="spin" size={13} />
            <span>{isEn ? "Checking syntax…" : "语法检查中…"}</span>
          </>
        ) : issues && issues.length === 0 && value.trim() ? (
          <>
            <CheckCircle2 size={13} />
            <span>{isEn ? "Syntax OK" : "语法检查通过"}</span>
          </>
        ) : (
          <span>
            {isEn
              ? "Ctrl+/ Comment · Tab Indent · Ctrl+Space Complete · Ctrl+Shift+F Format"
              : "Ctrl+/ 注释 · Tab 缩进 · Ctrl+Space 补全 · Ctrl+Shift+F 格式化"}
          </span>
        )}
        <span className="sql-cursor-pos">
          {isEn ? `Ln ${curLine}, Col ${curCol}` : `第 ${curLine} 行, 第 ${curCol} 列`}
        </span>
      </div>
    </div>
  );
}

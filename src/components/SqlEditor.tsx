// SQL 编辑器（基于 CodeMirror 6）：SQL 语法高亮 + 多表/别名字段智能补全 + 实时内联语法诊断波浪线 + IDE 快捷键
import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, Loader2 } from "lucide-react";
import { Compartment, EditorState, Prec } from "@codemirror/state";
import {
  EditorView,
  drawSelection,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
  placeholder as cmPlaceholder,
} from "@codemirror/view";
import {
  defaultKeymap,
  history,
  historyKeymap,
  indentWithTab,
  toggleComment,
} from "@codemirror/commands";
import {
  HighlightStyle,
  bracketMatching,
  syntaxHighlighting,
} from "@codemirror/language";
import {
  acceptCompletion,
  autocompletion,
  closeBrackets,
  closeBracketsKeymap,
  completionStatus,
  startCompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import {
  lintGutter,
  setDiagnostics,
  type Diagnostic,
} from "@codemirror/lint";
import {
  MSSQL,
  MariaSQL,
  MySQL,
  PostgreSQL,
  SQLite,
  StandardSQL,
  sql as cmSql,
} from "@codemirror/lang-sql";
import { tags } from "@lezer/highlight";
import { backend } from "../services/backend";
import type { DbKind } from "../types/connection";
import type { Locale } from "../i18n";
import { useLocale } from "../i18n/context";
import { extractSqlTableAliases } from "../utils/sqlAlias";

interface SqlSyntaxIssue {
  message: string;
  line?: number;
  column?: number;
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
  /** 当前库已缓存的表列映射（支持多表 JOIN / 别名 `u.` 智能补全） */
  tableSchemas?: Record<string, string[]>;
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

const SNIPPETS_COMMON: Completion[] = [
  { label: "SELECT * FROM … LIMIT 100;", type: "text", detail: "snippet", apply: "SELECT * FROM  LIMIT 100;" },
  { label: "SELECT COUNT(*) FROM …", type: "text", detail: "snippet", apply: "SELECT COUNT(*) FROM " },
  { label: "WITH cte AS (…)", type: "text", detail: "snippet", apply: "WITH cte AS (\n  SELECT *\n  FROM \n)\nSELECT * FROM cte;" },
];

const SNIPPETS_PG: Completion[] = [
  { label: "ON CONFLICT (…) DO UPDATE SET …", type: "text", detail: "snippet", apply: "ON CONFLICT () DO UPDATE SET " },
  { label: "ON CONFLICT (…) DO NOTHING", type: "text", detail: "snippet", apply: "ON CONFLICT () DO NOTHING" },
  { label: "RETURNING *", type: "text", detail: "snippet", apply: "RETURNING *" },
  { label: "ILIKE '%…%'", type: "text", detail: "snippet", apply: "ILIKE '%%'" },
];

const sqlHighlightStyle = HighlightStyle.define([
  { tag: tags.keyword, color: "var(--cm-kw)", fontWeight: "600" },
  { tag: [tags.string, tags.special(tags.string)], color: "var(--cm-str)" },
  { tag: [tags.number, tags.bool, tags.null], color: "var(--cm-num)" },
  { tag: [tags.comment, tags.lineComment, tags.blockComment], color: "var(--cm-comment)", fontStyle: "italic" },
  { tag: [tags.operator, tags.punctuation], color: "var(--cm-op)" },
  { tag: [tags.function(tags.variableName), tags.standard(tags.name)], color: "var(--cm-fn)" },
  { tag: [tags.typeName, tags.className], color: "var(--cm-type)" },
  { tag: [tags.propertyName, tags.variableName], color: "var(--cm-ident)" },
]);

function dialectFor(kind: DbKind) {
  switch (kind) {
    case "mysql":
    case "tidb":
    case "oceanbase":
      return MySQL;
    case "mariadb":
      return MariaSQL;
    case "postgres":
      return PostgreSQL;
    case "sqlite":
    case "duckdb":
      return SQLite;
    case "mssql":
      return MSSQL;
    default:
      return StandardSQL;
  }
}

function quoteIdent(kind: DbKind, name: string): string {
  const plain = /^[A-Za-z_][A-Za-z0-9_$]*$/.test(name);
  switch (kind) {
    case "postgres":
      return `"${name.replace(/"/g, '""')}"`;
    case "mysql":
    case "mariadb":
    case "tidb":
    case "oceanbase":
    case "clickhouse":
      return plain ? name : `\`${name.replace(/`/g, "``")}\``;
    case "mssql":
      return plain ? name : `[${name.replace(/\]/g, "]]")}]`;
    case "sqlite":
    case "duckdb":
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
    case "mariadb":
    case "tidb":
    case "oceanbase":
      return [...KEYWORDS_COMMON, ...KEYWORDS_MYSQL];
    case "sqlite":
    case "duckdb":
      return [...KEYWORDS_COMMON, ...KEYWORDS_SQLITE];
    default:
      return KEYWORDS_COMMON;
  }
}

function snippetsFor(kind: DbKind): Completion[] {
  return kind === "postgres" ? [...SNIPPETS_COMMON, ...SNIPPETS_PG] : SNIPPETS_COMMON;
}

function lookupTableCols(
  tableName: string,
  schemas: Record<string, string[]>,
): string[] | undefined {
  if (schemas[tableName]) return schemas[tableName];
  const lower = tableName.toLowerCase();
  for (const [k, cols] of Object.entries(schemas)) {
    const base = k.includes(".") ? k.slice(k.lastIndexOf(".") + 1) : k;
    if (k.toLowerCase() === lower || base.toLowerCase() === lower) {
      return cols;
    }
  }
  return undefined;
}

function issueToOffset(doc: EditorState["doc"], line?: number, column?: number): { from: number; to: number } {
  const clampedLine = Math.min(Math.max(line ?? 1, 1), doc.lines);
  const lineInfo = doc.line(clampedLine);
  const colOffset = Math.min(Math.max((column ?? 1) - 1, 0), lineInfo.length);
  const from = lineInfo.from + colOffset;
  const to = Math.min(Math.max(from + 1, lineInfo.to), doc.length);
  return { from: Math.min(from, doc.length), to };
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
  tableSchemas = {},
  locale: localeProp,
}: SqlEditorProps) {
  const { locale: ctxLocale } = useLocale();
  const activeLocale = localeProp ?? ctxLocale;
  const isEn = activeLocale === "en";

  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const langCompartment = useRef(new Compartment());
  const placeholderCompartment = useRef(new Compartment());

  // 用 ref 持有最新回调和数据源，避免频繁重建 EditorView 丢失撤销栈和滚动位置
  const propsRef = useRef({
    onChange,
    onSubmit,
    onFormat,
    onSelectionChange,
    kind,
    tables,
    columns,
    tableSchemas,
    isEn,
  });
  propsRef.current = {
    onChange,
    onSubmit,
    onFormat,
    onSelectionChange,
    kind,
    tables,
    columns,
    tableSchemas,
    isEn,
  };

  const [issues, setIssues] = useState<SqlSyntaxIssue[] | null>(null);
  const [checking, setChecking] = useState(false);
  const [caret, setCaret] = useState<{ line: number; col: number }>({ line: 1, col: 1 });
  const [selLen, setSelLen] = useState(0);
  const lastChecked = useRef<string | null>(null);

  const supportsSqlFeatures = kind !== "redis" && kind !== "mongodb";

  const completionSource = useMemo(() => {
    return (ctx: CompletionContext): CompletionResult | null => {
      const { kind: k, tables: tbls, columns: cols, tableSchemas: schemas, isEn: en } = propsRef.current;
      if (k === "redis" || k === "mongodb") return null;

      const docText = ctx.state.doc.toString();

      // 1. 优先处理 `alias.` / `table.` 成员列补全（支持 FROM / JOIN 别名解析）
      const dotMatch = ctx.matchBefore(/[`"\[]?[A-Za-z_][\w$]*[`"\]]?\.[A-Za-z0-9_$]*/);
      if (dotMatch) {
        const dotIdx = dotMatch.text.lastIndexOf(".");
        const rawQualifier = dotMatch.text.slice(0, dotIdx).replace(/[`"\[\]]/g, "");
        const colPrefix = dotMatch.text.slice(dotIdx + 1).toLowerCase();
        const aliases = extractSqlTableAliases(docText);
        const resolvedTable = aliases[rawQualifier.toLowerCase()] ?? rawQualifier;
        const matchedCols = lookupTableCols(resolvedTable, schemas);
        if (matchedCols && matchedCols.length > 0) {
          const options: Completion[] = matchedCols
            .filter((c) => !colPrefix || c.toLowerCase().includes(colPrefix))
            .map((c) => ({
              label: c,
              type: "property",
              detail: resolvedTable,
              apply: quoteIdent(k, c),
              boost: c.toLowerCase().startsWith(colPrefix) ? 20 : 10,
            }));
          if (options.length > 0) {
            return {
              from: dotMatch.from + dotIdx + 1,
              options,
              validFor: /^[A-Za-z0-9_$]*$/,
            };
          }
        }
      }

      // 2. 常规关键字 / 片段 / 表名 / 列名补全
      const word = ctx.matchBefore(/[`"]?[A-Za-z0-9_$]+/);
      if (!word && !ctx.explicit) return null;
      const from = word ? word.from : ctx.pos;
      const query = (word ? word.text : "").replace(/^[`"]/, "").toLowerCase();
      if (!ctx.explicit && query.length < 1) return null;

      const beforeToken = docText.slice(Math.max(0, from - 40), from);
      const inTableCtx = /(?:FROM|JOIN|INTO|UPDATE|TABLE)\s+$/i.test(beforeToken);

      const options: Completion[] = [];
      const seen = new Set<string>();

      const push = (item: Completion) => {
        const key = `${item.type ?? ""}:${item.label.toLowerCase()}`;
        if (seen.has(key)) return;
        seen.add(key);
        options.push(item);
      };

      // 表名
      for (const t of tbls) {
        if (!query || t.toLowerCase().includes(query)) {
          push({
            label: t,
            type: "class",
            detail: en ? "table" : "表",
            apply: quoteIdent(k, t),
            boost: (inTableCtx ? 40 : 15) + (t.toLowerCase().startsWith(query) ? 10 : 0),
          });
        }
      }

      // 从当前 SQL 中已出现的表收集列，加上当前选中表列
      const aliases = extractSqlTableAliases(docText);
      const activeSqlCols = new Map<string, string>();
      for (const tbl of new Set(Object.values(aliases))) {
        const tCols = lookupTableCols(tbl, schemas);
        if (tCols) {
          for (const c of tCols) {
            if (!activeSqlCols.has(c)) activeSqlCols.set(c, tbl);
          }
        }
      }
      for (const c of cols) {
        if (!activeSqlCols.has(c)) activeSqlCols.set(c, en ? "column" : "列");
      }
      for (const [colName, origin] of activeSqlCols.entries()) {
        if (!query || colName.toLowerCase().includes(query)) {
          push({
            label: colName,
            type: "property",
            detail: origin,
            apply: quoteIdent(k, colName),
            boost: (!inTableCtx ? 30 : 5) + (colName.toLowerCase().startsWith(query) ? 10 : 0),
          });
        }
      }

      // 关键字
      for (const kw of keywordsFor(k)) {
        if (!query || kw.toLowerCase().includes(query)) {
          push({
            label: kw,
            type: "keyword",
            detail: en ? "keyword" : "关键字",
            boost: kw.toLowerCase().startsWith(query) ? 8 : 1,
          });
        }
      }

      // 常用片段
      if (!inTableCtx) {
        for (const sn of snippetsFor(k)) {
          if (!query || sn.label.toLowerCase().includes(query)) {
            push({ ...sn, boost: 2 });
          }
        }
      }

      if (options.length === 0) return null;
      return {
        from,
        options: options.slice(0, 40),
        validFor: /^[`"]?[A-Za-z0-9_$]*$/,
      };
    };
  }, []);

  // 初始化 CodeMirror 6 EditorView（仅挂载一次）
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    const customKeymap = Prec.highest(
      keymap.of([
        {
          key: "Mod-Enter",
          run: (view) => {
            const sel = view.state.selection.main;
            const selected = sel.empty
              ? ""
              : view.state.sliceDoc(sel.from, sel.to).trim();
            propsRef.current.onSubmit(selected || undefined);
            return true;
          },
        },
        {
          key: "Mod-Shift-f",
          run: () => {
            if (propsRef.current.onFormat) {
              propsRef.current.onFormat();
              return true;
            }
            return false;
          },
        },
        {
          key: "Mod-/",
          run: toggleComment,
        },
        {
          key: "Tab",
          run: (view) => {
            // 补全弹窗打开或正在弹出时：Tab 仅采纳补全，彻底阻断落入 indentWithTab 导致整行缩进
            if (acceptCompletion(view)) return true;
            if (completionStatus(view.state) !== null) return true;
            return false;
          },
        },
        {
          key: "Ctrl-Space",
          run: startCompletion,
        },
      ]),
    );

    const state = EditorState.create({
      doc: value,
      extensions: [
        lineNumbers(),
        highlightActiveLineGutter(),
        highlightActiveLine(),
        history(),
        drawSelection(),
        bracketMatching(),
        closeBrackets(),
        lintGutter(),
        syntaxHighlighting(sqlHighlightStyle),
        langCompartment.current.of(
          supportsSqlFeatures ? cmSql({ dialect: dialectFor(kind) }) : [],
        ),
        placeholderCompartment.current.of(
          placeholder ? cmPlaceholder(placeholder) : [],
        ),
        autocompletion({
          override: [completionSource],
          activateOnTyping: true,
          interactionDelay: 0,
          maxRenderedOptions: 30,
        }),
        customKeymap,
        keymap.of([
          ...closeBracketsKeymap,
          ...defaultKeymap,
          ...historyKeymap,
          indentWithTab,
        ]),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) {
            const nextText = update.state.doc.toString();
            propsRef.current.onChange(nextText);
          }
          if (update.selectionSet || update.docChanged) {
            const sel = update.state.selection.main;
            const lineInfo = update.state.doc.lineAt(sel.head);
            setCaret({ line: lineInfo.number, col: sel.head - lineInfo.from + 1 });
            const selected = sel.empty
              ? ""
              : update.state.sliceDoc(sel.from, sel.to).trim();
            setSelLen(sel.empty ? 0 : Math.abs(sel.to - sel.from));
            propsRef.current.onSelectionChange?.(selected);
          }
        }),
      ],
    });

    const view = new EditorView({ state, parent: host });
    viewRef.current = view;

    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 同步外部受控 value（切换查询子标签、格式化 SQL、载入历史 SQL）
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const current = view.state.doc.toString();
    if (current !== value) {
      view.dispatch({
        changes: { from: 0, to: current.length, insert: value },
      });
    }
  }, [value]);

  // 同步方言高亮（切换连接引擎时）
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: langCompartment.current.reconfigure(
        supportsSqlFeatures ? cmSql({ dialect: dialectFor(kind) }) : [],
      ),
    });
  }, [kind, supportsSqlFeatures]);

  // 同步 placeholder（切换语言/引擎时）
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: placeholderCompartment.current.reconfigure(
        placeholder ? cmPlaceholder(placeholder) : [],
      ),
    });
  }, [placeholder]);

  // 400ms 防抖离线语法检查 + 编辑器内联红色波浪线标注
  useEffect(() => {
    const view = viewRef.current;
    if (!value.trim() || !supportsSqlFeatures) {
      lastChecked.current = value;
      setIssues(null);
      setChecking(false);
      if (view) {
        view.dispatch(setDiagnostics(view.state, []));
      }
      return;
    }
    const timer = setTimeout(() => {
      if (lastChecked.current === value) return;
      lastChecked.current = value;
      setChecking(true);
      backend
        .sqlCheck(kind, value)
        .then((res) => {
          if (lastChecked.current !== value) return;
          setIssues(res);
          const v = viewRef.current;
          if (v && v.state.doc.toString() === value) {
            const diags: Diagnostic[] = res.map((issue) => {
              const { from, to } = issueToOffset(v.state.doc, issue.line, issue.column);
              return {
                from,
                to,
                severity: "error",
                message: issue.message,
              };
            });
            v.dispatch(setDiagnostics(v.state, diags));
          }
        })
        .catch(() => {
          setIssues(null);
        })
        .finally(() => setChecking(false));
    }, 400);
    return () => clearTimeout(timer);
  }, [value, kind, supportsSqlFeatures]);

  const firstIssue = issues && issues.length > 0 ? issues[0] : null;
  const cachedTableCount = Object.keys(tableSchemas).length;

  return (
    <div className="sql-editor-wrap">
      <div className="sql-cm-host" ref={hostRef} />

      <div
        className={`sql-syntax-bar ${
          firstIssue
            ? "is-error"
            : issues && issues.length === 0
              ? "is-ok"
              : "is-idle"
        }`}
      >
        <div className="sql-syntax-left">
          {!supportsSqlFeatures ? (
            <span className="muted">
              {kind === "redis"
                ? isEn
                  ? "Redis command mode (e.g. GET key / HGETALL key / INFO)"
                  : "Redis 命令模式（例：GET key / HGETALL key / INFO）"
                : isEn
                  ? 'MongoDB JSON command mode (e.g. {"find":"users","limit":20})'
                  : 'MongoDB JSON 命令模式（例：{"find":"users","limit":20}）'}
            </span>
          ) : checking ? (
            <>
              <Loader2 size={12} className="spin" />
              <span>{isEn ? "Checking syntax…" : "语法检查中…"}</span>
            </>
          ) : firstIssue ? (
            <>
              <AlertTriangle size={12} />
              <span title={firstIssue.message}>
                {firstIssue.line
                  ? isEn
                    ? `Line ${firstIssue.line}${firstIssue.column ? `, Col ${firstIssue.column}` : ""}: `
                    : `第 ${firstIssue.line} 行${firstIssue.column ? `第 ${firstIssue.column} 列` : ""}：`
                  : ""}
                {firstIssue.message}
              </span>
            </>
          ) : issues && issues.length === 0 ? (
            <>
              <CheckCircle2 size={12} />
              <span>
                {isEn
                  ? `Syntax OK (${kind.toUpperCase()} · multi-statement ready)`
                  : `语法正确（${kind.toUpperCase()} · 支持多语句分标签结果）`}
              </span>
            </>
          ) : (
            <span className="muted">
              {isEn
                ? `Ctrl+Space complete${cachedTableCount > 0 ? ` (${cachedTableCount} schemas cached)` : ""} · ⌘/ comment · ⌘⇧F format`
                : `Ctrl+Space 补全${cachedTableCount > 0 ? `（已索引 ${cachedTableCount} 张表列）` : ""} · ⌘/ 注释 · ⌘⇧F 格式化`}
            </span>
          )}
        </div>
        <div className="sql-syntax-right mono">
          {selLen > 0 && (
            <span className="sql-sel-badge">
              {isEn ? `Selected ${selLen} chars` : `已选 ${selLen} 字符`}
            </span>
          )}
          <span>
            {isEn ? `Ln ${caret.line}, Col ${caret.col}` : `行 ${caret.line}, 列 ${caret.col}`}
          </span>
        </div>
      </div>
    </div>
  );
}

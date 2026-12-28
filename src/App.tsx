import { useEffect, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  ArrowLeftRight,
  Bookmark,
  BookMarked,
  CalendarClock,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Code2,
  Columns,
  Copy,
  Database,
  Download,
  Eye,
  FileJson,
  FilePlus2,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  GitBranch,
  Hash,
  Link2,
  ListChecks,
  Loader2,
  Minimize2,
  MinusCircle,
  Pencil,
  Play,
  PlugZap,
  Plus,
  RefreshCw,
  Save,
  Search,
  Server,
  Shield,
  Sparkles,
  SquareTerminal,
  Table,
  Trash2,
  Upload,
  X,
  XCircle,
  Zap,
  Clock,
  Moon,
  Sun,
} from "lucide-react";
import {
  backend,
  type AuditLogBucket,
  type RowsResult,
  type SavedQuery,
  type TableDetail,
  type TableInfo,
  type QueryResult,
  type SyncProgressEvent,
} from "./services/backend";
import {
  ALL_DB_KINDS,
  DB_KIND_META,
  defaultPort,
  defaultUsername,
  effectiveSslMode,
  hasMultipleDatabases,
  isLocalFileDb,
  isMysqlCompatible,
  supportsRelationalEdit,
  type ConnectionConfig,
  type DbKind,
  type EnvTag,
  type SshConfig,
  type SslMode,
} from "./types/connection";
import {
  blankSyncConfig,
  type SyncConfig,
  type SyncHistoryEntry,
  type SyncReport,
  type SyncSchedule,
} from "./types/sync";
import SqlEditor from "./components/SqlEditor";
import TableStructureEditor, {
  type StructureColumn,
  type StructureSubTab,
} from "./components/TableStructureEditor";
import TableDataEditor from "./components/TableDataEditor";
import QueryResultGrid from "./components/QueryResultGrid";
import CreateTableModal from "./components/CreateTableModal";
import ErDiagramModal from "./components/ErDiagramModal";
import SyncSchedulePanel from "./components/SyncSchedulePanel";
import RedisKeyInspector from "./components/RedisKeyInspector";
import RedisKeyTree from "./components/RedisKeyTree";
import CommandPalette from "./components/CommandPalette";
import SqlLogView, { auditBucketKey, type SqlLogEntry } from "./components/SqlLogView";
import { SyncPreviewModal, type SyncPreviewState } from "./components/SyncPreviewModal";
import ProcessListModal from "./components/ProcessListModal";
import UpdateCheckModal from "./components/UpdateCheckModal";
import { applyParsedUriToForm, parseConnectionUri } from "./utils/connectionUri";
import { buildExplainSql, formatSql, quoteIdent } from "./utils/sqlFormat";
import {
  cleanErr,
  detectHighRiskSql,
  diagStageBadge,
  envBadgeLabel,
  isSyncTable,
  syncModeLabel,
  tableBaseName,
  type ConnDiagState,
} from "./utils/sqlSafety";
import { t } from "./i18n";
import { useLocale } from "./i18n/context";

// ─── 类型 ─────────────────────────────────────────────────────────────────

type View = "connections" | "query" | "sync" | "sqllog";
type Notice = { kind: "info" | "error"; text: string };
type SyncTargetTableState = {
  table: string;
  detail: TableDetail | null;
  error: string | null;
};

// ─── Tab 状态类型 ──────────────────────────────────────────────────────────

/** 单个连接内的独立 SQL 查询子标签（类似 Navicat 多查询 Tab） */
interface QuerySubTab {
  id: string;
  title: string;
  savedId?: string;
  sql: string;
  result: QueryResult | null;
}

/** 每个数据库 Tab 的完整状态（状态隔离，互不干扰） */
interface TabState {
  id: string;                    // 唯一 tab id = connection id
  cfg: ConnectionConfig;         // 连接配置（快照）
  catalogCfg: ConnectionConfig;
  databases: string[];
  databaseLoading: boolean;
  tablesLoading: boolean;
  objectError: string | null;
  tableList: TableInfo[];         // 表/键列表
  schemaExpanded: boolean;        // 左侧树是否展开
  activeTable: string | null;    // 当前选中表名
  tableDetail: TableDetail | null;
  tableRows: RowsResult | null;
  currentPage: number;           // 数据预览当前页
  pageSize: number;              // 每页行数（50/100/200/500/1000）
  whereClause?: string;          // 数据预览 WHERE 筛选
  orderBy?: string;              // 数据预览排序列
  orderDir?: "ASC" | "DESC";     // 数据预览排序方向
  // SQL 多标签查询（每 Tab 独立）
  queries: QuerySubTab[];
  activeQueryTabId: string;
  sql: string;
  sqlResult: QueryResult | null;
}

function makeQuerySubTab(title = "查询 1", sql = "", savedId?: string): QuerySubTab {
  return { id: crypto.randomUUID(), title, savedId, sql, result: null };
}

// ─── 辅助函数 ─────────────────────────────────────────────────────────────

function blankConnection(kind: DbKind = "mysql"): ConnectionConfig {
  return {
    id: "",
    name: "",
    kind,
    host: "127.0.0.1",
    port: defaultPort(kind),
    database: "",
    username: defaultUsername(kind),
    password: "",
    ssl: false,
    sslMode: "disable",
    createdAt: "",
    updatedAt: "",
  };
}

function blankSsh(): SshConfig {
  return {
    enabled: true,
    host: "",
    port: 22,
    user: "",
    auth: "password",
    password: "",
    keyPath: "",
  };
}

function envTag(isEn: boolean): string {
  return typeof (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ !== "undefined"
    ? ""
    : isEn
      ? "Browser Preview (UI Only)"
      : "纯浏览器(仅演示 UI)";
}

// ─── 主组件 ───────────────────────────────────────────────────────────────

export default function App() {
  // 视图
  const [view, setView] = useState<View>("connections");
  const [memTap, setMemTap] = useState("");
  const { locale, isEn, toggleLocale, tr } = useLocale();

  // 连接管理
  const [connections, setConnections] = useState<ConnectionConfig[]>([]);
  const [form, setForm] = useState<ConnectionConfig | null>(null);

  // 通用状态
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [connDiag, setConnDiag] = useState<ConnDiagState | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const navicatRef = useRef<HTMLInputElement>(null);

  // ─── Tab 系统 ──────────────────────────────────────────────────────────
  // 每个已打开的数据库连接 = 一个 Tab，状态完全隔离
  const [openTabs, setOpenTabs] = useState<TabState[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);

  /** 当前激活的 Tab（计算属性，引用稳定） */
  const activeTab = openTabs.find((t) => t.id === activeTabId) ?? null;
  const activeKind = activeTab?.cfg.kind ?? "mysql";
  const needsDatabase = !!activeTab && hasMultipleDatabases(activeKind) && !activeTab.cfg.database;
  const workspaceLoading = !!activeTab && (activeTab.databaseLoading || activeTab.tablesLoading);
  const workspaceRequest = useRef(0);
  const workspaceRequests = useRef<Record<string, number>>({});
  const workspaceBodyRef = useRef<HTMLDivElement>(null);

  // 可拖动面板尺寸（持久化到 localStorage）
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    const saved = Number(localStorage.getItem("dbc-sidebar-width"));
    return Number.isFinite(saved) && saved >= 220 && saved <= 720 ? saved : 326;
  });
  const [editorHeight, setEditorHeight] = useState<number>(() => {
    const saved = Number(localStorage.getItem("dbc-editor-height"));
    return Number.isFinite(saved) && saved >= 130 && saved <= 900 ? saved : 260;
  });
  const [resizingTarget, setResizingTarget] = useState<null | "sidebar" | "editor">(null);

  function startSidebarResize(e: React.MouseEvent<HTMLDivElement>) {
    e.preventDefault();
    const startX = e.clientX;
    const startWidth = sidebarWidth;
    let latest = startWidth;
    setResizingTarget("sidebar");
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";

    const onMove = (ev: MouseEvent) => {
      const maxWidth = Math.max(260, Math.min(720, Math.floor(window.innerWidth * 0.55)));
      latest = Math.max(220, Math.min(maxWidth, Math.round(startWidth + (ev.clientX - startX))));
      setSidebarWidth(latest);
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
      setResizingTarget(null);
      localStorage.setItem("dbc-sidebar-width", String(latest));
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  }

  function startEditorResize(e: React.MouseEvent<HTMLDivElement>) {
    e.preventDefault();
    const startY = e.clientY;
    const startHeight = editorHeight;
    let latest = startHeight;
    setResizingTarget("editor");
    document.body.style.cursor = "row-resize";
    document.body.style.userSelect = "none";

    const onMove = (ev: MouseEvent) => {
      const bodyHeight = workspaceBodyRef.current?.clientHeight ?? window.innerHeight * 0.8;
      const maxHeight = Math.max(180, Math.floor(bodyHeight - 166));
      latest = Math.max(130, Math.min(maxHeight, Math.round(startHeight + (ev.clientY - startY))));
      setEditorHeight(latest);
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
      setResizingTarget(null);
      localStorage.setItem("dbc-editor-height", String(latest));
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  }

  // 工作台内部 Tab：columns | rows | sql
  const [activeWorkbenchTab, setActiveWorkbenchTab] = useState<"columns" | "rows" | "sql">("columns");
  const [structureSubTab, setStructureSubTab] = useState<StructureSubTab>("columns");
  const [objectCategory, setObjectCategory] = useState<"all" | "tables" | "views">("all");
  const [createTableOpen, setCreateTableOpen] = useState(false);
  const [erDiagramOpen, setErDiagramOpen] = useState(false);
  const [savedQueries, setSavedQueries] = useState<SavedQuery[]>([]);
  const [savedQueriesOpen, setSavedQueriesOpen] = useState(false);
  const [saveQueryDialog, setSaveQueryDialog] = useState<{
    id: string;
    name: string;
    sql: string;
    global: boolean;
  } | null>(null);
  const [createDbDialog, setCreateDbDialog] = useState<{ name: string; charset: string } | null>(null);
  const DEFAULT_PAGE_SIZE = 100;
  const [structureDrafts, setStructureDrafts] = useState<Record<string, StructureColumn[]>>({});
  const [structureOperations, setStructureOperations] = useState<Record<string, "saving" | "refresh">>({});
  const [activeQueryId, setActiveQueryId] = useState<string | null>(null);
  const [selectedSql, setSelectedSql] = useState("");
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [processListOpen, setProcessListOpen] = useState(false);
  const [updateModalOpen, setUpdateModalOpen] = useState(false);
  const [uriInput, setUriInput] = useState("");
  const [queryMaxRows, setQueryMaxRows] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem("lazydba-query-max-rows"));
      if (Number.isFinite(saved) && saved >= 100 && saved <= 100000) return saved;
    } catch {
      // ignore
    }
    return 5000;
  });
  /** 当前库各表列名缓存（key: `${connId}::${database}` -> `{ tableName: columns[] }`），供 CodeMirror 6 别名补全 */
  const [schemaColumnsCache, setSchemaColumnsCache] = useState<Record<string, Record<string, string[]>>>({});
  const [redisTreeMode, setRedisTreeMode] = useState(true);
  const [theme, setTheme] = useState<"light" | "dark">(() => {
    try {
      return localStorage.getItem("dbconnector-theme") === "dark" ? "dark" : "light";
    } catch {
      return "light";
    }
  });
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem("dbconnector-theme", theme);
    } catch {
      // ignore
    }
  }, [theme]);

  useEffect(() => {
    backend.appSetTrayLocale(locale).catch(() => {});
  }, [locale]);
  useEffect(() => {
    const onGlobalKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((prev) => !prev);
      }
    };
    window.addEventListener("keydown", onGlobalKey);
    return () => window.removeEventListener("keydown", onGlobalKey);
  }, []);
  useEffect(() => {
    setSelectedSql("");
  }, [activeTabId]);

  // ─── 连接管理

  // ─── 数据同步状态 ────────────────────────────────────────────────────────

  const [syncConfigs, setSyncConfigs] = useState<SyncConfig[]>([]);
  const [syncSchedules, setSyncSchedules] = useState<SyncSchedule[]>([]);
  const [quickScheduleConfigId, setQuickScheduleConfigId] = useState<string | null>(null);
  const [syncForm, setSyncForm] = useState<SyncConfig | null>(null);
  const [syncSourceTables, setSyncSourceTables] = useState<TableInfo[]>([]);
  const [syncTargetDatabases, setSyncTargetDatabases] = useState<string[]>([]);
  const [syncTargetTables, setSyncTargetTables] = useState<TableInfo[]>([]);
  const [syncTargetTableStates, setSyncTargetTableStates] = useState<Record<string, SyncTargetTableState>>({});
  const [syncTablesLoading, setSyncTablesLoading] = useState(false);
  const [syncTargetDbLoading, setSyncTargetDbLoading] = useState(false);
  const [syncTargetStructLoading, setSyncTargetStructLoading] = useState(false);
  const syncTargetDbReqRef = useRef(0);
  const syncTargetStructReqRef = useRef(0);
  const syncTargetLoading = syncTargetDbLoading || syncTargetStructLoading;
  const [syncReport, setSyncReport] = useState<SyncReport | null>(null);
  const [lastSyncConfig, setLastSyncConfig] = useState<SyncConfig | null>(null);
  const [syncHistory, setSyncHistory] = useState<SyncHistoryEntry[]>([]);
  const [syncCancelling, setSyncCancelling] = useState(false);
  const [syncRiskConfirmed, setSyncRiskConfirmed] = useState(false);
  /** SQL 预览弹窗：待确认的配置（用户点预览时设置，执行后清空） */
  const [syncPreview, setSyncPreview] = useState<SyncPreviewState | null>(null);
  /** 预览弹窗每表已渲染的 SQL 条数：滚动到底部追加，避免一次性渲染上万条 DOM 卡顿 */
  const [previewSqlLimit, setPreviewSqlLimit] = useState(500);
  /** 刚复制过全量 SQL 的预览表名（按钮反馈） */
  const [copiedPreviewTable, setCopiedPreviewTable] = useState<string | null>(null);
  /** 同步执行中进度（非 null 时展示进度弹窗，含滚动 SQL 日志） */
  const [syncRunState, setSyncRunState] = useState<{
    totalTables: number;
    doneTables: number;
    currentTable: string | null;
    sqlIndex: number;
    totalSqls: number;
    lines: { kind: "table" | "sql" | "ok" | "err" | "skip"; text: string }[];
  } | null>(null);
  const syncLogRef = useRef<HTMLDivElement>(null);

  // ─── SQL 导出（单表 / 全库）──────────────────────────────────
  /** 导出弹窗目标：table 为 null 表示全库 */
  const [sqlExportTarget, setSqlExportTarget] = useState<{
    table: string | null;
    cfg?: ConnectionConfig;
  } | null>(null);
  const [sqlExportOpts, setSqlExportOpts] = useState({
    includeStructure: true,
    includeData: true,
    includeDrop: false,
  });
  const [sqlExporting, setSqlExporting] = useState(false);

  // ─── UI/UE：侧栏过滤、右键菜单、Toast、快捷键 ────────────────────────
  /** 侧栏表过滤关键字 */
  const [tableFilter, setTableFilter] = useState("");
  const [connectionFilter, setConnectionFilter] = useState("");
  const [resourcePanel, setResourcePanel] = useState<"connections" | "objects">("connections");
  /** 表右键菜单（页面坐标） */
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; table: string } | null>(null);
  /** 「移动到分组」菜单（页面坐标 + 目标连接；creating=新建分组输入态） */
  const [groupMenu, setGroupMenu] = useState<{
    x: number;
    y: number;
    connId: string;
    creating?: boolean;
  } | null>(null);
  const [newGroupName, setNewGroupName] = useState("");

  // Toast 通知自动消失
  useEffect(() => {
    if (!notice) return;
    const t = setTimeout(() => setNotice(null), 4500);
    return () => clearTimeout(t);
  }, [notice]);

  // 同步进度日志自动滚动到底部
  useEffect(() => {
    const el = syncLogRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [syncRunState?.lines.length]);

  // 切换 Tab 时清空表过滤
  useEffect(() => {
    setTableFilter("");
  }, [activeTabId]);

  // 右键菜单：任意点击/缩放/Esc 关闭
  useEffect(() => {
    if (!ctxMenu && !groupMenu) return;
    const close = () => {
      setCtxMenu(null);
      setGroupMenu(null);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("click", close);
    window.addEventListener("resize", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("resize", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [ctxMenu, groupMenu]);

  // 全局快捷键：⌘/Ctrl+W 关闭 Tab、F5 刷新表列表、⌘/Ctrl+1/2/3 切换面板
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.key.toLowerCase() === "w") {
        if (view === "query" && activeTabId) {
          e.preventDefault();
          void handleCloseTab(activeTabId);
        }
      } else if (e.key === "F5") {
        if (view === "query" && activeTabId) {
          e.preventDefault();
          void loadTableListInTab(activeTabId);
        }
      } else if (mod && ["1", "2", "3"].includes(e.key)) {
        if (view === "query") {
          e.preventDefault();
          setActiveWorkbenchTab((["columns", "rows", "sql"] as const)[Number(e.key) - 1]);
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [view, activeTabId, openTabs, busy, structureOperations]);

  // ─── SQL / 分库审计日志状态 ────────────────────────────────────────────
  const [sqlLogEntries, setSqlLogEntries] = useState<SqlLogEntry[]>([]);
  const [auditBuckets, setAuditBuckets] = useState<AuditLogBucket[]>([]);
  const [selectedAuditBucket, setSelectedAuditBucket] = useState<string>("all");
  const [auditActionFilter, setAuditActionFilter] = useState<string>("all");
  const [sqlLogFilter, setSqlLogFilter] = useState("");

  // ─── 分组管理状态 ──────────────────────────────────────────────────────
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(new Set());
  const [renamingGroup, setRenamingGroup] = useState<string | null>(null);
  const [renameGroupValue, setRenameGroupValue] = useState("");
  const [savedGroups, setSavedGroups] = useState<string[]>([]);
  const [groupDialog, setGroupDialog] = useState<{ name: string; existing: boolean } | null>(null);
  const [groupSelection, setGroupSelection] = useState<Set<string>>(new Set());
  const [groupSearch, setGroupSearch] = useState("");
  const [groupSaving, setGroupSaving] = useState(false);
  const [groupError, setGroupError] = useState("");
  const groupDialogRef = useRef<HTMLFormElement>(null);

  useEffect(() => {
    if (!groupDialog) return;
    const previous = document.activeElement as HTMLElement | null;
    groupDialogRef.current?.querySelector<HTMLInputElement>("input:not(:disabled)")?.focus();
    return () => previous?.focus();
  }, [!!groupDialog]);

  // ─── useEffect ───────────────────────────────────────────────────────────

  useEffect(() => {
    setMemTap(envTag(isEn));
    void loadConnections();
  }, []);

  useEffect(() => {
    setMemTap(envTag(isEn));
  }, [isEn]);

  // 订阅后台定时同步任务状态推送，自动刷新任务列表与历史记录
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    void backend
      .onSyncScheduleUpdated((ev) => {
        if (!active) return;
        backend.syncScheduleList().then(setSyncSchedules).catch(() => {});
        if (ev.status !== "running") {
          backend.syncHistoryList(50).then(setSyncHistory).catch(() => {});
          setNotice({
            kind: ev.status === "error" ? "error" : "info",
            text: tr(
              `定时同步「${ev.scheduleName}」${ev.status === "error" ? "失败" : "完成"}：${ev.message}`,
              `Scheduled sync "${ev.scheduleName}" ${ev.status === "error" ? "failed" : "completed"}: ${ev.message}`,
            ),
          });
        }
      })
      .then((fn) => {
        if (!active) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  async function refreshAuditLogs() {
    try {
      const [items, buckets] = await Promise.all([
        backend.sqlHistoryList({ limit: 500 }),
        backend.auditLogBuckets(),
      ]);
      setSqlLogEntries(
        items.map((it) => ({
          id: it.id,
          connId: it.connId,
          timestamp: new Date(it.executedAt),
          connectionName: it.connName,
          dbKind: it.dbKind ?? "",
          database: it.database,
          action: it.action,
          sql: it.sql,
          success: it.ok,
          rowCount: it.rowCount,
          durationMs: it.durationMs,
          error: it.error,
        })),
      );
      setAuditBuckets(buckets);
    } catch {
      // ignore in browser preview mode
    }
  }

  useEffect(() => {
    if (view === "sync") void loadSyncConfigs();
    if (view === "sqllog") void refreshAuditLogs();
  }, [view]);

  useEffect(() => {
    if (view !== "sync" || !syncForm) {
      syncTargetStructReqRef.current += 1;
      setSyncTargetStructLoading(false);
      return;
    }
    void loadSyncTargetStructures(syncForm);
  }, [view, syncForm?.targetId, syncForm?.targetDatabase, syncForm?.tables.join("|")]);

  // ─── 连接管理 ───────────────────────────────────────────────────────────

  async function loadConnections() {
    try {
      const [configs, groups] = await Promise.all([backend.connList(), backend.groupList()]);
      setConnections(configs);
      setSavedGroups(groups);
      backend.syncHistoryList(50).then(setSyncHistory).catch(() => {});
      backend.syncScheduleList().then(setSyncSchedules).catch(() => {});
      backend.savedQueryList().then(setSavedQueries).catch(() => {});
      void refreshAuditLogs();
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  }

  function updateForm<K extends keyof ConnectionConfig>(
    key: K,
    value: ConnectionConfig[K],
  ) {
    setForm((f) => (f ? { ...f, [key]: value } : f));
  }

  function updateSsh<K extends keyof SshConfig>(key: K, value: SshConfig[K]) {
    setForm((f) =>
      f ? { ...f, ssh: { ...blankSsh(), ...f.ssh, [key]: value } } : f,
    );
  }

  function handleKindChange(kind: DbKind) {
    setForm((f) => {
      if (!f) return f;
      return {
        ...f,
        kind,
        port: defaultPort(kind),
        username: isLocalFileDb(kind)
          ? undefined
          : !f.username || f.username === defaultUsername(f.kind)
            ? defaultUsername(kind)
            : f.username,
      };
    });
  }

  function startNewConnection() {
    setNotice(null);
    setConnDiag(null);
    setForm(blankConnection());
  }

  function handleEdit(cfg: ConnectionConfig) {
    setView("connections");
    setResourcePanel("connections");
    setNotice(null);
    setConnDiag(null);
    setForm({
      ...cfg,
      password: cfg.password ? "********" : "",
      ssh: cfg.ssh
        ? {
            ...blankSsh(),
            ...cfg.ssh,
            password: cfg.ssh.password ? "********" : "",
          }
        : undefined,
    });
  }

  /** 复制连接（由后端直接复制含加密密码的配置，明文密码永不进入前端内存） */
  async function handleDuplicateConnection(cfg: ConnectionConfig) {
    setBusy(true);
    setNotice(null);
    try {
      const created = await backend.connDuplicate(cfg.id);
      await loadConnections();
      setNotice({ kind: "info", text: tr(`已复制连接「${created.name}」`, `Duplicated connection "${created.name}"`) });
    } catch (e) {
      setNotice({ kind: "error", text: tr(`复制连接失败: ${cleanErr(e)}`, `Failed to duplicate connection: ${cleanErr(e)}`) });
    } finally {
      setBusy(false);
    }
  }

  async function pickSqliteFile(kind: DbKind = "sqlite") {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({
        multiple: false,
        filters:
          kind === "duckdb"
            ? [{ name: tr("DuckDB 数据库", "DuckDB Database"), extensions: ["duckdb", "ddb", "db"] }]
            : [{ name: tr("SQLite 数据库", "SQLite Database"), extensions: ["db", "sqlite", "sqlite3", "db3"] }],
      });
      if (typeof selected === "string" && selected) {
        updateForm("database", selected);
      }
    } catch {
      // ignore in browser mode
    }
  }

  async function pickSshKeyFile() {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({ multiple: false });
      if (typeof selected === "string" && selected) {
        updateSsh("keyPath", selected);
      }
    } catch {
      // ignore in browser mode
    }
  }

  async function pickTlsCertFile(field: "sslCaPath" | "sslCertPath" | "sslKeyPath") {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({
        multiple: false,
        filters: [
          { name: tr("证书 / 密钥文件", "Certificate / Key Files"), extensions: ["pem", "crt", "cer", "key", "ca"] },
        ],
      });
      if (typeof selected === "string" && selected) {
        updateForm(field, selected);
      }
    } catch {
      // ignore in browser mode
    }
  }

  function handleApplyUri() {
    if (!form || !uriInput.trim()) return;
    try {
      const parsed = parseConnectionUri(uriInput, locale);
      setForm((prev) => (prev ? applyParsedUriToForm(prev, parsed) : prev));
      setUriInput("");
      setNotice({
        kind: "info",
        text: tr(
          `已从 URI 解析 ${DB_KIND_META[parsed.kind].label} 连接参数（${parsed.host || parsed.database}）`,
          `Parsed ${DB_KIND_META[parsed.kind].label} settings from URI (${parsed.host || parsed.database})`,
        ),
      });
    } catch (e) {
      setNotice({
        kind: "error",
        text: cleanErr(e),
      });
    }
  }

  async function handleSave() {
    if (!form) return;
    setBusy(true);
    setNotice(null);
    try {
      const localFile = isLocalFileDb(form.kind);
      const sslMode: SslMode = effectiveSslMode(form);
      const payload: ConnectionConfig = {
        ...form,
        host: localFile ? "" : form.host.trim() || "127.0.0.1",
        port: localFile ? undefined : form.port,
        database: form.database.trim(),
        username: localFile ? undefined : form.username?.trim() || undefined,
        password: form.password ?? "",
        ssl: sslMode !== "disable",
        sslMode,
        sslCaPath: localFile ? undefined : form.sslCaPath?.trim() || undefined,
        sslCertPath: localFile ? undefined : form.sslCertPath?.trim() || undefined,
        sslKeyPath: localFile ? undefined : form.sslKeyPath?.trim() || undefined,
        ssh: !localFile && form.ssh?.enabled
          ? {
              ...form.ssh,
              host: form.ssh.host.trim(),
              user: form.ssh.user.trim(),
              password: form.ssh.password || undefined,
              keyPath: form.ssh.keyPath?.trim() || undefined,
            }
          : undefined,
      };
      const saved = await backend.connUpsert(payload);
      // 后端已返回脱敏快照，所有后续请求由后端按 id 自动还原加密凭据
      const effectiveCfg = saved;
      setOpenTabs((prev) =>
        prev.map((tab) =>
          tab.id === effectiveCfg.id
            ? {
                ...tab,
                catalogCfg: effectiveCfg,
                cfg: {
                  ...effectiveCfg,
                  database: tab.cfg.database || effectiveCfg.database,
                },
              }
            : tab,
        ),
      );
      setNotice({ kind: "info", text: tr("连接已保存", "Connection saved") });
      setForm(null);
      await loadConnections();
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    } finally {
      setBusy(false);
    }
  }

  async function handleTest(formCfg: ConnectionConfig) {
    setBusy(true);
    setNotice(null);
    setConnDiag(null);
    const targetName =
      formCfg.name?.trim() || `${formCfg.kind.toUpperCase()} (${formCfg.host || formCfg.database})`;
    try {
      // 密码为 "********" 占位符时由 Rust 后端按 cfg.id 透明还原，明文密码永不经过前端
      let cfg = { ...formCfg };
      if (!cfg.ssh?.enabled) {
        cfg = { ...cfg, ssh: undefined };
      }
      const r = await backend.connTest(cfg, locale);
      if (r.ok) {
        setConnDiag(null);
        setNotice({
          kind: "info",
          text: isEn
            ? `${targetName} connected${r.viaSsh ? " (via SSH tunnel)" : ""} in ${r.durationMs} ms`
            : `${targetName} 连接成功${r.viaSsh ? "（经 SSH 隧道）" : ""}，耗时 ${r.durationMs} ms`,
        });
      } else {
        const stage = r.errorStage || "database";
        const category = r.errorCategory || diagStageBadge(stage, locale).label;
        const summary = r.error || tr("连接失败，请查看底层原始错误信息", "Connection failed. See raw error details below.");
        setConnDiag({
          targetName,
          stage,
          category,
          summary,
          suggestions: r.suggestions ?? [],
          rawError: r.rawError,
          viaSsh: r.viaSsh,
        });
        setNotice({
          kind: "error",
          text: `${category}：${summary.split("\n")[0]}`,
        });
      }
    } catch (e) {
      const msg = cleanErr(e);
      setConnDiag({
        targetName,
        stage: "database",
        category: tr("连接测试异常", "Connection Test Error"),
        summary: msg,
        suggestions: [],
        rawError: String(e),
      });
      setNotice({ kind: "error", text: msg });
    } finally {
      setBusy(false);
    }
  }

  async function handleSshTest(formCfg: ConnectionConfig) {
    if (!formCfg.ssh?.enabled) return;
    setBusy(true);
    setNotice(null);
    setConnDiag(null);
    const targetName = `SSH ${formCfg.ssh.user || ""}@${formCfg.ssh.host || ""}:${formCfg.ssh.port || 22}`;
    try {
      // SSH 密码占位符由 Rust 后端按 cfg.id 自动还原
      const cfg = { ...formCfg };
      const r = await backend.sshTest(cfg);
      if (r.ok) {
        setConnDiag(null);
        setNotice({
          kind: "info",
          text: tr(`SSH 连接成功，耗时 ${r.durationMs} ms`, `SSH connected in ${r.durationMs} ms`),
        });
      } else {
        const stage = r.errorStage || "ssh_net";
        const category = r.errorCategory || diagStageBadge(stage, locale).label;
        const summary = r.error || tr("SSH 连接失败", "SSH connection failed");
        setConnDiag({
          targetName,
          stage,
          category,
          summary,
          suggestions: r.suggestions ?? [],
          rawError: r.rawError,
          viaSsh: true,
        });
        setNotice({ kind: "error", text: `${category}：${summary.split("\n")[0]}` });
      }
    } catch (e) {
      const msg = cleanErr(e);
      setConnDiag({
        targetName,
        stage: "ssh_net",
        category: tr("SSH 测试异常", "SSH Test Error"),
        summary: msg,
        suggestions: [],
        rawError: String(e),
        viaSsh: true,
      });
      setNotice({ kind: "error", text: msg });
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete(cfg: ConnectionConfig) {
    if (
      !window.confirm(
        tr(
          `确认删除连接「${cfg.name || "未命名"}」？`,
          `Delete connection "${cfg.name || "Untitled"}"?`,
        ),
      )
    )
      return;
    setBusy(true);
    setNotice(null);
    try {
      await backend.connDelete(cfg.id);
      setNotice({ kind: "info", text: tr("连接已删除", "Connection deleted") });
      if (form?.id === cfg.id) setForm(null);
      await loadConnections();
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    } finally {
      setBusy(false);
    }
  }

  async function handleExportJson() {
    setBusy(true);
    setNotice(null);
    try {
      const data = await backend.connExportJson();
      const blob = new Blob([JSON.stringify(data, null, 2)], {
        type: "application/json",
      });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `lazydba-connections-${new Date().toISOString().slice(0, 10)}.json`;
      a.click();
      URL.revokeObjectURL(url);
      setNotice({
        kind: "info",
        text: tr(`已导出 ${data.connections.length} 条连接`, `Exported ${data.connections.length} connections`),
      });
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    } finally {
      setBusy(false);
    }
  }

  async function handleImportJson(file: File) {
    setBusy(true);
    setNotice(null);
    try {
      const text = await file.text();
      const count = await backend.connImportJson(text);
      setNotice({ kind: "info", text: tr(`已导入 ${count} 条连接`, `Imported ${count} connections`) });
      await loadConnections();
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    } finally {
      setBusy(false);
    }
  }

  // ─── Navicat .ncx 导入 ───────────────────────────────────────────────────

  async function handleNavicatImport(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    e.target.value = ""; // 重置，允许重复选同一文件

    setBusy(true);
    setNotice(null);
    try {
      // 直接读取文件内容（.ncx 本质是 XML 文本）
      const text = await file.text();
      const imported = await backend.navicatImport(text);
      // 逐条保存到本地存储
      let saved = 0;
      for (const cfg of imported) {
        await backend.connUpsert(cfg);
        saved++;
      }
      setNotice({ kind: "info", text: tr(`从 Navicat 导入了 ${saved} 条连接`, `Imported ${saved} connections from Navicat`) });
      await loadConnections();
    } catch (err) {
      setNotice({ kind: "error", text: tr(`导入失败: ${err}`, `Import failed: ${err}`) });
    } finally {
      setBusy(false);
    }
  }

  // ─── 数据同步 ────────────────────────────────────────────────────────────

  function syncConnName(id: string): string {
    const c = connections.find((x) => x.id === id);
    return c ? c.name || c.kind || id : tr("未选择", "Unselected");
  }

  function syncTargetCfg(targetId: string, database?: string): ConnectionConfig | null {
    const cfg = connections.find((c) => c.id === targetId);
    if (!cfg) return null;
    const db = database?.trim();
    return db ? { ...cfg, database: db } : cfg;
  }

  async function loadSyncTargetDatabases(targetId: string, preferredDatabase = "") {
    const reqId = ++syncTargetDbReqRef.current;
    setSyncTargetDatabases([]);
    setSyncTargetTables([]);
    if (!targetId) {
      setSyncTargetDbLoading(false);
      return;
    }
    const cfg = connections.find((c) => c.id === targetId);
    if (!cfg) {
      setSyncTargetDbLoading(false);
      return;
    }

    setSyncTargetDbLoading(true);
    try {
      const databases = await backend.dbDatabases(cfg);
      if (reqId !== syncTargetDbReqRef.current) return;
      setSyncTargetDatabases(databases);
      const selected = preferredDatabase || cfg.database || (databases.length === 1 ? databases[0] : "");
      if (selected) {
        setSyncForm((f) => (f && f.targetId === targetId ? { ...f, targetDatabase: selected } : f));
        await loadSyncTargetTables(targetId, selected);
      } else if (!isMysqlCompatible(cfg.kind)) {
        await loadSyncTargetTables(targetId, "");
      }
    } catch (e) {
      if (reqId !== syncTargetDbReqRef.current) return;
      setNotice({ kind: "error", text: tr(`加载目标数据库失败: ${e}`, `Failed to load target databases: ${e}`) });
    } finally {
      if (reqId === syncTargetDbReqRef.current) {
        setSyncTargetDbLoading(false);
      }
    }
  }

  async function loadSyncTargetTables(targetId: string, database?: string) {
    setSyncTargetTables([]);
    const cfg = syncTargetCfg(targetId, database);
    if (!cfg) return;
    if (isMysqlCompatible(cfg.kind) && !cfg.database.trim()) return;

    try {
      const tables = await backend.dbSchemaTables(cfg);
      setSyncTargetTables(tables.filter(isSyncTable));
    } catch (e) {
      setNotice({ kind: "error", text: tr(`加载目标表失败: ${e}`, `Failed to load target tables: ${e}`) });
    }
  }

  async function loadSyncTargetStructures(formValue: SyncConfig) {
    const reqId = ++syncTargetStructReqRef.current;
    setSyncTargetTableStates({});
    if (!formValue.targetId || formValue.tables.length === 0) {
      setSyncTargetStructLoading(false);
      return;
    }
    const cfg = syncTargetCfg(formValue.targetId, formValue.targetDatabase);
    if (!cfg) {
      setSyncTargetStructLoading(false);
      return;
    }
    if (isMysqlCompatible(cfg.kind) && !cfg.database.trim()) {
      setSyncTargetStructLoading(false);
      return;
    }

    const targetCfg = cfg;
    setSyncTargetStructLoading(true);
    const next: Record<string, SyncTargetTableState> = {};
    const tables = [...formValue.tables];
    const concurrency = 6;
    let cursor = 0;

    async function worker() {
      while (cursor < tables.length) {
        if (reqId !== syncTargetStructReqRef.current) return;
        const sourceTable = tables[cursor++];
        const targetTable = tableBaseName(sourceTable);
        try {
          const detail = await backend.dbTableInfo(targetCfg, targetTable);
          next[sourceTable] = { table: targetTable, detail, error: null };
        } catch (e) {
          next[sourceTable] = { table: targetTable, detail: null, error: String(e) };
        }
      }
    }

    await Promise.all(
      Array.from({ length: Math.min(concurrency, tables.length) }, () => worker()),
    );
    if (reqId !== syncTargetStructReqRef.current) return;
    setSyncTargetTableStates(next);
    setSyncTargetStructLoading(false);
  }

  async function loadSyncConfigs() {
    try {
      const [configs, schedules] = await Promise.all([
        backend.syncList(),
        backend.syncScheduleList().catch(() => [] as SyncSchedule[]),
      ]);
      setSyncConfigs(configs);
      setSyncSchedules(schedules);
    } catch (e) {
      setNotice({ kind: "error", text: tr(`读取同步配置失败: ${e}`, `Failed to load sync configs: ${e}`) });
    }
  }

  function startNewSync() {
    setNotice(null);
    setSyncReport(null);
    setSyncSourceTables([]);
    setSyncTargetDatabases([]);
    setSyncTargetTables([]);
    setSyncTargetTableStates({});
    setSyncForm(blankSyncConfig());
  }

  function updateSyncForm<K extends keyof SyncConfig>(
    key: K,
    value: SyncConfig[K],
  ) {
    setSyncForm((f) => (f ? { ...f, [key]: value } : f));
  }

  function updateSyncMode(syncMode: SyncConfig["syncMode"]) {
    setSyncForm((f) =>
      f
        ? {
            ...f,
            syncMode,
            truncateTarget: syncMode === "structure" ? false : f.truncateTarget,
          }
        : f,
    );
  }

  async function loadSyncTables(sourceId: string) {
    setSyncSourceTables([]);
    if (!sourceId) return;
    setSyncTablesLoading(true);
    try {
      const cfg = connections.find((c) => c.id === sourceId);
      if (!cfg) throw new Error(tr("找不到源连接", "Source connection not found"));
      const tables = await backend.dbSchemaTables(cfg);
      setSyncSourceTables(tables.filter(isSyncTable));
    } catch (e) {
      setNotice({ kind: "error", text: tr(`加载源表失败: ${e}`, `Failed to load source tables: ${e}`) });
    } finally {
      setSyncTablesLoading(false);
    }
  }

  async function handleSyncSourceChange(sourceId: string) {
    setSyncForm((f) => (f ? { ...f, sourceId, tables: [] } : f));
    setSyncReport(null);
    setSyncTargetTableStates({});
    await loadSyncTables(sourceId);
  }

  async function handleSyncTargetChange(targetId: string) {
    const cfg = connections.find((c) => c.id === targetId);
    const targetDatabase = cfg?.database ?? "";
    setSyncForm((f) => (f ? { ...f, targetId, targetDatabase } : f));
    setSyncReport(null);
    await loadSyncTargetDatabases(targetId, targetDatabase);
  }

  async function handleSyncTargetDatabaseChange(database: string) {
    setSyncForm((f) => (f ? { ...f, targetDatabase: database } : f));
    if (syncForm?.targetId) {
      await loadSyncTargetTables(syncForm.targetId, database);
    }
  }

  function toggleSyncTable(table: string) {
    setSyncForm((f) => {
      if (!f) return f;
      const has = f.tables.includes(table);
      return {
        ...f,
        tables: has
          ? f.tables.filter((t) => t !== table)
          : [...f.tables, table],
      };
    });
  }

  function toggleAllSyncTables() {
    setSyncForm((f) => {
      if (!f) return f;
      const all = syncSourceTables.map((t) => t.name);
      const selectedAll =
        all.length > 0 && all.every((t) => f.tables.includes(t));
      return { ...f, tables: selectedAll ? [] : all };
    });
  }

  async function handleSaveSync() {
    if (!syncForm) return;
    if (!syncForm.name.trim()) {
      setNotice({ kind: "error", text: tr("请填写配置名称", "Please enter a sync configuration name") });
      return;
    }
    if (!syncForm.sourceId || !syncForm.targetId) {
      setNotice({ kind: "error", text: tr("请选择源连接和目标连接", "Please select source and target connections") });
      return;
    }
    if (syncForm.tables.length === 0) {
      setNotice({ kind: "error", text: tr("请至少选择一张需要同步的表", "Please select at least one table to sync") });
      return;
    }
    setBusy(true);
    setNotice(null);
    try {
      await backend.syncUpsert(syncForm);
      setNotice({ kind: "info", text: tr("同步配置已保存", "Sync configuration saved") });
      setSyncForm(null);
      setSyncReport(null);
      await loadSyncConfigs();
    } catch (e) {
      setNotice({ kind: "error", text: tr(`保存失败: ${e}`, `Save failed: ${e}`) });
    } finally {
      setBusy(false);
    }
  }

  async function handleDeleteSync(cfg: SyncConfig) {
    if (!window.confirm(tr(`确认删除同步配置「${cfg.name || "未命名"}」？`, `Delete sync config "${cfg.name || "Untitled"}"?`))) return;
    setBusy(true);
    setNotice(null);
    try {
      await backend.syncDelete(cfg.id);
      setNotice({ kind: "info", text: tr("同步配置已删除", "Sync configuration deleted") });
      if (syncForm?.id === cfg.id) setSyncForm(null);
      await loadSyncConfigs();
    } catch (e) {
      setNotice({ kind: "error", text: tr(`删除失败: ${e}`, `Delete failed: ${e}`) });
    } finally {
      setBusy(false);
    }
  }

  async function handleEditSync(cfg: SyncConfig) {
    setNotice(null);
    setSyncReport(null);
    setSyncForm({ ...cfg });
    await loadSyncTables(cfg.sourceId);
    await loadSyncTargetDatabases(cfg.targetId, cfg.targetDatabase ?? "");
  }

  /** 复制同步配置 */
  async function handleDuplicateSync(cfg: SyncConfig) {
    setBusy(true);
    setNotice(null);
    try {
      const copy: SyncConfig = {
        ...cfg,
        id: crypto.randomUUID(),
        name: `${cfg.name || tr("未命名", "Untitled")} (${tr("副本", "Copy")})`,
        tables: [...cfg.tables],
        updatedAt: "",
      };
      await backend.syncUpsert(copy);
      await loadSyncConfigs();
      setNotice({ kind: "info", text: tr(`已复制同步配置「${copy.name}」`, `Duplicated sync config "${copy.name}"`) });
    } catch (e) {
      setNotice({ kind: "error", text: tr(`复制同步配置失败: ${cleanErr(e)}`, `Failed to duplicate sync config: ${cleanErr(e)}`) });
    } finally {
      setBusy(false);
    }
  }

  /** 点击「预览 SQL」，生成预览后打开弹窗 */
  async function handlePreviewSync(cfg: SyncConfig) {
    setSyncRiskConfirmed(false);
    setPreviewSqlLimit(500);
    setSyncPreview({
      config: cfg,
      previews: [],
      loading: true,
      progress: { done: 0, total: cfg.tables.length, table: "" },
      error: null,
    });
    let unlisten: (() => void) | null = null;
    try {
      unlisten = await backend.onSyncPreviewProgress((p) => {
        setSyncPreview((prev) => (prev && prev.loading ? { ...prev, progress: p } : prev));
      });
      const previews = await backend.syncPreview(cfg);
      setSyncPreview({ config: cfg, previews, loading: false, progress: null, error: null });
    } catch (e) {
      setSyncPreview({ config: cfg, previews: [], loading: false, progress: null, error: String(e) });
    } finally {
      unlisten?.();
    }
  }

  /** 复制预览表的全量 SQL 到剪贴板（不受渲染条数限制） */
  async function copyPreviewSql(table: string, sqls: string[]) {
    try {
      await navigator.clipboard.writeText(sqls.join("\n"));
      setCopiedPreviewTable(table);
      setTimeout(() => setCopiedPreviewTable(null), 2000);
    } catch {
      // 剪贴板不可用时静默失败
    }
  }

  /** 下载预览表的全量 SQL 为 .sql 文件 */
  function downloadPreviewSql(table: string, sqls: string[]) {
    const blob = new Blob([sqls.join("\n")], { type: "text/plain;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${table}.sql`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 2000);
  }

  /** 弹窗中点「执行同步」，关闭预览弹窗，打开进度弹窗并执行 */
  async function handleConfirmSync() {
    if (!syncPreview || syncPreview.loading || syncPreview.error || busy) return;
    if (!syncPreview.previews.some((preview) => preview.allSql.length > 0)) return;
    if (syncPreview.previews.some((preview) => preview.warnings.length > 0) && !syncRiskConfirmed) return;
    const cfg = syncPreview.config;
    const expectedPreview = syncPreview.previews;
    setSyncPreview(null);
    setBusy(true);
    setNotice(null);
    setSyncReport(null);
    setSyncRunState({
      totalTables: cfg.tables.length,
      doneTables: 0,
      currentTable: null,
      sqlIndex: 0,
      totalSqls: 0,
      lines: [],
    });
    let unlisten: (() => void) | null = null;
    try {
      // 订阅后端逐条推送的执行进度，驱动进度条与 SQL 日志
      unlisten = await backend.onSyncProgress((p: SyncProgressEvent) => {
        setSyncRunState((prev) => {
          if (!prev) return prev;
          const next = { ...prev };
          let line: { kind: "table" | "sql" | "ok" | "err" | "skip"; text: string } | null = null;
          switch (p.phase) {
            case "preflight":
              next.currentTable = p.table ?? null;
              line = { kind: "table", text: `${tr("校验", "Verify")} (${p.tableIndex + 1}/${p.totalTables}) ${p.table ?? ""} — ${p.message ?? ""}` };
              break;
            case "start":
              next.totalTables = p.totalTables;
              break;
            case "table":
              next.currentTable = p.table ?? null;
              next.sqlIndex = 0;
              next.totalSqls = 0;
              line = {
                kind: "table",
                text: `▸ (${p.tableIndex + 1}/${p.totalTables}) ${p.table ?? ""} — ${p.message ?? ""}`,
              };
              break;
            case "sql":
              next.sqlIndex = p.sqlIndex ?? next.sqlIndex;
              next.totalSqls = p.totalSqls ?? next.totalSqls;
              line = {
                kind: "sql",
                text: `[${p.sqlIndex ?? "?"}/${p.totalSqls ?? "?"}] ${p.sql ?? ""}`,
              };
              break;
            case "table-done":
              next.doneTables = Math.max(next.doneTables, p.tableIndex + 1);
              line = p.skipped
                ? {
                    kind: "skip",
                    text: `↷ ${p.table ?? ""} — ${tr("无变化，跳过", "No changes, skipped")}`,
                  }
                : {
                    kind: p.ok ? "ok" : "err",
                    text: `${p.ok ? "✔" : "✖"} ${p.table ?? ""} — ${p.message ?? ""}`,
                  };
              break;
            default:
              break;
          }
          if (line) {
            next.lines = [...next.lines, line];
            // 日志上限 600 条，防止大库同步内存膨胀
            if (next.lines.length > 600) next.lines = next.lines.slice(-600);
          }
          return next;
        });
      });
      const report = await backend.syncRun(cfg, expectedPreview, syncRiskConfirmed);
      setSyncReport(report);
      setLastSyncConfig(cfg);
      backend.syncHistoryList(50).then(setSyncHistory).catch(() => {});
      setNotice({
        kind: report.failedTables === 0 && !report.cancelled ? "info" : "error",
        text: isEn
          ? `${report.cancelled ? "Sync stopped" : "Sync completed"}: ${report.successTables} succeeded${
              report.skippedTables > 0 ? ` (${report.skippedTables} skipped)` : ""
            }, ${report.failedTables} failed, ${report.notRunTables} not run`
          : `${report.cancelled ? "同步已停止" : "同步完成"}：成功 ${report.successTables} 张表${
              report.skippedTables > 0 ? `（其中跳过 ${report.skippedTables}）` : ""
            }，失败 ${report.failedTables} 张表，未执行 ${report.notRunTables} 张表`,
      });
    } catch (e) {
      setNotice({ kind: "error", text: tr(`同步失败: ${e}`, `Sync failed: ${e}`) });
    } finally {
      unlisten?.();
      setBusy(false);
      setSyncCancelling(false);
      setSyncRunState(null);
    }
  }

  async function handleCancelSync() {
    if (syncCancelling) return;
    setSyncCancelling(true);
    try {
      await backend.syncCancel();
    } catch {
      // ignore
    }
  }

  function handleRetryFailedSync() {
    if (!syncReport || !lastSyncConfig) return;
    const succeeded = new Set(
      syncReport.results.filter((r) => r.ok).map((r) => r.table),
    );
    const retryTables = lastSyncConfig.tables.filter((t) => !succeeded.has(t));
    if (retryTables.length === 0) return;
    void handlePreviewSync({
      ...lastSyncConfig,
      tables: retryTables,
    });
  }

  /** 关闭 SQL 预览弹窗 */
  function handleClosePreview() {
    setSyncPreview(null);
  }

  // ─── 打开 Tab（复用已有 Tab 或新建）──────────────────────────────────────

  async function loadWorkspaceTables(tabId: string, cfg: ConnectionConfig) {
    if (Object.entries(structureOperations).some(([key, operation]) => key.startsWith(`${tabId}:`) && operation === "saving")) return;
    if (hasMultipleDatabases(cfg.kind) && !cfg.database.trim()) return;
    const request = ++workspaceRequest.current;
    workspaceRequests.current[tabId] = request;
    setOpenTabs((previous) => previous.map((tab) => tab.id === tabId ? {
      ...tab, cfg, databaseLoading: false, tablesLoading: true, objectError: null,
      tableList: [], activeTable: null, tableDetail: null, tableRows: null, currentPage: 1,
      sqlResult: null, sql: tab.cfg.database === cfg.database ? tab.sql : "",
    } : tab));
    setTableFilter("");
    setActiveWorkbenchTab("columns");
    const started = Date.now();
    try {
      const tables = await backend.dbSchemaTables(cfg);
      if (workspaceRequests.current[tabId] !== request) return;
      setOpenTabs((previous) => previous.map((tab) => tab.id === tabId ? { ...tab, tableList: tables, tablesLoading: false } : tab));
      logSql(cfg, "-- 加载当前数据库的表/对象", true, Date.now() - started);
      // 后台静默预热当前库表列缓存，支撑 CodeMirror 6 多表 JOIN 别名自动补全
      if (supportsRelationalEdit(cfg.kind) && tables.length > 0 && tables.length <= 200) {
        const cacheKey = `${cfg.id}::${cfg.database}`;
        void backend
          .dbSchemaEr(cfg)
          .then((details) => {
            const map: Record<string, string[]> = {};
            for (const d of details) {
              const colNames = d.columns.map((c) => c.name);
              map[d.table.name] = colNames;
              const base = tableBaseName(d.table.name);
              if (base !== d.table.name && !map[base]) {
                map[base] = colNames;
              }
            }
            setSchemaColumnsCache((prev) => ({ ...prev, [cacheKey]: { ...(prev[cacheKey] ?? {}), ...map } }));
          })
          .catch(() => {
            // ignore background autocomplete warmup failure
          });
      }
    } catch (issue) {
      if (workspaceRequests.current[tabId] !== request) return;
      setOpenTabs((previous) => previous.map((tab) => tab.id === tabId ? { ...tab, tablesLoading: false, objectError: cleanErr(issue) } : tab));
      logSql(cfg, "-- 加载当前数据库的表/对象", false, Date.now() - started, undefined, String(issue));
    }
  }

  async function loadWorkspaceDatabases(tabId: string, cfg: ConnectionConfig, preferredDatabase?: string) {
    if (Object.entries(structureOperations).some(([key, operation]) => key.startsWith(`${tabId}:`) && operation === "saving")) return;
    const request = ++workspaceRequest.current;
    workspaceRequests.current[tabId] = request;
    setOpenTabs((previous) => previous.map((tab) => tab.id === tabId ? {
      ...tab, cfg: { ...cfg, database: "" }, databases: [], databaseLoading: true,
      tablesLoading: false, objectError: null, tableList: [], activeTable: null,
      tableDetail: null, tableRows: null, sqlResult: null,
    } : tab));
    try {
      const catalog = {
        ...cfg,
        database: isMysqlCompatible(cfg.kind)
          ? ""
          : cfg.kind === "postgres"
            ? cfg.database.trim() || "postgres"
            : cfg.kind === "mssql"
              ? cfg.database.trim() || "master"
              : cfg.kind === "mongodb"
                ? cfg.database.trim() || "admin"
                : cfg.database.trim() || "default",
      };
      const databases = [...new Set(await backend.dbDatabases(catalog))];
      if (workspaceRequests.current[tabId] !== request) return;
      setOpenTabs((previous) => previous.map((tab) => tab.id === tabId ? { ...tab, databases, databaseLoading: false } : tab));
      const preferred = (preferredDatabase ?? cfg.database).trim();
      const matchedPreferred = preferred
        ? databases.find((db) => db === preferred) ??
          databases.find((db) => db.toLowerCase() === preferred.toLowerCase())
        : undefined;
      const autoDatabase = matchedPreferred ?? (databases.length === 1 ? databases[0] : "");
      if (autoDatabase) await loadWorkspaceTables(tabId, { ...cfg, database: autoDatabase });
    } catch (issue) {
      if (workspaceRequests.current[tabId] !== request) return;
      setOpenTabs((previous) => previous.map((tab) => tab.id === tabId ? { ...tab, databaseLoading: false, objectError: cleanErr(issue) } : tab));
    }
  }

  async function handleOpenTab(cfg: ConnectionConfig) {
    const existing = openTabs.find((tab) => tab.id === cfg.id);
    setActiveTabId(cfg.id);
    setView("query");
    setResourcePanel("objects");
    if (existing) return;
    const relational = hasMultipleDatabases(cfg.kind);
    const initialQuery = makeQuerySubTab(
      tr("查询 1", "Query 1"),
      cfg.kind === "sqlite" || cfg.kind === "duckdb"
        ? "SELECT 1;"
        : cfg.kind === "mongodb"
          ? "show collections"
          : "",
    );
    const newTab: TabState = {
      id: cfg.id, cfg: relational ? { ...cfg, database: "" } : cfg, catalogCfg: cfg,
      databases: [], databaseLoading: relational, tablesLoading: !relational, objectError: null,
      tableList: [], schemaExpanded: true, activeTable: null, tableDetail: null,
      tableRows: null, currentPage: 1, pageSize: DEFAULT_PAGE_SIZE,
      queries: [initialQuery], activeQueryTabId: initialQuery.id,
      sql: initialQuery.sql, sqlResult: null,
    };
    setOpenTabs((previous) => previous.some((tab) => tab.id === cfg.id) ? previous : [...previous, newTab]);
    setActiveWorkbenchTab("columns");
    setStructureSubTab("columns");
    if (relational) await loadWorkspaceDatabases(cfg.id, cfg);
    else await loadWorkspaceTables(cfg.id, cfg);
  }

  // ─── Tab 内操作：多查询子标签与保存的查询（对标 Navicat）─────────────────

  function addQuerySubTab(tabId: string, title?: string, initialSql = "", savedId?: string) {
    setOpenTabs((prev) =>
      prev.map((t) => {
        if (t.id !== tabId) return t;
        const nextIdx = t.queries.length + 1;
        const q = makeQuerySubTab(title || tr(`查询 ${nextIdx}`, `Query ${nextIdx}`), initialSql, savedId);
        return {
          ...t,
          queries: [...t.queries, q],
          activeQueryTabId: q.id,
          sql: q.sql,
          sqlResult: q.result,
        };
      }),
    );
  }

  function switchQuerySubTab(tabId: string, queryTabId: string) {
    setOpenTabs((prev) =>
      prev.map((t) => {
        if (t.id !== tabId) return t;
        const q = t.queries.find((item) => item.id === queryTabId);
        if (!q) return t;
        return { ...t, activeQueryTabId: q.id, sql: q.sql, sqlResult: q.result };
      }),
    );
  }

  function closeQuerySubTab(tabId: string, queryTabId: string) {
    setOpenTabs((prev) =>
      prev.map((t) => {
        if (t.id !== tabId || t.queries.length <= 1) return t;
        const idx = t.queries.findIndex((item) => item.id === queryTabId);
        if (idx < 0) return t;
        const nextQueries = t.queries.filter((item) => item.id !== queryTabId);
        const nextActive =
          t.activeQueryTabId === queryTabId
            ? nextQueries[Math.max(0, idx - 1)]
            : nextQueries.find((item) => item.id === t.activeQueryTabId) ?? nextQueries[0];
        return {
          ...t,
          queries: nextQueries,
          activeQueryTabId: nextActive.id,
          sql: nextActive.sql,
          sqlResult: nextActive.result,
        };
      }),
    );
  }

  async function handleSaveQuerySubmit() {
    if (!activeTab || !saveQueryDialog) return;
    const name = saveQueryDialog.name.trim();
    const sql = saveQueryDialog.sql.trim();
    if (!name || !sql) return;
    try {
      const saved = await backend.savedQueryUpsert({
        id: saveQueryDialog.id,
        name,
        connId: saveQueryDialog.global ? "" : activeTab.id,
        database: activeTab.cfg.database ?? "",
        sql,
        createdAt: "",
        updatedAt: "",
      });
      const list = await backend.savedQueryList();
      setSavedQueries(list);
      // 同步当前查询子标签标题与关联 ID
      setOpenTabs((prev) =>
        prev.map((t) => {
          if (t.id !== activeTab.id) return t;
          const nextQueries = t.queries.map((q) =>
            q.id === t.activeQueryTabId ? { ...q, title: saved.name, savedId: saved.id } : q,
          );
          return { ...t, queries: nextQueries };
        }),
      );
      setSaveQueryDialog(null);
      setNotice({ kind: "info", text: tr(`查询「${saved.name}」已保存`, `Saved query "${saved.name}"`) });
    } catch (e) {
      setNotice({ kind: "error", text: tr(`保存查询失败: ${cleanErr(e)}`, `Failed to save query: ${cleanErr(e)}`) });
    }
  }

  async function handleDeleteSavedQuery(q: SavedQuery) {
    if (!window.confirm(tr(`确认删除已保存的查询「${q.name}」？`, `Delete saved query "${q.name}"?`))) return;
    try {
      await backend.savedQueryDelete(q.id);
      setSavedQueries((prev) => prev.filter((item) => item.id !== q.id));
      setNotice({ kind: "info", text: tr(`已删除查询「${q.name}」`, `Deleted query "${q.name}"`) });
    } catch (e) {
      setNotice({ kind: "error", text: tr(`删除失败: ${cleanErr(e)}`, `Delete failed: ${cleanErr(e)}`) });
    }
  }

  async function handleTableMaintenance(
    tabId: string,
    action: "truncate" | "drop" | "rename",
    tableName: string,
  ) {
    const tab = openTabs.find((t) => t.id === tabId);
    if (!tab || tab.cfg.readOnly || tab.cfg.kind === "redis") return;

    let newName: string | undefined;
    if (action === "rename") {
      const base = tableBaseName(tableName);
      const entered = window.prompt(tr(`将表「${base}」重命名为：`, `Rename table "${base}" to:`), base);
      if (!entered || !entered.trim() || entered.trim() === base) return;
      newName = entered.trim();
    } else if (action === "truncate") {
      const ok = window.confirm(
        isEn
          ? `${tab.cfg.env === "prod" ? "⚠ Production (PROD)!\n" : ""}Truncate all rows in "${tableName}"? This cannot be undone!`
          : `${tab.cfg.env === "prod" ? "⚠ 生产环境 (PROD)！\n" : ""}确认清空表「${tableName}」的所有数据？此操作不可逆！`,
      );
      if (!ok) return;
    } else if (action === "drop") {
      const entered = window.prompt(
        isEn
          ? `${tab.cfg.env === "prod" ? "⚠ Production (PROD)!\n" : ""}Dropping "${tableName}" permanently deletes its schema and data.\nType "${tableBaseName(tableName)}" to confirm:`
          : `${tab.cfg.env === "prod" ? "⚠ 生产环境 (PROD)！\n" : ""}删除表「${tableName}」将永久丢失结构与数据。\n请输入表名「${tableBaseName(tableName)}」以确认删除：`,
      );
      if (entered !== tableBaseName(tableName)) {
        if (entered !== null) setNotice({ kind: "error", text: tr("输入的表名不匹配，已取消删除", "Table name did not match; drop cancelled") });
        return;
      }
    }

    setBusy(true);
    const t0 = Date.now();
    try {
      const executedSql = await backend.dbTableMaintenance(tab.cfg, action, tableName, newName);
      logSql(tab.cfg, executedSql, true, Date.now() - t0, undefined, undefined, "maintenance");
      if (action === "truncate") {
        setNotice({ kind: "info", text: tr(`已清空表「${tableName}」`, `Truncated table "${tableName}"`) });
        if (tab.activeTable === tableName) {
          await loadPageInTab(tabId, tableName, 1);
        }
      } else {
        setNotice({
          kind: "info",
          text:
            action === "drop"
              ? tr(`已删除表「${tableName}」`, `Dropped table "${tableName}"`)
              : tr(`已重命名为「${newName}」`, `Renamed table to "${newName}"`),
        });
        await loadWorkspaceTables(tabId, tab.cfg);
      }
    } catch (e) {
      logSql(tab.cfg, `-- ${action} ${tableName}`, false, Date.now() - t0, undefined, String(e), "maintenance");
      setNotice({ kind: "error", text: tr(`操作失败: ${cleanErr(e)}`, `Operation failed: ${cleanErr(e)}`) });
    } finally {
      setBusy(false);
    }
  }

  async function handleCreateDatabaseSubmit() {
    if (!activeTab || !createDbDialog) return;
    const name = createDbDialog.name.trim();
    if (!name) return;
    setBusy(true);
    const t0 = Date.now();
    try {
      const sql = await backend.dbCreateDatabase(
        activeTab.catalogCfg,
        name,
        isMysqlCompatible(activeTab.cfg.kind) ? createDbDialog.charset : undefined,
      );
      logSql(activeTab.catalogCfg, sql, true, Date.now() - t0, undefined, undefined, "ddl");
      setCreateDbDialog(null);
      setNotice({ kind: "info", text: tr(`数据库「${name}」创建成功`, `Created database "${name}"`) });
      await loadWorkspaceDatabases(activeTab.id, activeTab.catalogCfg, name);
    } catch (e) {
      logSql(activeTab.catalogCfg, `CREATE DATABASE ${name}`, false, Date.now() - t0, undefined, String(e), "ddl");
      setNotice({ kind: "error", text: tr(`创建数据库失败: ${cleanErr(e)}`, `Failed to create database: ${cleanErr(e)}`) });
    } finally {
      setBusy(false);
    }
  }

  // ─── 关闭 Tab ─────────────────────────────────────────────────────────────

  function handleCloseTab(tabId: string) {
    workspaceRequests.current[tabId] = ++workspaceRequest.current;
    const idx = openTabs.findIndex((t) => t.id === tabId);
    if (idx < 0) return;
    void backend.connDisconnect(tabId).catch(() => {});
    const next = [...openTabs];
    next.splice(idx, 1);
    setOpenTabs(next);
    if (activeTabId === tabId) {
      setActiveTabId(next.length > 0 ? next[Math.max(0, idx - 1)].id : null);
    }
  }

  // ─── Tab 内操作：选中表 ───────────────────────────────────────────────────

  async function selectTableInTab(tabId: string, tableName: string) {
    const tab = openTabs.find((t) => t.id === tabId);
    if (!tab || tab.tablesLoading || tab.databaseLoading || (hasMultipleDatabases(tab.cfg.kind) && !tab.cfg.database)) return;
    setOpenTabs((prev) =>
      prev.map((t) =>
        t.id === tabId
          ? {
              ...t,
              activeTable: tableName,
              tableDetail: null,
              tableRows: null,
              currentPage: 1,
              whereClause: "",
              orderBy: "",
              orderDir: "ASC",
            }
          : t,
      ),
    );
    setActiveWorkbenchTab("columns");
    setStructureSubTab("columns");
    setBusy(true);
    const t0 = Date.now();
    let ok = false;
    let rc = 0;
    const pageSize = tab.pageSize || DEFAULT_PAGE_SIZE;
    try {
      const [detail, rows] = await Promise.all([
        backend.dbTableInfo(tab.cfg, tableName),
        backend.dbTableRows(tab.cfg, tableName, pageSize, 0),
      ]);
      setOpenTabs((prev) =>
        prev.map((t) => t.id === tabId && t.cfg.database === tab.cfg.database && t.activeTable === tableName ? { ...t, tableDetail: detail, tableRows: rows } : t),
      );
      ok = true;
      rc = rows.fetchedRows;
    } catch (e) {
      setNotice({ kind: "error", text: tr(`加载表详情失败: ${cleanErr(e)}`, `Failed to load table details: ${cleanErr(e)}`) });
    } finally {
      logSql(tab.cfg, `SELECT * FROM "${tableName}" LIMIT ${pageSize} OFFSET 0`, ok, Date.now() - t0, rc);
      setBusy(false);
    }
  }

  // ─── Tab 内操作：加载表列表（刷新） ─────────────────────────────────────

  async function loadTableListInTab(tabId: string) {
    const tab = openTabs.find((item) => item.id === tabId);
    if (!tab || tab.databaseLoading || tab.tablesLoading || busy) return;
    if (hasMultipleDatabases(tab.cfg.kind) && !tab.cfg.database) {
      await loadWorkspaceDatabases(tabId, tab.catalogCfg);
    } else {
      await loadWorkspaceTables(tabId, tab.cfg);
    }
  }

  // ─── Tab 内操作：分页 / 筛选 / 排序 ─────────────────────────────────────────

  async function loadPageInTab(
    tabId: string,
    tableName: string,
    page: number,
    overrideWhere?: string,
    overrideOrderBy?: string,
    overrideOrderDir?: "ASC" | "DESC",
    overridePageSize?: number,
  ) {
    const tab = openTabs.find((t) => t.id === tabId);
    if (!tab) return;
    const whereClause = overrideWhere !== undefined ? overrideWhere : (tab.whereClause ?? "");
    const orderBy = overrideOrderBy !== undefined ? overrideOrderBy : (tab.orderBy ?? "");
    const orderDir = overrideOrderDir !== undefined ? overrideOrderDir : (tab.orderDir ?? "ASC");
    const pageSize = overridePageSize ?? (tab.pageSize || DEFAULT_PAGE_SIZE);
    setOpenTabs((prev) =>
      prev.map((t) =>
        t.id === tabId
          ? { ...t, currentPage: page, pageSize, whereClause, orderBy, orderDir }
          : t,
      ),
    );
    setBusy(true);
    const t0 = Date.now();
    try {
      const rows = await backend.dbTableRows(
        tab.cfg,
        tableName,
        pageSize,
        (page - 1) * pageSize,
        whereClause,
        orderBy,
        orderDir,
      );
      setOpenTabs((prev) =>
        prev.map((t) =>
          t.id === tabId && t.cfg.database === tab.cfg.database && t.activeTable === tableName
            ? { ...t, tableRows: rows }
            : t,
        ),
      );
    } catch (e) {
      setNotice({ kind: "error", text: tr(`加载第 ${page} 页失败: ${cleanErr(e)}`, `Failed to load page ${page}: ${cleanErr(e)}`) });
    } finally {
      const wherePart = whereClause.trim() ? ` WHERE ${whereClause.trim()}` : "";
      const orderPart = orderBy.trim() ? ` ORDER BY ${orderBy.trim()} ${orderDir}` : "";
      logSql(
        tab.cfg,
        `SELECT * FROM "${tableName}"${wherePart}${orderPart} LIMIT ${pageSize} OFFSET ${(page - 1) * pageSize}`,
        true,
        Date.now() - t0,
      );
      setBusy(false);
    }
  }

  // ─── Tab 内操作：SQL 执行 ─────────────────────────────────────────────────

  async function runSqlInTab(tabId: string, overrideSql?: string) {
    const tab = openTabs.find((t) => t.id === tabId);
    const sqlText = (overrideSql ?? tab?.sql ?? "").trim();
    if (!tab || !sqlText || busy || activeQueryId || tab.databaseLoading || tab.tablesLoading || (hasMultipleDatabases(tab.cfg.kind) && !tab.cfg.database)) return;

    const risk = detectHighRiskSql(sqlText, tab.cfg.kind, tab.cfg.env, locale);
    if (risk) {
      const ok = window.confirm(
        isEn
          ? `${risk}.\n\nTarget: ${tab.cfg.name || tab.cfg.kind}${tab.cfg.database ? ` / ${tab.cfg.database}` : ""}\n\nProceed anyway?`
          : `${risk}。\n\n目标连接：${tab.cfg.name || tab.cfg.kind}${tab.cfg.database ? ` / ${tab.cfg.database}` : ""}\n\n确认继续执行吗？`,
      );
      if (!ok) return;
    }

    const queryId = crypto.randomUUID();
    setActiveQueryId(queryId);
    setBusy(true);
    setNotice(null);
    const t0 = Date.now();
    try {
      const r = await backend.dbExecute(tab.cfg, sqlText, queryId, 60, queryMaxRows);
      setOpenTabs((prev) =>
        prev.map((t) => {
          if (t.id !== tabId || t.cfg.database !== tab.cfg.database) return t;
          const nextQueries = t.queries.map((q) =>
            q.id === tab.activeQueryTabId ? { ...q, result: r } : q,
          );
          return { ...t, sqlResult: t.activeQueryTabId === tab.activeQueryTabId ? r : t.sqlResult, queries: nextQueries };
        }),
      );
      setActiveWorkbenchTab("sql");
      logSql(tab.cfg, sqlText, true, Date.now() - t0, r.rowCount);
    } catch (e) {
      setNotice({ kind: "error", text: tr(`执行失败: ${cleanErr(e)}`, `Execution failed: ${cleanErr(e)}`) });
      logSql(tab.cfg, sqlText, false, Date.now() - t0, undefined, String(e));
    } finally {
      setActiveQueryId(null);
      setBusy(false);
    }
  }

  async function cancelActiveQuery() {
    if (!activeQueryId) return;
    try {
      await backend.dbCancelQuery(activeQueryId);
    } catch {
      // ignore
    }
  }

  // ─── Tab 内操作：CSV 导出 ─────────────────────────────────────────────────

  async function exportCsvInTab(tabId: string, tableName: string) {
    const tab = openTabs.find((t) => t.id === tabId);
    if (!tab) return;
    const t0 = Date.now();
    try {
      const { save } = await import("@tauri-apps/plugin-dialog");
      const path = await save({
        defaultPath: `${tableName}.csv`,
        filters: [{ name: tr("CSV 文件", "CSV File"), extensions: ["csv"] }],
      });
      if (path) {
        const count = await backend.dbExportCsv(tab.cfg, tableName, path);
        setNotice({ kind: "info", text: tr(`已导出 ${count.toLocaleString()} 行到 CSV`, `Exported ${count.toLocaleString()} rows to CSV`) });
        logSql(tab.cfg, `SELECT * FROM "${tableName}" (CSV 导出)`, true, Date.now() - t0, count, undefined, "export");
      }
    } catch (e) {
      setNotice({ kind: "error", text: tr(`导出失败: ${e}`, `Export failed: ${e}`) });
      logSql(tab.cfg, `SELECT * FROM "${tableName}" (CSV 导出)`, false, Date.now() - t0, undefined, String(e), "export");
    }
  }

  async function importCsvInTab(tabId: string, tableName: string) {
    const tab = openTabs.find((t) => t.id === tabId);
    if (!tab || tab.cfg.readOnly) return;
    if (tab.cfg.env === "prod") {
      const ok = window.confirm(
        tr(
          `当前为生产环境（PROD），确定将 CSV 文件导入到表「${tableName}」吗？`,
          `Production (PROD): import CSV data into table "${tableName}"?`,
        ),
      );
      if (!ok) return;
    }
    const t0 = Date.now();
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({
        multiple: false,
        filters: [{ name: tr("CSV 文件", "CSV File"), extensions: ["csv"] }],
      });
      if (!selected || typeof selected !== "string") return;
      setBusy(true);
      const res = await backend.dbImportCsv(tab.cfg, tableName, selected);
      setNotice({
        kind: "info",
        text: isEn
          ? `CSV import done: ${res.rows.toLocaleString()} rows (${res.statements} batches, ${res.durationMs} ms)`
          : `CSV 导入完成：写入 ${res.rows.toLocaleString()} 行（${res.statements} 批，耗时 ${res.durationMs} ms）`,
      });
      logSql(tab.cfg, `-- CSV 导入到 "${tableName}" (${selected})`, true, Date.now() - t0, res.rows, undefined, "import");
      await loadPageInTab(tabId, tableName, 1);
    } catch (e) {
      setNotice({ kind: "error", text: tr(`CSV 导入失败: ${cleanErr(e)}`, `CSV import failed: ${cleanErr(e)}`) });
      logSql(tab.cfg, `-- CSV 导入到 "${tableName}"`, false, Date.now() - t0, undefined, String(e), "import");
    } finally {
      setBusy(false);
    }
  }

  async function importSqlFileInTab(tabId: string) {
    const tab = openTabs.find((t) => t.id === tabId);
    if (!tab || tab.cfg.readOnly || tab.cfg.kind === "redis") return;
    const t0 = Date.now();
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({
        multiple: false,
        filters: [{ name: tr("SQL 脚本", "SQL Script"), extensions: ["sql"] }],
      });
      if (!selected || typeof selected !== "string") return;
      const warn = isEn
        ? `${tab.cfg.env === "prod" ? "⚠ Production (PROD)! " : ""}Execute SQL script on "${tab.cfg.name} / ${tab.cfg.database || tab.cfg.kind}"?\n${selected}`
        : tab.cfg.env === "prod"
          ? `⚠ 当前为生产环境（PROD）！确定在「${tab.cfg.name} / ${tab.cfg.database || tab.cfg.kind}」中执行 SQL 文件：\n${selected}？`
          : `确定在「${tab.cfg.name} / ${tab.cfg.database || tab.cfg.kind}」中执行 SQL 文件：\n${selected}？`;
      if (!window.confirm(warn)) return;
      setBusy(true);
      const res = await backend.dbImportSqlFile(tab.cfg, selected);
      setNotice({
        kind: "info",
        text: isEn
          ? `SQL script finished: ${res.statements} statements (${res.durationMs} ms)`
          : `SQL 脚本执行完成：共 ${res.statements} 条语句，耗时 ${res.durationMs} ms`,
      });
      logSql(tab.cfg, `-- 执行 SQL 脚本 (${selected})`, true, Date.now() - t0, res.rows, undefined, "import");
      await loadTableListInTab(tabId);
    } catch (e) {
      setNotice({ kind: "error", text: tr(`SQL 脚本执行失败: ${cleanErr(e)}`, `SQL script failed: ${cleanErr(e)}`) });
      logSql(tab.cfg, `-- 执行 SQL 脚本`, false, Date.now() - t0, undefined, String(e), "import");
    } finally {
      setBusy(false);
    }
  }

  // ─── Tab 内操作：SQL 导出（单表 / 全库）────────────────────────────

  async function runSqlExport() {
    if (!sqlExportTarget) return;
    const baseCfg = sqlExportTarget.cfg ?? activeTab?.cfg;
    if (!baseCfg) return;
    if (!sqlExportTarget.cfg && activeTab && (activeTab.databaseLoading || activeTab.tablesLoading)) return;
    if (hasMultipleDatabases(baseCfg.kind) && !baseCfg.database?.trim()) {
      setNotice({ kind: "error", text: tr("请先选择或配置需要导出的数据库名称", "Please select or configure a database to export") });
      return;
    }
    const t0 = Date.now();
    const scope = sqlExportTarget.table;
    setSqlExporting(true);
    try {
      const full = baseCfg.id ? await backend.connGet(baseCfg.id).catch(() => null) : null;
      const exportCfg: ConnectionConfig = full ? { ...full, database: baseCfg.database } : baseCfg;
      const { save } = await import("@tauri-apps/plugin-dialog");
      const defaultName = scope
        ? `${tableBaseName(scope)}.sql`
        : `${exportCfg.database?.trim() || exportCfg.name || "database"}-full-${new Date().toISOString().slice(0, 10)}.sql`;
      const path = await save({
        defaultPath: defaultName,
        filters: [{ name: "SQL Script", extensions: ["sql"] }],
      });
      if (path) {
        const r = await backend.dbExportSql(exportCfg, scope, sqlExportOpts, path);
        setNotice({
          kind: "info",
          text: isEn
            ? `SQL export complete: ${r.tables} tables / ${r.rows.toLocaleString()} rows → ${path}`
            : `SQL 导出完成：${r.tables} 张表 / ${r.rows.toLocaleString()} 行 → ${path}`,
        });
        logSql(exportCfg, `-- SQL 导出（${scope ? `单表 ${scope}` : "全库全量"}）`, true, Date.now() - t0, r.rows, undefined, "export");
      }
      setSqlExportTarget(null);
    } catch (e) {
      setNotice({ kind: "error", text: tr(`SQL 导出失败: ${cleanErr(e)}`, `SQL export failed: ${cleanErr(e)}`) });
      logSql(baseCfg, `-- SQL 导出（${scope ? `单表 ${scope}` : "全库全量"}）`, false, Date.now() - t0, undefined, String(e), "export");
    } finally {
      setSqlExporting(false);
    }
  }

  function updateSqlInTab(tabId: string, sql: string) {
    setOpenTabs((prev) =>
      prev.map((t) => {
        if (t.id !== tabId) return t;
        const nextQueries = t.queries.map((q) =>
          q.id === t.activeQueryTabId ? { ...q, sql } : q,
        );
        return { ...t, sql, queries: nextQueries };
      }),
    );
  }

  function toggleSchemaExpandedInTab(tabId: string) {
    setOpenTabs((prev) => prev.map((t) => t.id === tabId ? { ...t, schemaExpanded: !t.schemaExpanded } : t));
  }

  // ─── 分库 SQL / 操作审计日志记录 ────────────────────────────────────────

  function logSql(
    cfg: ConnectionConfig,
    sqlText: string,
    success: boolean,
    durationMs?: number,
    rowCount?: number,
    error?: string,
    action?: string,
  ) {
    const now = new Date();
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    const connName = cfg.name || cfg.kind;
    const database = (cfg.database ?? "").trim();
    const optimistic: SqlLogEntry = {
      id,
      connId: cfg.id,
      timestamp: now,
      connectionName: connName,
      dbKind: cfg.kind,
      database,
      action,
      sql: sqlText,
      success,
      rowCount,
      durationMs,
      error,
    };
    setSqlLogEntries((prev) => [optimistic, ...prev].slice(0, 500));
    void backend
      .sqlHistoryAdd({
        id,
        connId: cfg.id,
        connName,
        dbKind: cfg.kind,
        database,
        action: action ?? "",
        sql: sqlText,
        ok: success,
        durationMs: durationMs ?? 0,
        rowCount: rowCount ?? 0,
        error,
        executedAt: now.toISOString(),
      })
      .then((saved) => {
        // 用后端脱敏且归类后的记录回写本地状态，确保前端内存也不留明文凭据
        setSqlLogEntries((prev) =>
          prev.map((item) =>
            item.id === saved.id
              ? {
                  ...item,
                  sql: saved.sql,
                  action: saved.action,
                  error: saved.error,
                }
              : item,
          ),
        );
        backend.auditLogBuckets().then(setAuditBuckets).catch(() => {});
      })
      .catch(() => {});
  }

  // ─── 分组管理 ───────────────────────────────────────────────────────────

  /** 所有已使用的分组名（有序、去重） */
  function allGroups(): string[] {
    const set = new Set<string>(savedGroups);
    for (const c of connections) {
      const g = (c.group ?? "").trim();
      if (g) set.add(g);
    }
    return Array.from(set).sort();
  }

  function toggleGroupCollapse(group: string) {
    setCollapsedGroups((prev) => {
      const next = new Set(prev);
      if (next.has(group)) next.delete(group); else next.add(group);
      return next;
    });
  }

  function openGroupDialog(name = "") {
    setGroupDialog({ name, existing: !!name });
    setGroupSelection(new Set());
    setGroupSearch("");
    setGroupError("");
  }

  const groupCandidates = connections.filter((cfg) =>
    (!groupDialog?.existing || (cfg.group ?? "").trim() !== groupDialog.name) &&
    `${cfg.name} ${cfg.kind} ${cfg.group ?? tr("未分组", "Ungrouped")} ${cfg.host} ${cfg.database}`.toLowerCase().includes(groupSearch.trim().toLowerCase()),
  );

  async function saveGroupSelection() {
    if (!groupDialog || groupSaving) return;
    const name = groupDialog.name.trim();
    if (!name || ["__ungrouped__", "未分组", "Ungrouped"].includes(name)) {
      setGroupError(tr("请输入有效的分组名称，不能使用「未分组」。", 'Please enter a valid group name (cannot use "Ungrouped").'));
      return;
    }
    if (!groupDialog.existing && allGroups().includes(name)) {
      setGroupError(tr("该分组已存在，请使用该组的「添加连接」入口。", 'This group already exists. Use "Add Connections" on that group.'));
      return;
    }
    setGroupSaving(true);
    setGroupError("");
    try {
      await backend.groupSave(name, [...groupSelection]);
      await loadConnections();
      setCollapsedGroups((prev) => { const expanded = new Set(prev); expanded.delete(name); return expanded; });
      setNotice({
        kind: "info",
        text: tr(
          `分组「${name}」已保存，添加 ${groupSelection.size} 个连接`,
          `Group "${name}" saved with ${groupSelection.size} connections`,
        ),
      });
      setGroupDialog(null);
    } catch (error) {
      setGroupError(cleanErr(error));
    } finally {
      setGroupSaving(false);
    }
  }

  async function handleRenameGroup(oldName: string) {
    const name = renameGroupValue.trim();
    if (!name || name === oldName) { setRenamingGroup(null); return; }
    try {
      await backend.groupRename(oldName, name);
      setRenamingGroup(null);
      setRenameGroupValue("");
      await loadConnections();
    } catch (error) {
      setNotice({ kind: "error", text: tr(`重命名分组失败: ${cleanErr(error)}`, `Failed to rename group: ${cleanErr(error)}`) });
    }
  }

  async function handleDeleteGroup(groupName: string) {
    if (
      !window.confirm(
        tr(
          `确认删除分组「${groupName}」？分组内的连接不会被删除，将变为“未分组”。`,
          `Delete group "${groupName}"? Connections inside will be kept as Ungrouped.`,
        ),
      )
    )
      return;
    try {
      await backend.groupDelete(groupName);
      await loadConnections();
    } catch (error) {
      setNotice({ kind: "error", text: tr(`删除分组失败: ${cleanErr(error)}`, `Failed to delete group: ${cleanErr(error)}`) });
    }
  }

  /** 移动连接到指定分组（空串 = 移出分组） */
  function handleMoveToGroup(connId: string, group: string) {
    const cfg = connections.find((c) => c.id === connId);
    setGroupMenu(null);
    setNewGroupName("");
    if (!cfg || (cfg.group ?? "").trim() === group) return;
    void (async () => {
      try {
        if (group) await backend.groupSave(group, [connId]);
        else await backend.connUpsert({ ...cfg, group });
        await loadConnections();
      } catch (e) {
        setNotice({ kind: "error", text: tr(`移动分组失败: ${e}`, `Failed to move to group: ${e}`) });
      }
    })();
  }

  /** 将连接列表按 group 分组 */
  function groupConnections(): { group: string; connections: ConnectionConfig[] }[] {
    const map = new Map<string, ConnectionConfig[]>(allGroups().map((name) => [name, []]));
    for (const c of connections) {
      const g = (c.group ?? "").trim() || "__ungrouped__";
      if (!map.has(g)) map.set(g, []);
      map.get(g)!.push(c);
    }
    const result: { group: string; connections: ConnectionConfig[] }[] = [];
    const named = Array.from(map.entries())
      .filter(([k]) => k !== "__ungrouped__")
      .sort(([a], [b]) => a.localeCompare(b));
    for (const [group, conns] of named) {
      result.push({ group, connections: conns });
    }
    const ungrouped = map.get("__ungrouped__");
    if (ungrouped && ungrouped.length > 0) {
      result.push({ group: "__ungrouped__", connections: ungrouped });
    }
    return result;
  }

  // ─── 渲染辅助 ───────────────────────────────────────────────────────────

  function tableIcon(type: string) {
    if (type === "VIEW") return <FileJson size={14} />;
    if (type === "INDEX") return <Hash size={14} />;
    return <Table size={14} />;
  }

  function tableKindBadge(kind: DbKind) {
    return (
      <span className={`kind-badge kind-${kind}`}>{DB_KIND_META[kind]?.short ?? kind.toUpperCase()}</span>
    );
  }

  const kindOptions: DbKind[] = ALL_DB_KINDS;

  // ─── 渲染 ───────────────────────────────────────────────────────────────

  return (
    <div className="app-shell">
      {/* 顶部栏 */}
      <header className="topbar">
        <span className="logo">
          <Database size={18} />
          LazyDBA
        </span>
        <span className="sub">
          {t(locale, "appSubtitle")}{memTap ? ` · ${memTap}` : ""}
        </span>
        <div className="topbar-actions">
          <button
            className="btn xs topbar-cmd-btn"
            onClick={() => setPaletteOpen(true)}
            title={tr("打开全局命令面板（Cmd / Ctrl + K）", "Open Command Palette (Cmd / Ctrl + K)")}
          >
            <Search size={13} />
            {t(locale, "quickJump")}
            <kbd className="cmd-kbd">⌘K</kbd>
          </button>
          <button
            className="btn xs"
            onClick={() => setUpdateModalOpen(true)}
            title={tr("检查新版本更新", "Check for updates")}
            aria-label={tr("检查新版本更新", "Check for updates")}
          >
            {tr("更新", "Updates")}
          </button>
          <button
            className="btn xs"
            onClick={toggleLocale}
            title={t(locale, "switchLangTitle")}
            aria-label={t(locale, "switchLangTitle")}
          >
            {locale === "zh" ? "EN" : "中"}
          </button>
          <button
            className="icon-btn"
            onClick={() => void backend.appHideToTray().catch(() => {})}
            title={tr("最小化到系统托盘（定时同步保持后台运行）", "Minimize to system tray (keeps scheduled syncs running)")}
            aria-label={tr("最小化到系统托盘", "Minimize to system tray")}
          >
            <Minimize2 size={14} />
          </button>
          <button
            className="icon-btn"
            onClick={() => setTheme((cur) => (cur === "dark" ? "light" : "dark"))}
            title={theme === "dark" ? t(locale, "switchToLight") : t(locale, "switchToDark")}
            aria-label={tr("切换主题", "Toggle theme")}
          >
            {theme === "dark" ? <Sun size={15} /> : <Moon size={15} />}
          </button>
        </div>
      </header>

      {/* Toast 通知（右上角悬浮，自动消失） */}
      {notice && (
        <div className={`toast toast-${notice.kind}`} role="status">
          {notice.kind === "info" ? (
            <CheckCircle2 size={15} />
          ) : (
            <AlertTriangle size={15} />
          )}
          <span>{notice.text}</span>
          <button
            className="notice-close"
            onClick={() => setNotice(null)}
          >
            <X size={13} />
          </button>
        </div>
      )}

      <div className="main">
        {/* 左侧边栏 */}
        <aside className="sidebar" aria-label={tr("工作区侧栏", "Workspace sidebar")} style={{ width: sidebarWidth }}>
          <nav className="sidebar-nav navigation-rail" aria-label={tr("主要功能", "Primary navigation")}>
            <button
              className={`sidebar-btn ${view === "connections" ? "active" : ""}`}
              onClick={() => { setView("connections"); setResourcePanel("connections"); }}
              title={tr("连接管理", "Connections")}
              aria-current={view === "connections" ? "page" : undefined}
            >
              <Server size={16} />
              <span>{t(locale, "navConnections")}</span>
            </button>
            <button
              className={`sidebar-btn ${view === "query" ? "active" : ""}`}
              onClick={() => { setView("query"); setResourcePanel("objects"); }}
              disabled={openTabs.length === 0}
              title={openTabs.length === 0 ? tr("先打开一个连接，再浏览数据或执行查询", "Open a connection first to browse data or run queries") : tr("浏览数据与执行 SQL", "Browse data & run SQL")}
              aria-current={view === "query" ? "page" : undefined}
            >
              <SquareTerminal size={16} />
              <span>{t(locale, "navWorkbench")}</span>
            </button>
            <div className="navigation-rail-divider" />
            <button
              className={`sidebar-btn ${view === "sync" ? "active" : ""}`}
              onClick={() => setView("sync")}
              title={tr("跨库数据同步", "Cross-database sync")}
              aria-current={view === "sync" ? "page" : undefined}
            >
              <ArrowLeftRight size={16} />
              <span>{t(locale, "navSync")}</span>
            </button>
            <button
              className={`sidebar-btn ${view === "sqllog" ? "active" : ""}`}
              onClick={() => setView("sqllog")}
              title={tr("分库审计日志", "Per-database audit logs")}
              aria-current={view === "sqllog" ? "page" : undefined}
            >
              <Clock size={16} />
              <span>{t(locale, "navLog")}</span>
            </button>
          </nav>
          <div className="resource-panel">
            <div className="resource-panel-head">
              <div>
                <h2>{t(locale, "explorerTitle")}</h2>
                <span>{t(locale, "explorerSubtitle")}</span>
              </div>
              <button
                className="resource-add"
                title={tr("新建数据库连接", "New database connection")}
                aria-label={tr("新建数据库连接", "New database connection")}
                onClick={() => { setView("connections"); setResourcePanel("connections"); startNewConnection(); }}
                disabled={busy}
              ><Plus size={17} /></button>
            </div>
            <div className="resource-switch" role="group" aria-label={tr("资源类型", "Resource type")}>
              <button className={resourcePanel === "connections" ? "active" : ""} aria-pressed={resourcePanel === "connections"} onClick={() => setResourcePanel("connections")}><Server size={13} />{t(locale, "tabConnections")}<span>{connections.length}</span></button>
              <button className={resourcePanel === "objects" ? "active" : ""} aria-pressed={resourcePanel === "objects"} onClick={() => setResourcePanel("objects")} disabled={!activeTab} title={!activeTab ? tr("打开连接后查看数据库对象", "Open a connection to view objects") : tr("查看当前连接的对象", "View objects in active connection")}><Table size={13} />{t(locale, "tabObjects")}</button>
            </div>
            <div className="resource-content">
              {resourcePanel === "objects" && !activeTab && (
                <div className="resource-empty">
                  <Database size={28} />
                  <strong>{tr("尚未打开连接", "No connection open")}</strong>
                  <span>{tr("选择一个连接以查看表、视图或键", "Select a connection to inspect tables, views, or keys")}</span>
                  <button className="btn" onClick={() => setResourcePanel("connections")}>{tr("选择连接", "Choose Connection")}</button>
                </div>
              )}


          {/* 连接快捷列表：点击直接打开/切换工作台 Tab */}
          {resourcePanel === "connections" && (
            <>
              <div className="resource-caption">
                <span className="sidebar-section-label">
                  <Server size={13} />
                  {tr("连接资源", "Connections")}
                </span>
                <button className="icon-btn" title={tr("新建分组并批量添加连接", "New group & assign connections")} aria-label={tr("新建分组", "New group")} onClick={() => openGroupDialog()} disabled={busy}><FolderInput size={15} /></button>
              </div>
              <div className="schema-filter">
                <Search size={12} />
                <input
                  aria-label={tr("搜索连接或分组", "Search connections or groups")}
                  placeholder={tr("搜索连接或分组…", "Search connections or groups…")}
                  value={connectionFilter}
                  onChange={(e) => setConnectionFilter(e.target.value)}
                />
                {connectionFilter && (
                  <button className="icon-btn" aria-label={tr("清空连接搜索", "Clear search")} onClick={() => setConnectionFilter("")}>
                    <X size={12} />
                  </button>
                )}
              </div>
              <div className="conn-mini-list">
                {connections.length === 0 && (
                  <div className="resource-empty">
                    <Database size={28} />
                    <strong>{tr("添加第一个连接", "Add your first connection")}</strong>
                    <span>{tr("连接数据库后，即可浏览表和执行查询", "Connect to a database to browse schemas and run queries")}</span>
                    <button className="btn" onClick={() => { setView("connections"); startNewConnection(); }} disabled={busy}><Plus size={13} />{tr("新建连接", "New Connection")}</button>
                  </div>
                )}
                {groupConnections().map(({ group, connections: groupConns }) => {
                  const groupName = group === "__ungrouped__" ? tr("未分组", "Ungrouped") : group;
                  const keyword = connectionFilter.trim().toLowerCase();
                  const matching = groupConns.filter((cfg) =>
                    !keyword || `${groupName} ${cfg.name} ${cfg.kind} ${cfg.host} ${cfg.database}`.toLowerCase().includes(keyword),
                  );
                  if (matching.length === 0 && (groupConns.length > 0 || (keyword && !groupName.toLowerCase().includes(keyword)))) return null;
                  const expanded = !!keyword || !collapsedGroups.has(group);
                  return (
                  <div key={group}>
                    <div className="resource-group-head">
                    <button className="conn-mini-group" aria-expanded={expanded} onClick={() => toggleGroupCollapse(group)}>
                      {expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                      {expanded ? <FolderOpen size={13} /> : <Folder size={13} />}
                      <span className="conn-mini-name" title={groupName}>{groupName}</span>
                      <span className="sidebar-count">{matching.length}</span>
                    </button>
                    {group !== "__ungrouped__" && <button className="icon-btn" aria-label={tr(`向分组「${group}」批量添加连接`, `Add connections to group "${group}"`)} title={tr("批量添加连接", "Add connections")} onClick={() => openGroupDialog(group)}><Plus size={13} /></button>}
                    </div>
                    {expanded && matching.map((cfg) => (
                      <div key={cfg.id} className="conn-mini-row">
                      <button
                        className={`conn-mini-item ${view === "query" && activeTabId === cfg.id ? "active" : ""}`}
                        title={tr(`${cfg.name || "未命名"} (${cfg.kind}) · 点击打开工作台`, `${cfg.name || "Untitled"} (${cfg.kind}) · Open in workbench`)}
                        onClick={() => { void handleOpenTab(cfg); setResourcePanel("objects"); setTableFilter(""); }}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          setGroupMenu({ x: e.clientX, y: e.clientY, connId: cfg.id });
                        }}
                      >
                        <span className={`kind-dot kind-dot-${cfg.kind}`} />
                        <span className="connection-item-text">
                          <span className="conn-mini-name">
                            {cfg.name || tr("未命名", "Untitled")}
                          </span>
                          <span className="connection-item-kind">
                            {DB_KIND_META[cfg.kind]?.label ?? cfg.kind}
                            {cfg.env ? ` · ${envBadgeLabel(cfg.env)}` : ""}
                            {cfg.readOnly ? ` · ${tr("只读", "Read-only")}` : ""}
                          </span>
                        </span>
                        {cfg.env === "prod" && <span className="env-badge env-prod">PROD</span>}
                        {openTabs.some((t) => t.id === cfg.id) && (
                          <span className="conn-mini-dot" title={tr("已打开 Tab", "Open tab")} />
                        )}
                      </button>
                      <button
                        className="icon-btn conn-mini-edit"
                        title={tr("编辑连接", "Edit connection")}
                        aria-label={tr(`编辑连接「${cfg.name || "未命名"}」`, `Edit connection "${cfg.name || "Untitled"}"`)}
                        disabled={busy}
                        onClick={() => handleEdit(cfg)}
                      >
                        <Pencil size={13} />
                      </button>
                      </div>
                    ))}
                  </div>
                );
                })}
                {connectionFilter.trim() && !allGroups().some((name) => name.toLowerCase().includes(connectionFilter.trim().toLowerCase())) && !connections.some((cfg) =>
                  `${(cfg.group ?? "").trim() || tr("未分组", "Ungrouped")} ${cfg.name} ${cfg.kind} ${cfg.host} ${cfg.database}`.toLowerCase().includes(connectionFilter.trim().toLowerCase()),
                ) && <div className="schema-empty">{tr("没有匹配的连接或分组", "No matching connections or groups")}</div>}
              </div>
            </>
          )}

          {resourcePanel === "objects" && activeTab && (
            <>
              {hasMultipleDatabases(activeKind) && (
                <div className="workspace-database-picker">
                  <div className="database-picker-label">
                    <label htmlFor="workspace-database">{tr("数据库", "Database")}</label>
                    <div style={{ display: "inline-flex", gap: 4 }}>
                      {!activeTab.cfg.readOnly && (isMysqlCompatible(activeKind) || activeKind === "postgres") && (
                        <button
                          className="icon-btn"
                          title={tr("新建数据库", "Create database")}
                          aria-label={tr("新建数据库", "Create database")}
                          disabled={busy || workspaceLoading}
                          onClick={() => setCreateDbDialog({ name: "", charset: "utf8mb4" })}
                        >
                          <FolderPlus size={12} />
                        </button>
                      )}
                      <button
                        className="icon-btn"
                        title={tr("刷新可访问数据库列表", "Refresh accessible databases")}
                        aria-label={tr("刷新可访问数据库列表", "Refresh accessible databases")}
                        disabled={busy || workspaceLoading || Object.entries(structureOperations).some(([key, operation]) => key.startsWith(`${activeTab.id}:`) && operation === "saving")}
                        onClick={() => void loadWorkspaceDatabases(activeTab.id, activeTab.catalogCfg, activeTab.cfg.database || activeTab.catalogCfg.database)}
                      ><RefreshCw size={12} /></button>
                    </div>
                  </div>
                  <select
                    id="workspace-database"
                    value={activeTab.cfg.database}
                    disabled={busy || workspaceLoading || Object.entries(structureOperations).some(([key, operation]) => key.startsWith(`${activeTab.id}:`) && operation === "saving")}
                    onChange={(event) => { if (event.target.value) void loadWorkspaceTables(activeTab.id, { ...activeTab.catalogCfg, database: event.target.value }); }}
                  >
                    <option value="" disabled>{activeTab.databaseLoading ? tr("正在读取数据库…", "Loading databases…") : tr("请选择数据库", "Select a database")}</option>
                    {activeTab.databases.map((database) => <option value={database} key={database}>{database}</option>)}
                  </select>
                  {needsDatabase && !workspaceLoading && !activeTab.objectError && (
                    <p>{activeTab.databases.length ? tr(`发现 ${activeTab.databases.length} 个数据库，选择后加载该库的表。`, `Found ${activeTab.databases.length} databases. Select one to load its objects.`) : tr("未找到可访问的数据库，请检查权限或刷新列表。", "No accessible databases found. Check permissions or refresh.")}</p>
                  )}
                </div>
              )}
              {activeTab.objectError && <div className="workspace-object-error" role="alert"><span>{activeTab.objectError}</span><button className="btn xs" disabled={busy || workspaceLoading} onClick={() => void loadTableListInTab(activeTab.id)}>{tr("重试", "Retry")}</button></div>}
              <div className="sidebar-section-head object-context">
                <button
                  className="sidebar-section-toggle"
                  onClick={() => toggleSchemaExpandedInTab(activeTab.id)}
                >
                  {activeTab.schemaExpanded ? (
                    <ChevronDown size={13} />
                  ) : (
                    <ChevronRight size={13} />
                  )}
                  <span className="conn-mini-name" title={activeTab.cfg.name || tr("未命名", "Untitled")}>{activeTab.cfg.name || tr("未命名", "Untitled")}</span>
                </button>
                <span className="sidebar-count">{activeTab.tableList.length}</span>
              </div>

              {activeTab.schemaExpanded && !needsDatabase && (
                <>
                  <div className="schema-filter">
                    <Search size={12} />
                    <input
                      value={tableFilter}
                      onChange={(e) => setTableFilter(e.target.value)}
                      aria-label={tr("搜索当前连接的表或键", "Filter tables or keys")}
                      placeholder={activeKind === "redis" ? tr("搜索键…", "Filter keys…") : activeKind === "mongodb" ? tr("搜索集合…", "Filter collections…") : tr("搜索表或视图…", "Filter tables or views…")}
                    />
                    {tableFilter && (
                      <button
                        className="icon-btn"
                        title={tr("清空过滤", "Clear filter")}
                        onClick={() => setTableFilter("")}
                      >
                        <X size={11} />
                      </button>
                    )}
                  </div>
                  <div className="schema-tree">
                    {workspaceLoading && <div className="loading-hint">{tr("正在加载当前数据库的对象…", "Loading database objects…")}</div>}
                    <div className="object-list-label">
                      {activeKind === "redis" ? tr("键", "Keys") : activeKind === "mongodb" ? tr("集合", "Collections") : tr("表与视图", "Tables & Views")}
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                        {supportsRelationalEdit(activeKind) && !activeTab.cfg.readOnly && (
                          <button
                            className="link-toggle-btn"
                            onClick={() => setCreateTableOpen(true)}
                            title={tr("新建数据表", "Create new table")}
                          >
                            + {t(locale, "createTable")}
                          </button>
                        )}
                        {activeKind === "redis" && (
                          <button
                            className="link-toggle-btn"
                            onClick={() => setRedisTreeMode((v) => !v)}
                            title={tr("切换按 : 分隔的树形 / 平铺视图", "Toggle namespace tree / flat view")}
                          >
                            {redisTreeMode ? tr("平铺", "Flat") : tr("树形", "Tree")}
                          </button>
                        )}
                        {activeTab.tableList.length}
                      </span>
                    </div>
                    {activeKind !== "redis" && activeTab.tableList.length > 0 && (
                      <div className="object-category-bar">
                        {(["all", "tables", "views"] as const).map((cat) => {
                          const count =
                            cat === "all"
                              ? activeTab.tableList.length
                              : cat === "views"
                                ? activeTab.tableList.filter((t) => t.tableType.toUpperCase().includes("VIEW")).length
                                : activeTab.tableList.filter((t) => !t.tableType.toUpperCase().includes("VIEW")).length;
                          return (
                            <button
                              key={cat}
                              className={`object-cat-pill ${objectCategory === cat ? "active" : ""}`}
                              onClick={() => setObjectCategory(cat)}
                            >
                              {cat === "all" ? tr("全部", "All") : cat === "tables" ? tr("表", "Tables") : tr("视图", "Views")} ({count})
                            </button>
                          );
                        })}
                      </div>
                    )}
                    {activeTab.tableList.filter(
                      (t) =>
                        (!tableFilter || t.name.toLowerCase().includes(tableFilter.toLowerCase())) &&
                        (activeKind === "redis" ||
                          objectCategory === "all" ||
                          (objectCategory === "views"
                            ? t.tableType.toUpperCase().includes("VIEW")
                            : !t.tableType.toUpperCase().includes("VIEW"))),
                    ).length === 0 &&
                      !busy && !workspaceLoading && !activeTab.objectError && (
                        <div className="schema-empty">
                          {tableFilter ? tr("无匹配对象", "No matching objects") : tr("暂无对象", "No objects")}
                        </div>
                      )}
                    {activeKind === "redis" && redisTreeMode ? (
                      <RedisKeyTree
                        items={activeTab.tableList.filter(
                          (t) =>
                            !tableFilter ||
                            t.name.toLowerCase().includes(tableFilter.toLowerCase()),
                        )}
                        activeKey={activeTab.activeTable}
                        onSelect={(keyName) => {
                          setView("query");
                          setActiveWorkbenchTab("rows");
                          void selectTableInTab(activeTab.id, keyName);
                        }}
                      />
                    ) : (
                      activeTab.tableList
                        .filter(
                          (t) =>
                            (!tableFilter || t.name.toLowerCase().includes(tableFilter.toLowerCase())) &&
                            (activeKind === "redis" ||
                              objectCategory === "all" ||
                              (objectCategory === "views"
                                ? t.tableType.toUpperCase().includes("VIEW")
                                : !t.tableType.toUpperCase().includes("VIEW"))),
                        )
                        .map((t) => (
                          <button
                            key={t.name}
                            className={`schema-item ${activeTab.activeTable === t.name ? "active" : ""}`}
                            onClick={() => { setView("query"); void selectTableInTab(activeTab.id, t.name); }}
                            onContextMenu={(e) => {
                              e.preventDefault();
                              e.stopPropagation();
                              setCtxMenu({ x: e.clientX, y: e.clientY, table: t.name });
                            }}
                          >
                            {tableIcon(t.tableType)}
                            <span className="schema-name" title={t.name}>
                              {t.name}
                            </span>
                          </button>
                        ))
                    )}
                  </div>
                </>
              )}
            </>
          )}


            </div>
          <div className="sidebar-actions">
            <details className="connection-tools">
              <summary><FolderInput size={15} />{tr("连接导入 / 导出", "Import / Export")}<ChevronDown size={13} /></summary>
              <div className="connection-tools-body">
            <button
              className="btn block"
              onClick={handleExportJson}
              disabled={busy}
            >
              <Download size={15} />
              {tr("导出连接（JSON）", "Export Connections (JSON)")}
            </button>
            <button
              className="btn block"
              onClick={() => navicatRef.current?.click()}
              disabled={busy}
            >
              <Upload size={15} />
              {tr("导入 Navicat（.ncx）", "Import Navicat (.ncx)")}
            </button>
            <input
              ref={navicatRef}
              type="file"
              accept=".ncx"
              style={{ display: "none" }}
              onChange={handleNavicatImport}
            />
            <button
              className="btn block"
              onClick={() => fileRef.current?.click()}
              disabled={busy}
            >
              <Upload size={15} />
              {tr("导入连接（JSON）", "Import Connections (JSON)")}
            </button>
            <input
              ref={fileRef}
              type="file"
              accept=".json,application/json"
              hidden
              onChange={(e) => {
                const file = e.target.files?.[0];
                if (file) void handleImportJson(file);
                e.target.value = "";
              }}
            />
              </div>
            </details>
          </div>

          </div>
        </aside>

        <div
          className={`split-resizer split-resizer-vertical ${resizingTarget === "sidebar" ? "dragging" : ""}`}
          role="separator"
          aria-orientation="vertical"
          aria-label={tr("拖动调整左侧边栏宽度（双击恢复默认）", "Drag to resize sidebar width (double-click to reset)")}
          title={tr("拖动调整侧栏宽度（双击恢复默认）", "Drag to resize sidebar (double-click to reset)")}
          onMouseDown={startSidebarResize}
          onDoubleClick={() => {
            setSidebarWidth(326);
            localStorage.setItem("dbc-sidebar-width", "326");
          }}
        />

        {/* 主内容区 */}
        <main className="content">

          {/* ── 连接管理视图 ── */}
          {view === "connections" && (
            <>
              {connDiag && (() => {
                const badge = diagStageBadge(connDiag.stage, locale);
                return (
                  <div className="conn-diag-card" role="alert">
                    <div className="conn-diag-head">
                      <AlertTriangle size={16} />
                      <span className={`conn-diag-badge tone-${badge.tone}`}>{badge.label}</span>
                      <strong>{connDiag.category}</strong>
                      <span className="muted" style={{ fontSize: 12 }}>· {connDiag.targetName}</span>
                      <button
                        className="icon-btn"
                        style={{ marginLeft: "auto" }}
                        onClick={() => setConnDiag(null)}
                        aria-label={tr("关闭诊断详情", "Close diagnostics")}
                      >
                        <X size={14} />
                      </button>
                    </div>
                    <p className="conn-diag-summary">{connDiag.summary}</p>
                    {connDiag.suggestions.length > 0 && (
                      <ol className="conn-diag-tips">
                        {connDiag.suggestions.map((tip, idx) => (
                          <li key={idx}>{tip}</li>
                        ))}
                      </ol>
                    )}
                    {connDiag.rawError && connDiag.rawError !== connDiag.summary && (
                      <details className="conn-diag-raw">
                        <summary>{tr("查看底层原始错误信息", "View raw driver error")}</summary>
                        <div className="conn-diag-raw-body">
                          <pre className="mono">{connDiag.rawError}</pre>
                          <button
                            className="btn xs"
                            onClick={() => {
                              void navigator.clipboard.writeText(connDiag.rawError ?? "");
                              setNotice({ kind: "info", text: tr("已复制原始错误信息", "Raw error copied") });
                            }}
                          >
                            <Copy size={12} />
                            {tr("复制", "Copy")}
                          </button>
                        </div>
                      </details>
                    )}
                  </div>
                );
              })()}
              {form ? (
                <section className="panel">
                  <div className="page-head">
                    <div>
                      <h2>{form.id ? tr("编辑连接", "Edit Connection") : tr("新建连接", "New Connection")}</h2>
                      <p className="muted">
                        {tr("密码只保存在本机加密存储中，导出 JSON 时会自动脱敏。", "Passwords are encrypted locally and automatically masked on export.")}
                      </p>
                    </div>
                    <button className="btn" onClick={() => { setForm(null); setUriInput(""); }}>
                      <X size={15} />
                      {t(locale, "cancel")}
                    </button>
                  </div>

                  {/* 一键粘贴连接字符串（URI）自动解析填充 */}
                  <div className="uri-import-bar">
                    <Link2 size={14} className="muted" />
                    <input
                      value={uriInput}
                      onChange={(e) => setUriInput(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          handleApplyUri();
                        }
                      }}
                      placeholder={tr(
                        "粘贴连接 URI 一键填充（如 postgres://user:pass@host:5432/db?sslmode=require 或 mysql://...）",
                        "Paste connection URI to auto-fill (e.g. postgres://user:pass@host:5432/db?sslmode=require)",
                      )}
                    />
                    <button
                      type="button"
                      className="btn xs"
                      disabled={!uriInput.trim()}
                      onClick={handleApplyUri}
                    >
                      {tr("解析填充", "Parse URI")}
                    </button>
                  </div>

                  <div className="form-grid">
                    <label className="field">
                      {tr("名称", "Name")}
                      <input
                        value={form.name}
                        onChange={(e) => updateForm("name", e.target.value)}
                        placeholder={tr("例如：本地开发库", "e.g. Local Dev DB")}
                      />
                    </label>
                    <label className="field">
                      {tr("分组", "Group")}
                      <input
                        value={form.group ?? ""}
                        onChange={(e) => updateForm("group", e.target.value || undefined)}
                        placeholder={tr("例如：开发环境、测试环境", "e.g. Development, Staging")}
                        list="group-options"
                      />
                      <datalist id="group-options">
                        {allGroups().map((g) => (
                          <option key={g} value={g} />
                        ))}
                      </datalist>
                    </label>
                    <label className="field">
                      {tr("类型", "Engine")}
                      <select
                        value={form.kind}
                        onChange={(e) =>
                          handleKindChange(e.target.value as DbKind)
                        }
                      >
                        {kindOptions.map((k) => (
                          <option key={k} value={k}>
                            {DB_KIND_META[k].label}
                          </option>
                        ))}
                      </select>
                    </label>

                    {!isLocalFileDb(form.kind) && (
                      <>
                        <label className="field">
                          {tr("主机", "Host")}
                          <input
                            value={form.host}
                            onChange={(e) =>
                              updateForm("host", e.target.value)
                            }
                            placeholder="127.0.0.1"
                          />
                        </label>
                        <label className="field">
                          {tr("端口", "Port")}
                          <input
                            type="number"
                            value={form.port ?? ""}
                            onChange={(e) =>
                              updateForm(
                                "port",
                                Number(e.target.value) || undefined,
                              )
                            }
                            placeholder={String(defaultPort(form.kind) ?? "")}
                          />
                        </label>
                      </>
                    )}

                    <label
                      className={`field ${isLocalFileDb(form.kind) ? "span-2" : ""}`}
                    >
                      {isLocalFileDb(form.kind)
                        ? tr("数据库文件路径", "Database File Path")
                        : form.kind === "redis"
                          ? tr("Redis DB 编号", "Redis DB Index")
                          : tr("数据库名", "Database")}
                      <div className="input-with-btn">
                        <input
                          value={form.database}
                          onChange={(e) =>
                            updateForm("database", e.target.value)
                          }
                          placeholder={
                            form.kind === "sqlite"
                              ? tr("/path/to/database.db 或 :memory:", "/path/to/database.db or :memory:")
                              : form.kind === "duckdb"
                                ? tr("/path/to/analytics.duckdb 或 :memory:", "/path/to/analytics.duckdb or :memory:")
                                : form.kind === "redis"
                                  ? "0"
                                  : form.kind === "mssql"
                                    ? tr("master 或业务库名", "master or database name")
                                    : form.kind === "clickhouse"
                                      ? "default"
                                      : tr("数据库名", "Database name")
                          }
                        />
                        {isLocalFileDb(form.kind) && (
                          <button
                            type="button"
                            className="btn xs"
                            onClick={() => void pickSqliteFile(form.kind)}
                            title={form.kind === "duckdb" ? tr("选择本地 DuckDB 数据库文件", "Choose local DuckDB file") : tr("选择本地 SQLite 数据库文件", "Choose local SQLite file")}
                          >
                            <FolderOpen size={13} />
                            {tr("选择文件", "Browse")}
                          </button>
                        )}
                      </div>
                    </label>

                    {!isLocalFileDb(form.kind) && (
                      <>
                        <label className="field">
                          {tr("用户名", "Username")}
                          <input
                            value={form.username ?? ""}
                            onChange={(e) =>
                              updateForm("username", e.target.value)
                            }
                            placeholder={defaultUsername(form.kind)}
                          />
                        </label>
                        <label className="field">
                          {tr("密码", "Password")}
                          <input
                            type="password"
                            value={form.password ?? ""}
                            onChange={(e) =>
                              updateForm("password", e.target.value)
                            }
                            placeholder={
                              form.password === "********"
                                ? tr("保持原密码不变", "Keep saved password")
                                : ""
                            }
                          />
                        </label>
                        <label className="field">
                          {tr("SSL / TLS 模式", "SSL / TLS Mode")}
                          <select
                            value={effectiveSslMode(form)}
                            onChange={(e) => {
                              const mode = e.target.value as SslMode;
                              setForm((f) =>
                                f ? { ...f, sslMode: mode, ssl: mode !== "disable" } : f,
                              );
                            }}
                          >
                            <option value="disable">{tr("关闭 (disable)", "Disabled (disable)")}</option>
                            <option value="prefer">{tr("优先加密 (prefer)", "Prefer TLS (prefer)")}</option>
                            <option value="require">{tr("强制加密 (require)", "Require TLS (require)")}</option>
                            <option value="verify-ca">{tr("校验 CA 证书 (verify-ca)", "Verify CA (verify-ca)")}</option>
                            <option value="verify-full">{tr("严格校验证书与主机名 (verify-full)", "Verify Full Hostname (verify-full)")}</option>
                          </select>
                        </label>
                        {effectiveSslMode(form) !== "disable" && (isMysqlCompatible(form.kind) || form.kind === "postgres" || form.kind === "clickhouse" || form.kind === "mongodb") && (
                          <div className="tls-certs-box span-2">
                            <div className="tls-certs-title">
                              <Shield size={13} />
                              <span>{tr("自定义 CA / 客户端 mTLS 证书（可选，PEM 格式）", "Custom CA & Client mTLS Certificates (Optional, PEM)")}</span>
                            </div>
                            <div className="form-grid">
                              <label className="field span-2">
                                {tr("CA 根证书路径", "CA Root Certificate Path")}
                                <div className="input-with-btn">
                                  <input
                                    value={form.sslCaPath ?? ""}
                                    onChange={(e) => updateForm("sslCaPath", e.target.value || undefined)}
                                    placeholder="/path/to/ca-cert.pem"
                                  />
                                  <button type="button" className="btn xs" onClick={() => void pickTlsCertFile("sslCaPath")}>
                                    <FolderOpen size={13} />
                                    {tr("浏览", "Browse")}
                                  </button>
                                </div>
                              </label>
                              <label className={form.kind === "mongodb" ? "field span-2" : "field"}>
                                {form.kind === "mongodb"
                                  ? tr("客户端证书与私钥合并 PEM（tlsCertificateKeyFile）", "Client Combined Cert+Key PEM (tlsCertificateKeyFile)")
                                  : tr("客户端证书（mTLS）", "Client Certificate (mTLS)")}
                                <div className="input-with-btn">
                                  <input
                                    value={form.sslCertPath ?? ""}
                                    onChange={(e) => updateForm("sslCertPath", e.target.value || undefined)}
                                    placeholder="/path/to/client-cert.pem"
                                  />
                                  <button type="button" className="btn xs" onClick={() => void pickTlsCertFile("sslCertPath")}>
                                    <FolderOpen size={13} />
                                    {tr("浏览", "Browse")}
                                  </button>
                                </div>
                              </label>
                              {form.kind !== "mongodb" && (
                                <label className="field">
                                  {tr("客户端私钥（mTLS）", "Client Private Key (mTLS)")}
                                  <div className="input-with-btn">
                                    <input
                                      value={form.sslKeyPath ?? ""}
                                      onChange={(e) => updateForm("sslKeyPath", e.target.value || undefined)}
                                      placeholder="/path/to/client-key.pem"
                                    />
                                    <button type="button" className="btn xs" onClick={() => void pickTlsCertFile("sslKeyPath")}>
                                      <FolderOpen size={13} />
                                      {tr("浏览", "Browse")}
                                    </button>
                                  </div>
                                </label>
                              )}
                            </div>
                          </div>
                        )}
                      </>
                    )}
                    <label className="field">
                      {tr("环境标签", "Environment")}
                      <select
                        value={form.env ?? ""}
                        onChange={(e) =>
                          updateForm(
                            "env",
                            (e.target.value || undefined) as EnvTag | undefined,
                          )
                        }
                      >
                        <option value="">{tr("无标签", "None")}</option>
                        <option value="dev">{tr("开发 (DEV)", "Development (DEV)")}</option>
                        <option value="test">{tr("测试 (TEST)", "Staging / Test (TEST)")}</option>
                        <option value="prod">{tr("生产 (PROD)", "Production (PROD)")}</option>
                      </select>
                    </label>
                    <label className="field check-field">
                      <input
                        type="checkbox"
                        checked={form.readOnly ?? false}
                        onChange={(e) =>
                          updateForm("readOnly", e.target.checked)
                        }
                      />
                      {tr("只读模式（禁止写 SQL 与改结构）", "Read-only mode (block writes & DDL)")}
                    </label>
                  </div>

                  <div className="ssh-box">
                    <label className="field check-field">
                      <input
                        type="checkbox"
                        checked={form.ssh?.enabled ?? false}
                        onChange={(e) =>
                          setForm((f) =>
                            f
                              ? {
                                  ...f,
                                  ssh: e.target.checked
                                    ? {
                                        ...blankSsh(),
                                        ...f.ssh,
                                        enabled: true,
                                      }
                                    : undefined,
                                }
                              : f,
                          )
                        }
                      />
                      {tr("使用 SSH 隧道", "Use SSH Tunnel")}
                    </label>

                    {form.ssh?.enabled && (
                      <div className="form-grid ssh-fields">
                        <label className="field">
                          {tr("SSH 主机", "SSH Host")}
                          <input
                            value={form.ssh.host}
                            onChange={(e) =>
                              updateSsh("host", e.target.value)
                            }
                            placeholder={tr("跳板机 IP", "Bastion host / IP")}
                          />
                        </label>
                        <label className="field">
                          {tr("SSH 端口", "SSH Port")}
                          <input
                            type="number"
                            value={form.ssh.port || 22}
                            onChange={(e) =>
                              updateSsh("port", Number(e.target.value) || 22)
                            }
                          />
                        </label>
                        <label className="field">
                          {tr("SSH 用户", "SSH User")}
                          <input
                            value={form.ssh.user}
                            onChange={(e) =>
                              updateSsh("user", e.target.value)
                            }
                            placeholder="ubuntu"
                          />
                        </label>
                        <label className="field">
                          {tr("认证方式", "Auth Method")}
                          <select
                            value={form.ssh.auth ?? "password"}
                            onChange={(e) =>
                              updateSsh(
                                "auth",
                                e.target.value as "password" | "key" | "agent",
                              )
                            }
                          >
                            <option value="password">{tr("密码", "Password")}</option>
                            <option value="key">{tr("私钥", "Private Key")}</option>
                            <option value="agent">{tr("SSH Agent（本机代理）", "SSH Agent (Local)")}</option>
                          </select>
                        </label>
                        {form.ssh.auth === "agent" ? (
                          <div className="field span-2">
                            <div className="ssh-agent-hint">
                              {tr(
                                "将自动通过本机 ssh-agent（macOS/Linux 使用 SSH_AUTH_SOCK，Windows 使用 OpenSSH Authentication Agent 管道）读取已加载的密钥进行免密认证（请先确认终端已运行 ssh-add -l）。",
                                "Authenticates automatically via local ssh-agent (SSH_AUTH_SOCK on macOS/Linux, OpenSSH Authentication Agent pipe on Windows). Ensure keys are loaded with `ssh-add -l`.",
                              )}
                            </div>
                          </div>
                        ) : form.ssh.auth === "key" ? (
                          <label className="field span-2">
                            {tr("私钥路径", "Private Key Path")}
                            <div className="input-with-btn">
                              <input
                                value={form.ssh.keyPath ?? ""}
                                onChange={(e) =>
                                  updateSsh("keyPath", e.target.value)
                                }
                                placeholder="/Users/you/.ssh/id_ed25519"
                              />
                              <button
                                type="button"
                                className="btn xs"
                                onClick={() => void pickSshKeyFile()}
                                title={tr("选择本地 SSH 私钥文件", "Choose local SSH private key")}
                              >
                                <FolderOpen size={13} />
                                {tr("浏览", "Browse")}
                              </button>
                            </div>
                          </label>
                        ) : (
                          <label className="field span-2">
                            {tr("SSH 密码", "SSH Password")}
                            <input
                              type="password"
                              value={form.ssh.password ?? ""}
                              onChange={(e) =>
                                updateSsh("password", e.target.value)
                              }
                              placeholder={
                                form.ssh.password === "********"
                                  ? tr("留空保持原密码", "Keep saved password")
                                  : ""
                              }
                            />
                          </label>
                        )}
                        <div className="span-2" style={{ display: "flex", justifyContent: "flex-end" }}>
                          <button
                            className="btn"
                            onClick={() => void handleSshTest(form)}
                            disabled={busy}
                            style={{ fontSize: "0.82rem", padding: "4px 12px" }}
                          >
                            <Server size={14} />
                            {tr("测试 SSH", "Test SSH")}
                          </button>
                        </div>
                      </div>
                    )}
                  </div>

                  <div className="row form-actions">
                    <button
                      className="btn primary"
                      onClick={handleSave}
                      disabled={busy}
                    >
                      <Save size={15} />
                      {tr("保存连接", "Save Connection")}
                    </button>
                    <button
                      className="btn"
                      onClick={() => void handleTest(form)}
                      disabled={busy}
                    >
                      <PlugZap size={15} />
                      {t(locale, "testConn")}
                    </button>
                  </div>
                </section>
              ) : (
                <section className="panel">
                  <div className="page-head">
                    <div>
                      <h2>{tr("已保存连接", "Saved Connections")}</h2>
                      <p className="muted">
                        {tr(`共 ${connections.length} 条，密码已加密存储在本机。`, `${connections.length} saved · Passwords are encrypted locally.`)}
                      </p>
                    </div>
                    <div className="row">
                      <button className="btn" onClick={() => openGroupDialog()} disabled={busy}><FolderInput size={15} />{tr("新建分组", "New Group")}</button>
                    <button
                      className="btn"
                      onClick={() => void loadConnections()}
                      disabled={busy}
                    >
                      <RefreshCw size={15} />
                      {t(locale, "refresh")}
                    </button>
                    </div>
                  </div>

                  {connections.length === 0 && savedGroups.length === 0 ? (
                    <div className="empty">
                      <Database size={28} />
                      <p>{tr("还没有保存的连接，点击左上角「新建连接」开始。", 'No saved connections yet. Click "+" in the sidebar to add one.')}</p>
                    </div>
                  ) : (
                    <div className="conn-grouped-list">
                      {groupConnections().map(({ group, connections: groupConns }) => {
                        const isCollapsed = collapsedGroups.has(group);
                        const isUngrouped = group === "__ungrouped__";
                        return (
                          <div className="conn-group" key={group}>
                            {/* 分组标题 */}
                            <div className="conn-group-head">
                              <button
                                className="conn-group-toggle"
                                onClick={() => toggleGroupCollapse(group)}
                              >
                                {isCollapsed ? <ChevronRight size={14} /> : <ChevronDown size={14} />}
                                {isCollapsed ? <Folder size={14} /> : <FolderOpen size={14} />}
                                <span className="conn-group-name">
                                  {isUngrouped ? tr("未分组", "Ungrouped") : group}
                                </span>
                                <span className="conn-group-count">{groupConns.length}</span>
                              </button>
                              {!isUngrouped && (
                                <div className="conn-group-actions">
                                  <button className="btn xs" onClick={() => openGroupDialog(group)}><Plus size={13} />{tr("添加连接", "Add Connections")}</button>
                                  <button
                                    className="icon-btn"
                                    title={tr("重命名分组", "Rename group")}
                                    onClick={() => {
                                      setRenamingGroup(group);
                                      setRenameGroupValue(group);
                                    }}
                                  >
                                    <Pencil size={13} />
                                  </button>
                                  <button
                                    className="icon-btn danger"
                                    title={tr("删除分组（连接保留）", "Delete group (connections kept)")}
                                    onClick={() => handleDeleteGroup(group)}
                                  >
                                    <Trash2 size={13} />
                                  </button>
                                </div>
                              )}
                            </div>
                            {/* 重命名输入框 */}
                            {renamingGroup === group && (
                              <div className="conn-group-rename">
                                <input
                                  autoFocus
                                  value={renameGroupValue}
                                  onChange={(e) => setRenameGroupValue(e.target.value)}
                                  onKeyDown={(e) => {
                                    if (e.key === "Enter") handleRenameGroup(group);
                                    if (e.key === "Escape") { setRenamingGroup(null); setRenameGroupValue(""); }
                                  }}
                                  placeholder={tr("输入新分组名", "New group name")}
                                />
                                <button className="btn primary" style={{ fontSize: 11, padding: "2px 8px" }} onClick={() => handleRenameGroup(group)}>{tr("确定", "OK")}</button>
                                <button className="btn" style={{ fontSize: 11, padding: "2px 8px" }} onClick={() => { setRenamingGroup(null); setRenameGroupValue(""); }}>{t(locale, "cancel")}</button>
                              </div>
                            )}
                            {/* 分组内的连接列表 */}
                            {!isCollapsed && (
                              <div className="conn-list">
                                {groupConns.map((cfg) => (
                                  <div
                                    className="conn-row"
                                    key={cfg.id}
                                    onContextMenu={(e) => {
                                      e.preventDefault();
                                      e.stopPropagation();
                                      setGroupMenu({ x: e.clientX, y: e.clientY, connId: cfg.id });
                                    }}
                                  >
                                    <div className="conn-main">
                                      <span className={`kind-badge kind-${cfg.kind}`}>
                                        {cfg.kind}
                                      </span>
                                      <div className="conn-text">
                                        <div className="conn-name">
                                          {cfg.name || tr("未命名", "Untitled")}
                                        </div>
                                        <div className="conn-detail">
                                          {isLocalFileDb(cfg.kind)
                                            ? cfg.database
                                            : `${cfg.host}:${cfg.port ?? ""}${
                                                cfg.database
                                                  ? ` / ${cfg.database}`
                                                  : ""
                                              }`}
                                          {cfg.ssh?.enabled ? " · SSH" : ""}
                                        </div>
                                      </div>
                                    </div>
                                    <div className="conn-actions">
                                      <button
                                        className="icon-btn"
                                        title={t(locale, "testConn")}
                                        onClick={() => void handleTest(cfg)}
                                        disabled={busy}
                                      >
                                        <PlugZap size={15} />
                                      </button>
                                      {supportsRelationalEdit(cfg.kind) && (cfg.kind === "sqlite" || cfg.database?.trim()) && (
                                        <button
                                          className="icon-btn"
                                          title={t(locale, "exportFullDbSql")}
                                          onClick={() => setSqlExportTarget({ table: null, cfg })}
                                          disabled={busy}
                                        >
                                          <Download size={15} />
                                        </button>
                                      )}
                                      <button
                                        className="icon-btn"
                                        title={t(locale, "moveGroup")}
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          const r = e.currentTarget.getBoundingClientRect();
                                          setGroupMenu({ x: r.left, y: r.bottom + 4, connId: cfg.id });
                                        }}
                                        disabled={busy}
                                      >
                                        <FolderInput size={15} />
                                      </button>
                                      <button
                                        className="icon-btn"
                                        title={t(locale, "duplicateConn")}
                                        onClick={() => void handleDuplicateConnection(cfg)}
                                        disabled={busy}
                                      >
                                        <Copy size={15} />
                                      </button>
                                      <button
                                        className="icon-btn"
                                        title={t(locale, "edit")}
                                        onClick={() => handleEdit(cfg)}
                                      >
                                        <Pencil size={15} />
                                      </button>
                                      <button
                                        className="icon-btn"
                                        title={t(locale, "openWorkbench")}
                                        onClick={() => void handleOpenTab(cfg)}
                                        disabled={busy}
                                      >
                                        <Play size={15} />
                                      </button>
                                      <button
                                        className="icon-btn danger"
                                        title={t(locale, "delete")}
                                        onClick={() => void handleDelete(cfg)}
                                        disabled={busy}
                                      >
                                        <Trash2 size={15} />
                                      </button>
                                    </div>
                                  </div>
                                ))}
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </section>
              )}
            </>
          )}

          {/* ── SQL 工作台视图（Tab 系统）─── */}
          {view === "query" && openTabs.length > 0 && (
            <div className="workspace">
              {/* 数据库 Tab 栏 */}
              <div className="db-tabs-bar">
                {openTabs.map((tab) => (
                  <div
                    key={tab.id}
                    className={`db-tab ${tab.id === activeTabId ? "active" : ""}`}
                    onClick={() => setActiveTabId(tab.id)}
                    onAuxClick={(e) => {
                      if (e.button === 1) {
                        e.preventDefault();
                        void handleCloseTab(tab.id);
                      }
                    }}
                    title={tr(`${tab.cfg.name || tab.cfg.kind} · 中键关闭`, `${tab.cfg.name || tab.cfg.kind} · Middle-click to close`)}
                  >
                    <span className={`kind-dot kind-dot-${tab.cfg.kind}`} />
                    {tab.cfg.env && (
                      <span className={`env-badge env-${tab.cfg.env}`}>
                        {envBadgeLabel(tab.cfg.env)}
                      </span>
                    )}
                    <span className="db-tab-name">
                      {tab.cfg.name || tab.cfg.kind}
                    </span>
                    {tab.cfg.readOnly && <span className="readonly-badge">{tr("只读", "Read-only")}</span>}
                    <button
                      className="db-tab-close"
                      title={tr("关闭", "Close")}
                      onClick={(e) => {
                        e.stopPropagation();
                        void handleCloseTab(tab.id);
                      }}
                    >
                      <XCircle size={13} />
                    </button>
                  </div>
                ))}
                <button
                  className="db-tab-add"
                  title={tr("打开连接（新建 Tab）", "Open connection (new tab)")}
                  onClick={() => setView("connections")}
                >
                  <Plus size={14} />
                </button>
              </div>

              {/* 工作台顶栏 */}
              {activeTab && (activeTab.cfg.env === "prod" || activeTab.cfg.readOnly) && (
                <div className={`workspace-safety-banner ${activeTab.cfg.env === "prod" ? "prod" : "readonly"}`}>
                  <AlertTriangle size={14} />
                  <span>
                    {activeTab.cfg.env === "prod" ? tr("生产环境 (PROD)：写操作与高危 SQL 将触发二次确认。", "Production (PROD): writes and high-risk SQL require confirmation.") : ""}
                    {activeTab.cfg.readOnly ? tr(" 当前连接处于只读模式，后端已禁止写 SQL 与表结构修改。", " Read-only mode enabled: backend blocks write queries and schema edits.") : ""}
                  </span>
                </div>
              )}
              <div className="workspace-topbar">
                <div className="workspace-topbar-left">
                  {tableKindBadge(activeKind)}
                  {activeTab?.cfg.env && (
                    <span className={`env-badge env-${activeTab.cfg.env}`}>
                      {envBadgeLabel(activeTab.cfg.env)}
                    </span>
                  )}
                  {activeTab?.cfg.readOnly && <span className="readonly-badge">{tr("只读", "Read-only")}</span>}
                  <span className="workspace-title">
                    {activeTab?.cfg.name || tr("未命名", "Untitled")}
                  </span>
                  {hasMultipleDatabases(activeKind) && <span className="workspace-database"><Database size={13} />{activeTab?.cfg.database || tr("请选择数据库", "Select database")}</span>}
                  {activeTab?.activeTable && (
                    <>
                      <ChevronRight size={14} className="muted" />
                      <span className="workspace-table-name">
                        <Table size={14} />
                        {activeTab.activeTable}
                      </span>
                    </>
                  )}
                </div>
                <div className="workspace-topbar-right">
                  {activeTab && (
                    <button
                      className="btn"
                      onClick={() => void loadTableListInTab(activeTab.id)}
                      disabled={busy || workspaceLoading}
                      title={tr("刷新表列表（F5）", "Refresh objects (F5)")}
                    >
                      <RefreshCw size={14} />
                      {t(locale, "refresh")}
                    </button>
                  )}
                  {activeKind !== "redis" && (
                    <>
                      <span className="topbar-sep" />
                      {!activeTab?.cfg.readOnly && supportsRelationalEdit(activeKind) && (
                        <button
                          className="btn"
                          onClick={() => setCreateTableOpen(true)}
                          disabled={busy || workspaceLoading || needsDatabase}
                          title={tr("可视化新建数据表", "Visual table creation wizard")}
                        >
                          <FilePlus2 size={14} />
                          {t(locale, "createTable")}
                        </button>
                      )}
                      {activeKind !== "mongodb" && (
                        <button
                          className="btn"
                          onClick={() => setErDiagramOpen(true)}
                          disabled={busy || workspaceLoading || needsDatabase}
                          title={tr("查看当前数据库的 ER 关系图", "View ER diagram for this database")}
                        >
                          <GitBranch size={14} />
                          {t(locale, "erDiagram")}
                        </button>
                      )}
                      {(isMysqlCompatible(activeKind) || activeKind === "postgres") && (
                        <button
                          className="btn"
                          onClick={() => setProcessListOpen(true)}
                          disabled={busy || workspaceLoading}
                          title={tr("查看实时服务器会话 / 慢查询并支持一键 Kill", "Monitor active server sessions & cancel/kill slow queries")}
                        >
                          <Activity size={14} />
                          {tr("活动会话", "Activity")}
                        </button>
                      )}
                      {supportsRelationalEdit(activeKind) && (
                        <>
                          <span className="topbar-sep" />
                          {!activeTab?.cfg.readOnly && (
                            <button
                              className="btn"
                              onClick={() => activeTab && void importSqlFileInTab(activeTab.id)}
                              disabled={busy || workspaceLoading || needsDatabase}
                              title={tr("选择并执行本地 .sql 脚本文件", "Select and run a local .sql script")}
                            >
                              <Upload size={14} />
                              {t(locale, "importSql")}
                            </button>
                          )}
                          <button
                            className="btn"
                            onClick={() => setSqlExportTarget({ table: null })}
                            disabled={busy || workspaceLoading || needsDatabase}
                            title={t(locale, "exportSqlFullTitle")}
                          >
                            <Download size={14} />
                            {t(locale, "exportFullDbSql")}
                          </button>
                        </>
                      )}
                    </>
                  )}
                </div>
              </div>

              <div className="workspace-body" ref={workspaceBodyRef}>
                <div className="workspace-editor" style={{ height: editorHeight }}>
                  <div className="sql-panel">
                    {/* Navicat 风格多查询子标签栏 */}
                    {activeTab && (
                      <div className="query-subtabs-bar">
                        <div className="query-subtabs-list">
                          {activeTab.queries.map((q) => (
                            <div
                              key={q.id}
                              className={`query-subtab ${q.id === activeTab.activeQueryTabId ? "active" : ""}`}
                              onClick={() => switchQuerySubTab(activeTab.id, q.id)}
                              title={q.title}
                            >
                              {q.savedId ? <BookMarked size={11} /> : <SquareTerminal size={11} />}
                              <span>{q.title}</span>
                              {activeTab.queries.length > 1 && (
                                <button
                                  className="query-subtab-close"
                                  title={tr("关闭查询标签", "Close query tab")}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    closeQuerySubTab(activeTab.id, q.id);
                                  }}
                                >
                                  <X size={11} />
                                </button>
                              )}
                            </div>
                          ))}
                          <button
                            className="query-subtab-add"
                            title={tr("新建 SQL 查询标签", "New SQL query tab")}
                            onClick={() => addQuerySubTab(activeTab.id)}
                          >
                            <Plus size={12} />
                          </button>
                        </div>
                        <div className="query-subtabs-right">
                          <button
                            className={`btn xs ${savedQueriesOpen ? "primary" : ""}`}
                            onClick={() => setSavedQueriesOpen((v) => !v)}
                            title={tr("打开或管理已保存的常用查询", "Open or manage saved queries")}
                          >
                            <BookMarked size={12} />
                            {t(locale, "savedQueries")} ({savedQueries.filter((sq) => !sq.connId || sq.connId === activeTab.id).length})
                          </button>
                        </div>
                      </div>
                    )}

                    {/* 已保存查询快速面板 */}
                    {savedQueriesOpen && activeTab && (
                      <div className="saved-queries-drawer">
                        {savedQueries.filter((sq) => !sq.connId || sq.connId === activeTab.id).length === 0 ? (
                          <div className="muted" style={{ fontSize: 12, padding: "6px 8px" }}>
                            {tr("暂无已保存的查询。编写 SQL 后点击右侧「保存查询」即可收藏复用。", 'No saved queries yet. Click "Save Query" to bookmark reusable SQL.')}
                          </div>
                        ) : (
                          savedQueries
                            .filter((sq) => !sq.connId || sq.connId === activeTab.id)
                            .map((sq) => (
                              <div key={sq.id} className="saved-query-chip">
                                <button
                                  className="saved-query-open"
                                  title={sq.sql}
                                  onClick={() => {
                                    addQuerySubTab(activeTab.id, sq.name, sq.sql, sq.id);
                                    setSavedQueriesOpen(false);
                                  }}
                                >
                                  <Bookmark size={12} />
                                  <span>{sq.name}</span>
                                  {!sq.connId && <span className="badge-muted">{tr("全局", "Global")}</span>}
                                </button>
                                <button
                                  className="icon-btn danger"
                                  title={tr("删除已保存查询", "Delete saved query")}
                                  onClick={() => void handleDeleteSavedQuery(sq)}
                                >
                                  <Trash2 size={11} />
                                </button>
                              </div>
                            ))
                        )}
                      </div>
                    )}

                    <div className="sql-panel-head">
                      <span className="sql-panel-title"><SquareTerminal size={14} />{activeKind === "redis" || activeKind === "mongodb" ? t(locale, "cmdQuery") : t(locale, "sqlQuery")}</span>
                      <span className="sql-shortcut">{tr("⌘ / Ctrl + Enter 执行", "⌘ / Ctrl + Enter to run")}{selectedSql ? tr("（已选中部分）", " (selection)") : ""}</span>
                      {activeKind !== "redis" && activeKind !== "mongodb" && (
                        <>
                          <button
                            className="btn xs"
                            disabled={!(activeTab?.sql?.trim())}
                            onClick={() => {
                              if (!activeTab) return;
                              updateSqlInTab(activeTab.id, formatSql(activeTab.sql));
                            }}
                            title={tr("美化并规范 SQL 排版", "Format SQL (Ctrl+Shift+F)")}
                          >
                            <Sparkles size={12} />
                            {t(locale, "formatSql")}
                          </button>
                          <button
                            className="btn xs"
                            disabled={busy || workspaceLoading || needsDatabase || !(selectedSql || activeTab?.sql?.trim())}
                            onClick={() => {
                              if (!activeTab) return;
                              const target = (selectedSql || activeTab.sql).trim();
                              if (!target) return;
                              void runSqlInTab(activeTab.id, buildExplainSql(activeKind, target));
                            }}
                            title={tr("查看当前 SQL 的 EXPLAIN 执行计划", "Inspect EXPLAIN plan for this SQL")}
                          >
                            <Zap size={12} />
                            {t(locale, "explainPlan")}
                          </button>
                        </>
                      )}
                      <button
                        className="btn xs"
                        disabled={!(activeTab?.sql?.trim())}
                        onClick={() => {
                          if (!activeTab) return;
                          const curQ = activeTab.queries.find((q) => q.id === activeTab.activeQueryTabId);
                          const existing = curQ?.savedId
                            ? savedQueries.find((s) => s.id === curQ.savedId)
                            : undefined;
                          setSaveQueryDialog({
                            id: existing?.id ?? "",
                            name: existing?.name ?? (curQ?.title || tr("新查询", "New Query")),
                            sql: activeTab.sql,
                            global: existing ? !existing.connId : false,
                          });
                        }}
                        title={tr("保存当前查询以便随时复用", "Save current query for reuse")}
                      >
                        <Bookmark size={12} />
                        {t(locale, "saveQuery")}
                      </button>
                      {activeQueryId && (
                        <button
                          className="btn danger"
                          onClick={() => void cancelActiveQuery()}
                          title={tr("取消当前正在执行的查询", "Cancel running query")}
                        >
                          <X size={13} />
                          {t(locale, "cancel")}
                        </button>
                      )}
                      {selectedSql && !busy && (
                        <button
                          className="btn"
                          onClick={() => void runSqlInTab(activeTab!.id, selectedSql)}
                          disabled={workspaceLoading || needsDatabase}
                          title={tr("仅执行编辑器中选中的 SQL 片段", "Run selected SQL snippet only")}
                        >
                          <Play size={13} />
                          {t(locale, "runSelected")}
                        </button>
                      )}
                      {activeKind !== "redis" && (
                        <label className="sql-rowcap-select" title={tr("单次查询最大返回行数保护，避免大结果集卡顿", "Max rows returned per query to protect memory")}>
                          <span>{tr("上限", "Cap")}</span>
                          <select
                            value={queryMaxRows}
                            onChange={(e) => {
                              const next = Number(e.target.value) || 5000;
                              setQueryMaxRows(next);
                              try {
                                localStorage.setItem("lazydba-query-max-rows", String(next));
                              } catch {
                                // ignore
                              }
                            }}
                          >
                            <option value={500}>500</option>
                            <option value={2000}>2,000</option>
                            <option value={5000}>5,000</option>
                            <option value={20000}>20,000</option>
                            <option value={50000}>50,000</option>
                          </select>
                        </label>
                      )}
                      <button
                        className="btn primary"
                        onClick={() => void runSqlInTab(activeTab!.id)}
                        disabled={busy || workspaceLoading || needsDatabase || !(activeTab?.sql?.trim())}
                      >
                        <Play size={13} />
                        {busy ? t(locale, "running") : t(locale, "run")}
                      </button>
                    </div>
                    <SqlEditor
                      value={activeTab?.sql ?? ""}
                      onChange={(v) => updateSqlInTab(activeTab!.id, v)}
                      onSubmit={(sel) => void runSqlInTab(activeTab!.id, sel)}
                      onFormat={
                        activeKind !== "redis"
                          ? () => activeTab && updateSqlInTab(activeTab.id, formatSql(activeTab.sql))
                          : undefined
                      }
                      onSelectionChange={setSelectedSql}
                      placeholder={
                        activeKind !== "redis"
                          ? t(locale, "sqlPlaceholder")
                          : t(locale, "redisPlaceholder")
                      }
                      kind={activeKind}
                      tables={activeKind === "redis" ? [] : (activeTab?.tableList ?? []).map((t) => t.name)}
                      columns={activeTab?.tableDetail?.columns.map((c) => c.name) ?? []}
                      tableSchemas={
                        activeTab
                          ? {
                              ...(schemaColumnsCache[`${activeTab.id}::${activeTab.cfg.database}`] ?? {}),
                              ...(activeTab.activeTable && activeTab.tableDetail
                                ? {
                                    [activeTab.activeTable]: activeTab.tableDetail.columns.map((c) => c.name),
                                    [tableBaseName(activeTab.activeTable)]: activeTab.tableDetail.columns.map((c) => c.name),
                                  }
                                : {}),
                            }
                          : {}
                      }
                      locale={locale}
                    />

                  </div>
                </div>

                <div
                  className={`split-resizer split-resizer-horizontal ${resizingTarget === "editor" ? "dragging" : ""}`}
                  role="separator"
                  aria-orientation="horizontal"
                  aria-label={tr("拖动调整 SQL 编辑区高度（双击恢复默认）", "Drag to resize SQL editor height (double-click to reset)")}
                  title={tr("拖动调整编辑区高度（双击恢复默认）", "Drag to resize editor height (double-click to reset)")}
                  onMouseDown={startEditorResize}
                  onDoubleClick={() => {
                    setEditorHeight(260);
                    localStorage.setItem("dbc-editor-height", "260");
                  }}
                />

                <div className="workspace-results">
                  {/* 标签切换：列 / 行 */}
                  <div className="workspace-tabs">
                    <button
                      className={`workspace-tab ${activeWorkbenchTab === "columns" ? "active" : ""}`}
                      onClick={() => setActiveWorkbenchTab("columns")}
                      disabled={!activeTab?.activeTable}
                    >
                      <Columns size={13} />
                      {t(locale, "tabStructure")}
                    </button>
                    <button
                      className={`workspace-tab ${activeWorkbenchTab === "rows" ? "active" : ""}`}
                      onClick={() => setActiveWorkbenchTab("rows")}
                      disabled={!activeTab?.activeTable}
                    >
                      <Table size={13} />
                      {t(locale, "tabData")}
                      {activeTab?.tableRows && (
                        <span className="tab-badge">{activeTab.tableRows.fetchedRows}</span>
                      )}
                    </button>
                    <button
                      className={`workspace-tab ${activeWorkbenchTab === "sql" ? "active" : ""}`}
                      onClick={() => setActiveWorkbenchTab("sql")}
                    >
                      <SquareTerminal size={13} />
                      {t(locale, "tabQueryResult")}
                      {activeTab?.sqlResult && <span className="tab-badge">{activeTab.sqlResult.rowCount}</span>}
                    </button>
                  </div>
                    {/* SQL 执行结果 */}
                    {activeWorkbenchTab === "sql" && activeTab?.sqlResult && (
                      <QueryResultGrid
                        result={activeTab.sqlResult}
                        kind={activeKind}
                        defaultTableName={activeTab.activeTable ? tableBaseName(activeTab.activeTable) : undefined}
                        onNotice={(kind, text) => setNotice({ kind, text })}
                      />
                    )}
                  {activeWorkbenchTab === "sql" && !activeTab?.sqlResult && (
                    <div className="empty-hint">
                      <SquareTerminal size={24} />
                      <p>{tr("在上方输入并执行查询，结果将在此处显示", "Run a query above to view results here")}</p>
                    </div>
                  )}

                  {/* 列信息面板（含字段 / 索引 / 外键 / DDL 子标签） */}
                  {activeWorkbenchTab === "columns" && (
                    <div className="panel-body">
                      {!activeTab?.activeTable ? (
                        <div className="empty-hint">
                          <Search size={24} />
                          <p>{needsDatabase ? tr("请先从左侧选择数据库，再查看表结构", "Select a database on the left to inspect table schemas") : workspaceLoading ? tr("正在加载数据库对象…", "Loading database objects…") : tr("从左侧选择一个表/键查看结构", "Select a table or key on the left to view structure")}</p>
                        </div>
                      ) : activeTab?.tableDetail ? (
                        <TableStructureEditor
                          key={`${activeTab.id}:${activeTab.cfg.database}:${activeTab.activeTable}`}
                          cfg={activeTab.cfg}
                          detail={activeTab.tableDetail}
                          initialSubTab={structureSubTab}
                          draft={structureDrafts[`${activeTab.id}:${activeTab.cfg.database}:${activeTab.activeTable}`]}
                          operation={structureOperations[`${activeTab.id}:${activeTab.cfg.database}:${activeTab.activeTable}`]}
                          onOperation={(operation) => setStructureOperations((previous) => {
                            const operations = { ...previous };
                            const key = `${activeTab.id}:${activeTab.cfg.database}:${activeTab.activeTable}`;
                            if (operation) operations[key] = operation;
                            else delete operations[key];
                            return operations;
                          })}
                          onDraft={(columns) => setStructureDrafts((previous) => {
                            const drafts = { ...previous };
                            const key = `${activeTab.id}:${activeTab.cfg.database}:${activeTab.activeTable}`;
                            if (columns) drafts[key] = columns;
                            else delete drafts[key];
                            return drafts;
                          })}
                          onLoadSql={(ddlSql) => {
                            addQuerySubTab(activeTab.id, `DDL: ${tableBaseName(activeTab.activeTable!)}`, ddlSql);
                            setNotice({ kind: "info", text: tr("已将 DDL 载入新查询标签", "Loaded DDL into a new query tab") });
                          }}
                          onReload={async () => {
                            const detail = await backend.dbTableInfo(activeTab.cfg, activeTab.activeTable!);
                            const pageSize = activeTab.pageSize || DEFAULT_PAGE_SIZE;
                            setOpenTabs((previous) => previous.map((tab) => tab.id === activeTab.id && tab.cfg.database === activeTab.cfg.database && tab.activeTable === activeTab.activeTable ? { ...tab, tableDetail: detail, tableRows: null, currentPage: 1 } : tab));
                            try {
                              const rows = await backend.dbTableRows(activeTab.cfg, activeTab.activeTable!, pageSize, 0);
                              setOpenTabs((previous) => previous.map((tab) => tab.id === activeTab.id && tab.cfg.database === activeTab.cfg.database && tab.activeTable === activeTab.activeTable ? { ...tab, tableRows: rows } : tab));
                            } catch (issue) {
                              setNotice({ kind: "error", text: tr(`结构已刷新，但数据预览加载失败：${cleanErr(issue)}`, `Schema refreshed, but data preview failed: ${cleanErr(issue)}`) });
                            }
                          }}
                          onLog={(sql, success, error) => logSql(activeTab.cfg, sql, success, undefined, undefined, error)}
                        />
                      ) : busy ? (
                        <div className="loading-hint">{tr("加载中…", "Loading…")}</div>
                      ) : null}
                    </div>
                  )}

                  {/* 行数据面板 */}
                  {activeWorkbenchTab === "rows" && (
                    <div className="panel-body">
                      {!activeTab?.activeTable ? (
                        <div className="empty-hint">
                          <Search size={24} />
                          <p>{needsDatabase ? tr("请先从左侧选择数据库，再查看数据", "Select a database on the left to view rows") : tr("从左侧选择一个表/键查看数据", "Select a table or key on the left to browse data")}</p>
                        </div>
                      ) : activeKind === "redis" ? (
                        <RedisKeyInspector
                          key={JSON.stringify([activeTab.id, activeTab.cfg.database, activeTab.activeTable])}
                          cfg={activeTab.cfg}
                          keyName={activeTab.activeTable}
                          onDeleted={async () => {
                            setOpenTabs((prev) =>
                              prev.map((t) =>
                                t.id === activeTab.id
                                  ? { ...t, activeTable: null, tableDetail: null, tableRows: null }
                                  : t,
                              ),
                            );
                            await loadTableListInTab(activeTab.id);
                          }}
                          onLog={(sql, success, error) => logSql(activeTab.cfg, sql, success, undefined, undefined, error)}
                        />
                      ) : activeTab?.tableRows ? (
                        <TableDataEditor
                          cfg={activeTab.cfg}
                          tableName={activeTab.activeTable}
                          detail={activeTab.tableDetail}
                          tableRows={activeTab.tableRows}
                          currentPage={activeTab.currentPage}
                          pageSize={activeTab.pageSize || DEFAULT_PAGE_SIZE}
                          onPageSizeChange={(nextSize) =>
                            loadPageInTab(activeTab.id, activeTab.activeTable!, 1, undefined, undefined, undefined, nextSize)
                          }
                          busy={busy}
                          whereClause={activeTab.whereClause ?? ""}
                          orderBy={activeTab.orderBy ?? ""}
                          orderDir={activeTab.orderDir ?? "ASC"}
                          onApplyQuery={(w, ob, od) =>
                            loadPageInTab(activeTab.id, activeTab.activeTable!, 1, w, ob, od)
                          }
                          onPageChange={(page) =>
                            loadPageInTab(activeTab.id, activeTab.activeTable!, page)
                          }
                          onReload={() =>
                            loadPageInTab(activeTab.id, activeTab.activeTable!, activeTab.currentPage)
                          }
                          onExportCsv={() => exportCsvInTab(activeTab.id, activeTab.activeTable!)}
                          onExportSql={() => setSqlExportTarget({ table: activeTab.activeTable! })}
                          onImportCsv={() => importCsvInTab(activeTab.id, activeTab.activeTable!)}
                          onLog={(sql, success, error, rowCount) =>
                            logSql(activeTab.cfg, sql, success, undefined, rowCount, error)
                          }
                          onNotice={(kind, text) => setNotice({ kind, text })}
                        />
                      ) : busy ? (
                        <div className="loading-hint">{tr("加载中…", "Loading…")}</div>
                      ) : null}
                    </div>
                  )}
                </div>


              </div>
            </div>
          )}

          {/* ─── 分库本地审计日志视图 ─── */}
          {view === "sqllog" && (
            <SqlLogView
              entries={sqlLogEntries}
              buckets={auditBuckets}
              selectedBucketKey={selectedAuditBucket}
              onSelectBucket={setSelectedAuditBucket}
              actionFilter={auditActionFilter}
              onActionFilterChange={setAuditActionFilter}
              filter={sqlLogFilter}
              onFilterChange={setSqlLogFilter}
              locale={locale}
              onExport={async (format) => {
                try {
                  const bucket = auditBuckets.find(
                    (b) => auditBucketKey(b.connId, b.database) === selectedAuditBucket,
                  );
                  const { save } = await import("@tauri-apps/plugin-dialog");
                  const base = bucket
                    ? `audit-${bucket.connName || bucket.connId}-${bucket.database || "default"}`
                    : "audit-all";
                  const destPath = await save({
                    defaultPath: `${base.replace(/[^\w.-]+/g, "_")}.${format}`,
                    filters: [{ name: format.toUpperCase(), extensions: [format] }],
                  });
                  if (!destPath) return;
                  const count = await backend.auditLogExport({
                    connId: bucket?.connId,
                    database: bucket ? bucket.database : undefined,
                    action: auditActionFilter === "all" ? undefined : auditActionFilter,
                    format,
                    destPath,
                  });
                  setNotice({ kind: "info", text: tr(`已导出 ${count} 条审计日志 → ${destPath}`, `Exported ${count} audit records → ${destPath}`) });
                } catch (e) {
                  setNotice({ kind: "error", text: tr(`导出审计日志失败: ${cleanErr(e)}`, `Failed to export audit logs: ${cleanErr(e)}`) });
                }
              }}
              onClear={async (scope) => {
                const bucket =
                  scope === "selected"
                    ? auditBuckets.find(
                        (b) => auditBucketKey(b.connId, b.database) === selectedAuditBucket,
                      )
                    : undefined;
                const prompt = bucket
                  ? tr(
                      `确认清空「${bucket.connName} / ${bucket.database || "默认库"}」的审计日志及其本地 JSONL 文件？`,
                      `Clear audit logs and local JSONL file for "${bucket.connName} / ${bucket.database || "default"}"?`,
                    )
                  : tr(
                      "确认清空全部数据库的审计日志及其本地 JSONL 文件？",
                      "Clear all database audit logs and local JSONL files?",
                    );
                if (!window.confirm(prompt)) return;
                try {
                  if (bucket) {
                    await backend.sqlHistoryClear({
                      connId: bucket.connId,
                      database: bucket.database,
                    });
                    setSelectedAuditBucket("all");
                  } else {
                    await backend.sqlHistoryClear();
                    setSelectedAuditBucket("all");
                    setSqlLogFilter("");
                  }
                  await refreshAuditLogs();
                } catch (e) {
                  setNotice({ kind: "error", text: tr(`清理审计日志失败: ${cleanErr(e)}`, `Failed to clear audit logs: ${cleanErr(e)}`) });
                }
              }}
              onLoadToEditor={
                activeTab
                  ? (sql) => {
                      updateSqlInTab(activeTab.id, sql);
                      setView("query");
                    }
                  : undefined
              }
            />
          )}

          {/* ── 数据同步视图 ── */}
          {view === "sync" && (
            <>
              {syncForm ? (
                <section className="panel sync-panel">
                  <div className="page-head">
                    <div>
                      <h2>{syncForm.id ? tr("编辑同步配置", "Edit Sync Config") : tr("新建同步配置", "New Sync Config")}</h2>
                      <p className="muted">
                        {tr("选择源连接和目标连接，勾选需要同步的表；目标表不存在时会自动创建。", "Select source and target connections, then choose tables to sync. Missing target tables will be created automatically.")}
                      </p>
                    </div>
                    <button
                      className="btn"
                      onClick={() => setSyncForm(null)}
                      disabled={busy}
                    >
                      <X size={15} />
                      {t(locale, "cancel")}
                    </button>
                  </div>

                  <div className="form-grid">
                    <label className="field span-2">
                      {tr("配置名称", "Config Name")}
                      <input
                        value={syncForm.name}
                        onChange={(e) => updateSyncForm("name", e.target.value)}
                        placeholder={tr("例如：测试库 → 正式库", "e.g. Staging → Production")}
                      />
                    </label>
                  </div>

                  <div className="sync-split">
                    {/* 左栏：源 */}
                    <div className="sync-side">
                      <div className="sync-side-head">
                        <span className="sync-side-tag source">{tr("源", "SRC")}</span>
                        <span className="muted">{tr("选择源连接并勾选要同步的表", "Choose source connection and tables")}</span>
                      </div>
                      <label className="field">
                        {tr("源连接", "Source Connection")}
                        <select
                          value={syncForm.sourceId}
                          onChange={(e) =>
                            void handleSyncSourceChange(e.target.value)
                          }
                        >
                          <option value="">{tr("请选择源连接", "Select source connection")}</option>
                          {connections
                            .filter((c) => supportsRelationalEdit(c.kind))
                            .map((c) => (
                              <option key={c.id} value={c.id}>
                                {c.name || c.kind} ({DB_KIND_META[c.kind]?.short ?? c.kind})
                              </option>
                            ))}
                        </select>
                      </label>

                      <div className="sync-tables-box">
                        <div className="info-section-title">
                          <ListChecks size={13} />
                          {tr("源表", "Source Tables")} ({syncForm.tables.length}/{syncSourceTables.length})
                        </div>
                        {syncTablesLoading ? (
                          <div className="loading-hint sync-loading">
                            <Loader2 className="spin" size={16} />
                            {tr("正在加载源表…", "Loading source tables…")}
                          </div>
                        ) : syncSourceTables.length === 0 ? (
                          <div className="empty-hint">
                            <Search size={22} />
                            <p>{tr("请先选择源连接，加载后可勾选需要同步的表。", "Select a source connection to load tables.")}</p>
                          </div>
                        ) : (
                          <>
                            <div className="sync-table-toolbar">
                              <button
                                className="btn page-btn"
                                onClick={toggleAllSyncTables}
                              >
                                {syncSourceTables.every((t) =>
                                  syncForm.tables.includes(t.name),
                                )
                                  ? tr("取消全选", "Unselect All")
                                  : tr("全选", "Select All")}
                              </button>
                              <span className="muted">
                                {tr(`共 ${syncSourceTables.length} 张`, `${syncSourceTables.length} tables`)}
                              </span>
                            </div>
                            <div className="sync-table-list single-col">
                              {syncSourceTables.map((t) => {
                                const checked = syncForm.tables.includes(t.name);
                                return (
                                  <label
                                    key={t.name}
                                    className={`sync-table-item ${checked ? "checked" : ""}`}
                                  >
                                    <input
                                      type="checkbox"
                                      checked={checked}
                                      onChange={() => toggleSyncTable(t.name)}
                                    />
                                    <Table size={13} />
                                    <span
                                      className="sync-table-name"
                                      title={t.name}
                                    >
                                      {t.name}
                                    </span>
                                    <span className="badge-muted">
                                      {t.tableType}
                                    </span>
                                  </label>
                                );
                              })}
                            </div>
                          </>
                        )}
                      </div>
                    </div>

                    {/* 中间箭头 */}
                    <div className="sync-arrow" aria-hidden="true">
                      <ArrowLeftRight size={18} />
                    </div>

                    {/* 右栏：目标 */}
                    <div className="sync-side">
                      <div className="sync-side-head">
                        <span className="sync-side-tag target">{tr("目标", "TGT")}</span>
                        <span className="muted">
                          {tr("目标表不存在时自动创建", "Missing target tables are created automatically")}
                        </span>
                      </div>
                      <label className="field">
                        {tr("目标连接", "Target Connection")}
                        <select
                          value={syncForm.targetId}
                          onChange={(e) =>
                            void handleSyncTargetChange(e.target.value)
                          }
                        >
                          <option value="">{tr("请选择目标连接", "Select target connection")}</option>
                          {connections
                            .filter((c) => supportsRelationalEdit(c.kind))
                            .map((c) => (
                              <option key={c.id} value={c.id}>
                                {c.name || c.kind} ({DB_KIND_META[c.kind]?.short ?? c.kind})
                              </option>
                            ))}
                        </select>
                      </label>

                      {syncForm.targetId && (
                        <label className="field">
                          {tr("目标数据库", "Target Database")}
                          <select
                            value={syncForm.targetDatabase ?? ""}
                            onChange={(e) =>
                              void handleSyncTargetDatabaseChange(e.target.value)
                            }
                          >
                            <option value="">{tr("使用连接默认库", "Use connection default")}</option>
                            {syncTargetDatabases.map((db) => (
                              <option key={db} value={db}>
                                {db}
                              </option>
                            ))}
                          </select>
                        </label>
                      )}

                      <div className="sync-tables-box">
                        <div className="info-section-title">
                          <Database size={13} />
                          {tr(`目标表结构（${syncForm.tables.length} 张）`, `Target Table Schemas (${syncForm.tables.length})`)}
                        </div>
                        {syncTargetLoading && syncForm.targetId ? (
                          <div className="loading-hint sync-loading">
                            <Loader2 className="spin" size={16} />
                            {tr("正在加载目标结构…", "Loading target schemas…")}
                          </div>
                        ) : syncForm.tables.length === 0 ? (
                          <div className="empty-hint">
                            <Search size={22} />
                            <p>{tr("在左侧勾选源表后，这里会列出对应的目标表。", "Select source tables on the left to inspect target schemas.")}</p>
                          </div>
                        ) : (
                          <div className="sync-target-structure-list">
                            {syncTargetTables.length > 0 && (
                              <div className="sync-target-db-summary">
                                <span className="muted">
                                  {tr(`当前库已有 ${syncTargetTables.length} 张表`, `${syncTargetTables.length} tables exist in target DB`)}
                                </span>
                              </div>
                            )}
                            {syncForm.tables.map((name) => {
                              const state = syncTargetTableStates[name];
                              const targetName = tableBaseName(name);
                              return (
                                <div className="sync-target-structure" key={name}>
                                  <div className="sync-target-structure-head">
                                    {state?.detail ? (
                                      <CheckCircle2 size={13} />
                                    ) : (
                                      <AlertTriangle size={13} />
                                    )}
                                    <span className="sync-table-name" title={targetName}>
                                      {targetName}
                                    </span>
                                    <span className="badge-muted">
                                      {state?.detail ? tr("已存在", "Exists") : tr("将创建", "New")}
                                    </span>
                                  </div>
                                  {state?.detail ? (
                                    <div className="sync-target-columns">
                                      {state.detail.columns.map((col) => (
                                        <span className="sync-target-column" key={col.name} title={`${col.name} ${col.dataType}`}>
                                          {col.name}
                                        </span>
                                      ))}
                                    </div>
                                  ) : (
                                    <div className="sync-target-missing">
                                      {state?.error ? tr("目标库暂无对应表", "Table does not exist in target") : tr("等待加载目标结构", "Loading target schema…")}
                                    </div>
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        )}
                      </div>

                      <label className="field">
                        {tr("同步类型", "Sync Scope")}
                        <select
                          value={syncForm.syncMode ?? "structureAndData"}
                          onChange={(e) =>
                            updateSyncMode(e.target.value as SyncConfig["syncMode"])
                          }
                        >
                          <option value="structureAndData">{tr("结构 + 数据", "Structure + Data")}</option>
                          <option value="structure">{tr("仅结构（建表/列差异）", "Structure Only (DDL / columns)")}</option>
                          <option value="data">{tr("仅数据（按主键对比）", "Data Only (PK diff)")}</option>
                        </select>
                      </label>

                      {(syncForm.syncMode ?? "structureAndData") !== "data" && (
                        <label className="field check-field sync-truncate">
                          <input
                            type="checkbox"
                            checked={syncForm.dropExtraColumns ?? false}
                            onChange={(e) =>
                              updateSyncForm("dropExtraColumns", e.target.checked)
                            }
                          />
                          {tr("结构：删除目标表中源表没有的多余列（危险）", "Structure: drop extra target columns not in source (destructive)")}
                        </label>
                      )}

                      {(syncForm.syncMode ?? "structureAndData") !== "structure" && (
                        <>
                          <label className="field check-field sync-truncate">
                            <input
                              type="checkbox"
                              checked={syncForm.truncateTarget}
                              onChange={(e) =>
                                setSyncForm((form) => form ? { ...form, truncateTarget: e.target.checked, insertNew: e.target.checked ? true : form.insertNew } : form)
                              }
                            />
                            {tr("数据：同步前清空目标表已有数据", "Data: truncate target tables before sync")}
                          </label>
                          <label className="field check-field sync-truncate">
                            <input
                              type="checkbox"
                              checked={syncForm.insertNew ?? true}
                              disabled={syncForm.truncateTarget}
                              onChange={(e) => updateSyncForm("insertNew", e.target.checked)}
                            />
                            {tr("数据：插入新增行（目标无此主键）", "Data: insert new rows (missing PK in target)")}
                          </label>
                          <label className="field check-field sync-truncate">
                            <input
                              type="checkbox"
                              checked={syncForm.updateChanged ?? true}
                              disabled={syncForm.truncateTarget}
                              onChange={(e) => updateSyncForm("updateChanged", e.target.checked)}
                            />
                            {tr("数据：更新值不一致的存量行", "Data: update changed existing rows")}
                          </label>
                          <label className="field check-field sync-truncate">
                            <input
                              type="checkbox"
                              checked={syncForm.deleteExtra ?? false}
                              disabled={syncForm.truncateTarget}
                              onChange={(e) => updateSyncForm("deleteExtra", e.target.checked)}
                            />
                            {tr("数据：删除目标表中源表没有的多余行（危险）", "Data: delete extra target rows not in source (destructive)")}
                          </label>
                          {syncForm.truncateTarget && (
                            <p className="muted" style={{ fontSize: 12, margin: "-4px 0 8px" }}>
                              {tr("已选「清空后同步」：将清空目标表并全量插入源数据，不做逐行对比。", "Truncate mode enabled: target tables will be cleared and reloaded without row-by-row diffing.")}
                            </p>
                          )}
                        </>
                      )}
                    </div>
                  </div>

                  <div className="row form-actions">
                    <button
                      className="btn primary"
                      onClick={() => void handleSaveSync()}
                      disabled={busy}
                    >
                      <Save size={15} />
                      {tr("保存配置", "Save Config")}
                    </button>
                  </div>
                </section>
              ) : (
                <div className="sync-content">
                  <section className="panel">
                    <div className="page-head">
                      <div>
                        <h2>{tr("数据同步", "Data Sync")}</h2>
                        <p className="muted">
                          {tr(
                            `共 ${syncConfigs.length} 个配置；支持 MySQL / MariaDB / TiDB / OceanBase / PostgreSQL / SQLite 之间互相同步。`,
                            `${syncConfigs.length} configs · Cross-database sync for MySQL-compatible, PostgreSQL, and SQLite.`,
                          )}
                        </p>
                      </div>
                      <div className="row">
                        <button
                          className="btn"
                          onClick={() => void loadSyncConfigs()}
                          disabled={busy}
                        >
                          <RefreshCw size={15} />
                          {t(locale, "refresh")}
                        </button>
                        <button
                          className="btn primary"
                          onClick={startNewSync}
                          disabled={busy}
                        >
                          <Plus size={15} />
                          {tr("新建配置", "New Config")}
                        </button>
                      </div>
                    </div>

                    {syncConfigs.length === 0 ? (
                      <div className="empty">
                        <ArrowLeftRight size={28} />
                        <p>{tr("还没有同步配置，点击「新建配置」创建。", 'No sync configurations yet. Click "New Config" to create one.')}</p>
                      </div>
                    ) : (
                      <div className="conn-list">
                        {syncConfigs.map((cfg) => (
                          <div className="conn-row" key={cfg.id}>
                            <div className="conn-main">
                              <span className="sync-route-icon">
                                <ArrowLeftRight size={15} />
                              </span>
                              <div className="conn-text">
                                <div className="conn-name">
                                  {cfg.name || tr("未命名", "Untitled")}
                                </div>
                                <div className="conn-detail">
                                  {syncConnName(cfg.sourceId)} →{" "}
                                  {syncConnName(cfg.targetId)}
                                  <span className="sync-table-count">
                                    {" "}
                                    · {tr(`${cfg.tables.length} 张表`, `${cfg.tables.length} tables`)}
                                  </span>
                                  {" "}
                                  · {syncModeLabel(cfg.syncMode, locale)}
                                  {cfg.truncateTarget ? tr(" · 清空后同步", " · Truncate") : ""}
                                  {cfg.deleteExtra ? tr(" · 删多余行", " · Delete extra rows") : ""}
                                  {cfg.dropExtraColumns ? tr(" · 删多余列", " · Drop extra cols") : ""}
                                </div>
                              </div>
                            </div>
                            <div className="conn-actions">
                              <button
                                className="icon-btn"
                                title={tr("设定自动定时同步任务", "Schedule automatic sync")}
                                onClick={() => setQuickScheduleConfigId(cfg.id)}
                                disabled={busy}
                              >
                                <CalendarClock size={15} />
                              </button>
                              <button
                                className="icon-btn"
                                title={tr("预览 SQL", "Preview SQL")}
                                onClick={() => void handlePreviewSync(cfg)}
                                disabled={busy}
                              >
                                <Eye size={15} />
                              </button>
                              <button
                                className="icon-btn"
                                title={tr("复制配置", "Duplicate config")}
                                onClick={() => void handleDuplicateSync(cfg)}
                                disabled={busy}
                              >
                                <Copy size={15} />
                              </button>
                              <button
                                className="icon-btn"
                                title={t(locale, "edit")}
                                onClick={() => void handleEditSync(cfg)}
                              >
                                <Pencil size={15} />
                              </button>
                              <button
                                className="icon-btn danger"
                                title={t(locale, "delete")}
                                onClick={() => void handleDeleteSync(cfg)}
                                disabled={busy}
                              >
                                <Trash2 size={15} />
                              </button>
                            </div>
                          </div>
                        ))}
                      </div>
                    )}
                  </section>

                  <SyncSchedulePanel
                    syncConfigs={syncConfigs}
                    connections={connections}
                    schedules={syncSchedules}
                    busy={busy}
                    quickCreateForConfigId={quickScheduleConfigId}
                    onQuickCreateConsumed={() => setQuickScheduleConfigId(null)}
                    onReload={async () => {
                      const [schedules, hist] = await Promise.all([
                        backend.syncScheduleList(),
                        backend.syncHistoryList(50).catch(() => syncHistory),
                      ]);
                      setSyncSchedules(schedules);
                      setSyncHistory(hist);
                    }}
                    onReportReady={(report, cfg) => {
                      setSyncReport(report);
                      setLastSyncConfig(cfg);
                    }}
                    onNotice={(kind, text) => setNotice({ kind, text })}
                  />

                  {syncReport && (
                    <section className="panel sync-report">
                      <div className="page-head">
                        <div>
                          <h2>{tr("同步报告", "Sync Report")}</h2>
                          <p className="muted">
                            {new Date(syncReport.startedAt).toLocaleString()}{" "}
                            · {tr("总耗时", "Total")} {syncReport.durationMs} ms
                          </p>
                        </div>
                        <div className="sync-summary">
                          <span className="sync-stat ok">
                            {tr("成功", "OK")} {syncReport.successTables}
                          </span>
                          {syncReport.skippedTables > 0 && (
                            <span className="sync-stat skip">
                              {tr("跳过", "Skipped")} {syncReport.skippedTables}
                            </span>
                          )}
                          <span className="sync-stat fail">
                            {tr("失败", "Failed")} {syncReport.failedTables}
                          </span>
                          {syncReport.notRunTables > 0 && (
                            <span className="sync-stat">{tr("未执行", "Not run")} {syncReport.notRunTables}</span>
                          )}
                          {syncReport.cancelled && (
                            <span className="sync-stat fail">{tr("已手动停止", "Stopped")}</span>
                          )}
                          <span className="sync-stat">
                            {tr("合计", "Total")} {syncReport.totalTables}
                          </span>
                          {lastSyncConfig && (syncReport.failedTables > 0 || syncReport.notRunTables > 0) && (
                            <button
                              className="btn primary xs"
                              disabled={busy}
                              onClick={handleRetryFailedSync}
                              title={tr("仅针对本次失败或未执行的表重新预览并同步", "Re-preview and retry only failed or unrun tables")}
                            >
                              <RefreshCw size={12} />
                              {tr("重跑失败/未执行表", "Retry Failed/Unrun")} ({syncReport.failedTables + syncReport.notRunTables})
                            </button>
                          )}
                        </div>
                      </div>
                      <div className="table-wrap">
                        <table>
                          <thead>
                            <tr>
                              <th>{tr("表", "Table")}</th>
                              <th>{tr("状态", "Status")}</th>
                              <th>{tr("同步行数", "Rows Synced")}</th>
                              <th>{tr("耗时", "Duration")}</th>
                              <th>{tr("说明", "Details")}</th>
                            </tr>
                          </thead>
                          <tbody>
                            {syncReport.results.map((r) => (
                              <tr key={r.table}>
                                <td className="mono">{r.table}</td>
                                <td>
                                  {!r.ok ? (
                                    <span className="sync-status sync-status-fail">
                                      <AlertTriangle size={11} />
                                      {tr("失败", "Failed")}
                                    </span>
                                  ) : r.message.startsWith("跳过") ? (
                                    <span className="sync-status sync-status-skip">
                                      <MinusCircle size={11} />
                                      {tr("跳过", "Skipped")}
                                    </span>
                                  ) : (
                                    <span className="sync-status sync-status-ok">
                                      <CheckCircle2 size={11} />
                                      {tr("成功", "OK")}
                                    </span>
                                  )}
                                </td>
                                <td className="mono">
                                  {r.rowsSynced.toLocaleString()}
                                </td>
                                <td className="mono">{r.durationMs} ms</td>
                                <td
                                  className="mono sync-message"
                                  title={r.message}
                                >
                                  {r.message || "—"}
                                </td>
                              </tr>
                            ))}
                          </tbody>
                        </table>
                      </div>
                    </section>
                  )}

                  {syncHistory.length > 0 && (
                    <section className="panel sync-report">
                      <div className="page-head">
                        <div>
                          <h2>{tr("历史同步记录", "Sync History")}</h2>
                          <p className="muted">
                            {tr(
                              `最近 ${syncHistory.length} 次任务（仅保存元数据与表级汇总，不含业务行数据）。`,
                              `Latest ${syncHistory.length} runs (metadata & table summaries only, no row data stored).`,
                            )}
                          </p>
                        </div>
                        <button
                          className="btn xs"
                          disabled={busy}
                          onClick={() => {
                            setSyncHistory([]);
                            void backend.syncHistoryClear().catch(() => {});
                          }}
                        >
                          <Trash2 size={13} />
                          {tr("清空历史", "Clear History")}
                        </button>
                      </div>
                      <div className="table-wrap">
                        <table>
                          <thead>
                            <tr>
                              <th>{tr("时间", "Time")}</th>
                              <th>{tr("配置", "Config")}</th>
                              <th>{tr("方向", "Direction")}</th>
                              <th>{tr("结果", "Result")}</th>
                              <th>{tr("耗时", "Duration")}</th>
                              <th>{tr("操作", "Action")}</th>
                            </tr>
                          </thead>
                          <tbody>
                            {syncHistory.map((item) => (
                              <tr key={item.id}>
                                <td className="mono">{new Date(item.report.startedAt).toLocaleString()}</td>
                                <td>{item.configName}</td>
                                <td className="muted">{item.sourceName} → {item.targetName}</td>
                                <td>
                                  {tr("成功", "OK")} {item.report.successTables} / {tr("失败", "Fail")} {item.report.failedTables}
                                  {item.report.notRunTables > 0 ? ` / ${tr("未执行", "Not run")} ${item.report.notRunTables}` : ""}
                                  {item.report.cancelled ? tr("（已停止）", " (Stopped)") : ""}
                                </td>
                                <td className="mono">{item.report.durationMs} ms</td>
                                <td>
                                  <button
                                    className="btn xs"
                                    onClick={() => {
                                      setSyncReport(item.report);
                                      const matched = syncConfigs.find((c) => c.id === item.configId);
                                      setLastSyncConfig(
                                        matched ? { ...matched, tables: item.tables } : null,
                                      );
                                    }}
                                  >
                                    <Eye size={12} />
                                    {tr("查看", "View")}
                                  </button>
                                </td>
                              </tr>
                            ))}
                          </tbody>
                        </table>
                      </div>
                    </section>
                  )}

                  {/* ── SQL 预览弹窗 ── */}
                  {syncPreview && (
                    <SyncPreviewModal
                      syncPreview={syncPreview}
                      connections={connections}
                      syncConnName={syncConnName}
                      previewSqlLimit={previewSqlLimit}
                      setPreviewSqlLimit={setPreviewSqlLimit}
                      copiedPreviewTable={copiedPreviewTable}
                      syncRiskConfirmed={syncRiskConfirmed}
                      setSyncRiskConfirmed={setSyncRiskConfirmed}
                      busy={busy}
                      onCopySql={(table, sqls) => void copyPreviewSql(table, sqls)}
                      onDownloadSql={downloadPreviewSql}
                      onClose={handleClosePreview}
                      onConfirm={() => void handleConfirmSync()}
                    />
                  )}
                </div>
              )}
            </>
          )}

          {/* ── SQL 导出弹窗（单表 / 全库）── */}
          {sqlExportTarget && (sqlExportTarget.cfg ?? activeTab?.cfg) && (
            <div
              className="modal-overlay"
              onClick={() => !sqlExporting && setSqlExportTarget(null)}
            >
              <div
                className="modal-box"
                style={{ width: "min(480px, 100%)" }}
                onClick={(e) => e.stopPropagation()}
              >
                <div className="modal-header">
                  <h2>
                    <Download size={17} />
                    {sqlExportTarget.table
                      ? `${t(locale, "exportSqlTablePrefix")} · ${tableBaseName(sqlExportTarget.table)}`
                      : t(locale, "exportSqlFullTitle")}
                  </h2>
                  <button
                    className="icon-btn"
                    onClick={() => setSqlExportTarget(null)}
                    disabled={sqlExporting}
                  >
                    <X size={17} />
                  </button>
                </div>
                <div className="modal-body">
                  <p className="modal-desc">
                    {sqlExportTarget.table
                      ? t(locale, "exportSqlTableDesc")
                      : t(locale, "exportSqlFullDesc")}
                  </p>
                  <label className="field check-field">
                    <input
                      type="checkbox"
                      checked={sqlExportOpts.includeStructure}
                      onChange={(e) =>
                        setSqlExportOpts((o) => ({ ...o, includeStructure: e.target.checked }))
                      }
                    />
                    {t(locale, "exportOptStructure")}
                  </label>
                  <label className="field check-field">
                    <input
                      type="checkbox"
                      checked={sqlExportOpts.includeData}
                      onChange={(e) =>
                        setSqlExportOpts((o) => ({ ...o, includeData: e.target.checked }))
                      }
                    />
                    {t(locale, "exportOptData")}
                  </label>
                  <label className="field check-field">
                    <input
                      type="checkbox"
                      checked={sqlExportOpts.includeDrop}
                      onChange={(e) =>
                        setSqlExportOpts((o) => ({ ...o, includeDrop: e.target.checked }))
                      }
                    />
                    {t(locale, "exportOptDrop")}
                  </label>
                </div>
                <div className="modal-footer">
                  <button
                    className="btn"
                    onClick={() => setSqlExportTarget(null)}
                    disabled={sqlExporting}
                  >
                    {t(locale, "cancel")}
                  </button>
                  <button
                    className="btn primary"
                    onClick={() => void runSqlExport()}
                    disabled={
                      sqlExporting ||
                      (!sqlExportOpts.includeStructure && !sqlExportOpts.includeData)
                    }
                  >
                    {sqlExporting ? <Loader2 className="spin" size={15} /> : <Download size={15} />}
                    {sqlExporting ? t(locale, "exporting") : t(locale, "exportStart")}
                  </button>
                </div>
              </div>
            </div>
          )}
          {/* ── 同步执行进度弹窗 ── */}
          {syncRunState && (
            <div className="modal-overlay">
              <div
                className="modal-box"
                style={{ width: "min(680px, 100%)" }}
              >
                <div className="modal-header">
                  <h2>
                    <Loader2 className="spin" size={17} />
                    {tr("正在执行同步…", "Running Sync…")}
                  </h2>
                </div>
                <div className="modal-body">
                  <div className="sync-progress-meta">
                    <span>
                      {tr("表", "Table")} {Math.min(syncRunState.doneTables + 1, syncRunState.totalTables)}/
                      {syncRunState.totalTables}
                      {syncRunState.currentTable ? ` · ${syncRunState.currentTable}` : ""}
                    </span>
                    {syncRunState.totalSqls > 0 && (
                      <span>
                        {tr("语句", "Statement")} {syncRunState.sqlIndex}/{syncRunState.totalSqls}
                      </span>
                    )}
                  </div>
                  <div className="sync-progress-track">
                    <div
                      className="sync-progress-fill"
                      style={{
                        width: `${
                          syncRunState.totalTables === 0
                            ? 100
                            : Math.min(
                                100,
                                ((syncRunState.doneTables +
                                  (syncRunState.totalSqls > 0
                                    ? syncRunState.sqlIndex / syncRunState.totalSqls
                                    : 0)) /
                                  syncRunState.totalTables) *
                                  100,
                              )
                        }%`,
                      }}
                    />
                  </div>
                  <div className="sync-log" ref={syncLogRef}>
                    {syncRunState.lines.map((l, i) => (
                      <div key={i} className={`sync-log-line sync-log-${l.kind}`}>
                        {l.text}
                      </div>
                    ))}
                  </div>
                  <p className="modal-desc" style={{ marginTop: 10 }}>
                    {tr("同步执行中，请勿关闭应用；点击「停止后续表」将在当前表事务提交后安全中止。", 'Sync in progress — do not close the app. Clicking "Stop Remaining Tables" safely stops after the current table commits.')}
                  </p>
                </div>
                <div className="modal-footer">
                  <button
                    className="btn danger"
                    disabled={syncCancelling}
                    onClick={() => void handleCancelSync()}
                  >
                    <X size={14} />
                    {syncCancelling ? tr("正在停止（等待当前表完成）…", "Stopping (waiting for current table)…") : tr("停止后续表", "Stop Remaining Tables")}
                  </button>
                </div>
              </div>
            </div>
          )}
        </main>
      </div>

      {/* 全局命令面板（Cmd / Ctrl + K） */}
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        connections={connections}
        activeTables={activeTab?.tableList ?? []}
        activeConnName={activeTab?.cfg.name}
        theme={theme}
        onOpenConnection={(cfg) => {
          void handleOpenTab(cfg);
          setResourcePanel("objects");
        }}
        onSelectTable={(tbl) => {
          if (!activeTab) return;
          setView("query");
          void selectTableInTab(activeTab.id, tbl);
        }}
        onSwitchView={(v) => setView(v)}
        onToggleTheme={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
      />

      {/* 底部状态栏 */}
      <footer className="statusbar">
        <span className="status-item">
          {view === "query" && activeTab ? (
            <>
              <span className={`kind-dot kind-dot-${activeKind}`} />
              {activeTab.cfg.name || tr("未命名", "Untitled")}
              {activeTab.activeTable && (
                <>
                  <span className="status-sep" />
                  <Table size={11} />
                  {activeTab.activeTable}
                  {activeTab.tableRows && (
                    <>{` · ${activeTab.tableRows.totalRows.toLocaleString()} ${tr("行", "rows")}`}</>
                  )}
                </>
              )}
              <span className="status-sep" />
              {tr(`${activeTab.tableList.length} 个对象`, `${activeTab.tableList.length} objects`)}
            </>
          ) : view === "sync" ? (
            tr("数据同步", "Data Sync")
          ) : view === "sqllog" ? (
            tr(`审计日志（${sqlLogEntries.length} 条）`, `Audit Logs (${sqlLogEntries.length})`)
          ) : (
            tr(`连接管理（${connections.length} 个连接）`, `Connections (${connections.length})`)
          )}
        </span>
        <span className="status-right">
          {busy ? (
            <>
              <Loader2 className="spin" size={11} />
              {t(locale, "running")}
            </>
          ) : notice ? (
            <span className={`status-notice status-${notice.kind}`}>
              {notice.text}
            </span>
          ) : (
            <span className="status-hint">
              {t(locale, "statusShortcuts")}
            </span>
          )}
        </span>
      </footer>

      {groupDialog && (
        <div className="modal-overlay" onClick={() => { if (!groupSaving) setGroupDialog(null); }}>
          <form
            ref={groupDialogRef}
            className="modal-box group-dialog"
            role="dialog"
            aria-modal="true"
            aria-labelledby="group-dialog-title"
            onClick={(event) => event.stopPropagation()}
            onSubmit={(event) => { event.preventDefault(); void saveGroupSelection(); }}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.stopPropagation();
                if (!groupSaving) setGroupDialog(null);
              }
              if (event.key === "Tab") {
                const controls = Array.from(event.currentTarget.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled)"));
                const first = controls[0];
                const last = controls[controls.length - 1];
                if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus(); }
                else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
              }
            }}
          >
            <div className="modal-header">
              <h2 id="group-dialog-title"><FolderInput size={18} />{groupDialog.existing ? tr("批量添加连接", "Add Connections to Group") : tr("新建分组", "New Group")}</h2>
              <button type="button" className="icon-btn" aria-label={tr("关闭分组窗口", "Close group dialog")} disabled={groupSaving} onClick={() => setGroupDialog(null)}><X size={16} /></button>
            </div>
            <div className="modal-body">
              <label className="field">{tr("分组名称", "Group Name")}
                <input value={groupDialog.name} disabled={groupDialog.existing || groupSaving} maxLength={80} placeholder={tr("例如：开发环境", "e.g. Development")} onChange={(event) => { setGroupDialog({ ...groupDialog, name: event.target.value }); setGroupError(""); }} />
              </label>
              <p className="group-dialog-help">{tr("选择要添加的连接；已有分组的连接会移动到此组。也可以不选连接，先创建空分组。", "Select connections to assign (already grouped ones will be moved). You can also create an empty group.")}</p>
              <div className="schema-filter">
                <Search size={14} />
                <input aria-label={tr("搜索待添加的连接", "Search connections to add")} placeholder={tr("搜索名称、类型或现有分组…", "Search name, engine, or group…")} value={groupSearch} disabled={groupSaving} onChange={(event) => setGroupSearch(event.target.value)} />
              </div>
              <div className="group-selection-toolbar">
                <span>{tr("已选", "Selected")} {groupSelection.size} / {tr("可选", "Available")} {connections.filter((cfg) => !groupDialog.existing || (cfg.group ?? "").trim() !== groupDialog.name).length}</span>
                <button type="button" className="btn xs" disabled={groupSaving || groupCandidates.length === 0} onClick={() => setGroupSelection((previous) => new Set([...previous, ...groupCandidates.map((cfg) => cfg.id)]))}>{tr("全选搜索结果", "Select Filtered")}</button>
                <button type="button" className="btn xs" disabled={groupSaving || groupSelection.size === 0} onClick={() => setGroupSelection(new Set())}>{tr("清空选择", "Clear")}</button>
              </div>
              <div className="group-connection-list">
                {groupCandidates.length === 0 && <div className="schema-empty">{tr("没有可添加的连接，或没有匹配搜索的连接", "No eligible or matching connections")}</div>}
                {groupCandidates.map((cfg) => (
                  <label key={cfg.id} className={`group-connection-option ${groupSelection.has(cfg.id) ? "selected" : ""}`}>
                    <input type="checkbox" checked={groupSelection.has(cfg.id)} disabled={groupSaving} onChange={(event) => {
                      const checked = event.target.checked;
                      setGroupSelection((previous) => { const selected = new Set(previous); if (checked) selected.add(cfg.id); else selected.delete(cfg.id); return selected; });
                    }} />
                    <span className={`kind-dot kind-dot-${cfg.kind}`} />
                    <span className="connection-item-text"><span className="conn-mini-name">{cfg.name || tr("未命名", "Untitled")}</span><span className="connection-item-kind">{cfg.kind} · {(cfg.group ?? "").trim() || tr("未分组", "Ungrouped")}</span></span>
                    <span className="group-connection-target">{isLocalFileDb(cfg.kind) ? cfg.database : cfg.host}</span>
                  </label>
                ))}
              </div>
              {groupError && <p className="group-error" role="alert">{groupError}</p>}
            </div>
            <div className="modal-footer">
              <button type="button" className="btn" disabled={groupSaving} onClick={() => setGroupDialog(null)}>{t(locale, "cancel")}</button>
              <button type="submit" className="btn primary" disabled={groupSaving || !groupDialog.name.trim() || (groupDialog.existing && groupSelection.size === 0)}>{groupSaving ? tr("保存中…", "Saving…") : groupDialog.existing ? tr(`添加 ${groupSelection.size} 个连接`, `Add ${groupSelection.size} Connections`) : groupSelection.size ? tr(`创建并添加 ${groupSelection.size} 个连接`, `Create & Add ${groupSelection.size}`) : tr("创建空分组", "Create Empty Group")}</button>
            </div>
          </form>
        </div>
      )}

      {/* 新建表向导弹窗 */}
      {createTableOpen && activeTab && activeKind !== "redis" && (
        <CreateTableModal
          cfg={activeTab.cfg}
          onClose={() => setCreateTableOpen(false)}
          onLog={(sql, success, error) => logSql(activeTab.cfg, sql, success, undefined, undefined, error, "ddl")}
          onCreated={async (tableName) => {
            setNotice({ kind: "info", text: tr(`数据表「${tableName}」已创建`, `Created table "${tableName}"`) });
            await loadWorkspaceTables(activeTab.id, activeTab.cfg);
          }}
        />
      )}

      {/* ER 关系图弹窗 */}
      {erDiagramOpen && activeTab && activeKind !== "redis" && (
        <ErDiagramModal
          cfg={activeTab.cfg}
          onClose={() => setErDiagramOpen(false)}
          onSelectTable={(tbl) => {
            setView("query");
            void selectTableInTab(activeTab.id, tbl);
          }}
        />
      )}

      {/* 保存查询弹窗 */}
      {saveQueryDialog && activeTab && (
        <div className="modal-overlay" onClick={() => setSaveQueryDialog(null)}>
          <div className="modal-box" style={{ width: "min(440px, 100%)" }} onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>
                <Bookmark size={16} />
                {saveQueryDialog.id ? tr("更新已保存查询", "Update Saved Query") : tr("保存 SQL 查询", "Save SQL Query")}
              </h2>
              <button className="icon-btn" onClick={() => setSaveQueryDialog(null)}>
                <X size={16} />
              </button>
            </div>
            <div className="modal-body">
              <label className="field">
                {tr("查询名称 *", "Query Name *")}
                <input
                  autoFocus
                  value={saveQueryDialog.name}
                  placeholder={tr("例如：每日订单汇总", "e.g. Daily Orders Summary")}
                  onChange={(e) => setSaveQueryDialog({ ...saveQueryDialog, name: e.target.value })}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void handleSaveQuerySubmit();
                  }}
                />
              </label>
              <label className="field check-field" style={{ marginTop: 10 }}>
                <input
                  type="checkbox"
                  checked={saveQueryDialog.global}
                  onChange={(e) => setSaveQueryDialog({ ...saveQueryDialog, global: e.target.checked })}
                />
                {tr("设为全局通用查询（所有连接下均可见）", "Make global (visible across all connections)")}
              </label>
              <pre className="structure-sql" style={{ marginTop: 10, maxHeight: 160 }}>
                {saveQueryDialog.sql}
              </pre>
            </div>
            <div className="modal-footer">
              <button className="btn" onClick={() => setSaveQueryDialog(null)}>
                {t(locale, "cancel")}
              </button>
              <button
                className="btn primary"
                disabled={!saveQueryDialog.name.trim() || !saveQueryDialog.sql.trim()}
                onClick={() => void handleSaveQuerySubmit()}
              >
                <Save size={14} />
                {tr("保存", "Save")}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* 新建数据库弹窗 */}
      {createDbDialog && activeTab && (
        <div className="modal-overlay" onClick={() => !busy && setCreateDbDialog(null)}>
          <div className="modal-box" style={{ width: "min(420px, 100%)" }} onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>
                <FolderPlus size={16} />
                {tr("新建数据库", "Create Database")} · {activeTab.cfg.name}
              </h2>
              <button className="icon-btn" disabled={busy} onClick={() => setCreateDbDialog(null)}>
                <X size={16} />
              </button>
            </div>
            <div className="modal-body">
              <label className="field">
                {tr("数据库名称 *", "Database Name *")}
                <input
                  autoFocus
                  value={createDbDialog.name}
                  placeholder={tr("例如：app_analytics", "e.g. app_analytics")}
                  onChange={(e) => setCreateDbDialog({ ...createDbDialog, name: e.target.value })}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void handleCreateDatabaseSubmit();
                  }}
                />
              </label>
              {isMysqlCompatible(activeKind) && (
                <label className="field" style={{ marginTop: 10 }}>
                  {tr("默认字符集", "Default Charset")}
                  <select
                    value={createDbDialog.charset}
                    onChange={(e) => setCreateDbDialog({ ...createDbDialog, charset: e.target.value })}
                  >
                    <option value="utf8mb4">{tr("utf8mb4（推荐）", "utf8mb4 (Recommended)")}</option>
                    <option value="utf8">utf8</option>
                    <option value="latin1">latin1</option>
                  </select>
                </label>
              )}
            </div>
            <div className="modal-footer">
              <button className="btn" disabled={busy} onClick={() => setCreateDbDialog(null)}>
                {t(locale, "cancel")}
              </button>
              <button
                className="btn primary"
                disabled={busy || !createDbDialog.name.trim()}
                onClick={() => void handleCreateDatabaseSubmit()}
              >
                <Plus size={14} />
                {busy ? tr("创建中…", "Creating…") : tr("确认创建", "Create")}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* 表右键菜单（对标 Navicat 完整对象右键） */}
      {ctxMenu && activeTab && (
        <div
          className="ctx-menu"
          style={{
            left: Math.min(ctxMenu.x, window.innerWidth - 200),
            top: Math.min(ctxMenu.y, window.innerHeight - 360),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            onClick={() => {
              const { table } = ctxMenu;
              setCtxMenu(null);
              setView("query");
              void (async () => {
                await selectTableInTab(activeTab.id, table);
                setActiveWorkbenchTab("rows");
              })();
            }}
          >
            <Table size={13} />
            {tr("打开表（查看数据）", "Open Table (Browse Data)")}
          </button>
          <button
            onClick={() => {
              const { table } = ctxMenu;
              setCtxMenu(null);
              setView("query");
              void (async () => {
                await selectTableInTab(activeTab.id, table);
                setStructureSubTab("columns");
                setActiveWorkbenchTab("columns");
              })();
            }}
          >
            <Columns size={13} />
            {tr("设计表（表结构）", "Design Table (Schema)")}
          </button>
          {activeKind !== "redis" && (
            <>
              <button
                onClick={() => {
                  const { table } = ctxMenu;
                  setCtxMenu(null);
                  setView("query");
                  void (async () => {
                    await selectTableInTab(activeTab.id, table);
                    setStructureSubTab("ddl");
                    setActiveWorkbenchTab("columns");
                  })();
                }}
              >
                <Code2 size={13} />
                {tr("查看 DDL", "View DDL")}
              </button>
              <button
                onClick={() => {
                  const { table } = ctxMenu;
                  setCtxMenu(null);
                  const base = tableBaseName(table);
                  const quickSql =
                    activeKind === "mongodb"
                      ? `db.${base}.find({})`
                      : `SELECT * FROM ${quoteIdent(activeKind, base)} LIMIT 100;`;
                  addQuerySubTab(activeTab.id, `${tr("查询", "Query")}: ${base}`, quickSql);
                  setView("query");
                  void runSqlInTab(activeTab.id, quickSql);
                }}
              >
                <Play size={13} />
                {tr("快速查询 (LIMIT 100)", "Quick Query (LIMIT 100)")}
              </button>
            </>
          )}
          <div className="ctx-sep" />
          <button
            disabled={!supportsRelationalEdit(activeKind)}
            onClick={() => {
              const { table } = ctxMenu;
              setCtxMenu(null);
              setSqlExportTarget({ table });
            }}
          >
            <Download size={13} />
            {tr("导出 SQL…", "Export SQL…")}
          </button>
          <button
            disabled={activeKind === "redis"}
            onClick={() => {
              const { table } = ctxMenu;
              setCtxMenu(null);
              void exportCsvInTab(activeTab.id, table);
            }}
          >
            <Download size={13} />
            {tr("导出 CSV…", "Export CSV…")}
          </button>
          {supportsRelationalEdit(activeKind) && !activeTab.cfg.readOnly && (
            <>
              <div className="ctx-sep" />
              <button
                onClick={() => {
                  const { table } = ctxMenu;
                  setCtxMenu(null);
                  void handleTableMaintenance(activeTab.id, "rename", table);
                }}
              >
                <Pencil size={13} />
                {tr("重命名表…", "Rename Table…")}
              </button>
              <button
                onClick={() => {
                  const { table } = ctxMenu;
                  setCtxMenu(null);
                  void handleTableMaintenance(activeTab.id, "truncate", table);
                }}
              >
                <MinusCircle size={13} />
                {tr("清空表 (Truncate)…", "Truncate Table…")}
              </button>
              <button
                className="danger"
                onClick={() => {
                  const { table } = ctxMenu;
                  setCtxMenu(null);
                  void handleTableMaintenance(activeTab.id, "drop", table);
                }}
              >
                <Trash2 size={13} />
                {tr("删除表 (Drop)…", "Drop Table…")}
              </button>
            </>
          )}
          <div className="ctx-sep" />
          <button
            onClick={() => {
              const { table } = ctxMenu;
              setCtxMenu(null);
              void navigator.clipboard.writeText(table);
              setNotice({ kind: "info", text: tr(`已复制表名「${table}」`, `Copied table name "${table}"`) });
            }}
          >
            <Copy size={13} />
            {tr("复制表名", "Copy Table Name")}
          </button>
        </div>
      )}
      {/* 「移动到分组」菜单 */}
      {groupMenu &&
        (() => {
          const cfg = connections.find((c) => c.id === groupMenu.connId);
          if (!cfg) return null;
          const current = (cfg.group ?? "").trim();
          return (
            <div
              className="ctx-menu"
              style={{
                left: Math.min(groupMenu.x, window.innerWidth - 200),
                top: Math.min(groupMenu.y, window.innerHeight - 260),
              }}
              onClick={(e) => e.stopPropagation()}
            >
              <div className="ctx-title">
                {tr(`「${cfg.name || "未命名"}」移动到分组`, `Move "${cfg.name || "Untitled"}" to group`)}
              </div>
              {groupMenu.creating ? (
                <div className="ctx-new-group">
                  <input
                    autoFocus
                    value={newGroupName}
                    placeholder={tr("分组名，回车确认", "Group name, press Enter")}
                    onChange={(e) => setNewGroupName(e.target.value)}
                    onKeyDown={(e) => {
                      e.stopPropagation();
                      if (e.key === "Enter" && newGroupName.trim()) {
                        handleMoveToGroup(cfg.id, newGroupName.trim());
                      } else if (e.key === "Escape") {
                        setGroupMenu(null);
                        setNewGroupName("");
                      }
                    }}
                  />
                </div>
              ) : (
                <>
                  {allGroups()
                    .filter((g) => g !== current)
                    .map((g) => (
                      <button key={g} onClick={() => handleMoveToGroup(cfg.id, g)}>
                        <Folder size={13} />
                        {g}
                      </button>
                    ))}
                  {current && (
                    <button onClick={() => handleMoveToGroup(cfg.id, "")}>
                      <FolderOpen size={13} />
                      {tr("移出分组", "Remove from Group")}
                    </button>
                  )}
                  <div className="ctx-sep" />
                  <button
                    onClick={() => {
                      setGroupMenu(null);
                      void handleDuplicateConnection(cfg);
                    }}
                  >
                    <Copy size={13} />
                    {t(locale, "duplicateConn")}
                  </button>
                  <button
                    onClick={() =>
                      setGroupMenu({ ...groupMenu, creating: true })
                    }
                  >
                    <Plus size={13} />
                    {tr("新建分组…", "New Group…")}
                  </button>
                </>
              )}
            </div>
          );
        })()}

      {/* 实时服务器活动会话监控弹窗 */}
      {processListOpen && activeTab && (
        <ProcessListModal
          cfg={activeTab.cfg}
          onClose={() => setProcessListOpen(false)}
          onNotice={(kind, text) => setNotice({ kind, text })}
        />
      )}

      {/* 应用更新检查弹窗 */}
      {updateModalOpen && (
        <UpdateCheckModal onClose={() => setUpdateModalOpen(false)} />
      )}
    </div>
  );
}

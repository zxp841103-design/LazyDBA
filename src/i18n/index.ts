export type Locale = "zh" | "en";

const MESSAGES = {
  zh: {
    appSubtitle: "懒人DBA · 轻量跨平台数据库客户端",
    quickJump: "快速跳转",
    navConnections: "连接",
    navWorkbench: "工作台",
    navSync: "同步",
    navLog: "日志",
    explorerTitle: "资源管理器",
    explorerSubtitle: "数据库连接与对象",
    tabConnections: "连接",
    tabObjects: "对象",
    switchToLight: "切换到浅色主题",
    switchToDark: "切换到深色主题",
    switchLangTitle: "Switch to English",
    statusShortcuts: "F5 刷新 · ⌘W 关闭 Tab · ⌘1/2/3 切换面板",
    // Workspace topbar & SQL panel
    refresh: "刷新",
    createTable: "新建表",
    erDiagram: "ER 图",
    importSql: "导入 SQL",
    exportFullDbSql: "导出全库 SQL",
    sqlQuery: "SQL 查询",
    cmdQuery: "命令查询",
    formatSql: "格式化",
    explainPlan: "执行计划",
    saveQuery: "保存查询",
    cancel: "取消",
    runSelected: "执行选中",
    run: "执行",
    running: "执行中…",
    savedQueries: "已保存查询",
    tabStructure: "表结构",
    tabData: "数据",
    tabQueryResult: "查询结果",
    sqlPlaceholder: "输入 SQL 语句…（Ctrl+Space 补全，Ctrl+/ 注释，Ctrl/Cmd + Enter 执行）",
    redisPlaceholder: "输入 Redis 命令…",
    // SQL Export Modal
    exportSqlFullTitle: "全量导出数据库 SQL（结构 + 数据）",
    exportSqlTablePrefix: "导出 SQL",
    exportSqlFullDesc: "按外键依赖顺序流式导出当前库全部表结构、全量数据（无 10 万行截断）、索引、外键约束与视图为 .sql 文件。",
    exportSqlTableDesc: "导出当前表为 .sql 脚本（保存到本地文件）。",
    exportOptStructure: "包含结构（CREATE TABLE、索引、外键约束与视图）",
    exportOptData: "包含全量数据（分页流式 INSERT，无行数截断）",
    exportOptDrop: "建表前添加 DROP TABLE / VIEW IF EXISTS（危险）",
    exportStart: "开始导出",
    exporting: "导出中…",
    // Connection actions
    testConn: "测试连接",
    moveGroup: "移动到分组",
    duplicateConn: "复制连接",
    edit: "编辑",
    openWorkbench: "打开工作台",
    delete: "删除",
  },
  en: {
    appSubtitle: "LazyDBA · Lightweight Database Client",
    quickJump: "Quick Jump",
    navConnections: "Conns",
    navWorkbench: "Query",
    navSync: "Sync",
    navLog: "Logs",
    explorerTitle: "Explorer",
    explorerSubtitle: "Connections & Objects",
    tabConnections: "Conns",
    tabObjects: "Objects",
    switchToLight: "Switch to Light Theme",
    switchToDark: "Switch to Dark Theme",
    switchLangTitle: "切换为中文",
    statusShortcuts: "F5 Refresh · ⌘W Close Tab · ⌘1/2/3 Switch Panel",
    // Workspace topbar & SQL panel
    refresh: "Refresh",
    createTable: "New Table",
    erDiagram: "ER Diagram",
    importSql: "Import SQL",
    exportFullDbSql: "Export Full DB SQL",
    sqlQuery: "SQL Query",
    cmdQuery: "Command",
    formatSql: "Format",
    explainPlan: "Explain",
    saveQuery: "Save Query",
    cancel: "Cancel",
    runSelected: "Run Selected",
    run: "Run",
    running: "Running…",
    savedQueries: "Saved Queries",
    tabStructure: "Structure",
    tabData: "Data",
    tabQueryResult: "Result",
    sqlPlaceholder: "Enter SQL… (Ctrl+Space autocomplete, Ctrl+/ comment, Ctrl/Cmd + Enter run)",
    redisPlaceholder: "Enter Redis command…",
    // SQL Export Modal
    exportSqlFullTitle: "Full Database SQL Export (Structure + Data)",
    exportSqlTablePrefix: "Export SQL",
    exportSqlFullDesc: "Streams all tables in FK dependency order with full structure, complete data (no row cap), indexes, foreign keys, and views to a .sql file.",
    exportSqlTableDesc: "Export this table to a local .sql script.",
    exportOptStructure: "Include structure (CREATE TABLE, indexes, foreign keys & views)",
    exportOptData: "Include all data (paged streaming INSERT, no row limit)",
    exportOptDrop: "Add DROP TABLE / VIEW IF EXISTS before create (destructive)",
    exportStart: "Export",
    exporting: "Exporting…",
    // Connection actions
    testConn: "Test Connection",
    moveGroup: "Move to Group",
    duplicateConn: "Duplicate Connection",
    edit: "Edit",
    openWorkbench: "Open Workbench",
    delete: "Delete",
  },
} as const;

export type MessageKey = keyof typeof MESSAGES.zh;

let currentLocale: Locale = "zh";

export function detectInitialLocale(): Locale {
  try {
    const saved =
      localStorage.getItem("lazydba-locale") ?? localStorage.getItem("dbc-locale");
    if (saved === "zh" || saved === "en") {
      currentLocale = saved;
      return saved;
    }
    if (typeof navigator !== "undefined" && navigator.language.toLowerCase().startsWith("en")) {
      currentLocale = "en";
      return "en";
    }
  } catch {
    // non-browser / test runtime
  }
  currentLocale = "zh";
  return "zh";
}

export function getActiveLocale(): Locale {
  return currentLocale;
}

export function setActiveLocale(locale: Locale): void {
  currentLocale = locale;
  try {
    localStorage.setItem("lazydba-locale", locale);
    localStorage.setItem("dbc-locale", locale);
    if (typeof document !== "undefined") {
      document.documentElement.lang = locale === "en" ? "en" : "zh-CN";
    }
  } catch {
    // ignore in non-browser runtimes
  }
}

export function t(locale: Locale, key: MessageKey): string {
  return MESSAGES[locale][key];
}

export function tr(locale: Locale, zh: string, en: string): string {
  return locale === "en" ? en : zh;
}

// Tauri IPC 封装 —— 前端所有后端调用统一走这里
// 类型定义与 Rust #[tauri::command] 一一对应

import type { ConnectionConfig, ConnectionExportFile } from "../types/connection";
import type {
  SyncConfig,
  SyncHistoryEntry,
  SyncPreview,
  SyncReport,
  SyncSchedule,
  SyncScheduleEvent,
} from "../types/sync";

// 同步执行进度事件（后端 sync_run 期间通过 sync-progress 事件逐条推送）
export interface SyncProgressEvent {
  /** start=开始 | table=表开始 | sql=执行语句 | table-done=表完成 | done=全部完成 */
  phase: "preflight" | "start" | "table" | "sql" | "table-done" | "done";
  table?: string;
  tableIndex: number;
  totalTables: number;
  sqlIndex?: number;
  totalSqls?: number;
  /** 截断后的单行 SQL 文本 */
  sql?: string;
  ok?: boolean;
  message?: string;
  /** table-done 阶段：无变化被跳过的表 */
  skipped?: boolean;
}

// SQLite / 通用 SQL 执行结果（QueryResult 兼容，支持大查询截断与多语句多结果集）
export interface QueryResult {
  columns: string[];
  rows: Record<string, unknown>[];
  rowCount: number;
  durationMs: number;
  truncated?: boolean;
  maxRows?: number;
  statement?: string;
  resultSets?: QueryResult[];
}

// MySQL / PostgreSQL / Redis 通用 SQL 执行结果
export type DbExecuteResult = QueryResult;

/** 实时数据库活跃会话 / 进程信息 */
export interface ProcessInfo {
  id: string;
  user: string;
  host: string;
  database: string;
  command: string;
  state: string;
  durationSecs: number;
  waitEvent: string;
  sql: string;
  isSelf: boolean;
}

export interface GreetResult {
  message: string;
}

export interface ConnTestResult {
  ok: boolean;
  durationMs: number;
  viaSsh?: boolean;
  localPort?: number;
  /** 错误分类码：ssh_net | ssh_protocol | ssh_auth | ssh_tunnel | db_net | db_tls | db_auth | db_permission | db_not_found | database */
  errorStage?: string;
  /** 中文结论标签（如「数据库网络不通」「SSH 认证失败」「数据库用户名或密码错误」「无访问权限」） */
  errorCategory?: string;
  /** 错误原因说明 */
  error?: string;
  /** 针对性排查建议 */
  suggestions?: string[];
  /** 底层驱动/网络原始错误信息 */
  rawError?: string;
}

// ─── Schema 浏览 ───────────────────────────────────────────────────────────────

/** 数据库表/键列表 */
export interface TableInfo {
  name: string;
  schema?: string;
  tableType: string;
  engine?: string;
  comment?: string;
}

/** 列信息 */
export interface ColumnInfo {
  name: string;
  dataType: string;
  nullable: boolean;
  isPrimaryKey: boolean;
  isForeignKey: boolean;
  defaultValue?: string;
  extra?: string;
}

/** 索引信息 */
export interface IndexInfo {
  name: string;
  columns: string[];
  isUnique: boolean;
  isPrimary: boolean;
}

/** 外键信息 */
export interface ForeignKeyInfo {
  name: string;
  columns: string[];
  referencedTable: string;
  referencedColumns: string[];
  onUpdate?: string;
  onDelete?: string;
}

/** 表结构详情 */
export interface TableDetail {
  table: TableInfo;
  columns: ColumnInfo[];
  indexes: IndexInfo[];
  foreignKeys?: ForeignKeyInfo[];
}

/** 保存的 SQL 查询（类似 Navicat Queries） */
export interface SavedQuery {
  id: string;
  name: string;
  connId: string;
  database: string;
  sql: string;
  createdAt: string;
  updatedAt: string;
}

/** 列定义 */
export interface ColDef {
  name: string;
  dataType: string;
}

/** 行预览结果 */
export interface RowsResult {
  columns: ColDef[];
  rows: Record<string, unknown>[];
  totalRows: number;
  fetchedRows: number;
  offset: number;
  pageSize: number;
}

/** SQL 导出选项 */
export interface SqlExportOptions {
  includeStructure: boolean;
  includeData: boolean;
  includeDrop: boolean;
}

/** SQL 导出结果 */
export interface SqlExportResult {
  tables: number;
  rows: number;
}

/** CSV / SQL 脚本导入结果 */
export interface ImportResult {
  statements: number;
  rows: number;
  durationMs: number;
}

/** Redis Key 结构化详情 */
export interface RedisKeyDetail {
  key: string;
  keyType: string;
  ttl: number;
  size: number;
  value: unknown;
}

/** 持久化 SQL / 操作审计历史条目（支持分库记录与动作分类） */
export interface SqlHistoryEntry {
  id: string;
  connId: string;
  connName: string;
  dbKind?: string;
  database: string;
  action?: string;
  sql: string;
  ok: boolean;
  durationMs: number;
  rowCount: number;
  error?: string;
  executedAt: string;
}

/** 分库审计日志桶统计 */
export interface AuditLogBucket {
  connId: string;
  connName: string;
  dbKind: string;
  database: string;
  count: number;
  lastExecutedAt: string;
  filePath: string;
}

// 尝试调用后端；在纯浏览器(dev 打开 index.html)时优雅降级
function isTauri(): boolean {
  return typeof (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ !== "undefined";
}

async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) {
    throw new Error("非 Tauri 环境，无法调用后端命令");
  }
  const api = await import("@tauri-apps/api/core");
  return api.invoke<T>(cmd, args);
}

export interface LatestReleaseInfo {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  releaseUrl: string;
  notes: string;
  publishedAt: string;
}

export const backend = {
  // 连通性自检与版本检查
  greet: () => invoke<GreetResult>("greet", { name: "LazyDBA" }),
  appVersion: () => invoke<string>("app_version"),
  appCheckGithubRelease: () => invoke<LatestReleaseInfo>("app_check_github_release"),
  appHideToTray: () => invoke<void>("app_hide_to_tray"),
  appSetTrayLocale: (locale: "zh" | "en") => invoke<void>("app_set_tray_locale", { locale }),

  // 连接管理（M2）
  connList: () => invoke<ConnectionConfig[]>("conn_list"),
  groupList: () => invoke<string[]>("group_list"),
  groupSave: (name: string, ids: string[]) => invoke<void>("group_save", { name, ids }),
  groupRename: (original: string, name: string) => invoke<void>("group_rename", { original, name }),
  groupDelete: (name: string) => invoke<void>("group_delete", { name }),
  connGet: (id: string) => invoke<ConnectionConfig | null>("conn_get", { id }),
  connUpsert: (cfg: ConnectionConfig) => invoke<ConnectionConfig>("conn_upsert", { cfg }),
  connDuplicate: (id: string, customName?: string) =>
    invoke<ConnectionConfig>("conn_duplicate", { id, customName }),
  connDelete: (id: string) => invoke<void>("conn_delete", { id }),
  connDisconnect: (id: string) => invoke<void>("conn_disconnect", { id }),
  connExportJson: () => invoke<ConnectionExportFile>("conn_export_json"),
  connImportJson: (json: string) => invoke<number>("conn_import_json", { json }),
  connTest: (cfg: ConnectionConfig, locale?: "zh" | "en") =>
    invoke<ConnTestResult>("conn_test", { cfg, locale }),
  sshTest: (cfg: ConnectionConfig, locale?: "zh" | "en") =>
    invoke<ConnTestResult>("conn_ssh_test", { cfg, locale }),

  // Schema 浏览
  dbDatabases: (cfg: ConnectionConfig) => invoke<string[]>("db_databases", { cfg }),
  dbSchemaTables: (cfg: ConnectionConfig) => invoke<TableInfo[]>("db_schema_tables", { cfg }),
  dbSchemaEr: (cfg: ConnectionConfig) => invoke<TableDetail[]>("db_schema_er", { cfg }),
  dbTableInfo: (cfg: ConnectionConfig, table: string) => invoke<TableDetail>("db_table_info", { cfg, table }),
  dbTableDdl: (cfg: ConnectionConfig, table: string) => invoke<string>("db_table_ddl", { cfg, table }),
  dbTableRows: (
    cfg: ConnectionConfig,
    table: string,
    pageSize?: number,
    offset?: number,
    whereClause?: string,
    orderBy?: string,
    orderDir?: "ASC" | "DESC",
  ) =>
    invoke<RowsResult>("db_table_rows", {
      cfg,
      table,
      pageSize,
      offset,
      whereClause: whereClause?.trim() || undefined,
      orderBy: orderBy?.trim() || undefined,
      orderDir,
    }),
  dbApplyRowChanges: (cfg: ConnectionConfig, statements: string[]) =>
    invoke<number>("db_apply_row_changes", { cfg, statements }),

  // Redis Key 详情、编辑、TTL 与删除
  redisKeyDetail: (cfg: ConnectionConfig, key: string) =>
    invoke<RedisKeyDetail>("redis_key_detail", { cfg, key }),
  redisKeyUpdate: (
    cfg: ConnectionConfig,
    key: string,
    keyType: string,
    original: unknown,
    value: unknown,
    ttl?: number,
  ) => invoke<void>("redis_key_update", { cfg, key, keyType, original, value, ttl }),
  redisKeyDelete: (cfg: ConnectionConfig, key: string) =>
    invoke<boolean>("redis_key_delete", { cfg, key }),

  // 通用 SQL 执行（MySQL / PostgreSQL / SQLite / Redis / 扩展引擎，支持真实取消、超时、大结果集行数上限与多结果集）
  dbExecute: (
    cfg: ConnectionConfig,
    sql: string,
    queryId?: string,
    timeoutSecs?: number,
    maxRows?: number,
  ) => invoke<DbExecuteResult>("db_execute", { cfg, sql, queryId, timeoutSecs, maxRows }),
  dbCancelQuery: (queryId: string) =>
    invoke<boolean>("db_cancel_query", { queryId }),
  dbProcessList: (cfg: ConnectionConfig) =>
    invoke<ProcessInfo[]>("db_process_list", { cfg }),
  dbKillProcess: (cfg: ConnectionConfig, processId: string, killType: "query" | "session") =>
    invoke<string>("db_kill_process", { cfg, processId, killType }),
  dbApplyStructure: (cfg: ConnectionConfig, statements: string[]) =>
    invoke<void>("db_apply_structure", { cfg, statements }),
  dbExecDdl: (cfg: ConnectionConfig, statements: string[]) =>
    invoke<void>("db_exec_ddl", { cfg, statements }),
  dbTableMaintenance: (
    cfg: ConnectionConfig,
    action: "truncate" | "drop" | "rename",
    table: string,
    newName?: string,
  ) => invoke<string>("db_table_maintenance", { cfg, action, table, newName }),
  dbCreateDatabase: (cfg: ConnectionConfig, name: string, charset?: string) =>
    invoke<string>("db_create_database", { cfg, name, charset }),

  // Navicat 连接导入（传入 .ncx XML 文件内容）
  navicatImport: (xmlContent: string) =>
    invoke<ConnectionConfig[]>("navicat_import", { content: xmlContent }),

  // 导出表数据为 CSV
  dbExportCsv: (cfg: ConnectionConfig, table: string, destPath: string) =>
    invoke<number>("db_export_csv", { cfg, table, destPath }),

  // 导出 SQL 脚本（table 为 null 时导出全库；后端直接写入 destPath）
  dbExportSql: (cfg: ConnectionConfig, table: string | null, opts: SqlExportOptions, destPath: string) =>
    invoke<SqlExportResult>("db_export_sql", { cfg, table, opts, destPath }),

  // 导入 CSV 到指定表 / 执行本地 .sql 脚本
  dbImportCsv: (cfg: ConnectionConfig, table: string, sourcePath: string) =>
    invoke<ImportResult>("db_import_csv", { cfg, table, sourcePath }),
  dbImportSqlFile: (cfg: ConnectionConfig, sourcePath: string) =>
    invoke<ImportResult>("db_import_sql_file", { cfg, sourcePath }),

  // 数据同步配置
  syncList: () => invoke<SyncConfig[]>("sync_list"),
  syncUpsert: (config: SyncConfig) => invoke<SyncConfig>("sync_upsert", { config }),
  syncDelete: (id: string) => invoke<void>("sync_delete", { id }),
  /** 生成 SQL 预览（不执行），用户确认后再调 syncRun */
  syncPreview: (config: SyncConfig) => invoke<SyncPreview[]>("sync_preview", { config }),
  syncRun: (config: SyncConfig, expectedPreview: SyncPreview[], confirmDestructive: boolean) =>
    invoke<SyncReport>("sync_run", { config, expectedPreview, confirmDestructive }),
  syncCancel: () => invoke<boolean>("sync_cancel"),
  syncHistoryList: (limit?: number) => invoke<SyncHistoryEntry[]>("sync_history_list", { limit }),
  syncHistoryClear: () => invoke<void>("sync_history_clear"),

  // 数据同步自动定时任务
  syncScheduleList: () => invoke<SyncSchedule[]>("sync_schedule_list"),
  syncScheduleUpsert: (schedule: SyncSchedule) =>
    invoke<SyncSchedule>("sync_schedule_upsert", { schedule }),
  syncScheduleToggle: (id: string, enabled: boolean) =>
    invoke<SyncSchedule>("sync_schedule_toggle", { id, enabled }),
  syncScheduleDelete: (id: string) => invoke<void>("sync_schedule_delete", { id }),
  syncScheduleRunNow: (id: string) => invoke<SyncReport>("sync_schedule_run_now", { id }),

  /** 订阅定时任务状态推送事件（开始/完成/失败） */
  onSyncScheduleUpdated: async (
    cb: (ev: SyncScheduleEvent) => void,
  ): Promise<() => void> => {
    if (!isTauri()) return () => {};
    const api = await import("@tauri-apps/api/event");
    const unlisten = await api.listen<SyncScheduleEvent>("sync-schedule-updated", (e) =>
      cb(e.payload),
    );
    return unlisten;
  },

  /**
   * 订阅 SQL 预览生成进度事件（sync_preview 期间后端逐表推送）。
   */
  onSyncPreviewProgress: async (
    cb: (p: { done: number; total: number; table: string }) => void,
  ): Promise<() => void> => {
    if (!isTauri()) return () => {};
    const api = await import("@tauri-apps/api/event");
    const unlisten = await api.listen<{ done: number; total: number; table: string }>(
      "sync-preview-progress",
      (e) => cb(e.payload),
    );
    return unlisten;
  },

  /**
   * 订阅同步执行进度事件（sync_run 期间后端逐条推送）。
   * 返回取消订阅函数；纯浏览器环境下为空操作。
   */
  onSyncProgress: async (
    cb: (p: SyncProgressEvent) => void,
  ): Promise<() => void> => {
    if (!isTauri()) return () => {};
    const api = await import("@tauri-apps/api/event");
    const unlisten = await api.listen<SyncProgressEvent>("sync-progress", (e) =>
      cb(e.payload),
    );
    return unlisten;
  },

  // SQL 语法检查（仅解析不连库；空列表 = 语法正确）
  sqlCheck: (kind: string, sql: string) =>
    invoke<{ message: string; line?: number; column?: number }[]>("sql_check", { kind, sql }),

  // 持久化分库 SQL / 操作审计历史
  sqlHistoryList: (opts?: {
    limit?: number;
    connId?: string;
    database?: string;
    action?: string;
  }) =>
    invoke<SqlHistoryEntry[]>("sql_history_list", {
      limit: opts?.limit,
      connId: opts?.connId,
      database: opts?.database,
      action: opts?.action,
    }),
  sqlHistoryAdd: (entry: SqlHistoryEntry) => invoke<SqlHistoryEntry>("sql_history_add", { entry }),
  sqlHistoryClear: (opts?: { connId?: string; database?: string }) =>
    invoke<void>("sql_history_clear", {
      connId: opts?.connId,
      database: opts?.database,
    }),
  auditLogBuckets: () => invoke<AuditLogBucket[]>("audit_log_buckets"),
  auditLogExport: (opts: {
    connId?: string;
    database?: string;
    action?: string;
    format: "jsonl" | "csv";
    destPath: string;
  }) => invoke<number>("audit_log_export", opts),

  // 保存的 SQL 查询（类似 Navicat Queries）
  savedQueryList: (connId?: string) => invoke<SavedQuery[]>("saved_query_list", { connId }),
  savedQueryUpsert: (query: SavedQuery) => invoke<SavedQuery>("saved_query_upsert", { query }),
  savedQueryDelete: (id: string) => invoke<void>("saved_query_delete", { id }),
};

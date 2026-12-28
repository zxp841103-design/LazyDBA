// 数据同步配置与结果类型 —— 与 Rust sync.rs 契约对齐

/** 同步类型：结构同步 / 数据同步 / 结构+数据（对齐 Navicat 两大同步工具） */
export type SyncMode = "structure" | "data" | "structureAndData";

export interface SyncConfig {
  id: string;
  /** 配置名称 */
  name: string;
  /** 源连接 id */
  sourceId: string;
  /** 目标连接 id */
  targetId: string;
  /** 同步页选择的目标数据库；为空时使用目标连接自身配置 */
  targetDatabase?: string;
  /** 需要同步的表（源表名） */
  tables: string[];
  /** 同步类型 */
  syncMode: SyncMode;
  /** 数据同步前是否清空目标表已有数据 */
  truncateTarget: boolean;
  /** 数据同步：插入新增行（主键在目标不存在），默认 true */
  insertNew?: boolean;
  /** 数据同步：更新值不一致的存量行，默认 true */
  updateChanged?: boolean;
  /** 数据同步：删除目标表中源表没有的多余行（危险），默认 false */
  deleteExtra?: boolean;
  /** 结构同步：删除目标表中源表没有的多余列（危险），默认 false */
  dropExtraColumns?: boolean;
  createdAt: string;
  updatedAt: string;
}

/** 单表同步结果 */
export interface SyncTableResult {
  table: string;
  ok: boolean;
  message: string;
  rowsSynced: number;
  durationMs: number;
}

/** SQL 预览：单张表的所有待执行 SQL */
export interface SyncPreview {
  table: string;
  /** 所有待执行的 SQL 语句（按执行顺序：DDL → DELETE → INSERT → UPDATE → DELETE 多余行） */
  allSql: string[];
  /** 目标库是否将新建此表 */
  willCreateTable: boolean;
  /** 目标表存量行数（表不存在为 0） */
  targetRowCount: number;
  /** 源表行数 */
  sourceRowCount: number;
  /** 本次计划实际启用的新增行数 */
  newRows: number;
  /** 本次计划实际启用的更新行数 */
  updatedRows: number;
  /** 本次计划实际启用的删除行数，含全量替换前的清空 */
  deletedRows: number;
  /** 未变化行数 */
  unchangedRows: number;
  warnings: string[];
  fingerprint: string;
  /** 是否启用了大表 Keyset 主键游标流式同步 */
  streaming?: boolean;
  /** 流式同步使用的主键游标列 */
  streamingPk?: string[];
}

/** 一次同步任务汇总 */
export interface SyncReport {
  totalTables: number;
  successTables: number;
  failedTables: number;
  notRunTables: number;
  /** 无变化直接跳过的表数（计入 successTables） */
  skippedTables: number;
  cancelled?: boolean;
  results: SyncTableResult[];
  startedAt: string;
  durationMs: number;
}

export interface SyncHistoryEntry {
  id: string;
  configId: string;
  configName: string;
  sourceName: string;
  targetName: string;
  tables: string[];
  report: SyncReport;
}

/** 定时自动同步周期类型 */
export type SyncScheduleKind = "interval" | "daily" | "weekly" | "monthly" | "once";

/** 数据同步自动定时任务（与 Rust SyncSchedule 契约对齐） */
export interface SyncSchedule {
  id: string;
  name: string;
  syncConfigId: string;
  enabled: boolean;
  scheduleKind: SyncScheduleKind;
  /** 固定间隔分钟数（scheduleKind = interval） */
  intervalMinutes?: number;
  /** 本地时刻 "HH:MM"（daily / weekly / monthly） */
  timeOfDay?: string;
  /** 每周执行日（1=周一 .. 7=周日） */
  weekdays: number[];
  /** 每月几号（1..31） */
  dayOfMonth?: number;
  /** 单次执行本地日期时间 "YYYY-MM-DDTHH:MM" 或 RFC3339 */
  runAt?: string;
  /** 显式授权自动任务执行含结构变更 / 清空 / 删除等风险提示的同步计划 */
  allowDestructive: boolean;
  nextRunAt?: string;
  lastRunAt?: string;
  lastStatus?: "running" | "ok" | "error" | "skipped" | string;
  lastMessage?: string;
  createdAt: string;
  updatedAt: string;
}

/** 后台定时任务状态推送事件 */
export interface SyncScheduleEvent {
  scheduleId: string;
  scheduleName: string;
  status: string;
  message: string;
}

/** 生成默认空白定时任务 */
export function blankSyncSchedule(syncConfigId = "", defaultName = ""): SyncSchedule {
  const now = new Date();
  const later = new Date(now.getTime() + 60 * 60 * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  const defaultRunAt = `${later.getFullYear()}-${pad(later.getMonth() + 1)}-${pad(later.getDate())}T${pad(later.getHours())}:${pad(later.getMinutes())}`;
  return {
    id: "",
    name: defaultName,
    syncConfigId,
    enabled: true,
    scheduleKind: "daily",
    intervalMinutes: 60,
    timeOfDay: "02:00",
    weekdays: [1, 2, 3, 4, 5],
    dayOfMonth: 1,
    runAt: defaultRunAt,
    allowDestructive: false,
    createdAt: "",
    updatedAt: "",
  };
}

/** 新建空白同步配置 */
export function blankSyncConfig(): SyncConfig {
  const now = new Date().toISOString();
  return {
    id: crypto.randomUUID(),
    name: "",
    sourceId: "",
    targetId: "",
    targetDatabase: "",
    tables: [],
    syncMode: "structureAndData",
    truncateTarget: false,
    insertNew: true,
    updateChanged: true,
    deleteExtra: false,
    dropExtraColumns: false,
    createdAt: now,
    updatedAt: now,
  };
}

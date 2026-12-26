# 系统架构与接口契约

[English](architecture.en.md) | **简体中文**

## 1. 总体架构

```text
┌──────────────────────────────────────────────────────────────────────┐
│                     前端 (React 18 + TS + Vite)                       │
│  src/App.tsx (四视图 + 多连接 Tab + 可调分隔布局 + 中英/深浅主题)       │
│  ├── 连接管理 / 分组 / JSON & Navicat 导入导出                        │
│  ├── 工作台 (库选择 / Schema 树 / 表结构编辑 / 分页数据 / SQL 编辑器)  │
│  ├── 数据同步 (源/目标分栏 / 并行 SQL 预览 / 定时任务 / 实时进度)      │
│  └── 分库审计与 SQL 日志 (sqllog + audit/<conn>/<db>.jsonl)          │
│  src/services/backend.ts  ← 唯一 Tauri IPC 封装层                     │
└───────────────────────────────┬──────────────────────────────────────┘
                                │ Tauri 2 IPC (invoke + events)
┌───────────────────────────────▼──────────────────────────────────────┐
│                        后端 (Rust / Tauri 2)                          │
│  托管状态: StoreState (SQLite+AES-256-GCM+DPAPI/0600) / PoolManager / │
│           SshTunnelManager (TOFU) / QueryManager                      │
│  连接层:   db_connect.rs + ssh.rs (russh) + drivers_ext.rs            │
│  安全与业务: security.rs / conn / groups / schema / structure /       │
│             sqlcheck / export / import / navicat / sync / scheduler   │
└───────────────────────────────┬──────────────────────────────────────┘
                                │ TCP / HTTP / Local File / CLI
     ┌──────────────┬───────────┴────────┬───────────┬─────────────┐
     ▼              ▼                    ▼           ▼             ▼
MySQL / MariaDB  PostgreSQL           SQLite /    Redis /      MSSQL /
TiDB / OceanBase  (sqlx)             DuckDB CLI  MongoDB    ClickHouse
  (sqlx)                            (rusqlite)  (redis/mongo) (tiberius/reqwest)
```

## 2. 实际技术栈

| 层级 | 实际依赖 | 用途 |
| --- | --- | --- |
| 桌面壳 | `tauri 2`, `tauri-plugin-opener`, `tauri-plugin-dialog`, `tauri-plugin-fs` | 窗口、文件保存对话框、本地文件读写、IPC |
| 异步运行时 | `tokio 1 (full)` | 数据库驱动与 SSH 隧道异步执行 |
| 关系型驱动 | `sqlx 0.8` (`mysql`, `postgres`, `sqlite`, `tls-rustls`, `chrono`, `uuid`, `rust_decimal`, `json`) | MySQL / MariaDB / TiDB / OceanBase / PostgreSQL 连接池与同步 |
| 扩展数据库驱动 | `tiberius` (MSSQL), `mongodb`, `reqwest` (ClickHouse HTTP), 本机 `duckdb` CLI | 扩展支持 11 种主流数据库（纯 Rust，零 C++ 依赖） |
| 本地 SQLite | `rusqlite 0.32 (bundled)` | 本地元数据存储（`connections.db`）、审计日志索引、SQLite 连接与同步 |
| Redis 驱动 | `redis 0.27 (tokio-comp)` | Redis 连通性测试、`SCAN` Key 浏览、结构化查看与命令执行 |
| SSH 隧道 | `russh`, `russh-keys`, `async-trait` | 纯 Rust SSH 客户端、本地 TCP 端口转发与 TOFU 主机指纹校验 |
| 加密与解析 | `ring` (AES-256-GCM), `aes`, `blowfish`, `cbc`, `quick-xml`, `hex` | 100% 纯 Rust 本地密码加密（DPAPI/`0600` 主密钥）与 Navicat `.ncx` 解密，**无需系统 OpenSSL** |
| SQL 解析 | `sqlparser` | 离线 SQL 语法检查与高危语句识别 |
| 前端 | `react 18.3`, `typescript 5.5`, `vite 5.4`, `lucide-react`, `@tauri-apps/api 2` | 轻量原生风格桌面 UI、统一深/浅双主题与中英切换 |

## 3. 目录与模块映射

### 3.1 前端 (`src/`)

| 文件 | 职责 |
| --- | --- |
| `src/main.tsx` | React 挂载入口 |
| `src/App.tsx` | 主应用壳：4 大视图（`connections` / `query` / `sync` / `sqllog`）、多连接 `TabState` 隔离、可调分隔条、弹窗与业务编排 |
| `src/styles.css` | 全局样式表（布局、Tab 栏、数据网格、同步分栏、深/浅双主题令牌） |
| `src/services/backend.ts` | 唯一类型化 Tauri `invoke` 与事件订阅封装（纯浏览器下优雅降级） |
| `src/i18n/index.ts`, `context.tsx` | 中英文双语词条与上下文切换 |
| `src/types/connection.ts` | `DbKind`（11 种引擎）、`SshConfig`、`ConnectionConfig`、`ConnectionExportFile` 及默认端口/SSL 辅助函数 |
| `src/types/sync.ts` | `SyncMode`、`SyncConfig`、`SyncPreview`、`SyncTableResult`、`SyncReport`、`SyncSchedule` |
| `src/components/SqlEditor.tsx` | SQL 编辑器：400ms 防抖语法检查、方言关键字/表名/当前表列名自动补全、框选 SQL 执行、`Ctrl/Cmd+Enter` |
| `src/components/TableStructureEditor.tsx` | 可视化表结构编辑器：四子标签（字段 / 索引 / 外键 / 完整 DDL） |
| `src/components/TableDataEditor.tsx` | 表数据分页浏览与行内编辑：快捷 `WHERE` 筛选、可视化筛选向导、分页大小、单元格查看编辑、复制为 INSERT/JSON/CSV、CSV 导入/导出 |
| `src/components/QueryResultGrid.tsx` | SQL 查询结果网格：结果内搜索过滤、单元格详情与 JSON 格式化、复制/导出为 CSV / JSON / INSERT SQL |
| `src/components/CreateTableModal.tsx` | 可视化新建表向导（MySQL 兼容系 / PostgreSQL / SQLite）与实时 `CREATE TABLE` 预览 |
| `src/components/ErDiagramModal.tsx` | 交互式 ER 关系图：批量加载表结构与外键连线、拖拽、缩放、高亮与 SVG 导出 |
| `src/components/CellViewerModal.tsx` | 单元格详情 / JSON 格式化查看与长文本编辑弹窗 |
| `src/components/SyncPreviewModal.tsx` | 跨库同步 SQL 预览、变更统计、风险确认与实时进度弹窗 |
| `src/components/SyncSchedulePanel.tsx` | 数据同步自动定时任务面板与配置弹窗（间隔/每天/每周/每月/单次、启停、立即运行） |
| `src/components/RedisKeyInspector.tsx` | Redis Key 结构化查看与编辑（String/Hash/List/Set/ZSet、TTL、删除与只读拦截） |
| `src/components/RedisKeyTree.tsx` | Redis Key 树形浏览器（按 `:` 命名空间分层折叠） |
| `src/components/CommandPalette.tsx` | 全局命令面板（`Cmd/Ctrl + K`）：搜索连接、对象、视图与主题 |
| `src/components/SqlLogView.tsx` | 分库本地审计与 SQL 日志视图：按连接/库/操作类型筛选、导出 JSONL/CSV、单库清理与一键载入编辑器 |
| `src/utils/sqlFormat.ts`, `sqlSafety.ts` | 轻量 SQL 格式化器、`EXPLAIN` 构造器、导出序列化及高危 SQL / 诊断标签辅助函数 |

### 3.2 后端 (`src-tauri/src/`)

| 文件 | 职责 |
| --- | --- |
| `main.rs` | 二进制入口，调用 `lazydba_lib::run()` |
| `lib.rs` | 插件配置、托管状态初始化（`StoreState` / `SshTunnelManager` / `PoolManager` / `QueryManager`）、旧目录迁移、崩溃日志脱敏与全部 58 个 Tauri 命令注册 |
| `model.rs` | 核心数据模型（`DbKind` / `SshConfig` / `ConnectionConfig` / `SyncConfig` / `SqlHistoryEntry` / `AuditLogBucket` 等） |
| `store.rs` | 本地 SQLite 存储（`connections.db`）与 `ring` AES-256-GCM 加密（随机 256-bit 主密钥 + DPAPI/`0600` 保护，兼容 v2/v1 迁移）、连接/同步/分库审计日志 CRUD |
| `security.rs` | 审计日志/诊断/崩溃日志中的凭据与连接串自动脱敏、操作类型归类、路径安全过滤 |
| `groups.rs` | 连接分组管理（`connection_groups` 表 + 事务批量更新，保持密文密码原样） |
| `db_connect.rs` | 统一连接辅助层 + `PoolManager`（常驻连接池与 SSH 隧道缓存复用、空闲淘汰）+ `QueryManager`（查询取消） |
| `drivers_ext.rs` | 扩展数据库驱动：SQL Server（`tiberius`）、MongoDB（`mongodb`）、ClickHouse（`reqwest`）、DuckDB（本机 CLI 桥接） |
| `error_diag.rs` | 数据库与 SSH 连接错误 10 阶段统一诊断与细粒度分类 |
| `ssh.rs` | 纯 Rust `russh` SSH 隧道管理（密码/私钥认证、随机本地端口转发、TOFU `ssh_known_hosts.json` 主机指纹校验） |
| `conn.rs` | 连接连通性测试（`conn_test` / `conn_ssh_test`）与分层诊断 |
| `schema.rs` | 库/表/视图/Redis Key 列表、表结构详情、ER 图批量拉取、分页行预览与行内编辑、通用 SQL/Redis 执行、查询取消、CSV 导出 |
| `structure.rs` | 受控 `ALTER TABLE` / DDL / 表维护 / 新建数据库执行（PG/SQLite 事务原子提交，MySQL 逐条执行） |
| `sqlcheck.rs` | 基于 `sqlparser` 的离线 SQL 语法解析与行列号提取 |
| `export.rs` | 单表/全库流式 `.sql` 脚本导出与单表原生建表 DDL 读取 |
| `import.rs` | RFC-4180 CSV 事务分批导入（`db_import_csv`）与引号/注释/`$$` 感知的 `.sql` 脚本执行（`db_import_sql_file`） |
| `navicat.rs` | 纯 Rust Navicat `.ncx` XML 解析与密码解密（Navicat 11 Blowfish CBC / 12+ AES-128-CBC） |
| `sync.rs` + `sync/tests.rs` | 跨库表结构 + 数据同步引擎（并行 SQL 预览、外键拓扑排序、SHA-256 防过期指纹、只读目标拦截、取消、同步历史与单测） |
| `scheduler.rs` | 数据同步自动定时任务调度器（间隔/每天/每周/每月/单次，后台 10 秒轮询与事件推送） |

## 4. Tauri IPC 接口清单

### 4.1 Commands（共 58 个，注册于 `src-tauri/src/lib.rs`）

| 分类 | 命令列表 | 说明 |
| --- | --- | --- |
| 自检 | `greet` | 后端 IPC 连通性自检 |
| 连接管理 | `conn_list`, `conn_get`, `conn_upsert`, `conn_duplicate`, `conn_delete`, `conn_disconnect`, `conn_export_json`, `conn_import_json`, `navicat_import` | 连接 CRUD（返回脱敏占位符 `"********"`，凭据仅在 Rust 后端还原）、释放连接池、JSON 与 Navicat `.ncx` 导入导出 |
| 分组管理 | `group_list`, `group_save`, `group_rename`, `group_delete` | 连接分组维护（防重名、事务更新） |
| 连通诊断 | `conn_test`, `conn_ssh_test` | 分阶段数据库与 SSH 连通性测试 |
| Schema 与数据 | `db_databases`, `db_schema_tables`, `db_schema_er`, `db_table_info`, `db_table_ddl`, `db_table_rows`, `db_apply_row_changes` | 库/表/ER 图/DDL/分页数据预览与事务化行内增删改 |
| Redis 管理 | `redis_key_detail`, `redis_key_update`, `redis_key_delete` | Redis Key 结构化读取、编辑、TTL 更新与删除 |
| SQL 与 DDL | `db_execute`, `db_cancel_query`, `db_apply_structure`, `db_exec_ddl`, `db_table_maintenance`, `db_create_database`, `sql_check` | 通用 SQL/Redis 执行、查询取消、结构变更、受控 DDL、表维护、建库与离线语法检查 |
| 导入导出 | `db_export_csv`, `db_export_sql`, `db_import_csv`, `db_import_sql_file` | CSV / SQL 单表与全库流式导入导出 |
| 保存的查询与审计 | `saved_query_list`, `saved_query_upsert`, `saved_query_delete`, `sql_history_list`, `sql_history_add`, `sql_history_clear`, `audit_log_buckets`, `audit_log_export` | 常用查询模板与分库本地 JSONL 审计日志查询、清理和导出 |
| 跨库同步 | `sync_list`, `sync_upsert`, `sync_delete`, `sync_preview`, `sync_run`, `sync_cancel`, `sync_history_list`, `sync_history_clear` | 同步配置管理、并行 SQL 预览（SHA-256 指纹）、执行、取消与历史记录 |
| 定时同步 | `sync_schedule_list`, `sync_schedule_upsert`, `sync_schedule_toggle`, `sync_schedule_delete`, `sync_schedule_run_now` | 定时同步任务管理与立即运行 |

### 4.2 Events

- **`sync-preview-progress`**：由 `sync_preview` 逐表推送 `{ done, total, table }` 实时预览进度。
- **`sync-progress`**：由 `sync_run` 通过 Tauri `Emitter` 推送 `SyncProgressEvent`（`phase`: `"preflight" | "start" | "table" | "sql" | "table-done" | "done"`，含表/语句序号、截断 SQL、状态与跳过标记）。
- **`sync-schedule-updated`**：由 `scheduler.rs` 在定时同步任务开始、完成或失败时推送状态更新。

## 5. 本地存储、安全加密与分库审计机制

- **存储路径**：Tauri `app_data_dir()/connections.db`（由 `StoreState::open` 启动时自动创建，并支持从旧版目录无感迁移）。
- **核心表结构**：
  - `connections (id TEXT PRIMARY KEY, data TEXT NOT NULL, updated_at TEXT NOT NULL)`
  - `connection_groups (name TEXT PRIMARY KEY)`
  - `sync_configs (id TEXT PRIMARY KEY, data TEXT NOT NULL, updated_at TEXT NOT NULL)`
  - 另含同步历史、定时任务、常用查询与审计索引表。
- **密码加密与前端脱敏**（`store.rs` + `security.rs`）：
  - 算法：`ring` 的 **AES-256-GCM**，每次加密生成 12 字节随机 Nonce。
  - 主密钥保护：采用随机生成的 256-bit 主密钥（Windows 下由原生 **DPAPI** 绑定当前用户凭据加密落盘；macOS/Linux 设置 `0600` 仅当前用户可读权限），并向下兼容历史 v2/v1 密文迁移。
  - 前端零明文：`conn_list` / `conn_get` / `conn_upsert` / `conn_duplicate` 仅向 WebView 返回占位符 `"********"`，所有真实连接操作在 Rust 后端按连接 ID 透明还原凭据；更新连接时收到 `********` 自动保留原密文。
- **分库本地审计日志**：所有操作按连接/数据库写入 `<app_data_dir>/audit/<conn_id>/<database>.jsonl`（Unix `0600` 权限），落盘前自动脱敏连接串密码与 SQL/Redis 凭据字面量。
- **权限配置**（`src-tauri/capabilities/default.json`）：仅授予 `main` 窗口 `core:default`、`opener:default`、`dialog:default`、`fs:default`。

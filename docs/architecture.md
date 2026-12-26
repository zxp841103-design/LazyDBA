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
│           SshTunnelManager (TOFU) / QueryManager / SqliteState        │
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

| 文件 | 行数 | 职责 |
| --- | --- | --- |
| `src/main.tsx` | 10 | React 挂载入口 |
| `src/App.tsx` | ~3823 | 主应用组件：4 大视图（`connections` / `query` / `sync` / `sqllog`）、多连接 `TabState` 隔离、所有弹窗与业务编排 |
| `src/styles.css` | ~2898 | 全局样式表（布局、Tab 栏、表格、同步分栏、模态框等） |
| `src/services/backend.ts` | ~208 | 统一 Tauri `invoke` 与 `sync-progress` 事件订阅封装，纯浏览器下优雅降级 |
| `src/types/connection.ts` | ~76 | `DbKind`、`SshConfig`、`ConnectionConfig`、`ConnectionExportFile` 及默认端口/用户名辅助函数 |
| `src/types/sync.ts` | ~98 | `SyncMode`、`SyncConfig`、`SyncPreview`、`SyncTableResult`、`SyncReport` |
| `src/components/SqlEditor.tsx` | ~355 | SQL 编辑器：400ms 防抖语法检查、方言关键字/表名/当前表列名自动补全、框选 SQL 执行、`Ctrl/Cmd+Enter` |
| `src/components/TableStructureEditor.tsx` | ~510 | 可视化表结构编辑器：Navicat 风格四子标签（字段增删改 / 索引新建与删除 / 外键查看 / 完整 DDL 查看复制） |
| `src/components/TableDataEditor.tsx` | ~820 | 表数据预览与行内编辑组件：快捷 `WHERE` 筛选、可视化筛选向导、可切换每页行数、单元格详情/JSON 查看编辑、行右键复制为 INSERT/JSON/CSV 与复制行新增、CSV 导入/导出 |
| `src/components/QueryResultGrid.tsx` | ~225 | SQL 查询结果网格：结果内搜索过滤、双击/右键单元格详情与 JSON 格式化、复制或导出为 CSV / JSON / INSERT SQL |
| `src/components/CreateTableModal.tsx` | ~385 | 可视化新建表向导：支持 MySQL / PostgreSQL / SQLite 字段设计、主键/自增/默认值/注释与实时 `CREATE TABLE` SQL 预览 |
| `src/components/ErDiagramModal.tsx` | ~395 | 交互式 ER 关系图：批量加载当前库表结构与外键连线，支持节点拖拽、缩放、关联高亮、双击跳转与 SVG 导出 |
| `src/components/CellViewerModal.tsx` | ~150 | 单元格详情 / JSON 格式化查看与长文本编辑弹窗 |
| `src/components/SyncSchedulePanel.tsx` | ~470 | 数据同步自动定时任务面板与配置弹窗：支持固定间隔/每天/每周/每月/单次定时、启停开关、立即测试运行与风险授权 |
| `src/utils/sqlFormat.ts` | ~190 | 轻量 SQL 格式化器、EXPLAIN 构造器、JSON 检测格式化与 CSV/JSON/INSERT 导出工具 |
| `src/components/RedisKeyInspector.tsx` | ~325 | Redis Key 结构化查看与编辑组件：支持 String/Hash/List/Set/ZSet、TTL 读写、删除与只读拦截 |
| `src/components/RedisKeyTree.tsx` | ~105 | Redis Key 树形浏览器：按 `:` 命名空间分层折叠展示 Key 与类型标签 |
| `src/components/CommandPalette.tsx` | ~175 | 全局命令面板（`Cmd/Ctrl + K`）：快速搜索连接、当前库对象、切换视图与主题 |
| `src/components/SqlLogView.tsx` | ~105 | 持久化 SQL 命令日志视图：搜索过滤、清空与一键载入工作台编辑器 |

### 3.2 后端 (`src-tauri/src/`)

| 文件 | 行数 | 职责 |
| --- | --- | --- |
| `main.rs` | 6 | 二进制入口，调用 `lazydba_lib::run()` |
| `lib.rs` | ~185 | 注册插件、初始化托管状态（`StoreState` / `SqliteState` / `SshTunnelManager` / `PoolManager` / `QueryManager`）、注册全部 33 个 Tauri 命令 |
| `model.rs` | ~290 | 核心数据模型（`DbKind` / `SshConfig` / `ConnectionConfig` 含 `env`/`readOnly` / `ConnectionExportFile` / `SyncConfig` / `SqlHistoryEntry`） |
| `store.rs` | ~550 | 本地 SQLite 存储（`connections.db`）与 `ring` PBKDF2-HMAC-SHA256 + AES-256-GCM (v2, 兼容 v1) 密码加解密、连接/同步/SQL 历史 CRUD（含单测） |
| `groups.rs` | ~117 | 连接分组管理（`connection_groups` 表 + 事务批量更新连接所属分组，不破坏密文密码，含单测） |
| `db_connect.rs` | ~420 | 统一连接辅助层 + `PoolManager`（常驻连接池与 SSH 隧道缓存复用、空闲淘汰）+ `QueryManager`（活跃查询取消管理） |
| `error_diag.rs` | ~330 | 数据库与 SSH 连接错误统一诊断与细粒度分类（网络不通 / SSH 失败 / 用户名密码错 / 无权限 / 库不存在 / SSL 失败，含单测） |
| `scheduler.rs` | ~420 | 数据同步自动定时任务调度器（间隔/每天/每周/每月/单次，后台 10 秒轮询与事件推送，含单测） |
| `ssh.rs` | ~779 | 纯 Rust `russh` SSH 隧道管理（密码/私钥认证、本地随机端口转发、4 阶段错误分类前缀） |
| `conn.rs` | ~289 | 连接连通性测试（`conn_test` / `conn_ssh_test`），解析 `[stage]` 错误阶段前缀 |
| `db.rs` | ~89 | M1 遗留 SQLite 单连接打开与查询（`sqlite_open` / `sqlite_query`） |
| `schema.rs` | ~1407 | 数据库列表、表/视图/Redis Key 列表、表结构详情、分页行预览、通用 SQL/Redis 执行、CSV 导出 |
| `structure.rs` | ~57 | 执行 `ALTER TABLE` 结构变更（PG/SQLite 事务原子提交，MySQL 逐条执行，含单测） |
| `sqlcheck.rs` | ~51 | 基于 `sqlparser` 的离线 SQL 语法解析与行列号提取 |
| `export.rs` | ~335 | 单表/全库 `.sql` 脚本导出（MySQL `SHOW CREATE TABLE` / SQLite `sqlite_master` / PG `pg_catalog` 重建 + 批量 `INSERT`） |
| `import.rs` | ~360 | 数据导入：RFC-4180 CSV 事务分批导入（`db_import_csv`）+ 引号/注释/`$$` 感知的本地 `.sql` 脚本执行（`db_import_sql_file`），含单测 |
| `navicat.rs` | ~430 | 解析 Navicat `.ncx` XML 连接文件，支持 Navicat 11 (Blowfish CBC) 与 12+ (AES-128-CBC) 密码解密 |
| `sync.rs` + `sync/tests.rs` | ~1880 + 255 | 跨库表结构 + 数据同步引擎（类型映射、差异计算、SHA-256 预览指纹、只读目标拦截、表间优雅取消、持久化同步历史、离线单测） |

## 4. Tauri IPC 接口清单

### 4.1 Commands（共 28 个，注册于 `src-tauri/src/lib.rs`）

| 分类 | 命令名 | 参数 | 返回 | 说明 |
| --- | --- | --- | --- | --- |
| 自检 | `greet` | `name: String` | `String` | 后端连通性自检 |
| 连接管理 | `conn_list` | — | `ConnectionConfig[]` | 列出所有连接（返回解密后密码供运行使用） |
| 连接管理 | `conn_get` | `id: String` | `ConnectionConfig \| null` | 获取单个连接 |
| 连接管理 | `conn_upsert` | `cfg: ConnectionConfig` | `ConnectionConfig` | 新增/更新连接（密码加密落盘，`********` 保留旧密文） |
| 连接管理 | `conn_delete` | `id: String` | `void` | 删除连接 |
| 连接管理 | `conn_export_json` | — | `ConnectionExportFile` | 导出全部连接 JSON（密码脱敏为 `********`，`schema: 1`） |
| 连接管理 | `conn_import_json` | `json: String` | `number` | 导入连接 JSON（按 id 去重，过滤占位符密码） |
| 连接管理 | `navicat_import` | `content: String` | `ConnectionConfig[]` | 解析 `.ncx` XML 并解密密码返回连接列表 |
| 分组管理 | `group_list` | — | `string[]` | 列出并自动同步所有连接分组 |
| 分组管理 | `group_save` | `name: String, ids: Vec<String>` | `void` | 创建/保存分组并批量绑定连接 |
| 分组管理 | `group_rename` | `original: String, name: String` | `void` | 重命名分组（防重名、事务更新） |
| 分组管理 | `group_delete` | `name: String` | `void` | 删除分组（连接变为未分组） |
| 连通测试 | `conn_test` | `cfg: ConnectionConfig` | `ConnTestResult` | 真实测试数据库连接（含 SSH 隧道，测完释放隧道） |
| 连通测试 | `conn_ssh_test` | `cfg: ConnectionConfig` | `ConnTestResult` | 仅测试 SSH 连通性与认证（不建转发、不连库） |
| Schema 浏览 | `db_databases` | `cfg: ConnectionConfig` | `string[]` | 获取可访问数据库列表（MySQL/PG） |
| Schema 浏览 | `db_schema_tables` | `cfg: ConnectionConfig` | `TableInfo[]` | 获取表/视图列表（Redis 返回 Key 列表） |
| Schema 浏览 | `db_schema_er` | `cfg: ConnectionConfig` | `TableDetail[]` | 批量获取当前库非视图表的列、索引与外键（ER 图专用） |
| Schema 浏览 | `db_table_info` | `cfg: ConnectionConfig, table: String` | `TableDetail` | 获取列定义、主键/外键、索引信息 |
| Schema 浏览 | `db_table_ddl` | `cfg: ConnectionConfig, table: String` | `String` | 获取单表/视图完整原生建表 DDL（含索引） |
| Schema 浏览 | `db_table_rows` | `cfg, table, pageSize?, offset?, whereClause?, orderBy?, orderDir?` | `RowsResult` | 分页预览表数据（返回总行数与列定义） |
| SQL 与结构 | `db_execute` | `cfg: ConnectionConfig, sql: String` | `DbExecuteResult` | 通用 SQL / Redis 命令执行 |
| SQL 与结构 | `db_apply_structure` | `cfg: ConnectionConfig, statements: Vec<String>` | `void` | 执行 `ALTER TABLE` 结构变更 |
| SQL 与结构 | `db_exec_ddl` | `cfg: ConnectionConfig, statements: Vec<String>` | `void` | 执行受控 DDL（新建表、创建/删除索引等） |
| SQL 与结构 | `db_table_maintenance` | `cfg, action, table, newName?` | `String` | 执行表维护（清空表 / 删除表 / 重命名表） |
| SQL 与结构 | `db_create_database` | `cfg, name, charset?` | `String` | 新建数据库（MySQL / PostgreSQL） |
| 保存的查询 | `saved_query_list` / `saved_query_upsert` / `saved_query_delete` | `connId?` / `query` / `id` | `SavedQuery[]` | 持久化常用 SQL 查询管理（类似 Navicat Queries） |
| SQL 与结构 | `sql_check` | `kind: String, sql: String` | `SqlSyntaxIssue[]` | 离线 SQL 语法检查 |
| SQLite (M1) | `sqlite_open` | `path: String` | `String` | 打开全局单实例 SQLite 连接 |
| SQLite (M1) | `sqlite_query` | `sql: String` | `QueryResult` | 在全局 SQLite 连接上执行 SQL |
| 导出 | `db_export_csv` | `cfg, table, destPath` | `number` | 导出表数据为 CSV，返回导出行数 |
| 导出 | `db_export_sql` | `cfg, table \| null, opts, destPath` | `SqlExportResult` | 导出单表或全库 `.sql` 文件（跳过视图） |
| 数据同步 | `sync_list` | — | `SyncConfig[]` | 列出已保存同步配置 |
| 数据同步 | `sync_upsert` | `config: SyncConfig` | `SyncConfig` | 新增/更新同步配置（仅存连接 id，不存密码） |
| 数据同步 | `sync_delete` | `id: String` | `void` | 删除同步配置 |
| 数据同步 | `sync_preview` | `config: SyncConfig` | `SyncPreview[]` | 生成全部待执行 SQL、行数统计与 SHA-256 指纹 |
| 数据同步 | `sync_run` | `config, expectedPreview, confirmDestructive` | `SyncReport` | 校验预览指纹未过期后执行同步并推送进度事件 |
| 定时同步 | `sync_schedule_list` / `sync_schedule_upsert` / `sync_schedule_toggle` / `sync_schedule_delete` / `sync_schedule_run_now` | `schedule` / `id` / `enabled` | `SyncSchedule[]` / `SyncReport` | 数据同步自动定时任务管理与立即测试执行（后台每 10 秒轮询到期任务，推送 `sync-schedule-updated` 事件） |

### 4.2 Events

- **`sync-progress`**：由 `sync_run` 通过 Tauri `Emitter` 推送，payload 类型为 `SyncProgressEvent`：
  - `phase`: `"preflight" | "start" | "table" | "sql" | "table-done" | "done"`
  - 包含 `table`、`tableIndex`、`totalTables`、`sqlIndex`、`totalSqls`、`sql`（单行截断）、`ok`、`message`、`skipped`。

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

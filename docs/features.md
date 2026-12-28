# 核心功能与安全边界

[English](features.en.md) | **简体中文**

本文档梳理 LazyDBA（懒人DBA）已实现的核心业务能力、各数据库方言差异以及关键安全边界。

---

## 1. 连接管理、多引擎支持与分组

- **支持数据源（共 11 种）**：
  - **MySQL 兼容系**：MySQL（默认 3306）、MariaDB（默认 3306）、TiDB（默认 4000）、OceanBase（默认 2881）
  - **其他关系型**：PostgreSQL（默认 5432）、SQLite（本地文件路径或 `:memory:`）、SQL Server / MSSQL（默认 1433）
  - **NoSQL / 分析型**：Redis（默认 6379）、MongoDB（默认 27017）、ClickHouse（默认 8123 HTTP）、DuckDB（通过本机 `duckdb` CLI 桥接）
- **本地安全与凭据保护**：
  - 密码采用 `ring`（AES-256-GCM）+ 随机 256-bit 主密钥加密存储（Windows 由原生 DPAPI 保护，macOS/Linux 设置 `0600` 仅当前用户可读）；前端 WebView 永不接收明文密码（后端按连接 ID 透明还原）。
  - 支持五档 SSL/TLS 模式（`disable` / `prefer` / `require` / `verify-ca` / `verify-full`）、自定义 CA 根证书与客户端 mTLS 证书（MySQL 系 / PostgreSQL / ClickHouse / MongoDB）、Redis `rediss://` TLS，以及连接 URI 一键解析填充。
- **分组管理**：支持新建空分组、批量归组、重命名分组（防重名校验）、删除分组（成员自动归入未分组）；保留名称 `__ungrouped__` / `未分组` 不允许作为自定义分组名。
- **JSON 导入/导出**：导出带 `schema: 1` 版本号，数据库密码与 SSH 密码均脱敏为 `********`；导入时按 `id` 去重合并，并自动过滤占位符密码。
- **Navicat 导入（`.ncx`）**：支持解析 Navicat 导出的 XML 文件（MySQL / MariaDB / PostgreSQL / SQLite / Redis 等），使用纯 Rust（`aes` / `blowfish` / `cbc`，无需系统 OpenSSL）自动探测并解密 Navicat 12+（AES-128-CBC）与 Navicat 11（Blowfish CBC）密码及 SSH 配置。

---

## 2. SSH 隧道与精细化连接错误诊断

- **实现方式**：`russh` 纯 Rust 实现，客户端在 `127.0.0.1:<随机端口>` 建立本地监听，通过 SSH `direct-tcpip` 通道将流量转发至目标内网数据库，支持 IP/域名 DNS 解析、密码、私钥与跨平台本机 `ssh-agent` 认证（macOS/Linux `SSH_AUTH_SOCK` + Windows `\\.\pipe\openssh-ssh-agent`）（SQLite / DuckDB 不支持 SSH），并内置 **TOFU 主机公钥指纹校验**（`ssh_known_hosts.json`）防范 MITM 攻击。
- **细粒度错误诊断（`error_diag.rs` + `conn.rs` + `db_connect.rs`）**：无论是连接测试还是打开工作台，都会精确区分 10 类根因，返回中/英双语结论标签、上下文说明、排查建议与可折叠原始错误：

| `errorStage` | 含义 | 典型原因 |
| --- | --- | --- |
| `ssh_net` | SSH 网络不通 | SSH 主机 DNS 解析失败、TCP 超时、端口拒绝、VPN 未连 |
| `ssh_protocol` | SSH 协议握手失败 | 目标端口非 SSH 服务、协议协商超时、算法不兼容 |
| `ssh_auth` | SSH 认证失败 | SSH 密码错误、私钥文件不存在/格式错、passphrase 错、公钥未授权 |
| `ssh_tunnel` | SSH 隧道转发失败 | 跳板机到目标数据库不可达、或服务器关闭 `AllowTcpForwarding` |
| `db_net` | 数据库网络不通 | 直连或经隧道后 DNS 失败、端口拒绝、连接超时、防火墙拦截 |
| `db_tls` | SSL / TLS 握手失败 | 服务端未开启或强制要求 SSL、证书校验失败 |
| `db_auth` | 数据库用户名或密码错误 | MySQL `1045`/`1698`/`1251`、PG `28P01`/角色不存在、Redis `WRONGPASS`/`NOAUTH` |
| `db_permission` | 无访问权限 / 白名单被拒 | MySQL `1044`/`1130`、PG `42501`/`pg_hba.conf`、Redis `NOPERM`、SQLite 文件无权限 |
| `db_not_found` | 数据库或文件不存在 | MySQL `1049`、PG `3D000`、SQLite 文件不存在 |
| `database` | 其他数据库错误 | 保留原始错误码供排查 |

---

## 3. 多连接 Tab 工作台与数据库选择

- **多 Tab 隔离**：每个打开的连接对应独立 `TabState`（独立维护库列表、表列表、选中表、分页数据、SQL 文本与结果集）。
- **工作台数据库选择**：
  - 打开 MySQL / PostgreSQL 连接时，先调用 `db_databases` 获取可访问库列表（MySQL 过滤系统库，若无用户库则回退显示全部）。
  - 仅有一个库时自动进入；多个库时需在左侧「对象」区域显式选库后再加载表列表。未选库时禁止执行查询或导出全库 SQL。
  - 选库仅作用于当前工作台会话，不修改已保存连接配置；切换数据库会清空当前表、预览与查询结果，结构草稿按 `连接 + 数据库 + 表` 隔离保存。
  - PostgreSQL 使用连接配置中的库名读取目录，未填写时默认尝试 `postgres`。
  - SQLite 与 Redis 保持直接打开模式。

---

## 4. CodeMirror 6 SQL 编辑器、多结果集与分库审计日志

- **CodeMirror 6 编辑器**：支持浅/深双主题 SQL 语法高亮、多表 `FROM`/`JOIN` 别名字段智能补全、基于 `sqlparser` 的实时内联语法错误波浪线，以及多语句顺序执行分标签展示结果集。
- **服务端真实取消与大结果集保护**：支持默认 5,000 行流式读取上限（可调，防 OOM）与截断提示；取消或超时时自动向服务端发送 MySQL `KILL QUERY` / PostgreSQL `pg_cancel_backend` / SQLite `InterruptHandle`。
- **实时活动会话监控（`ProcessListModal` + `activity.rs`）**：支持 MySQL 兼容系 `SHOW FULL PROCESSLIST` 与 PostgreSQL `pg_stat_activity` 自动刷新、慢查询高亮筛选及带只读拦截与审计日志的一键取消查询 / 终止会话。
- **快捷键与分库审计日志**：`Ctrl/Cmd + Enter` 执行当前 SQL；所有查询、写入、DDL、导入、导出与同步操作均按「连接 / 数据库」分桶存储至 SQLite 及 `<app_data_dir>/audit/<conn_id>/<database>.jsonl`（Unix `0600` 权限），自动脱敏连接串密码与凭据字面量，支持按库/操作类型筛选、导出 JSONL/CSV 与单库清理。

---

## 5. 表结构编辑（`TableStructureEditor` + `structure.rs`）

- **交互流程**：编辑草稿（新增/删除/重命名字段、修改默认值、草稿撤销）→ 点击「预览并保存」→ 弹窗检查生成的 `ALTER TABLE` SQL 并勾选风险确认 → 执行并刷新结构与数据预览。
- **后端约束**：`db_apply_structure` 强制校验非空且所有语句以 `ALTER TABLE ` 开头。
- **方言差异**：

| 数据库 | 支持操作 | 事务保障 | 限制 |
| --- | --- | --- | --- |
| **PostgreSQL** | 新增/删除/重命名字段、修改类型、可空、默认值 | 事务原子提交，失败回滚 | 类型转换或约束不兼容时由库拒绝 |
| **MySQL** | 新增/删除/重命名字段、修改默认值 | DDL 逐条执行（可能隐式提交），失败后强制要求刷新再编辑 | 已有字段类型与可空只读（避免覆盖注释/排序规则/生成列） |
| **SQLite** | 新增/删除/重命名字段 | 开启 `PRAGMA foreign_keys = ON` 并在事务中原子执行 | 已有字段类型、可空和默认值只读；删列受约束依赖限制 |
| **Redis / 视图** | 只读 | — | 不支持结构编辑 |

- 通用限制：不允许删除主键列；不支持索引/外键可视化编辑；默认值须按 SQL 表达式填写（如 `0`、`'text'`、`CURRENT_TIMESTAMP`），清空表示移除默认值。

---

## 6. 数据导出（CSV / SQL）

- **CSV 导出（`db_export_csv`）**：导出单表数据到本地文件。
- **SQL 脚本导出（`db_export_sql`）**：
  - 支持单表或全库导出（全库按外键拓扑排序并自动补导视图与延迟外键约束），不支持 Redis。
  - 可选 `includeStructure`（DDL + 索引 + 视图）、`includeData`（按 2,000 行/页流式分页导出 `INSERT`，无 10 万行截断；PostgreSQL 采用文本协议无损兼容数组/ENUM/`bytea`）、`includeDrop`（`DROP TABLE/VIEW IF EXISTS`）。
  - DDL 来源：MySQL 用 `SHOW CREATE TABLE`，SQLite 读 `sqlite_master`，PostgreSQL 通过 `pg_catalog` 重建（含主键/唯一约束、索引、identity 与延迟挂载外键）。

---

## 7. 跨库数据同步：安全边界与限制（`sync.rs`）

当前定位为**受控维护窗口内的小中型表迁移/对齐工具**（支持 MySQL / PostgreSQL / SQLite 互同步，不支持 Redis），**不是**在线 CDC 或整库备份恢复工具。

### 7.1 已落实的安全保护

| 保护机制 | 具体实现 |
| --- | --- |
| **配置校验** | 拒绝无效 `syncMode`、空表列表、同地址同库自同步、同文件 SQLite 自同步、多源表映射同一目标表 |
| **规模分级与流式同步** | ≤100,000 行采用内存全量比对与完整 SQL 预览；超过 100,000 行的有主键表自动切入 **Keyset 主键游标流式同步**（8 MiB 字节级内存预算，支持单/复合主键）；无主键大表仍安全阻断，杜绝静默截断 |
| **预览与指纹防过期** | 必须先执行 `sync_preview` 确认变更统计与 SQL；`sync_run` 执行前复用连接池重新计算每表结构、完整数据 SHA-256 指纹与 SQL，任一变化即整批拒绝写入 |
| **危险操作二次确认** | 清空目标（`truncateTarget`）、删除多余行（`deleteExtra`）、删除多余列（`dropExtraColumns`）及结构变更需前端显式传入 `confirmDestructive: true` |
| **主键与匹配安全** | 复合主键使用保留类型的数组序列化；缺失、NULL、重复匹配键拒绝执行；目标表已有数据且无主键时禁止隐式追加 |
| **全量替换语义** | 开启 `truncateTarget` 时清空后强制全量插入（不受 `insertNew=false` 影响）；源表为空时明确提示将清空目标 |
| **事务与引擎约束** | PostgreSQL / SQLite 按表事务（SQLite 启用外键检查）；MySQL 要求已有目标表为 InnoDB，新建表显式指定 InnoDB，DML 按表事务 |
| **并发与失败控制** | 进程级 `SYNC_RUNNING` 原子锁禁止并发启动；首张表失败后立即停止后续表，报告区分成功/失败/未执行/跳过，不自动重试 |
| **无损类型优先** | 解码失败不以 `NULL` 兜底；明确拒绝不支持的二进制/位串类型；保留同引擎完整列类型与跨引擎显式 `DECIMAL` 精度 |

### 7.2 已知限制（设计边界）

- **非跨表原子事务**：已成功的表不会因后续表失败而回滚；MySQL DDL 存在隐式提交，失败后需人工核对。
- **非一致性快照**：预检与执行之间存在并发写入窗口，应在停写维护窗口使用。
- **非完整结构克隆**：不完整迁移默认值、索引、外键、触发器、自增/identity、生成列；PG 目标固定写入 `public` schema。
- **大表流式同步边界**：超过 10 万行的有主键表自动采用 Keyset 游标流式比对与 8 MiB 字节预算分块提交（预览仅展示前 120 条示例 SQL，执行阶段流式写入全量数据并在块间支持取消）；无主键大表无法使用 Keyset 游标仍会被安全阻断。
- **已补齐的任务生命周期能力**：支持运行中表间优雅取消（`sync_cancel`）、元数据级同步历史持久化（`sync_history`）、针对失败/未执行表的一键重跑（强制重新预览与指纹校验），以及**定时自动同步任务（`scheduler.rs`）**（支持固定间隔分钟、每天、每周多选星期、每月指定日、单次定时 5 种周期，应用运行期间后台每 10 秒轮询触发，复用全部只读/自同步/10 万行上限与风险授权保护，执行结果自动归档历史并实时推送前端）；目标连接处于只读模式时自动禁止同步。

---

## 8. 近期新增增强能力汇总

- **连接池常驻复用 & 断线自动淘汰**：`PoolManager` 按 `(id, kind, database)` 与配置指纹复用 MySQL/PostgreSQL 连接池及 SSH 隧道，空闲 10 分钟淘汰，关闭 Tab/编辑/删除/断线时自动释放。
- **生产安全保护**：支持 `env`（`dev`/`test`/`prod`）色标与 `readOnly` 只读模式；后端在 SQL 执行、结构编辑、行内编辑、CSV/SQL 导入、Redis 编辑/删除及数据同步目标 6 条链路强制拦截只读写入；前端提供逐条语句的高危 SQL 二次确认。
- **表数据筛选排序、行内 CRUD 与导入闭环**：支持安全 `WHERE` 筛选与列头排序、有主键表事务化行内增删改（SQL 预览确认）、RFC-4180 CSV 事务导入与本地 `.sql` 脚本文件执行。
- **Redis 专项增强**：使用非阻塞 `SCAN` 替代 `KEYS`，提供 `:` 命名空间树形折叠、String/Hash/List/Set/ZSet 结构化查看与编辑、TTL 设置与 Key 删除。
- **桌面效率与发布流水线**：提供 `Cmd/Ctrl + K` 全局命令面板、浅色/深色主题切换（`localStorage` 持久化）、SQL 历史持久化与一键载入编辑器，以及 `.github/workflows/ci.yml` 与 `release.yml` 三端自动构建工作流。
- **Navicat 深度工作台能力**：
  - **多查询标签 & 保存的查询**：每个连接 Tab 内支持新建多个独立 SQL 查询子标签，支持本地 SQLite 持久化保存常用查询（连接专属或全局模板）、一键 SQL 格式化与 `EXPLAIN` 执行计划。
  - **可视化建表 & 索引/外键/DDL 管理**：支持跨 MySQL / PostgreSQL / SQLite 的「新建表」设计向导、「新建数据库」、表结构「字段 / 索引 / 外键 / DDL」四子标签（支持新建/删除索引与一键复制/载入建表 DDL）。
  - **数据网格与查询结果升级**：提供 Navicat 风格可视化筛选向导、可切换每页行数（50~1000）、单元格详情/JSON 格式化查看与编辑弹窗、行右键复制为 `INSERT SQL` / `JSON` / `CSV` / 复制行新增，以及查询结果内搜索与多格式导出。
  - **ER 关系图 & 对象完整右键**：支持一键生成当前库交互式 ER 图（拖拽节点、缩放、高亮关联、导出 SVG）；表右键支持打开表、设计表、查看 DDL、快速查询、重命名、清空表、删除表；连接支持一键复制及 SQLite/SSH 私钥文件选择器。

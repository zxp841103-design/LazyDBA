# Changelog / 更新日志

All notable changes to **LazyDBA (懒人DBA)** are documented in this file.  
本文档记录 **LazyDBA（懒人DBA）** 的重要版本变更。

---

## [Unreleased]

### Added / 新增
- **CodeMirror 6 SQL Editor & Multi-Result Sets / CodeMirror 6 编辑器与多结果集**：Upgraded the SQL editor to CodeMirror 6 with light/dark syntax highlighting, multi-table `FROM`/`JOIN` alias column autocomplete, live inline syntax diagnostics, and sequential multi-statement execution returning per-statement result tabs. / SQL 编辑器升级为 CodeMirror 6，支持浅/深双主题语法高亮、多表 `FROM`/`JOIN` 别名字段智能补全、实时内联语法错误波浪线，以及多语句顺序执行分标签展示结果集。
- **True Server-Side Query Cancellation & Row Cap Guard / 服务端真实查询取消与大结果集保护**：Wired MySQL `KILL QUERY`, PostgreSQL `pg_cancel_backend`, and SQLite `InterruptHandle` into query cancellation and timeouts; added streaming query reads with a configurable row cap (default 5,000) and truncation banner to prevent OOM. / 查询取消与超时改为向数据库服务端下发真实取消指令（MySQL `KILL QUERY` / PostgreSQL `pg_cancel_backend` / SQLite `InterruptHandle`），并新增流式查询默认行数上限保护（默认 5,000 行，可调）与截断提示。
- **URI Parser, Custom CA/mTLS & `ssh-agent` / 连接 URI 一键解析、自定义 CA/mTLS 与 `ssh-agent`**：Added one-click connection URI parsing (`postgres://`, `mysql://`, `redis://`, `mongodb://`, `mssql://`, `clickhouse://`, `sqlite://`, etc.), custom CA root & client mTLS PEM certificates (`sslCaPath`/`sslCertPath`/`sslKeyPath`), and local `ssh-agent` (`SSH_AUTH_SOCK`) tunnel authentication. / 新增连接字符串一键解析填充、自定义 CA 根证书与客户端 mTLS 证书路径配置，以及本机 `ssh-agent` 隧道认证。
- **Real-Time Server Activity & Processlist / 实时活动会话监控与一键 Kill**：Added live session monitoring (`SHOW FULL PROCESSLIST` / `pg_stat_activity`) with auto-refresh, slow-query highlighting, filtering, and guarded cancel-query / terminate-session actions (read-only protected & audit logged). / 新增实时活动会话监控弹窗，支持自动刷新、慢查询高亮、筛选，以及带只读拦截和审计记录的一键取消查询 / 终止会话。
- **Large-Table Keyset Streaming Sync / 大表 Keyset 主键游标流式同步**：Automatically switches tables over 100,000 rows (with single or composite PK) into keyset-paginated streaming diff & chunked execution governed by an 8 MiB byte-level memory budget. / 超过 10 万行的有主键大表自动切换为 Keyset 主键游标流式比对与分块写入（支持单/复合主键），按 8 MiB 字节级内存预算自适应调节页大小与刷盘批次。
- **Auto-Updater & Signing Pipeline / 应用内更新检查与签名发布链路**：Integrated `tauri-plugin-updater` + `tauri-plugin-process`, added an in-app update modal (with GitHub Releases fallback for unsigned builds), and wired optional updater signing (`latest.json`), Windows Authenticode, and macOS Developer ID notarization into `release.yml`. / 集成 `tauri-plugin-updater` 与 `tauri-plugin-process`，新增应用内更新检查弹窗，并在 Release 工作流中接入可选签名更新与双端代码签名公证。
- **Expanded mTLS, Redis TLS, Windows `ssh-agent` & Bilingual Diagnostics / 扩展 mTLS、Windows `ssh-agent` 与全量双语诊断**：Extended custom CA / mTLS support to ClickHouse and MongoDB, added `rediss://` TLS for Redis, implemented Windows OpenSSH Named Pipe (`\\.\pipe\openssh-ssh-agent`) authentication, and localized backend connection diagnostics and URI parser errors in EN/ZH. / 将自定义 CA / mTLS 扩展至 ClickHouse 与 MongoDB，新增 Redis `rediss://` TLS 与 Windows 原生 OpenSSH Agent 管道认证，并补全后端 10 阶段连接诊断与 URI 解析器的英文翻译。

---

## [0.1.0] - 2026-12-27

First public open-source release of **LazyDBA (懒人DBA)**. / **LazyDBA（懒人DBA）** 首个公开发行版本。

### Added / 新增
- **11 Database Engines / 累计支持 11 种数据库**：MySQL, MariaDB, TiDB, OceanBase, PostgreSQL, SQLite, Redis, SQL Server (MSSQL), MongoDB, ClickHouse, and DuckDB (CLI bridge). / 支持 MySQL、MariaDB、TiDB、OceanBase、PostgreSQL、SQLite、Redis、SQL Server (MSSQL)、MongoDB、ClickHouse、DuckDB（CLI 桥接）。
- **Connection Management & Migration / 连接管理与迁移**：Connection grouping, duplication, environment badges (`PROD` / `TEST` / `DEV`), read-only mode, staged connection diagnostics, JSON import/export (redacted by default), and **Navicat `.ncx` import** (pure Rust crypto, zero OpenSSL dependency). / 支持连接分组、复制、环境标签、只读模式、10 阶段连接诊断、JSON 脱敏导入导出与纯 Rust **Navicat `.ncx` 导入**（无需系统 OpenSSL）。
- **SSH Tunnel & Security Hardening / SSH 隧道与安全架构**：Pure-Rust `russh` SSH tunneling with password/key auth and **TOFU host key fingerprint verification** (`ssh_known_hosts.json`); local AES-256-GCM credential encryption with 256-bit random master key (Windows DPAPI / Unix `0600`), masked frontend IPC (secrets resolved server-side in Rust), and 5 SSL/TLS verification modes (`disable` / `prefer` / `require` / `verify-ca` / `verify-full`). / 纯 Rust SSH 隧道与 TOFU 主机指纹校验；AES-256-GCM + 随机主密钥加密（DPAPI/`0600`）、前端零明文与五档 SSL/TLS 模式。
- **Multi-Tab Visual Workbench / 多标签可视化工作台**：Auto-select configured database, resizable sidebar & SQL editor panels, light & unified dark themes, EN/ZH switcher, multi-query subtabs, SQL autocomplete/format/syntax check/`EXPLAIN`, saved queries, command palette (`Ctrl/Cmd + K`), paginated data browser with inline transactional edits, visual table structure editor, table creation wizard, interactive ER diagram, Redis key tree inspector, and streaming SQL/CSV import & export. / 多连接工作台、可调分隔布局、浅/深双主题、中英切换、SQL 编辑器、数据分页与行内编辑、可视化建表与表结构编辑、ER 图、Redis Key 树形管理及流式 SQL/CSV 导入导出。
- **Per-Database Audit Logs / 分库本地审计日志**：Per-connection & per-database audit logging (`SQLite` + `<app_data_dir>/audit/<conn>/<db>.jsonl`) with automatic secret redaction, action filtering, JSONL/CSV export, and per-database cleanup. / 分库本地审计日志与自动脱敏，支持筛选、导出 JSONL/CSV 与单库清理。
- **Cross-Database Sync & Scheduler / 跨库同步与定时任务**：Structure & data sync across MySQL-compatible / PostgreSQL / SQLite with fast parallel SQL preview, FK topological ordering, SHA-256 staleness verification, 100k-row safety cap, cancellation, history, and scheduled sync tasks. / 支持结构/数据跨库同步、并行预览、外键拓扑排序、SHA-256 防过期校验、取消、历史与定时任务。
- **CLI Installation & Bilingual Docs / 命令行安装与完整双语文档**：One-line macOS & Ubuntu installer (`scripts/install.sh`), macOS Homebrew Cask (`Casks/lazydba.rb`), automated CI/Release pipelines with `SHA256SUMS-*.txt`, and complete English + Simplified Chinese documentation. / 跨平台一键安装脚本、Homebrew Cask、自动 CI/Release 与完整中英双语文档。

### Fixed / 修复
- Fixed PostgreSQL `attidentity` and catalog `name` column decoding during full SQL export. / 修复 PostgreSQL 全库导出时的字段类型兼容问题。
- Prevented UTF-8 character-boundary panics in audit SQL sanitizer and `WHERE` filter parser. / 修复审计 SQL 脱敏与 `WHERE` 筛选解析中的多字节 UTF-8 切片边界问题。
- Fixed sync target table list collapsing under flex layout and loading race conditions. / 修复同步配置编辑页目标表列表折叠及加载竞态问题。
- Fixed Windows SQLite export path validation mismatch caused by `canonicalize` UNC prefixes. / 修复 Windows 下 SQLite 导出路径校验的 UNC 前缀不一致问题。
- Removed legacy M1 `sqlite_open`/`sqlite_query` commands and unused `zustand` dependency, and hardened CI/Release workflows. / 移除遗留 M1 命令与未使用依赖，加固 CI/Release 工作流。

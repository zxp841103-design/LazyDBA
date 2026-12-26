# Changelog / 更新日志

All notable changes to **LazyDBA (懒人DBA)** are documented in this file.  
本文档记录 **LazyDBA（懒人DBA）** 的重要版本变更。

---

## [Unreleased]

### Added / 新增
- **CLI Installation (macOS & Ubuntu) / 命令行一键安装**：Added `scripts/install.sh` (auto-detects macOS/Linux & arm64/x64, SHA-256 verification, `.dmg` / `.deb` / `.AppImage` support, `--dry-run`, `--uninstall`), Homebrew Cask formula (`Casks/lazydba.rb`), and automatic `SHA256SUMS-*.txt` release asset publishing. / 新增跨平台一键安装脚本 `scripts/install.sh`、macOS Homebrew Cask（`Casks/lazydba.rb`）以及 Release 自动附带 `SHA256SUMS-*.txt` 校验文件。
- **Bilingual Documentation / 完整中英双语文档**：Added full English and Simplified Chinese coverage across all root, GitHub template, and `docs/` documents. / 补全所有根目录文档、GitHub 模板及 `docs/` 技术文档的中英双语版本。
- **LazyDBA Rebrand / 正式品牌命名**：Officially named **LazyDBA (懒人DBA)** with updated UI branding, installer identifiers (`com.lazydba.desktop`), docs, and seamless migration from legacy local data directories. / 项目正式命名为 **LazyDBA（懒人DBA）**，同步更新 UI 品牌、安装包标识、文档及旧版数据目录自动无感迁移。
- **11 Database Engines / 累计支持 11 种数据库**：Added drivers for **MariaDB, TiDB, OceanBase, SQL Server (MSSQL), MongoDB, ClickHouse, and DuckDB** (CLI bridge) alongside MySQL, PostgreSQL, SQLite, and Redis. / 新增 **MariaDB、TiDB、OceanBase、SQL Server (MSSQL)、MongoDB、ClickHouse、DuckDB** 支持（累计 11 种数据库）。
- **Per-Database Audit Logs / 分库本地审计日志**：Per-connection & per-database audit logging (`SQLite` + `<app_data_dir>/audit/<conn>/<db>.jsonl`) with action filtering, JSONL/CSV export, and per-database cleanup. / 新增分库本地审计日志，支持按连接/数据库与操作类型筛选、导出 JSONL/CSV 及单库清理。
- **Granular SSL/TLS Modes / 细粒度 SSL/TLS 校验**：Added 5 TLS modes (`disable`, `prefer`, `require`, `verify-ca`, `verify-full`). / 新增五档 SSL/TLS 校验模式。
- **Workbench & Sync Productivity / 工作台与同步增强**：One-click sync config duplication, draggable persistent dividers for the sidebar and SQL editor (double-click to reset), and live SQL preview progress reporting. / 支持同步配置一键复制、侧栏与 SQL 编辑区分隔线拖动调节与记忆（双击复位）、SQL 预览实时进度反馈。

### Changed / 变更
- **Security Hardening / 安全架构加固**：Credentials are encrypted with a 256-bit random master key (Windows DPAPI / Unix `0600`) and never returned in plaintext to WebView JS; audit logs, diagnostics, and crash logs automatically redact secrets and connection-string passwords. / 凭据改用随机 256-bit 主密钥（Windows DPAPI / Unix `0600`）加密且明文永不返回前端 WebView；审计日志、错误诊断与崩溃日志自动脱敏凭据。
- **Unified Dark Mode / 深色模式优化**：Redesigned dark theme palette for consistent multi-layer surfaces and text contrast. / 全面优化夜间模式配色体系，统一多层级深色界面与文字对比度。
- **Faster Parallel Sync Preview / 同步预览性能提升**：Reuses warm connection pools, batch-loads schemas, fetches source/target rows concurrently across tables, and decodes columns by type. / 复用热连接池、批量预加载表结构、多表与源/目标并发拉取与按列类型快速解码。
- **Default Database Auto-Selection / 默认库自动选中**：Automatically selects the configured default database on MySQL/PostgreSQL connect. / 连接 MySQL / PostgreSQL 成功后自动选中配置中的默认数据库。
- **100% Pure Rust Crypto / 零 OpenSSL 依赖**：Replaced `openssl` with pure Rust (`aes` / `blowfish` / `cbc`) for Navicat `.ncx` decryption, removing system OpenSSL build dependencies. / 使用纯 Rust 实现 Navicat `.ncx` 解密，彻底消除跨平台系统 OpenSSL 依赖。
- **Cleaner Top Bar / 顶栏精简**：Removed redundant `Tauri 壳` label from the desktop top bar. / 桌面端顶部栏移除冗余提示文案。

### Fixed / 修复
- Fixed target table list collapsing under flex layout and loading race conditions in the sync configuration editor. / 修复同步配置编辑页中目标表结构列表在多表场景下被 Flex 压缩折叠及加载竞态问题。
- Fixed Windows SQLite export path validation mismatch caused by `canonicalize` UNC prefixes. / 修复 Windows 平台下 SQLite 导出路径安全校验（`canonicalize` 前缀不一致）问题。

---

## [0.1.0] - 2026-08-21

### Added / 新增
- Initial release supporting **MySQL, PostgreSQL, SQLite, and Redis** connection management, grouping, read-only mode, and environment badges (`PROD` / `TEST` / `DEV`). / 首个版本，支持 MySQL / PostgreSQL / SQLite / Redis 连接管理、分组、只读模式与环境标签。
- Local encrypted credential storage, JSON connection import/export, and Navicat `.ncx` import. / 本机加密存储连接凭证、JSON 连接导入/导出与 Navicat `.ncx` 导入。
- Pure-Rust SSH tunneling (password & private key auth) with staged connection diagnostics. / 纯 Rust SSH 隧道与分阶段连接诊断。
- Multi-tab workbench: multi-query subtabs, SQL formatting/syntax check/`EXPLAIN`, paginated data browser with inline editing, visual table structure editor, ER diagram, and command palette (`Ctrl/Cmd + K`). / 多连接多查询工作台、SQL 格式化/语法检查/执行计划、数据分页与行内编辑、可视化表结构编辑、ER 图与命令面板。
- Cross-database structure & data sync with SQL preview, SHA-256 staleness verification, per-table transactions, cancellation, history, and scheduled sync tasks. / 跨库表结构与数据同步（预览确认、SHA-256 防过期校验、按表事务、取消、历史记录与定时同步）。
- SQL / CSV import & export and SQL execution logging. / SQL / CSV 导入导出与执行日志记录。

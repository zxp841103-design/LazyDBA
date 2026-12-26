# LazyDBA（懒人DBA）路线图

[English](ROADMAP.md) | **简体中文**

本文档记录 LazyDBA（懒人DBA）已完成的核心里程碑与后续演进计划。

## 已完成（v0.1.x）

- **多数据库支持（11 种引擎）**：MySQL、MariaDB、TiDB、OceanBase、PostgreSQL、SQLite、Redis、SQL Server (MSSQL)、MongoDB、ClickHouse 与 DuckDB（基于本机 CLI 桥接）。
- **安全与凭据保护**：本地加密凭据存储（`ring` AES-256-GCM + Windows DPAPI / Unix `0600` 随机 256-bit 主密钥）、前端零明文密码（Rust 后端透明还原）、五档 SSL/TLS 校验模式（`disable` / `prefer` / `require` / `verify-ca` / `verify-full`）、分库本地 JSONL 审计日志与自动脱敏、环境标签（`PROD` / `TEST` / `DEV`）、只读模式保护、高危 SQL 二次确认，以及内置 TOFU 主机公钥指纹校验的纯 Rust SSH 隧道。
- **可视化工作台**：多连接 Tab、自动选中默认数据库、侧栏与 SQL 编辑区可拖动记忆布局、浅色/统一深色双主题、中英切换、多查询子标签、SQL 自动补全/格式化/离线语法检查/`EXPLAIN`、常用查询收藏与全局命令面板（`Ctrl/Cmd + K`）。
- **数据与表结构**：分页数据浏览、可视化筛选向导、事务化行内编辑、单元格详情查看器、可视化表结构编辑、新建表向导、交互式 ER 图、全库 SQL / CSV 导入导出、纯 Rust Navicat `.ncx` 导入（零 OpenSSL 依赖）。
- **跨库同步**：支持 MySQL 兼容系 / PostgreSQL / SQLite 之间的表结构与数据同步、外键拓扑排序、高性能并行 SQL 预览与 SHA-256 防过期校验、同步配置一键复制、运行中取消、历史记录、失败表重试与定时自动同步任务。
- **命令行安装与双语文档**：提供 macOS & Ubuntu 一键安装脚本（`scripts/install.sh`）、macOS Homebrew Cask（`Casks/lazydba.rb`）与完整中英双语文档体系。

## 后续计划

- **自定义 CA 与客户端证书**：在连接配置中支持自定义 CA 证书路径及 mTLS 客户端证书认证。
- **大表流式同步**：针对超过 10 万行的大表引入基于主键游标（Keyset）的分页流式同步与字节级内存预算控制。
- **自动更新与代码签名发布**：集成 `tauri-plugin-updater`，并为 Windows / macOS 安装包接入正式代码签名与公证。
- **全量界面国际化**：完成所有弹窗、提示与连接诊断文案的中英双语全覆盖。

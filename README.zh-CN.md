# DB Connector

[English](README.md) | **简体中文**

一个轻量、快速、跨平台的开源桌面数据库客户端，基于 **Tauri 2 + Rust + React + TypeScript** 构建。支持 **MySQL / MariaDB / TiDB / OceanBase / PostgreSQL / SQLite / Redis / SQL Server (MSSQL) / MongoDB / ClickHouse / DuckDB**，内置 SSH 隧道、可视化表结构编辑、分库本地审计日志、SQL 工作台与跨库结构/数据同步。

![License: MIT](https://img.shields.io/badge/License-MIT-0f6e56.svg)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-blue.svg)
![Tauri](https://img.shields.io/badge/Tauri-2.x-24C8DB.svg)
![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange.svg)

---

## 核心特性

### 多数据库与连接管理
- **支持引擎（共 11 种）**：MySQL、MariaDB、TiDB、OceanBase、PostgreSQL、SQLite、Redis、SQL Server (MSSQL)、MongoDB、ClickHouse、DuckDB（基于本机 `duckdb` CLI 桥接，免 C++ 编译膨胀）。
- **SSH 隧道与防 MITM**：内置纯 Rust SSH 隧道（`russh`），支持密码与私钥认证，并内置 **TOFU 主机公钥指纹校验**（`ssh_known_hosts.json`），主机密钥变更自动告警拦截。
- **本机优先数据安全**：
  - 凭证采用随机 256-bit 主密钥 + AES-256-GCM（`ring`）加密落盘（Windows 下通过 **原生 DPAPI** 绑定当前用户凭据保护，macOS/Linux 设置 `0600` 仅当前用户可读），且**明文密码永不返回至前端 WebView 内存**（后端按连接 ID 透明还原）；
  - 支持细粒度 SSL/TLS 校验模式（`disable` / `prefer` / `require` / `verify-ca` / `verify-full`）；
  - 审计日志、错误诊断与崩溃日志均自动脱敏连接串密码与 SQL/Redis 凭据字面量；
  - 支持连接分组、后端安全复制、`PROD` / `TEST` / `DEV` 环境标签与只读模式保护；
  - 分阶段连接诊断（网络 / SSH / 认证 / TLS / 权限 / 库不存在）与排查建议；
  - 支持 JSON 连接配置导入/导出（默认脱敏密码）及 **Navicat `.ncx` 导入**（完整保留 SSH 密码/私钥/Passphrase，纯 Rust 解密，无需系统 OpenSSL）。

### 可视化工作台
- **多连接 Tab 与可调布局**：连接成功后自动选中配置中的默认数据库；支持侧栏与 SQL 编辑区自由拖动调节尺寸并记忆偏好，内置浅色 / 统一深色双主题与中英切换。
- **SQL 编辑器**：多查询子标签、表名/列名自动补全、SQL 格式化、语法检查、执行计划（`EXPLAIN`）、选中执行、查询取消与常用查询收藏。
- **数据浏览与表结构**：分页浏览、条件筛选向导、排序、行内编辑事务提交、单元格查看器、可视化表结构编辑、新建表向导、ER 图与 Redis Key 树形管理。
- **全局命令面板与分库本地审计日志**：`Ctrl / Cmd + K` 快速跳转；所有查询、写入、DDL、导入、导出与同步操作按「连接 / 数据库」分库落盘至 `<app_data_dir>/audit/<conn>/<db>.jsonl`，支持按库与操作类型筛选、导出 JSONL/CSV 及单库清理。

### 跨库表结构与数据同步
- 支持 MySQL / PostgreSQL / SQLite 之间的「仅结构」「仅数据」「结构 + 数据」同步，支持一键复制同步配置与定时自动同步任务。
- **高性能并行 SQL 预览**：复用热连接池、批量预加载表结构、多表与源/目标数据并发拉取，带实时进度反馈。
- **安全边界**：拒绝自同步与只读目标、单表上限 100,000 行不静默截断、执行前重算结构与完整数据 SHA-256 指纹、破坏性操作强制二次确认、按表事务（MySQL 强制 InnoDB）。

---

## 技术栈

| 层级 | 技术 | 说明 |
| --- | --- | --- |
| 桌面框架 | **Tauri 2** | 轻量原生壳、窗口与系统对话框（安装包约 5~9 MB） |
| 后端 | **Rust** + **Tokio** | 异步高性能后端，无 JVM / Electron 内存开销 |
| 数据库驱动 | **sqlx** + **rusqlite** + **redis** + **tiberius** + **mongodb** + **reqwest** | 纯 Rust 覆盖 11 种主流数据库（DuckDB 通过本机 CLI 桥接） |
| 加密与隧道 | **russh** + **ring** + **aes** / **blowfish** / **cbc** | 100% 纯 Rust 密码学，**无需系统 OpenSSL** |
| SQL 解析 | **sqlparser** | 本地语法检查与高危 SQL 识别 |
| 前端 | **React 18 + TypeScript + Vite** | 轻量自研组件与深/浅双主题（`lucide-react`） |

---

## 快速开始

### 前置依赖
- **Node.js** ≥ 22（支持原生 `node --test`）或 ≥ 20
- **Rust** ≥ 1.75（[rustup](https://rustup.rs/)）
- **平台系统依赖**：
  - **Windows**：Visual Studio Build Tools（MSVC）+ WebView2（Windows 10/11 自带），无需 OpenSSL
  - **macOS**：Xcode Command Line Tools
  - **Linux (Ubuntu/Debian)**：
    ```bash
    sudo apt-get update
    sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf pkg-config
    ```

### 开发、测试与打包

```bash
# 安装依赖
npm ci

# 启动桌面热更新开发模式
npm run tauri dev

# 运行前端测试与构建
npm test
npm run build

# 运行 Rust 单元测试
cd src-tauri && cargo test --lib

# 打包当前平台安装包
npm run tauri build
```

### 未签名安装包首次打开说明
若直接下载 GitHub Releases 中的社区未签名安装包：
- **Windows（SmartScreen 提示）**：点击「更多信息 → 仍要运行」。
- **macOS（Gatekeeper 提示）**：在终端执行 `xattr -cr "/Applications/DB Connector.app"`，或在「系统设置 → 隐私与安全性」中点击允许。

---

## 文档与社区

- [架构设计](docs/architecture.md) · [路线图](docs/ROADMAP.md)
- [参与贡献](CONTRIBUTING.md)
- [安全策略](SECURITY.md)
- [更新日志](CHANGELOG.md)

## License

本项目基于 [MIT License](LICENSE) 开源。

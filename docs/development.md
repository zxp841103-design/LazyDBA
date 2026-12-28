# 开发指南、工程约定与历史经验

[English](development.en.md) | **简体中文**

> 本文档整合了 LazyDBA（懒人DBA）的开发环境说明、工程约定与历史排障经验。

---

## 1. 环境与常用命令

### 前置依赖
- Node.js ≥ 22（支持原生 `node --test`）或 ≥ 20
- Rust 工具链 ≥ 1.82（如国内网络受限，可使用镜像：`RUSTUP_DIST_SERVER=https://rsproxy.cn rustup toolchain install stable --profile minimal`；cargo 镜像配置在 `~/.cargo/config.toml`）
- Tauri 2 平台依赖（macOS Xcode CLT / Windows MSVC + WebView2 / Linux WebKitGTK；全纯 Rust 密码学，无需系统 OpenSSL）

### 常用开发与验证命令

```bash
# 安装前端依赖
npm ci

# 运行前端单元测试、类型检查与构建（根目录执行）
npm test
npm run build

# 启动完整 Tauri 桌面开发模式（修改 Rust 命令后需重启进程生效）
npm run tauri dev

# 构建桌面安装包
npm run tauri build

# Rust 后端编译检查（⚠️ 必须在 src-tauri 目录下执行）
cd src-tauri && CARGO_BUILD_JOBS=1 cargo check

# 运行全部后端单元测试
cd src-tauri && cargo test --lib

# 仅运行数据同步回归测试（使用临时 SQLite 文件，不连接外部数据库）
cd src-tauri && cargo test --lib sync::tests
```

---

## 2. 关键工程约定

1. **Cargo 执行目录**：根目录没有 `Cargo.toml`，所有 `cargo` 命令必须在 `src-tauri/` 目录下运行。内存紧张时建议加 `CARGO_BUILD_JOBS=1`。
2. **新增 Tauri 命令的 3 处同步**：
   - 在 `src-tauri/src/<module>.rs` 中使用 `#[tauri::command]` 定义命令；
   - 在 `src-tauri/src/lib.rs` 的 `tauri::generate_handler![...]` 中注册；
   - 在 `src/services/backend.ts` 中添加类型化封装（前端不直接散落调用 `@tauri-apps/api/core`）。
   - **注意**：新增或修改 Rust 命令后必须重启 `npm run tauri dev` 才会生效。
3. **统一数据库连接入口**：所有涉及 MySQL / PostgreSQL / Redis 的连接建立必须通过 `src-tauri/src/db_connect.rs`（`open_mysql_pool` / `open_postgres_pool` / `redis_url_for_cfg`），禁止在业务模块中重复手写 SSH 隧道和 URL 拼接。
4. **前后端字段命名契约**：Rust 结构体统一使用 `#[serde(rename_all = "camelCase")]` 与 TypeScript 接口保持驼峰对齐。
5. **密码安全红线**：
   - 同步配置（`sync_configs`）只存 `sourceId` / `targetId`，严禁落盘密码。
   - 批量修改连接元数据（如 `groups.rs` 修改分组）时，直接读写加密 JSON 并保持密码字段原样，避免明文泄露或误用 `********` 覆盖原密文。

---

## 3. 历史踩坑与修复记录（迁移自 `.workbuddy/memory/`）

| 日期 | 问题现象 | 根因与教训 | 最终方案 |
| --- | --- | --- | --- |
| 2026-08-21 | `sync.rs` 编译报错 E0599（`col.ordinal()` / `col.name()` 不存在） | 仅导入 `sqlx::Row`，漏导入 `sqlx::Column` trait | 显式导入 `use sqlx::{Column, Row};` |
| 2026-08-24 | SSH 连接失败原因难以定位 | 原本仅返回单一错误字符串 | 引入 `[net]` / `[ssh_protocol]` / `[auth]` / `[tunnel]` / `[database]` 前缀分级与前端 `cleanErr()` |
| 2026-08-26 | PostgreSQL 连接成功但加载表失败 | `schema.rs` 曾硬编码查询 `public` schema | 改为动态查询可访问 schema，优先 `public`，不存在则取首个可用 schema |
| 2026-08-27 | **SSH 隧道死锁（每次卡 3 秒超时）** | 曾试图在后台任务等第一次 `listener.accept()` 再发 `ready` 信号，但调用方等 `open_tunnel` 返回后才连接本地端口，形成死锁 | `TcpListener::bind` 完成后端口即处于监听状态，直接返回 `local_port`，无需等待 `accept()` |
| 2026-08-27 | 启用 SSH 时部分 MySQL/PG 操作失败或认证失败 | `schema.rs` 多处分支漏走 SSH 隧道，且 PG SSH URL 漏拼密码、`sslmode` 与 `connect_timeout` | 统一收口到 `db_connect.rs` 处理隧道与 URL 编码/参数 |

---

## 4. 里程碑进度与后续演进方向

### 当前里程碑状态
- **M0–M2 基础与连接体系**：✅ 已完成（Tauri 2 + React、11 种数据库驱动、本地 AES-256-GCM 加密与 DPAPI/`0600` 主密钥、前端零明文脱敏、分组、JSON & Navicat `.ncx` 导入导出）
- **M3 SSH 隧道与错误诊断**：✅ 已完成（纯 Rust `russh` 隧道、密码/私钥认证、TOFU 主机公钥指纹校验、10 阶段精细化错误诊断）
- **M4/M5 工作台与跨库同步**：✅ 已完成（表结构编辑、分页预览与行内编辑、SQL 补全/格式化/语法检查/EXPLAIN、ER 图、CSV/SQL 流式导入导出、分库本地审计日志、跨库并行同步预览与定时任务、中英双语 UI 与 CLI 一键安装脚本）
- **发布收尾**：🟡 CI 与 Release 工作流已配置，待打首个正式 `v0.1.0` Release 标签完成三端产物发布与冒烟验收

### 已知技术债与后续建议
1. **前端代码拆分**：`src/App.tsx`（约 5,200 行）与 `src/styles.css`（约 4,800 行）体量较大，后续可按视图拆分为独立模块（`ConnectionsView`、`WorkbenchView`、`SyncView`、`AuditLogView`）。
2. **后端大文件模块化与 Lint 收紧**：`sync.rs`（约 3,200 行）与 `schema.rs`（约 2,500 行）可按子模块拆分；清理少量 `#[allow(dead_code)]` 占位类型后，可在 CI 中逐步收紧 `clippy -D warnings` 与前端 ESLint/Prettier 检查。
- **同步与更新发布演进**（详见 [features.md](./features.md) 与 [ROADMAP.zh-CN.md](./ROADMAP.zh-CN.md)）：
  - 大表 Keyset 流式同步、多引擎自定义 CA/mTLS、Windows `ssh-agent`、`tauri-plugin-updater` 与双语诊断已落地；
  - 在 GitHub 仓库 Secrets 中配置以下密钥即可自动开启签名更新与双端代码签名（未配置时自动以社区未签名版正常构建）：
    - 自动更新签名：`TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`、`TAURI_SIGNING_PUBLIC_KEY`（自动生成 `.sig` 与 `latest.json`）
    - Windows 代码签名：`WINDOWS_CERTIFICATE`、`WINDOWS_CERTIFICATE_PASSWORD`
    - macOS 签名与公证：`APPLE_CERTIFICATE`、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY`、`APPLE_ID`、`APPLE_PASSWORD`、`APPLE_TEAM_ID`
  - 后续可补充 MySQL / PostgreSQL / Redis 实库集成测试矩阵并逐步拆分大文件模块。

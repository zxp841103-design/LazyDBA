# Security Policy / 安全策略

[English](#english) | [简体中文](#简体中文)

---

## English

### Security Design Principles

**LazyDBA (懒人DBA)** is a local-first desktop database client designed around strict security boundaries:

- **Local-Only Encrypted Credentials (Never Exposed to Frontend JS)**:
  - Database passwords, SSH passwords, and SSH passphrases are encrypted at rest with AES-256-GCM (`ring`) using a 256-bit random master key stored in the local application data directory (protected by native **Windows DPAPI** bound to the current Windows user, or `0600` user-only permissions on macOS/Linux; backward-compatible migration for legacy v2/v1 ciphertexts). No telemetry or credentials are ever transmitted to any third-party server.
  - Connection management IPC commands (`conn_list`, `conn_get`, `conn_upsert`, `conn_duplicate`) return only masked placeholders (`"********"`) to the WebView frontend. Real credentials are resolved transparently on the Rust backend by connection ID so plaintext secrets never reside in JS memory or DevTools.
- **Granular SSL/TLS Verification**: Supports 5 explicit TLS modes (`disable`, `prefer`, `require`, `verify-ca`, `verify-full`) while preserving backward compatibility with legacy boolean flags.
- **SSH Host Key Verification (TOFU)**: Built-in pure-Rust SSH tunneling (`russh`) implements Trust On First Use (TOFU) host key fingerprint verification, persisting SHA-256 fingerprints per `host:port` in `ssh_known_hosts.json` and blocking connections with an MITM warning if a host key changes unexpectedly.
- **Per-Database Local Audit Logs & Automatic Redaction**: All queries, writes, DDL, imports, exports, and sync operations are recorded per `(connection, database)` in SQLite and `<app_data_dir>/audit/<conn_id>/<database>.jsonl` (Unix `0600` permissions). Audit entries, connection diagnostics, and crash logs automatically redact connection-string passwords (`://user:***@host`) and SQL/Redis credential literals (`IDENTIFIED BY`, `PASSWORD`, `AUTH`).
- **Redacted Connection Exports**: JSON connection exports mask passwords by default; users supply credentials again on import if needed.
- **High-Risk Operation Guardrails**:
  - Connections support environment badges (`PROD` / `TEST` / `DEV`) and **Read-Only Mode** enforced on the Rust backend across SQL execution, schema edits, inline row edits, CSV/SQL imports, Redis mutations, and sync targets.
  - Production writes and destructive SQL (`DROP`, `TRUNCATE`, `UPDATE`/`DELETE` without `WHERE`) require explicit confirmation.
  - Cross-database sync requires a full SQL preview and re-verifies schema + data SHA-256 fingerprints before execution; destructive actions require explicit opt-in, and tables exceeding 100,000 rows are rejected without silent truncation.

### Reporting a Vulnerability

If you discover a security vulnerability (such as credential leakage, SQL injection/escaping flaws, read-only bypass, or unsafe sync behavior), **please do NOT open a public GitHub Issue**.

Report it privately through:

1. GitHub's **Security → Advisories → Report a vulnerability** form on `zxp841103-design/LazyDBA`; or
2. Direct private contact with the repository maintainer.

Please include:
- Affected version and operating system
- Reproduction steps or a minimal proof of concept
- Potential impact and (optionally) suggested remediation

We will acknowledge your report promptly and coordinate a fix and disclosure (with credit if you wish).

---

## 简体中文

### 安全设计原则

**LazyDBA（懒人DBA）** 是一款本地优先的桌面数据库客户端，遵循以下安全边界：

- **凭证不出本机且不入前端内存**：
  - 数据库连接密码、SSH 密码与私钥口令使用 `ring`（AES-256-GCM）搭配 256-bit 随机主密钥加密存储于本地应用目录（Windows 下由原生 **DPAPI** 绑定当前用户凭据保护，macOS/Linux 采用 `0600` 仅当前用户可读权限；同时向下兼容历史 v2/v1 密文迁移），不向任何第三方服务器上传数据或遥测信息；
  - `conn_list` / `conn_get` / `conn_upsert` / `conn_duplicate` 向前端 WebView 仅返回脱敏占位符 `"********"`，所有数据库与 SSH 连接操作均在 Rust 后端按连接 ID 透明还原真实凭据，避免明文密码驻留 JS 内存或被 DevTools 意外读取。
- **细粒度 SSL/TLS 校验**：支持 `disable` / `prefer` / `require` / `verify-ca` / `verify-full` 五档 TLS 模式（同时向下兼容旧版布尔开关）。
- **SSH 主机指纹校验（TOFU）**：纯 Rust SSH 隧道（`russh`）内置 TOFU（Trust On First Use）主机公钥校验，首次连接记录 `host:port` 的 SHA-256 指纹至本地 `ssh_known_hosts.json`，后续指纹变更立即拦截并提示中间人攻击（MITM）风险。
- **分库本地审计日志与自动脱敏**：所有查询、写入、DDL、导入、导出与同步操作均按「连接 / 数据库」分桶存储至 SQLite 及 `<app_data_dir>/audit/<conn_id>/<database>.jsonl`（Unix `0600` 权限）；落盘前及错误诊断/崩溃日志均自动屏蔽连接串密码（`://user:***@host`）与凭据字面量（`IDENTIFIED BY` / `PASSWORD` / `AUTH`）。
- **连接导出脱敏**：导出 JSON 连接配置时默认不导出明文密码，导入时可按需重新填写。
- **高危操作保护**：
  - 支持对连接标记 `PROD` / `TEST` / `DEV` 环境与「只读模式」（后端在 SQL 执行、结构编辑、行内编辑、导入、Redis 修改及同步目标全链路强制拦截）；
  - 生产环境写操作及高危 SQL（如 `DROP`、`TRUNCATE`、无 `WHERE` 的 `UPDATE`/`DELETE`）触发二次确认；
  - 数据同步强制先生成完整 SQL 预览与 SHA-256 指纹校验，破坏性操作（清空/删除/结构变更）需显式勾选确认，单表超限（100,000 行）直接阻断。

### 报告安全漏洞

如果你发现了安全漏洞（例如凭证泄露、SQL 注入/转义缺陷、只读模式绕过或危险的同步行为），**请勿直接提交公开 Issue**。

请通过以下任一方式私下联系维护者：

1. 在 GitHub 仓库 `zxp841103-design/LazyDBA` 的 **Security → Advisories → Report a vulnerability** 页面提交私密安全报告；
2. 或直接私下联系仓库维护者。

请在报告中包含：
- 受影响的版本与操作系统
- 复现步骤或最小复现用例
- 潜在影响范围与（可选的）修复建议

我们会在收到报告后尽快确认，并在发布修复版本后公开致谢（如报告者同意）。

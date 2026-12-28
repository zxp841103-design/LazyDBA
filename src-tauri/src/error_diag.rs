//! 数据库与 SSH 连接错误统一诊断与分类模块
//! 将底层 sqlx / redis / rusqlite / russh / IO 错误归类为明确的用户可读结论：
//!   ssh_net / ssh_protocol / ssh_auth / ssh_tunnel /
//!   db_net / db_tls / db_auth / db_permission / db_not_found / database

use crate::model::{ConnectionConfig, DbKind};
use crate::security::redact_secret_urls;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorDiagnosis {
    /// 细粒度错误分类码
    pub stage: String,
    /// 一眼看懂的中文结论标签（如「网络不通」「用户名或密码错误」「无访问权限」）
    pub category: String,
    /// 结合当前连接上下文的明确说明（不含密码明文）
    pub summary: String,
    /// 针对性排查建议
    pub suggestions: Vec<String>,
    /// 底层原始错误信息（供开发/DBA 排查错误码）
    pub raw_error: String,
}

impl ErrorDiagnosis {
    /// 根据前端语言（`"en"` / `"zh"`）本地化诊断标签、说明与排查建议
    pub fn localize(self, locale: Option<&str>, cfg: &ConnectionConfig, via_ssh: bool) -> Self {
        let is_en = locale
            .map(|l| l.trim().to_ascii_lowercase().starts_with("en"))
            .unwrap_or(false);
        if !is_en {
            return self;
        }
        let db_label = cfg.kind.display_name();
        let host = cfg.host.trim();
        let port = cfg
            .port
            .unwrap_or_else(|| crate::db_connect::default_port(&cfg.kind));
        let user = cfg.username.as_deref().unwrap_or("").trim();
        let db_name = cfg.database.trim();
        let ssh_host = cfg.ssh.as_ref().map(|s| s.host.trim()).unwrap_or("");
        let ssh_port = cfg.ssh.as_ref().map(|s| s.port).unwrap_or(22);

        let (category, summary, suggestions) = match self.stage.as_str() {
            "ssh_net" => (
                "SSH Network Unreachable".to_string(),
                format!("Cannot reach SSH bastion host {}:{}", ssh_host, ssh_port),
                vec![
                    format!("Verify network connectivity to SSH host {}:{} (check VPN or intranet).", ssh_host, ssh_port),
                    "Confirm SSH hostname/IP and port (default 22) are correct.".into(),
                    "Ensure firewall / security group allows inbound SSH traffic.".into(),
                ],
            ),
            "ssh_protocol" => (
                "SSH Protocol / Host Key Failure".to_string(),
                format!("SSH handshake or host-key verification failed on {}:{}", ssh_host, ssh_port),
                vec![
                    format!("Confirm {}:{} is running an SSH service.", ssh_host, ssh_port),
                    "If the host key changed legitimately, remove the old entry from ssh_known_hosts.json and retry.".into(),
                ],
            ),
            "ssh_auth" => (
                "SSH Authentication Failed".to_string(),
                format!("SSH authentication failed on {}:{}", ssh_host, ssh_port),
                vec![
                    "Verify the SSH username and password (case-sensitive).".into(),
                    "For private key auth, ensure the key file is readable OpenSSH/PEM and its public key is in ~/.ssh/authorized_keys.".into(),
                    "For ssh-agent auth, confirm the agent is running (SSH_AUTH_SOCK on macOS/Linux or OpenSSH Authentication Agent service on Windows) and keys are loaded via `ssh-add -l`.".into(),
                ],
            ),
            "ssh_tunnel" => (
                "SSH Tunnel Forwarding Failed".to_string(),
                format!("Connected to SSH bastion, but could not forward to {}:{}", host, port),
                vec![
                    format!("Verify {}:{} is reachable from the SSH bastion host.", host, port),
                    "Ensure `AllowTcpForwarding yes` is enabled in /etc/ssh/sshd_config.".into(),
                    "Check database service status and security group rules for the bastion IP.".into(),
                ],
            ),
            "db_tls" => (
                "SSL / TLS Handshake Failed".to_string(),
                format!("Failed to establish SSL/TLS connection to {} ({}:{})", db_label, host, port),
                vec![
                    "Check the SSL / TLS mode (disable / prefer / require / verify-ca / verify-full).".into(),
                    "Verify custom CA root and client mTLS PEM certificate paths are valid and readable.".into(),
                ],
            ),
            "db_auth" => (
                "Database Authentication Failed".to_string(),
                format!(
                    "Invalid {} username or password ({} @ {}:{})",
                    db_label,
                    if user.is_empty() { "<empty>" } else { user },
                    host,
                    port
                ),
                vec![
                    "Double-check the database username and password (watch for leading/trailing spaces).".into(),
                    if cfg.kind == DbKind::Redis {
                        "Redis 6+ ACL requires both username and password; legacy Redis uses password only.".into()
                    } else {
                        "If duplicated from another environment, re-enter the target password.".into()
                    },
                    "When SSH tunneling is enabled, remember SSH password and database password are separate.".into(),
                ],
            ),
            "db_permission" => (
                "Access Denied / Insufficient Permissions".to_string(),
                format!(
                    "{} ({}:{}) rejected access for user '{}' on database '{}'",
                    db_label,
                    host,
                    port,
                    if user.is_empty() { "<default>" } else { user },
                    if db_name.is_empty() { "<default>" } else { db_name }
                ),
                vec![
                    "Check host allowlist (MySQL user host grant / PostgreSQL pg_hba.conf).".into(),
                    "Verify the account has CONNECT / SELECT privileges on the target database.".into(),
                    "If the database is inside a private network, connect via SSH tunnel.".into(),
                ],
            ),
            "db_not_found" => (
                if cfg.kind == DbKind::Sqlite {
                    "SQLite File Not Found".to_string()
                } else {
                    "Database Does Not Exist".to_string()
                },
                if cfg.kind == DbKind::Sqlite {
                    format!("Unable to open SQLite database file '{}'", db_name)
                } else {
                    format!("Connected to {}, but database '{}' does not exist", db_label, db_name)
                },
                vec![
                    if cfg.kind == DbKind::Sqlite {
                        "Verify the file path exists or use `:memory:` for an in-memory database.".into()
                    } else {
                        "Verify the database name spelling (PostgreSQL identifiers are case-sensitive).".into()
                    },
                    "For MySQL-compatible engines, leave Database empty to pick one in the workbench; for PostgreSQL, test with `postgres`.".into(),
                ],
            ),
            "db_net" => (
                if via_ssh {
                    "SSH OK, Database Network Unreachable".to_string()
                } else {
                    "Database Network Unreachable".to_string()
                },
                if via_ssh {
                    format!("SSH tunnel connected, but internal {} ({}:{}) is unreachable", db_label, host, port)
                } else {
                    format!("Cannot connect to {} server ({}:{})", db_label, host, port)
                },
                vec![
                    if via_ssh {
                        format!("Confirm {}:{} is reachable from the SSH bastion host.", host, port)
                    } else {
                        format!("Check network / VPN connectivity to {}:{} or use an SSH tunnel.", host, port)
                    },
                    "Verify hostname/IP, port number, and firewall / security group rules.".into(),
                ],
            ),
            _ => (
                format!("{} Connection Failed", db_label),
                if via_ssh {
                    format!("SSH tunnel succeeded, but {} ({}:{}) returned an error", db_label, host, port)
                } else {
                    format!("Error connecting to {} ({}:{})", db_label, host, port)
                },
                vec![
                    "Expand the raw error details below to inspect the exact driver error code.".into(),
                    "Confirm database version, credentials, and SSL/TLS settings match server requirements.".into(),
                ],
            ),
        };

        ErrorDiagnosis {
            stage: self.stage,
            category,
            summary,
            suggestions,
            raw_error: self.raw_error,
        }
    }

    /// 渲染为简洁的多行文本（用于工作台/同步等纯字符串错误通道）
    pub fn to_user_message(&self) -> String {
        let mut out = format!("[{}] {}：{}", self.stage, self.category, self.summary);
        if !self.suggestions.is_empty() {
            out.push_str("\n排查建议：");
            for (i, tip) in self.suggestions.iter().enumerate() {
                out.push_str(&format!("\n  {}. {}", i + 1, tip));
            }
        }
        if !self.raw_error.trim().is_empty() && !self.summary.contains(self.raw_error.trim()) {
            out.push_str(&format!("\n原始信息：{}", self.raw_error.trim()));
        }
        out
    }
}

/// 从带 `[stage]` 前缀的字符串中提取结构化诊断（兼容 SSH 层错误）
pub fn diagnose_prefixed_error(err: &str, cfg: &ConnectionConfig, via_ssh: bool) -> ErrorDiagnosis {
    let redacted = redact_secret_urls(err);
    let trimmed = redacted.trim();
    let prefixes = [
        ("[ssh_net]", "ssh_net", "SSH 网络不通"),
        ("[net]", "ssh_net", "SSH 网络不通"),
        ("[ssh_protocol]", "ssh_protocol", "SSH 协议握手失败"),
        ("[ssh_auth]", "ssh_auth", "SSH 认证失败"),
        ("[auth]", "ssh_auth", "SSH 认证失败"),
        ("[ssh_tunnel]", "ssh_tunnel", "SSH 隧道转发失败"),
        ("[tunnel]", "ssh_tunnel", "SSH 隧道转发失败"),
        ("[db_net]", "db_net", "数据库网络不通"),
        ("[db_tls]", "db_tls", "SSL / TLS 握手失败"),
        ("[db_auth]", "db_auth", "用户名或密码错误"),
        ("[db_permission]", "db_permission", "无访问权限"),
        ("[db_not_found]", "db_not_found", "数据库或文件不存在"),
        ("[database]", "database", "数据库连接失败"),
    ];

    for (prefix, stage, category) in prefixes {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let body = rest.trim();
            // 如果是 [database] 或 ssh_tunnel 里的具体库错误，再做一次精细分类
            if stage == "database" {
                return diagnose_db_error(cfg, body, via_ssh);
            }
            let suggestions = default_suggestions_for_ssh(stage, cfg);
            return ErrorDiagnosis {
                stage: stage.to_string(),
                category: category.to_string(),
                summary: body.to_string(),
                suggestions,
                raw_error: body.to_string(),
            };
        }
    }

    diagnose_db_error(cfg, trimmed, via_ssh)
}

fn default_suggestions_for_ssh(stage: &str, cfg: &ConnectionConfig) -> Vec<String> {
    let ssh_host = cfg.ssh.as_ref().map(|s| s.host.trim()).unwrap_or("");
    let ssh_port = cfg.ssh.as_ref().map(|s| s.port).unwrap_or(22);
    match stage {
        "ssh_net" => vec![
            format!("检查本机到 SSH 跳板机 {}:{} 的网络是否通畅（是否需要连接 VPN / 内网）", ssh_host, ssh_port),
            "核对 SSH 主机地址（IP/域名）与端口（默认 22）是否正确".into(),
            "检查服务器防火墙或安全组是否放行了 SSH 端口".into(),
        ],
        "ssh_protocol" => vec![
            format!("确认 {}:{} 运行的是 SSH 服务，而非其他协议端口", ssh_host, ssh_port),
            "检查跳板机 SSH 版本及服务端加密算法兼容性".into(),
        ],
        "ssh_auth" => vec![
            "核对 SSH 用户名与密码（注意区分大小写）".into(),
            "若使用私钥认证，请确认私钥文件路径正确、格式为 OpenSSH/PEM，且公钥已加入服务器 ~/.ssh/authorized_keys".into(),
            "若私钥设有 passphrase，请确认填写正确".into(),
        ],
        "ssh_tunnel" => vec![
            format!(
                "SSH 已连上，但跳板机无法转发到目标数据库 {}:{}，请确认该地址从跳板机视角可访问",
                cfg.host.trim(),
                cfg.port.unwrap_or_else(|| crate::db_connect::default_port(&cfg.kind))
            ),
            "检查 SSH 服务器 /etc/ssh/sshd_config 是否开启 AllowTcpForwarding yes".into(),
            "确认目标数据库服务已启动且安全组允许来自跳板机 IP 的访问".into(),
        ],
        _ => vec![],
    }
}

/// 根据数据库类型与底层报错文本，精确识别是网络不通、账号密码错、无权限、库不存在还是 TLS 问题
pub fn diagnose_db_error(cfg: &ConnectionConfig, raw: &str, via_ssh: bool) -> ErrorDiagnosis {
    let redacted = redact_secret_urls(raw);
    let raw_trimmed = redacted.trim();
    let lower = raw_trimmed.to_ascii_lowercase();
    let db_label = cfg.kind.display_name();
    let host = cfg.host.trim();
    let port = cfg.port.unwrap_or_else(|| crate::db_connect::default_port(&cfg.kind));
    let user = cfg.username.as_deref().unwrap_or("").trim();
    let db_name = cfg.database.trim();

    // 0. 如果底层错误本身已经是带前缀的 SSH 阶段错误，直接委托
    if raw_trimmed.starts_with("[net]")
        || raw_trimmed.starts_with("[ssh_")
        || raw_trimmed.starts_with("[auth]")
        || raw_trimmed.starts_with("[tunnel]")
    {
        return diagnose_prefixed_error(raw_trimmed, cfg, via_ssh);
    }

    // 1. SQLite 本地文件专属诊断
    if cfg.kind == DbKind::Sqlite {
        if lower.contains("permission denied")
            || lower.contains("readonly")
            || lower.contains("attempt to write a readonly")
        {
            return ErrorDiagnosis {
                stage: "db_permission".into(),
                category: "无文件访问权限".into(),
                summary: format!("当前系统账户没有权限访问 SQLite 文件「{}」", db_name),
                suggestions: vec![
                    "检查该数据库文件及所在目录的读写权限".into(),
                    "确认文件未被其他进程独占锁定或设置为只读".into(),
                ],
                raw_error: raw_trimmed.to_string(),
            };
        }
        if lower.contains("unable to open database file")
            || lower.contains("no such file")
            || lower.contains("not found")
            || lower.contains("不能为空")
        {
            return ErrorDiagnosis {
                stage: "db_not_found".into(),
                category: "SQLite 文件不存在或路径无效".into(),
                summary: format!("无法打开 SQLite 数据库文件「{}」", db_name),
                suggestions: vec![
                    "确认文件路径拼写正确且文件确实存在（可点击「选择文件」重新选取）".into(),
                    "若要使用内存库，请填写 :memory:".into(),
                ],
                raw_error: raw_trimmed.to_string(),
            };
        }
        if lower.contains("file is not a database") || lower.contains("not a database") {
            return ErrorDiagnosis {
                stage: "database".into(),
                category: "文件不是有效的 SQLite 数据库".into(),
                summary: format!("文件「{}」不是有效的 SQLite 数据库或已加密/损坏", db_name),
                suggestions: vec![
                    "确认选择了正确的 .db / .sqlite 文件".into(),
                    "若该文件使用了 SQLCipher 加密，当前标准 SQLite 驱动暂不支持".into(),
                ],
                raw_error: raw_trimmed.to_string(),
            };
        }
    }

    // 2. SSL / TLS 握手失败
    if lower.contains("handshakefailure")
        || lower.contains("handshake failure")
        || lower.contains("tls")
        || lower.contains("ssl")
        || lower.contains("certificate")
        || lower.contains("invalidpeer")
        || lower.contains("server does not support ssl")
        || lower.contains("requires secure transport")
        || lower.contains("3159")
    {
        let summary = if lower.contains("does not support ssl") {
            format!("{} 服务器不支持 SSL/TLS，但当前连接勾选了「SSL / TLS」", db_label)
        } else if lower.contains("requires secure transport") || lower.contains("3159") {
            format!("{} 服务器强制要求 SSL/TLS 加密连接，请勾选「SSL / TLS」", db_label)
        } else {
            format!("与 {}（{}:{}）建立 SSL/TLS 加密握手失败", db_label, host, port)
        };
        return ErrorDiagnosis {
            stage: "db_tls".into(),
            category: "SSL / TLS 握手失败".into(),
            summary,
            suggestions: vec![
                "尝试切换连接配置中的「SSL / TLS」开关（开启或关闭后重新测试）".into(),
                "确认数据库服务端 TLS 版本与证书配置正常".into(),
            ],
            raw_error: raw_trimmed.to_string(),
        };
    }

    // 3. 权限不足 / IP 白名单被拒（优先于通用 auth 判断，避免把 1044/1130/pg_hba 误判成密码错）
    let is_mysql_host_blocked = lower.contains("1130")
        || lower.contains("is not allowed to connect to this mysql server")
        || lower.contains("1129")
        || lower.contains("host '") && lower.contains("is blocked");
    let is_mysql_db_denied = lower.contains("1044")
        || (lower.contains("access denied for user") && lower.contains("to database"))
        || lower.contains("1142")
        || lower.contains("1227");
    let is_pg_hba_denied = lower.contains("no pg_hba.conf entry") || lower.contains("pg_hba.conf");
    let is_pg_perm_denied = lower.contains("42501")
        || lower.contains("permission denied")
        || lower.contains("is not permitted to log in");
    let is_redis_noperm = lower.contains("noperm");

    if is_mysql_host_blocked || is_pg_hba_denied {
        return ErrorDiagnosis {
            stage: "db_permission".into(),
            category: "无访问权限（客户端 IP 未授权）".into(),
            summary: format!(
                "{}（{}:{}）拒绝了当前客户端来源地址的访问，服务器未放行该来源 IP/网段",
                db_label, host, port
            ),
            suggestions: vec![
                if cfg.kind.is_mysql_compatible() {
                    "请 DBA 为该账号授予远程主机访问权限（如 'user'@'%' 或指定客户端/跳板机 IP）".into()
                } else {
                    "请检查 PostgreSQL 的 pg_hba.conf 白名单，放行当前客户端或跳板机 IP".into()
                },
                "若数据库位于内网，请确认是否应勾选并配置「SSH 隧道」通过跳板机访问".into(),
            ],
            raw_error: raw_trimmed.to_string(),
        };
    }

    if is_mysql_db_denied || is_pg_perm_denied || is_redis_noperm {
        return ErrorDiagnosis {
            stage: "db_permission".into(),
            category: "无数据库访问权限".into(),
            summary: format!(
                "账号{}已通过基础验证，但没有权限访问{}库「{}」或执行当前操作",
                if user.is_empty() { String::new() } else { format!("「{}」", user) },
                db_label,
                if db_name.is_empty() { "目标数据库" } else { db_name }
            ),
            suggestions: vec![
                format!("核对账号是否已被授予数据库「{}」的 CONNECT / SELECT 等权限", if db_name.is_empty() { "目标库" } else { db_name }),
                "若是 MySQL/PostgreSQL，可尝试清空连接配置中的「数据库名」或改填有权限的默认库名后再测试".into(),
                "若只需查看数据，请联系管理员分配只读账号权限".into(),
            ],
            raw_error: raw_trimmed.to_string(),
        };
    }

    // 4. 数据库用户名或密码错误
    let is_mysql_auth = lower.contains("1045")
        || lower.contains("1698")
        || lower.contains("1251")
        || lower.contains("access denied for user")
        || lower.contains("using password:");
    let is_pg_auth = lower.contains("28p01")
        || lower.contains("28000")
        || lower.contains("password authentication failed")
        || (lower.contains("role ") && lower.contains("does not exist"))
        || lower.contains("no password supplied")
        || lower.contains("empty password");
    let is_redis_auth = lower.contains("wrongpass")
        || lower.contains("noauth")
        || lower.contains("invalid password")
        || lower.contains("invalid username-password")
        || lower.contains("authentication required");

    if is_mysql_auth || is_pg_auth || is_redis_auth {
        let summary = if lower.contains("role ") && lower.contains("does not exist") {
            format!("{} 用户名「{}」不存在", db_label, user)
        } else if lower.contains("noauth") || lower.contains("authentication required") {
            format!("{} 服务器需要密码认证，但当前未填写密码", db_label)
        } else if lower.contains("1251") {
            format!("{} 账号认证插件不兼容（错误 1251），请检查账号认证方式", db_label)
        } else {
            format!(
                "{} 用户名或密码错误（账号：{} @ {}:{}）",
                db_label,
                if user.is_empty() { "未填写" } else { user },
                host,
                port
            )
        };
        return ErrorDiagnosis {
            stage: "db_auth".into(),
            category: "数据库用户名或密码错误".into(),
            summary,
            suggestions: vec![
                "仔细核对数据库用户名与密码（注意大小写和首尾是否误粘空格）".into(),
                if cfg.kind == DbKind::Redis {
                    "Redis 6+ ACL 需同时核对用户名与密码；旧版 Redis 请将用户名留空只填密码".into()
                } else {
                    "若是从其他环境复制的连接，请确认已重新输入当前目标库的密码".into()
                },
                "如启用了 SSH 隧道，请注意「SSH 密码」与「数据库密码」是分开填写的".into(),
            ],
            raw_error: raw_trimmed.to_string(),
        };
    }

    // 5. 目标数据库不存在
    let is_db_missing = lower.contains("1049")
        || lower.contains("unknown database")
        || lower.contains("3d000")
        || (lower.contains("database ") && lower.contains("does not exist"));
    if is_db_missing {
        return ErrorDiagnosis {
            stage: "db_not_found".into(),
            category: "目标数据库不存在".into(),
            summary: format!("{} 服务器连接成功，但数据库「{}」不存在", db_label, db_name),
            suggestions: vec![
                "检查连接配置中的「数据库名」拼写（注意 PostgreSQL 区分大小写）".into(),
                if cfg.kind.is_mysql_compatible() {
                    "MySQL 兼容库可将「数据库名」留空，打开工作台后再从列表选择数据库".into()
                } else {
                    "PostgreSQL 可先填写默认库 postgres 测试连通性".into()
                },
            ],
            raw_error: raw_trimmed.to_string(),
        };
    }

    // 6. 网络不通（DNS 解析失败 / 端口拒绝 / 连接超时 / 网络不可达 / 通道断开）
    let is_dns = lower.contains("failed to lookup address")
        || lower.contains("nodename nor servname")
        || lower.contains("name or service not known")
        || lower.contains("no such host")
        || lower.contains("dns");
    let is_refused = lower.contains("connection refused") || lower.contains("os error 61") || lower.contains("os error 111");
    let is_timeout = lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("超时")
        || lower.contains("pool timed out");
    let is_unreachable = lower.contains("network is unreachable")
        || lower.contains("no route to host")
        || lower.contains("host is unreachable")
        || lower.contains("connection reset")
        || lower.contains("unexpected eof")
        || lower.contains("broken pipe")
        || lower.contains("io error")
        || lower.contains("error communicating with database");

    if is_dns || is_refused || is_timeout || is_unreachable {
        let route_desc = if via_ssh {
            format!("SSH 隧道已连通，但无法访问内网 {}（{}:{}）", db_label, host, port)
        } else {
            format!("无法连接到 {} 服务器（{}:{}）", db_label, host, port)
        };
        let reason = if is_dns {
            format!("{}：DNS 无法解析主机名「{}」", route_desc, host)
        } else if is_refused {
            format!("{}：连接被目标端口拒绝（服务未启动或端口错误）", route_desc)
        } else if is_timeout {
            format!("{}：网络连接超时（可能网络不通、未连 VPN 或防火墙拦截）", route_desc)
        } else {
            format!("{}：网络不可达或连接被中断", route_desc)
        };
        let mut tips = if via_ssh {
            vec![
                format!("SSH 跳板机本身已连通，请确认在跳板机上能否访问 {}:{}", host, port),
                "检查数据库主机地址（如内网 IP/域名或 127.0.0.1）和端口是否正确".into(),
                "确认数据库服务正在运行且安全组放行了跳板机访问".into(),
            ]
        } else {
            vec![
                format!("检查本机到 {}:{} 的网络是否通畅（是否需要连接公司 VPN 或改用 SSH 隧道）", host, port),
                "核对主机地址和端口号是否正确（MySQL 默认 3306，PG 默认 5432，Redis 默认 6379）".into(),
                "确认数据库服务已启动且服务器防火墙/安全组已放行该端口".into(),
            ]
        };
        if is_dns {
            tips.insert(0, format!("检查主机名「{}」是否存在拼写错误，或本机 DNS / VPN 解析是否正常", host));
        }
        return ErrorDiagnosis {
            stage: "db_net".into(),
            category: if via_ssh { "SSH 已通，数据库网络不通".into() } else { "数据库网络不通".into() },
            summary: reason,
            suggestions: tips,
            raw_error: raw_trimmed.to_string(),
        };
    }

    // 7. 兜底：保留原始错误
    ErrorDiagnosis {
        stage: "database".into(),
        category: format!("{} 连接失败", db_label),
        summary: if via_ssh {
            format!("SSH 隧道已建立，但连接 {}（{}:{}）时返回错误", db_label, host, port)
        } else {
            format!("连接 {}（{}:{}）时返回错误", db_label, host, port)
        },
        suggestions: vec![
            "请展开下方原始错误信息核对具体错误码".into(),
            "确认数据库版本、连接参数与 SSL 设置均与服务端匹配".into(),
        ],
        raw_error: raw_trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cfg(kind: DbKind) -> ConnectionConfig {
        ConnectionConfig {
            name: "测试库".into(),
            kind,
            host: "10.0.0.8".into(),
            port: kind.default_port(),
            database: "app_db".into(),
            username: Some("app_user".into()),
            ..Default::default()
        }
    }

    #[test]
    fn classifies_auth_permission_network_tls_and_not_found_accurately() {
        let mysql = sample_cfg(DbKind::MySql);
        let pg = sample_cfg(DbKind::Postgres);
        let redis = sample_cfg(DbKind::Redis);
        let sqlite = sample_cfg(DbKind::Sqlite);

        // 密码错误
        assert_eq!(
            diagnose_db_error(&mysql, "error returned from database: 1045 (28000): Access denied for user 'app_user'@'1.2.3.4' (using password: YES)", false).stage,
            "db_auth"
        );
        assert_eq!(
            diagnose_db_error(&pg, "error returned from database: password authentication failed for user \"app_user\"", false).stage,
            "db_auth"
        );
        assert_eq!(
            diagnose_db_error(&redis, "WRONGPASS invalid username-password pair", false).stage,
            "db_auth"
        );

        // 权限不足 / 白名单拒绝
        assert_eq!(
            diagnose_db_error(&mysql, "error returned from database: 1044 (42000): Access denied for user 'app_user'@'%' to database 'app_db'", false).stage,
            "db_permission"
        );
        assert_eq!(
            diagnose_db_error(&mysql, "1130 (HY000): Host '192.168.1.2' is not allowed to connect to this MySQL server", false).stage,
            "db_permission"
        );
        assert_eq!(
            diagnose_db_error(&pg, "no pg_hba.conf entry for host \"10.0.0.5\", user \"app_user\"", false).stage,
            "db_permission"
        );
        assert_eq!(
            diagnose_db_error(&pg, "permission denied for database app_db", false).stage,
            "db_permission"
        );
        assert_eq!(
            diagnose_db_error(&redis, "NOPERM this user has no permissions to run the 'ping' command", false).stage,
            "db_permission"
        );

        // 网络不通
        assert_eq!(
            diagnose_db_error(&mysql, "error communicating with database: Connection refused (os error 61)", false).stage,
            "db_net"
        );
        assert_eq!(
            diagnose_db_error(&pg, "pool timed out while waiting for an open connection", true).stage,
            "db_net"
        );
        assert_eq!(
            diagnose_db_error(&mysql, "failed to lookup address information: nodename nor servname provided", false).stage,
            "db_net"
        );

        // 库/文件不存在
        assert_eq!(
            diagnose_db_error(&mysql, "1049 (42000): Unknown database 'app_db'", false).stage,
            "db_not_found"
        );
        assert_eq!(
            diagnose_db_error(&pg, "database \"app_db\" does not exist", false).stage,
            "db_not_found"
        );
        assert_eq!(
            diagnose_db_error(&sqlite, "unable to open database file", false).stage,
            "db_not_found"
        );

        // SSL / TLS
        assert_eq!(
            diagnose_db_error(&mysql, "TLS HandshakeFailure", false).stage,
            "db_tls"
        );

        // SSH 前缀识别
        assert_eq!(
            diagnose_prefixed_error("[auth] SSH 认证失败（用户「root」）：密码错误", &mysql, true).stage,
            "ssh_auth"
        );
        assert_eq!(
            diagnose_prefixed_error("[net] TCP 连接超时（5秒）", &mysql, true).stage,
            "ssh_net"
        );

        // 英文诊断本地化
        let en_diag = diagnose_db_error(&pg, "password authentication failed", false)
            .localize(Some("en"), &pg, false);
        assert_eq!(en_diag.stage, "db_auth");
        assert_eq!(en_diag.category, "Database Authentication Failed");
        assert!(en_diag.summary.contains("PostgreSQL"));
        assert!(!en_diag.suggestions.is_empty());
    }
}

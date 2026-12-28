//! SSH 隧道模块 —— 纯 Rust russh 实现
//!
//! 端口转发原理（本地端口转发）：
//! 客户端在本机 127.0.0.1:local_port 监听；收到数据库连接后，
//! 开一条 direct-tcpip 通道，让 SSH 服务器去连接真正的数据库地址，
//! 客户端把本地 socket 与通道双向转发。
//!
//! 错误分层（错误信息带 [stage] 前缀，供调用方精确分类）：
//!   [net]          网络层：SSH 服务器不可达
//!   [ssh_protocol] SSH 协议层：TCP 能连但 SSH 握手失败
//!   [auth]         SSH 认证：用户名/密码/私钥/ passphrase 校验
//!   [tunnel]       端口转发/通道建立失败

use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};

static KNOWN_HOSTS_DIR: OnceLock<PathBuf> = OnceLock::new();
static KNOWN_HOSTS_LOCK: OnceLock<StdMutex<()>> = OnceLock::new();

/// 初始化 SSH known_hosts 持久化目录（应用启动时由 lib.rs 注入 app_data_dir）
pub fn init_known_hosts_dir(dir: &Path) {
    let _ = KNOWN_HOSTS_DIR.set(dir.to_path_buf());
}

fn known_hosts_path() -> PathBuf {
    if let Some(dir) = KNOWN_HOSTS_DIR.get() {
        return dir.join("ssh_known_hosts.json");
    }
    std::env::temp_dir().join("dbconnector_ssh_known_hosts.json")
}

/// TOFU (Trust On First Use) 主机公钥指纹校验：
/// - 首次连接：记录 host:port 对应的 SHA-256 指纹并放行；
/// - 后续连接：校验指纹一致；若发生变化立即拒绝并给出 MITM 风险提示。
fn verify_or_trust_host_key(
    path: &Path,
    host_id: &str,
    fingerprint: &str,
) -> Result<(), String> {
    let lock = KNOWN_HOSTS_LOCK.get_or_init(|| StdMutex::new(()));
    let _guard = lock.lock().map_err(|_| "known_hosts 锁获取失败".to_string())?;

    let mut map: HashMap<String, String> = fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    if let Some(expected) = map.get(host_id) {
        if expected == fingerprint {
            return Ok(());
        }
        return Err(format!(
            "[ssh_protocol] SSH 主机公钥指纹不匹配（{}）！\n\
             预期指纹：{}\n\
             实际指纹：{}\n\
             可能原因：存在中间人攻击（MITM），或目标跳板机重装/更换了 SSH 密钥。\n\
             若确认服务器已合法更换密钥，请删除 {} 中的对应条目后重试。",
            host_id,
            expected,
            fingerprint,
            path.display()
        ));
    }

    map.insert(host_id.to_string(), fingerprint.to_string());
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&map) {
        let _ = fs::write(path, json);
    }
    Ok(())
}

use async_trait::async_trait;
use russh::client::{self, Handler};
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, RwLock};

// ──────────────────────────────────────────────────────────────────────────────
// SSH 认证方式
// ──────────────────────────────────────────────────────────────────────────────

/// 解析 SSH 主机（支持 IP 与域名 DNS 解析）
async fn resolve_ssh_addr(ssh_host: &str, ssh_port: u16) -> Result<SocketAddr, String> {
    let host = ssh_host.trim();
    if host.is_empty() {
        return Err("[ssh_net] SSH 主机地址为空，请填写跳板机 IP 或域名".into());
    }
    if let Ok(addr) = format!("{}:{}", host, ssh_port).parse::<SocketAddr>() {
        return Ok(addr);
    }
    let mut addrs = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((host, ssh_port)),
    )
    .await
    .map_err(|_| format!("[ssh_net] DNS 解析超时：无法解析 SSH 主机「{}」", host))?
    .map_err(|e| {
        format!(
            "[ssh_net] DNS 解析失败：无法解析 SSH 主机「{}」（{}）。请检查域名拼写或网络/VPN 连接。",
            host, e
        )
    })?;
    addrs.next().ok_or_else(|| {
        format!("[ssh_net] DNS 未返回任何可用地址：无法解析 SSH 主机「{}」", host)
    })
}

/// SSH 认证方式
#[derive(Debug, Clone)]
pub enum SshAuthMethod {
    Password(String),
    Key { key_path: String, passphrase: Option<String> },
    Agent,
}

/// 从 SshConfig 构造 SshAuthMethod（统一复用，避免各处重复逻辑）
pub fn build_ssh_auth(ssh_cfg: &crate::model::SshConfig) -> Result<SshAuthMethod, String> {
    match ssh_cfg.auth {
        Some(crate::model::SshAuth::Agent) => Ok(SshAuthMethod::Agent),
        Some(crate::model::SshAuth::Key) => {
            let key_path = ssh_cfg.key_path.as_ref()
                .filter(|p| !p.is_empty())
                .ok_or_else(|| "[auth] SSH 公钥认证已选择，但未填写私钥路径".to_string())?;
            Ok(SshAuthMethod::Key {
                key_path: key_path.clone(),
                passphrase: ssh_cfg.password.clone(),
            })
        }
        _ => {
            // 默认使用密码认证（包括 auth=None 或 auth=Password）
            let pw = ssh_cfg.password.as_ref()
                .filter(|p| !p.is_empty())
                .ok_or_else(|| "[auth] SSH 密码为空，请填写密码或选择私钥 / ssh-agent 认证".to_string())?;
            Ok(SshAuthMethod::Password(pw.clone()))
        }
    }
}

/// 通用 ssh-agent 认证流程（Unix 域套接字与 Windows Named Pipe 共用）
async fn authenticate_with_agent_client<S>(
    handle: &mut client::Handle<ClientHandler>,
    ssh_user: &str,
    ssh_host: &str,
    ssh_port: u16,
    mut agent: russh_keys::agent::client::AgentClient<S>,
) -> Result<bool, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let keys = agent.request_identities().await.map_err(|e| {
        format!(
            "[auth] 读取 ssh-agent 密钥列表失败（{}）。请先执行 `ssh-add` 加载私钥。",
            e
        )
    })?;
    if keys.is_empty() {
        return Err(
            "[auth] ssh-agent 中当前没有任何已加载的密钥。请先在终端执行 `ssh-add ~/.ssh/id_ed25519` 后重试。"
                .to_string(),
        );
    }

    let mut authed = false;
    let mut last_err: Option<String> = None;
    for key in keys {
        let (returned_agent, res) = handle.authenticate_future(ssh_user, key, agent).await;
        agent = returned_agent;
        match res {
            Ok(true) => {
                authed = true;
                break;
            }
            Ok(false) => {}
            Err(e) => {
                last_err = Some(e.to_string());
            }
        }
    }
    if !authed {
        if let Some(err) = last_err {
            return Err(format!(
                "[auth] ssh-agent 认证失败（用户「{}」@ {}:{}）：{}",
                ssh_user, ssh_host, ssh_port, err
            ));
        }
    }
    Ok(authed)
}

/// 统一执行 SSH 认证（支持密码、私钥文件与系统 ssh-agent）
async fn authenticate_ssh_handle(
    handle: &mut client::Handle<ClientHandler>,
    ssh_user: &str,
    ssh_host: &str,
    ssh_port: u16,
    auth: &SshAuthMethod,
) -> Result<(), String> {
    let ok = match auth {
        SshAuthMethod::Password(pw) => handle
            .authenticate_password(ssh_user, pw)
            .await
            .map_err(|e| {
                format!(
                    "[auth] SSH 认证错误（用户「{}」@ {}:{}）：{}",
                    ssh_user, ssh_host, ssh_port, e
                )
            })?,
        SshAuthMethod::Key {
            key_path,
            passphrase,
        } => {
            let data = fs::read_to_string(key_path).map_err(|e| {
                format!(
                    "[auth] 私钥文件不存在或无法读取：{}\n原因：{}\n请确认私钥路径正确，且文件存在且有读权限。",
                    key_path, e
                )
            })?;

            let pair_result = if let Some(pw) = passphrase {
                if pw.is_empty() {
                    None
                } else {
                    Some(russh_keys::decode_secret_key(&data, Some(pw.as_str())))
                }
            } else {
                None
            };

            let pair = match pair_result {
                Some(Ok(p)) => p,
                Some(Err(e)) if e.to_string().contains("passphrase") => {
                    return Err("[auth] 私钥 passphrase 错误。请检查 passphrase 是否正确。".to_string());
                }
                Some(Err(e)) => {
                    return Err(format!(
                        "[auth] 私钥格式解析失败（{}）：{}\n支持的格式：OpenSSH 私钥（-----BEGIN OPENSSH PRIVATE KEY-----）、PEM（-----BEGIN RSA PRIVATE KEY-----）。请确认文件是私钥而非公钥或证书。",
                        key_path, e
                    ));
                }
                None => match russh_keys::decode_secret_key(&data, None) {
                    Ok(p) => p,
                    Err(e)
                        if e.to_string().contains("passphrase")
                            || e.to_string().contains("encrypted") =>
                    {
                        return Err(
                            "[auth] 私钥有 passphrase 保护，但未填写。请在 SSH 配置中填写 passphrase。"
                                .to_string(),
                        );
                    }
                    Err(e) => {
                        return Err(format!(
                            "[auth] 私钥格式解析失败（{}）：{}\n支持的格式：OpenSSH 私钥（-----BEGIN OPENSSH PRIVATE KEY-----）、PEM（-----BEGIN RSA PRIVATE KEY-----）。请确认文件是私钥而非公钥或证书。",
                            key_path, e
                        ));
                    }
                },
            };

            handle
                .authenticate_publickey(ssh_user, Arc::new(pair))
                .await
                .map_err(|e| {
                    format!(
                        "[auth] SSH 认证错误（用户「{}」@ {}:{}）：{}",
                        ssh_user, ssh_host, ssh_port, e
                    )
                })?
        }
        SshAuthMethod::Agent => {
            #[cfg(unix)]
            {
                let agent = russh_keys::agent::client::AgentClient::connect_env()
                    .await
                    .map_err(|e| {
                        format!(
                            "[auth] 无法连接本机 ssh-agent（{}）。请确认 SSH_AUTH_SOCK 已设置且 ssh-agent 正在运行（可执行 `ssh-add -l` 检查）。",
                            e
                        )
                    })?;
                authenticate_with_agent_client(handle, ssh_user, ssh_host, ssh_port, agent).await?
            }
            #[cfg(windows)]
            {
                let pipe_name = std::env::var("SSH_AUTH_SOCK")
                    .ok()
                    .filter(|v| v.starts_with(r"\\.\pipe\"))
                    .unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".to_string());
                let pipe = tokio::net::windows::named_pipe::ClientOptions::new()
                    .open(&pipe_name)
                    .map_err(|e| {
                        format!(
                            "[auth] 无法连接 Windows OpenSSH Agent 管道（{}）：{}。请确认系统服务「OpenSSH Authentication Agent」已启动并已执行 `ssh-add`。",
                            pipe_name, e
                        )
                    })?;
                let agent = russh_keys::agent::client::AgentClient::connect(pipe);
                authenticate_with_agent_client(handle, ssh_user, ssh_host, ssh_port, agent).await?
            }
            #[cfg(not(any(unix, windows)))]
            {
                return Err(
                    "[auth] 当前平台暂不支持原生 ssh-agent 认证，请切换为「私钥文件」认证方式。"
                        .to_string(),
                );
            }
        }
    };

    if !ok {
        let detail = match auth {
            SshAuthMethod::Password(_) => "密码错误（请确认密码无误，注意区分大小写）",
            SshAuthMethod::Key { .. } => {
                "公钥未获授权（服务器上没有对应的公钥）。请将公钥添加到服务器 ~/.ssh/authorized_keys，并确认私钥与该服务器对应。"
            }
            SshAuthMethod::Agent => {
                "ssh-agent 中已加载的公钥均未被目标服务器接受。请确认已通过 `ssh-add` 加载对应密钥，且公钥已写入服务器 ~/.ssh/authorized_keys。"
            }
        };
        return Err(format!(
            "[auth] SSH 认证失败（用户「{}」@ {}:{}）：{}",
            ssh_user, ssh_host, ssh_port, detail
        ));
    }

    Ok(())
}

/// SSH 隧道（暴露给外部）
#[derive(Clone)]
pub struct SshTunnel {
    #[allow(dead_code)]
    pub conn_id: String,
    /// 本机转发端口（数据库客户端连接 127.0.0.1:local_port）
    pub local_port: u16,
    _manager: Option<Arc<SshTunnelManager>>,
}

/// SSH 隧道管理器
pub struct SshTunnelManager {
    tunnels: RwLock<HashMap<String, SshTunnel>>,
    close_signals: RwLock<HashMap<String, oneshot::Sender<()>>>,
}

impl Default for SshTunnelManager {
    fn default() -> Self {
        Self {
            tunnels: RwLock::new(HashMap::new()),
            close_signals: RwLock::new(HashMap::new()),
        }
    }
}

impl SshTunnelManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// 建立 SSH 隧道（本地端口转发）
    ///
    /// 错误信息带 [stage] 前缀，供调用方分类错误阶段：
    ///   [net] / [ssh_protocol] / [auth] / [tunnel]
    pub async fn open_tunnel(
        &self,
        conn_id: String,
        ssh_host: &str,
        ssh_port: u16,
        ssh_user: &str,
        auth: SshAuthMethod,
        db_host: &str,
        db_port: u16,
    ) -> Result<SshTunnel, String> {
        self.close_tunnel(&conn_id).await;

        // ── 阶段1：网络连通性探测（支持 IP 与域名）──────────────────────────────
        let ssh_addr: SocketAddr = resolve_ssh_addr(ssh_host, ssh_port).await?;

        // 先做 TCP 连通性探测（不触发 SSH 协议），让错误更精确
        match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            TcpStream::connect(&ssh_addr),
        )
        .await
        {
            Err(_) => {
                return Err(format!("[net] TCP 连接超时（5秒）：无法连接到 {}:{}。\n可能原因：\n  ① SSH 服务器不存在或已关机\n  ② 主机地址或 SSH 端口填写错误（默认 22）\n  ③ 防火墙屏蔽了该端口\n  ④ 网络不通（如 VPN 未连接、限流）", ssh_host, ssh_port));
            }
            Ok(Err(e)) => {
                let msg = if e.kind() == std::io::ErrorKind::ConnectionRefused {
                    format!("[net] 连接被拒绝（{}:{}）：服务器端口未开放或未运行 SSH 服务。\n可能原因：\n  ① SSH 端口不是 22，请确认实际 SSH 端口\n  ② SSH 服务已停止\n  ③ 防火墙规则阻止了入站连接", ssh_host, ssh_port)
                } else if e.kind() == std::io::ErrorKind::TimedOut {
                    format!("[net] TCP 连接超时（5秒）：无法连接到 {}:{}。\n可能原因：\n  ① SSH 服务器不存在或已关机\n  ② 主机地址或 SSH 端口填写错误（默认 22）\n  ③ 防火墙屏蔽了该端口\n  ④ 网络不通", ssh_host, ssh_port)
                } else if e.kind() == std::io::ErrorKind::ConnectionReset {
                    format!("[net] 连接被重置（{}:{}）：TCP 握手后连接意外断开，可能不是 SSH 服务，请确认端口填写正确。", ssh_host, ssh_port)
                } else {
                    format!("[net] 网络异常（{}:{}）：{}", ssh_host, ssh_port, e)
                };
                return Err(msg);
            }
            Ok(Ok(_)) => {
                // TCP 连通，继续 SSH 协议层
            }
        }

        // ── 阶段2：SSH 连接建立 ───────────────────────────────────────────────
        let config = Arc::new(client::Config {
            inactivity_timeout: Some(std::time::Duration::from_secs(30)),
            keepalive_interval: Some(std::time::Duration::from_secs(10)),
            keepalive_max: 5,
            ..<_>::default()
        });

        let host_id = format!("{}:{}", ssh_host.trim().to_ascii_lowercase(), ssh_port);
        let mismatch_err: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let handler = ClientHandler {
            host_id,
            mismatch_error: Arc::clone(&mismatch_err),
        };
        let mut handle: client::Handle<ClientHandler> = match tokio::time::timeout(
            std::time::Duration::from_secs(10),
            client::connect(config, ssh_addr, handler),
        )
        .await
        {
            Ok(Ok(h)) => h,
            Ok(Err(e)) => {
                if let Some(msg) = mismatch_err.lock().ok().and_then(|mut g| g.take()) {
                    return Err(msg);
                }
                return Err(format!(
                    "[ssh_protocol] SSH 协议错误（{}:{}）：{}\n可能原因：\n  ① 端口不是 SSH 服务（如 Telnet、RDP）\n  ② 服务器 SSH 版本过旧或加密算法不兼容",
                    ssh_host, ssh_port, e
                ));
            }
            Err(_) => {
                return Err(format!(
                    "[ssh_protocol] SSH 协议协商超时（10秒）：TCP 连接成功但 SSH 握手无响应，请检查 {}:{} 是否真的是 SSH 服务。",
                    ssh_host, ssh_port
                ));
            }
        };

        // ── 阶段3：SSH 认证 ──────────────────────────────────────────────────
        authenticate_ssh_handle(&mut handle, ssh_user, ssh_host, ssh_port, &auth).await?;

        // ── 阶段4：端口转发 + 数据库连接测试 ─────────────────────────────────
        let handle = Arc::new(handle);

        // 在本机监听一个端口（本地端口转发入口）
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!(
                "[tunnel] 本地端口绑定失败：{}。请关闭占用端口的程序，或重启应用重新分配端口。", e
            ))?;

        let local_port = listener
            .local_addr()
            .map_err(|e| format!("[tunnel] 获取监听端口失败：{}", e))?
            .port();

        // 提前测试 SSH 通道能否打到数据库（提前失败感知）
        let channel_test = handle
            .channel_open_direct_tcpip(
                db_host,
                db_port as u32,
                "127.0.0.1",
                local_port as u32,
            )
            .await;

        match channel_test {
            Ok(channel) => {
                // 通道建立成功，关闭测试通道（不等数据转发）
                let _ = channel.close().await;
            }
            Err(e) => {
                let raw = e.to_string();
                let lower = raw.to_ascii_lowercase();
                if lower.contains("connectfailed") || lower.contains("connect failed") || lower.contains("refused") {
                    return Err(format!(
                        "[ssh_tunnel] SSH 跳板机已登录成功，但跳板机无法连接目标数据库 {}:{}（{}）。请确认数据库地址在跳板机内网可达、服务已启动且安全组已放行跳板机。",
                        db_host, db_port, raw
                    ));
                }
                if lower.contains("administrativelyprohibited") || lower.contains("prohibited") {
                    return Err(format!(
                        "[ssh_tunnel] SSH 服务器拒绝建立端口转发通道（{}）：服务端可能关闭了 AllowTcpForwarding 或限制了转发目标。",
                        raw
                    ));
                }
                return Err(format!(
                    "[ssh_tunnel] SSH 隧道转发到 {}:{} 失败：{}",
                    db_host, db_port, raw
                ));
            }
        }

        // 创建关闭信号
        let (close_tx, close_rx) = oneshot::channel();
        let stopping = Arc::new(AtomicBool::new(false));

        // 为各后台子任务提前 clone 引用
        let handle_for_accept = handle.clone();
        let handle_for_close = handle.clone();
        let listener_for_close = listener;
        let stopping_for_accept = stopping.clone();

        let db_host = db_host.to_string();
        let db_port = db_port;
        let local_port = local_port;

        // 启动后台任务：接受本机连接并转发到 SSH 隧道
        // 注意：TcpListener::bind 是同步完成的，bind 成功后端口即已在监听，
        // 因此无需等待 accept()，直接返回 local_port 即可（避免死锁）。
        tokio::spawn(async move {
            let accept_loop = async {
                let listener = listener_for_close;
                loop {
                    if stopping_for_accept.load(Ordering::SeqCst) {
                        break;
                    }
                    let (stream, _addr) = match listener.accept().await {
                        Ok(pair) => pair,
                        Err(_) => break,
                    };
                    let handle = handle_for_accept.clone();
                    let db_host = db_host.clone();
                    tokio::spawn(async move {
                        let _ = forward_stream(handle, stream, &db_host, db_port, local_port).await;
                    });
                }
            };

            tokio::select! {
                biased;

                // 收到关闭信号 → 停止接受并优雅断开 SSH 会话
                _ = close_rx => {
                    stopping.store(true, Ordering::SeqCst);
                    let _ = handle_for_close.disconnect(russh::Disconnect::ByApplication, "", "zh-CN").await;
                }

                // 会话异常结束（连接循环自然退出）
                _ = accept_loop => {}
            }
        });

        let tunnel = SshTunnel {
            conn_id: conn_id.clone(),
            local_port,
            _manager: None,
        };

        // 注册到管理器
        {
            let mut tunnels = self.tunnels.write().await;
            tunnels.insert(conn_id.clone(), tunnel.clone());
        }
        {
            let mut close_signals = self.close_signals.write().await;
            close_signals.insert(conn_id.clone(), close_tx);
        }

        Ok(tunnel)
    }

    /// 测试 SSH 连接（仅验证 SSH 服务器可达 + 认证通过，不建立端口转发）
    pub async fn test_ssh(
        ssh_host: &str,
        ssh_port: u16,
        ssh_user: &str,
        auth: SshAuthMethod,
    ) -> Result<(), String> {
        // 阶段1：网络连通性（支持 IP 与域名）
        let ssh_addr: SocketAddr = resolve_ssh_addr(ssh_host, ssh_port).await?;

        match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            TcpStream::connect(&ssh_addr),
        )
        .await
        {
            Err(_) => {
                return Err(format!("[net] TCP 连接超时（5秒）：无法连接到 {}:{}。\n可能原因：\n  ① SSH 服务器不存在或已关机\n  ② 主机地址或 SSH 端口填写错误（默认 22）\n  ③ 防火墙屏蔽了该端口", ssh_host, ssh_port));
            }
            Ok(Err(e)) => {
                let msg = if e.kind() == std::io::ErrorKind::ConnectionRefused {
                    format!("[net] 连接被拒绝（{}:{}）：服务器端口未开放或未运行 SSH 服务。\n可能原因：\n  ① SSH 端口不是 22，请确认实际端口\n  ② SSH 服务已停止\n  ③ 防火墙规则阻止了入站连接", ssh_host, ssh_port)
                } else if e.kind() == std::io::ErrorKind::TimedOut {
                    format!("[net] TCP 连接超时（5秒）：无法连接到 {}:{}。", ssh_host, ssh_port)
                } else if e.kind() == std::io::ErrorKind::ConnectionReset {
                    format!("[net] 连接被重置（{}:{}）：可能不是 SSH 服务。", ssh_host, ssh_port)
                } else {
                    format!("[net] 网络异常（{}:{}）：{}", ssh_host, ssh_port, e)
                };
                return Err(msg);
            }
            Ok(Ok(_)) => {}
        }

        // 阶段2：SSH 协议
        let config = Arc::new(client::Config {
            inactivity_timeout: Some(std::time::Duration::from_secs(10)),
            ..<_>::default()
        });

        let host_id = format!("{}:{}", ssh_host.trim().to_ascii_lowercase(), ssh_port);
        let mismatch_err: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let handler = ClientHandler {
            host_id,
            mismatch_error: Arc::clone(&mismatch_err),
        };
        let mut handle: client::Handle<ClientHandler> = match tokio::time::timeout(
            std::time::Duration::from_secs(10),
            client::connect(config, ssh_addr, handler),
        )
        .await
        {
            Ok(Ok(h)) => h,
            Ok(Err(e)) => {
                if let Some(msg) = mismatch_err.lock().ok().and_then(|mut g| g.take()) {
                    return Err(msg);
                }
                return Err(format!(
                    "[ssh_protocol] SSH 协议错误（{}:{}）：{}\n可能原因：端口不是 SSH 服务（如 Telnet、RDP）。",
                    ssh_host, ssh_port, e
                ));
            }
            Err(_) => {
                return Err(format!(
                    "[ssh_protocol] SSH 协议协商超时（10秒）：TCP 连接成功但 SSH 握手无响应，请检查 {}:{} 是否真的是 SSH 服务。",
                    ssh_host, ssh_port
                ));
            }
        };

        // 阶段3：认证
        authenticate_ssh_handle(&mut handle, ssh_user, ssh_host, ssh_port, &auth).await?;

        let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "zh-CN").await;
        Ok(())
    }

    /// 关闭指定隧道
    pub async fn close_tunnel(&self, conn_id: &str) {
        let tx = {
            let mut close_signals = self.close_signals.write().await;
            close_signals.remove(conn_id)
        };
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
        let mut tunnels = self.tunnels.write().await;
        tunnels.remove(conn_id);
    }

    /// 关闭全部隧道
    #[allow(dead_code)]
    pub async fn close_all(&self) {
        let txs: Vec<_> = {
            let mut close_signals = self.close_signals.write().await;
            close_signals.drain().collect()
        };
        for (_, tx) in txs {
            let _ = tx.send(());
        }
        let mut tunnels = self.tunnels.write().await;
        tunnels.clear();
    }

    /// 获取转发端口
    #[allow(dead_code)]
    pub async fn get_port(&self, conn_id: &str) -> Option<u16> {
        let tunnels = self.tunnels.read().await;
        tunnels.get(conn_id).map(|t| t.local_port)
    }
}

/// 打开临时 SSH 隧道（不注册到管理器，用于 schema 查询等短生命周期场景）
pub async fn open_ssh_tunnel_internal(
    ssh_host: &str,
    ssh_port: u16,
    ssh_user: &str,
    auth: SshAuthMethod,
    db_host: &str,
    db_port: u16,
) -> Result<SshTunnel, String> {
    let manager = Arc::new(SshTunnelManager::new());
    let mut tunnel = manager
        .open_tunnel(
            "temp-ssh".to_string(),
            ssh_host,
            ssh_port,
            ssh_user,
            auth,
            db_host,
            db_port,
        )
        .await?;
    tunnel._manager = Some(manager);
    Ok(tunnel)
}

/// 本地 socket 与 SSH direct-tcpip 通道的双向转发
async fn forward_stream(
    handle: Arc<client::Handle<ClientHandler>>,
    mut stream: TcpStream,
    db_host: &str,
    db_port: u16,
    origin_port: u16,
) -> Result<(), String> {
    let channel = handle
        .channel_open_direct_tcpip(
            db_host,
            db_port as u32,
            "127.0.0.1",
            origin_port as u32,
        )
        .await
        .map_err(|e| format!("打开 SSH 数据通道失败: {}", e))?;

    let mut channel_stream = channel.into_stream();

    match copy_bidirectional(&mut stream, &mut channel_stream).await {
        Ok(_) => {}
        Err(_) => {}
    }

    Ok(())
}

// ──────────────────────────────────────────────────────────────────────────────
// russh Handler
// ──────────────────────────────────────────────────────────────────────────────

struct ClientHandler {
    host_id: String,
    mismatch_error: Arc<StdMutex<Option<String>>>,
}

#[async_trait]
impl Handler for ClientHandler {
    type Error = russh::Error;

    /// TOFU 主机公钥校验：首次连接记录 SHA-256 指纹，后续若指纹变化立即拒绝防止 MITM
    async fn check_server_key(
        &mut self,
        server_public_key: &russh_keys::key::PublicKey,
    ) -> Result<bool, Self::Error> {
        let fingerprint = format!("SHA256:{}", server_public_key.fingerprint());
        let path = known_hosts_path();
        match verify_or_trust_host_key(&path, &self.host_id, &fingerprint) {
            Ok(()) => Ok(true),
            Err(msg) => {
                if let Ok(mut guard) = self.mismatch_error.lock() {
                    *guard = Some(msg);
                }
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tofu_records_first_host_key_and_rejects_changed_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ssh_known_hosts.json");
        assert!(verify_or_trust_host_key(&path, "bastion.example:22", "SHA256:aaa").is_ok());
        assert!(verify_or_trust_host_key(&path, "bastion.example:22", "SHA256:aaa").is_ok());
        let err = verify_or_trust_host_key(&path, "bastion.example:22", "SHA256:bbb").unwrap_err();
        assert!(err.contains("指纹不匹配"));
        assert!(err.contains("SHA256:aaa"));
        assert!(err.contains("SHA256:bbb"));
    }

    #[test]
    fn build_ssh_auth_supports_agent_mode() {
        let cfg = crate::model::SshConfig {
            enabled: true,
            host: "bastion.example.com".into(),
            port: 22,
            user: "ops".into(),
            auth: Some(crate::model::SshAuth::Agent),
            password: None,
            key_path: None,
        };
        assert!(matches!(build_ssh_auth(&cfg), Ok(SshAuthMethod::Agent)));
    }
}

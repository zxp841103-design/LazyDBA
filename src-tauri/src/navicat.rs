// M4: 解析 Navicat 导出的 .ncx 连接配置文件
// 支持 Navicat 11 (Blowfish CBC) 和 Navicat 12+ (AES-128-CBC) 密码解密
// XML 结构: <Connections Ver="1.x"><Connection .../></Connections>
use crate::model::{ConnectionConfig, DbKind, SshAuth, SshConfig};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::path::Path;
use uuid::Uuid;

// ─── 密码解密 ────────────────────────────────────────────────────────────────

mod navicat_pwd {
    use aes::Aes128;
    use blowfish::Blowfish;
    use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};

    type BfCbcDec = cbc::Decryptor<Blowfish>;
    type Aes128CbcDec = cbc::Decryptor<Aes128>;

    /// Navicat 11: Blowfish CBC 解密（纯 Rust 实现）
    pub fn decrypt_v11(encrypted: &str) -> Result<String, String> {
        let mut buf = hex::decode(encrypted.trim())
            .map_err(|e| format!("Hex decode failed: {}", e))?;
        if buf.is_empty() || buf.len() % 8 != 0 {
            return Err("Invalid Blowfish ciphertext length".to_string());
        }

        let key = super::blowfish_key();
        let iv: [u8; 8] = hex::decode("d9c7c3c8870d64bd")
            .map_err(|e| format!("IV hex decode failed: {}", e))?
            .try_into()
            .map_err(|_| "IV must be 8 bytes")?;

        let unpadded = BfCbcDec::new_from_slices(&key, &iv)
            .map_err(|e| format!("Blowfish init failed: {}", e))?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map_err(|e| format!("Blowfish decrypt failed: {}", e))?;

        Ok(String::from_utf8_lossy(unpadded).to_string())
    }

    /// Navicat 12+: AES-128-CBC 解密（纯 Rust 实现）
    pub fn decrypt_v12(encrypted: &str) -> Result<String, String> {
        const AES_KEY: &[u8; 16] = b"libcckeylibcckey";
        const AES_IV: &[u8; 16] = b"libcciv libcciv ";

        let mut buf = hex::decode(encrypted.trim())
            .map_err(|e| format!("Hex decode failed: {}", e))?;
        if buf.is_empty() || buf.len() % 16 != 0 {
            return Err("Invalid AES ciphertext length".to_string());
        }

        let unpadded = Aes128CbcDec::new_from_slices(AES_KEY, AES_IV)
            .map_err(|e| format!("AES init failed: {}", e))?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map_err(|e| format!("AES decrypt failed: {}", e))?;

        Ok(String::from_utf8_lossy(unpadded).to_string())
    }

    /// 自动探测：优先 Navicat 12+ AES，失败则回退 Navicat 11 Blowfish
    pub fn decrypt(encrypted: &str) -> Result<String, String> {
        let trimmed = encrypted.trim();
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        match decrypt_v12(trimmed) {
            Ok(pwd) if !pwd.is_empty() => Ok(pwd),
            _ => decrypt_v11(trimmed),
        }
    }
}

/// Navicat 11 Blowfish 固定密钥派生（来自 "3DC5CA39" 字符串哈希）
fn blowfish_key() -> [u8; 20] {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h1 = DefaultHasher::new();
    let mut h2 = DefaultHasher::new();
    "3DC5CA39".hash(&mut h1);
    "3DC5CA39".hash(&mut h2);
    let a = h1.finish();
    let b = h2.finish();
    let c = a.wrapping_add(b).wrapping_mul(0x9e3779b9);
    let d = a ^ (a >> 20) ^ (b >> 12);
    [
        (a & 0xff) as u8,
        ((a >> 8) & 0xff) as u8,
        ((a >> 16) & 0xff) as u8,
        ((a >> 24) & 0xff) as u8,
        (b & 0xff) as u8,
        ((b >> 8) & 0xff) as u8,
        ((b >> 16) & 0xff) as u8,
        ((b >> 24) & 0xff) as u8,
        (c & 0xff) as u8,
        ((c >> 8) & 0xff) as u8,
        ((c >> 16) & 0xff) as u8,
        ((c >> 24) & 0xff) as u8,
        (d & 0xff) as u8,
        ((d >> 8) & 0xff) as u8,
        ((d >> 16) & 0xff) as u8,
        ((d >> 24) & 0xff) as u8,
        ((a >> 32) & 0xff) as u8,
        ((a >> 40) & 0xff) as u8,
        ((a >> 48) & 0xff) as u8,
        ((a >> 56) & 0xff) as u8,
    ]
}

// ─── XML 解析 ───────────────────────────────────────────────────────────────

/// Navicat .ncx 中单个 Connection 的原始字段
#[derive(Debug, Default)]
struct NavicatRaw {
    conn_type: Option<String>,
    connection_name: Option<String>,
    host: Option<String>,
    port: Option<String>,
    database: Option<String>,
    username: Option<String>,
    password: Option<String>,
    save_password: Option<String>,
    // SSH
    ssh_enabled: Option<String>,
    ssh_host: Option<String>,
    ssh_port: Option<String>,
    ssh_username: Option<String>,
    ssh_password: Option<String>,
    ssh_auth_method: Option<String>,
    ssh_private_key: Option<String>,
    ssh_save_password: Option<String>,
    ssh_passphrase: Option<String>,
    ssh_save_passphrase: Option<String>,
    // SSL
    ssl: Option<String>,
}

/// Navicat 连接类型 → DbKind
fn map_conn_type(ct: &str) -> Option<DbKind> {
    match ct.to_uppercase().as_str() {
        "MYSQL" => Some(DbKind::MySql),
        "MARIADB" | "MARIA" => Some(DbKind::MariaDb),
        "TIDB" => Some(DbKind::TiDb),
        "OCEANBASE" => Some(DbKind::OceanBase),
        "POSTGRESQL" | "PGSQL" | "POSTGRES" => Some(DbKind::Postgres),
        "SQLITE" | "SQLITE3" => Some(DbKind::Sqlite),
        "REDIS" => Some(DbKind::Redis),
        "MSSQL" | "SQLSERVER" => Some(DbKind::Mssql),
        "MONGODB" | "MONGO" => Some(DbKind::MongoDb),
        "CLICKHOUSE" => Some(DbKind::ClickHouse),
        "DUCKDB" => Some(DbKind::DuckDb),
        _ => None,
    }
}

/// 解析 Navicat .ncx 文件（文件路径）
#[allow(dead_code)]
pub fn parse_ncx(path: &Path) -> Result<Vec<ConnectionConfig>, String> {
    let content =
        std::fs::read_to_string(path).map_err(|e| format!("读取文件失败: {}", e))?;
    parse_ncx_content(&content)
}

/// 解析 Navicat .ncx XML 内容
pub fn parse_ncx_content(content: &str) -> Result<Vec<ConnectionConfig>, String> {
    let mut reader = Reader::from_str(content);
    reader.config_mut().trim_text(true);

    let mut connections: Vec<ConnectionConfig> = Vec::new();
    let mut buf = Vec::new();
    let mut current: Option<NavicatRaw> = None;
    let mut current_tag = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag == "Connection" {
                    current = Some(NavicatRaw::default());
                    // 解析 Connection 标签的属性（如 <Connection ConnType="MYSQL" Host="..."/>）
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref());
                        let v = String::from_utf8_lossy(&attr.value);
                        set_attr(current.as_mut().unwrap(), &k, &v);
                    }
                }
                current_tag = tag;
            }
            Ok(Event::End(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag == "Connection" {
                    if let Some(conn) = current.take() {
                        if let Some(cfg) = map_to_config(conn) {
                            connections.push(cfg);
                        }
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Empty(e)) => {
                // 自闭合标签，如 <SSH SSH="true" .../>
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag == "Connection" {
                    let mut conn = NavicatRaw::default();
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref());
                        let v = String::from_utf8_lossy(&attr.value);
                        set_attr(&mut conn, &k, &v);
                    }
                    if let Some(cfg) = map_to_config(conn) {
                        connections.push(cfg);
                    }
                } else if let Some(ref mut conn) = current {
                    // 自闭合子标签的属性（如 <SSH .../>）
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref());
                        let v = String::from_utf8_lossy(&attr.value);
                        set_attr(conn, &k, &v);
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(ref mut conn) = current {
                    let text = e
                        .unescape()
                        .map_err(|e| format!("XML unescape 失败: {}", e))?;
                    if !text.is_empty() {
                        set_text(conn, &current_tag, &text);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("XML 解析错误: {}", e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(connections)
}

/// 设置属性
fn set_attr(conn: &mut NavicatRaw, key: &str, value: &str) {
    match key {
        "ConnType" => conn.conn_type = Some(value.to_string()),
        "ConnectionName" => conn.connection_name = Some(value.to_string()),
        "Host" => conn.host = Some(value.to_string()),
        "Port" => conn.port = Some(value.to_string()),
        "Database" => conn.database = Some(value.to_string()),
        "UserName" => conn.username = Some(value.to_string()),
        "Password" => conn.password = Some(value.to_string()),
        "SavePassword" => conn.save_password = Some(value.to_string()),
        "SSH" => conn.ssh_enabled = Some(value.to_string()),
        "SSH_Host" => conn.ssh_host = Some(value.to_string()),
        "SSH_Port" => conn.ssh_port = Some(value.to_string()),
        "SSH_UserName" => conn.ssh_username = Some(value.to_string()),
        "SSH_Password" => conn.ssh_password = Some(value.to_string()),
        "SSH_AuthenMethod" | "SSH_AuthMethod" => conn.ssh_auth_method = Some(value.to_string()),
        "SSH_PrivateKey" | "SSH_PrivateKeyFile" => conn.ssh_private_key = Some(value.to_string()),
        "SSH_SavePassword" => conn.ssh_save_password = Some(value.to_string()),
        "SSH_PassPhrase" | "SSH_Passphrase" => conn.ssh_passphrase = Some(value.to_string()),
        "SSH_SavePassPhrase" | "SSH_SavePassphrase" => conn.ssh_save_passphrase = Some(value.to_string()),
        "SSL" => conn.ssl = Some(value.to_string()),
        _ => {}
    }
}

/// 设置文本内容
fn set_text(conn: &mut NavicatRaw, tag: &str, text: &str) {
    match tag {
        "ConnectionName" => conn.connection_name = Some(text.to_string()),
        "Host" => conn.host = Some(text.to_string()),
        "Port" => conn.port = Some(text.to_string()),
        "Database" => conn.database = Some(text.to_string()),
        "UserName" => conn.username = Some(text.to_string()),
        "Password" => conn.password = Some(text.to_string()),
        "SavePassword" => conn.save_password = Some(text.to_string()),
        "SSH" => conn.ssh_enabled = Some(text.to_string()),
        "SSH_Host" => conn.ssh_host = Some(text.to_string()),
        "SSH_Port" => conn.ssh_port = Some(text.to_string()),
        "SSH_UserName" => conn.ssh_username = Some(text.to_string()),
        "SSH_Password" => conn.ssh_password = Some(text.to_string()),
        "SSH_AuthenMethod" | "SSH_AuthMethod" => conn.ssh_auth_method = Some(text.to_string()),
        "SSH_PrivateKey" | "SSH_PrivateKeyFile" => conn.ssh_private_key = Some(text.to_string()),
        "SSH_SavePassword" => conn.ssh_save_password = Some(text.to_string()),
        "SSH_PassPhrase" | "SSH_Passphrase" => conn.ssh_passphrase = Some(text.to_string()),
        "SSH_SavePassPhrase" | "SSH_SavePassphrase" => conn.ssh_save_passphrase = Some(text.to_string()),
        "SSL" => conn.ssl = Some(text.to_string()),
        _ => {}
    }
}

// ─── 映射为 ConnectionConfig ─────────────────────────────────────────────────

fn map_to_config(raw: NavicatRaw) -> Option<ConnectionConfig> {
    let conn_type = raw.conn_type.as_deref()?;
    let kind = map_conn_type(conn_type)?;

    let now = chrono::Utc::now().to_rfc3339();

    // SQLite: "Database" 字段存文件路径
    if kind == DbKind::Sqlite {
        let db_path = raw.database.unwrap_or_default();
        if db_path.is_empty() {
            return None;
        }
        return Some(ConnectionConfig {
            id: Uuid::new_v4().to_string(),
            name: raw.connection_name.unwrap_or_else(|| db_path.clone()),
            group: None,
            kind,
            host: String::new(),
            port: None,
            database: db_path,
            username: None,
            password: None,
            ssl: None,
            ssl_mode: None,
            ssl_ca_path: None,
            ssl_cert_path: None,
            ssl_key_path: None,
            ssh: None,
            env: None,
            read_only: Some(false),
            created_at: now.clone(),
            updated_at: now,
        });
    }

    // 非 SQLite 必须有 host
    let host = raw.host.as_deref()?;
    if host.is_empty() {
        return None;
    }

    let port: Option<u16> = raw
        .port
        .as_ref()
        .and_then(|p| p.parse().ok())
        .or(kind.default_port());

    // 解密数据库密码（仅当 SavePassword=true 时）
    let password = raw
        .save_password
        .as_ref()
        .and_then(|sp| {
            if sp.eq_ignore_ascii_case("true") || sp == "1" {
                Some(())
            } else {
                None
            }
        })
        .and_then(|()| raw.password.as_ref())
        .and_then(|pwd| {
            if pwd.is_empty() {
                None
            } else {
                Some(navicat_pwd::decrypt(pwd).unwrap_or_default())
            }
        });

    let is_truthy = |v: &Option<String>| {
        v.as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("true") || s == "1")
    };

    // 解密 SSH 密码与私钥 passphrase（公钥认证时优先取 SSH_PassPhrase，否则回退 SSH_Password）
    let decrypt_optional = |save_flag: &Option<String>, val: &Option<String>| -> Option<String> {
        let raw_val = val.as_deref()?.trim();
        if raw_val.is_empty() {
            return None;
        }
        // Navicat 部分版本省略 SavePassword 但直接给出密文，有显式 false/0 时才跳过
        let explicitly_disabled = save_flag
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("false") || s == "0");
        if explicitly_disabled {
            return None;
        }
        navicat_pwd::decrypt(raw_val).ok().filter(|p| !p.is_empty())
    };

    let ssh_pwd = decrypt_optional(&raw.ssh_save_password, &raw.ssh_password);
    let ssh_passphrase = decrypt_optional(&raw.ssh_save_passphrase, &raw.ssh_passphrase);

    // SSH 配置（修复：不得对 ssh_enabled 使用 ? 导致无 SSH 属性的普通连接被静默丢弃）
    let ssh_enabled = is_truthy(&raw.ssh_enabled);
    let has_ssh_host = raw.ssh_host.as_deref().is_some_and(|h| !h.trim().is_empty());
    let ssh = if ssh_enabled || has_ssh_host {
        let auth = match raw.ssh_auth_method.as_deref().map(|s| s.trim().to_ascii_uppercase()).as_deref() {
            Some("PRIVATEKEY") | Some("KEY") | Some("PUBLICKEY") | Some("1") => SshAuth::Key,
            _ => {
                if raw.ssh_private_key.as_deref().is_some_and(|k| !k.trim().is_empty()) && ssh_pwd.is_none() {
                    SshAuth::Key
                } else {
                    SshAuth::Password
                }
            }
        };
        let effective_ssh_secret = match auth {
            SshAuth::Key => ssh_passphrase.or(ssh_pwd),
            SshAuth::Password => ssh_pwd,
            SshAuth::Agent => None,
        };
        Some(SshConfig {
            enabled: ssh_enabled || has_ssh_host,
            host: raw.ssh_host.unwrap_or_default(),
            port: raw
                .ssh_port
                .as_ref()
                .and_then(|p| p.parse().ok())
                .unwrap_or(22),
            user: raw.ssh_username.unwrap_or_default(),
            auth: Some(auth),
            password: effective_ssh_secret,
            key_path: raw.ssh_private_key.filter(|k| !k.trim().is_empty()),
        })
    } else {
        None
    };

    Some(ConnectionConfig {
        id: Uuid::new_v4().to_string(),
        name: raw.connection_name.unwrap_or_else(|| host.to_string()),
        group: None,
        kind,
        host: host.to_string(),
        port,
        database: raw.database.unwrap_or_default(),
        username: raw.username,
        password,
        ssl: raw.ssl.as_ref().map(|s| s.eq_ignore_ascii_case("true")),
        ssl_mode: raw.ssl.as_ref().map(|s| {
            if s.eq_ignore_ascii_case("true") {
                "require".to_string()
            } else {
                "disable".to_string()
            }
        }),
        ssl_ca_path: None,
        ssl_cert_path: None,
        ssl_key_path: None,
        ssh,
        env: None,
        read_only: Some(false),
        created_at: now.clone(),
        updated_at: now,
    })
}

// ─── Tauri 命令 ─────────────────────────────────────────────────────────────

use tauri::command;

/// 导入 Navicat .ncx 连接文件
/// content: XML 文件内容（由前端读取文件后传入）
/// 返回解析出的所有连接配置（密码已解密，已转为本工具格式）
#[command]
pub fn navicat_import(content: String) -> Result<Vec<ConnectionConfig>, String> {
    let configs = parse_ncx_content(&content)?;

    if configs.is_empty() {
        return Err(
            "未找到可导入的连接（可能为不支持的数据库类型，或文件为空）".to_string(),
        );
    }

    Ok(configs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::Aes128;
    use blowfish::Blowfish;
    use cbc::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};

    #[test]
    fn navicat_v12_and_v11_pure_rust_decrypt_roundtrip() {
        let secret = b"s3cr3t!Pass";

        // Navicat 12+ AES-128-CBC
        let mut aes_buf = [0u8; 32];
        aes_buf[..secret.len()].copy_from_slice(secret);
        let aes_ct = cbc::Encryptor::<Aes128>::new_from_slices(b"libcckeylibcckey", b"libcciv libcciv ")
            .unwrap()
            .encrypt_padded_mut::<Pkcs7>(&mut aes_buf, secret.len())
            .unwrap();
        let aes_hex = hex::encode(aes_ct);
        assert_eq!(navicat_pwd::decrypt_v12(&aes_hex).unwrap(), "s3cr3t!Pass");
        assert_eq!(navicat_pwd::decrypt(&aes_hex).unwrap(), "s3cr3t!Pass");

        // Navicat 11 Blowfish-CBC
        let key = blowfish_key();
        let iv = hex::decode("d9c7c3c8870d64bd").unwrap();
        let mut bf_buf = [0u8; 24];
        bf_buf[..secret.len()].copy_from_slice(secret);
        let bf_ct = cbc::Encryptor::<Blowfish>::new_from_slices(&key, &iv)
            .unwrap()
            .encrypt_padded_mut::<Pkcs7>(&mut bf_buf, secret.len())
            .unwrap();
        let bf_hex = hex::encode(bf_ct);
        assert_eq!(navicat_pwd::decrypt_v11(&bf_hex).unwrap(), "s3cr3t!Pass");
    }

    #[test]
    fn parse_ncx_preserves_non_ssh_and_full_ssh_configs() {
        let mut pw_buf = [0u8; 32];
        let secret = b"sshPass99";
        pw_buf[..secret.len()].copy_from_slice(secret);
        let enc_hex = hex::encode(
            cbc::Encryptor::<Aes128>::new_from_slices(b"libcckeylibcckey", b"libcciv libcciv ")
                .unwrap()
                .encrypt_padded_mut::<Pkcs7>(&mut pw_buf, secret.len())
                .unwrap(),
        );

        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <Connections Ver="1.1">
              <Connection ConnectionName="DirectPG" ConnType="POSTGRESQL" Host="10.0.0.1" Port="5432" Database="app" UserName="pg" />
              <Connection ConnectionName="SshKeyMySQL" ConnType="MYSQL" Host="127.0.0.1" Port="3306" Database="shop" UserName="root"
                SSH="1" SSH_Host="bastion.example" SSH_Port="2222" SSH_UserName="ops"
                SSH_AuthenMethod="PublicKey" SSH_PrivateKeyFile="/home/ops/.ssh/id_ed25519"
                SSH_SavePassPhrase="true" SSH_PassPhrase="{enc_hex}" />
            </Connections>"#
        );

        let conns = parse_ncx_content(&xml).unwrap();
        assert_eq!(conns.len(), 2);
        assert_eq!(conns[0].name, "DirectPG");
        assert!(conns[0].ssh.is_none());

        let ssh = conns[1].ssh.as_ref().expect("SSH config should be imported");
        assert!(ssh.enabled);
        assert_eq!(ssh.host, "bastion.example");
        assert_eq!(ssh.port, 2222);
        assert_eq!(ssh.user, "ops");
        assert_eq!(ssh.auth, Some(SshAuth::Key));
        assert_eq!(ssh.key_path.as_deref(), Some("/home/ops/.ssh/id_ed25519"));
        assert_eq!(ssh.password.as_deref(), Some("sshPass99"));
    }
}

// M2: 连接配置持久化 + 密码加密 + JSON 导入/导出 + SQL 历史持久化
// 用 rusqlite 存到应用数据目录；密码经 ring (PBKDF2-HMAC-SHA256 + AES-256-GCM) 加密落盘，
// 同时向下兼容解密旧版 v1 密文。
use crate::model::{
  AuditLogBucket, ConnectionConfig, ConnectionExportFile, SavedQuery, SqlHistoryEntry, SyncConfig,
  SyncSchedule,
};
use crate::security::{
  classify_sql_action, redact_secret_urls, safe_audit_segment, sanitize_audit_sql,
};
use crate::sync::SyncHistoryEntry;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::HashMap;
use std::convert::TryInto;
use std::io::Write;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Mutex;

const PBKDF2_ITERS: u32 = 100_000;
const CIPHER_V3_PREFIX: &str = "v3:";
const CIPHER_V2_PREFIX: &str = "v2:";
const MAX_SQL_HISTORY: usize = 5_000;
const MAX_SYNC_HISTORY: usize = 100;

/// Windows 原生 DPAPI 封装（将随机主密钥绑定到当前 Windows 用户凭据，开源后也无法离线反推）
#[cfg(windows)]
mod dpapi {
  use std::ffi::c_void;
  use std::ptr;

  #[repr(C)]
  struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
  }

  #[link(name = "crypt32")]
  extern "system" {
    fn CryptProtectData(
      p_data_in: *const DataBlob,
      sz_data_descr: *const u16,
      p_optional_entropy: *const DataBlob,
      pv_reserved: *mut c_void,
      p_prompt_struct: *mut c_void,
      dw_flags: u32,
      p_data_out: *mut DataBlob,
    ) -> i32;

    fn CryptUnprotectData(
      p_data_in: *const DataBlob,
      ppsz_data_descr: *mut *mut u16,
      p_optional_entropy: *const DataBlob,
      pv_reserved: *mut c_void,
      p_prompt_struct: *mut c_void,
      dw_flags: u32,
      p_data_out: *mut DataBlob,
    ) -> i32;
  }

  #[link(name = "kernel32")]
  extern "system" {
    fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
  }

  const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

  pub fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    let mut input = plain.to_vec();
    let in_blob = DataBlob {
      cb_data: input.len() as u32,
      pb_data: input.as_mut_ptr(),
    };
    let mut out_blob = DataBlob {
      cb_data: 0,
      pb_data: ptr::null_mut(),
    };
    let ok = unsafe {
      CryptProtectData(
        &in_blob,
        ptr::null(),
        ptr::null(),
        ptr::null_mut(),
        ptr::null_mut(),
        CRYPTPROTECT_UI_FORBIDDEN,
        &mut out_blob,
      )
    };
    if ok == 0 || out_blob.pb_data.is_null() {
      return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) };
    let res = slice.to_vec();
    unsafe {
      LocalFree(out_blob.pb_data as *mut c_void);
    }
    Some(res)
  }

  pub fn unprotect(protected: &[u8]) -> Option<Vec<u8>> {
    let mut input = protected.to_vec();
    let in_blob = DataBlob {
      cb_data: input.len() as u32,
      pb_data: input.as_mut_ptr(),
    };
    let mut out_blob = DataBlob {
      cb_data: 0,
      pb_data: ptr::null_mut(),
    };
    let ok = unsafe {
      CryptUnprotectData(
        &in_blob,
        ptr::null_mut(),
        ptr::null(),
        ptr::null_mut(),
        ptr::null_mut(),
        CRYPTPROTECT_UI_FORBIDDEN,
        &mut out_blob,
      )
    };
    if ok == 0 || out_blob.pb_data.is_null() {
      return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) };
    let res = slice.to_vec();
    unsafe {
      LocalFree(out_blob.pb_data as *mut c_void);
    }
    Some(res)
  }
}

/// 加载或生成 256-bit 随机主密钥（Windows 下经 DPAPI 封装；Unix 下设置 0600 仅当前用户可读）
fn load_or_create_v3_master_key(db_path: &std::path::Path) -> Option<[u8; 32]> {
  let dir = db_path.parent()?;
  let key_path = dir.join(".master.key");
  if let Ok(raw) = std::fs::read(&key_path) {
    #[cfg(windows)]
    {
      if let Some(plain) = dpapi::unprotect(&raw) {
        if plain.len() == 32 {
          let mut arr = [0u8; 32];
          arr.copy_from_slice(&plain);
          return Some(arr);
        }
      }
    }
    if raw.len() == 32 {
      let mut arr = [0u8; 32];
      arr.copy_from_slice(&raw);
      return Some(arr);
    }
  }

  let mut key = [0u8; 32];
  SystemRandom::new().fill(&mut key).ok()?;
  let _ = std::fs::create_dir_all(dir);

  #[cfg(windows)]
  let to_store = dpapi::protect(&key).unwrap_or_else(|| key.to_vec());
  #[cfg(not(windows))]
  let to_store = key.to_vec();

  if std::fs::write(&key_path, &to_store).is_ok() {
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
    }
    Some(key)
  } else {
    None
  }
}

fn derive_path_seeds(db_path: &std::path::Path) -> (Vec<u8>, [u8; 32]) {
  let salt = b"dbconnector-local-v1";
  let seed = format!("{:?}|{}", db_path, std::env::var("HOME").unwrap_or_default());
  let mut legacy_key_bytes = [0u8; 32];
  let seed_bytes = seed.as_bytes();
  for (i, b) in seed_bytes.iter().enumerate() {
    legacy_key_bytes[i % 32] ^= b;
    if i % 3 == 0 {
      legacy_key_bytes[i % 32] ^= salt[i % salt.len()];
    }
  }
  (format!("dbconnector-v2|{seed}").into_bytes(), legacy_key_bytes)
}

/// 持久化存储状态（内部持有连接库 + 分库审计日志目录 + v3 随机主密钥 + v2/v1 向下兼容解密材料）
pub struct StoreState {
  pub db: Mutex<rusqlite::Connection>,
  /// 分库本地审计日志根目录（<app_data_dir>/audit/<conn_id>/<database>.jsonl）
  audit_dir: PathBuf,
  /// v3 随机 256-bit 主密钥（Windows 经 DPAPI 保护 / Unix 0600 权限）
  v3_key: Option<[u8; 32]>,
  /// 本机派生种子（v2 PBKDF2 输入，含当前路径与旧版 com.dbconnector.app 路径回退）
  master_seeds: Vec<Vec<u8>>,
  /// v1 旧版派生密钥（仅用于向下兼容解密历史密文）
  legacy_keys: Vec<[u8; 32]>,
}

/// 密码加解密（优先 v3 随机主密钥 AES-256-GCM；向下兼容 v2 PBKDF2 与 v1）
struct Cipher<'a> {
  v3_key: Option<&'a [u8; 32]>,
  master_seeds: &'a [Vec<u8>],
  legacy_keys: &'a [[u8; 32]],
  rng: SystemRandom,
}

impl<'a> Cipher<'a> {
  fn new(
    v3_key: Option<&'a [u8; 32]>,
    master_seeds: &'a [Vec<u8>],
    legacy_keys: &'a [[u8; 32]],
  ) -> Self {
    Self {
      v3_key,
      master_seeds,
      legacy_keys,
      rng: SystemRandom::new(),
    }
  }

  fn derive_v2_key(seed: &[u8], salt: &[u8]) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2::derive(
      pbkdf2::PBKDF2_HMAC_SHA256,
      NonZeroU32::new(PBKDF2_ITERS).expect("non-zero iterations"),
      salt,
      seed,
      &mut key,
    );
    key
  }

  fn seal_with_key(&self, key_bytes: &[u8; 32], plain: &str) -> Result<String, String> {
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes).expect("合法 32 字节密钥");
    let key = LessSafeKey::new(unbound);
    let mut nonce_bytes = [0u8; 12];
    self
      .rng
      .fill(&mut nonce_bytes)
      .map_err(|e| format!("随机数生成失败: {e}"))?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = plain.as_bytes().to_vec();
    key
      .seal_in_place_append_tag(nonce, Aad::empty(), &mut in_out)
      .map_err(|e| format!("加密失败: {e}"))?;
    let mut out = nonce_bytes.to_vec();
    out.extend_from_slice(&in_out);
    Ok(hex_encode(&out))
  }

  fn open_with_key(key_bytes: &[u8; 32], hex: &str) -> Result<String, String> {
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes).expect("合法 32 字节密钥");
    let key = LessSafeKey::new(unbound);
    let data = hex_decode(hex).map_err(|e| e.to_string())?;
    if data.len() < 12 + 16 {
      return Err("密文长度非法".into());
    }
    let nonce = Nonce::assume_unique_for_key(data[..12].try_into().unwrap());
    let mut in_out = data[12..].to_vec();
    key
      .open_in_place(nonce, Aad::empty(), &mut in_out)
      .map_err(|_| "解密失败（密钥或密文不匹配）")?;
    let len = in_out.len() - 16;
    in_out.truncate(len);
    String::from_utf8(in_out).map_err(|e| format!("解密结果非 UTF-8: {e}"))
  }

  fn encrypt_v2(&self, plain: &str) -> Result<String, String> {
    let mut salt = [0u8; 16];
    self
      .rng
      .fill(&mut salt)
      .map_err(|e| format!("随机盐生成失败: {e}"))?;
    let key = Self::derive_v2_key(&self.master_seeds[0], &salt);
    let body = self.seal_with_key(&key, plain)?;
    Ok(format!("{CIPHER_V2_PREFIX}{}:{body}", hex_encode(&salt)))
  }

  fn encrypt(&self, plain: &str) -> Result<String, String> {
    if let Some(key) = self.v3_key {
      let body = self.seal_with_key(key, plain)?;
      return Ok(format!("{CIPHER_V3_PREFIX}{body}"));
    }
    self.encrypt_v2(plain)
  }

  fn decrypt(&self, encoded: &str) -> Result<String, String> {
    if let Some(body_hex) = encoded.strip_prefix(CIPHER_V3_PREFIX) {
      let key = self.v3_key.ok_or("缺少本机 v3 主密钥，无法解密")?;
      return Self::open_with_key(key, body_hex);
    }
    if let Some(rest) = encoded.strip_prefix(CIPHER_V2_PREFIX) {
      let (salt_hex, body_hex) = rest.split_once(':').ok_or("v2 密文格式非法")?;
      let salt = hex_decode(salt_hex)?;
      if salt.len() < 8 {
        return Err("v2 盐长度非法".into());
      }
      for seed in self.master_seeds {
        let key = Self::derive_v2_key(seed, &salt);
        if let Ok(plain) = Self::open_with_key(&key, body_hex) {
          return Ok(plain);
        }
      }
      return Err("解密失败（v2 密钥或密文不匹配）".into());
    }
    // 向下兼容旧版 v1 密文
    for legacy_key in self.legacy_keys {
      if let Ok(plain) = Self::open_with_key(legacy_key, encoded) {
        return Ok(plain);
      }
    }
    Err("解密失败（v1 密钥或密文不匹配）".into())
  }
}

impl StoreState {
  /// 打开/初始化存储库。db_path 指向应用数据目录下的 connections.db
  pub fn open(db_path: &PathBuf) -> Result<Self, String> {
    let conn = rusqlite::Connection::open(db_path).map_err(|e| format!("打开存储库失败: {e}"))?;
    conn.execute_batch(
      "CREATE TABLE IF NOT EXISTS connections (
         id TEXT PRIMARY KEY,
         data TEXT NOT NULL,
         updated_at TEXT NOT NULL
       );
       CREATE TABLE IF NOT EXISTS connection_groups (name TEXT PRIMARY KEY);
       CREATE TABLE IF NOT EXISTS sync_configs (
         id TEXT PRIMARY KEY,
         data TEXT NOT NULL,
         updated_at TEXT NOT NULL
       );
       CREATE TABLE IF NOT EXISTS sql_history (
         id TEXT PRIMARY KEY,
         conn_id TEXT NOT NULL,
         database TEXT NOT NULL DEFAULT '',
         db_kind TEXT NOT NULL DEFAULT '',
         action TEXT NOT NULL DEFAULT '',
         data TEXT NOT NULL,
         executed_at TEXT NOT NULL
       );
       CREATE TABLE IF NOT EXISTS sync_history (
         id TEXT PRIMARY KEY,
         data TEXT NOT NULL,
         started_at TEXT NOT NULL
       );
       CREATE TABLE IF NOT EXISTS saved_queries (
         id TEXT PRIMARY KEY,
         conn_id TEXT NOT NULL,
         data TEXT NOT NULL,
         updated_at TEXT NOT NULL
       );
       CREATE TABLE IF NOT EXISTS sync_schedules (
         id TEXT PRIMARY KEY,
         sync_config_id TEXT NOT NULL,
         data TEXT NOT NULL,
         updated_at TEXT NOT NULL
       );",
    )
    .map_err(|e| format!("初始化存储表失败: {e}"))?;

    // 兼容升级旧版 sql_history 表结构（忽略已存在列的错误）
    let _ = conn.execute("ALTER TABLE sql_history ADD COLUMN database TEXT NOT NULL DEFAULT ''", []);
    let _ = conn.execute("ALTER TABLE sql_history ADD COLUMN db_kind TEXT NOT NULL DEFAULT ''", []);
    let _ = conn.execute("ALTER TABLE sql_history ADD COLUMN action TEXT NOT NULL DEFAULT ''", []);
    let _ = conn.execute(
      "CREATE INDEX IF NOT EXISTS idx_sql_history_conn_db ON sql_history(conn_id, database, executed_at DESC)",
      [],
    );

    let (current_seed, current_legacy) = derive_path_seeds(db_path);
    let mut master_seeds = vec![current_seed];
    let mut legacy_keys = vec![current_legacy];

    // 若从旧版 identifier (com.dbconnector.desktop / com.dbconnector.app) 迁移到 com.lazydba.desktop，
    // 保留旧路径派生密钥用于解密历史 v2/v1 密文
    if let (Some(parent), Some(file_name)) = (db_path.parent(), db_path.file_name()) {
      let cur_name = parent.file_name().and_then(|n| n.to_str());
      if matches!(cur_name, Some("com.lazydba.desktop") | Some("com.dbconnector.desktop")) {
        if let Some(grandparent) = parent.parent() {
          for legacy_dir_name in ["com.dbconnector.desktop", "com.dbconnector.app"] {
            if cur_name == Some(legacy_dir_name) {
              continue;
            }
            let legacy_db_path = grandparent.join(legacy_dir_name).join(file_name);
            let (old_seed, old_legacy) = derive_path_seeds(&legacy_db_path);
            master_seeds.push(old_seed);
            legacy_keys.push(old_legacy);
          }
        }
      }
    }

    let v3_key = load_or_create_v3_master_key(db_path);
    let audit_dir = db_path
      .parent()
      .map(|p| p.join("audit"))
      .unwrap_or_else(|| PathBuf::from("audit"));

    Ok(Self {
      db: Mutex::new(conn),
      audit_dir,
      v3_key,
      master_seeds,
      legacy_keys,
    })
  }

  fn cipher(&self) -> Cipher<'_> {
    Cipher::new(self.v3_key.as_ref(), &self.master_seeds, &self.legacy_keys)
  }

  /// 加密密码（用于落盘）
  fn encrypt_secret(&self, s: &str) -> Result<String, String> {
    self.cipher().encrypt(s)
  }
  fn decrypt_secret(&self, hex: &str) -> Result<String, String> {
    self.cipher().decrypt(hex)
  }

  /// 列出全部连接（密码返回解密明文，供前端复用连接）
  pub fn list(&self) -> Result<Vec<ConnectionConfig>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let mut stmt = conn
      .prepare("SELECT data FROM connections ORDER BY updated_at DESC")
      .map_err(|e| format!("查询失败: {e}"))?;
    let rows = stmt
      .query_map([], |row| row.get::<_, String>(0))
      .map_err(|e| format!("读取失败: {e}"))?;
    let mut out = Vec::new();
    for r in rows {
      let data = r.map_err(|e| format!("行读取失败: {e}"))?;
      let mut cfg: ConnectionConfig =
        serde_json::from_str(&data).map_err(|e| format!("解析连接失败: {e}"))?;
      self.decrypt_in_place(&mut cfg);
      out.push(cfg);
    }
    Ok(out)
  }

  /// 列出全部连接（脱敏：密码替换为占位符，避免明文进入前端 WebView 内存）
  pub fn list_masked(&self) -> Result<Vec<ConnectionConfig>, String> {
    Ok(self.list()?.into_iter().map(|c| c.to_export_safe()).collect())
  }

  /// 按 id 获取单个连接（脱敏）
  pub fn get_masked(&self, id: &str) -> Result<Option<ConnectionConfig>, String> {
    Ok(self.get(id)?.map(|c| c.to_export_safe()))
  }

  /// 在后端复制连接（保留原连接加密密码，不向前端暴露明文）
  pub fn duplicate(&self, id: &str, custom_name: Option<&str>) -> Result<ConnectionConfig, String> {
    let orig = self
      .get(id)?
      .ok_or_else(|| format!("未找到要复制的连接（id={id}）"))?;
    let mut copy = orig.clone();
    copy.id = String::new();
    copy.name = custom_name
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(|s| s.to_string())
      .unwrap_or_else(|| format!("{} (副本)", orig.name));
    copy.created_at = String::new();
    copy.updated_at = String::new();
    let saved = self.upsert(&copy)?;
    Ok(saved.to_export_safe())
  }

  /// 在后端将前端传入配置中的 `"********"` 密码占位符还原为本地存储中的真实密码
  pub fn resolve_secrets(&self, mut cfg: ConnectionConfig) -> ConnectionConfig {
    if cfg.id.trim().is_empty() {
      return cfg;
    }
    let need_db_pw = cfg.password.as_deref() == Some("********");
    let need_ssh_pw = cfg
      .ssh
      .as_ref()
      .and_then(|s| s.password.as_deref())
      == Some("********");
    if !need_db_pw && !need_ssh_pw {
      return cfg;
    }
    if let Ok(Some(saved)) = self.get(&cfg.id) {
      if need_db_pw {
        cfg.password = saved.password;
      }
      if need_ssh_pw {
        if let Some(ssh) = cfg.ssh.as_mut() {
          ssh.password = saved.ssh.and_then(|s| s.password);
        }
      }
    }
    cfg
  }

  /// 按 id 获取单个连接（含解密密码，仅限后端内部使用）
  pub fn get(&self, id: &str) -> Result<Option<ConnectionConfig>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let data: Option<String> = conn
      .query_row("SELECT data FROM connections WHERE id = ?1", [id], |row| row.get(0))
      .ok();
    drop(conn);
    match data {
      None => Ok(None),
      Some(data) => {
        let mut cfg: ConnectionConfig =
          serde_json::from_str(&data).map_err(|e| format!("解析连接失败: {e}"))?;
        self.decrypt_in_place(&mut cfg);
        Ok(Some(cfg))
      }
    }
  }

  /// 解密连接对象内的密码字段（明文密码）
  fn decrypt_in_place(&self, cfg: &mut ConnectionConfig) {
    if let Some(pw) = cfg.password.take() {
      if pw != "********" {
        cfg.password = Some(self.decrypt_secret(&pw).unwrap_or(pw));
      }
    }
    if let Some(ssh) = cfg.ssh.as_mut() {
      if let Some(pw) = ssh.password.take() {
        if pw != "********" {
          ssh.password = Some(self.decrypt_secret(&pw).unwrap_or(pw));
        }
      }
    }
  }

  /// 读取未解密的已存连接（用于保留旧密码）
  fn load_encrypted(&self, id: &str) -> Result<Option<ConnectionConfig>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let data: Option<String> = conn
      .query_row("SELECT data FROM connections WHERE id = ?1", [id], |row| row.get(0))
      .ok();
    drop(conn);
    match data {
      None => Ok(None),
      Some(data) => serde_json::from_str(&data)
        .map(Some)
        .map_err(|e| format!("解析连接失败: {e}")),
    }
  }

  /// 保存连接（新增或更新）；密码加密后落盘
  pub fn upsert(&self, cfg: &ConnectionConfig) -> Result<ConnectionConfig, String> {
    let now = chrono::Utc::now().to_rfc3339();
    let c = cfg.clone().with_defaults();
    let mut c = c;
    c.updated_at = now;

    let mut store = c.clone();
    let old = self.load_encrypted(&c.id)?;

    // 占位符或未提供密码时保留旧密文；其余情况（含空串）按新值加密
    match store.password.take() {
      Some(pw) if pw != "********" => {
        store.password = Some(self.encrypt_secret(&pw)?);
      }
      _ => store.password = old.as_ref().and_then(|o| o.password.clone()),
    }
    if let Some(ssh) = store.ssh.as_mut() {
      match ssh.password.take() {
        Some(pw) if pw != "********" => {
          ssh.password = Some(self.encrypt_secret(&pw)?);
        }
        _ => {
          ssh.password = old
            .as_ref()
            .and_then(|o| o.ssh.as_ref().and_then(|s| s.password.clone()));
        }
      }
    }

    let data = serde_json::to_string(&store).map_err(|e| format!("序列化失败: {e}"))?;
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute(
        "INSERT INTO connections (id, data, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET data=excluded.data, updated_at=excluded.updated_at",
        rusqlite::params![c.id, data, c.updated_at],
      )
      .map_err(|e| format!("保存失败: {e}"))?;
    Ok(c)
  }

  /// 删除连接
  pub fn delete(&self, id: &str) -> Result<(), String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute("DELETE FROM connections WHERE id = ?1", [id])
      .map_err(|e| format!("删除失败: {e}"))?;
    Ok(())
  }

  /// 导出全部连接为 JSON（密码脱敏）
  pub fn export_json(&self) -> Result<ConnectionExportFile, String> {
    let all = self.list()?;
    Ok(ConnectionExportFile {
      schema: 1,
      exported_at: chrono::Utc::now().to_rfc3339(),
      connections: all.iter().map(|c| c.to_export_safe()).collect(),
    })
  }

  /// 从 JSON 导入连接（追加 + 按 id 去重）
  pub fn import_json(&self, json: &str) -> Result<usize, String> {
    let file: ConnectionExportFile =
      serde_json::from_str(json).map_err(|e| format!("JSON 解析失败: {e}"))?;
    if file.schema != 1 {
      return Err(format!("不支持的 schema 版本: {}", file.schema));
    }
    let mut count = 0;
    for mut cfg in file.connections {
      cfg.from_import_sanitize();
      self.upsert(&cfg)?;
      count += 1;
    }
    Ok(count)
  }

  // ── 数据同步配置 ──────────────────────────────────────────────────────

  /// 列出全部同步配置
  pub fn sync_list(&self) -> Result<Vec<SyncConfig>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let mut stmt = conn
      .prepare("SELECT data FROM sync_configs ORDER BY updated_at DESC")
      .map_err(|e| format!("查询失败: {e}"))?;
    let rows = stmt
      .query_map([], |row| row.get::<_, String>(0))
      .map_err(|e| format!("读取失败: {e}"))?;
    let mut out = Vec::new();
    for r in rows {
      let data = r.map_err(|e| format!("行读取失败: {e}"))?;
      let cfg: SyncConfig =
        serde_json::from_str(&data).map_err(|e| format!("解析同步配置失败: {e}"))?;
      out.push(cfg);
    }
    Ok(out)
  }

  /// 保存同步配置（新增或更新）
  pub fn sync_upsert(&self, cfg: &SyncConfig) -> Result<SyncConfig, String> {
    let now = chrono::Utc::now().to_rfc3339();
    let mut c = cfg.clone().with_defaults();
    c.updated_at = now;

    let data = serde_json::to_string(&c).map_err(|e| format!("序列化失败: {e}"))?;
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute(
        "INSERT INTO sync_configs (id, data, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET data=excluded.data, updated_at=excluded.updated_at",
        rusqlite::params![c.id, data, c.updated_at],
      )
      .map_err(|e| format!("保存失败: {e}"))?;
    Ok(c)
  }

  /// 按 id 获取单个同步配置
  pub fn sync_get(&self, id: &str) -> Result<Option<SyncConfig>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let data: Option<String> = conn
      .query_row("SELECT data FROM sync_configs WHERE id = ?1", [id], |row| row.get(0))
      .ok();
    match data {
      None => Ok(None),
      Some(s) => serde_json::from_str(&s)
        .map(Some)
        .map_err(|e| format!("解析同步配置失败: {e}")),
    }
  }

  /// 删除同步配置（同时清理关联的自动定时任务）
  pub fn sync_delete(&self, id: &str) -> Result<(), String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute("DELETE FROM sync_schedules WHERE sync_config_id = ?1", [id])
      .map_err(|e| format!("清理关联定时任务失败: {e}"))?;
    conn
      .execute("DELETE FROM sync_configs WHERE id = ?1", [id])
      .map_err(|e| format!("删除失败: {e}"))?;
    Ok(())
  }

  // ── 数据同步自动定时任务 ──────────────────────────────────────────────

  pub fn sync_schedule_list(&self) -> Result<Vec<SyncSchedule>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let mut stmt = conn
      .prepare("SELECT data FROM sync_schedules ORDER BY updated_at DESC")
      .map_err(|e| format!("查询定时任务失败: {e}"))?;
    let rows = stmt
      .query_map([], |row| row.get::<_, String>(0))
      .map_err(|e| format!("读取定时任务失败: {e}"))?;
    let mut out = Vec::new();
    for r in rows {
      let data = r.map_err(|e| format!("行读取失败: {e}"))?;
      if let Ok(item) = serde_json::from_str::<SyncSchedule>(&data) {
        out.push(item);
      }
    }
    Ok(out)
  }

  pub fn sync_schedule_get(&self, id: &str) -> Result<Option<SyncSchedule>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let data: Option<String> = conn
      .query_row("SELECT data FROM sync_schedules WHERE id = ?1", [id], |row| row.get(0))
      .ok();
    match data {
      None => Ok(None),
      Some(s) => serde_json::from_str(&s)
        .map(Some)
        .map_err(|e| format!("解析定时任务失败: {e}")),
    }
  }

  pub fn sync_schedule_upsert(&self, schedule: &SyncSchedule) -> Result<SyncSchedule, String> {
    let item = schedule.clone().with_defaults();
    let data = serde_json::to_string(&item).map_err(|e| format!("序列化失败: {e}"))?;
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute(
        "INSERT INTO sync_schedules (id, sync_config_id, data, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET sync_config_id=excluded.sync_config_id, data=excluded.data, updated_at=excluded.updated_at",
        rusqlite::params![item.id, item.sync_config_id, data, item.updated_at],
      )
      .map_err(|e| format!("保存定时任务失败: {e}"))?;
    Ok(item)
  }

  pub fn sync_schedule_delete(&self, id: &str) -> Result<(), String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute("DELETE FROM sync_schedules WHERE id = ?1", [id])
      .map_err(|e| format!("删除定时任务失败: {e}"))?;
    Ok(())
  }

  // ── 分库 SQL / 操作审计日志 ────────────────────────────────────────────

  fn audit_file_path(&self, conn_id: &str, database: &str) -> PathBuf {
    let conn_seg = safe_audit_segment(conn_id, "_unbound");
    let db_seg = safe_audit_segment(database, "_default");
    self.audit_dir.join(conn_seg).join(format!("{db_seg}.jsonl"))
  }

  fn append_audit_jsonl(&self, entry: &SqlHistoryEntry) {
    let path = self.audit_file_path(&entry.conn_id, &entry.database);
    if let Some(parent) = path.parent() {
      let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(line) = serde_json::to_string(entry) {
      if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
      {
        let _ = writeln!(file, "{line}");
        #[cfg(unix)]
        {
          use std::os::unix::fs::PermissionsExt;
          let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
      }
    }
  }

  /// 列出最近的 SQL / 操作审计历史（兼容无过滤调用）
  #[allow(dead_code)]
  pub fn sql_history_list(&self, limit: Option<usize>) -> Result<Vec<SqlHistoryEntry>, String> {
    self.sql_history_list_filtered(limit, None, None, None)
  }

  /// 按连接 / 数据库 / 操作类型筛选审计历史（按时间倒序）
  pub fn sql_history_list_filtered(
    &self,
    limit: Option<usize>,
    conn_id: Option<&str>,
    database: Option<&str>,
    action: Option<&str>,
  ) -> Result<Vec<SqlHistoryEntry>, String> {
    let limit = limit.unwrap_or(300).clamp(1, MAX_SQL_HISTORY);
    let conn_filter = conn_id.map(str::trim).filter(|s| !s.is_empty());
    let db_filter = database.map(str::trim);
    let action_filter = action
      .map(str::trim)
      .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));

    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let mut stmt = conn
      .prepare("SELECT data FROM sql_history ORDER BY executed_at DESC")
      .map_err(|e| format!("查询历史失败: {e}"))?;
    let rows = stmt
      .query_map([], |row| row.get::<_, String>(0))
      .map_err(|e| format!("读取历史失败: {e}"))?;

    let mut out = Vec::new();
    for r in rows {
      let data = r.map_err(|e| format!("行读取失败: {e}"))?;
      let Ok(mut entry) = serde_json::from_str::<SqlHistoryEntry>(&data) else {
        continue;
      };
      if entry.action.trim().is_empty() {
        entry.action = classify_sql_action(&entry.sql, None);
      }
      if let Some(cid) = conn_filter {
        if entry.conn_id != cid {
          continue;
        }
      }
      if let Some(dbf) = db_filter {
        if entry.database.trim() != dbf {
          continue;
        }
      }
      if let Some(act) = action_filter {
        if !entry.action.eq_ignore_ascii_case(act) {
          continue;
        }
      }
      out.push(entry);
      if out.len() >= limit {
        break;
      }
    }
    Ok(out)
  }

  /// 追加一条审计日志（自动脱敏密码、归类动作，写入 SQLite 并按库追加到本地 JSONL 文件）
  pub fn sql_history_add(&self, entry: &SqlHistoryEntry) -> Result<SqlHistoryEntry, String> {
    let mut item = entry.clone().with_defaults();
    item.database = item.database.trim().to_string();
    item.action = classify_sql_action(&item.sql, Some(&item.action));
    item.sql = sanitize_audit_sql(&item.sql);
    item.error = item.error.map(|e| redact_secret_urls(&e));

    let data = serde_json::to_string(&item).map_err(|e| format!("序列化失败: {e}"))?;
    {
      let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
      conn
        .execute(
          "INSERT OR REPLACE INTO sql_history (id, conn_id, database, db_kind, action, data, executed_at)
           VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
          rusqlite::params![
            item.id,
            item.conn_id,
            item.database,
            item.db_kind,
            item.action,
            data,
            item.executed_at
          ],
        )
        .map_err(|e| format!("保存历史失败: {e}"))?;
      let _ = conn.execute(
        "DELETE FROM sql_history WHERE id NOT IN (SELECT id FROM sql_history ORDER BY executed_at DESC LIMIT ?1)",
        [MAX_SQL_HISTORY as i64],
      );
    }

    // 同步按连接 + 数据库追加落盘独立 JSONL 审计日志文件
    self.append_audit_jsonl(&item);
    Ok(item)
  }

  /// 清空全部 SQL 执行历史及本地审计文件
  #[allow(dead_code)]
  pub fn sql_history_clear(&self) -> Result<(), String> {
    self.sql_history_clear_scoped(None, None)
  }

  /// 按范围清空审计日志（不传参数清全部；传 conn_id + database 仅清指定库）
  pub fn sql_history_clear_scoped(
    &self,
    conn_id: Option<&str>,
    database: Option<&str>,
  ) -> Result<(), String> {
    let cid = conn_id.map(str::trim).filter(|s| !s.is_empty());
    let db_opt = database.map(str::trim);

    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    match (cid, db_opt) {
      (None, _) => {
        conn
          .execute("DELETE FROM sql_history", [])
          .map_err(|e| format!("清空历史失败: {e}"))?;
        drop(conn);
        if self.audit_dir.exists() {
          let _ = std::fs::remove_dir_all(&self.audit_dir);
        }
      }
      (Some(c), Some(d)) => {
        // 同时兼容旧记录（database 列为空但 JSON 中有 database）
        let mut stmt = conn
          .prepare("SELECT id, data FROM sql_history WHERE conn_id = ?1")
          .map_err(|e| format!("查询待清理日志失败: {e}"))?;
        let ids: Vec<String> = stmt
          .query_map([c], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
          .map_err(|e| format!("读取待清理日志失败: {e}"))?
          .filter_map(Result::ok)
          .filter(|(_, raw)| {
            serde_json::from_str::<SqlHistoryEntry>(raw)
              .map(|e| e.database.trim() == d)
              .unwrap_or(false)
          })
          .map(|(id, _)| id)
          .collect();
        drop(stmt);
        for id in ids {
          let _ = conn.execute("DELETE FROM sql_history WHERE id = ?1", [id]);
        }
        drop(conn);
        let file_path = self.audit_file_path(c, d);
        if file_path.exists() {
          let _ = std::fs::remove_file(&file_path);
        }
      }
      (Some(c), None) => {
        conn
          .execute("DELETE FROM sql_history WHERE conn_id = ?1", [c])
          .map_err(|e| format!("清空连接日志失败: {e}"))?;
        drop(conn);
        let dir = self.audit_dir.join(safe_audit_segment(c, "_unbound"));
        if dir.exists() {
          let _ = std::fs::remove_dir_all(&dir);
        }
      }
    }
    Ok(())
  }

  /// 汇总分库审计日志桶列表（按最近执行时间倒序）
  pub fn audit_log_buckets(&self) -> Result<Vec<AuditLogBucket>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let mut stmt = conn
      .prepare("SELECT data FROM sql_history ORDER BY executed_at DESC")
      .map_err(|e| format!("查询审计分库失败: {e}"))?;
    let rows = stmt
      .query_map([], |row| row.get::<_, String>(0))
      .map_err(|e| format!("读取审计分库失败: {e}"))?;

    let mut buckets: HashMap<(String, String), AuditLogBucket> = HashMap::new();
    for r in rows {
      let data = r.map_err(|e| format!("行读取失败: {e}"))?;
      let Ok(entry) = serde_json::from_str::<SqlHistoryEntry>(&data) else {
        continue;
      };
      let db = entry.database.trim().to_string();
      let key = (entry.conn_id.clone(), db.clone());
      let file_path = self
        .audit_file_path(&entry.conn_id, &db)
        .to_string_lossy()
        .to_string();
      buckets
        .entry(key)
        .and_modify(|b| {
          b.count += 1;
          if b.conn_name.is_empty() && !entry.conn_name.is_empty() {
            b.conn_name = entry.conn_name.clone();
          }
          if b.db_kind.is_empty() && !entry.db_kind.is_empty() {
            b.db_kind = entry.db_kind.clone();
          }
          if entry.executed_at > b.last_executed_at {
            b.last_executed_at = entry.executed_at.clone();
          }
        })
        .or_insert_with(|| AuditLogBucket {
          conn_id: entry.conn_id.clone(),
          conn_name: entry.conn_name.clone(),
          db_kind: entry.db_kind.clone(),
          database: db,
          count: 1,
          last_executed_at: entry.executed_at.clone(),
          file_path,
        });
    }

    let mut list: Vec<AuditLogBucket> = buckets.into_values().collect();
    list.sort_by(|a, b| b.last_executed_at.cmp(&a.last_executed_at));
    Ok(list)
  }

  /// 导出分库审计日志为 JSONL 或 CSV 文件
  pub fn audit_log_export(
    &self,
    conn_id: Option<&str>,
    database: Option<&str>,
    action: Option<&str>,
    format: &str,
    dest_path: &str,
  ) -> Result<usize, String> {
    let entries = self.sql_history_list_filtered(Some(MAX_SQL_HISTORY), conn_id, database, action)?;
    let mut file = std::fs::File::create(dest_path).map_err(|e| format!("创建导出文件失败: {e}"))?;
    if format.eq_ignore_ascii_case("csv") {
      writeln!(
        file,
        "executedAt,connName,dbKind,database,action,ok,durationMs,rowCount,sql,error"
      )
      .map_err(|e| format!("写入 CSV 表头失败: {e}"))?;
      let esc = |s: &str| {
        if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
          format!("\"{}\"", s.replace('"', "\"\""))
        } else {
          s.to_string()
        }
      };
      for e in &entries {
        writeln!(
          file,
          "{},{},{},{},{},{},{},{},{},{}",
          esc(&e.executed_at),
          esc(&e.conn_name),
          esc(&e.db_kind),
          esc(&e.database),
          esc(&e.action),
          e.ok,
          e.duration_ms,
          e.row_count,
          esc(&e.sql),
          esc(e.error.as_deref().unwrap_or(""))
        )
        .map_err(|err| format!("写入 CSV 失败: {err}"))?;
      }
    } else {
      for e in &entries {
        let line = serde_json::to_string(e).map_err(|err| format!("序列化失败: {err}"))?;
        writeln!(file, "{line}").map_err(|err| format!("写入 JSONL 失败: {err}"))?;
      }
    }
    Ok(entries.len())
  }

  // ── 数据同步历史 ──────────────────────────────────────────────────────

  pub fn sync_history_list(&self, limit: Option<usize>) -> Result<Vec<SyncHistoryEntry>, String> {
    let limit = limit.unwrap_or(50).clamp(1, MAX_SYNC_HISTORY) as i64;
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let mut stmt = conn
      .prepare("SELECT data FROM sync_history ORDER BY started_at DESC LIMIT ?1")
      .map_err(|e| format!("查询同步历史失败: {e}"))?;
    let rows = stmt
      .query_map([limit], |row| row.get::<_, String>(0))
      .map_err(|e| format!("读取同步历史失败: {e}"))?;
    let mut out = Vec::new();
    for r in rows {
      let data = r.map_err(|e| format!("行读取失败: {e}"))?;
      if let Ok(entry) = serde_json::from_str::<SyncHistoryEntry>(&data) {
        out.push(entry);
      }
    }
    Ok(out)
  }

  pub fn sync_history_add(&self, entry: &SyncHistoryEntry) -> Result<(), String> {
    let data = serde_json::to_string(entry).map_err(|e| format!("序列化失败: {e}"))?;
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute(
        "INSERT OR REPLACE INTO sync_history (id, data, started_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![entry.id, data, entry.report.started_at],
      )
      .map_err(|e| format!("保存同步历史失败: {e}"))?;
    let _ = conn.execute(
      "DELETE FROM sync_history WHERE id NOT IN (SELECT id FROM sync_history ORDER BY started_at DESC LIMIT ?1)",
      [MAX_SYNC_HISTORY as i64],
    );
    Ok(())
  }

  pub fn sync_history_clear(&self) -> Result<(), String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute("DELETE FROM sync_history", [])
      .map_err(|e| format!("清空同步历史失败: {e}"))?;
    Ok(())
  }

  // ── 保存的 SQL 查询（对标 Navicat Queries）─────────────────────────────

  pub fn saved_query_list(&self, conn_id: Option<&str>) -> Result<Vec<SavedQuery>, String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    let mut out = Vec::new();
    if let Some(cid) = conn_id.map(str::trim).filter(|s| !s.is_empty()) {
      let mut stmt = conn
        .prepare("SELECT data FROM saved_queries WHERE conn_id = ?1 OR conn_id = '' ORDER BY updated_at DESC")
        .map_err(|e| format!("查询保存的 SQL 失败: {e}"))?;
      let rows = stmt
        .query_map([cid], |row| row.get::<_, String>(0))
        .map_err(|e| format!("读取保存的 SQL 失败: {e}"))?;
      for r in rows {
        let data = r.map_err(|e| format!("行读取失败: {e}"))?;
        if let Ok(item) = serde_json::from_str::<SavedQuery>(&data) {
          out.push(item);
        }
      }
    } else {
      let mut stmt = conn
        .prepare("SELECT data FROM saved_queries ORDER BY updated_at DESC")
        .map_err(|e| format!("查询保存的 SQL 失败: {e}"))?;
      let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("读取保存的 SQL 失败: {e}"))?;
      for r in rows {
        let data = r.map_err(|e| format!("行读取失败: {e}"))?;
        if let Ok(item) = serde_json::from_str::<SavedQuery>(&data) {
          out.push(item);
        }
      }
    }
    Ok(out)
  }

  pub fn saved_query_upsert(&self, query: &SavedQuery) -> Result<SavedQuery, String> {
    if query.name.trim().is_empty() {
      return Err("查询名称不能为空".into());
    }
    if query.sql.trim().is_empty() {
      return Err("SQL 内容不能为空".into());
    }
    let item = query.clone().with_defaults();
    let data = serde_json::to_string(&item).map_err(|e| format!("序列化失败: {e}"))?;
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute(
        "INSERT INTO saved_queries (id, conn_id, data, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET conn_id=excluded.conn_id, data=excluded.data, updated_at=excluded.updated_at",
        rusqlite::params![item.id, item.conn_id, data, item.updated_at],
      )
      .map_err(|e| format!("保存查询失败: {e}"))?;
    Ok(item)
  }

  pub fn saved_query_delete(&self, id: &str) -> Result<(), String> {
    let conn = self.db.lock().map_err(|_| "存储锁获取失败")?;
    conn
      .execute("DELETE FROM saved_queries WHERE id = ?1", [id])
      .map_err(|e| format!("删除查询失败: {e}"))?;
    Ok(())
  }
}

// ---- 简单 hex 编解码（避免引入额外 crate）----
fn hex_encode(bytes: &[u8]) -> String {
  let mut s = String::with_capacity(bytes.len() * 2);
  for b in bytes {
    s.push_str(&format!("{:02x}", b));
  }
  s
}
fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
  if s.len() % 2 != 0 {
    return Err("hex 长度非法".into());
  }
  let mut out = Vec::with_capacity(s.len() / 2);
  let bytes = s.as_bytes();
  for i in (0..bytes.len()).step_by(2) {
    let hi = (bytes[i] as char).to_digit(16).ok_or("非法 hex 字符")?;
    let lo = (bytes[i + 1] as char).to_digit(16).ok_or("非法 hex 字符")?;
    out.push(((hi << 4) | lo) as u8);
  }
  Ok(out)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::model::{ConnectionConfig, DbKind};

  fn test_store(suffix: &str) -> StoreState {
    let dir = std::env::temp_dir().join(format!(
      "dbconnector-test-{}-{suffix}",
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("connections.db");
    StoreState::open(&path).expect("open store")
  }

  fn base_cfg(kind: DbKind) -> ConnectionConfig {
    ConnectionConfig {
      name: "测试连接".into(),
      kind,
      host: if kind == DbKind::Sqlite { String::new() } else { "127.0.0.1".into() },
      port: kind.default_port(),
      database: if kind == DbKind::Sqlite { ":memory:".into() } else { "app".into() },
      username: Some("root".into()),
      password: Some("secret".into()),
      ..Default::default()
    }
  }

  #[test]
  fn save_list_delete_roundtrip() {
    let store = test_store("roundtrip");
    let saved = store.upsert(&base_cfg(DbKind::Sqlite)).expect("save");
    assert_eq!(saved.id.len(), 36);

    let list = store.list().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].password.as_deref(), Some("secret"));

    store.delete(&saved.id).expect("delete");
    assert!(store.list().expect("list").is_empty());
  }

  #[test]
  fn password_placeholder_preserves_old_secret() {
    let store = test_store("keep-password");
    let saved = store.upsert(&base_cfg(DbKind::MySql)).expect("save");

    let mut update = saved.clone();
    update.password = Some("********".into());
    store.upsert(&update).expect("update keep password");

    let list = store.list().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].password.as_deref(), Some("secret"));
  }

  #[test]
  fn export_masks_and_import_roundtrip() {
    let store = test_store("export");
    store.upsert(&base_cfg(DbKind::Redis)).expect("save");

    let exported = store.export_json().expect("export");
    assert_eq!(exported.connections.len(), 1);
    assert_eq!(exported.connections[0].password.as_deref(), Some("********"));

    let json = serde_json::to_string(&exported).unwrap();
    let count = store.import_json(&json).expect("import");
    assert_eq!(count, 1);

    let list = store.list().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].password.as_deref(), Some("secret"));
  }

  #[test]
  fn v2_pbkdf2_encryption_and_v1_legacy_decrypt() {
    let store = test_store("v2-cipher");
    // v3 随机主密钥加密（Windows 经 DPAPI / Unix 经 0600 密钥文件保护）
    let enc_v3 = store.encrypt_secret("top-secret").expect("encrypt v3");
    assert!(enc_v3.starts_with(CIPHER_V3_PREFIX));
    assert_eq!(store.decrypt_secret(&enc_v3).expect("decrypt v3"), "top-secret");

    // 模拟旧版 v2 PBKDF2 密文，验证向下兼容解密
    let enc_v2 = store.cipher().encrypt_v2("v2-secret").expect("encrypt v2");
    assert!(enc_v2.starts_with(CIPHER_V2_PREFIX));
    assert_eq!(store.decrypt_secret(&enc_v2).expect("decrypt v2"), "v2-secret");

    // 模拟旧版 v1 密文，验证向下兼容解密
    let enc_v1 = store
      .cipher()
      .seal_with_key(&store.legacy_keys[0], "legacy-pass")
      .expect("encrypt v1");
    assert!(!enc_v1.starts_with(CIPHER_V2_PREFIX));
    assert!(!enc_v1.starts_with(CIPHER_V3_PREFIX));
    assert_eq!(store.decrypt_secret(&enc_v1).expect("decrypt v1"), "legacy-pass");
  }

  #[test]
  fn sql_history_roundtrip_and_clear() {
    let store = test_store("sql-history");
    let saved = store
      .sql_history_add(&SqlHistoryEntry {
        conn_id: "c1".into(),
        conn_name: "本地库".into(),
        database: "app".into(),
        sql: "SELECT 1".into(),
        ok: true,
        duration_ms: 12,
        row_count: 1,
        ..Default::default()
      })
      .expect("add history");
    assert!(!saved.id.is_empty());

    let list = store.sql_history_list(Some(10)).expect("list history");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].sql, "SELECT 1");

    store.sql_history_clear().expect("clear history");
    assert!(store.sql_history_list(None).expect("list after clear").is_empty());
  }

  #[test]
  fn sync_history_roundtrip_and_clear() {
    use crate::sync::{SyncHistoryEntry, SyncReport};
    let store = test_store("sync-history");
    let entry = SyncHistoryEntry {
      id: "h1".into(),
      config_id: "cfg1".into(),
      config_name: "测试同步".into(),
      source_name: "源库".into(),
      target_name: "目标库".into(),
      tables: vec!["users".into()],
      report: SyncReport {
        total_tables: 1,
        success_tables: 1,
        failed_tables: 0,
        not_run_tables: 0,
        skipped_tables: 0,
        cancelled: false,
        results: vec![],
        started_at: "2026-11-25T10:00:00Z".into(),
        duration_ms: 42,
      },
    };
    store.sync_history_add(&entry).expect("add sync history");
    let list = store.sync_history_list(Some(10)).expect("list sync history");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].config_name, "测试同步");
    store.sync_history_clear().expect("clear sync history");
    assert!(store.sync_history_list(None).expect("list after clear").is_empty());
  }

  #[test]
  fn saved_query_roundtrip_and_filter() {
    let store = test_store("saved-query");
    let q1 = store
      .saved_query_upsert(&SavedQuery {
        name: "查询活跃用户".into(),
        conn_id: "c1".into(),
        database: "app".into(),
        sql: "SELECT * FROM users WHERE active = 1;".into(),
        ..Default::default()
      })
      .expect("save q1");
    let q2 = store
      .saved_query_upsert(&SavedQuery {
        name: "全局模板".into(),
        conn_id: "".into(),
        database: "".into(),
        sql: "SELECT 1;".into(),
        ..Default::default()
      })
      .expect("save q2");
    assert!(!q1.id.is_empty());
    assert!(!q2.id.is_empty());

    let for_c1 = store.saved_query_list(Some("c1")).expect("list c1");
    assert_eq!(for_c1.len(), 2);
    let for_c2 = store.saved_query_list(Some("c2")).expect("list c2");
    assert_eq!(for_c2.len(), 1);
    assert_eq!(for_c2[0].name, "全局模板");

    store.saved_query_delete(&q1.id).expect("delete q1");
    assert_eq!(store.saved_query_list(None).expect("list all").len(), 1);
  }

  #[test]
  fn masked_list_resolve_secrets_and_duplicate() {
    let store = test_store("masked-secrets");
    let saved = store.upsert(&base_cfg(DbKind::MySql)).expect("save");

    // 面向前端的 list_masked 不暴露明文密码
    let masked_list = store.list_masked().expect("list_masked");
    assert_eq!(masked_list.len(), 1);
    assert_eq!(masked_list[0].password.as_deref(), Some("********"));

    // 后端 resolve_secrets 能透明还原真实密码
    let resolved = store.resolve_secrets(masked_list[0].clone());
    assert_eq!(resolved.password.as_deref(), Some("secret"));

    // 后端 duplicate 复制连接时保留真实密码，但返回脱敏对象
    let dup = store.duplicate(&saved.id, Some("复制连接")).expect("duplicate");
    assert_ne!(dup.id, saved.id);
    assert_eq!(dup.name, "复制连接");
    assert_eq!(dup.password.as_deref(), Some("********"));
    assert_eq!(
      store.get(&dup.id).expect("get dup").unwrap().password.as_deref(),
      Some("secret")
    );
  }

  #[test]
  fn per_database_audit_logs_sanitize_filter_bucket_and_clear() {
    let store = test_store("per-db-audit");
    let e1 = store
      .sql_history_add(&SqlHistoryEntry {
        conn_id: "c1".into(),
        conn_name: "主库".into(),
        db_kind: "mysql".into(),
        database: "orders_db".into(),
        sql: "ALTER USER 'app'@'%' IDENTIFIED BY 'SuperSecret123!';".into(),
        ok: true,
        duration_ms: 8,
        ..Default::default()
      })
      .expect("add e1");
    assert_eq!(e1.action, "ddl");
    assert!(!e1.sql.contains("SuperSecret123!"));

    let _e2 = store
      .sql_history_add(&SqlHistoryEntry {
        conn_id: "c1".into(),
        conn_name: "主库".into(),
        db_kind: "mysql".into(),
        database: "analytics_db".into(),
        sql: "SELECT COUNT(*) FROM events".into(),
        ok: true,
        duration_ms: 15,
        row_count: 1,
        ..Default::default()
      })
      .expect("add e2");

    // 分库 JSONL 文件均已独立落盘
    let f1 = store.audit_file_path("c1", "orders_db");
    let f2 = store.audit_file_path("c1", "analytics_db");
    assert!(f1.exists());
    assert!(f2.exists());
    let f1_content = std::fs::read_to_string(&f1).expect("read f1");
    assert!(!f1_content.contains("SuperSecret123!"));

    // 分库分桶统计
    let buckets = store.audit_log_buckets().expect("buckets");
    assert_eq!(buckets.len(), 2);

    // 按库筛选
    let only_orders = store
      .sql_history_list_filtered(Some(50), Some("c1"), Some("orders_db"), None)
      .expect("filter orders");
    assert_eq!(only_orders.len(), 1);
    assert_eq!(only_orders[0].database, "orders_db");

    // 按单库清理，不影响另一库的日志与文件
    store
      .sql_history_clear_scoped(Some("c1"), Some("orders_db"))
      .expect("clear orders_db");
    assert!(!f1.exists());
    assert!(f2.exists());
    let remaining = store.sql_history_list(Some(50)).expect("remaining");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].database, "analytics_db");
  }
}

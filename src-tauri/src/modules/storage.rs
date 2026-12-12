//! [GravitexAI] 数据存储层：配了 `SQL_DSN`（与 gravitex Go 同格式，也兼容 `AGM_MYSQL_URL`）时，账号、配置和二开数据文件改存 MySQL；
//! 没配时完全照旧读写本地文件（桌面版、本地开发不受影响）。
//!
//! 做法是"按路径拦截"：数据目录下被托管的文件（账号 json、账号索引、gui_config.json、
//! 二开的几个 json）读写都走这里，其余文件（日志、SQLite、设备指纹等）仍走磁盘。
//! 这样官方代码里散落的几十处文件读写只需把 `std::fs::xxx` 换成 `storage::xxx`。
//!
//! - **读全部走内存缓存**：启动时把表里的数据全部加载进内存，请求路径上不查库
//! - **写**：先写 MySQL（同一事务里记一条变更），成功后更新本机缓存
//! - **多机同步**：后台每 3 秒按变更表拉取其他机器的修改，刷新本机缓存
//! - **凭证加密**：账号文件里的 refresh_token / access_token / id_token 入库前用
//!   `AGM_STORAGE_KEY` 派生的密钥 AES-GCM 加密，内存缓存里是明文
//! - 首次启动表为空时，自动把本地现有文件导入（本地文件保留作备份，之后不再更新）

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose, Engine as _};
use dashmap::DashMap;
use mysql::prelude::*;
use once_cell::sync::OnceCell;
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 账号索引、全局配置、二开数据文件（相对数据目录）
const MANAGED_DOCS: &[&str] = &[
    "accounts.json",
    "gui_config.json",
    "account_health.json",
    "account_limits.json",
    "business_projects.json",
    "business_routes.json",
    "operator_auth.json",
    "account_owners.json",
    "admin_auth.json",
    "ui_sessions.json",
    "pool_exhausted.json",
    "pool_limits.json",
    "zdr_tokens.json",
    "warmup_history.json",
];

/// 账号文件里要加密的凭证字段（位于 `token` 对象下）
const SECRET_TOKEN_FIELDS: &[&str] = &["refresh_token", "access_token", "id_token"];
const ENC_PREFIX: &str = "agm1:";
const SYNC_INTERVAL: Duration = Duration::from_secs(3);
/// Redis 频道：有机器改了托管文件（消息内容是发出方的机器标识）
const CHANGE_CHANNEL: &str = "storage-changed";

#[derive(Clone)]
struct Entry {
    content: Arc<String>,
    updated_ms: i64,
}

struct MysqlStore {
    pool: mysql::Pool,
    cache: DashMap<String, Entry>,
    cipher: Aes256Gcm,
    data_dir: PathBuf,
    /// 已同步到的变更表 id
    last_change_id: AtomicU64,
}

static STORE: OnceCell<Option<Arc<MysqlStore>>> = OnceCell::new();

/// 其他机器改了托管文件时的回调（参数是相对路径，如 `accounts/<id>.json`）
type RemoteChangeHook = Box<dyn Fn(&str) + Send + Sync>;
static REMOTE_CHANGE_HOOK: OnceCell<RemoteChangeHook> = OnceCell::new();

/// 注册"其他机器改了数据"的回调，只能注册一次
pub fn on_remote_change<F: Fn(&str) + Send + Sync + 'static>(f: F) {
    let _ = REMOTE_CHANGE_HOOK.set(Box::new(f));
}

fn notify_remote_change(key: &str) {
    if let Some(hook) = REMOTE_CHANGE_HOOK.get() {
        hook(key);
    }
}

fn store() -> Option<&'static Arc<MysqlStore>> {
    STORE.get().and_then(|s| s.as_ref())
}

/// 是否启用了 MySQL 存储
pub fn mysql_enabled() -> bool {
    store().is_some()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn other_err<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::new(io::ErrorKind::Other, e.to_string())
}

fn not_found() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "not found in storage")
}

/// 数据目录下的相对路径，是托管文件才返回（统一用 `/` 分隔）
fn managed_key_in(data_dir: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(data_dir).ok()?;
    let parts: Vec<&str> = rel.iter().filter_map(|p| p.to_str()).collect();
    match parts.as_slice() {
        [name] if MANAGED_DOCS.contains(name) => Some((*name).to_string()),
        ["accounts", file] if file.ends_with(".json") && !file.starts_with('.') => {
            Some(format!("accounts/{}", file))
        }
        _ => None,
    }
}

fn managed_key(path: &Path) -> Option<(&'static Arc<MysqlStore>, String)> {
    let s = store()?;
    managed_key_in(&s.data_dir, path).map(|k| (s, k))
}

/// 这个路径是否由 MySQL 托管（未启用 MySQL 时恒为 false）
pub fn is_managed(path: &Path) -> bool {
    managed_key(path).is_some()
}

// ---------------------------------------------------------------------------
// 对外的文件式接口：签名与 std::fs 对齐，未托管的路径直接走磁盘
// ---------------------------------------------------------------------------

pub fn read_to_string<P: AsRef<Path>>(path: P) -> io::Result<String> {
    let path = path.as_ref();
    match managed_key(path) {
        Some((s, key)) => s
            .cache
            .get(&key)
            .map(|e| e.content.as_str().to_string())
            .ok_or_else(not_found),
        None => std::fs::read_to_string(path),
    }
}

pub fn read<P: AsRef<Path>>(path: P) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    match managed_key(path) {
        Some(_) => read_to_string(path).map(String::into_bytes),
        None => std::fs::read(path),
    }
}

pub fn write<P: AsRef<Path>, C: AsRef<[u8]>>(path: P, contents: C) -> io::Result<()> {
    let path = path.as_ref();
    match managed_key(path) {
        Some((s, key)) => {
            let text = String::from_utf8_lossy(contents.as_ref()).into_owned();
            s.put(&key, text)
        }
        None => std::fs::write(path, contents),
    }
}

pub fn remove_file<P: AsRef<Path>>(path: P) -> io::Result<()> {
    let path = path.as_ref();
    match managed_key(path) {
        Some((s, key)) => s.delete(&key),
        None => std::fs::remove_file(path),
    }
}

pub fn exists<P: AsRef<Path>>(path: P) -> bool {
    let path = path.as_ref();
    match managed_key(path) {
        Some((s, key)) => s.cache.contains_key(&key),
        None => path.exists(),
    }
}

/// 长度 + 修改时间（托管文件用最后写入时间），用于按文件变化失效的缓存
pub fn len_and_mtime<P: AsRef<Path>>(path: P) -> io::Result<(u64, SystemTime)> {
    let path = path.as_ref();
    match managed_key(path) {
        Some((s, key)) => {
            let e = s.cache.get(&key).ok_or_else(not_found)?;
            Ok((
                e.content.len() as u64,
                UNIX_EPOCH + Duration::from_millis(e.updated_ms.max(0) as u64),
            ))
        }
        None => {
            let meta = std::fs::metadata(path)?;
            Ok((meta.len(), meta.modified()?))
        }
    }
}

/// `read_dir` 的替身：只提供 `path()`，足够官方代码里"遍历账号目录"的写法使用
pub struct DirItem(PathBuf);

impl DirItem {
    pub fn path(&self) -> PathBuf {
        self.0.clone()
    }
}

/// 与 `std::fs::read_dir` 用法兼容（`for e in entries`、`.flatten()`、`.filter_map(|e| e.ok())`）；
/// 账号目录托管时从缓存里列
pub fn read_dir<P: AsRef<Path>>(dir: P) -> io::Result<std::vec::IntoIter<io::Result<DirItem>>> {
    let dir = dir.as_ref();
    let items: Vec<io::Result<DirItem>> = if is_managed_accounts_dir(dir) {
        list_json_files(dir)?.into_iter().map(|p| Ok(DirItem(p))).collect()
    } else {
        std::fs::read_dir(dir)?
            .map(|e| e.map(|e| DirItem(e.path())))
            .collect()
    };
    Ok(items.into_iter())
}

fn is_managed_accounts_dir(dir: &Path) -> bool {
    store()
        .and_then(|s| dir.strip_prefix(&s.data_dir).ok().map(|r| r == Path::new("accounts")))
        .unwrap_or(false)
}

/// 列出目录下的 `.json` 文件路径；账号目录托管时从缓存里列
pub fn list_json_files<P: AsRef<Path>>(dir: P) -> io::Result<Vec<PathBuf>> {
    let dir = dir.as_ref();
    if let Some(s) = store().filter(|_| is_managed_accounts_dir(dir)) {
        {
            let mut out: Vec<PathBuf> = s
                .cache
                .iter()
                .filter_map(|e| {
                    e.key()
                        .strip_prefix("accounts/")
                        .map(|f| dir.join(f))
                })
                .collect();
            out.sort();
            return Ok(out);
        }
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        if p.extension().map_or(false, |e| e == "json") {
            out.push(p);
        }
    }
    out.sort();
    Ok(out)
}

// ---------------------------------------------------------------------------
// 初始化
// ---------------------------------------------------------------------------

/// 启动时调用一次。没配 `SQL_DSN` / `AGM_MYSQL_URL` 时保持本地文件模式。
/// 配了但连不上或缺少 `AGM_STORAGE_KEY` 时返回错误，调用方应终止启动（避免两套数据分叉）。
pub fn init_from_env() -> Result<(), String> {
    let dsn = std::env::var("SQL_DSN").unwrap_or_default();
    let url = std::env::var("AGM_MYSQL_URL").unwrap_or_default();
    let opts = if !dsn.trim().is_empty() {
        parse_go_dsn(dsn.trim())?
    } else if !url.trim().is_empty() {
        mysql::OptsBuilder::from_opts(
            mysql::Opts::from_url(url.trim()).map_err(|e| format!("invalid AGM_MYSQL_URL: {}", e))?,
        )
    } else {
        let _ = STORE.set(None);
        return Ok(());
    };
    let secret = std::env::var("AGM_STORAGE_KEY").unwrap_or_default();
    if secret.trim().len() < 16 {
        return Err("SQL_DSN is set but AGM_STORAGE_KEY is missing or shorter than 16 chars".into());
    }
    let data_dir = crate::modules::account::get_data_dir()?;
    let store = MysqlStore::connect(opts, secret.trim(), data_dir)?;
    let store = Arc::new(store);
    store.ensure_schema()?;
    store.import_from_disk_if_empty()?;
    store.load_all()?;
    // 账号目录在磁盘上保留（官方代码会检查目录是否存在）
    let _ = std::fs::create_dir_all(store.data_dir.join("accounts"));
    STORE
        .set(Some(store.clone()))
        .map_err(|_| "storage already initialized".to_string())?;
    spawn_sync_loop(store.clone());
    tracing::info!(
        "[Storage] MySQL storage enabled: {} documents cached",
        store.cache.len()
    );
    Ok(())
}

/// Redis 可用时订阅变更通知：别的机器一改，本机立刻拉取（轮询仍保留兜底）
pub fn enable_redis_notify() {
    let Some(s) = store().cloned() else { return };
    if !crate::modules::redis_store::enabled() {
        return;
    }
    crate::modules::redis_store::subscribe(CHANGE_CHANNEL, move |_from| {
        if let Err(e) = s.pull_changes() {
            tracing::warn!("[Storage] pull changes on notify failed: {}", e);
        }
    });
}

fn spawn_sync_loop(store: Arc<MysqlStore>) {
    std::thread::Builder::new()
        .name("agm-storage-sync".into())
        .spawn(move || {
            let mut tick: u64 = 0;
            loop {
                std::thread::sleep(SYNC_INTERVAL);
                if let Err(e) = store.pull_changes() {
                    tracing::warn!("[Storage] pull changes failed: {}", e);
                }
                tick += 1;
                // 约每小时清理一次一天前的变更记录
                if tick % 1200 == 0 {
                    let _ = store.prune_changes();
                }
            }
        })
        .ok();
}

impl MysqlStore {
    fn connect(opts: mysql::OptsBuilder, secret: &str, data_dir: PathBuf) -> Result<Self, String> {
        let builder = opts
            .tcp_connect_timeout(Some(Duration::from_secs(5)))
            .read_timeout(Some(Duration::from_secs(10)))
            .write_timeout(Some(Duration::from_secs(10)));
        let pool = mysql::Pool::new(builder).map_err(|e| format!("mysql connect failed: {}", e))?;
        let key = Sha256::digest(format!("agm-storage:{}", secret).as_bytes());
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
        Ok(Self {
            pool,
            cache: DashMap::new(),
            cipher,
            data_dir,
            last_change_id: AtomicU64::new(0),
        })
    }

    fn conn(&self) -> io::Result<mysql::PooledConn> {
        self.pool.get_conn().map_err(other_err)
    }

    fn ensure_schema(&self) -> Result<(), String> {
        let mut c = self.conn().map_err(|e| e.to_string())?;
        c.query_drop(
            r"CREATE TABLE IF NOT EXISTS agm_files (
                path VARCHAR(255) NOT NULL PRIMARY KEY,
                content LONGTEXT NOT NULL,
                updated_ms BIGINT NOT NULL,
                KEY idx_updated (updated_ms)
            ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci",
        )
        .map_err(|e| e.to_string())?;
        c.query_drop(
            r"CREATE TABLE IF NOT EXISTS agm_file_changes (
                id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
                path VARCHAR(255) NOT NULL,
                created_ms BIGINT NOT NULL,
                KEY idx_created (created_ms)
            ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci",
        )
        .map_err(|e| e.to_string())?;
        // 方便人工查询的账号视图（凭证字段是密文）
        c.query_drop(
            r"CREATE OR REPLACE VIEW agm_accounts_view AS
              SELECT SUBSTRING(path, 10, CHAR_LENGTH(path) - 14) AS id,
                     JSON_UNQUOTE(JSON_EXTRACT(content, '$.email')) AS email,
                     JSON_EXTRACT(content, '$.disabled') AS disabled,
                     JSON_EXTRACT(content, '$.proxy_disabled') AS proxy_disabled,
                     JSON_UNQUOTE(JSON_EXTRACT(content, '$.proxy_disabled_reason')) AS proxy_disabled_reason,
                     JSON_UNQUOTE(JSON_EXTRACT(content, '$.token.project_id')) AS project_id,
                     JSON_EXTRACT(content, '$.priority') AS priority_internal,
                     FROM_UNIXTIME(updated_ms / 1000) AS updated_at
              FROM agm_files WHERE path LIKE 'accounts/%'",
        )
        .map_err(|e| e.to_string())?;
        let last: Option<u64> = c
            .query_first("SELECT MAX(id) FROM agm_file_changes")
            .map_err(|e| e.to_string())?
            .flatten();
        self.last_change_id.store(last.unwrap_or(0), Ordering::SeqCst);
        Ok(())
    }

    fn import_from_disk_if_empty(&self) -> Result<(), String> {
        let mut c = self.conn().map_err(|e| e.to_string())?;
        let count: Option<u64> = c
            .query_first("SELECT COUNT(*) FROM agm_files")
            .map_err(|e| e.to_string())?;
        if count.unwrap_or(0) > 0 {
            return Ok(());
        }
        let mut files: Vec<(String, String)> = Vec::new();
        for name in MANAGED_DOCS {
            if let Ok(text) = std::fs::read_to_string(self.data_dir.join(name)) {
                files.push((name.to_string(), text));
            }
        }
        if let Ok(entries) = std::fs::read_dir(self.data_dir.join("accounts")) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Some(key) = managed_key_in(&self.data_dir, &p) {
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        files.push((key, text));
                    }
                }
            }
        }
        for (key, text) in files.iter() {
            self.put(key, text.clone()).map_err(|e| format!("import {} failed: {}", key, e))?;
        }
        tracing::info!("[Storage] imported {} local files into MySQL", files.len());
        Ok(())
    }

    fn load_all(&self) -> Result<(), String> {
        let mut c = self.conn().map_err(|e| e.to_string())?;
        let rows: Vec<(String, String, i64)> = c
            .query("SELECT path, content, updated_ms FROM agm_files")
            .map_err(|e| e.to_string())?;
        for (path, content, updated_ms) in rows {
            let plain = self.decode(&path, &content);
            self.cache.insert(
                path,
                Entry {
                    content: Arc::new(plain),
                    updated_ms,
                },
            );
        }
        Ok(())
    }

    /// 写入（存在即覆盖），并记一条变更供其他机器同步
    fn put(&self, key: &str, plain: String) -> io::Result<()> {
        let prev_ms = self.cache.get(key).map(|e| e.updated_ms).unwrap_or(0);
        // 保证同一文件的修改时间单调递增，按 (长度, 修改时间) 失效的缓存才不会漏
        let updated_ms = now_ms().max(prev_ms + 1);
        let stored = self.encode(key, &plain);
        let mut c = self.conn()?;
        let mut tx = c.start_transaction(mysql::TxOpts::default()).map_err(other_err)?;
        tx.exec_drop(
            "INSERT INTO agm_files (path, content, updated_ms) VALUES (?, ?, ?)
             ON DUPLICATE KEY UPDATE content = VALUES(content), updated_ms = VALUES(updated_ms)",
            (key, &stored, updated_ms),
        )
        .map_err(other_err)?;
        tx.exec_drop(
            "INSERT INTO agm_file_changes (path, created_ms) VALUES (?, ?)",
            (key, updated_ms),
        )
        .map_err(other_err)?;
        tx.commit().map_err(other_err)?;
        self.cache.insert(
            key.to_string(),
            Entry {
                content: Arc::new(plain),
                updated_ms,
            },
        );
        crate::modules::redis_store::publish(CHANGE_CHANNEL, crate::modules::redis_store::node_id());
        Ok(())
    }

    fn delete(&self, key: &str) -> io::Result<()> {
        if !self.cache.contains_key(key) {
            return Err(not_found());
        }
        let mut c = self.conn()?;
        let mut tx = c.start_transaction(mysql::TxOpts::default()).map_err(other_err)?;
        tx.exec_drop("DELETE FROM agm_files WHERE path = ?", (key,))
            .map_err(other_err)?;
        tx.exec_drop(
            "INSERT INTO agm_file_changes (path, created_ms) VALUES (?, ?)",
            (key, now_ms()),
        )
        .map_err(other_err)?;
        tx.commit().map_err(other_err)?;
        self.cache.remove(key);
        crate::modules::redis_store::publish(CHANGE_CHANNEL, crate::modules::redis_store::node_id());
        Ok(())
    }

    /// 拉取其他机器的修改（自己的修改也会拉到，内容相同，无副作用）
    fn pull_changes(&self) -> Result<(), String> {
        // 轮询线程和 Redis 通知线程可能同时触发，串行执行
        static PULL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PULL_LOCK.lock().map_err(|e| e.to_string())?;
        let since = self.last_change_id.load(Ordering::SeqCst);
        let mut c = self.conn().map_err(|e| e.to_string())?;
        let changes: Vec<(u64, String)> = c
            .exec(
                "SELECT id, path FROM agm_file_changes WHERE id > ? ORDER BY id LIMIT 1000",
                (since,),
            )
            .map_err(|e| e.to_string())?;
        let Some(max_id) = changes.iter().map(|(id, _)| *id).max() else {
            return Ok(());
        };
        let mut paths: Vec<String> = changes.into_iter().map(|(_, p)| p).collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            let row: Option<(String, i64)> = c
                .exec_first(
                    "SELECT content, updated_ms FROM agm_files WHERE path = ?",
                    (&path,),
                )
                .map_err(|e| e.to_string())?;
            match row {
                Some((content, updated_ms)) => {
                    let newer = self
                        .cache
                        .get(&path)
                        .map(|e| updated_ms > e.updated_ms)
                        .unwrap_or(true);
                    // 比本机缓存新 = 别的机器改的（本机自己写的时间戳和缓存一致）
                    if newer {
                        let plain = self.decode(&path, &content);
                        self.cache.insert(
                            path.clone(),
                            Entry {
                                content: Arc::new(plain),
                                updated_ms,
                            },
                        );
                        notify_remote_change(&path);
                    }
                }
                None => {
                    if self.cache.remove(&path).is_some() {
                        notify_remote_change(&path);
                    }
                }
            }
        }
        self.last_change_id.store(max_id, Ordering::SeqCst);
        Ok(())
    }

    fn prune_changes(&self) -> Result<(), String> {
        let mut c = self.conn().map_err(|e| e.to_string())?;
        c.exec_drop(
            "DELETE FROM agm_file_changes WHERE created_ms < ?",
            (now_ms() - 24 * 3600 * 1000,),
        )
        .map_err(|e| e.to_string())
    }

    fn encrypt_value(&self, plain: &str) -> Option<String> {
        encrypt_value(&self.cipher, plain)
    }

    fn decrypt_value(&self, stored: &str) -> Option<String> {
        decrypt_value(&self.cipher, stored)
    }

    fn encode(&self, key: &str, plain: &str) -> String {
        encode(&self.cipher, key, plain)
    }

    fn decode(&self, key: &str, stored: &str) -> String {
        decode(&self.cipher, key, stored)
    }
}

fn encrypt_value(cipher: &Aes256Gcm, plain: &str) -> Option<String> {
        let mut nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ct = cipher
            .encrypt(Nonce::from_slice(&nonce), plain.as_bytes())
            .ok()?;
        let mut buf = nonce.to_vec();
        buf.extend_from_slice(&ct);
        Some(format!("{}{}", ENC_PREFIX, general_purpose::STANDARD.encode(buf)))
    }

fn decrypt_value(cipher: &Aes256Gcm, stored: &str) -> Option<String> {
        let raw = general_purpose::STANDARD
            .decode(stored.strip_prefix(ENC_PREFIX)?)
            .ok()?;
        if raw.len() < 13 {
            return None;
        }
        let (nonce, ct) = raw.split_at(12);
        let plain = cipher.decrypt(Nonce::from_slice(nonce), ct).ok()?;
        String::from_utf8(plain).ok()
    }

/// 明文 → 入库内容：账号文件加密凭证字段，其他原样
fn encode(cipher: &Aes256Gcm, key: &str, plain: &str) -> String {
        if !key.starts_with("accounts/") {
            return plain.to_string();
        }
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(plain) else {
            return plain.to_string();
        };
        if let Some(token) = v.get_mut("token").and_then(|t| t.as_object_mut()) {
            for field in SECRET_TOKEN_FIELDS {
                if let Some(serde_json::Value::String(s)) = token.get_mut(*field) {
                    if !s.is_empty() && !s.starts_with(ENC_PREFIX) {
                        if let Some(enc) = encrypt_value(cipher, s) {
                            *s = enc;
                        }
                    }
                }
            }
        }
        serde_json::to_string_pretty(&v).unwrap_or_else(|_| plain.to_string())
    }

/// 入库内容 → 明文
fn decode(cipher: &Aes256Gcm, key: &str, stored: &str) -> String {
        if !key.starts_with("accounts/") || !stored.contains(ENC_PREFIX) {
            return stored.to_string();
        }
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(stored) else {
            return stored.to_string();
        };
        if let Some(token) = v.get_mut("token").and_then(|t| t.as_object_mut()) {
            for field in SECRET_TOKEN_FIELDS {
                if let Some(serde_json::Value::String(s)) = token.get_mut(*field) {
                    if s.starts_with(ENC_PREFIX) {
                        match decrypt_value(cipher, s) {
                            Some(plain) => *s = plain,
                            None => tracing::error!(
                                "[Storage] failed to decrypt {} of {} (wrong AGM_STORAGE_KEY?)",
                                field,
                                key
                            ),
                        }
                    }
                }
            }
        }
        serde_json::to_string_pretty(&v).unwrap_or_else(|_| stored.to_string())
}

/// 解析 gravitex Go 同款 DSN：`user:pass@tcp(host:port)/db?参数`（密码里可以带 `@`）
fn parse_go_dsn(dsn: &str) -> Result<mysql::OptsBuilder, String> {
    let err = || format!("invalid SQL_DSN, expected user:pass@tcp(host:port)/db");
    let (cred, rest) = dsn.rsplit_once("@tcp(").ok_or_else(err)?;
    let (addr, rest) = rest.split_once(')').ok_or_else(err)?;
    let db = rest
        .trim_start_matches('/')
        .split('?')
        .next()
        .unwrap_or_default();
    let (user, pass) = cred.split_once(':').unwrap_or((cred, ""));
    let (host, port) = addr.rsplit_once(':').unwrap_or((addr, "3306"));
    let port: u16 = port.parse().map_err(|_| err())?;
    if user.is_empty() || host.is_empty() || db.is_empty() {
        return Err(err());
    }
    Ok(mysql::OptsBuilder::new()
        .user(Some(user))
        .pass(Some(pass))
        .ip_or_hostname(Some(host))
        .tcp_port(port)
        .db_name(Some(db)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_dsn_parsing() {
        let o: mysql::Opts = parse_go_dsn("root:Pa@ss@tcp(rm-x.mysql.rds.aliyuncs.com:3306)/gravitex_anti?charset=utf8mb4&parseTime=true").unwrap().into();
        assert_eq!(o.get_user(), Some("root"));
        assert_eq!(o.get_pass(), Some("Pa@ss"));
        assert_eq!(o.get_ip_or_hostname(), "rm-x.mysql.rds.aliyuncs.com");
        assert_eq!(o.get_tcp_port(), 3306);
        assert_eq!(o.get_db_name(), Some("gravitex_anti"));
        assert!(parse_go_dsn("nonsense").is_err());
    }

    #[test]
    fn managed_paths() {
        let d = Path::new("/data");
        assert_eq!(managed_key_in(d, Path::new("/data/accounts.json")).as_deref(), Some("accounts.json"));
        assert_eq!(managed_key_in(d, Path::new("/data/gui_config.json")).as_deref(), Some("gui_config.json"));
        assert_eq!(managed_key_in(d, Path::new("/data/accounts/abc.json")).as_deref(), Some("accounts/abc.json"));
        assert_eq!(managed_key_in(d, Path::new("/data/accounts/.tmp.json")), None);
        assert_eq!(managed_key_in(d, Path::new("/data/accounts/x/abc.json")), None);
        assert_eq!(managed_key_in(d, Path::new("/data/proxy_logs.db")), None);
        assert_eq!(managed_key_in(d, Path::new("/data/device_original.json")), None);
        assert_eq!(managed_key_in(d, Path::new("/other/accounts.json")), None);
    }

    #[test]
    fn token_fields_roundtrip_encrypted() {
        let key = Sha256::digest(b"agm-storage:test-secret-123456");
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let plain = r#"{"id":"a","email":"x@y.com","token":{"refresh_token":"1//secret","access_token":"ya29.x","project_id":"p"}}"#;
        let stored = encode(&cipher, "accounts/a.json", plain);
        assert!(!stored.contains("1//secret"));
        assert!(!stored.contains("ya29.x"));
        assert!(stored.contains("\"project_id\": \"p\""));
        let back: serde_json::Value = serde_json::from_str(&decode(&cipher, "accounts/a.json", &stored)).unwrap();
        assert_eq!(back["token"]["refresh_token"], "1//secret");
        assert_eq!(back["token"]["access_token"], "ya29.x");
        // 非账号文件不加密
        assert_eq!(encode(&cipher, "gui_config.json", "{\"api_key\":\"k\"}"), "{\"api_key\":\"k\"}");
    }
}

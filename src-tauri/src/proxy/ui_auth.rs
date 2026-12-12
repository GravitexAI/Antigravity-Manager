//! [GravitexAI] 后台登录：账号 + 密码换会话令牌。
//!
//! - 超级管理员：一个账号（`admin_auth.json`，首次启动用 `.env` 的 `AGM_ADMIN_USERNAME` /
//!   `AGM_ADMIN_PASSWORD` 初始化，之后在「设置」里改密码）
//! - 上号员：名字 + 自己的密码（`operator_auth.json`）
//! - 登录成功发 `agms_` 开头的会话令牌，前端放在 Authorization 头里；有效 7 天，退出即失效
//! - 启用账号登录后，旧的「Web 管理后台密码 / API Key」不能再登录后台（只用于反代调用）
//! - 同一账号连续输错 10 次锁 15 分钟

use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration, Instant};

const ADMIN_FILE: &str = "admin_auth.json";
const SESSIONS_FILE: &str = "ui_sessions.json";
const TOKEN_PREFIX: &str = "agms_";
const SESSION_TTL_SECS: i64 = 7 * 24 * 3600;
const MAX_FAILURES: u32 = 10;
const LOCK_WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AdminAuth {
    username: String,
    salt: String,
    password_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum SessionRole {
    Admin,
    Operator { operator_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Session {
    #[serde(flatten)]
    role: SessionRole,
    name: String,
    expires_at: i64,
}

/// 校验通过的会话身份
pub enum Identity {
    Admin,
    Operator { id: String, name: String },
}

static ADMIN: once_cell::sync::Lazy<RwLock<Option<AdminAuth>>> =
    once_cell::sync::Lazy::new(|| RwLock::new(None));
/// key = 令牌的 sha256（库里不存明文令牌）
static SESSIONS: once_cell::sync::Lazy<RwLock<HashMap<String, Session>>> =
    once_cell::sync::Lazy::new(|| RwLock::new(HashMap::new()));
static FAILURES: once_cell::sync::Lazy<RwLock<HashMap<String, (u32, Instant)>>> =
    once_cell::sync::Lazy::new(|| RwLock::new(HashMap::new()));

fn data_path(name: &str) -> Option<std::path::PathBuf> {
    crate::modules::account::get_data_dir().ok().map(|d| d.join(name))
}

fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect()
}

fn salted(salt: &str, password: &str) -> String {
    sha256_hex(&format!("{}:{}", salt, password))
}

fn hash_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{:02x}", b)).collect()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// 启动时调用：加载超管账号和会话；没有超管账号时用环境变量初始化
pub fn init() {
    let loaded: Option<AdminAuth> = data_path(ADMIN_FILE)
        .and_then(|p| crate::modules::storage::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok());
    let admin = match loaded {
        Some(a) => Some(a),
        None => {
            let user = std::env::var("AGM_ADMIN_USERNAME").unwrap_or_default();
            let pass = std::env::var("AGM_ADMIN_PASSWORD").unwrap_or_default();
            if user.trim().is_empty() || pass.is_empty() {
                None
            } else {
                let salt = random_hex(16);
                let a = AdminAuth {
                    username: user.trim().to_string(),
                    password_sha256: salted(&salt, &pass),
                    salt,
                };
                if let Some(p) = data_path(ADMIN_FILE) {
                    let _ = crate::modules::storage::write(p, serde_json::to_string_pretty(&a).unwrap_or_default());
                }
                tracing::info!("[UiAuth] super admin account initialized from environment: {}", a.username);
                Some(a)
            }
        }
    };
    if let Ok(mut m) = ADMIN.write() {
        *m = admin;
    }
    reload_sessions();
}

/// 是否已启用账号登录（有超管账号）。没启用时保持官方的「管理密码 / API Key」登录
pub fn enabled() -> bool {
    ADMIN.read().map(|a| a.is_some()).unwrap_or(false)
}

/// 其他机器改了会话或超管账号时重新加载（MySQL 存储多机同步）
pub fn reload_sessions() {
    let loaded: HashMap<String, Session> = data_path(SESSIONS_FILE)
        .and_then(|p| crate::modules::storage::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if let Ok(mut m) = SESSIONS.write() {
        *m = loaded;
    }
}

pub fn reload_admin() {
    let loaded: Option<AdminAuth> = data_path(ADMIN_FILE)
        .and_then(|p| crate::modules::storage::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok());
    if loaded.is_some() {
        if let Ok(mut m) = ADMIN.write() {
            *m = loaded;
        }
    }
}

fn persist_sessions(map: &HashMap<String, Session>) {
    if let Some(p) = data_path(SESSIONS_FILE) {
        let _ = crate::modules::storage::write(p, serde_json::to_string(map).unwrap_or_default());
    }
}

/// 令牌 → 身份；过期、上号员被停用/删除都返回 None
pub fn resolve(token: &str) -> Option<Identity> {
    if !token.starts_with(TOKEN_PREFIX) {
        return None;
    }
    let key = sha256_hex(token);
    let session = SESSIONS.read().ok()?.get(&key).cloned()?;
    if session.expires_at < now() {
        return None;
    }
    match session.role {
        SessionRole::Admin => Some(Identity::Admin),
        SessionRole::Operator { operator_id } => {
            let name = crate::proxy::operator_role::enabled_operator_name(&operator_id)?;
            Some(Identity::Operator { id: operator_id, name })
        }
    }
}

/// 这个令牌对应的名字（/whoami 用）
pub fn session_name(token: &str) -> Option<String> {
    SESSIONS.read().ok()?.get(&sha256_hex(token)).map(|s| s.name.clone())
}

fn locked(username: &str) -> bool {
    FAILURES
        .read()
        .ok()
        .and_then(|m| m.get(username).cloned())
        .map_or(false, |(n, since)| n >= MAX_FAILURES && since.elapsed() < LOCK_WINDOW)
}

fn record_failure(username: &str) {
    if let Ok(mut m) = FAILURES.write() {
        let e = m.entry(username.to_string()).or_insert((0, Instant::now()));
        if e.1.elapsed() >= LOCK_WINDOW {
            *e = (0, Instant::now());
        }
        e.0 += 1;
    }
}

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(serde_json::json!({ "error": msg }))).into_response()
}

#[derive(Deserialize)]
pub struct LoginRequest {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
}

/// POST /api/ui-login {username, password} → {token, role, name, expires_at}（免鉴权）
pub async fn login(Json(req): Json<LoginRequest>) -> Response {
    let username = req.username.trim().to_string();
    if username.is_empty() || req.password.is_empty() {
        return err(StatusCode::BAD_REQUEST, "请输入账号和密码");
    }
    if !enabled() {
        return err(StatusCode::BAD_REQUEST, "服务端未配置超级管理员账号（AGM_ADMIN_USERNAME / AGM_ADMIN_PASSWORD）");
    }
    if locked(&username) {
        return err(StatusCode::TOO_MANY_REQUESTS, "密码错误次数过多，请 15 分钟后再试");
    }

    let admin = ADMIN.read().ok().and_then(|a| a.clone());
    let identity = match admin {
        Some(a) if a.username == username && hash_eq(&salted(&a.salt, &req.password), &a.password_sha256) => {
            Some((SessionRole::Admin, a.username.clone()))
        }
        _ => crate::proxy::operator_role::verify_login(&username, &req.password)
            .map(|(id, name)| (SessionRole::Operator { operator_id: id }, name)),
    };
    let Some((role, name)) = identity else {
        record_failure(&username);
        // 统一提示，避免暴露账号是否存在
        tokio::time::sleep(Duration::from_millis(300)).await;
        return err(StatusCode::UNAUTHORIZED, "账号或密码错误");
    };
    if let Ok(mut m) = FAILURES.write() {
        m.remove(&username);
    }

    let token = format!("{}{}", TOKEN_PREFIX, random_hex(24));
    let expires_at = now() + SESSION_TTL_SECS;
    let role_str = match role {
        SessionRole::Admin => "admin",
        SessionRole::Operator { .. } => "operator",
    };
    if let Ok(mut m) = SESSIONS.write() {
        let t = now();
        m.retain(|_, s| s.expires_at > t);
        m.insert(sha256_hex(&token), Session { role, name: name.clone(), expires_at });
        persist_sessions(&m);
    }
    tracing::info!("[UiAuth] login ok: {} ({})", name, role_str);
    Json(serde_json::json!({ "token": token, "role": role_str, "name": name, "expires_at": expires_at }))
        .into_response()
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().trim_start_matches("Bearer ").trim_start_matches("bearer ").trim().to_string())
}

/// POST /api/ui-logout：让当前令牌失效
pub async fn logout(headers: HeaderMap) -> Response {
    if let Some(token) = bearer(&headers) {
        if let Ok(mut m) = SESSIONS.write() {
            if m.remove(&sha256_hex(&token)).is_some() {
                persist_sessions(&m);
            }
        }
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// 删除某个上号员的全部会话（停用/删除/改密码时调用）
pub fn revoke_operator(operator_id: &str) {
    if let Ok(mut m) = SESSIONS.write() {
        let before = m.len();
        m.retain(|_, s| s.role != SessionRole::Operator { operator_id: operator_id.to_string() });
        if m.len() != before {
            persist_sessions(&m);
        }
    }
}

#[derive(Deserialize)]
pub struct ChangeAdminPassword {
    #[serde(default)]
    old_password: String,
    #[serde(default)]
    new_password: String,
}

/// POST /api/admin-password {old_password, new_password}（仅超管）：改完其他超管会话全部失效
pub async fn change_admin_password(headers: HeaderMap, Json(req): Json<ChangeAdminPassword>) -> Response {
    let Some(mut a) = ADMIN.read().ok().and_then(|a| a.clone()) else {
        return err(StatusCode::BAD_REQUEST, "未启用账号登录");
    };
    if !hash_eq(&salted(&a.salt, &req.old_password), &a.password_sha256) {
        return err(StatusCode::BAD_REQUEST, "原密码不对");
    }
    if req.new_password.chars().count() < 8 {
        return err(StatusCode::BAD_REQUEST, "新密码至少 8 位");
    }
    a.salt = random_hex(16);
    a.password_sha256 = salted(&a.salt, &req.new_password);
    if let Some(p) = data_path(ADMIN_FILE) {
        if let Err(e) = crate::modules::storage::write(p, serde_json::to_string_pretty(&a).unwrap_or_default()) {
            return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("保存失败: {}", e));
        }
    }
    if let Ok(mut m) = ADMIN.write() {
        *m = Some(a);
    }
    // 只保留当前这个会话，其他地方登录的超管全部下线
    let current = bearer(&headers).map(|t| sha256_hex(&t));
    if let Ok(mut m) = SESSIONS.write() {
        m.retain(|k, s| s.role != SessionRole::Admin || Some(k) == current.as_ref());
        persist_sessions(&m);
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_role_serde_roundtrip() {
        let s = Session { role: SessionRole::Operator { operator_id: "op1".into() }, name: "张三".into(), expires_at: 1 };
        let j = serde_json::to_string(&s).unwrap();
        assert!(j.contains("\"role\":\"operator\""));
        let back: Session = serde_json::from_str(&j).unwrap();
        assert_eq!(back.role, SessionRole::Operator { operator_id: "op1".into() });
        let a: Session = serde_json::from_str(r#"{"role":"admin","name":"antiAdmin","expires_at":2}"#).unwrap();
        assert_eq!(a.role, SessionRole::Admin);
    }

    #[test]
    fn salted_hash_differs_by_salt() {
        assert_ne!(salted("a", "pw"), salted("b", "pw"));
        assert!(hash_eq(&salted("a", "pw"), &salted("a", "pw")));
        assert!(resolve("not-a-session").is_none());
    }
}

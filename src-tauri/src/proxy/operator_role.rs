//! [GravitexAI] 上号员角色：可建多个上号员，每人一个名字+密码，用自己的密码登录 Web 后台，只能上号、看账号与用量；
//! 不能改配置、看流量日志、导出凭证、删号/停用/改优先级等。
//! 判定在后端白名单里做（不在白名单一律 403），前端隐藏菜单只是体验。

use axum::{
    body::Body,
    extract::Request,
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::RwLock;

const FILE_NAME: &str = "operator_auth.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Operator {
    id: String,
    name: String,
    /// 密码 sha256（hex），不落明文
    password_sha256: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    created_at: i64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct OperatorAuth {
    #[serde(default)]
    operators: Vec<Operator>,
}

static AUTH: once_cell::sync::Lazy<RwLock<OperatorAuth>> =
    once_cell::sync::Lazy::new(|| RwLock::new(load()));

/// 最近一次使用时间（只在内存，重启清空），key = 上号员 id
static LAST_SEEN: once_cell::sync::Lazy<RwLock<std::collections::HashMap<String, i64>>> =
    once_cell::sync::Lazy::new(|| RwLock::new(Default::default()));

fn file_path() -> Option<std::path::PathBuf> {
    crate::modules::account::get_data_dir().ok().map(|d| d.join(FILE_NAME))
}

fn load() -> OperatorAuth {
    file_path()
        .and_then(|p| crate::modules::storage::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn persist(auth: &OperatorAuth) -> Result<(), String> {
    let path = file_path().ok_or("data dir unavailable")?;
    crate::modules::storage::write(&path, serde_json::to_string_pretty(auth).unwrap_or_default())
        .map_err(|e| e.to_string())
}

fn hash(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect()
}

fn hash_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 传入的 key 是哪个启用中的上号员，返回 (id, 名字)
pub fn find(key: &str) -> Option<(String, String)> {
    if key.is_empty() {
        return None;
    }
    let h = hash(key);
    let auth = AUTH.read().ok()?;
    let mut hit = None;
    // 全部比一遍，不提前返回
    for op in auth.operators.iter() {
        if hash_eq(&h, &op.password_sha256) && op.enabled && hit.is_none() {
            hit = Some((op.id.clone(), op.name.clone()));
        }
    }
    hit
}

/// 传入的 key 是否为某个上号员的密码
pub fn matches(key: &str) -> bool {
    find(key).is_some()
}

/// 上号员允许的接口（路径已去掉 /api 前缀）
pub fn allowed(method: &Method, path: &str) -> bool {
    let p = path.trim_end_matches('/');
    let seg: Vec<&str> = p.trim_start_matches('/').split('/').collect();
    if *method == Method::GET {
        // 导出凭证不给
        if p == "/accounts/export" {
            return false;
        }
        return p == "/accounts"
            || p.starts_with("/accounts/")
            || p == "/account-health"
            || p == "/account-limits"
            || p.starts_with("/business-projects")
            || p.starts_with("/stats/")
            || p == "/auth/url"
            || p == "/config"
            || p == "/proxy/status"
            || p == "/whoami";
    }
    if *method == Method::POST {
        return matches!(
            p,
            "/accounts"
                | "/accounts/batch-import"
                | "/accounts/import/v1"
                | "/accounts/refresh"
                | "/accounts/oauth/prepare"
                | "/accounts/oauth/start"
                | "/accounts/oauth/complete"
                | "/accounts/oauth/cancel"
                | "/accounts/oauth/submit-code"
                | "/account-health/test"
                | "/proxy/test-model"
        ) || (seg.len() == 3
            && seg[0] == "accounts"
            && matches!(seg[2], "project-id" | "auto-fetch-project-id"));
    }
    false
}

/// 配置里的密钥、密码、带账号密码的代理地址一律抹掉再给上号员
fn redact(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                let lk = k.to_ascii_lowercase();
                let sensitive = lk.contains("password")
                    || lk.contains("secret")
                    || lk.contains("api_key")
                    || lk.contains("apikey")
                    || lk.ends_with("token")
                    || lk.ends_with("_key");
                if sensitive && val.is_string() {
                    *val = serde_json::Value::String(String::new());
                } else {
                    redact(val);
                }
            }
        }
        serde_json::Value::Array(arr) => arr.iter_mut().for_each(redact),
        serde_json::Value::String(s) => {
            if s.contains("://") && s.contains('@') {
                *s = String::new();
            }
        }
        _ => {}
    }
}

fn forbidden() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(serde_json::json!({ "error": "上号员账号无权执行此操作" })),
    )
        .into_response()
}

/// 鉴权中间件确认是上号员密码后调用
pub async fn handle(key: &str, request: Request, next: Next) -> Response {
    let Some((id, name)) = find(key) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Ok(mut m) = LAST_SEEN.write() {
        m.insert(id, chrono::Utc::now().timestamp());
    }
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    if path.trim_end_matches('/') == "/whoami" {
        return Json(serde_json::json!({ "role": "operator", "name": name })).into_response();
    }
    if !allowed(&method, &path) {
        tracing::warn!("[OperatorRole] denied {} {} operator={}", method, path, name);
        return forbidden();
    }
    if method != Method::GET {
        tracing::info!("[OperatorRole] {} {} operator={}", method, path, name);
    }
    let response = next.run(request).await;
    if method == Method::GET && path.trim_end_matches('/') == "/config" && response.status().is_success() {
        let (parts, body) = response.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024 * 1024).await else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let Ok(mut json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return forbidden();
        };
        redact(&mut json);
        let mut parts = parts;
        parts.headers.remove(axum::http::header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::from(json.to_string()));
    }
    response
}

/// GET /api/whoami（管理员走到这里；上号员在 handle 里直接返回）
pub async fn admin_whoami() -> impl IntoResponse {
    Json(serde_json::json!({ "role": "admin" }))
}

fn bad_request(msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg }))).into_response()
}

fn list_json(auth: &OperatorAuth) -> serde_json::Value {
    let seen = LAST_SEEN.read().map(|m| m.clone()).unwrap_or_default();
    serde_json::Value::Array(
        auth.operators
            .iter()
            .map(|o| {
                serde_json::json!({
                    "id": o.id,
                    "name": o.name,
                    "enabled": o.enabled,
                    "created_at": o.created_at,
                    "last_seen_at": seen.get(&o.id),
                })
            })
            .collect(),
    )
}

/// 校验密码：至少 8 位、不能和别的上号员重复
fn check_password(auth: &OperatorAuth, pwd: &str, except_id: Option<&str>) -> Result<String, Response> {
    if pwd.chars().count() < 8 {
        return Err(bad_request("上号员密码至少 8 位"));
    }
    let h = hash(pwd);
    if auth
        .operators
        .iter()
        .any(|o| Some(o.id.as_str()) != except_id && hash_eq(&o.password_sha256, &h))
    {
        return Err(bad_request("这个密码已被其他上号员使用，换一个"));
    }
    Ok(h)
}

/// GET /api/operators
pub async fn admin_list() -> Response {
    let auth = AUTH.read().map(|a| a.clone()).unwrap_or_default();
    Json(list_json(&auth)).into_response()
}

#[derive(Deserialize)]
pub struct CreateOperator {
    #[serde(default)]
    name: String,
    #[serde(default)]
    password: String,
}

/// POST /api/operators {name, password}
pub async fn admin_create(Json(req): Json<CreateOperator>) -> Response {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return bad_request("请填写上号员名字");
    }
    let Ok(mut auth) = AUTH.write() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if auth.operators.iter().any(|o| o.name == name) {
        return bad_request("已有同名上号员");
    }
    let h = match check_password(&auth, req.password.trim(), None) {
        Ok(h) => h,
        Err(r) => return r,
    };
    let mut next = auth.clone();
    next.operators.push(Operator {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        password_sha256: h,
        enabled: true,
        created_at: chrono::Utc::now().timestamp(),
    });
    if let Err(e) = persist(&next) {
        return bad_request(&format!("保存失败: {}", e));
    }
    *auth = next;
    Json(list_json(&auth)).into_response()
}

#[derive(Deserialize)]
pub struct UpdateOperator {
    name: Option<String>,
    password: Option<String>,
    enabled: Option<bool>,
}

/// POST /api/operators/:id {name?, password?, enabled?}
pub async fn admin_update(
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(req): Json<UpdateOperator>,
) -> Response {
    let Ok(mut auth) = AUTH.write() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut next = auth.clone();
    let new_hash = match req.password.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => match check_password(&next, p, Some(&id)) {
            Ok(h) => Some(h),
            Err(r) => return r,
        },
        None => None,
    };
    if let Some(n) = req.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        if next.operators.iter().any(|o| o.id != id && o.name == n) {
            return bad_request("已有同名上号员");
        }
    }
    let Some(op) = next.operators.iter_mut().find(|o| o.id == id) else {
        return (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "上号员不存在" }))).into_response();
    };
    if let Some(n) = req.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        op.name = n.to_string();
    }
    if let Some(h) = new_hash {
        op.password_sha256 = h;
    }
    if let Some(e) = req.enabled {
        op.enabled = e;
    }
    if let Err(e) = persist(&next) {
        return bad_request(&format!("保存失败: {}", e));
    }
    *auth = next;
    Json(list_json(&auth)).into_response()
}

/// DELETE /api/operators/:id
pub async fn admin_delete(axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    let Ok(mut auth) = AUTH.write() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut next = auth.clone();
    next.operators.retain(|o| o.id != id);
    if let Err(e) = persist(&next) {
        return bad_request(&format!("保存失败: {}", e));
    }
    *auth = next;
    Json(list_json(&auth)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_allowlist() {
        assert!(allowed(&Method::GET, "/accounts"));
        assert!(allowed(&Method::GET, "/accounts/abc/enterprise-usage"));
        assert!(allowed(&Method::GET, "/stats/token/summary"));
        assert!(allowed(&Method::POST, "/accounts/oauth/start"));
        assert!(allowed(&Method::POST, "/accounts/abc/project-id"));
        assert!(allowed(&Method::POST, "/accounts/batch-import"));
        assert!(!allowed(&Method::GET, "/accounts/export"));
        assert!(!allowed(&Method::POST, "/config"));
        assert!(!allowed(&Method::GET, "/proxy/logs"));
        assert!(!allowed(&Method::GET, "/user-tokens"));
        assert!(!allowed(&Method::DELETE, "/accounts/abc"));
        assert!(!allowed(&Method::POST, "/accounts/abc/toggle-proxy"));
        assert!(!allowed(&Method::POST, "/accounts/abc/priority"));
        assert!(!allowed(&Method::POST, "/accounts/oauth/client"));
        assert!(!allowed(&Method::POST, "/operators"));
        assert!(!allowed(&Method::GET, "/operators"));
    }

    #[test]
    fn redact_strips_secrets_and_proxy_credentials() {
        let mut v = serde_json::json!({
            "proxy": { "api_key": "sk-1", "admin_password": "p", "port": 8045,
                       "upstream_proxy": { "url": "socks5h://u:pw@1.2.3.4:1080" } },
            "max_tokens": 10
        });
        redact(&mut v);
        assert_eq!(v["proxy"]["api_key"], "");
        assert_eq!(v["proxy"]["admin_password"], "");
        assert_eq!(v["proxy"]["port"], 8045);
        assert_eq!(v["proxy"]["upstream_proxy"]["url"], "");
        assert_eq!(v["max_tokens"], 10);
    }
}

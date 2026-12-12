//! [GravitexAI] 上号员角色：用单独的上号员密码登录 Web 后台，只能上号、看账号与用量；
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct OperatorAuth {
    /// 上号员密码的 sha256（hex），空 = 未开启
    #[serde(default)]
    password_sha256: String,
}

static AUTH: once_cell::sync::Lazy<RwLock<OperatorAuth>> =
    once_cell::sync::Lazy::new(|| RwLock::new(load()));

fn file_path() -> Option<std::path::PathBuf> {
    crate::modules::account::get_data_dir().ok().map(|d| d.join(FILE_NAME))
}

fn load() -> OperatorAuth {
    file_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn hash(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect()
}

/// 传入的 key 是否为上号员密码
pub fn matches(key: &str) -> bool {
    let Ok(auth) = AUTH.read() else { return false };
    if auth.password_sha256.is_empty() || key.is_empty() {
        return false;
    }
    let h = hash(key);
    // 等长 hex 比较，逐字节异或避免提前返回
    h.len() == auth.password_sha256.len()
        && h.bytes()
            .zip(auth.password_sha256.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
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
pub async fn handle(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    if path.trim_end_matches('/') == "/whoami" {
        return Json(serde_json::json!({ "role": "operator" })).into_response();
    }
    if !allowed(&method, &path) {
        tracing::warn!("[OperatorRole] denied {} {}", method, path);
        return forbidden();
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

/// GET /api/operator-role
pub async fn admin_get() -> impl IntoResponse {
    let enabled = AUTH.read().map(|a| !a.password_sha256.is_empty()).unwrap_or(false);
    Json(serde_json::json!({ "enabled": enabled }))
}

#[derive(Deserialize)]
pub struct SetOperatorPassword {
    #[serde(default)]
    password: String,
}

/// POST /api/operator-role {password}，空 = 关闭上号员登录
pub async fn admin_set(Json(req): Json<SetOperatorPassword>) -> Response {
    let pwd = req.password.trim();
    if !pwd.is_empty() && pwd.chars().count() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "上号员密码至少 8 位" })),
        )
            .into_response();
    }
    let next = OperatorAuth {
        password_sha256: if pwd.is_empty() { String::new() } else { hash(pwd) },
    };
    let Some(path) = file_path() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Err(e) = std::fs::write(&path, serde_json::to_string_pretty(&next).unwrap_or_default()) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("保存失败: {}", e) })),
        )
            .into_response();
    }
    let enabled = !next.password_sha256.is_empty();
    if let Ok(mut a) = AUTH.write() {
        *a = next;
    }
    Json(serde_json::json!({ "enabled": enabled })).into_response()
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
        assert!(!allowed(&Method::POST, "/operator-role"));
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

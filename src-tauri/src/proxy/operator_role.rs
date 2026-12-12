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

/// 其他机器改了上号员列表时重新读（MySQL 存储多机同步）
pub fn reload_operators() {
    if let Ok(mut a) = AUTH.write() {
        *a = load();
    }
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
                | "/batch-oauth/links"
                | "/batch-oauth/complete"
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

/// 会新增账号的接口：请求前后比对账号 ID，新出现的记到这个上号员名下
fn adds_accounts(method: &Method, p: &str) -> bool {
    *method == Method::POST
        && matches!(
            p,
            "/accounts"
                | "/accounts/batch-import"
                | "/accounts/import/v1"
                | "/accounts/oauth/complete"
                | "/accounts/oauth/submit-code"
                | "/batch-oauth/complete"
        )
}

/// `/accounts/<id>/...` 里的账号 ID（排除 oauth、import 这类固定路径）
fn account_id_in_path(p: &str) -> Option<&str> {
    let seg: Vec<&str> = p.trim_start_matches('/').split('/').collect();
    if seg.len() >= 2 && seg[0] == "accounts" {
        let id = seg[1];
        let reserved = [
            "oauth", "batch-import", "import", "refresh", "current", "export", "reorder",
            "bulk-delete", "switch", "warmup", "sync", "device-preview", "restore-original",
        ];
        if !reserved.contains(&id) {
            return Some(id);
        }
    }
    None
}

fn deny(msg: &str) -> Response {
    (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": msg }))).into_response()
}

/// 同一时间只处理一个"新增账号"请求，避免两个上号员同时上号时归属算错
static ADD_LOCK: once_cell::sync::Lazy<tokio::sync::Mutex<()>> =
    once_cell::sync::Lazy::new(|| tokio::sync::Mutex::new(()));

async fn read_json_body(request: Request) -> Result<(axum::http::request::Parts, serde_json::Value), Response> {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 4 * 1024 * 1024)
        .await
        .map_err(|_| bad_request("请求体过大"))?;
    let json = if bytes.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_slice(&bytes).map_err(|_| bad_request("请求体不是 JSON"))?
    };
    Ok((parts, json))
}

fn rebuild(mut parts: axum::http::request::Parts, json: &serde_json::Value) -> Request {
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    Request::from_parts(parts, Body::from(json.to_string()))
}

async fn response_json(response: Response) -> Result<(axum::http::response::Parts, serde_json::Value), Response> {
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024 * 1024)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?;
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    Ok((parts, json))
}

fn json_response(mut parts: axum::http::response::Parts, json: &serde_json::Value) -> Response {
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(json.to_string()))
}

/// 账号登录：名字 + 密码，返回 (id, 名字)
pub fn verify_login(name: &str, password: &str) -> Option<(String, String)> {
    let h = hash(password);
    let auth = AUTH.read().ok()?;
    let mut hit = None;
    for op in auth.operators.iter() {
        if op.enabled && op.name == name && hash_eq(&h, &op.password_sha256) && hit.is_none() {
            hit = Some((op.id.clone(), op.name.clone()));
        }
    }
    hit
}

/// 启用中的上号员名字（会话校验用；停用/删除后返回 None）
pub fn enabled_operator_name(id: &str) -> Option<String> {
    AUTH.read()
        .ok()?
        .operators
        .iter()
        .find(|o| o.id == id && o.enabled)
        .map(|o| o.name.clone())
}

/// 鉴权中间件确认是上号员（账号登录的会话）后调用
pub async fn handle_as(op_id: String, name: String, request: Request, next: Next) -> Response {
    if let Ok(mut m) = LAST_SEEN.write() {
        m.insert(op_id.clone(), chrono::Utc::now().timestamp());
    }
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let p = path.trim_end_matches('/').to_string();
    if p == "/whoami" {
        return Json(serde_json::json!({ "role": "operator", "name": name })).into_response();
    }
    if !allowed(&method, &path) {
        tracing::warn!("[OperatorRole] denied {} {} operator={}", method, path, name);
        return forbidden();
    }
    if method != Method::GET {
        tracing::info!("[OperatorRole] {} {} operator={}", method, path, name);
    }

    // 只能操作自己上的号
    if let Some(account_id) = account_id_in_path(&p) {
        if !owns(&op_id, account_id) {
            return deny("这不是你上的号，不能查看或操作");
        }
    }

    let mut request = request;
    // 按号测试 / 测活：请求体里的账号也要是自己的
    if method == Method::POST && (p == "/proxy/test-model" || p == "/account-health/test") {
        let (parts, mut json) = match read_json_body(request).await {
            Ok(v) => v,
            Err(r) => return r,
        };
        if p == "/proxy/test-model" {
            let target = json
                .get("targetAccountId")
                .or_else(|| json.get("target_account_id"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            match target {
                Some(t) if owns(&op_id, &t) => {}
                _ => return deny("只能测试你自己上的号"),
            }
        } else {
            let mine = owned_ids(&op_id);
            let wanted: Vec<String> = match json.get("account_ids").and_then(|v| v.as_array()) {
                Some(ids) => ids
                    .iter()
                    .filter_map(|v| v.as_str())
                    .filter(|id| mine.contains(*id))
                    .map(str::to_string)
                    .collect(),
                None => mine.into_iter().collect(),
            };
            if wanted.is_empty() {
                return Json(serde_json::json!({ "tested": 0, "results": [] })).into_response();
            }
            json["account_ids"] = serde_json::json!(wanted);
        }
        request = rebuild(parts, &json);
    }

    // 新增 / 重新授权账号：前后比对（新出现的号，或凭证被更新的号）
    // - 新号、没有归属的号（管理员自己上的）→ 记到这个上号员名下
    // - 已经属于别的上号员 → 归属不变（凭证已按邮箱原地更新），结果里提示
    if adds_accounts(&method, &p) {
        let _guard = ADD_LOCK.lock().await;
        // 请求体里直接带的凭证（导入 / 粘贴 Refresh Token）：同一个凭证重复导入时凭证不变，也要算这个上号员上的
        let (parts, body_json) = match read_json_body(request).await {
            Ok(v) => v,
            Err(r) => return r,
        };
        let mut body_tokens = std::collections::HashSet::new();
        collect_refresh_tokens(&body_json, &mut body_tokens);
        let request = rebuild(parts, &body_json);
        let before = account_token_snapshot();
        let response = next.run(request).await;
        // 请求失败（凭证无效、参数错误等）不记归属
        if !response.status().is_success() {
            return response;
        }
        let after = account_token_snapshot();
        let touched: Vec<String> = after
            .iter()
            .filter(|(id, (_, tok))| {
                before.get(*id).map_or(true, |(_, old)| old != tok) || body_tokens.contains(tok.trim())
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut mine = Vec::new();
        let mut taken: Vec<(String, String)> = Vec::new(); // (邮箱, 原上号员)
        for id in &touched {
            match owner_of(id) {
                Some(o) if o.operator_id != op_id => {
                    taken.push((after.get(id).map(|(e, _)| e.clone()).unwrap_or_default(), o.operator_name))
                }
                _ => mine.push(id.clone()),
            }
        }
        if !mine.is_empty() {
            record_owner(&mine, &op_id, &name);
            tracing::info!("[OperatorRole] operator={} owns {} added/re-authorized account(s)", name, mine.len());
        }
        if !taken.is_empty() {
            tracing::warn!("[OperatorRole] operator={} re-authorized {} account(s) owned by others", name, taken.len());
        }
        // 批量授权的结果里标出"属于别的上号员"的行
        if p == "/batch-oauth/complete" && !taken.is_empty() && response.status().is_success() {
            let (parts, mut json) = match response_json(response).await {
                Ok(v) => v,
                Err(r) => return r,
            };
            if let Some(items) = json.get_mut("items").and_then(|v| v.as_array_mut()) {
                for it in items.iter_mut() {
                    let email = it.get("email").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                    if let Some((_, owner)) = taken.iter().find(|(e, _)| !e.is_empty() && *e == email) {
                        it["note"] = serde_json::json!(format!("这个号已由上号员「{}」上过，凭证已更新，仍归对方", owner));
                    }
                }
            }
            return json_response(parts, &json);
        }
        return response;
    }

    let response = next.run(request).await;
    if method != Method::GET || !response.status().is_success() {
        return response;
    }

    // 返回内容过滤：只留自己的号；配置抹掉密钥
    match p.as_str() {
        "/config" => {
            let (parts, mut json) = match response_json(response).await {
                Ok(v) => v,
                Err(r) => return r,
            };
            redact(&mut json);
            json_response(parts, &json)
        }
        "/accounts" => {
            let (parts, mut json) = match response_json(response).await {
                Ok(v) => v,
                Err(r) => return r,
            };
            let mine = owned_ids(&op_id);
            if let Some(list) = json.get_mut("accounts").and_then(|v| v.as_array_mut()) {
                list.retain(|a| a.get("id").and_then(|v| v.as_str()).map_or(false, |id| mine.contains(id)));
            }
            let current_is_mine = json
                .get("current_account_id")
                .and_then(|v| v.as_str())
                .map_or(false, |id| mine.contains(id));
            if !current_is_mine {
                json["current_account_id"] = serde_json::Value::Null;
            }
            json_response(parts, &json)
        }
        "/accounts/current" => {
            let (parts, json) = match response_json(response).await {
                Ok(v) => v,
                Err(r) => return r,
            };
            let mine = json
                .get("id")
                .and_then(|v| v.as_str())
                .map_or(false, |id| owns(&op_id, id));
            json_response(parts, if mine { &json } else { &serde_json::Value::Null })
        }
        "/account-health" | "/account-limits" => {
            let (parts, mut json) = match response_json(response).await {
                Ok(v) => v,
                Err(r) => return r,
            };
            let mine = owned_ids(&op_id);
            // 测活：{config, records:{id:..}}；限流：{id:..}
            let map = if p == "/account-health" {
                json.get_mut("records")
            } else {
                Some(&mut json)
            };
            if let Some(obj) = map.and_then(|v| v.as_object_mut()) {
                obj.retain(|id, _| mine.contains(id));
            }
            json_response(parts, &json)
        }
        _ => response,
    }
}

// ---------------------------------------------------------------------------
// 账号归属（谁上的号）：account_owners.json，账号 ID → 上号员
// ---------------------------------------------------------------------------

const OWNERS_FILE: &str = "account_owners.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountOwner {
    pub operator_id: String,
    pub operator_name: String,
    pub added_at: i64,
}

static OWNERS: once_cell::sync::Lazy<RwLock<std::collections::HashMap<String, AccountOwner>>> =
    once_cell::sync::Lazy::new(|| RwLock::new(load_owners()));

fn owners_path() -> Option<std::path::PathBuf> {
    crate::modules::account::get_data_dir().ok().map(|d| d.join(OWNERS_FILE))
}

fn load_owners() -> std::collections::HashMap<String, AccountOwner> {
    owners_path()
        .and_then(|p| crate::modules::storage::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// 其他机器改了归属文件时重新读（MySQL 存储多机同步）
pub fn reload_owners() {
    if let Ok(mut m) = OWNERS.write() {
        *m = load_owners();
    }
}

fn record_owner(account_ids: &[String], op_id: &str, op_name: &str) {
    let Ok(mut m) = OWNERS.write() else { return };
    let now = chrono::Utc::now().timestamp();
    for id in account_ids {
        m.insert(
            id.clone(),
            AccountOwner {
                operator_id: op_id.to_string(),
                operator_name: op_name.to_string(),
                added_at: now,
            },
        );
    }
    persist_owners(&m);
}

fn owns(op_id: &str, account_id: &str) -> bool {
    OWNERS
        .read()
        .map(|m| m.get(account_id).map_or(false, |o| o.operator_id == op_id))
        .unwrap_or(false)
}

fn owned_ids(op_id: &str) -> std::collections::HashSet<String> {
    OWNERS
        .read()
        .map(|m| {
            m.iter()
                .filter(|(_, o)| o.operator_id == op_id)
                .map(|(id, _)| id.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// 账号 ID → (邮箱, refresh_token)，用来判断这次请求新增或更新了哪些号
fn account_token_snapshot() -> std::collections::HashMap<String, (String, String)> {
    let ids: Vec<String> = crate::modules::account::load_account_index()
        .map(|idx| idx.accounts.into_iter().map(|a| a.id).collect())
        .unwrap_or_default();
    ids.into_iter()
        .filter_map(|id| {
            crate::modules::account::load_account(&id)
                .ok()
                .map(|a| (id, (a.email.clone(), a.token.refresh_token.clone())))
        })
        .collect()
}

/// 递归找出 JSON 里所有像 refresh_token 的字符串（以 1// 开头）
fn collect_refresh_tokens(v: &serde_json::Value, out: &mut std::collections::HashSet<String>) {
    match v {
        serde_json::Value::String(s) if s.trim().starts_with("1//") => {
            out.insert(s.trim().to_string());
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| collect_refresh_tokens(x, out)),
        serde_json::Value::Object(o) => o.values().for_each(|x| collect_refresh_tokens(x, out)),
        _ => {}
    }
}

fn persist_owners(m: &std::collections::HashMap<String, AccountOwner>) {
    if let Some(path) = owners_path() {
        let _ = crate::modules::storage::write(path, serde_json::to_string_pretty(m).unwrap_or_default());
    }
}

fn clear_owner_of_operator(op_id: &str) {
    if let Ok(mut m) = OWNERS.write() {
        let before = m.len();
        m.retain(|_, o| o.operator_id != op_id);
        if m.len() != before {
            persist_owners(&m);
        }
    }
}

#[derive(Deserialize)]
pub struct SetOwnerRequest {
    /// 转给哪个上号员；不填 / null = 归还管理员
    #[serde(default)]
    operator_id: Option<String>,
}

/// POST /api/account-owners/:id {operator_id?}（仅管理员）：把号转给某个上号员，或清除归属
pub async fn admin_set_owner(
    axum::extract::Path(account_id): axum::extract::Path<String>,
    Json(req): Json<SetOwnerRequest>,
) -> Response {
    let target = match req.operator_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(op) => match AUTH.read().ok().and_then(|a| a.operators.iter().find(|o| o.id == op).map(|o| o.name.clone())) {
            Some(name) => Some((op.to_string(), name)),
            None => return bad_request("上号员不存在"),
        },
        None => None,
    };
    let Ok(mut m) = OWNERS.write() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match target {
        Some((id, name)) => {
            m.insert(
                account_id,
                AccountOwner { operator_id: id, operator_name: name, added_at: chrono::Utc::now().timestamp() },
            );
        }
        None => {
            m.remove(&account_id);
        }
    }
    persist_owners(&m);
    Json(m.clone()).into_response()
}

fn owner_of(account_id: &str) -> Option<AccountOwner> {
    OWNERS.read().ok()?.get(account_id).cloned()
}

/// GET /api/account-owners（仅管理员）：账号 ID → 上号员
pub async fn admin_list_owners() -> Response {
    let m = OWNERS.read().map(|m| m.clone()).unwrap_or_default();
    Json(m).into_response()
}

/// GET /api/whoami（管理员走到这里；上号员在 handle 里直接返回）
pub async fn admin_whoami(headers: axum::http::HeaderMap) -> impl IntoResponse {
    let name = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().trim_start_matches("Bearer ").trim().to_string())
        .and_then(|t| crate::proxy::ui_auth::session_name(&t));
    Json(serde_json::json!({ "role": "admin", "name": name }))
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
    if let Some(h) = new_hash.clone() {
        op.password_sha256 = h;
    }
    if let Some(e) = req.enabled {
        op.enabled = e;
    }
    let revoke = new_hash.is_some() || req.enabled == Some(false);
    if let Err(e) = persist(&next) {
        return bad_request(&format!("保存失败: {}", e));
    }
    *auth = next;
    if revoke {
        crate::proxy::ui_auth::revoke_operator(&id);
    }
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
    crate::proxy::ui_auth::revoke_operator(&id);
    // 他上的号归还管理员（不再显示上号员标签）
    clear_owner_of_operator(&id);
    Json(list_json(&auth)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_allowlist() {
        assert!(allowed(&Method::GET, "/accounts"));
        assert!(allowed(&Method::GET, "/accounts/abc/enterprise-usage"));
        assert!(!allowed(&Method::GET, "/stats/token/summary"));
        assert!(allowed(&Method::POST, "/batch-oauth/complete"));
        assert!(!allowed(&Method::GET, "/account-owners"));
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
        assert!(!allowed(&Method::POST, "/admin-password"));
        assert!(!allowed(&Method::GET, "/operators"));
    }

    #[test]
    fn finds_refresh_tokens_in_body() {
        let mut out = std::collections::HashSet::new();
        collect_refresh_tokens(
            &serde_json::json!({"refresh_token": "1//a", "accounts": [{"refresh_token": " 1//b "}, {"x": "ya29"}], "n": 1}),
            &mut out,
        );
        assert_eq!(out.len(), 2);
        assert!(out.contains("1//a") && out.contains("1//b"));
    }

    #[test]
    fn account_id_extraction() {
        assert_eq!(account_id_in_path("/accounts/abc/project-id"), Some("abc"));
        assert_eq!(account_id_in_path("/accounts/abc"), Some("abc"));
        assert_eq!(account_id_in_path("/accounts/oauth/start"), None);
        assert_eq!(account_id_in_path("/accounts/batch-import"), None);
        assert_eq!(account_id_in_path("/accounts"), None);
        assert!(adds_accounts(&Method::POST, "/batch-oauth/complete"));
        assert!(!adds_accounts(&Method::GET, "/accounts"));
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

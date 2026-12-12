//! [GravitexAI 二开] Gemini Enterprise 企业接口（businessaicode）出站路由。
//!
//! Gemini Enterprise / Enterprise Plus 账号的企业模型（carbon、argon、neon 等）只在
//! `businessaicode.googleapis.com` 上可用；`cloudcode-pa` 把这类账号当作免费档处理。
//!
//! - 账号 → 企业接口配置（项目、套餐）存在独立文件 `business_routes.json`，
//!   不改官方账号结构，token 刷新也不会丢。
//! - 出站时把 v1internal 信封 `{model, project, request, ...}` 改写为企业接口要求的
//!   Gemini 原生请求体 `{model, contents, ...}`。
//! - 企业接口的响应是不带 `response` 外层的 Gemini 原生格式，下游解析器本来就兼容。
//!
//! 接口细节（2026-12-08 实测）见 `docs/功能更新/功能合并/main-alpha_独有功能清单.md` 1.2。

use axum::{extract::Path, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const BUSINESS_BASE_URL: &str = "https://businessaicode.googleapis.com/v1beta";
const ROUTES_FILE: &str = "business_routes.json";
/// Gemini Enterprise Plus 的套餐值（官方客户端 `entitlement.userTier`）
pub const DEFAULT_TIER: &str = "gcp-ge-plus-tier";

/// 企业接口接受的请求体顶层字段。v1internal 特有字段（如 `sessionId`、`cachedContent`）
/// 会被企业接口以 "Unknown name" 拒绝，所以按白名单保留。
const ALLOWED_REQUEST_FIELDS: &[&str] = &[
    "model",
    "contents",
    "systemInstruction",
    "tools",
    "toolConfig",
    "safetySettings",
    "generationConfig",
    "labels",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BusinessRoute {
    pub project: String,
    pub tier: String,
}

impl BusinessRoute {
    pub fn base_url(&self) -> String {
        format!(
            "{}/projects/{}/locations/global",
            BUSINESS_BASE_URL, self.project
        )
    }

    /// 在原查询串后追加 `entitlement.userTier`
    pub fn query_string(&self, original: Option<&str>) -> String {
        let tier = format!("entitlement.userTier={}", self.tier);
        match original.filter(|s| !s.is_empty()) {
            Some(qs) => format!("{}&{}", qs, tier),
            None => tier,
        }
    }
}

static ROUTES: LazyLock<RwLock<HashMap<String, BusinessRoute>>> =
    LazyLock::new(|| RwLock::new(load_routes()));

fn routes_path() -> Option<PathBuf> {
    crate::modules::account::get_data_dir()
        .ok()
        .map(|dir| dir.join(ROUTES_FILE))
}

fn load_routes() -> HashMap<String, BusinessRoute> {
    let Some(path) = routes_path() else {
        return HashMap::new();
    };
    match crate::modules::storage::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|e| {
            tracing::warn!("[Business] Failed to parse {}: {}", path.display(), e);
            HashMap::new()
        }),
        Err(_) => HashMap::new(),
    }
}

fn persist_routes(routes: &HashMap<String, BusinessRoute>) -> Result<(), String> {
    let path = routes_path().ok_or("data dir unavailable")?;
    let tmp = path.with_extension("json.tmp");
    let raw = serde_json::to_string_pretty(routes).map_err(|e| e.to_string())?;
    crate::modules::storage::write(&tmp, raw).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

pub fn route_for_account(account_id: &str) -> Option<BusinessRoute> {
    ROUTES.read().ok()?.get(account_id).cloned()
}

fn set_route(account_id: &str, route: Option<BusinessRoute>) -> Result<(), String> {
    let mut routes = ROUTES.write().map_err(|e| e.to_string())?;
    match route {
        Some(r) => {
            routes.insert(account_id.to_string(), r);
        }
        None => {
            routes.remove(account_id);
        }
    }
    persist_routes(&routes)
}

/// 生成类请求才走企业接口；countTokens 等其它方法仍走 v1internal。
pub fn route_for_request(method: &str, account_id: Option<&str>) -> Option<BusinessRoute> {
    if !matches!(method, "generateContent" | "streamGenerateContent") {
        return None;
    }
    account_id.and_then(route_for_account)
}

/// v1internal 信封 → 企业接口请求体（Gemini 原生格式）
pub fn to_business_body(body: &mut Value) {
    let Some(obj) = body.as_object_mut() else {
        return;
    };
    let model = obj.get("model").cloned();
    let mut inner = match obj.remove("request") {
        Some(Value::Object(map)) => map,
        _ => std::mem::take(obj),
    };
    if let Some(model) = model {
        inner.insert("model".to_string(), model);
    }
    inner.retain(|k, _| ALLOWED_REQUEST_FIELDS.contains(&k.as_str()));
    strip_unsupported_tools(&mut inner);
    *body = Value::Object(inner);
}

/// 企业接口不认 `googleSearch` 工具（400 Unknown name），去掉后若工具列表为空则整体移除
fn strip_unsupported_tools(inner: &mut Map<String, Value>) {
    let Some(Value::Array(tools)) = inner.get_mut("tools") else {
        return;
    };
    for tool in tools.iter_mut() {
        if let Some(obj) = tool.as_object_mut() {
            if obj.remove("googleSearch").is_some() {
                tracing::debug!("[Business] Dropped unsupported googleSearch tool");
            }
        }
    }
    tools.retain(|t| t.as_object().map_or(true, |o| !o.is_empty()));
    if tools.is_empty() {
        inner.remove("tools");
    }
}

async fn http_client(account_id: Option<&str>) -> rquest::Client {
    if let Some(pool) = crate::proxy::proxy_pool::get_global_proxy_pool() {
        pool.get_effective_standard_client(account_id, 15).await
    } else {
        crate::utils::http::get_standard_client()
    }
}

/// 调企业接口 fetchConfig，返回管理员允许的模型（`availableExperiences`）
async fn fetch_experiences(
    access_token: &str,
    route: &BusinessRoute,
    account_id: Option<&str>,
) -> Result<Vec<Value>, String> {
    let url = format!(
        "{}:fetchConfig?{}",
        route.base_url(),
        route.query_string(None)
    );
    let res = http_client(account_id)
        .await
        .get(&url)
        .timeout(std::time::Duration::from_secs(15))
        .header(
            rquest::header::AUTHORIZATION,
            format!("Bearer {}", access_token),
        )
        .header(
            rquest::header::USER_AGENT,
            crate::constants::current_egress_user_agent().as_str(),
        )
        .send()
        .await
        .map_err(|e| format!("fetchConfig request failed: {}", e))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "fetchConfig returned {}: {}",
            status.as_u16(),
            text.chars().take(300).collect::<String>()
        ));
    }
    let data: Value = serde_json::from_str(&text)
        .map_err(|e| format!("fetchConfig returned invalid JSON: {}", e))?;
    Ok(data
        .get("availableExperiences")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default())
}

fn experience_to_model_quota(exp: &Value) -> Option<crate::models::quota::ModelQuota> {
    let name = exp.get("name")?.as_str()?.to_string();
    let model = exp.get("model").cloned().unwrap_or(Value::Null);
    let as_i32 = |key: &str| {
        model
            .get(key)
            .and_then(|v| v.as_i64())
            .map(|n| n.min(i32::MAX as i64) as i32)
    };
    let mime_types: Option<HashMap<String, bool>> = model
        .get("supportedMimeTypes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.as_str().map(|s| (s.to_string(), true)))
                .collect()
        });
    let supports_images = mime_types
        .as_ref()
        .map(|m| m.keys().any(|k| k.starts_with("image/")));
    let supports_thinking = model
        .get("supportedThinkingLevels")
        .and_then(|v| v.as_array())
        .map(|levels| !levels.is_empty());
    Some(crate::models::quota::ModelQuota {
        name,
        // 企业接口不返回剩余配额，按可用处理
        percentage: 100,
        reset_time: String::new(),
        display_name: model
            .get("displayName")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        supports_images,
        supports_thinking,
        thinking_budget: None,
        recommended: None,
        max_tokens: as_i32("inputTokenLimit"),
        max_output_tokens: as_i32("outputTokenLimit"),
        model: model
            .get("modelId")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        supported_mime_types: mime_types,
    })
}

/// 企业账号的配额数据：模型清单来自 fetchConfig，等级固定为 ENTERPRISE
pub async fn fetch_quota(
    access_token: &str,
    route: &BusinessRoute,
    account_id: Option<&str>,
) -> Result<crate::models::quota::QuotaData, String> {
    let experiences = fetch_experiences(access_token, route, account_id).await?;
    let mut quota = crate::models::quota::QuotaData::new();
    for exp in &experiences {
        if let Some(model) = experience_to_model_quota(exp) {
            quota.add_model(model);
        }
    }
    quota.subscription_tier = Some("ENTERPRISE".to_string());
    quota.raw_tier = Some(route.tier.clone());
    tracing::info!(
        "[Business] Loaded {} enterprise models for account {:?} (project={}, tier={})",
        quota.models.len(),
        account_id,
        route.project,
        route.tier
    );
    Ok(quota)
}

// ---------------- 管理接口 ----------------

#[derive(Debug, Deserialize)]
pub struct BusinessRouteRequest {
    /// 企业项目 ID；为空表示关闭企业接口
    #[serde(default)]
    pub project: Option<String>,
    /// 套餐值，缺省为 `gcp-ge-plus-tier`
    #[serde(default)]
    pub tier: Option<String>,
}

/// `GET /api/accounts/:accountId/business-route`
pub async fn admin_get_business_route(Path(account_id): Path<String>) -> Json<Value> {
    Json(serde_json::json!({ "route": route_for_account(&account_id) }))
}

/// `POST /api/accounts/:accountId/business-route`
///
/// 设置前先用该账号的 token 调一次 fetchConfig 校验，失败则不保存。
/// 设置成功后需调 `/api/accounts/refresh` 让模型清单生效。
pub async fn admin_set_business_route(
    Path(account_id): Path<String>,
    Json(payload): Json<BusinessRouteRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let err = |status: StatusCode, msg: String| (status, Json(serde_json::json!({ "error": msg })));

    let project = payload
        .project
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());
    let Some(project) = project else {
        set_route(&account_id, None).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        return Ok(Json(serde_json::json!({ "route": null })));
    };
    let tier = payload
        .tier
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| DEFAULT_TIER.to_string());
    let route = BusinessRoute { project, tier };

    let account = crate::modules::account::load_account(&account_id)
        .map_err(|e| err(StatusCode::NOT_FOUND, e))?;
    let token = crate::modules::oauth::ensure_fresh_token(&account.token, Some(&account_id))
        .await
        .map_err(|e| err(StatusCode::BAD_GATEWAY, format!("Failed to refresh token: {}", e)))?;
    let experiences = fetch_experiences(&token.access_token, &route, Some(&account_id))
        .await
        .map_err(|e| err(StatusCode::BAD_REQUEST, e))?;
    let models: Vec<String> = experiences
        .iter()
        .filter_map(|e| e.get("name").and_then(|v| v.as_str()).map(str::to_string))
        .collect();

    set_route(&account_id, Some(route.clone()))
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    remember_project(&route.project);
    clear_cloudcode_quota_groups(&account_id)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "route": route, "models": models })))
}

/// 自动识别时依次尝试的套餐，高档优先。套餐不匹配时 fetchConfig 会返回 4xx。
const TIER_CANDIDATES: &[&str] = &["gcp-ge-ultra-tier", "gcp-ge-plus-tier", "gcp-ge-standard-tier"];

/// 识别成功过的企业项目（只增不减），供界面下拉和"自动获取"使用
const PROJECTS_FILE: &str = "business_projects.json";

fn projects_path() -> Option<PathBuf> {
    crate::modules::account::get_data_dir()
        .ok()
        .map(|dir| dir.join(PROJECTS_FILE))
}

fn stored_projects() -> Vec<String> {
    projects_path()
        .and_then(|p| crate::modules::storage::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// 已知的企业项目：记录过的项目 + 当前各账号正在用的项目，去重排序
pub fn known_projects() -> Vec<String> {
    let mut projects = stored_projects();
    if let Ok(routes) = ROUTES.read() {
        projects.extend(routes.values().map(|r| r.project.clone()));
    }
    projects.sort();
    projects.dedup();
    projects
}

fn remember_project(project: &str) {
    // 只看文件里记过的，不能算上正在用的路由，否则刚开启的项目永远写不进文件
    let mut projects = stored_projects();
    if projects.iter().any(|p| p == project) {
        return;
    }
    projects.push(project.to_string());
    projects.sort();
    if let Some(path) = projects_path() {
        let tmp = path.with_extension("json.tmp");
        let ok = serde_json::to_string_pretty(&projects)
            .map_err(|e| e.to_string())
            .and_then(|raw| crate::modules::storage::write(&tmp, raw).map_err(|e| e.to_string()))
            .and_then(|_| std::fs::rename(&tmp, &path).map_err(|e| e.to_string()));
        if let Err(e) = ok {
            tracing::warn!("[Business] Failed to remember project {}: {}", project, e);
        }
    }
}

enum Detection {
    /// 该项目是账号的企业项目
    Enterprise(BusinessRoute),
    /// Google 明确拒绝（套餐不符、没权限、项目不存在）
    NotEnterprise(String),
    /// Google 临时故障，无法判断
    Unavailable(String),
}

/// 用该项目逐个试套餐，拿到模型清单即为企业项目
async fn detect(account_id: &str, project: &str, access_token: &str) -> Detection {
    let mut errors: Vec<String> = Vec::new();
    let mut transient = false;
    for tier in TIER_CANDIDATES {
        let route = BusinessRoute {
            project: project.to_string(),
            tier: tier.to_string(),
        };
        match fetch_experiences_with_retry(access_token, &route, Some(account_id)).await {
            Ok(exps) if !exps.is_empty() => return Detection::Enterprise(route),
            Ok(_) => errors.push(format!("{}: no models", tier)),
            Err(e) => {
                transient |= is_transient_error(&e);
                errors.push(format!("{}: {}", tier, e));
            }
        }
    }
    let detail = errors.join(" | ");
    if transient {
        Detection::Unavailable(detail)
    } else {
        Detection::NotEnterprise(detail)
    }
}

async fn fresh_access_token(account_id: &str) -> Result<String, String> {
    let account = crate::modules::account::load_account(account_id)?;
    let token = crate::modules::oauth::ensure_fresh_token(&account.token, Some(account_id)).await?;
    Ok(token.access_token)
}

/// 开启企业接口：保存路由、清旧配额分组、记住项目、刷新配额
async fn enable_route(account_id: &str, route: &BusinessRoute) -> Result<(), String> {
    set_route(account_id, Some(route.clone()))?;
    clear_cloudcode_quota_groups(account_id)?;
    remember_project(&route.project);
    crate::modules::account::refresh_accounts_quotas_by_ids(&[account_id.to_string()]).await?;
    tracing::info!(
        "[Business] Enterprise route enabled for {}: project={}, tier={}",
        account_id,
        route.project,
        route.tier
    );
    Ok(())
}

/// 账号保存项目 ID 前调用，返回 Err 时调用方不保存项目 ID。
///
/// - 项目为空：关闭企业接口
/// - 是企业项目：自动识别套餐并开启企业接口
/// - 不是企业项目：拒绝保存，避免被官方逻辑改成 `aicode-consumers`
/// - Google 临时故障：原本就是这个项目的企业路由则保留，否则让用户稍后重试
pub async fn apply_project(
    account_id: &str,
    project: Option<&str>,
) -> Result<Option<BusinessRoute>, String> {
    let project = project.map(str::trim).filter(|p| !p.is_empty());
    let existing = route_for_account(account_id);
    let Some(project) = project else {
        if existing.is_some() {
            disable_route(account_id).await?;
        }
        return Ok(None);
    };

    let access_token = fresh_access_token(account_id).await?;
    match detect(account_id, project, &access_token).await {
        Detection::Enterprise(route) => {
            enable_route(account_id, &route).await?;
            Ok(Some(route))
        }
        Detection::Unavailable(detail) if existing.as_ref().is_some_and(|r| r.project == project) => {
            tracing::warn!(
                "[Business] Detection unavailable for {}, keeping existing route: {}",
                account_id,
                detail
            );
            Ok(existing)
        }
        Detection::Unavailable(detail) => {
            tracing::warn!("[Business] Detection unavailable for {}: {}", account_id, detail);
            Err("Google 服务暂时不可用，无法确认这个项目，请稍后再试".to_string())
        }
        Detection::NotEnterprise(detail) => {
            tracing::info!(
                "[Business] Project {} is not an enterprise project for {}: {}",
                project,
                account_id,
                detail
            );
            Err(format!(
                "项目 {} 不是这个账号的 Gemini Enterprise 项目，没有保存。请核对项目 ID（官方 Antigravity 客户端账号页可以看到）",
                project
            ))
        }
    }
}

/// "自动获取"：拿已知的企业项目逐个试，找到就开启企业接口并返回项目 ID
pub async fn auto_detect_project(account_id: &str) -> Result<String, String> {
    let projects = known_projects();
    if projects.is_empty() {
        return Err("还没有登记过企业项目，请手动填写一次项目 ID（官方 Antigravity 客户端账号页可以看到）".to_string());
    }
    let access_token = fresh_access_token(account_id).await?;
    for project in &projects {
        if let Detection::Enterprise(route) = detect(account_id, project, &access_token).await {
            enable_route(account_id, &route).await?;
            return Ok(route.project);
        }
    }
    Err(format!(
        "已登记的 {} 个企业项目都不属于这个账号，可能是新组织的号，请手动填写一次项目 ID（官方 Antigravity 客户端账号页可以看到）",
        projects.len()
    ))
}

/// `GET /api/business-projects`：界面下拉用的已知企业项目
pub async fn admin_list_projects() -> Json<Value> {
    Json(serde_json::json!(known_projects()))
}

/// fetchConfig 遇到 Google 临时故障（5xx、网络错误）时重试，避免把企业号误判成普通号
async fn fetch_experiences_with_retry(
    access_token: &str,
    route: &BusinessRoute,
    account_id: Option<&str>,
) -> Result<Vec<Value>, String> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match fetch_experiences(access_token, route, account_id).await {
            Err(e) if attempt < 3 && is_transient_error(&e) => {
                tracing::warn!("[Business] fetchConfig transient failure (attempt {}): {}", attempt, e);
                tokio::time::sleep(std::time::Duration::from_secs(attempt)).await;
            }
            result => return result,
        }
    }
}

fn is_transient_error(err: &str) -> bool {
    err.starts_with("fetchConfig request failed") || err.starts_with("fetchConfig returned 5")
}

/// 关闭企业接口并刷新配额，让模型清单回到 cloudcode-pa 的结果
async fn disable_route(account_id: &str) -> Result<(), String> {
    set_route(account_id, None)?;
    crate::modules::account::refresh_accounts_quotas_by_ids(&[account_id.to_string()]).await?;
    Ok(())
}

/// 监控指标里的配额单位换算成美元。2026-12-10 实测：上限 93_750_000 对应控制台 187.50 美元。
const QUOTA_UNITS_PER_USD: f64 = 500_000.0;

/// 企业项目共用的 Antigravity 周用量。不是个人 5 小时配额。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PooledUsage {
    pub used_usd: f64,
    pub limit_usd: f64,
    pub remaining_usd: f64,
    pub remaining_percent: f64,
    pub window_start: i64,
    pub window_end: i64,
    /// [GravitexAI] 上限来源：manual（管理员手填）/ monitoring（Google 监控）/ unknown（读不到）
    #[serde(default)]
    pub limit_source: String,
}

fn pooled_metric_infix(tier: &str) -> &'static str {
    if tier.contains("standard") {
        "enterprise_standard"
    } else {
        "enterprise_plus"
    }
}

fn pooled_metric_type(tier: &str, kind: &str) -> String {
    format!(
        "discoveryengine.googleapis.com/quota/ratev2/agentic_wtu_tier_{}_pp_weekly_regional/{}",
        pooled_metric_infix(tier),
        kind
    )
}

fn round_cents(units: f64) -> f64 {
    (units / QUOTA_UNITS_PER_USD * 100.0).round() / 100.0
}

fn point_units(series: &Value) -> Option<i64> {
    let value = series.pointer("/points/0/value")?;
    if let Some(raw) = value.get("int64Value") {
        if let Some(text) = raw.as_str() {
            return text.parse().ok();
        }
        if let Some(n) = raw.as_i64() {
            return Some(n);
        }
        if let Some(n) = raw.as_u64() {
            return i64::try_from(n).ok();
        }
    }
    value
        .get("doubleValue")
        .and_then(|v| v.as_f64())
        .map(|n| n as i64)
}

/// 同一指标会拆成多条序列。控制台那条周额度是数值最大的一条，不能取第一条。
fn dominant_series(body: &Value) -> Option<&Value> {
    body.get("timeSeries")?
        .as_array()?
        .iter()
        .filter(|series| point_units(series).is_some())
        .max_by_key(|series| point_units(series).unwrap_or(0))
}

fn gauge_units(body: &Value) -> Option<i64> {
    point_units(dominant_series(body)?)
}

fn window_start_of(body: &Value) -> i64 {
    dominant_series(body)
        .and_then(|series| series.pointer("/metric/labels/window_start_time"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// 把监控接口的用量、上限两条序列合成美元和剩余比例。
pub fn pooled_usage_from_series(usage: &Value, limit: &Value, now: i64) -> Option<PooledUsage> {
    let limit_units = gauge_units(limit)?;
    if limit_units <= 0 {
        return None;
    }
    Some(pooled_usage_from_units(
        summed_usage_units(usage, now)?,
        window_start_of(usage),
        Some(limit_units),
        "monitoring",
    ))
}

/// [GravitexAI] 本周已用量 = 所有还在 7 天窗口内的序列最新值之和。
/// Google 把一周的用量拆成很多条序列（window_start_time 不同），控制台显示的是总和；
/// 12-12 实测最大一条 93,255,020，其余 20 条合计约 42 万，加起来正好是控制台的 187.35 美元。
fn summed_usage_units(body: &Value, now: i64) -> Option<i64> {
    let series = body.get("timeSeries")?.as_array()?;
    let mut total = 0i64;
    let mut found = false;
    for item in series {
        let start = item
            .pointer("/metric/labels/window_start_time")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<i64>().ok());
        if start.is_some_and(|start| start + 7 * 24 * 3600 <= now) {
            continue;
        }
        if let Some(units) = point_units(item) {
            total += units;
            found = true;
        }
    }
    found.then_some(total)
}

/// 按数值组装。limit 为 None 时只报已用量（上限未知）。
fn pooled_usage_from_units(
    used_units: i64,
    window_start: i64,
    limit_units: Option<i64>,
    limit_source: &str,
) -> PooledUsage {
    let limit_units = limit_units.filter(|l| *l > 0);
    let (limit_usd, remaining_usd, remaining_percent) = match limit_units {
        Some(limit) => (
            round_cents(limit as f64),
            round_cents((limit - used_units).max(0) as f64),
            ((limit - used_units).max(0) as f64 / limit as f64 * 1000.0).round() / 10.0,
        ),
        None => (0.0, 0.0, 0.0),
    };
    PooledUsage {
        used_usd: round_cents(used_units as f64),
        limit_usd,
        remaining_usd,
        remaining_percent,
        window_start,
        window_end: if window_start > 0 {
            window_start + 7 * 24 * 3600
        } else {
            0
        },
        limit_source: if limit_units.is_some() {
            limit_source.to_string()
        } else {
            "unknown".to_string()
        },
    }
}

// ===== [GravitexAI] 周额度上限手动设置 =====
//
// Google 监控的 limit 指标只在额度被检查到快用完时才写点（12-11 实测只在额度池用完那半小时有点），
// 组织加席位后上限变了（187.5 → 225，Plus 每席位 37.5 美元/周）也不会更新。
// 读不到或不准时，管理员在界面上按项目手填上限，手填优先。存 pool_limits.json。

const POOL_LIMITS_FILE: &str = "pool_limits.json";

fn pool_limits_path() -> Option<PathBuf> {
    crate::modules::account::get_data_dir()
        .ok()
        .map(|dir| dir.join(POOL_LIMITS_FILE))
}

fn manual_pool_limits() -> HashMap<String, f64> {
    pool_limits_path()
        .and_then(|path| crate::modules::storage::read_to_string(path).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// `POST /api/business-projects/:project/limit`，body `{"limit_usd": 225}`；0 或 null 清除手填
pub async fn admin_set_pool_limit(
    Path(project): Path<String>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let fail = |e: String| (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e })));
    let mut limits = manual_pool_limits();
    match payload.get("limit_usd").and_then(|v| v.as_f64()).filter(|v| *v > 0.0) {
        Some(usd) => limits.insert(project.clone(), usd),
        None => limits.remove(&project),
    };
    let path = pool_limits_path().ok_or_else(|| fail("data dir unavailable".to_string()))?;
    let raw = serde_json::to_string_pretty(&limits).map_err(|e| fail(e.to_string()))?;
    crate::modules::storage::write(path, raw).map_err(|e| fail(e.to_string()))?;
    // 让列表马上看到新上限
    lock_usage_cache(&POOLED_USAGE_CACHE)
        .ready
        .retain(|key, _| !key.starts_with(&format!("{project}\n")));
    Ok(Json(serde_json::json!({ "project": project, "limit_usd": limits.get(&project) })))
}

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

fn query_escape(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

async fn query_time_series(
    access_token: &str,
    project: &str,
    metric_type: &str,
    lookback_secs: i64,
    account_id: &str,
) -> Result<Value, String> {
    let now = chrono::Utc::now().timestamp();
    let filter = format!("metric.type=\"{}\"", metric_type);
    let mut url = format!(
        "https://monitoring.googleapis.com/v3/projects/{}/timeSeries?filter={}&interval.startTime={}&interval.endTime={}&view=FULL",
        project,
        query_escape(&filter),
        query_escape(&rfc3339(now - lookback_secs)),
        query_escape(&rfc3339(now + 60)),
    );
    // [GravitexAI] 超过 1 小时的范围按小时取最大值，避免一周每分钟一个点
    if lookback_secs > 3600 {
        url.push_str("&aggregation.alignmentPeriod=3600s&aggregation.perSeriesAligner=ALIGN_MAX");
    }
    // 必须带账号 ID：None 会从代理池另挑一个，绑了专属代理的号会走错出口。
    let res = http_client(Some(account_id))
        .await
        .get(&url)
        .timeout(std::time::Duration::from_secs(20))
        .header(
            rquest::header::AUTHORIZATION,
            format!("Bearer {}", access_token),
        )
        .header("X-Goog-User-Project", project)
        .send()
        .await
        .map_err(|e| format!("monitoring request failed: {}", e))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "monitoring returned {}: {}",
            status.as_u16(),
            text.chars().take(240).collect::<String>()
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("monitoring returned invalid JSON: {}", e))
}

/// 用量大约每分钟一个点，缓存短于这个间隔没有意义，长了界面又会停在旧数字上。
const POOLED_USAGE_CACHE_TTL: Duration = Duration::from_secs(60);

fn usage_cache_key(project: &str, tier: &str) -> String {
    format!("{project}\n{tier}")
}

struct CachedPooledUsage {
    fetched_at: Instant,
    usage: PooledUsage,
}

#[derive(Default)]
struct PooledUsageCache {
    ready: HashMap<String, CachedPooledUsage>,
    inflight: HashMap<String, watch::Receiver<Option<Result<PooledUsage, String>>>>,
}

impl PooledUsageCache {
    fn lookup(&self, key: &str, now: Instant, ttl: Duration) -> Option<PooledUsage> {
        let entry = self.ready.get(key)?;
        if now.saturating_duration_since(entry.fetched_at) < ttl {
            Some(entry.usage.clone())
        } else {
            None
        }
    }
}

static POOLED_USAGE_CACHE: LazyLock<Arc<Mutex<PooledUsageCache>>> =
    LazyLock::new(|| Arc::new(Mutex::new(PooledUsageCache::default())));

fn lock_usage_cache(
    cache: &Mutex<PooledUsageCache>,
) -> std::sync::MutexGuard<'_, PooledUsageCache> {
    cache.lock().unwrap_or_else(|err| err.into_inner())
}

enum UsageJoin {
    Hit(PooledUsage),
    Leader(UsageLeader),
    Follower(watch::Receiver<Option<Result<PooledUsage, String>>>),
}

struct UsageLeader {
    cache: Arc<Mutex<PooledUsageCache>>,
    key: String,
    tx: Option<watch::Sender<Option<Result<PooledUsage, String>>>>,
}

impl UsageLeader {
    fn finish(mut self, result: Result<PooledUsage, String>, now: Instant) {
        self.publish(result, now);
    }

    fn publish(&mut self, result: Result<PooledUsage, String>, now: Instant) {
        let Some(tx) = self.tx.take() else {
            return;
        };
        let _ = tx.send(Some(result.clone()));
        let mut guard = lock_usage_cache(&self.cache);
        guard.inflight.remove(&self.key);
        if let Ok(usage) = result {
            guard.ready.insert(
                self.key.clone(),
                CachedPooledUsage {
                    fetched_at: now,
                    usage,
                },
            );
        }
    }
}

impl Drop for UsageLeader {
    fn drop(&mut self) {
        if self.tx.is_some() {
            self.publish(Err("企业周用量读取中断".to_string()), Instant::now());
        }
    }
}

fn begin_pooled_usage(
    cache: &Arc<Mutex<PooledUsageCache>>,
    key: &str,
    now: Instant,
    ttl: Duration,
) -> UsageJoin {
    let mut guard = lock_usage_cache(cache);
    if let Some(hit) = guard.lookup(key, now, ttl) {
        return UsageJoin::Hit(hit);
    }
    if let Some(rx) = guard.inflight.get(key) {
        return UsageJoin::Follower(rx.clone());
    }
    let (tx, rx) = watch::channel(None);
    guard.inflight.insert(key.to_string(), rx);
    drop(guard);
    UsageJoin::Leader(UsageLeader {
        cache: Arc::clone(cache),
        key: key.to_string(),
        tx: Some(tx),
    })
}

async fn wait_pooled_usage(
    mut rx: watch::Receiver<Option<Result<PooledUsage, String>>>,
) -> Result<PooledUsage, String> {
    loop {
        if let Some(result) = rx.borrow().clone() {
            return result;
        }
        if rx.changed().await.is_err() {
            return Err("企业周用量读取中断".to_string());
        }
    }
}

async fn load_pooled_usage(account_id: &str, route: &BusinessRoute) -> Result<PooledUsage, String> {
    let token = fresh_access_token(account_id).await?;
    let week = 7 * 24 * 3600;
    // 用量大约每分钟一个点；半小时内没点（这周没用过或刚闲下来）再看整周
    let mut usage = query_time_series(
        &token,
        &route.project,
        &pooled_metric_type(&route.tier, "net_usage"),
        30 * 60,
        account_id,
    )
    .await?;
    if summed_usage_units(&usage, chrono::Utc::now().timestamp()).is_none() {
        usage = query_time_series(
            &token,
            &route.project,
            &pooled_metric_type(&route.tier, "net_usage"),
            week,
            account_id,
        )
        .await?;
    }
    // 上限：手填优先；否则取监控里一周内最近的点（只有快用完时才有，可能是旧值）
    let (limit_units, source) = match manual_pool_limits().get(&route.project) {
        Some(usd) => (Some((usd * QUOTA_UNITS_PER_USD) as i64), "manual"),
        None => {
            let limit = query_time_series(
                &token,
                &route.project,
                &pooled_metric_type(&route.tier, "limit"),
                week + 3600,
                account_id,
            )
            .await?;
            (gauge_units(&limit), "monitoring")
        }
    };
    let now = chrono::Utc::now().timestamp();
    // 所有还在本周窗口内的序列求和（和控制台一致）；都过期了就是本周没用过
    let (used_units, window_start) = match summed_usage_units(&usage, now) {
        Some(units) => (units, window_start_of(&usage)),
        None => (0, 0),
    };
    let window_start = if window_start + week > now { window_start } else { 0 };
    Ok(pooled_usage_from_units(used_units, window_start, limit_units, source))
}

/// 读取企业项目的 Antigravity 周用量。调用方必须是该项目的管理员。
///
/// 同一项目、同一套餐的结果共用 60 秒。列表里每个企业号都会来问一次，
/// 同时进来的请求合并成一次，失败不缓存，下次还能再试。
pub async fn fetch_pooled_usage(account_id: &str) -> Result<PooledUsage, String> {
    let route = route_for_account(account_id).ok_or_else(|| "账号没有企业项目".to_string())?;
    let key = usage_cache_key(&route.project, &route.tier);
    let now = Instant::now();
    match begin_pooled_usage(&POOLED_USAGE_CACHE, &key, now, POOLED_USAGE_CACHE_TTL) {
        UsageJoin::Hit(usage) => Ok(usage),
        UsageJoin::Follower(rx) => wait_pooled_usage(rx).await,
        UsageJoin::Leader(leader) => {
            let result = load_pooled_usage(account_id, &route).await;
            leader.finish(result.clone(), Instant::now());
            result
        }
    }
}

/// [GravitexAI] 界面"刷新"按钮：丢掉这个项目的缓存再读
pub fn invalidate_pooled_usage(account_id: &str) {
    if let Some(route) = route_for_account(account_id) {
        let key = usage_cache_key(&route.project, &route.tier);
        lock_usage_cache(&POOLED_USAGE_CACHE).ready.remove(&key);
    }
}

/// `GET /api/accounts/:accountId/enterprise-usage[?refresh=1]`
pub async fn admin_get_pooled_usage(
    Path(account_id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>,
) -> Result<Json<PooledUsage>, (StatusCode, Json<Value>)> {
    if query.get("refresh").is_some_and(|v| v == "1" || v == "true") {
        invalidate_pooled_usage(&account_id);
    }
    match fetch_pooled_usage(&account_id).await {
        Ok(usage) => Ok(Json(usage)),
        Err(e) => Err((
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": e })),
        )),
    }
}

/// 清掉账号在 cloudcode-pa 时期留下的配额分组。
///
/// `Account::update_quota` 在新配额不带分组时会保留旧分组，而企业接口不返回分组，
/// 旧的免费档分组（只含 Hydrogen）会让网关把 argon 等判定为没有配额桶。
fn clear_cloudcode_quota_groups(account_id: &str) -> Result<(), String> {
    let _guard = crate::modules::account::lock_account_file_updates()?;
    let mut account = crate::modules::account::load_account(account_id)?;
    if let Some(quota) = account.quota.as_mut() {
        if quota.quota_groups.take().is_some() {
            crate::modules::account::save_account(&account)?;
        }
    }
    Ok(())
}

/// 企业接口额度池用完时回 400 "Quota pool exhausted ... Resets in 92h16m35s."。
/// 改写成 Google 标准的 429 RESOURCE_EXHAUSTED + QUOTA_EXHAUSTED（带 quotaResetDelay），
/// 网关就会按配额耗尽锁号到重置、换号，全池不可用时回 429，上层（gravitex）会换渠道，
/// 而不是当成请求参数错误把 400 直接甩给客户。不是这种错误返回 None。
pub fn rewrite_quota_pool_exhausted(status: u16, body: &str) -> Option<String> {
    if status != 400 || !body.contains("Quota pool exhausted") {
        return None;
    }
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string());
    let mut metadata = Map::new();
    if let Some((_, reset)) = message.split_once("Resets in ") {
        let reset = reset.trim().trim_end_matches('.');
        if !reset.is_empty() {
            metadata.insert("quotaResetDelay".to_string(), Value::String(reset.to_string()));
        }
    }
    Some(
        serde_json::json!({
            "error": {
                "code": 429,
                "message": message,
                "status": "RESOURCE_EXHAUSTED",
                "details": [{
                    "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                    "reason": "QUOTA_EXHAUSTED",
                    "domain": "businessaicode.googleapis.com",
                    "metadata": metadata,
                }],
            }
        })
        .to_string(),
    )
}

// ===== [GravitexAI] 企业额度池用完：同项目账号自动停用，到重置时间自动启用 =====
//
// 额度池按项目算，一个号报 "Quota pool exhausted" 说明同项目的号都用不了。
// 停用走系统停用（非手动意图），原因写明重置时间；后台每分钟检查一次，到点只恢复本功能停用的号，
// 手动停用或其他原因停用的号不碰。待恢复名单存 pool_exhausted.json，重启不丢。

const POOL_EXHAUSTED_FILE: &str = "pool_exhausted.json";
const POOL_EXHAUSTED_REASON_PREFIX: &str = "企业周额度用完";

static POOL_TOKEN_MANAGER: std::sync::OnceLock<Arc<crate::proxy::TokenManager>> =
    std::sync::OnceLock::new();
static POOL_EXHAUSTED_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

fn pool_exhausted_path() -> Option<PathBuf> {
    crate::modules::account::get_data_dir()
        .ok()
        .map(|dir| dir.join(POOL_EXHAUSTED_FILE))
}

fn load_pool_exhausted() -> HashMap<String, i64> {
    pool_exhausted_path()
        .and_then(|path| crate::modules::storage::read_to_string(path).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn persist_pool_exhausted(pending: &HashMap<String, i64>) {
    let Some(path) = pool_exhausted_path() else {
        return;
    };
    if let Ok(raw) = serde_json::to_string_pretty(pending) {
        if let Err(e) = crate::modules::storage::write(path, raw) {
            tracing::warn!("[Business] Failed to persist {}: {}", POOL_EXHAUSTED_FILE, e);
        }
    }
}

/// 额度池重置时刻（Unix 秒）：优先 quotaResetTimeStamp，其次文案里的 "Resets in 79h16m27s"
fn pool_reset_at(body: &str, now: i64) -> Option<i64> {
    if let Some(ts) = crate::proxy::rate_limit::extract_quota_reset_timestamp(body) {
        return Some(ts);
    }
    let (_, rest) = body.split_once("Resets in ")?;
    let mut seconds = 0f64;
    let mut number = String::new();
    for ch in rest.chars() {
        match ch {
            '0'..='9' | '.' => number.push(ch),
            'd' | 'h' | 'm' | 's' => {
                let value: f64 = number.parse().ok()?;
                seconds += value
                    * match ch {
                        'd' => 86400.0,
                        'h' => 3600.0,
                        'm' => 60.0,
                        _ => 1.0,
                    };
                number.clear();
            }
            _ => break,
        }
    }
    (seconds > 0.0).then(|| now + seconds.ceil() as i64)
}

/// 停用原因里给北京时间，方便直接看
fn beijing_time(ts: i64) -> String {
    let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("valid offset");
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|t| t.with_timezone(&offset).format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// 服务启动时调用：保存 TokenManager 并启动到点恢复的后台任务
pub fn install_pool_recovery(token_manager: Arc<crate::proxy::TokenManager>) {
    if POOL_TOKEN_MANAGER.set(token_manager).is_err() {
        return;
    }
    tokio::spawn(async {
        loop {
            recover_due_accounts().await;
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

/// 企业接口报额度池用完时调用：同项目的号全部系统停用，记下重置时间
pub async fn on_quota_pool_exhausted(project: String, body: String) {
    let _guard = POOL_EXHAUSTED_LOCK.lock().await;
    let now = chrono::Utc::now().timestamp();
    let reset_at = pool_reset_at(&body, now).unwrap_or(now + 3600);
    let reason = format!(
        "{}（项目 {}），{} 重置后自动启用",
        POOL_EXHAUSTED_REASON_PREFIX,
        project,
        beijing_time(reset_at)
    );
    let mut pending = load_pool_exhausted();
    let accounts: Vec<String> = load_routes()
        .into_iter()
        .filter(|(_, route)| route.project == project)
        .map(|(id, _)| id)
        .collect();
    for account_id in accounts {
        if pending.contains_key(&account_id) {
            pending.insert(account_id, reset_at);
            continue;
        }
        // 已经被手动或其他原因停用的号不接管，免得到点被误启用
        match crate::modules::account::load_account(&account_id) {
            Ok(account) if !account.proxy_disabled => {}
            _ => continue,
        }
        if let Err(e) = crate::modules::account::toggle_proxy_status_with_intent(
            &account_id,
            false,
            Some(&reason),
            false,
        ) {
            tracing::warn!("[Business] Failed to disable {} after pool exhaustion: {}", account_id, e);
            continue;
        }
        pending.insert(account_id.clone(), reset_at);
        if let Some(tm) = POOL_TOKEN_MANAGER.get() {
            let _ = tm.reload_account(&account_id).await;
        }
        tracing::warn!(
            "[Business] Quota pool exhausted for project {}, disabled account {} until {}",
            project,
            account_id,
            reset_at
        );
    }
    persist_pool_exhausted(&pending);
}

async fn recover_due_accounts() {
    let _guard = POOL_EXHAUSTED_LOCK.lock().await;
    let mut pending = load_pool_exhausted();
    if pending.is_empty() {
        return;
    }
    let now = chrono::Utc::now().timestamp();
    let due: Vec<String> = pending
        .iter()
        .filter(|(_, reset_at)| **reset_at <= now)
        .map(|(id, _)| id.clone())
        .collect();
    if due.is_empty() {
        return;
    }
    for account_id in due {
        pending.remove(&account_id);
        let Ok(account) = crate::modules::account::load_account(&account_id) else {
            continue;
        };
        let ours = account.proxy_disabled
            && account
                .proxy_disabled_reason
                .as_deref()
                .is_some_and(|r| r.starts_with(POOL_EXHAUSTED_REASON_PREFIX));
        if !ours {
            continue;
        }
        if let Err(e) =
            crate::modules::account::toggle_proxy_status_with_intent(&account_id, true, None, false)
        {
            tracing::warn!("[Business] Failed to re-enable {} after pool reset: {}", account_id, e);
            continue;
        }
        if let Some(tm) = POOL_TOKEN_MANAGER.get() {
            tm.prepare_manual_enable(&account_id);
            let _ = tm.reload_account(&account_id).await;
        }
        tracing::info!("[Business] Quota pool reset, re-enabled account {}", account_id);
    }
    persist_pool_exhausted(&pending);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pool_reset_time_from_timestamp_or_text() {
        let native = r#"{"error":{"details":[{"metadata":{"quotaResetDelay":"79h16m27.2s","quotaResetTimeStamp":"2026-12-14T09:05:07Z"}}]}}"#;
        assert_eq!(pool_reset_at(native, 0), Some(1797239107));
        let text = "Quota pool exhausted. Contact your administrator to enable overages. Resets in 92h16m35s.";
        assert_eq!(pool_reset_at(text, 1000), Some(1000 + 92 * 3600 + 16 * 60 + 35));
        assert_eq!(pool_reset_at("no reset here", 1000), None);
        assert_eq!(beijing_time(1797239107), "12-14 17:05");
    }

    #[test]
    fn quota_pool_exhausted_becomes_429_with_reset_delay() {
        let body = r#"{"error":{"code":400,"message":"Quota pool exhausted. Contact your administrator to enable overages. Resets in 92h16m35s.","status":"INVALID_ARGUMENT"}}"#;
        let rewritten: Value = serde_json::from_str(&rewrite_quota_pool_exhausted(400, body).unwrap()).unwrap();
        assert_eq!(rewritten["error"]["code"], 429);
        assert_eq!(rewritten["error"]["status"], "RESOURCE_EXHAUSTED");
        assert_eq!(rewritten["error"]["details"][0]["reason"], "QUOTA_EXHAUSTED");
        assert_eq!(rewritten["error"]["details"][0]["metadata"]["quotaResetDelay"], "92h16m35s");
        assert!(rewritten["error"]["message"].as_str().unwrap().contains("Quota pool exhausted"));
        // 其他 400 原样不动
        assert!(rewrite_quota_pool_exhausted(400, r#"{"error":{"message":"Request contains an invalid argument."}}"#).is_none());
        assert!(rewrite_quota_pool_exhausted(429, body).is_none());
    }

    #[test]
    fn transient_errors_are_retried_but_license_errors_are_not() {
        assert!(is_transient_error("fetchConfig returned 503: unavailable"));
        assert!(is_transient_error("fetchConfig request failed: timeout"));
        assert!(!is_transient_error("fetchConfig returned 403: license not valid"));
        assert!(!is_transient_error("fetchConfig returned 400: invalid argument"));
    }

    #[test]
    fn unwraps_envelope_and_keeps_only_supported_fields() {
        let mut body = json!({
            "project": "p",
            "requestId": "r",
            "requestType": "agent",
            "userAgent": "antigravity",
            "model": "gemini-4-carbon-high",
            "request": {
                "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
                "systemInstruction": {"parts": [{"text": "s"}]},
                "generationConfig": {"thinkingConfig": {"thinkingLevel": "HIGH"}},
                "sessionId": "sid",
                "cachedContent": "c"
            }
        });
        to_business_body(&mut body);
        let obj = body.as_object().unwrap();
        assert_eq!(obj.get("model"), Some(&json!("gemini-4-carbon-high")));
        assert!(obj.contains_key("contents"));
        assert!(obj.contains_key("systemInstruction"));
        assert!(obj.contains_key("generationConfig"));
        for gone in ["project", "request", "requestId", "requestType", "userAgent", "sessionId", "cachedContent"] {
            assert!(!obj.contains_key(gone), "{} should be removed", gone);
        }
    }

    #[test]
    fn drops_google_search_tool_and_empty_tool_list() {
        let mut body = json!({
            "model": "m",
            "request": {"contents": [], "tools": [{"googleSearch": {}}]}
        });
        to_business_body(&mut body);
        assert!(body.get("tools").is_none());

        let mut body = json!({
            "model": "m",
            "request": {"contents": [], "tools": [
                {"googleSearch": {}},
                {"functionDeclarations": [{"name": "f"}]}
            ]}
        });
        to_business_body(&mut body);
        assert_eq!(body["tools"], json!([{"functionDeclarations": [{"name": "f"}]}]));
    }

    #[test]
    fn query_string_appends_entitlement() {
        let route = BusinessRoute { project: "p".into(), tier: DEFAULT_TIER.into() };
        assert_eq!(route.query_string(Some("alt=sse")), "alt=sse&entitlement.userTier=gcp-ge-plus-tier");
        assert_eq!(route.query_string(None), "entitlement.userTier=gcp-ge-plus-tier");
        assert_eq!(
            route.base_url(),
            "https://businessaicode.googleapis.com/v1beta/projects/p/locations/global"
        );
    }

    #[test]
    fn only_generation_methods_use_business_route() {
        assert!(route_for_request("countTokens", Some("any")).is_none());
        assert!(route_for_request("generateContent", None).is_none());
    }

    #[test]
    fn pooled_usage_matches_console_dollars() {
        let usage = json!({
            "timeSeries": [{
                "metric": {"labels": {"window_start_time": "1796634307", "window_size": "7d"}},
                "points": [{"value": {"int64Value": "41722816"}}]
            }]
        });
        let limit = json!({
            "timeSeries": [{
                "points": [{"value": {"int64Value": "93750000"}}]
            }]
        });
        let parsed = pooled_usage_from_series(&usage, &limit, 1796634307 + 3600).unwrap();
        assert_eq!(parsed.used_usd, 83.45);
        assert_eq!(parsed.limit_usd, 187.5);
        assert_eq!(parsed.remaining_usd, 104.05);
        assert_eq!(parsed.remaining_percent, 55.5);
        assert_eq!(parsed.window_start, 1796634307);
        assert_eq!(parsed.window_end, 1796634307 + 7 * 24 * 3600);

        let usage_with_crumbs = json!({
            "timeSeries": [
                {
                    "metric": {"labels": {"window_start_time": "1796634308"}},
                    "points": [{"value": {"int64Value": "50"}}]
                },
                usage["timeSeries"][0].clone()
            ]
        });
        let picked = pooled_usage_from_series(&usage_with_crumbs, &limit, 1796634307 + 3600).unwrap();
        // 小序列也要算进去（控制台显示的是总和）
        assert_eq!(picked.used_usd, 83.45);
        assert_eq!(picked.window_start, 1796634307);
    }

    #[test]
    fn usage_sums_all_active_series_like_console() {
        let body = json!({"timeSeries": [
            {"metric": {"labels": {"window_start_time": "1796634307"}}, "points": [{"value": {"int64Value": "93255020"}}]},
            {"metric": {"labels": {"window_start_time": "1796841045"}}, "points": [{"value": {"int64Value": "348853"}}]},
            {"metric": {"labels": {"window_start_time": "1796723330"}}, "points": [{"value": {"int64Value": "73054"}}]},
            {"metric": {"labels": {"window_start_time": "1795000000"}}, "points": [{"value": {"int64Value": "999999"}}]}
        ]});
        // 最后一条已过期不算；前三条加起来 93,676,927 = 187.35 美元
        assert_eq!(summed_usage_units(&body, 1797040000), Some(93_676_927));
        assert_eq!(round_cents(93_676_927.0), 187.35);
    }

    #[test]
    fn pooled_usage_without_limit_reports_used_only() {
        let u = pooled_usage_from_units(93_252_555, 1796634307, None, "monitoring");
        assert_eq!(u.used_usd, 186.51);
        assert_eq!(u.limit_usd, 0.0);
        assert_eq!(u.limit_source, "unknown");
        let m = pooled_usage_from_units(93_252_555, 1796634307, Some(112_500_000), "manual");
        assert_eq!(m.limit_usd, 225.0);
        assert_eq!(m.remaining_usd, 38.49);
        assert_eq!(m.limit_source, "manual");
        let idle = pooled_usage_from_units(0, 0, Some(112_500_000), "manual");
        assert_eq!(idle.remaining_percent, 100.0);
        assert_eq!(idle.window_end, 0);
    }

    #[test]
    fn pooled_metric_follows_tier() {
        assert!(pooled_metric_type("gcp-ge-plus-tier", "net_usage").contains("enterprise_plus"));
        assert!(pooled_metric_type("gcp-ge-standard-tier", "limit").contains("enterprise_standard"));
        assert!(pooled_usage_from_series(&json!({}), &json!({}), 0).is_none());
    }

    #[test]
    fn experience_maps_to_model_quota() {
        let exp = json!({
            "name": "gemini-4-carbon-high",
            "model": {
                "modelId": "gemini-4-carbon",
                "displayName": "Gemini 4 Carbon (High)",
                "inputTokenLimit": 1048576,
                "outputTokenLimit": 65536,
                "supportedThinkingLevels": ["LOW", "MEDIUM", "HIGH"],
                "supportedMimeTypes": ["image/png", "text/plain"]
            }
        });
        let q = experience_to_model_quota(&exp).unwrap();
        assert_eq!(q.name, "gemini-4-carbon-high");
        assert_eq!(q.percentage, 100);
        assert_eq!(q.model.as_deref(), Some("gemini-4-carbon"));
        assert_eq!(q.max_output_tokens, Some(65536));
        assert_eq!(q.supports_images, Some(true));
        assert_eq!(q.supports_thinking, Some(true));
    }

    fn sample_pooled_usage() -> PooledUsage {
        PooledUsage {
            used_usd: 83.45,
            limit_usd: 187.5,
            remaining_usd: 104.05,
            remaining_percent: 55.5,
            window_start: 1_796_634_307,
            window_end: 1_796_634_307 + 7 * 24 * 3600,
            limit_source: "monitoring".to_string(),
        }
    }

    #[test]
    fn pooled_usage_cache_expires_and_splits_by_project_and_tier() {
        let mut cache = PooledUsageCache::default();
        let now = Instant::now();
        let usage = sample_pooled_usage();
        let key = usage_cache_key("project-a", "gcp-ge-plus-tier");
        cache.ready.insert(
            key.clone(),
            CachedPooledUsage {
                fetched_at: now,
                usage: usage.clone(),
            },
        );
        assert_eq!(
            cache.lookup(&key, now, POOLED_USAGE_CACHE_TTL),
            Some(usage.clone())
        );
        assert!(cache
            .lookup(
                &key,
                now + POOLED_USAGE_CACHE_TTL - Duration::from_millis(1),
                POOLED_USAGE_CACHE_TTL
            )
            .is_some());
        assert!(cache
            .lookup(&key, now + POOLED_USAGE_CACHE_TTL, POOLED_USAGE_CACHE_TTL)
            .is_none());
        assert!(cache
            .lookup(
                &usage_cache_key("project-a", "gcp-ge-standard-tier"),
                now,
                POOLED_USAGE_CACHE_TTL
            )
            .is_none());
        assert!(cache
            .lookup(
                &usage_cache_key("project-b", "gcp-ge-plus-tier"),
                now,
                POOLED_USAGE_CACHE_TTL
            )
            .is_none());
    }

    #[tokio::test]
    async fn pooled_usage_inflight_is_shared_and_errors_are_not_cached() {
        let cache = Arc::new(Mutex::new(PooledUsageCache::default()));
        let now = Instant::now();
        let key = usage_cache_key("project-a", "gcp-ge-plus-tier");
        let UsageJoin::Leader(leader) =
            begin_pooled_usage(&cache, &key, now, POOLED_USAGE_CACHE_TTL)
        else {
            panic!("first caller should lead");
        };
        let UsageJoin::Follower(rx) = begin_pooled_usage(&cache, &key, now, POOLED_USAGE_CACHE_TTL)
        else {
            panic!("second caller should follow the in-flight request");
        };

        let usage = sample_pooled_usage();
        let wait = tokio::spawn(async move { wait_pooled_usage(rx).await });
        leader.finish(Ok(usage.clone()), now);
        assert_eq!(wait.await.unwrap().unwrap(), usage);

        match begin_pooled_usage(&cache, &key, now, POOLED_USAGE_CACHE_TTL) {
            UsageJoin::Hit(hit) => assert_eq!(hit, usage),
            _ => panic!("fresh result should be cached"),
        }

        let other = usage_cache_key("project-b", "gcp-ge-plus-tier");
        assert!(matches!(
            begin_pooled_usage(&cache, &other, now, POOLED_USAGE_CACHE_TTL),
            UsageJoin::Leader(_)
        ));

        let key_err = usage_cache_key("project-c", "gcp-ge-standard-tier");
        let UsageJoin::Leader(leader) =
            begin_pooled_usage(&cache, &key_err, now, POOLED_USAGE_CACHE_TTL)
        else {
            panic!("error path should start a request");
        };
        let UsageJoin::Follower(rx) =
            begin_pooled_usage(&cache, &key_err, now, POOLED_USAGE_CACHE_TTL)
        else {
            panic!("error path should share the in-flight request");
        };
        leader.finish(Err("monitoring returned 403".to_string()), now);
        assert_eq!(
            wait_pooled_usage(rx).await.unwrap_err(),
            "monitoring returned 403"
        );
        assert!(matches!(
            begin_pooled_usage(
                &cache,
                &key_err,
                now + Duration::from_secs(1),
                POOLED_USAGE_CACHE_TTL
            ),
            UsageJoin::Leader(_)
        ));
    }

    #[tokio::test]
    async fn pooled_usage_leader_cancel_wakes_follower_without_caching() {
        let cache = Arc::new(Mutex::new(PooledUsageCache::default()));
        let now = Instant::now();
        let key = usage_cache_key("project-a", "gcp-ge-plus-tier");
        let UsageJoin::Leader(leader) =
            begin_pooled_usage(&cache, &key, now, POOLED_USAGE_CACHE_TTL)
        else {
            panic!("first caller should lead");
        };
        let UsageJoin::Follower(rx) = begin_pooled_usage(&cache, &key, now, POOLED_USAGE_CACHE_TTL)
        else {
            panic!("second caller should follow");
        };
        drop(leader);
        assert_eq!(
            wait_pooled_usage(rx).await.unwrap_err(),
            "企业周用量读取中断"
        );
        assert!(matches!(
            begin_pooled_usage(&cache, &key, now, POOLED_USAGE_CACHE_TTL),
            UsageJoin::Leader(_)
        ));
    }
}

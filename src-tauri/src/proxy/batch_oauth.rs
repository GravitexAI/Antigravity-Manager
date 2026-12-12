//! [GravitexAI] 批量授权上号：一次生成多条授权链接（每条有自己的 state），
//! 上号员在各个账号的浏览器里分别授权后，把所有回调地址一次性贴回来批量入库。
//!
//! 官方的单个授权流程全局只能有一个进行中的 state（再生成一条旧的就作废），
//! 批量上号时只能一个一个来；这里另存一张 state 表，互不影响，不改官方流程。

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use dashmap::DashMap;
use futures::StreamExt;
use serde::Deserialize;
use std::time::{Duration, Instant};

use crate::proxy::server::AppState;

/// 链接有效期：Google 的授权码本身几分钟就过期，这里给足上号员挨个登录的时间
const LINK_TTL: Duration = Duration::from_secs(2 * 3600);
const MAX_PENDING: usize = 500;
const MAX_PER_REQUEST: usize = 50;
const STATE_PREFIX: &str = "agmb_";

struct PendingLink {
    redirect_uri: String,
    client_key: String,
    created: Instant,
}

static PENDING: once_cell::sync::Lazy<DashMap<String, PendingLink>> =
    once_cell::sync::Lazy::new(DashMap::new);

fn prune() {
    PENDING.retain(|_, v| v.created.elapsed() < LINK_TTL);
}

fn bad_request(msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg }))).into_response()
}

#[derive(Deserialize)]
pub struct LinksRequest {
    #[serde(default)]
    count: usize,
}

/// POST /api/batch-oauth/links {count} → [{state, url}]
pub async fn admin_create_links(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LinksRequest>,
) -> Response {
    let count = req.count.clamp(1, MAX_PER_REQUEST);
    prune();
    if PENDING.len() + count > MAX_PENDING {
        return bad_request("未使用的授权链接太多，请先用掉或等 2 小时后过期");
    }
    let port = state.security.read().await.port;
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get("host"))
        .and_then(|h| h.to_str().ok());
    let proto = headers.get("x-forwarded-proto").and_then(|h| h.to_str().ok());
    let redirect_uri = crate::proxy::server::get_oauth_redirect_uri(port, host, proto, None);

    let mut links = Vec::with_capacity(count);
    for _ in 0..count {
        let st = format!("{}{}", STATE_PREFIX, uuid::Uuid::new_v4().simple());
        match crate::modules::oauth::get_auth_url_with_client(&redirect_uri, &st, None) {
            Ok((url, client_key)) => {
                PENDING.insert(
                    st.clone(),
                    PendingLink {
                        redirect_uri: redirect_uri.clone(),
                        client_key,
                        created: Instant::now(),
                    },
                );
                links.push(serde_json::json!({ "state": st, "url": url }));
            }
            Err(e) => return bad_request(&e),
        }
    }
    Json(serde_json::json!({ "links": links, "expires_in_minutes": LINK_TTL.as_secs() / 60 }))
        .into_response()
}

#[derive(Deserialize)]
pub struct CompleteRequest {
    /// 回调地址（或授权码），一行一个也行，数组也行
    #[serde(default)]
    inputs: Vec<String>,
    /// 统一设置的企业项目 ID；不填则按已登记项目自动匹配
    #[serde(default)]
    project_id: Option<String>,
}

/// 单条结果
fn item(index: usize, ok: bool, email: Option<&str>, error: Option<String>) -> serde_json::Value {
    serde_json::json!({ "index": index, "ok": ok, "email": email, "error": error })
}

/// POST /api/batch-oauth/complete {inputs, project_id?}
pub async fn admin_complete(State(state): State<AppState>, Json(req): Json<CompleteRequest>) -> Response {
    // 支持整段文本粘贴：按行拆开，去掉空行
    let inputs: Vec<String> = req
        .inputs
        .iter()
        .flat_map(|s| s.lines().map(str::trim).map(str::to_string).collect::<Vec<_>>())
        .filter(|s| !s.is_empty())
        .collect();
    if inputs.is_empty() {
        return bad_request("请粘贴授权后浏览器地址栏的回调地址，一行一个");
    }
    if inputs.len() > MAX_PER_REQUEST * 2 {
        return bad_request("一次最多 100 条");
    }
    prune();

    // 提交前已有的邮箱：结果里标"已存在，已更新凭证"（同一个邮箱只会有一个号，按邮箱原地更新）
    let existing: std::collections::HashSet<String> = crate::modules::account::list_accounts()
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.email.trim().to_lowercase())
        .collect();
    let account_service = state.account_service.clone();
    let results: Vec<(usize, Result<crate::models::Account, String>)> =
        futures::stream::iter(inputs.into_iter().enumerate())
            .map(|(i, raw)| {
                let svc = account_service.clone();
                async move {
                    let res = async {
                        let (code, st) = crate::modules::oauth_server::parse_manual_oauth_input(&raw)?;
                        let st = st.ok_or("这一行里没有 state，请粘贴完整的回调地址（以 http://localhost 开头那整行）")?;
                        let (_, link) = PENDING
                            .remove(&st)
                            .ok_or("这条链接不是本批次生成的、已经用过或已过期，请重新生成链接授权")?;
                        let token = crate::modules::oauth::exchange_code_with_options(
                            &code,
                            &link.redirect_uri,
                            Some(&link.client_key),
                            None,
                        )
                        .await
                        .map_err(|e| format!("授权码换取凭证失败（授权码几分钟内有效、只能用一次）：{}", e))?;
                        svc.process_oauth_token(token).await
                    }
                    .await;
                    (i, res)
                }
            })
            .buffer_unordered(4)
            .collect()
            .await;

    let mut sorted = results;
    sorted.sort_by_key(|(i, _)| *i);

    if let Err(e) = state.token_manager.load_accounts().await {
        tracing::error!("[BatchOAuth] reload accounts failed: {}", e);
    }

    // 设置企业项目：填了就统一用它，没填就按已登记项目自动匹配
    let project = req
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string);
    let wanted: Vec<(String, Option<String>)> = sorted
        .iter()
        .filter_map(|(_, r)| r.as_ref().ok())
        .map(|a| (a.token.refresh_token.trim().to_string(), project.clone()))
        .collect();
    let project_result = if wanted.is_empty() {
        serde_json::Value::Null
    } else {
        crate::proxy::server::apply_imported_projects(&state, &wanted).await
    };

    let ok = sorted.iter().filter(|(_, r)| r.is_ok()).count();
    let items: Vec<serde_json::Value> = sorted
        .iter()
        .map(|(i, r)| match r {
            Ok(a) => {
                let mut v = item(*i + 1, true, Some(&a.email), None);
                if existing.contains(&a.email.trim().to_lowercase()) {
                    v["note"] = serde_json::json!("这个号之前上过，已更新凭证（不会重复添加）");
                }
                v
            }
            Err(e) => item(*i + 1, false, None, Some(e.clone())),
        })
        .collect();
    tracing::info!("[BatchOAuth] completed: {} ok / {} total", ok, items.len());
    Json(serde_json::json!({
        "ok": ok,
        "failed": items.len() - ok,
        "items": items,
        "project": project_result,
    }))
    .into_response()
}

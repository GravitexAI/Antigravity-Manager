//! [GravitexAI] 按用户 Token 开启的 ZDR（零数据留存）
//!
//! 开了 ZDR 的 Token：
//! - 流量日志只记元数据（时间、模型、状态、耗时、用量、账号、IP、日志 ID 以及模型版本 / 响应 ID 等标识），
//!   不落请求体、转出报文、响应正文和思考内容
//! - 思考缓存只留在内存，不写 `thinking_store.db`（进程重启即清空）
//!
//! 名单单独存 `zdr_tokens.json`，不改官方 `user_tokens` 表，合并官方时不冲突。

use axum::{extract::Path, http::StatusCode, Json};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};

use crate::proxy::middleware::auth::UserTokenIdentity;
use crate::proxy::monitor::ProxyRequestLog;

const ZDR_FILE: &str = "zdr_tokens.json";

/// ZDR 时 response_meta 里只留标识类字段；groundingMetadata、safetyRatings 等可能带内容的不留
const ZDR_META_KEYS: &[&str] = &[
    "modelVersion",
    "responseId",
    "createTime",
    "finishReason",
    "trafficType",
    "id",
    "model",
    "created",
    "system_fingerprint",
    "service_tier",
    "status",
    "finish_reason",
    "stop_reason",
    // 上游原始用量（Gemini usageMetadata / OpenAI、Claude usage），只有数字
    "raw_usage",
];

/// token_id → 思考缓存里的租户前缀（与 thinking_store::tenant_component 一致：sha256 前 16 位）
static ZDR_TOKENS: LazyLock<RwLock<HashMap<String, String>>> = LazyLock::new(|| {
    RwLock::new(
        load_ids()
            .into_iter()
            .map(|id| {
                let tenant = tenant_hash(&id);
                (id, tenant)
            })
            .collect(),
    )
});

fn zdr_path() -> Option<PathBuf> {
    crate::modules::account::get_data_dir()
        .ok()
        .map(|dir| dir.join(ZDR_FILE))
}

fn load_ids() -> Vec<String> {
    zdr_path()
        .and_then(|path| crate::modules::storage::read_to_string(path).ok())
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|id| !id.trim().is_empty())
        .collect()
}

fn persist_ids(ids: &[String]) -> Result<(), String> {
    let path = zdr_path().ok_or("data dir unavailable")?;
    let raw = serde_json::to_string_pretty(ids).map_err(|e| e.to_string())?;
    crate::modules::storage::write(path, raw).map_err(|e| format!("failed to write {}: {}", ZDR_FILE, e))
}

fn tenant_hash(token_id: &str) -> String {
    let hash = format!("{:x}", Sha256::digest(token_id.as_bytes()));
    hash[..16].to_string()
}

pub fn is_zdr_token(token_id: &str) -> bool {
    ZDR_TOKENS
        .read()
        .map(|map| map.contains_key(token_id))
        .unwrap_or(false)
}

/// 思考缓存会话键形如 `{tenant}:{session}`，租户属于 ZDR Token 时不落盘
pub fn is_zdr_session_key(session_key: &str) -> bool {
    let Some(tenant) = session_key.split(':').next() else {
        return false;
    };
    ZDR_TOKENS
        .read()
        .map(|map| map.values().any(|t| t == tenant))
        .unwrap_or(false)
}

/// 响应体只留元数据：标识字段（ZDR_META_KEYS）、用量、耗时
fn metadata_only_response(body: Option<&str>, zdr: bool) -> Option<String> {
    let parsed = body.and_then(|body| serde_json::from_str::<Value>(body).ok());
    let mut kept = Map::new();
    if zdr {
        kept.insert("_zdr".to_string(), Value::Bool(true));
    }
    if let Some(body) = parsed {
        if let Some(meta) = body.get("response_meta").and_then(|m| m.as_object()) {
            let ids: Map<String, Value> = meta
                .iter()
                .filter(|(k, _)| ZDR_META_KEYS.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            if !ids.is_empty() {
                kept.insert("response_meta".to_string(), Value::Object(ids));
            }
        }
        for key in ["usage", "_timing"] {
            if let Some(v) = body.get(key) {
                kept.insert(key.to_string(), v.clone());
            }
        }
    }
    if kept.is_empty() {
        return None;
    }
    serde_json::to_string_pretty(&Value::Object(kept)).ok()
}

/// 去掉日志里的内容，只留元数据
pub fn scrub_log(log: &mut ProxyRequestLog) {
    log.request_body = None;
    log.upstream_request_body = None;
    log.response_body = metadata_only_response(log.response_body.as_deref(), true);
}

/// 流量日志"极简"存储模式（默认）：不存请求和转出报文；成功的响应只留标识和用量，报错保留原报错，
/// 和 gravitex 的消费日志一样只为对账和排错服务，日志库没有压力
pub fn apply_minimal_storage(log: &mut ProxyRequestLog) {
    log.request_body = None;
    log.upstream_request_body = None;
    if log.status < 400 {
        log.response_body = metadata_only_response(log.response_body.as_deref(), false);
    }
}

/// 流量日志入库前调用：请求来自 ZDR Token 时去掉内容
pub fn apply_to_log(identity: &Option<UserTokenIdentity>, log: &mut ProxyRequestLog) {
    if identity
        .as_ref()
        .is_some_and(|identity| is_zdr_token(&identity.token_id))
    {
        scrub_log(log);
    }
}

/// 开启 ZDR 时清掉这个 Token 已经落盘的内容（日志正文、思考缓存）
fn purge_history(token_id: &str) -> Result<(usize, usize), String> {
    let username = crate::modules::user_token_db::get_token_by_id(token_id)?
        .map(|token| token.username)
        .ok_or("token not found")?;

    let logs = rusqlite::Connection::open(crate::modules::proxy_db::get_proxy_db_path()?)
        .map_err(|e| e.to_string())?;
    let _ = logs.busy_timeout(std::time::Duration::from_secs(5));
    let scrubbed = logs
        .execute(
            "UPDATE request_logs SET request_body = NULL, upstream_request_body = NULL, response_body = NULL
             WHERE username = ?1",
            [&username],
        )
        .map_err(|e| e.to_string())?;

    let thinking = rusqlite::Connection::open(crate::modules::proxy_db::get_thinking_db_path()?)
        .map_err(|e| e.to_string())?;
    let _ = thinking.busy_timeout(std::time::Duration::from_secs(5));
    let removed = thinking
        .execute(
            "DELETE FROM thinking_records WHERE session_key LIKE ?1",
            [format!("{}:%", tenant_hash(token_id))],
        )
        .unwrap_or(0);
    Ok((scrubbed, removed))
}

pub fn set_zdr(token_id: &str, enabled: bool) -> Result<Value, String> {
    // 先确认 Token 存在，避免把不存在的 ID 写进名单
    if enabled && crate::modules::user_token_db::get_token_by_id(token_id)?.is_none() {
        return Err("token not found".to_string());
    }
    let mut ids: Vec<String> = {
        let map = ZDR_TOKENS.read().map_err(|e| e.to_string())?;
        map.keys().cloned().collect()
    };
    ids.retain(|id| id != token_id);
    if enabled {
        ids.push(token_id.to_string());
    }
    ids.sort();
    persist_ids(&ids)?;
    {
        let mut map = ZDR_TOKENS.write().map_err(|e| e.to_string())?;
        if enabled {
            map.insert(token_id.to_string(), tenant_hash(token_id));
        } else {
            map.remove(token_id);
        }
    }
    if !enabled {
        return Ok(json!({ "enabled": false }));
    }
    let (scrubbed_logs, removed_thinking) = purge_history(token_id)?;
    tracing::info!(
        "[ZDR] Enabled for token {}: scrubbed {} log bodies, removed {} thinking records",
        token_id,
        scrubbed_logs,
        removed_thinking
    );
    Ok(json!({
        "enabled": true,
        "scrubbed_logs": scrubbed_logs,
        "removed_thinking": removed_thinking,
    }))
}

pub async fn admin_list_zdr_tokens() -> Json<Value> {
    let mut ids: Vec<String> = ZDR_TOKENS
        .read()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    ids.sort();
    Json(json!(ids))
}

pub async fn admin_set_zdr_token(
    Path(token_id): Path<String>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let enabled = payload
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let result = tokio::task::spawn_blocking(move || set_zdr(&token_id, enabled))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    result
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_log() -> ProxyRequestLog {
        let mut log: ProxyRequestLog = serde_json::from_value(json!({
            "id": "log-1", "timestamp": 1, "method": "POST", "url": "/v1beta/models/x:generateContent",
            "status": 200, "duration": 10
        }))
        .unwrap();
        log.request_body = Some("{\"contents\":\"secret\"}".to_string());
        log.upstream_request_body = Some("{\"contents\":\"secret\"}".to_string());
        log.response_body = Some(
            json!({
                "content": "secret answer",
                "thinking": "secret thought",
                "thinking_signature": "SIG",
                "response_meta": {"modelVersion": "m", "responseId": "r", "groundingMetadata": {"q": "secret"}},
                "usage": {"input_tokens": 1}
            })
            .to_string(),
        );
        log
    }

    #[test]
    fn scrub_keeps_only_ids_and_usage() {
        let mut log = sample_log();
        scrub_log(&mut log);
        assert!(log.request_body.is_none());
        assert!(log.upstream_request_body.is_none());
        let body = log.response_body.unwrap();
        assert!(!body.contains("secret"));
        assert!(!body.contains("SIG"));
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["_zdr"], true);
        assert_eq!(v["response_meta"]["responseId"], "r");
        assert_eq!(v["usage"]["input_tokens"], 1);
    }

    #[test]
    fn minimal_storage_keeps_errors_and_usage_only() {
        let mut ok = sample_log();
        apply_minimal_storage(&mut ok);
        assert!(ok.request_body.is_none() && ok.upstream_request_body.is_none());
        let body = ok.response_body.unwrap();
        assert!(!body.contains("secret") && !body.contains("_zdr"));
        assert!(body.contains("responseId"));

        let mut failed = sample_log();
        failed.status = 429;
        failed.response_body = Some("{\"error\":{\"code\":429,\"message\":\"quota\"}}".to_string());
        apply_minimal_storage(&mut failed);
        assert!(failed.request_body.is_none());
        assert!(failed.response_body.unwrap().contains("quota"));
    }

    #[test]
    fn tenant_hash_matches_thinking_store_prefix() {
        // thinking_store::tenant_component 对 token_id 取 sha256 前 16 位
        assert_eq!(tenant_hash("abc"), "ba7816bf8f01cfea");
    }
}

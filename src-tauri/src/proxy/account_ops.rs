//! [GravitexAI] 账号运维，参照 new-api 渠道管理：
//! - 测活记录：每个号最近一次测试的时间、模型、耗时、结果，列表直接显示
//! - 一键测试全部 / 指定账号
//! - 定时自动测活：连续失败达到阈值自动停用并写原因；之后测通自动启用
//! - 账号级限流：给单个号设并发 / RPM 上限，覆盖全局设置
//!
//! 数据放 `account_health.json`、`account_limits.json`，不改官方账号结构。

use axum::{extract::Path, http::StatusCode, Json};
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, OnceLock, RwLock};
use std::time::Duration;

use crate::proxy::config::TextSchedulerConfig;

/// 自动测活停用的原因前缀；只有这个前缀的号会被自动测活恢复
pub const HEALTH_REASON_PREFIX: &str = "自动测活失败";
/// 额度池用完由 business.rs 管，测活不接管
const POOL_REASON_PREFIX: &str = "企业周额度用完";

fn data_file(name: &str) -> Option<PathBuf> {
    crate::modules::account::get_data_dir().ok().map(|d| d.join(name))
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    data_file(name)
        .and_then(|p| crate::modules::storage::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn write_json<T: Serialize>(name: &str, value: &T) {
    let Some(path) = data_file(name) else {
        return;
    };
    match serde_json::to_string_pretty(value) {
        Ok(raw) => {
            if let Err(e) = crate::modules::storage::write(path, raw) {
                tracing::warn!("[AccountOps] Failed to write {}: {}", name, e);
            }
        }
        Err(e) => tracing::warn!("[AccountOps] Failed to serialize {}: {}", name, e),
    }
}

// ===================== 账号级限流 =====================

const LIMITS_FILE: &str = "account_limits.json";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct AccountLimit {
    /// 在途并发上限，0 = 跟随全局
    #[serde(default)]
    pub concurrency: usize,
    /// 60 秒滑动窗口请求数上限，0 = 跟随全局
    #[serde(default)]
    pub rpm: usize,
    /// 权重：同优先级内被选中的相对概率，0 = 默认 1（和 new-api 渠道权重一个意思）
    #[serde(default)]
    pub weight: u32,
}

static LIMITS: LazyLock<RwLock<HashMap<String, AccountLimit>>> =
    LazyLock::new(|| RwLock::new(read_json(LIMITS_FILE)));

/// 有任何账号设了单独限流（并发或 RPM）时，文本调度器即使全局没开也要工作；只设权重不算
pub fn has_any_limits() -> bool {
    LIMITS
        .read()
        .map(|m| m.values().any(|l| l.concurrency > 0 || l.rpm > 0))
        .unwrap_or(false)
}

/// 账号权重，没设为 1
pub fn weight_of(account_id: &str) -> u32 {
    LIMITS
        .read()
        .ok()
        .and_then(|m| m.get(account_id).map(|l| l.weight))
        .filter(|w| *w > 0)
        .unwrap_or(1)
}

/// 按权重抽一个下标，`exclude` 不参与（用于 P2C 抽第二个）。全部被排除时返回 None
pub fn weighted_index<R: rand::Rng>(weights: &[u32], rng: &mut R, exclude: Option<usize>) -> Option<usize> {
    let total: u64 = weights
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != exclude)
        .map(|(_, w)| *w as u64)
        .sum();
    if total == 0 {
        return None;
    }
    let mut roll = rng.gen_range(0..total);
    for (i, w) in weights.iter().enumerate() {
        if Some(i) == exclude {
            continue;
        }
        if roll < *w as u64 {
            return Some(i);
        }
        roll -= *w as u64;
    }
    None
}

/// 用账号自己的限流覆盖全局配置（只覆盖非 0 的项）
pub fn apply_limit(mut cfg: TextSchedulerConfig, account_id: &str) -> TextSchedulerConfig {
    if let Some(limit) = LIMITS.read().ok().and_then(|m| m.get(account_id).copied()) {
        if limit.concurrency > 0 {
            cfg.per_account_concurrency = limit.concurrency;
        }
        if limit.rpm > 0 {
            cfg.per_account_rpm = limit.rpm;
        }
    }
    cfg
}

/// `GET /api/account-limits`
pub async fn admin_list_limits() -> Json<Value> {
    let map = LIMITS.read().map(|m| m.clone()).unwrap_or_default();
    Json(json!(map))
}

/// `POST /api/accounts/:id/limits`，body `{"concurrency": 2, "rpm": 30}`，都填 0 表示跟随全局
pub async fn admin_set_limit(
    Path(account_id): Path<String>,
    Json(limit): Json<AccountLimit>,
) -> Json<Value> {
    let snapshot = {
        let mut map = LIMITS.write().unwrap_or_else(|e| e.into_inner());
        if limit == AccountLimit::default() {
            map.remove(&account_id);
        } else {
            map.insert(account_id.clone(), limit);
        }
        map.clone()
    };
    write_json(LIMITS_FILE, &snapshot);
    Json(json!({ "account_id": account_id, "limit": snapshot.get(&account_id) }))
}

// ===================== 测活 =====================

const HEALTH_FILE: &str = "account_health.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HealthRecord {
    pub tested_at: i64,
    pub success: bool,
    pub model: String,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub message: String,
    /// 连续失败次数（额度用完 / 限流不计）
    #[serde(default)]
    pub consecutive_failures: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthConfig {
    /// 定时自动测活
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_interval")]
    pub interval_minutes: u64,
    /// 连续失败多少次自动停用
    #[serde(default = "default_threshold")]
    pub fail_threshold: u32,
    /// 测活用的模型（号上没有这个模型时自动换成它有的 flash 模型）
    #[serde(default = "default_model")]
    pub model: String,
    /// 同时测几个号
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    /// 上次定时测活时间
    #[serde(default)]
    pub last_run_at: i64,
}

fn default_true() -> bool {
    true
}
fn default_interval() -> u64 {
    30
}
fn default_threshold() -> u32 {
    3
}
fn default_model() -> String {
    "gemini-3.5-flash-lite".to_string()
}
fn default_concurrency() -> usize {
    4
}

impl Default for HealthConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_minutes: default_interval(),
            fail_threshold: default_threshold(),
            model: default_model(),
            concurrency: default_concurrency(),
            last_run_at: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HealthState {
    #[serde(default)]
    config: HealthConfig,
    #[serde(default)]
    records: HashMap<String, HealthRecord>,
}

static HEALTH: LazyLock<RwLock<HealthState>> = LazyLock::new(|| RwLock::new(read_json(HEALTH_FILE)));
static RUNTIME: OnceLock<(Arc<crate::proxy::TokenManager>, u16)> = OnceLock::new();
/// 同一时间只跑一轮批量测活
static RUN_LOCK: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

fn persist_health() {
    let snapshot = HEALTH.read().map(|s| s.clone()).unwrap_or_default();
    write_json(HEALTH_FILE, &snapshot);
}

fn health_config() -> HealthConfig {
    HEALTH.read().map(|s| s.config.clone()).unwrap_or_default()
}

/// 服务启动时调用：记下 TokenManager 和端口，启动定时测活
pub fn install(token_manager: Arc<crate::proxy::TokenManager>, port: u16) {
    if RUNTIME.set((token_manager, port)).is_err() {
        return;
    }
    tokio::spawn(async {
        // 启动后先等一会儿，避开账号加载和预热
        tokio::time::sleep(Duration::from_secs(120)).await;
        loop {
            let cfg = health_config();
            let now = chrono::Utc::now().timestamp();
            if cfg.enabled && now - cfg.last_run_at >= (cfg.interval_minutes.max(5) * 60) as i64 {
                if let Ok(mut s) = HEALTH.write() {
                    s.config.last_run_at = now;
                }
                let tested = run_tests(None, None).await.len();
                tracing::info!("[AccountOps] Scheduled health check finished, {} accounts tested", tested);
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

/// 选测活模型：配置的模型 → 它的某个档位 → 号上任意 flash → 号上第一个模型
fn pick_test_model(account: &crate::models::Account, wanted: &str) -> Option<String> {
    let models: Vec<String> = account
        .quota
        .as_ref()
        .map(|q| q.models.iter().map(|m| m.name.clone()).collect())
        .unwrap_or_default();
    if models.is_empty() {
        return Some(wanted.to_string());
    }
    if models.iter().any(|m| m == wanted) {
        return Some(wanted.to_string());
    }
    let prefix = format!("{}-", wanted);
    models
        .iter()
        .find(|m| m.starts_with(&prefix))
        .or_else(|| models.iter().find(|m| m.contains("flash") && !m.contains("image")))
        .or_else(|| models.first())
        .cloned()
}

async fn test_account(account: &crate::models::Account, wanted_model: &str, port: u16) -> HealthRecord {
    let now = chrono::Utc::now().timestamp();
    let Some(model) = pick_test_model(account, wanted_model) else {
        return HealthRecord {
            tested_at: now,
            message: "没有可测试的模型".to_string(),
            ..Default::default()
        };
    };
    let fail = |message: String| HealthRecord {
        tested_at: now,
        model: model.clone(),
        message,
        ..Default::default()
    };
    let (token, project_id) = match crate::modules::quota::get_valid_token_for_warmup(account).await {
        Ok(v) => v,
        Err(e) => return fail(format!("凭证不可用：{}", e)),
    };
    let client = match rquest::Client::builder()
        .timeout(Duration::from_secs(90))
        .no_proxy()
        .build()
    {
        Ok(c) => c,
        Err(e) => return fail(e.to_string()),
    };
    let body = json!({
        "email": account.email,
        "model": model,
        "access_token": token,
        "project_id": project_id,
        "account_id": account.id,
        "probe_intent": true
    });
    let resp = match client
        .post(format!("http://127.0.0.1:{}/internal/warmup", port))
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return fail(format!("测活请求失败：{}", e)),
    };
    match resp.json::<crate::proxy::handlers::warmup::WarmupResponse>().await {
        Ok(r) => HealthRecord {
            tested_at: now,
            success: r.success,
            model,
            duration_ms: r.duration_ms,
            status: r.status,
            message: r.message.chars().take(300).collect(),
            consecutive_failures: 0,
        },
        Err(e) => fail(format!("测活结果解析失败：{}", e)),
    }
}

/// 额度用完、限流这类不是号坏了，不计入连续失败
fn is_capacity_failure(record: &HealthRecord) -> bool {
    record.status == Some(429)
        || record.message.contains("Quota pool exhausted")
        || record.message.contains("RESOURCE_EXHAUSTED")
}

/// 测一批号并按结果自动停用 / 启用。`ids` 为 None 时测全部可测的号
pub async fn run_tests(ids: Option<Vec<String>>, model: Option<String>) -> HashMap<String, HealthRecord> {
    let Some((tm, port)) = RUNTIME.get().cloned() else {
        return HashMap::new();
    };
    let _guard = RUN_LOCK.lock().await;
    let cfg = health_config();
    let wanted_model = model.unwrap_or_else(|| cfg.model.clone());
    let accounts = crate::modules::account::list_accounts().unwrap_or_default();
    let targets: Vec<crate::models::Account> = match &ids {
        Some(ids) => accounts.into_iter().filter(|a| ids.contains(&a.id)).collect(),
        None => accounts
            .into_iter()
            .filter(|a| {
                if a.banned || a.disabled {
                    return false;
                }
                if !a.proxy_disabled {
                    return true;
                }
                // 停用的号只测自动测活停用的（为了恢复）；手动停用、额度用完、403 等不碰
                a.proxy_disabled_reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with(HEALTH_REASON_PREFIX))
            })
            .collect(),
    };

    let results: Vec<(crate::models::Account, HealthRecord)> = stream::iter(targets)
        .map(|account| {
            let wanted = wanted_model.clone();
            async move {
                let record = test_account(&account, &wanted, port).await;
                (account, record)
            }
        })
        .buffer_unordered(cfg.concurrency.clamp(1, 16))
        .collect()
        .await;

    let mut out = HashMap::new();
    for (account, mut record) in results {
        let previous = HEALTH
            .read()
            .ok()
            .and_then(|s| s.records.get(&account.id).cloned())
            .map(|r| r.consecutive_failures)
            .unwrap_or(0);
        record.consecutive_failures = if record.success {
            0
        } else if is_capacity_failure(&record) {
            previous
        } else {
            previous + 1
        };

        if cfg.enabled {
            apply_health_action(&tm, &account, &record, cfg.fail_threshold).await;
        }
        if let Ok(mut s) = HEALTH.write() {
            s.records.insert(account.id.clone(), record.clone());
        }
        out.insert(account.id, record);
    }
    persist_health();
    out
}

async fn apply_health_action(
    tm: &Arc<crate::proxy::TokenManager>,
    account: &crate::models::Account,
    record: &HealthRecord,
    threshold: u32,
) {
    let reason = account.proxy_disabled_reason.as_deref().unwrap_or("");
    let ours = account.proxy_disabled && reason.starts_with(HEALTH_REASON_PREFIX);
    if record.success && ours {
        if crate::modules::account::toggle_proxy_status_with_intent(&account.id, true, None, false).is_ok() {
            tm.prepare_manual_enable(&account.id);
            let _ = tm.reload_account(&account.id).await;
            tracing::info!("[AccountOps] Health check passed, re-enabled {}", account.email);
        }
        return;
    }
    if record.success
        || account.proxy_disabled
        || reason.starts_with(POOL_REASON_PREFIX)
        || is_capacity_failure(record)
        || record.consecutive_failures < threshold.max(1)
    {
        return;
    }
    let message: String = record.message.chars().take(80).collect();
    let reason = format!(
        "{}（连续 {} 次）：{}",
        HEALTH_REASON_PREFIX, record.consecutive_failures, message
    );
    if crate::modules::account::toggle_proxy_status_with_intent(&account.id, false, Some(&reason), false).is_ok() {
        let _ = tm.reload_account(&account.id).await;
        tracing::warn!("[AccountOps] Health check failed, disabled {}: {}", account.email, reason);
    }
}

/// `GET /api/account-health`
pub async fn admin_get_health() -> Json<Value> {
    let s = HEALTH.read().map(|s| s.clone()).unwrap_or_default();
    Json(json!({ "config": s.config, "records": s.records }))
}

#[derive(Debug, Deserialize)]
pub struct TestRequest {
    #[serde(default, alias = "accountIds")]
    pub account_ids: Option<Vec<String>>,
    #[serde(default)]
    pub model: Option<String>,
}

/// `POST /api/account-health/test`，body `{"account_ids": [...]?, "model": "..."?}`，不传 ids 测全部可测的号
pub async fn admin_run_tests(Json(req): Json<TestRequest>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if RUNTIME.get().is_none() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "测活服务还没启动" })),
        ));
    }
    let records = run_tests(req.account_ids.filter(|ids| !ids.is_empty()), req.model.filter(|m| !m.trim().is_empty())).await;
    Ok(Json(json!({ "records": records })))
}

/// `POST /api/account-health/config`，只改传了的字段
pub async fn admin_set_config(Json(patch): Json<Value>) -> Json<Value> {
    let cfg = {
        let mut s = HEALTH.write().unwrap_or_else(|e| e.into_inner());
        let c = &mut s.config;
        if let Some(v) = patch.get("enabled").and_then(|v| v.as_bool()) {
            c.enabled = v;
        }
        if let Some(v) = patch.get("interval_minutes").and_then(|v| v.as_u64()) {
            c.interval_minutes = v.max(5);
        }
        if let Some(v) = patch.get("fail_threshold").and_then(|v| v.as_u64()) {
            c.fail_threshold = (v as u32).max(1);
        }
        if let Some(v) = patch.get("model").and_then(|v| v.as_str()).filter(|v| !v.trim().is_empty()) {
            c.model = v.trim().to_string();
        }
        if let Some(v) = patch.get("concurrency").and_then(|v| v.as_u64()) {
            c.concurrency = (v as usize).clamp(1, 16);
        }
        c.clone()
    };
    persist_health();
    Json(json!(cfg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_limit_overrides_only_non_zero_fields() {
        {
            let mut map = LIMITS.write().unwrap();
            map.insert("acc-limit".to_string(), AccountLimit { concurrency: 2, rpm: 0, weight: 0 });
        }
        let global = TextSchedulerConfig {
            per_account_concurrency: 0,
            per_account_rpm: 60,
            per_account_model_rpm: 0,
            saturation_wait_seconds: 0,
        };
        let cfg = apply_limit(global, "acc-limit");
        assert_eq!(cfg.per_account_concurrency, 2);
        assert_eq!(cfg.per_account_rpm, 60);
        assert!(has_any_limits());
        assert_eq!(apply_limit(global, "other").per_account_concurrency, 0);
        LIMITS.write().unwrap().remove("acc-limit");
    }

    #[test]
    fn weighted_index_follows_weights_and_excludes() {
        let mut rng = rand::thread_rng();
        let weights = [1u32, 3];
        let mut hits = [0u32; 2];
        for _ in 0..4000 {
            hits[weighted_index(&weights, &mut rng, None).unwrap()] += 1;
        }
        // 权重 1:3，第二个应占约 75%
        assert!(hits[1] > 2700 && hits[1] < 3300, "{:?}", hits);
        assert_eq!(weighted_index(&weights, &mut rng, Some(1)), Some(0));
        assert_eq!(weighted_index(&[5], &mut rng, Some(0)), None);
    }

    #[test]
    fn capacity_failures_are_not_health_failures() {
        let quota = HealthRecord { status: Some(429), ..Default::default() };
        assert!(is_capacity_failure(&quota));
        let broken = HealthRecord { status: Some(403), message: "PERMISSION_DENIED".into(), ..Default::default() };
        assert!(!is_capacity_failure(&broken));
    }
}

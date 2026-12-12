//! [GravitexAI] Redis 连接（配了 `REDIS_CONN_STRING` 时启用，格式与 gravitex Go 一致）。
//!
//! 目前用途：多机之间的"数据变了"即时通知（发布/订阅），让其他机器立刻刷新缓存，
//! 不必等 3 秒一次的轮询。Redis 不可用时自动退回轮询，不影响运行。
//! 键名统一加 `agm:` 前缀，避免和 gravitex 混用。

use once_cell::sync::OnceCell;
use std::sync::Mutex;
use std::time::Duration;

const KEY_PREFIX: &str = "agm:";

static CLIENT: OnceCell<Option<redis::Client>> = OnceCell::new();
/// 发布用的长连接（断了下次自动重连）
static PUB_CONN: Mutex<Option<redis::Connection>> = Mutex::new(None);
/// 本机标识：自己发的通知自己不处理
static NODE_ID: once_cell::sync::Lazy<String> =
    once_cell::sync::Lazy::new(|| uuid::Uuid::new_v4().simple().to_string());

pub fn key(name: &str) -> String {
    format!("{}{}", KEY_PREFIX, name)
}

pub fn node_id() -> &'static str {
    &NODE_ID
}

fn client() -> Option<&'static redis::Client> {
    CLIENT.get().and_then(|c| c.as_ref())
}

pub fn enabled() -> bool {
    client().is_some()
}

/// 启动时调用：连得上就启用，连不上只记警告（Redis 现在是可选的）
pub fn init_from_env() {
    let url = std::env::var("REDIS_CONN_STRING")
        .or_else(|_| std::env::var("AGM_REDIS_URL"))
        .unwrap_or_default();
    if url.trim().is_empty() {
        let _ = CLIENT.set(None);
        return;
    }
    let result = redis::Client::open(url.trim()).map_err(|e| e.to_string()).and_then(|c| {
        let mut conn = c
            .get_connection_with_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        let pong: String = redis::cmd("PING").query(&mut conn).map_err(|e| e.to_string())?;
        Ok((c, conn, pong))
    });
    match result {
        Ok((c, conn, pong)) => {
            eprintln!("[Redis] connected ({})", pong);
            if let Ok(mut g) = PUB_CONN.lock() {
                *g = Some(conn);
            }
            let _ = CLIENT.set(Some(c));
        }
        Err(e) => {
            eprintln!("[Redis] unavailable, falling back to polling: {}", e);
            let _ = CLIENT.set(None);
        }
    }
}

/// 发布一条消息（尽力而为，失败只记日志）
pub fn publish(channel: &str, message: &str) {
    let Some(c) = client() else { return };
    let Ok(mut guard) = PUB_CONN.lock() else { return };
    for _ in 0..2 {
        if guard.is_none() {
            *guard = c.get_connection_with_timeout(Duration::from_secs(3)).ok();
        }
        let Some(conn) = guard.as_mut() else { return };
        match redis::cmd("PUBLISH").arg(key(channel)).arg(message).query::<i64>(conn) {
            Ok(_) => return,
            Err(e) => {
                tracing::warn!("[Redis] publish failed, reconnecting: {}", e);
                *guard = None;
            }
        }
    }
}

/// 后台线程订阅频道，收到别的机器发的消息时调用 `on_message`（断线自动重连）
pub fn subscribe<F: Fn(&str) + Send + 'static>(channel: &str, on_message: F) {
    let Some(c) = client().cloned() else { return };
    let channel = key(channel);
    std::thread::Builder::new()
        .name("agm-redis-sub".into())
        .spawn(move || loop {
            let run = || -> redis::RedisResult<()> {
                let mut conn = c.get_connection_with_timeout(Duration::from_secs(5))?;
                let mut pubsub = conn.as_pubsub();
                pubsub.subscribe(&channel)?;
                loop {
                    let msg = pubsub.get_message()?;
                    let payload: String = msg.get_payload().unwrap_or_default();
                    if payload != *NODE_ID {
                        on_message(&payload);
                    }
                }
            };
            if let Err(e) = run() {
                tracing::warn!("[Redis] subscription dropped, retrying in 5s: {}", e);
            }
            std::thread::sleep(Duration::from_secs(5));
        })
        .ok();
}

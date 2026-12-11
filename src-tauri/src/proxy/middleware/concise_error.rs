//! [GravitexAI] 对外报错精简
//!
//! 官方的报错在协议标准字段之外还带了 `gateway_error` / `upstream_error` / `is_server_error`
//! 和中文诊断文案，经 gravitex 会原样到最终用户手里。这一层放在最外面：
//! - Manager 自己的流量日志（monitor 在里层）仍记录完整诊断，方便排查
//! - 发给客户端的只留各协议的标准字段，message 换成简短英文；普通 4xx 保留上游原文，方便用户改请求

use axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::header,
    middleware::Next,
    response::Response,
};
use serde_json::{json, Value};

/// 只处理小体积 JSON 报错，大报文原样放行
const MAX_ERROR_BODY: usize = 256 * 1024;

pub async fn concise_error_middleware(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    let status = response.status();
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    if status.as_u16() < 400 || !is_json {
        return response;
    }

    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_ERROR_BODY).await else {
        // 读不完说明不是普通报错，体已消费只能给个标准兜底
        parts.headers.remove(header::CONTENT_LENGTH);
        let fallback = json!({"error": {"code": status.as_u16(), "message": generic_message(status.as_u16())}});
        return Response::from_parts(parts, Body::from(fallback.to_string()));
    };
    let Some(concise) = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| simplify(&value, status.as_u16()))
    else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(concise.to_string()))
}

/// 只改写官方带诊断附件的报错；已经是标准格式的原样返回 None
fn simplify(value: &Value, status: u16) -> Option<Value> {
    let error = value.get("error")?.as_object()?;
    let verbose = error.contains_key("gateway_error")
        || error.contains_key("upstream_error")
        || error.contains_key("is_server_error");
    if !verbose {
        return None;
    }
    let message = concise_message(error, status);

    // Claude：{"type":"error","error":{"type","message"}}
    if value.get("type").and_then(|t| t.as_str()) == Some("error") {
        let err_type = error.get("type").cloned().unwrap_or(json!("api_error"));
        return Some(json!({"type": "error", "error": {"type": err_type, "message": message}}));
    }
    // Gemini：{"error":{"code","message","status"}}
    if let Some(gemini_status) = error.get("status").and_then(|s| s.as_str()) {
        return Some(json!({"error": {"code": status, "message": message, "status": gemini_status}}));
    }
    // OpenAI / Responses：{"error":{"message","type","param","code"}}
    Some(json!({
        "error": {
            "message": message,
            "type": error.get("type").cloned().unwrap_or(json!("api_error")),
            "param": Value::Null,
            // 429 的官方 code 是 all_accounts_limited 之类的内部词，统一成 OpenAI 标准值
            "code": if status == 429 { json!("rate_limit_exceeded") } else { error.get("code").cloned().unwrap_or(Value::Null) },
        }
    }))
}

fn concise_message(error: &serde_json::Map<String, Value>, status: u16) -> String {
    // 429、5xx 和网关自身状态（中文诊断 / 网关账号池）一律给通用短句，不暴露内部细节
    let gateway_side = error
        .get("gateway_error")
        .and_then(|g| g.get("source"))
        .and_then(|s| s.as_str())
        == Some("gateway_pool");
    if status == 429 || status >= 500 || gateway_side {
        return generic_message(status).to_string();
    }
    // 普通 4xx：优先官方已经放好的标准 message（上游原文，或 Claude 的 prompt is too long 等归一化文案），
    // 是中文网关诊断时退回上游原文
    let upstream = error
        .get("upstream_error")
        .and_then(|u| u.pointer("/response/error/message"))
        .and_then(|m| m.as_str())
        .filter(|m| !m.trim().is_empty());
    let current = error
        .get("message")
        .and_then(|m| m.as_str())
        .filter(|m| !m.trim().is_empty() && !m.contains('【'));
    current
        .or(upstream)
        .map(str::to_string)
        .unwrap_or_else(|| generic_message(status).to_string())
}

fn generic_message(status: u16) -> &'static str {
    match status {
        400 => "Invalid request.",
        401 => "Invalid API key.",
        403 => "Permission denied.",
        404 => "Model not found.",
        413 => "Request too large.",
        429 => "Rate limit exceeded, please retry later.",
        503 => "Service temporarily unavailable, please retry later.",
        s if s >= 500 => "Upstream service error, please retry later.",
        _ => "Request failed.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verbose_gemini(code: u16, upstream_msg: &str, source: &str) -> Value {
        json!({"error": {
            "code": code, "message": "【上游限流 HTTP 429】 网关诊断: ...", "status": "RESOURCE_EXHAUSTED",
            "is_server_error": false,
            "gateway_error": {"source": source, "readable_summary": "..."},
            "upstream_error": {"status": code, "response": {"error": {"code": code, "message": upstream_msg}}}
        }})
    }

    #[test]
    fn quota_429_becomes_short_standard_gemini_error() {
        let out = simplify(&verbose_gemini(429, "Quota pool exhausted. Contact your administrator to enable overages.", "upstream"), 429).unwrap();
        assert_eq!(out, json!({"error": {"code": 429, "message": "Rate limit exceeded, please retry later.", "status": "RESOURCE_EXHAUSTED"}}));
    }

    #[test]
    fn gateway_pool_cooldown_hides_internal_details() {
        let out = simplify(&verbose_gemini(429, "", "gateway_pool"), 429).unwrap();
        assert!(!out.to_string().contains("账号池"));
        assert_eq!(out["error"]["message"], "Rate limit exceeded, please retry later.");
    }

    #[test]
    fn plain_4xx_keeps_upstream_message_and_protocol_shape() {
        let openai = json!({"error": {"message": "【上游错误 HTTP 400】...", "type": "invalid_request_error", "param": null, "code": "upstream_error",
            "is_server_error": false, "gateway_error": {"source": "upstream"},
            "upstream_error": {"status": 400, "response": {"error": {"message": "Logprobs is not supported for this model."}}}}});
        let out = simplify(&openai, 400).unwrap();
        assert_eq!(out, json!({"error": {"message": "Logprobs is not supported for this model.", "type": "invalid_request_error", "param": null, "code": "upstream_error"}}));

        let claude = json!({"type": "error", "error": {"type": "invalid_request_error", "message": "prompt is too long: 2000000 tokens > 1048576 maximum",
            "is_server_error": false, "gateway_error": {"source": "upstream"}, "upstream_error": {"status": 400, "response": {}}}});
        let out = simplify(&claude, 400).unwrap();
        assert_eq!(out, json!({"type": "error", "error": {"type": "invalid_request_error", "message": "prompt is too long: 2000000 tokens > 1048576 maximum"}}));
    }

    #[test]
    fn standard_errors_pass_through_untouched() {
        assert!(simplify(&json!({"error": {"code": 400, "message": "bad", "status": "INVALID_ARGUMENT"}}), 400).is_none());
    }
}

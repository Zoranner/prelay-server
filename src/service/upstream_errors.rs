use axum::http::HeaderMap;
use serde_json::Value;

use crate::domain::activity::redact_sensitive_text;

const ERROR_MESSAGE_LIMIT: usize = 512;
/// 错误体只用于诊断；超过该大小的上游响应不再解析 JSON，避免不可信输入
/// 造成无界内存/CPU 消耗，最终仍由纯文本摘要兜底。
const ERROR_BODY_PARSE_LIMIT: usize = 64 * 1024;
const REQUEST_ID_HEADERS: &[&str] = &[
    "x-request-id",
    "x-requestid",
    "request-id",
    "x-amzn-requestid",
    "cf-ray",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpstreamObservability {
    pub request_id: Option<String>,
    pub error_message: Option<String>,
}

/// 上游错误体的归一化视图。
///
/// 上游可能返回扁平错误体，也可能把真正的错误 JSON 再序列化进
/// `error.message`。兼容判定和用户展示应共用同一份解析结果，避免
/// 各调用点对错误体形状作出不同假设。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpstreamErrorBody {
    pub code: Option<String>,
    pub param: Option<String>,
    pub message: Option<String>,
}

pub fn upstream_request_id(headers: &HeaderMap) -> Option<String> {
    REQUEST_ID_HEADERS.iter().find_map(|name| {
        headers
            .get(*name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    })
}

pub fn upstream_observability(headers: &HeaderMap, body: Option<&str>) -> UpstreamObservability {
    UpstreamObservability {
        request_id: upstream_request_id(headers),
        error_message: body.and_then(upstream_error_message),
    }
}

pub fn upstream_error_message(body: &str) -> Option<String> {
    let body = body.trim();
    if body.is_empty() {
        return None;
    }

    if let Some(error) = upstream_error_body(body) {
        return error
            .message
            .or_else(|| plain_text_summary(body))
            .map(summarize_error_message);
    }

    plain_text_summary(body).map(summarize_error_message)
}

/// 解析上游错误体，并展开 `error.message` 中再次编码的错误 JSON。
///
/// 展开有固定上限，避免对不可信输入做无界递归。只接受对象形式的
/// 嵌套错误；普通文本消息即使恰好是 JSON 字符串也不会被误展开。
pub fn upstream_error_body(body: &str) -> Option<UpstreamErrorBody> {
    let body = body.trim();
    if body.is_empty() || body.len() > ERROR_BODY_PARSE_LIMIT {
        return None;
    }

    let mut value: Value = serde_json::from_str(body).ok()?;
    let mut parsed = UpstreamErrorBody::default();
    for _ in 0..3 {
        let error = error_object(&value);
        if let Some(code) = string_field(error, "code") {
            parsed.code = Some(code);
        }
        if let Some(param) = string_field(error, "param") {
            parsed.param = Some(param);
        }
        let Some(message) = string_field(error, "message").or_else(|| string_field(error, "error"))
        else {
            break;
        };
        parsed.message = Some(message.clone());
        let Some(nested) = nested_error_value(&message) else {
            break;
        };
        value = nested;
    }

    if parsed.message.is_none() {
        parsed.message =
            string_field(error_object(&value), "message").or_else(|| string_field(&value, "error"));
    }

    (parsed.code.is_some() || parsed.message.is_some()).then_some(parsed)
}

/// 上游失败时的统一文本：状态码加脱敏后的上游原因。
///
/// 响应体与请求记录共用同一份文本，避免记录里有原因、返回给客户端却没有。
pub fn upstream_failure_message(status: impl std::fmt::Display, body: &str) -> String {
    if let Some(error) = upstream_error_body(body) {
        let mut message = format!("upstream request failed: status={status}");
        if let Some(code) = error.code {
            message.push_str(&format!("; code={}", summarize_error_message(code)));
        }
        if let Some(param) = error.param {
            message.push_str(&format!("; param={}", summarize_error_message(param)));
        }
        if let Some(detail) = error.message {
            message.push_str(&format!("; detail={}", summarize_error_message(detail)));
        }
        message
    } else {
        format!("upstream request failed: status={status}")
    }
}

fn error_object(value: &Value) -> &Value {
    value
        .get("error")
        .filter(|error| error.is_object())
        .unwrap_or(value)
}

fn nested_error_value(message: &str) -> Option<Value> {
    let nested = serde_json::from_str::<Value>(message.trim()).ok()?;
    let object = nested.as_object()?;
    let has_error = object.get("error").is_some_and(Value::is_object);
    let has_code = object.get("code").is_some_and(Value::is_string);
    let has_typed_message =
        object.get("type").is_some() && object.get("message").is_some_and(Value::is_string);
    (has_error || has_code || has_typed_message).then_some(nested)
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn plain_text_summary(body: &str) -> Option<String> {
    let summary = body.split_whitespace().collect::<Vec<_>>().join(" ");
    (!summary.is_empty()).then_some(summary)
}

fn limit_summary(message: String) -> String {
    if message.len() <= ERROR_MESSAGE_LIMIT {
        return message;
    }

    let mut end = 0;
    for (index, _) in message.char_indices() {
        if index > ERROR_MESSAGE_LIMIT {
            break;
        }
        end = index;
    }
    format!("{}...", &message[..end])
}

fn summarize_error_message(message: String) -> String {
    limit_summary(redact_sensitive_text(&message))
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue};
    use serde_json::json;

    use super::{
        upstream_error_body, upstream_error_message, upstream_failure_message, upstream_request_id,
        ERROR_BODY_PARSE_LIMIT,
    };

    #[test]
    fn extracts_request_id_from_common_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("cf-ray", HeaderValue::from_static("cf-ray-123"));
        headers.insert("x-request-id", HeaderValue::from_static("req-123"));

        assert_eq!(upstream_request_id(&headers).as_deref(), Some("req-123"));
    }

    #[test]
    fn extracts_nested_error_message_from_json_body() {
        let body = r#"{"error":{"message":"provider overloaded","type":"rate_limit_error"}}"#;

        assert_eq!(
            upstream_error_message(body).as_deref(),
            Some("provider overloaded")
        );
    }

    #[test]
    fn extracts_double_encoded_error_details() {
        let inner = json!({
            "error": {
                "message": "input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.",
                "type": "invalid_request_error",
                "code": "unsupported_input_item",
                "param": "input"
            }
        });
        let body = json!({
            "error": {
                "message": inner.to_string(),
                "type": "invalid_request_error"
            }
        })
        .to_string();

        let error = upstream_error_body(&body).expect("parsed error body");
        assert_eq!(error.code.as_deref(), Some("unsupported_input_item"));
        assert_eq!(error.param.as_deref(), Some("input"));
        assert_eq!(
            error.message.as_deref(),
            Some("input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.")
        );
        assert_eq!(
            upstream_error_message(&body).as_deref(),
            Some("input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.")
        );
    }

    #[test]
    fn extracts_flat_error_details() {
        let body = r#"{"code":"unsupported_input_item","message":"unsupported input item"}"#;
        let error = upstream_error_body(body).expect("parsed error body");

        assert_eq!(error.code.as_deref(), Some("unsupported_input_item"));
        assert_eq!(error.message.as_deref(), Some("unsupported input item"));
    }

    #[test]
    fn keeps_plain_json_message_text() {
        let body = json!({
            "error": {
                "message": json!({ "message": "not an error envelope" }).to_string()
            }
        })
        .to_string();
        let error = upstream_error_body(&body).expect("parsed error body");

        assert_eq!(
            error.message.as_deref(),
            Some(r#"{"message":"not an error envelope"}"#)
        );
    }

    #[test]
    fn prefers_the_nested_error_code() {
        let inner = json!({
            "error": {
                "code": "unsupported_input_item",
                "message": "unsupported input item"
            }
        });
        let body = json!({
            "error": {
                "code": "invalid_request_error",
                "message": inner.to_string()
            }
        })
        .to_string();
        let error = upstream_error_body(&body).expect("parsed error body");

        assert_eq!(error.code.as_deref(), Some("unsupported_input_item"));
        assert_eq!(error.message.as_deref(), Some("unsupported input item"));
    }

    #[test]
    fn truncates_plain_text_error_summary() {
        let body = "x".repeat(600);
        let message = upstream_error_message(&body).expect("error message");

        assert!(message.len() <= 515);
        assert!(message.ends_with("..."));
    }

    #[test]
    fn redacts_credentials_from_error_summary() {
        let body = r#"{"error":{"message":"rejected api_key=sk-live-secret-value"}}"#;
        let message = upstream_error_message(body).expect("error message");

        assert!(!message.contains("sk-live-secret-value"));
        assert!(message.contains("[REDACTED]"));
    }

    #[test]
    fn builds_status_prefixed_failure_message() {
        let body = r#"{"error":{"message":"upstream failed"}}"#;

        assert_eq!(
            upstream_failure_message("403 Forbidden", body),
            "upstream request failed: status=403 Forbidden; detail=upstream failed"
        );
        assert_eq!(
            upstream_failure_message("429 Too Many Requests", ""),
            "upstream request failed: status=429 Too Many Requests"
        );
    }

    #[test]
    fn includes_provider_code_and_param_in_failure_message() {
        let body = r#"{"error":{"message":"unsupported input item","code":"unsupported_input_item","param":"tools"}}"#;

        assert_eq!(
            upstream_failure_message("400 Bad Request", body),
            "upstream request failed: status=400 Bad Request; code=unsupported_input_item; param=tools; detail=unsupported input item"
        );
    }

    #[test]
    fn bounds_and_redacts_code_and_param_fields() {
        let body = json!({
            "error": {
                "code": format!("code_{}", "x".repeat(700)),
                "param": "api_key=sk-live-secret-value",
                "message": "bad request"
            }
        })
        .to_string();
        let message = upstream_failure_message("400 Bad Request", &body);

        assert!(message.len() < 1100);
        assert!(!message.contains("sk-live-secret-value"));
        assert!(message.contains("[REDACTED]"));
    }

    #[test]
    fn refuses_to_parse_oversized_error_bodies() {
        let body = json!({
            "error": {
                "code": "bad_request",
                "message": "x".repeat(ERROR_BODY_PARSE_LIMIT)
            }
        })
        .to_string();

        assert!(upstream_error_body(&body).is_none());
        assert!(upstream_error_message(&body).is_some());
    }
}

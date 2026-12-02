use std::{io, pin::Pin, time::Duration};

use axum::{
    body::Bytes,
    http::{header, StatusCode},
};
use futures::{stream, Stream, StreamExt};
use serde_json::Value;

use crate::{
    codec::bridge::stream::SharedStreamStats,
    codec::providers::responses::{
        encode_native_responses_request_body, encode_native_responses_request_body_with_overrides,
        CustomToolCompat, NativeResponsesOverrides,
    },
    codec::providers::spec::{with_provider_headers, RequestHeaderContext},
    domain::registry::ProviderConfig,
    service::responses_compat::ResponseCompatibilityRegistry,
    AppState,
};

/// 兼容性 400 命中后，缓存该 provider + model 需要翻译的时间。
pub(super) const RESPONSE_COMPAT_TTL: Duration = Duration::from_secs(10 * 60);

/// 构造请求级 custom 工具兼容计划，并维护 endpoint + model 作用域的工具名缓存。
pub(super) fn prepare_custom_tool_compat(
    state: &AppState,
    payload: &Value,
    input_items: &[Value],
    provider_id: &str,
    model_upstream: &str,
    endpoint_id: &str,
    model_requested: &str,
) -> Option<CustomToolCompat> {
    let mut compat = CustomToolCompat::from_payload(payload, input_items);
    let key = format!("{endpoint_id}:{model_requested}");
    if compat.has_custom_output() && compat.names().is_empty() {
        compat.seed_names(state.responses_compat.custom_tool_names(&key));
        if compat.names().is_empty() {
            tracing::warn!(
                provider_id,
                model_upstream,
                "custom tool output has no known custom tool names; response calls cannot be restored"
            );
        }
    }
    if !compat.names().is_empty() {
        state.responses_compat.remember_custom_tools(
            &key,
            compat.names().iter().cloned(),
            RESPONSE_COMPAT_TTL,
        );
    }
    compat.is_active().then_some(compat)
}
pub(super) fn build_native_request_body(
    payload: &Value,
    model_upstream: &str,
    input_items: &[Value],
    compat: Option<&CustomToolCompat>,
    translate: bool,
) -> Vec<u8> {
    if !translate {
        return encode_native_responses_request_body(payload, model_upstream, Some(input_items));
    }
    let compat = compat.expect("translation requires an active custom tool plan");
    let custom = compat.prepare_request(payload, input_items);
    let overrides = NativeResponsesOverrides {
        tools: custom.tools.as_deref(),
        tool_choice: custom.tool_choice.as_ref(),
    };
    encode_native_responses_request_body_with_overrides(
        payload,
        model_upstream,
        Some(custom.input_items.as_ref()),
        Some(&overrides),
    )
}

pub(super) fn build_upstream_request(
    state: &AppState,
    provider: &ProviderConfig,
    client: &reqwest::Client,
    upstream_url: &str,
    session_id: &str,
    body: Vec<u8>,
) -> reqwest::RequestBuilder {
    with_provider_headers(
        client
            .post(upstream_url)
            .bearer_auth(&provider.api_key)
            .header(header::CONTENT_TYPE, "application/json"),
        state
            .provider_catalog
            .provider_request_headers(&provider.provider_type),
        &RequestHeaderContext {
            session_id: Some(session_id),
        },
    )
    .body(body)
}

/// 只把上游明确判定为“不支持该 input item”的 400 当成方言问题。
pub(super) fn is_custom_tool_compat_error(status: StatusCode, body: &str) -> bool {
    if status != StatusCode::BAD_REQUEST {
        return false;
    }
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    value
        .get("error")
        .unwrap_or(&value)
        .get("code")
        .and_then(Value::as_str)
        == Some("unsupported_input_item")
}

/// 上游不保存 Responses 存储时，客户端带来的 `item_reference` 无法解析。
/// 只匹配同时指明 stored responses 的 400，避免把其它 input 校验错误当成引用问题。
pub(super) fn is_item_reference_compat_error(status: StatusCode, body: &str) -> bool {
    if status != StatusCode::BAD_REQUEST {
        return false;
    }
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let error = value.get("error").unwrap_or(&value);
    let input_item_error =
        error.get("code").and_then(Value::as_str) == Some("unsupported_input_item");
    let needs_stored_responses = error
        .get("message")
        .and_then(Value::as_str)
        .is_some_and(|message| message.contains("Item references need stored responses"));
    input_item_error && needs_stored_responses
}

/// 只有在响应内容已经通过解析或 SSE 头校验后，才更新方言缓存。
pub(super) fn record_compatibility_result(
    registry: &ResponseCompatibilityRegistry,
    key: &str,
    detected: bool,
    translated: bool,
    compat_active: bool,
) {
    if detected {
        registry.mark_translation(key, RESPONSE_COMPAT_TTL);
    } else if !translated && compat_active {
        registry.clear(key);
    }
}

struct CompletionState<S> {
    stream: Pin<Box<S>>,
    stats: SharedStreamStats,
    registry: ResponseCompatibilityRegistry,
    key: String,
    detected: bool,
    translated: bool,
    compat_active: bool,
    failed: bool,
    finished: bool,
}

/// 只有流正常结束且收到 `response.completed` 后才更新方言缓存。
///
/// 客户端提前断开时流的销毁路径不会触发这里的 EOF 分支；上游中断或
/// 没有完成事件时也不会缓存，下一次请求会重新按原生形状探测。
pub(super) fn record_compatibility_on_completion<S>(
    stream: S,
    stats: SharedStreamStats,
    registry: ResponseCompatibilityRegistry,
    key: String,
    detected: bool,
    translated: bool,
    compat_active: bool,
) -> impl Stream<Item = Result<Bytes, io::Error>>
where
    S: Stream<Item = Result<Bytes, io::Error>> + Send + 'static,
{
    let state = CompletionState {
        stream: Box::pin(stream),
        stats,
        registry,
        key,
        detected,
        translated,
        compat_active,
        failed: false,
        finished: false,
    };
    stream::unfold(state, |mut state| async move {
        if state.finished {
            return None;
        }
        match state.stream.next().await {
            Some(Ok(chunk)) => Some((Ok(chunk), state)),
            Some(Err(error)) => {
                state.failed = true;
                Some((Err(error), state))
            }
            None => {
                state.finished = true;
                let completed = state
                    .stats
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .completed;
                if completed && !state.failed {
                    record_compatibility_result(
                        &state.registry,
                        &state.key,
                        state.detected,
                        state.translated,
                        state.compat_active,
                    );
                }
                None
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::is_item_reference_compat_error;

    const ITEM_REFERENCE_BODY: &str = r#"{"error":{"message":"input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.","type":"invalid_request_error","code":"unsupported_input_item","param":"input"}}"#;

    #[test]
    fn matches_the_stored_response_400() {
        assert!(is_item_reference_compat_error(
            StatusCode::BAD_REQUEST,
            ITEM_REFERENCE_BODY
        ));
    }

    #[test]
    fn ignores_custom_tool_dialect_errors_and_other_statuses() {
        let custom_tool = r#"{"error":{"message":"custom tools are not supported","code":"unsupported_input_item"}}"#;

        assert!(!is_item_reference_compat_error(
            StatusCode::BAD_REQUEST,
            custom_tool
        ));
        assert!(!is_item_reference_compat_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            ITEM_REFERENCE_BODY
        ));
        assert!(!is_item_reference_compat_error(
            StatusCode::BAD_REQUEST,
            "not-json"
        ));
    }
}

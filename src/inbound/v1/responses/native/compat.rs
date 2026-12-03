use axum::http::header;
use serde_json::Value;

use crate::{
    codec::providers::responses::encode_native_responses_request_body,
    codec::providers::spec::{with_provider_headers, RequestHeaderContext},
    domain::registry::ProviderConfig,
    service::upstream_errors::upstream_error_body,
    AppState,
};

pub(super) fn build_native_request_body(
    payload: &Value,
    model_upstream: &str,
    input_items: &[Value],
) -> Vec<u8> {
    encode_native_responses_request_body(payload, model_upstream, Some(input_items))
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

/// 上游不保存 Responses 存储时，客户端带来的 `item_reference` 无法解析。
/// 只匹配同时指明 stored responses 的 400，避免把其它 input 校验错误当成引用问题。
pub(super) fn is_item_reference_compat_error(status: axum::http::StatusCode, body: &str) -> bool {
    if status != axum::http::StatusCode::BAD_REQUEST {
        return false;
    }
    let Some(error) = upstream_error_body(body) else {
        return false;
    };
    let input_item_error = error.code.as_deref() == Some("unsupported_input_item");
    let param_matches = error.param.as_deref().is_none_or(|param| param == "input");
    let needs_stored_responses = error
        .message
        .as_deref()
        .is_some_and(|message| message.contains("Item references need stored responses"));
    input_item_error && param_matches && needs_stored_responses
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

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
    fn matches_a_double_encoded_stored_response_400() {
        let inner = json!({
            "error": {
                "code": "unsupported_input_item",
                "message": "Item references need stored responses, which are not kept.",
                "param": "input"
            }
        });
        let body = json!({ "error": { "message": inner.to_string() } }).to_string();

        assert!(is_item_reference_compat_error(
            StatusCode::BAD_REQUEST,
            &body
        ));
    }

    #[test]
    fn ignores_custom_tool_errors_and_other_statuses() {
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

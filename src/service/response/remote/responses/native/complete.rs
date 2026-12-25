use chrono::Utc;
use serde_json::Value;

use crate::{
    codec::activity::conversation_events_from_responses_output,
    domain::activity::ContentDraft,
    domain::registry::ProviderConfig,
    domain::stats::ActivityInsert,
    error::AppError,
    service::recording::{record_completed_turn, CompletedTurnRecord},
    store::{recording_journal::ResponseStateRecord, storage::ResponseStateInsert},
    AppState,
};

use super::super::candidate::ResponseBridgeContext;

pub(super) struct NativeCompletion<'a> {
    pub(super) response_id: &'a str,
    pub(super) response_model: &'a str,
    pub(super) upstream_response_id: Option<&'a str>,
    pub(super) response: &'a Value,
    pub(super) input_items: &'a [Value],
    pub(super) previous_response_id: Option<&'a str>,
    pub(super) request_events: &'a [ContentDraft],
    pub(super) upstream_latency_ms: i64,
    pub(super) store: bool,
}

pub(super) async fn record_completed_native_response(
    state: &AppState,
    context: &ResponseBridgeContext,
    provider: &ProviderConfig,
    completion: NativeCompletion<'_>,
) -> Result<(), AppError> {
    let NativeCompletion {
        response_id,
        response_model,
        upstream_response_id,
        response,
        input_items,
        previous_response_id,
        request_events,
        upstream_latency_ms,
        store,
    } = completion;

    let response_state = store.then(|| {
        let request_items = Value::Array(input_items.to_vec());
        let response_items = response
            .get("output")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        ResponseStateRecord::from_insert(ResponseStateInsert {
            identity_id: &context.identity_id,
            response_id,
            previous_response_id,
            conversation_id: &context.conversation_id,
            provider_id: &provider.id,
            model: response_model,
            upstream_response_id,
            request_items: &request_items,
            response_items: &response_items,
        })
    });
    let response_output = response
        .get("output")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    record_completed_turn(
        state,
        CompletedTurnRecord {
            identity_id: context.identity_id.clone(),
            activity: ActivityInsert {
                protocol_in: "responses".to_string(),
                protocol_out: "responses".to_string(),
                protocol_upstream: "responses".to_string(),
                provider_id: provider.id.clone(),
                provider_name: provider.name.clone(),
                provider_type: provider.provider_type.clone(),
                endpoint_name: context.endpoint_name.clone(),
                model_requested: context.model_requested.clone(),
                model_upstream: response
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string(),
                status: "success".to_string(),
                http_status: 200,
                error_code: None,
                error_message: None,
                is_streaming: context.is_streaming,
                input_tokens: response
                    .get("usage")
                    .and_then(|usage| usage.get("input_tokens"))
                    .and_then(Value::as_i64),
                output_tokens: response
                    .get("usage")
                    .and_then(|usage| usage.get("output_tokens"))
                    .and_then(Value::as_i64),
                reasoning_tokens: None,
                cache_read_tokens: response
                    .get("usage")
                    .and_then(|usage| {
                        usage
                            .pointer("/input_tokens_details/cached_tokens")
                            .or_else(|| usage.pointer("/prompt_tokens_details/cached_tokens"))
                            .or_else(|| usage.get("cache_read_input_tokens"))
                    })
                    .and_then(Value::as_i64),
                cache_write_tokens: response
                    .get("usage")
                    .and_then(|usage| {
                        usage
                            .pointer("/input_tokens_details/cache_write_tokens")
                            .or_else(|| usage.pointer("/prompt_tokens_details/cache_write_tokens"))
                            .or_else(|| usage.get("cache_creation_input_tokens"))
                    })
                    .and_then(Value::as_i64),
                latency_ms: context.started_at.elapsed().as_millis() as i64,
                upstream_latency_ms: Some(upstream_latency_ms),
                first_token_ms: None,
                tool_call_count: None,
                upstream_request_id: None,
            },
            session: context.session.clone(),
            request_events: request_events.to_vec(),
            response_events: conversation_events_from_responses_output(
                &response_output,
                response.get("usage"),
            ),
            response_state,
            started_at: context.started_at_wall,
            finished_at: Utc::now(),
        },
    )
    .await?;
    Ok(())
}

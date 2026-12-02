use axum::{
    body::Body,
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use serde_json::Value;

use crate::domain::activity::ActivityErrorCode;
use crate::{
    codec::activity::conversation_events_from_responses_output,
    codec::providers::responses::CustomToolStreamState,
    codec::providers::spec::{provider_upstream_base_url, UpstreamProtocol},
    codec::{
        bridge::stream::{native_responses_sse_with_stats, with_sse_keepalive},
        internal::InternalRequest,
    },
    domain::stats::ActivityInsert,
    error::AppError,
    inbound::v1::responses::image_budget,
    service::{
        recording::{
            record_completed_turn, record_stream_with_journal, CompletedTurnRecord,
            StreamRecording, StreamRollout, StreamSession,
        },
        upstream_errors::upstream_failure_message,
    },
    store::{recording_journal::ResponseStateRecord, storage::ResponseStateInsert},
    AppState,
};

use super::{
    activity::{record_upstream_failure, upstream_error_details, UpstreamFailure},
    candidate::ResponseBridgeContext,
    native_input::{prepare_native_input, strip_item_references},
    stream_rewrite::rewrite_response_stream,
};

mod compat;
use compat::{
    build_native_request_body, build_upstream_request, is_custom_tool_compat_error,
    is_item_reference_compat_error, prepare_custom_tool_compat, record_compatibility_on_completion,
    record_compatibility_result,
};

pub(super) struct NativeResponseRequest<'a> {
    pub(super) payload: &'a Value,
    pub(super) request: &'a InternalRequest,
    pub(super) previous_response_id: Option<String>,
    pub(super) input_items: &'a [Value],
}

pub(super) async fn create_native_response(
    state: &AppState,
    request: NativeResponseRequest<'_>,
    model_upstream: &str,
    provider: crate::domain::registry::ProviderConfig,
    context: ResponseBridgeContext,
) -> Result<Response, AppError> {
    let NativeResponseRequest {
        payload,
        request,
        previous_response_id,
        input_items,
    } = request;
    let upstream_base_url = provider_upstream_base_url(&provider, UpstreamProtocol::Responses);
    let upstream_url = format!("{}/responses", upstream_base_url.trim_end_matches('/'));
    let upstream_started_at = std::time::Instant::now();
    let client = state.provider_client(&provider.provider_type)?;
    let image_budget_policy = image_budget::policy();
    let (mut input_items, request_events) =
        prepare_native_input(payload, input_items, image_budget_policy)?;
    let compat = prepare_custom_tool_compat(
        state,
        payload,
        input_items.as_ref(),
        &provider.id,
        model_upstream,
        &context.endpoint_id,
        &context.model_requested,
    );
    let compat_key = format!("{}:{}", provider.id, model_upstream);
    let mut translate = compat.is_some() && state.responses_compat.needs_translation(&compat_key);
    let mut stripped_item_references = false;
    let mut detected = false;

    let upstream_response = loop {
        let upstream_request_body = build_native_request_body(
            payload,
            model_upstream,
            input_items.as_ref(),
            compat.as_ref(),
            translate,
        );
        let upstream_request = build_upstream_request(
            state,
            &provider,
            &client,
            &upstream_url,
            &context.session_id,
            upstream_request_body,
        );
        let response = match crate::outbound::client::send_with_timeout(
            crate::outbound::client::policy(),
            upstream_request,
        )
        .await
        {
            Ok(response) => response,
            Err(error) => {
                let (error_code, status, message) = upstream_error_details(&error);
                record_upstream_failure(
                    state,
                    &context,
                    &provider,
                    UpstreamFailure {
                        protocol_upstream: "responses",
                        model_upstream,
                        status,
                        error_code,
                        error_message: message,
                        upstream_latency_ms: Some(upstream_started_at.elapsed().as_millis() as i64),
                        request_events: request_events.clone(),
                    },
                )
                .await?;
                return Err(error);
            }
        };

        if response.status().is_success() {
            break response;
        }

        let status = response.status();
        let upstream_body = response.text().await.unwrap_or_default();
        if !stripped_item_references && is_item_reference_compat_error(status, &upstream_body) {
            let stripped = strip_item_references(input_items.as_ref());
            if stripped.len() < input_items.len() {
                stripped_item_references = true;
                input_items = std::borrow::Cow::Owned(stripped);
                tracing::info!(
                    provider_id = %provider.id,
                    model_upstream,
                    "retrying the Responses request without item references"
                );
                continue;
            }
        }
        if !translate && compat.is_some() && is_custom_tool_compat_error(status, &upstream_body) {
            translate = true;
            detected = true;
            tracing::info!(
                provider_id = %provider.id,
                model_upstream,
                "retrying the Responses request with custom tool translation"
            );
            continue;
        }

        let error_message = upstream_failure_message(status, &upstream_body);
        record_upstream_failure(
            state,
            &context,
            &provider,
            UpstreamFailure {
                protocol_upstream: "responses",
                model_upstream,
                status,
                error_code: ActivityErrorCode::UPSTREAM_STATUS,
                error_message: error_message.clone(),
                upstream_latency_ms: Some(upstream_started_at.elapsed().as_millis() as i64),
                request_events: request_events.clone(),
            },
        )
        .await?;
        return Err(AppError::Upstream {
            status: Some(status),
            message: error_message,
        });
    };
    let upstream_latency_ms = upstream_started_at.elapsed().as_millis() as i64;

    if context.is_streaming {
        let (stream, stream_stats) =
            match native_responses_sse_with_stats(upstream_response, compat.clone()).await {
                Ok(result) => result,
                Err(error) => {
                    let (error_code, status, message) = upstream_error_details(&error);
                    record_upstream_failure(
                        state,
                        &context,
                        &provider,
                        UpstreamFailure {
                            protocol_upstream: "responses",
                            model_upstream,
                            status,
                            error_code,
                            error_message: message,
                            upstream_latency_ms: Some(upstream_latency_ms),
                            request_events: request_events.clone(),
                        },
                    )
                    .await?;
                    return Err(error);
                }
            };

        let compatibility_stats = stream_stats.clone();
        let compat_active = compat.is_some();

        let stream = rewrite_response_stream(
            stream,
            context.response_id.clone(),
            compat.map(CustomToolStreamState::new),
        );
        let session = request.store.then(|| StreamSession {
            previous_response_id: previous_response_id.clone(),
            conversation_id: context.conversation_id.clone(),
            provider_id: provider.id.clone(),
            model: model_upstream.to_string(),
            request_items: input_items.to_vec(),
            response_id: context.response_id.clone(),
        });
        let log = ActivityInsert {
            protocol_in: "responses".to_string(),
            protocol_out: "responses".to_string(),
            protocol_upstream: "responses".to_string(),
            provider_id: provider.id,
            provider_name: provider.name,
            provider_type: provider.provider_type,
            endpoint_name: context.endpoint_name.clone(),
            model_requested: context.model_requested,
            model_upstream: model_upstream.to_string(),
            status: "streaming".to_string(),
            http_status: 200,
            error_code: None,
            error_message: None,
            is_streaming: context.is_streaming,
            input_tokens: None,
            output_tokens: None,
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            latency_ms: context.started_at.elapsed().as_millis() as i64,
            upstream_latency_ms: Some(upstream_latency_ms),
            first_token_ms: None,
            tool_call_count: None,
            upstream_request_id: None,
        };
        let recorded = record_stream_with_journal(
            state,
            context.identity_id.clone(),
            stream,
            log,
            context.started_at,
            context.started_at_wall,
            StreamRecording {
                stats: stream_stats,
                rollout: StreamRollout {
                    request_events: request_events.clone(),
                    session: context.session.clone(),
                },
                session,
            },
        )
        .await?;
        let recorded = record_compatibility_on_completion(
            recorded,
            compatibility_stats,
            state.responses_compat.clone(),
            compat_key.clone(),
            detected,
            translate,
            compat_active,
        );
        let body = Body::from_stream(with_sse_keepalive(recorded));
        return Ok((
            [(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")],
            body,
        )
            .into_response());
    }

    let mut response = match upstream_response.json::<Value>().await {
        Ok(response) => response,
        Err(_) => {
            let error = AppError::UpstreamInvalidResponse {
                message: "invalid upstream response format".to_string(),
            };
            let (error_code, status, message) = upstream_error_details(&error);
            record_upstream_failure(
                state,
                &context,
                &provider,
                UpstreamFailure {
                    protocol_upstream: "responses",
                    model_upstream,
                    status,
                    error_code,
                    error_message: message,
                    upstream_latency_ms: Some(upstream_latency_ms),
                    request_events: request_events.clone(),
                },
            )
            .await?;
            return Err(error);
        }
    };
    if let Some(compat) = &compat {
        compat.translate_response(&mut response);
    }
    let upstream_response_id = response
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string);
    response["id"] = Value::String(context.response_id.clone());
    tracing::debug!(
        response_id = %context.response_id,
        upstream_response_id = upstream_response_id.as_deref(),
        "rewrote the native Responses identifier"
    );
    let decoded_response =
        match crate::codec::providers::responses::decode_responses_response(response.clone()) {
            Ok(response) => response,
            Err(error) => {
                let (error_code, status, message) = upstream_error_details(&error);
                record_upstream_failure(
                    state,
                    &context,
                    &provider,
                    UpstreamFailure {
                        protocol_upstream: "responses",
                        model_upstream,
                        status,
                        error_code,
                        error_message: message,
                        upstream_latency_ms: Some(upstream_latency_ms),
                        request_events: request_events.clone(),
                    },
                )
                .await?;
                return Err(error);
            }
        };
    record_compatibility_result(
        &state.responses_compat,
        &compat_key,
        detected,
        translate,
        compat.is_some(),
    );

    let response_state = request.store.then(|| {
        let request_items = Value::Array(input_items.to_vec());
        let response_items = response
            .get("output")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        ResponseStateRecord::from_insert(ResponseStateInsert {
            identity_id: &context.identity_id,
            response_id: &decoded_response.id,
            previous_response_id: previous_response_id.as_deref(),
            conversation_id: &context.conversation_id,
            provider_id: &provider.id,
            model: &decoded_response.model,
            upstream_response_id: upstream_response_id.as_deref(),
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
                provider_id: provider.id,
                provider_name: provider.name,
                provider_type: provider.provider_type,
                endpoint_name: context.endpoint_name.clone(),
                model_requested: context.model_requested,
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
            request_events: request_events.clone(),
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

    Ok(Json(response).into_response())
}
#[cfg(test)]
mod tests;

use axum::{
    body::Body,
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::Value;

use crate::domain::activity::ActivityErrorCode;
use crate::service::failover::{failure_policy, upstream_status_policy};
use crate::{
    codec::providers::spec::{provider_upstream_base_url, UpstreamProtocol},
    codec::{
        bridge::stream::{native_responses_sse_with_stats, with_sse_keepalive},
        internal::InternalRequest,
    },
    domain::stats::ActivityInsert,
    error::AppError,
    inbound::v1::candidates::{StreamCompletion, StreamSettlement},
    inbound::v1::pacing::{pace_json_response, pace_sse_stream, OutputProtocol},
    inbound::v1::responses::image_budget,
    service::{
        recording::{record_stream_with_journal, StreamRecording, StreamRollout, StreamSession},
        upstream_errors::upstream_failure_message,
    },
    store::storage::ProtocolAccess,
    AppState,
};

use super::{
    activity::{record_upstream_failure, upstream_error_details, UpstreamFailure},
    candidate::ResponseBridgeContext,
    native_input::{prepare_native_input, strip_item_references},
    stream_rewrite::rewrite_response_stream,
};

mod compat;
mod complete;
use compat::{build_native_request_body, build_upstream_request, is_item_reference_compat_error};
use complete::{record_completed_native_response, NativeCompletion};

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
    let mut stripped_item_references = false;
    let mut upstream_attempt = 0_u32;

    let upstream_response = loop {
        upstream_attempt = upstream_attempt.saturating_add(1);
        let upstream_request_body =
            build_native_request_body(payload, model_upstream, input_items.as_ref());
        let upstream_request = build_upstream_request(
            state,
            &provider,
            &client,
            &upstream_url,
            &context.session_id,
            upstream_request_body,
        );
        let response = match crate::outbound::client::send_with_retry(
            crate::outbound::client::policy(),
            |error| failure_policy(error).retry_same_candidate,
            |status| upstream_status_policy(status).retry_same_candidate,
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
                let dropped_item_references = input_items.len().saturating_sub(stripped.len());
                input_items = std::borrow::Cow::Owned(stripped);
                stripped_item_references = true;
                tracing::info!(
                    provider_id = %provider.id,
                    model_upstream,
                    upstream_attempt,
                    dropped_item_references,
                    "retrying the Responses request without item references"
                );
                continue;
            }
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
        let (stream, stream_stats) = match native_responses_sse_with_stats(upstream_response).await
        {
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

        let settlement = StreamSettlement::new(
            state.clone(),
            ProtocolAccess {
                identity_id: context.identity_id.clone(),
                endpoint_id: context.endpoint_id.clone(),
                endpoint_name: context.endpoint_name.clone(),
            },
            context.model_requested.clone(),
            Some(context.session_key.clone()),
            provider.id.clone(),
            StreamCompletion::Stats(stream_stats.clone()),
        );

        let stream = rewrite_response_stream(stream, context.response_id.clone());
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
        let paced = pace_sse_stream(
            settlement.wrap(recorded),
            context.output_tokens_per_second,
            OutputProtocol::Responses,
        );
        let body = Body::from_stream(with_sse_keepalive(paced));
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
    record_completed_native_response(
        state,
        &context,
        &provider,
        NativeCompletion {
            response_id: &decoded_response.id,
            response_model: &decoded_response.model,
            upstream_response_id: upstream_response_id.as_deref(),
            response: &response,
            input_items: input_items.as_ref(),
            previous_response_id: previous_response_id.as_deref(),
            request_events: &request_events,
            upstream_latency_ms,
            store: request.store,
        },
    )
    .await?;

    Ok(pace_json_response(
        Json(response).into_response(),
        context.output_tokens_per_second,
        OutputProtocol::Responses,
    ))
}

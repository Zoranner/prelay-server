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
    codec::activity::conversation_events_from_chat_response,
    codec::providers::{
        chat_completions::{decode_chat_response, encode_chat_request},
        spec::{
            provider_upstream_base_url, with_provider_headers, RequestHeaderContext,
            UpstreamProtocol,
        },
    },
    codec::{
        bridge::responses::decode::validate_internal_request_for_bridge,
        bridge::responses::encode::encode_responses_response,
        bridge::stream::{chat_sse_response_to_responses_sse_with_stats, with_sse_keepalive},
        internal::InternalRequest,
    },
    domain::activity::ContentDraft,
    domain::registry::ProviderConfig,
    domain::stats::ActivityInsert,
    error::AppError,
    service::response::remote::candidates::{StreamCompletion, StreamSettlement},
    service::response::remote::pacing::{pace_json_response, pace_sse_stream},
    service::{
        failover::{failure_policy, upstream_status_policy},
        recording::{
            record_completed_turn, record_stream_with_journal, CompletedTurnRecord,
            StreamRecording, StreamRollout, StreamSession,
        },
        upstream_errors::upstream_failure_message,
    },
    store::{
        recording_journal::ResponseStateRecord,
        storage::{ProtocolAccess, ResponseStateInsert},
    },
    AppState,
};

use super::{
    activity::{record_upstream_failure, upstream_error_details, UpstreamFailure},
    candidate::ResponseBridgeContext,
    sessions::count_tool_calls,
};

pub(super) struct ChatBridgeInput<'a> {
    pub(super) input_items: &'a [Value],
    pub(super) request_events: Vec<ContentDraft>,
}

pub(super) async fn create_chat_response(
    state: &AppState,
    request: InternalRequest,
    provider: ProviderConfig,
    upstream_protocol: UpstreamProtocol,
    previous_response_id: Option<String>,
    context: ResponseBridgeContext,
    bridge: ChatBridgeInput<'_>,
) -> Result<Response, AppError> {
    let ChatBridgeInput {
        input_items,
        request_events,
    } = bridge;
    let ResponseBridgeContext {
        identity_id,
        endpoint_id,
        endpoint_name,
        response_id,
        model_requested,
        is_streaming,
        conversation_id,
        output_tokens_per_second,
        session_key,
        session_id,
        session,
        started_at,
        started_at_wall,
    } = context;
    let failure_context = ResponseBridgeContext {
        identity_id: identity_id.clone(),
        endpoint_id: endpoint_id.clone(),
        endpoint_name: endpoint_name.clone(),
        response_id: response_id.clone(),
        model_requested: model_requested.clone(),
        is_streaming,
        conversation_id: conversation_id.clone(),
        output_tokens_per_second,
        session_key: session_key.clone(),
        session_id: session_id.clone(),
        session: session.clone(),
        started_at,
        started_at_wall,
    };
    validate_internal_request_for_bridge(&request)?;
    let upstream_base_url = provider_upstream_base_url(&provider, upstream_protocol);
    let upstream_url = format!(
        "{}/chat/completions",
        upstream_base_url.trim_end_matches('/')
    );
    let upstream_started_at = std::time::Instant::now();
    let client = state.provider_client(&provider.provider_type)?;
    let request_builder = with_provider_headers(
        client.post(upstream_url).bearer_auth(&provider.api_key),
        state
            .provider_catalog
            .provider_request_headers(&provider.provider_type),
        &RequestHeaderContext {
            session_id: Some(&session_id),
        },
    )
    .json(&encode_chat_request(&request));
    let upstream_response = match crate::outbound::client::send_with_retry(
        crate::outbound::client::policy(),
        |error| failure_policy(error).retry_same_candidate,
        |status| upstream_status_policy(status).retry_same_candidate,
        request_builder,
    )
    .await
    {
        Ok(response) => response,
        Err(error) => {
            let (error_code, status, message) = upstream_error_details(&error);
            record_upstream_failure(
                state,
                &failure_context,
                &provider,
                UpstreamFailure {
                    protocol_upstream: "chat_completions",
                    model_upstream: &request.model,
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
    let upstream_latency_ms = upstream_started_at.elapsed().as_millis() as i64;

    if !upstream_response.status().is_success() {
        let status = upstream_response.status();
        let upstream_body = upstream_response.text().await.unwrap_or_default();
        let error_message = upstream_failure_message(status, &upstream_body);
        record_completed_turn(
            state,
            CompletedTurnRecord {
                identity_id: identity_id.clone(),
                activity: ActivityInsert {
                    protocol_in: "responses".to_string(),
                    protocol_out: "responses".to_string(),
                    protocol_upstream: "chat_completions".to_string(),
                    provider_id: provider.id.clone(),
                    provider_name: provider.name.clone(),
                    provider_type: provider.provider_type.clone(),
                    endpoint_name: endpoint_name.clone(),
                    model_requested: model_requested.clone(),
                    model_upstream: request.model.clone(),
                    status: "failed".to_string(),
                    http_status: status.as_u16() as i64,
                    error_code: Some(ActivityErrorCode::UPSTREAM_STATUS.to_string()),
                    error_message: Some(error_message.clone()),
                    is_streaming,
                    input_tokens: None,
                    output_tokens: None,
                    reasoning_tokens: None,
                    cache_read_tokens: None,
                    cache_write_tokens: None,
                    latency_ms: started_at.elapsed().as_millis() as i64,
                    upstream_latency_ms: Some(upstream_latency_ms),
                    first_token_ms: None,
                    tool_call_count: None,
                    upstream_request_id: None,
                },
                session: session.clone(),
                request_events: request_events.clone(),
                response_events: Vec::new(),
                response_state: None,
                started_at: started_at_wall,
                finished_at: Utc::now(),
            },
        )
        .await?;
        return Err(AppError::Upstream {
            status: Some(status),
            message: error_message,
        });
    }

    if is_streaming {
        let (stream, stream_stats) = match chat_sse_response_to_responses_sse_with_stats(
            upstream_response,
            response_id.clone(),
        )
        .await
        {
            Ok(result) => result,
            Err(error) => {
                let (error_code, status, message) = upstream_error_details(&error);
                record_upstream_failure(
                    state,
                    &failure_context,
                    &provider,
                    UpstreamFailure {
                        protocol_upstream: "chat_completions",
                        model_upstream: &request.model,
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
                identity_id: identity_id.clone(),
                endpoint_id: endpoint_id.clone(),
                endpoint_name: endpoint_name.clone(),
            },
            model_requested.clone(),
            Some(session_key.clone()),
            provider.id.clone(),
            StreamCompletion::Stats(stream_stats.clone()),
        );
        let response_session = request.store.then(|| StreamSession {
            previous_response_id: previous_response_id.clone(),
            conversation_id: conversation_id.clone(),
            provider_id: provider.id.clone(),
            model: request.model.clone(),
            request_items: input_items.to_vec(),
            response_id,
        });
        let log = ActivityInsert {
            protocol_in: "responses".to_string(),
            protocol_out: "responses".to_string(),
            protocol_upstream: "chat_completions".to_string(),
            provider_id: provider.id,
            provider_name: provider.name,
            provider_type: provider.provider_type,
            endpoint_name: endpoint_name.clone(),
            model_requested,
            model_upstream: request.model.clone(),
            status: "streaming".to_string(),
            http_status: 200,
            error_code: None,
            error_message: None,
            is_streaming,
            input_tokens: None,
            output_tokens: None,
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            latency_ms: started_at.elapsed().as_millis() as i64,
            upstream_latency_ms: Some(upstream_latency_ms),
            first_token_ms: None,
            tool_call_count: None,
            upstream_request_id: None,
        };
        let recorded = record_stream_with_journal(
            state,
            identity_id.clone(),
            stream,
            log,
            started_at,
            started_at_wall,
            StreamRecording {
                stats: stream_stats,
                rollout: StreamRollout {
                    request_events: request_events.clone(),
                    session: session.clone(),
                },
                session: response_session,
            },
        )
        .await?;
        let paced = pace_sse_stream(
            settlement.wrap(recorded),
            output_tokens_per_second,
            UpstreamProtocol::Responses,
        );
        let body = Body::from_stream(with_sse_keepalive(paced));
        return Ok((
            [(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")],
            body,
        )
            .into_response());
    }

    let upstream_json = match upstream_response.json::<Value>().await {
        Ok(response) => response,
        Err(_) => {
            let error = AppError::UpstreamInvalidResponse {
                message: "invalid upstream response format".to_string(),
            };
            let (error_code, status, message) = upstream_error_details(&error);
            record_upstream_failure(
                state,
                &failure_context,
                &provider,
                UpstreamFailure {
                    protocol_upstream: "chat_completions",
                    model_upstream: &request.model,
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
    let response_events = conversation_events_from_chat_response(&upstream_json);
    let mut response = match decode_chat_response(upstream_json) {
        Ok(response) => response,
        Err(error) => {
            let (error_code, status, message) = upstream_error_details(&error);
            record_upstream_failure(
                state,
                &failure_context,
                &provider,
                UpstreamFailure {
                    protocol_upstream: "chat_completions",
                    model_upstream: &request.model,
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
    response.id = response_id;
    let encoded_response = encode_responses_response(response.clone());
    let reasoning_tokens = response
        .usage
        .as_ref()
        .and_then(|usage| usage.reasoning_tokens);
    let tool_call_count = count_tool_calls(&response);
    let response_state = request.store.then(|| {
        let request_items = Value::Array(input_items.to_vec());
        let response_items = encoded_response
            .get("output")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        ResponseStateRecord::from_insert(ResponseStateInsert {
            identity_id: &identity_id,
            response_id: &response.id,
            previous_response_id: previous_response_id.as_deref(),
            conversation_id: &conversation_id,
            provider_id: &provider.id,
            model: &response.model,
            upstream_response_id: None,
            request_items: &request_items,
            response_items: &response_items,
        })
    });
    record_completed_turn(
        state,
        CompletedTurnRecord {
            identity_id: identity_id.clone(),
            activity: ActivityInsert {
                protocol_in: "responses".to_string(),
                protocol_out: "responses".to_string(),
                protocol_upstream: "chat_completions".to_string(),
                provider_id: provider.id,
                provider_name: provider.name,
                provider_type: provider.provider_type,
                endpoint_name: endpoint_name.clone(),
                model_requested,
                model_upstream: response.model.clone(),
                status: "success".to_string(),
                http_status: 200,
                error_code: None,
                error_message: None,
                is_streaming,
                input_tokens: response.usage.as_ref().and_then(|usage| usage.input_tokens),
                output_tokens: response
                    .usage
                    .as_ref()
                    .and_then(|usage| usage.output_tokens),
                reasoning_tokens,
                cache_read_tokens: response
                    .usage
                    .as_ref()
                    .and_then(|usage| usage.cache_read_tokens),
                cache_write_tokens: response
                    .usage
                    .as_ref()
                    .and_then(|usage| usage.cache_write_tokens),
                latency_ms: started_at.elapsed().as_millis() as i64,
                upstream_latency_ms: Some(upstream_latency_ms),
                first_token_ms: None,
                tool_call_count: Some(tool_call_count),
                upstream_request_id: None,
            },
            session: session.clone(),
            request_events: request_events.clone(),
            response_events,
            response_state,
            started_at: started_at_wall,
            finished_at: Utc::now(),
        },
    )
    .await?;

    Ok(pace_json_response(
        Json(encoded_response).into_response(),
        output_tokens_per_second,
        UpstreamProtocol::Responses,
    ))
}

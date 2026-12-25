use axum::{
    body::Body,
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use serde_json::Value;

use crate::{
    codec::activity::{
        conversation_events_from_chat_request, conversation_events_from_chat_response,
    },
    codec::bridge::stream::{native_chat_sse_with_stats, with_sse_keepalive},
    codec::providers::spec::{
        provider_upstream_base_url, with_provider_headers, RequestHeaderContext, UpstreamProtocol,
    },
    domain::activity::rollout::SessionContext,
    domain::stats::ActivityInsert,
    error::AppError,
    service::{
        failover::{failure_policy, upstream_status_policy},
        recording::{
            record_completed_turn, record_stream_with_journal, CompletedTurnRecord,
            StreamRecording, StreamRollout,
        },
        response::admission::ResolvedEndpointProvider,
        response::{
            remote::candidates::{StreamCompletion, StreamSettlement},
            remote::pacing::{pace_json_response, pace_sse_stream},
            ResponseAccess,
        },
        upstream_errors::{upstream_failure_message, upstream_observability},
    },
    store::storage::ProtocolAccess,
    AppState,
};

#[derive(Clone)]
pub(crate) struct ChatCandidateRequest {
    pub(crate) session_id: String,
    pub(crate) session: SessionContext,
    pub(crate) model: String,
    pub(crate) session_key: Option<String>,
    pub(crate) is_streaming: bool,
    pub(crate) started_at: std::time::Instant,
    pub(crate) started_at_wall: chrono::DateTime<chrono::Utc>,
}

pub(crate) async fn create_chat_completion_with_candidate(
    state: &AppState,
    access: &ResponseAccess,
    mut payload: Value,
    candidate: ChatCandidateRequest,
    resolved: ResolvedEndpointProvider,
    output_tokens_per_second: Option<u32>,
) -> Result<Response, AppError> {
    let ChatCandidateRequest {
        session_id,
        session,
        model,
        session_key,
        is_streaming,
        started_at,
        started_at_wall,
    } = candidate;
    let provider = resolved.provider;
    let model_upstream = resolved.model_upstream;
    payload["model"] = Value::String(model_upstream.clone());
    let upstream_base_url = provider_upstream_base_url(&provider, resolved.upstream_protocol);
    let upstream_url = format!(
        "{}/chat/completions",
        upstream_base_url.trim_end_matches('/')
    );
    let upstream_started_at = std::time::Instant::now();
    let client = state.provider_client(&provider.provider_type)?;
    let upstream_request = with_provider_headers(
        client.post(upstream_url).bearer_auth(&provider.api_key),
        state
            .provider_catalog
            .provider_request_headers(&provider.provider_type),
        &RequestHeaderContext {
            session_id: Some(&session_id),
        },
    )
    .json(&payload);
    let upstream_response = crate::outbound::client::send_with_retry(
        crate::outbound::client::policy(),
        |error| failure_policy(error).retry_same_candidate,
        |status| upstream_status_policy(status).retry_same_candidate,
        upstream_request,
    )
    .await?;
    let upstream_latency_ms = upstream_started_at.elapsed().as_millis() as i64;

    if !upstream_response.status().is_success() {
        let status = upstream_response.status();
        let observability_headers = upstream_response.headers().clone();
        let error_body = upstream_response.text().await.ok();
        let observability = upstream_observability(&observability_headers, error_body.as_deref());
        record_completed_turn(
            state,
            CompletedTurnRecord {
                identity_id: access.identity_id.clone(),
                activity: ActivityInsert {
                    protocol_in: "chat_completions".to_string(),
                    protocol_out: "chat_completions".to_string(),
                    protocol_upstream: "chat_completions".to_string(),
                    provider_id: provider.id.clone(),
                    provider_name: provider.name.clone(),
                    provider_type: provider.provider_type.clone(),
                    endpoint_name: access.endpoint_name.clone(),
                    model_requested: model.clone(),
                    model_upstream: model_upstream.clone(),
                    status: "failed".to_string(),
                    http_status: status.as_u16() as i64,
                    error_code: None,
                    error_message: observability.error_message,
                    is_streaming,
                    input_tokens: None,
                    output_tokens: None,
                    reasoning_tokens: None,
                    cache_read_tokens: None,
                    cache_write_tokens: None,
                    latency_ms: started_at.elapsed().as_millis() as i64,
                    upstream_latency_ms: None,
                    first_token_ms: None,
                    tool_call_count: None,
                    upstream_request_id: observability.request_id,
                },
                session: session.clone(),
                request_events: conversation_events_from_chat_request(&payload),
                response_events: Vec::new(),
                response_state: None,
                started_at: started_at_wall,
                finished_at: Utc::now(),
            },
        )
        .await?;
        return Err(AppError::Upstream {
            status: Some(status),
            message: upstream_failure_message(status, error_body.as_deref().unwrap_or_default()),
        });
    }

    if is_streaming {
        let upstream_request_id =
            upstream_observability(upstream_response.headers(), None).request_id;
        let (stream, stream_stats) = native_chat_sse_with_stats(upstream_response).await?;
        let settlement = StreamSettlement::new(
            state.clone(),
            ProtocolAccess {
                identity_id: access.identity_id.clone(),
                endpoint_id: access.endpoint_id.clone(),
                endpoint_name: access.endpoint_name.clone(),
            },
            model.clone(),
            session_key,
            provider.id.clone(),
            StreamCompletion::Stats(stream_stats.clone()),
        );
        let log = ActivityInsert {
            protocol_in: "chat_completions".to_string(),
            protocol_out: "chat_completions".to_string(),
            protocol_upstream: "chat_completions".to_string(),
            provider_id: provider.id,
            provider_name: provider.name,
            provider_type: provider.provider_type,
            endpoint_name: access.endpoint_name.clone(),
            model_requested: model,
            model_upstream,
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
            upstream_request_id,
        };
        let recorded = record_stream_with_journal(
            state,
            access.identity_id.clone(),
            stream,
            log,
            started_at,
            started_at_wall,
            StreamRecording {
                stats: stream_stats,
                rollout: StreamRollout {
                    request_events: conversation_events_from_chat_request(&payload),
                    session: session.clone(),
                },
                session: None,
            },
        )
        .await?;
        let paced = pace_sse_stream(
            settlement.wrap(recorded),
            output_tokens_per_second,
            UpstreamProtocol::ChatCompletions,
        );
        let body = Body::from_stream(with_sse_keepalive(paced));
        return Ok(([(header::CONTENT_TYPE, "text/event-stream")], body).into_response());
    }

    let upstream_request_id = upstream_observability(upstream_response.headers(), None).request_id;
    let response =
        upstream_response
            .json::<Value>()
            .await
            .map_err(|_| AppError::UpstreamInvalidResponse {
                message: "invalid upstream response format".to_string(),
            })?;
    let usage = crate::codec::usage::decode_usage(response.get("usage"));
    let tool_call_count = response
        .get("choices")
        .and_then(Value::as_array)
        .map(|choices| {
            choices
                .iter()
                .filter_map(|choice| choice.pointer("/message/tool_calls"))
                .filter_map(Value::as_array)
                .map(Vec::len)
                .sum::<usize>() as i64
        })
        .unwrap_or_default();
    record_completed_turn(
        state,
        CompletedTurnRecord {
            identity_id: access.identity_id.clone(),
            activity: ActivityInsert {
                protocol_in: "chat_completions".to_string(),
                protocol_out: "chat_completions".to_string(),
                protocol_upstream: "chat_completions".to_string(),
                provider_id: provider.id,
                provider_name: provider.name,
                provider_type: provider.provider_type,
                endpoint_name: access.endpoint_name.clone(),
                model_requested: model,
                model_upstream: response
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string(),
                status: "success".to_string(),
                http_status: 200,
                error_code: None,
                error_message: None,
                is_streaming,
                input_tokens: usage.as_ref().and_then(|usage| usage.input_tokens),
                output_tokens: usage.as_ref().and_then(|usage| usage.output_tokens),
                reasoning_tokens: usage.as_ref().and_then(|usage| usage.reasoning_tokens),
                cache_read_tokens: usage.as_ref().and_then(|usage| usage.cache_read_tokens),
                cache_write_tokens: usage.as_ref().and_then(|usage| usage.cache_write_tokens),
                latency_ms: started_at.elapsed().as_millis() as i64,
                upstream_latency_ms: Some(upstream_latency_ms),
                first_token_ms: None,
                tool_call_count: Some(tool_call_count),
                upstream_request_id,
            },
            session: session.clone(),
            request_events: conversation_events_from_chat_request(&payload),
            response_events: conversation_events_from_chat_response(&response),
            response_state: None,
            started_at: started_at_wall,
            finished_at: Utc::now(),
        },
    )
    .await?;

    Ok(pace_json_response(
        Json(response).into_response(),
        output_tokens_per_second,
        UpstreamProtocol::ChatCompletions,
    ))
}

use std::{io, time::Instant};

use axum::{
    body::{Body, Bytes},
    http::{header, HeaderValue},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use futures::{stream, Stream};
use serde_json::Value;

use crate::{
    codec::bridge::stream::{with_sse_keepalive, SharedStreamStats, StreamStatsSnapshot},
    domain::{
        activity::{rollout::SessionContext, ContentDraft},
        registry::ProviderConfig,
        stats::ActivityInsert,
    },
    error::AppError,
    service::recording::{
        record_completed_turn, record_stream_with_journal, CompletedTurnRecord, StreamRecording,
        StreamRollout, StreamSession,
    },
    store::recording_journal::ResponseStateRecord,
    AppState,
};

mod new_year;
#[cfg(test)]
mod new_year_tests;
mod policy;
mod policy_protocol;
#[cfg(test)]
mod policy_tests;

pub(crate) use new_year::execute_responses as execute_new_year_responses;
pub(crate) use policy::{execute_chat, execute_responses, ChatExecution};

pub(crate) struct ResponsesExecution<'a> {
    pub(crate) state: &'a AppState,
    pub(crate) identity_id: &'a str,
    pub(crate) endpoint_name: &'a str,
    pub(crate) payload: &'a Value,
    pub(crate) model: &'a str,
    pub(crate) provider: &'a ProviderConfig,
    pub(crate) response_id: &'a str,
    pub(crate) previous_response_id: Option<&'a str>,
    pub(crate) conversation_id: &'a str,
    pub(crate) input_items: &'a [Value],
    pub(crate) is_streaming: bool,
    pub(crate) store: bool,
    pub(crate) session: SessionContext,
    pub(crate) started_at: Instant,
    pub(crate) started_at_wall: DateTime<Utc>,
}

struct LifecycleContext<'a> {
    state: &'a AppState,
    identity_id: &'a str,
    endpoint_name: &'a str,
    provider: &'a ProviderConfig,
    model: &'a str,
    started_at: Instant,
    started_at_wall: DateTime<Utc>,
}

async fn record_completed(
    lifecycle: &LifecycleContext<'_>,
    protocol: &str,
    session: SessionContext,
    request_events: Vec<ContentDraft>,
    response_events: Vec<ContentDraft>,
    response_state: Option<ResponseStateRecord>,
) -> Result<(), AppError> {
    record_completed_turn(
        lifecycle.state,
        CompletedTurnRecord {
            identity_id: lifecycle.identity_id.to_string(),
            activity: activity_insert(lifecycle, protocol, "success", false),
            session,
            request_events,
            response_events,
            response_state,
            started_at: lifecycle.started_at_wall,
            finished_at: Utc::now(),
        },
    )
    .await?;
    Ok(())
}

struct StreamResponse<'a, S> {
    protocol: &'a str,
    stream: S,
    stats: SharedStreamStats,
    session: SessionContext,
    request_events: Vec<ContentDraft>,
    response_session: Option<StreamSession>,
    content_type: &'static str,
    no_cache: bool,
}

async fn record_stream_response<S>(
    lifecycle: &LifecycleContext<'_>,
    response: StreamResponse<'_, S>,
) -> Result<Response, AppError>
where
    S: Stream<Item = Result<Bytes, io::Error>> + Send + 'static,
{
    let StreamResponse {
        protocol,
        stream,
        stats,
        session,
        request_events,
        response_session,
        content_type,
        no_cache,
    } = response;
    let recorded = record_stream_with_journal(
        lifecycle.state,
        lifecycle.identity_id.to_string(),
        stream,
        activity_insert(lifecycle, protocol, "streaming", true),
        lifecycle.started_at,
        lifecycle.started_at_wall,
        StreamRecording {
            stats,
            rollout: StreamRollout {
                request_events,
                session,
            },
            session: response_session,
        },
    )
    .await?;
    let mut response = (
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        Body::from_stream(with_sse_keepalive(recorded)),
    )
        .into_response();
    if no_cache {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    Ok(response)
}

fn activity_insert(
    lifecycle: &LifecycleContext<'_>,
    protocol: &str,
    status: &str,
    is_streaming: bool,
) -> ActivityInsert {
    ActivityInsert {
        protocol_in: protocol.to_string(),
        protocol_out: protocol.to_string(),
        protocol_upstream: "builtin".to_string(),
        endpoint_name: lifecycle.endpoint_name.to_string(),
        provider_id: lifecycle.provider.id.clone(),
        provider_name: lifecycle.provider.name.clone(),
        provider_type: lifecycle.provider.provider_type.clone(),
        model_requested: lifecycle.model.to_string(),
        model_upstream: lifecycle.model.to_string(),
        status: status.to_string(),
        http_status: 200,
        error_code: None,
        error_message: None,
        is_streaming,
        input_tokens: Some(0),
        output_tokens: Some(0),
        reasoning_tokens: Some(0),
        cache_read_tokens: Some(0),
        cache_write_tokens: Some(0),
        latency_ms: lifecycle.started_at.elapsed().as_millis() as i64,
        upstream_latency_ms: None,
        first_token_ms: None,
        tool_call_count: Some(0),
        upstream_request_id: None,
    }
}

fn completed_stream_stats(output_text: String, output_items: Vec<Value>) -> SharedStreamStats {
    let stats = std::sync::Arc::new(std::sync::Mutex::new(StreamStatsSnapshot::default()));
    {
        let mut snapshot = stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        snapshot.input_tokens = Some(0);
        snapshot.output_tokens = Some(0);
        snapshot.total_tokens = Some(0);
        snapshot.cache_read_tokens = Some(0);
        snapshot.cache_write_tokens = Some(0);
        snapshot.response_output_items = output_items;
        snapshot.output_text = output_text;
        snapshot.completed = true;
        snapshot.final_usage_seen = true;
    }
    stats
}

fn one_chunk_stream(body: String) -> impl Stream<Item = Result<Bytes, io::Error>> + Send + 'static {
    stream::once(async move { Ok(Bytes::from(body)) })
}

fn json_response(response: Value) -> Response {
    Json(response).into_response()
}

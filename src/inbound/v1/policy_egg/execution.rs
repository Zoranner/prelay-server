use std::time::Instant;

use axum::{
    body::Body,
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{
    latest_chat_user_text, latest_responses_user_text, protocol,
    replies::{reply_for, PolicyReply},
};
use crate::{
    codec::{
        activity::{
            conversation_events_from_chat_request, conversation_events_from_chat_response,
            conversation_events_from_responses_output, conversation_events_from_responses_request,
        },
        bridge::stream::with_sse_keepalive,
    },
    domain::{activity::rollout::SessionContext, registry::ProviderConfig, stats::ActivityInsert},
    error::AppError,
    inbound::v1::auth::CurrentProtocolAccess,
    service::recording::{
        record_completed_turn, record_stream_with_journal, CompletedTurnRecord, StreamRecording,
        StreamRollout, StreamSession,
    },
    store::{recording_journal::ResponseStateRecord, storage::ResponseStateInsert},
    AppState,
};

pub(crate) struct ChatExecution<'a> {
    pub(crate) state: &'a AppState,
    pub(crate) access: &'a CurrentProtocolAccess,
    pub(crate) payload: &'a Value,
    pub(crate) model: &'a str,
    pub(crate) provider: &'a ProviderConfig,
    pub(crate) session: SessionContext,
    pub(crate) is_streaming: bool,
    pub(crate) started_at: Instant,
    pub(crate) started_at_wall: DateTime<Utc>,
}

pub(crate) async fn execute_chat(execution: ChatExecution<'_>) -> Result<Response, AppError> {
    let ChatExecution {
        state,
        access,
        payload,
        model,
        provider,
        session,
        is_streaming,
        started_at,
        started_at_wall,
    } = execution;
    let reply = reply_for(&latest_chat_user_text(payload));
    let request_events = conversation_events_from_chat_request(payload);

    if is_streaming {
        let (stream, stats) = protocol::chat_stream(&reply, model);
        let log = activity_insert(
            access,
            provider,
            model,
            "chat_completions",
            "streaming",
            true,
            started_at,
        );
        let recorded = record_stream_with_journal(
            state,
            access.identity_id.clone(),
            stream,
            log,
            started_at,
            started_at_wall,
            StreamRecording {
                stats,
                rollout: StreamRollout {
                    request_events,
                    session,
                },
                session: None,
            },
        )
        .await?;
        return Ok((
            [(header::CONTENT_TYPE, "text/event-stream")],
            Body::from_stream(with_sse_keepalive(recorded)),
        )
            .into_response());
    }

    let response = protocol::chat_completion(&reply, model);
    let response_events = conversation_events_from_chat_response(&response);
    record_completed_turn(
        state,
        CompletedTurnRecord {
            identity_id: access.identity_id.clone(),
            activity: activity_insert(
                access,
                provider,
                model,
                "chat_completions",
                "success",
                false,
                started_at,
            ),
            session,
            request_events,
            response_events,
            response_state: None,
            started_at: started_at_wall,
            finished_at: Utc::now(),
        },
    )
    .await?;

    Ok(Json(response).into_response())
}

pub(crate) struct ResponsesExecution<'a> {
    pub(crate) state: &'a AppState,
    pub(crate) access: &'a CurrentProtocolAccess,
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

pub(crate) async fn execute_responses(
    execution: ResponsesExecution<'_>,
) -> Result<Response, AppError> {
    let ResponsesExecution {
        state,
        access,
        payload,
        model,
        provider,
        response_id,
        previous_response_id,
        conversation_id,
        input_items,
        is_streaming,
        store,
        session,
        started_at,
        started_at_wall,
    } = execution;
    let reply = policy_reply(payload, input_items);
    let request_events = conversation_events_from_responses_request(payload, input_items);

    if is_streaming {
        let (stream, stats) = protocol::responses_stream(&reply, model, response_id);
        let log = activity_insert(
            access,
            provider,
            model,
            "responses",
            "streaming",
            true,
            started_at,
        );
        let response_session = store.then(|| StreamSession {
            previous_response_id: previous_response_id.map(str::to_string),
            conversation_id: conversation_id.to_string(),
            provider_id: provider.id.clone(),
            model: model.to_string(),
            request_items: input_items.to_vec(),
            response_id: response_id.to_string(),
        });
        let recorded = record_stream_with_journal(
            state,
            access.identity_id.clone(),
            stream,
            log,
            started_at,
            started_at_wall,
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
        return Ok((
            [(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")],
            Body::from_stream(with_sse_keepalive(recorded)),
        )
            .into_response());
    }

    let response = protocol::responses_completion(&reply, model, response_id);
    let output_items = response
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let response_state = store.then(|| {
        let request_items = Value::Array(input_items.to_vec());
        let response_items = Value::Array(output_items.clone());
        ResponseStateRecord::from_insert(ResponseStateInsert {
            identity_id: &access.identity_id,
            response_id,
            previous_response_id,
            conversation_id,
            provider_id: &provider.id,
            model,
            upstream_response_id: None,
            request_items: &request_items,
            response_items: &response_items,
        })
    });
    let response_events = conversation_events_from_responses_output(
        &Value::Array(output_items),
        response.get("usage"),
    );
    record_completed_turn(
        state,
        CompletedTurnRecord {
            identity_id: access.identity_id.clone(),
            activity: activity_insert(
                access,
                provider,
                model,
                "responses",
                "success",
                false,
                started_at,
            ),
            session,
            request_events,
            response_events,
            response_state,
            started_at: started_at_wall,
            finished_at: Utc::now(),
        },
    )
    .await?;

    Ok(Json(response).into_response())
}

fn policy_reply(payload: &Value, input_items: &[Value]) -> PolicyReply {
    let current = latest_responses_user_text(payload);
    if !current.is_empty() {
        return reply_for(&current);
    }
    let text = input_items
        .iter()
        .rev()
        .find(|item| super::is_responses_user_item(item))
        .map(|item| {
            item.get("content")
                .map_or_else(|| super::content_text(item), super::content_text)
        })
        .unwrap_or_default();
    reply_for(&text)
}

fn activity_insert(
    access: &CurrentProtocolAccess,
    provider: &ProviderConfig,
    model: &str,
    protocol: &str,
    status: &str,
    is_streaming: bool,
    started_at: Instant,
) -> ActivityInsert {
    ActivityInsert {
        protocol_in: protocol.to_string(),
        protocol_out: protocol.to_string(),
        protocol_upstream: "builtin".to_string(),
        endpoint_name: access.endpoint_name.clone(),
        provider_id: provider.id.clone(),
        provider_name: provider.name.clone(),
        provider_type: provider.provider_type.clone(),
        model_requested: model.to_string(),
        model_upstream: model.to_string(),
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
        latency_ms: started_at.elapsed().as_millis() as i64,
        upstream_latency_ms: None,
        first_token_ms: None,
        tool_call_count: Some(0),
        upstream_request_id: None,
    }
}

use std::time::Instant;

use axum::response::Response;
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::policy_protocol as protocol;
use super::{
    json_response, record_completed, record_stream_response, LifecycleContext, ResponsesExecution,
    StreamResponse,
};
use crate::{
    codec::activity::{
        conversation_events_from_chat_request, conversation_events_from_chat_response,
        conversation_events_from_responses_output, conversation_events_from_responses_request,
    },
    domain::{activity::rollout::SessionContext, registry::ProviderConfig},
    error::AppError,
    service::recording::StreamSession,
    service::response::sources::policy::{reply_for_chat, reply_for_responses},
    store::{recording_journal::ResponseStateRecord, storage::ResponseStateInsert},
    AppState,
};

pub(crate) struct ChatExecution<'a> {
    pub(crate) state: &'a AppState,
    pub(crate) identity_id: &'a str,
    pub(crate) endpoint_name: &'a str,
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
        identity_id,
        endpoint_name,
        payload,
        model,
        provider,
        session,
        is_streaming,
        started_at,
        started_at_wall,
    } = execution;
    let reply = reply_for_chat(payload);
    let request_events = conversation_events_from_chat_request(payload);
    let lifecycle = LifecycleContext {
        state,
        identity_id,
        endpoint_name,
        provider,
        model,
        started_at,
        started_at_wall,
    };

    if is_streaming {
        let (stream, stats) = protocol::chat_stream(&reply, model);
        return record_stream_response(
            &lifecycle,
            StreamResponse {
                protocol: "chat_completions",
                stream,
                stats,
                session,
                request_events,
                response_session: None,
                content_type: "text/event-stream",
                no_cache: false,
            },
        )
        .await;
    }

    let response = protocol::chat_completion(&reply, model);
    let response_events = conversation_events_from_chat_response(&response);
    record_completed(
        &lifecycle,
        "chat_completions",
        session,
        request_events,
        response_events,
        None,
    )
    .await?;

    Ok(json_response(response))
}

pub(crate) async fn execute_responses(
    execution: ResponsesExecution<'_>,
) -> Result<Response, AppError> {
    let ResponsesExecution {
        state,
        identity_id,
        endpoint_name,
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
    let reply = reply_for_responses(payload, input_items);
    let request_events = conversation_events_from_responses_request(payload, input_items);
    let lifecycle = LifecycleContext {
        state,
        identity_id,
        endpoint_name,
        provider,
        model,
        started_at,
        started_at_wall,
    };

    if is_streaming {
        let (stream, stats) = protocol::responses_stream(&reply, model, response_id);
        let response_session = store.then(|| StreamSession {
            previous_response_id: previous_response_id.map(str::to_string),
            conversation_id: conversation_id.to_string(),
            provider_id: provider.id.clone(),
            model: model.to_string(),
            request_items: input_items.to_vec(),
            response_id: response_id.to_string(),
        });
        return record_stream_response(
            &lifecycle,
            StreamResponse {
                protocol: "responses",
                stream,
                stats,
                session,
                request_events,
                response_session,
                content_type: "text/event-stream; charset=utf-8",
                no_cache: false,
            },
        )
        .await;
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
            identity_id,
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
    record_completed(
        &lifecycle,
        "responses",
        session,
        request_events,
        response_events,
        response_state,
    )
    .await?;

    Ok(json_response(response))
}

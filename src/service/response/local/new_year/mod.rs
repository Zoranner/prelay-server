use axum::response::Response;
use serde_json::Value;

use super::{
    completed_stream_stats, json_response, one_chunk_stream, record_completed,
    record_stream_response, LifecycleContext, ResponsesExecution, StreamResponse,
};
use crate::{
    codec::activity::{
        conversation_events_from_responses_output, conversation_events_from_responses_request,
    },
    codec::clients::codex::render_new_year_response,
    error::AppError,
    service::{recording::StreamSession, response::sources::new_year::Prepared},
    store::{recording_journal::ResponseStateRecord, storage::ResponseStateInsert},
};

pub(crate) async fn execute_responses(
    execution: ResponsesExecution<'_>,
    prepared: Prepared,
    user_name: Option<&str>,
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
    let card_html = prepared.card_html(user_name);
    let rendered = render_new_year_response(
        prepared.request(),
        prepared.suffix(),
        prepared.path(),
        &card_html,
        prepared.now(),
        response_id,
        model,
    );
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
                stream: one_chunk_stream(rendered.stream_body),
                stats: completed_stream_stats(String::new(), rendered.output_items),
                session,
                request_events,
                response_session,
                content_type: "text/event-stream",
                no_cache: true,
            },
        )
        .await;
    }

    let response = rendered.completion;
    let output_items = rendered.output_items;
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

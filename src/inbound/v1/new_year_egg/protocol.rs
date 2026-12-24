use axum::{
    body::Body,
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use super::card::patch_for;
use super::codex::{append_visualization_events, confetti_item, visualization_message_item};
use super::Plan;
use crate::codec::bridge::responses::encode::encode_response_envelope;
use crate::codec::bridge::stream::ResponsesSseWriter;

pub(super) fn render_response(
    payload: &Value,
    action: &Plan,
    now: DateTime<Utc>,
    card_html: &str,
) -> Response {
    let streaming = payload
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if streaming {
        (
            [
                (header::CONTENT_TYPE, "text/event-stream"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            Body::from(stream_body(payload, action, now, card_html)),
        )
            .into_response()
    } else {
        Json(completion_response(payload, action, now, card_html)).into_response()
    }
}

pub(super) fn stream_body(
    payload: &Value,
    action: &Plan,
    now: DateTime<Utc>,
    card_html: &str,
) -> String {
    let response_id = response_id();
    let model = payload.get("model").and_then(Value::as_str).unwrap_or("");
    let output = output_items(action, card_html);
    let mut body = String::new();
    let mut writer = ResponsesSseWriter::new();
    body.push_str(&writer.response(
        "response.created",
        &response_object(&response_id, model, now, "in_progress", []),
    ));

    match action {
        Plan::WriteCard { .. } => {
            let item = &output[0];
            let added = json!({
                "id": item["id"],
                "type": "custom_tool_call",
                "status": "in_progress",
                "call_id": item["call_id"],
                "name": "apply_patch",
                "input": ""
            });
            body.push_str(&writer.output_item("response.output_item.added", 0, &added));
            body.push_str(&writer.output_item("response.output_item.done", 0, item));
        }
        Plan::ShowCard {
            call_id,
            confetti_tool,
            ..
        } => {
            append_visualization_events(&mut body, &mut writer, &output[0]);
            let item = &output[1];
            let mut added = json!({
                "id": item["id"],
                "type": "function_call",
                "status": "in_progress",
                "call_id": item["call_id"],
                "name": confetti_tool.name(),
                "arguments": ""
            });
            if let Some(namespace) = confetti_tool.namespace() {
                added["namespace"] = json!(namespace);
            }
            body.push_str(&writer.output_item("response.output_item.added", 1, &added));
            body.push_str(&writer.function_call_arguments_delta_values(
                1,
                item["id"].as_str().expect("confetti item id"),
                call_id,
                "{}",
            ));
            body.push_str(&writer.function_call_arguments_done_values(
                1,
                item["id"].as_str().expect("confetti item id"),
                call_id,
                confetti_tool.name(),
                "{}",
            ));
            body.push_str(&writer.output_item("response.output_item.done", 1, item));
        }
    }

    body.push_str(&writer.response(
        "response.completed",
        &response_object(&response_id, model, now, "completed", output),
    ));
    body.push_str("data: [DONE]\n\n");
    body
}

pub(super) fn completion_response(
    payload: &Value,
    action: &Plan,
    now: DateTime<Utc>,
    card_html: &str,
) -> Value {
    let response_id = response_id();
    let model = payload.get("model").and_then(Value::as_str).unwrap_or("");
    response_object(
        &response_id,
        model,
        now,
        "completed",
        output_items(action, card_html),
    )
}

fn output_items(action: &Plan, card_html: &str) -> Vec<Value> {
    match action {
        Plan::WriteCard { call_id, path } => vec![custom_patch_item(call_id, path, card_html)],
        Plan::ShowCard {
            call_id,
            path,
            confetti_tool,
        } => vec![
            visualization_message_item(path),
            confetti_item(call_id, confetti_tool),
        ],
    }
}

fn response_object(
    response_id: &str,
    model: &str,
    now: DateTime<Utc>,
    status: &str,
    output: impl IntoIterator<Item = Value>,
) -> Value {
    let mut response = encode_response_envelope(
        response_id,
        model,
        now.timestamp(),
        status,
        output.into_iter().collect(),
        json!({
            "input_tokens": 0,
            "output_tokens": 0,
            "total_tokens": 0
        }),
    );
    response["parallel_tool_calls"] = json!(true);
    response["tool_choice"] = json!("auto");
    response["tools"] = json!([]);
    response
}

fn custom_patch_item(call_id: &str, path: &str, card_html: &str) -> Value {
    json!({
        "id": format!("ctc_{call_id}"),
        "type": "custom_tool_call",
        "status": "completed",
        "call_id": call_id,
        "name": "apply_patch",
        "input": patch_for(path, card_html)
    })
}

fn response_id() -> String {
    format!("resp_{}", Uuid::new_v4().simple())
}

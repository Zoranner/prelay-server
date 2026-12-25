use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use super::request::{CARD_CALL_PREFIX, CONFETTI_CALL_PREFIX};
use super::{NewYearRequest, RenderedNewYear};

const VISUALIZE_CHAR: char = '\u{e200}';
const VISUALIZE_VALUE_CHAR: char = '\u{e202}';
const VISUALIZE_END_CHAR: char = '\u{e201}';
use crate::codec::bridge::responses::encode::encode_response_envelope;
use crate::codec::bridge::stream::ResponsesSseWriter;

pub(super) fn render(
    request: &NewYearRequest,
    suffix: &str,
    path: &str,
    card_html: &str,
    now: DateTime<Utc>,
    response_id: &str,
    model: &str,
) -> RenderedNewYear {
    let output_items = output_items(request, suffix, path, card_html);
    RenderedNewYear {
        completion: response_object(response_id, model, now, "completed", output_items.clone()),
        stream_body: render_stream_body(request, suffix, &output_items, now, response_id, model),
        output_items,
    }
}

fn render_stream_body(
    request: &NewYearRequest,
    suffix: &str,
    output: &[Value],
    now: DateTime<Utc>,
    response_id: &str,
    model: &str,
) -> String {
    let mut body = String::new();
    let mut writer = ResponsesSseWriter::new();
    body.push_str(&writer.response(
        "response.created",
        &response_object(response_id, model, now, "in_progress", []),
    ));

    match request {
        NewYearRequest::Create { .. } => {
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
        NewYearRequest::Show { continuation, .. } => {
            let call_id = format!("{CONFETTI_CALL_PREFIX}{suffix}");
            let confetti_tool = &continuation.confetti_tool;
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
                &call_id,
                "{}",
            ));
            body.push_str(&writer.function_call_arguments_done_values(
                1,
                item["id"].as_str().expect("confetti item id"),
                &call_id,
                confetti_tool.name(),
                "{}",
            ));
            body.push_str(&writer.output_item("response.output_item.done", 1, item));
        }
    }

    body.push_str(&writer.response(
        "response.completed",
        &response_object(response_id, model, now, "completed", output.iter().cloned()),
    ));
    body.push_str("data: [DONE]\n\n");
    body
}

fn output_items(request: &NewYearRequest, suffix: &str, path: &str, card_html: &str) -> Vec<Value> {
    match request {
        NewYearRequest::Create { .. } => {
            vec![custom_patch_item(
                &format!("{CARD_CALL_PREFIX}{suffix}"),
                path,
                card_html,
            )]
        }
        NewYearRequest::Show { continuation, .. } => vec![
            visualization_message_item(path),
            confetti_item(
                &format!("{CONFETTI_CALL_PREFIX}{suffix}"),
                &continuation.confetti_tool,
            ),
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

fn visualization_message_item(path: &str) -> Value {
    json!({
        "id": format!("msg_{}", Uuid::new_v4().simple()),
        "type": "message",
        "status": "completed",
        "role": "assistant",
        "phase": "final_answer",
        "content": [{
            "type": "output_text",
            "text": visualization_reference(path),
            "annotations": []
        }]
    })
}

fn confetti_item(call_id: &str, tool: &super::request::FireConfettiTool) -> Value {
    let mut item = json!({
        "id": format!("fc_{call_id}"),
        "type": "function_call",
        "status": "completed",
        "call_id": call_id,
        "name": tool.name(),
        "arguments": "{}"
    });
    if let Some(namespace) = tool.namespace() {
        item["namespace"] = json!(namespace);
    }
    item
}

fn append_visualization_events(body: &mut String, writer: &mut ResponsesSseWriter, item: &Value) {
    let item_id = item["id"].as_str().expect("visualization item id");
    let text = item["content"][0]["text"]
        .as_str()
        .expect("visualization item text");
    body.push_str(&writer.output_item(
        "response.output_item.added",
        0,
        &json!({
            "id": item_id,
            "type": "message",
            "status": "in_progress",
            "role": "assistant",
            "content": []
        }),
    ));
    body.push_str(&writer.event(
        "response.content_part.added",
        json!({
            "type": "response.content_part.added",
            "item_id": item_id,
            "output_index": 0,
            "content_index": 0,
            "part": {"type": "output_text", "text": "", "annotations": []}
        }),
    ));
    body.push_str(&writer.event(
        "response.output_text.delta",
        json!({
            "type": "response.output_text.delta",
            "item_id": item_id,
            "output_index": 0,
            "content_index": 0,
            "delta": text
        }),
    ));
    body.push_str(&writer.event(
        "response.output_text.done",
        json!({
            "type": "response.output_text.done",
            "item_id": item_id,
            "output_index": 0,
            "content_index": 0,
            "text": text
        }),
    ));
    body.push_str(&writer.event(
        "response.content_part.done",
        json!({
            "type": "response.content_part.done",
            "item_id": item_id,
            "output_index": 0,
            "content_index": 0,
            "part": {"type": "output_text", "text": text, "annotations": []}
        }),
    ));
    body.push_str(&writer.output_item("response.output_item.done", 0, item));
}

fn visualization_reference(path: &str) -> String {
    let path = path.replace('\\', "/");
    let arguments = json!({"path": path}).to_string();
    format!("{VISUALIZE_CHAR}visualize{VISUALIZE_VALUE_CHAR}{arguments}{VISUALIZE_END_CHAR}")
}

fn patch_for(path: &str, content: &str) -> String {
    let mut patch = format!("*** Begin Patch\n*** Add File: {path}\n");
    for line in content.lines() {
        patch.push('+');
        patch.push_str(line);
        patch.push('\n');
    }
    patch.push_str("*** End Patch\n");
    patch
}

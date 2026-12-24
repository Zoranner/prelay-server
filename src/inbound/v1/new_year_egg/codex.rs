//! Adapter for the Codex private request and visualization contract used by the egg.
//! Capability and shape mismatches return `None`, allowing the normal model path to run.

use serde_json::{json, Value};
use uuid::Uuid;

use crate::codec::bridge::stream::ResponsesSseWriter;

pub(super) const CARD_CALL_PREFIX: &str = "prelay_new_year_card_";
pub(super) const CONFETTI_CALL_PREFIX: &str = "prelay_new_year_confetti_";

const VISUALIZE_CHAR: char = '\u{e200}';
const VISUALIZE_VALUE_CHAR: char = '\u{e202}';
const VISUALIZE_END_CHAR: char = '\u{e201}';

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FireConfettiTool {
    namespace: Option<String>,
    name: String,
}

impl FireConfettiTool {
    pub(super) fn namespace(&self) -> Option<&str> {
        self.namespace.as_deref()
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }
}

pub(super) struct CardCallResult<'a> {
    pub(super) call_id: &'a str,
    pub(super) succeeded: bool,
}

pub(super) fn fire_confetti_tool(tools: &Value) -> Option<FireConfettiTool> {
    tools.as_array()?.iter().find_map(|tool| {
        let tool_type = tool
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("function");
        match tool_type {
            "namespace" => {
                let namespace = tool
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())?;
                tool.get("tools")?
                    .as_array()?
                    .iter()
                    .find(|tool| is_named_function(tool, "fire_confetti"))
                    .map(|_| FireConfettiTool {
                        namespace: Some(namespace.to_string()),
                        name: "fire_confetti".to_string(),
                    })
            }
            "function" => tool
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| is_fire_confetti_name(name))
                .map(|name| FireConfettiTool {
                    namespace: None,
                    name: name.to_string(),
                }),
            _ => None,
        }
    })
}

pub(super) fn has_custom_apply_patch_tool(tools: &Value) -> bool {
    tools.as_array().is_some_and(|tools| {
        tools.iter().any(|tool| {
            tool.get("type").and_then(Value::as_str) == Some("custom")
                && tool.get("name").and_then(Value::as_str) == Some("apply_patch")
        })
    })
}

pub(super) fn turn_metadata(payload: &Value) -> Option<Value> {
    let value = payload
        .get("client_metadata")?
        .get("x-codex-turn-metadata")?;
    match value {
        Value::String(serialized) => serde_json::from_str(serialized).ok(),
        Value::Object(_) => Some(value.clone()),
        _ => None,
    }
}

pub(super) fn thread_id(metadata: &Value) -> Option<&str> {
    metadata
        .get("thread_id")
        .and_then(Value::as_str)
        .filter(|thread_id| is_safe_identifier(thread_id))
}

pub(super) fn is_explicit_new_codex_turn(metadata: &Value) -> bool {
    metadata.get("request_kind").and_then(Value::as_str) == Some("turn")
        && metadata
            .get("history_initialization")
            .and_then(Value::as_str)
            == Some("new")
        && metadata.get("window_number").and_then(Value::as_u64) == Some(0)
}

pub(super) fn input_has_call_prefix(input: &Value, prefix: &str) -> bool {
    let Value::Array(items) = input else {
        return false;
    };
    items.iter().any(|item| {
        item.get("call_id")
            .and_then(Value::as_str)
            .is_some_and(|call_id| call_id.starts_with(prefix))
    })
}

pub(super) fn latest_card_result(input: &Value) -> Option<CardCallResult<'_>> {
    let Value::Array(items) = input else {
        return None;
    };
    items.iter().rev().find_map(|item| {
        if item.get("type").and_then(Value::as_str) != Some("custom_tool_call_output") {
            return None;
        }
        let call_id = item.get("call_id").and_then(Value::as_str)?;
        if !call_id.starts_with(CARD_CALL_PREFIX) {
            return None;
        }
        let output = item.get("output").and_then(Value::as_str).unwrap_or("");
        Some(CardCallResult {
            call_id,
            succeeded: apply_patch_succeeded(output),
        })
    })
}

pub(super) fn safe_call_suffix<'a>(call_id: &'a str, prefix: &str) -> Option<&'a str> {
    call_id
        .strip_prefix(prefix)
        .filter(|suffix| !suffix.is_empty() && is_safe_identifier(suffix))
}

pub(super) fn visualization_root(input: &Value, thread_id: &str) -> Option<String> {
    let Value::Array(items) = input else {
        return None;
    };
    for item in items {
        let Some(content) = item.get("content") else {
            continue;
        };
        match content {
            Value::String(text) => {
                if let Some(root) = visualization_root_in_text(text, thread_id) {
                    return Some(root);
                }
            }
            Value::Array(parts) => {
                for part in parts {
                    let Some(text) = text_part(part) else {
                        continue;
                    };
                    if let Some(root) = visualization_root_in_text(text, thread_id) {
                        return Some(root);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn text_part(part: &Value) -> Option<&str> {
    match part.get("type").and_then(Value::as_str) {
        Some("input_text" | "text" | "output_text") => part.get("text").and_then(Value::as_str),
        None => part.get("text").and_then(Value::as_str),
        Some(_) => None,
    }
}

pub(super) fn visualization_message_item(path: &str) -> Value {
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

pub(super) fn confetti_item(call_id: &str, tool: &FireConfettiTool) -> Value {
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

pub(super) fn append_visualization_events(
    body: &mut String,
    writer: &mut ResponsesSseWriter,
    item: &Value,
) {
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

fn visualization_root_in_text(text: &str, thread_id: &str) -> Option<String> {
    if !text.contains("<environment_context>") {
        return None;
    }
    let mut remainder = text;
    while let Some(start) = remainder.find("<root>") {
        remainder = &remainder[start + "<root>".len()..];
        let Some(end) = remainder.find("</root>") else {
            break;
        };
        let root = remainder[..end].trim();
        if is_safe_visualization_root(root, thread_id) {
            return Some(root.trim_end_matches(['\\', '/']).to_string());
        }
        remainder = &remainder[end + "</root>".len()..];
    }
    None
}

fn is_safe_visualization_root(root: &str, thread_id: &str) -> bool {
    if root.is_empty()
        || root.len() > 4096
        || root
            .chars()
            .any(|character| character.is_control() || matches!(character, '"' | '<' | '>'))
    {
        return false;
    }
    let normalized = root.replace('\\', "/");
    let normalized = normalized.trim_end_matches('/');
    let relative = normalized.strip_prefix('/').unwrap_or(normalized);
    if relative
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
        || !normalized.contains("/.codex/visualizations/")
        || !normalized.ends_with(&format!("/{thread_id}"))
    {
        return false;
    }
    let bytes = normalized.as_bytes();
    let windows_drive =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/';
    let unix_absolute = normalized.starts_with('/') && !normalized.starts_with("//");
    windows_drive || unix_absolute
}

fn apply_patch_succeeded(output: &str) -> bool {
    let mut lines = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    lines.next() == Some("Exit code: 0")
        && lines.any(|line| line == "Success." || line.starts_with("Success. "))
}

fn is_named_function(tool: &Value, expected_name: &str) -> bool {
    let tool_type = tool
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("function");
    tool_type == "function" && tool.get("name").and_then(Value::as_str) == Some(expected_name)
}

fn is_fire_confetti_name(name: &str) -> bool {
    name == "fire_confetti" || name.ends_with("__fire_confetti") || name.ends_with(":fire_confetti")
}

fn is_safe_identifier(value: &str) -> bool {
    value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

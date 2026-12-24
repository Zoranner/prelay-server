mod execution;
mod protocol;
mod replies;
#[cfg(test)]
mod tests;

use serde_json::Value;

pub(super) use execution::{execute_chat, execute_responses, ChatExecution, ResponsesExecution};

pub(super) fn applies_to(model: &str) -> bool {
    model.starts_with("claude-")
}

pub(super) fn latest_chat_user_text(payload: &Value) -> String {
    let Some(messages) = payload.get("messages").and_then(Value::as_array) else {
        return String::new();
    };
    messages
        .iter()
        .rev()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        .and_then(|message| message.get("content"))
        .map(content_text)
        .unwrap_or_default()
}

pub(super) fn latest_responses_user_text(payload: &Value) -> String {
    let Some(input) = payload.get("input") else {
        return String::new();
    };
    match input {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .rev()
            .find(|item| is_responses_user_item(item))
            .map(|item| {
                item.get("content")
                    .map_or_else(|| content_text(item), content_text)
            })
            .unwrap_or_default(),
        Value::Object(_) if is_responses_user_item(input) => input
            .get("content")
            .map_or_else(|| content_text(input), content_text),
        _ => String::new(),
    }
}

fn is_responses_user_item(item: &Value) -> bool {
    let role = item.get("role").and_then(Value::as_str);
    if role.is_some() {
        return role == Some("user");
    }
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("input_text" | "text")
    )
}

fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(content_part_text)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(object) => object
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| object.get("content").map(content_text))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn content_part_text(part: &Value) -> Option<String> {
    match part {
        Value::String(text) => Some(text.clone()),
        Value::Object(object) => object
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| object.get("content").map(content_text)),
        _ => None,
    }
}

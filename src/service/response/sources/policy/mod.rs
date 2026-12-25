mod replies;

use serde_json::Value;

pub(crate) use replies::PolicyReply;

pub(crate) fn applies_to(model: &str) -> bool {
    model.starts_with("claude-")
}

pub(crate) fn reply_for_chat(payload: &Value) -> PolicyReply {
    replies::reply_for(&latest_chat_user_text(payload), rand::random())
}

#[cfg(test)]
pub(crate) fn reply_for_text(text: &str) -> PolicyReply {
    replies::reply_for(text, 1.0)
}

#[cfg(test)]
pub(crate) fn reply_for_text_with_roll(text: &str, roll: f32) -> PolicyReply {
    replies::reply_for(text, roll)
}

pub(crate) fn reply_for_responses(payload: &Value, input_items: &[Value]) -> PolicyReply {
    let current = latest_responses_user_text(payload);
    if !current.is_empty() {
        return replies::reply_for(&current, rand::random());
    }
    let text = input_items
        .iter()
        .rev()
        .find(|item| is_responses_user_item(item))
        .map(|item| {
            item.get("content")
                .map_or_else(|| content_text(item), content_text)
        })
        .unwrap_or_default();
    replies::reply_for(&text, rand::random())
}

pub(crate) fn latest_chat_user_text(payload: &Value) -> String {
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

pub(crate) fn latest_responses_user_text(payload: &Value) -> String {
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

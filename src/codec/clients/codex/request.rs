use serde_json::Value;

use super::new_year_records::{card_call_suffix, is_confetti_call_id};
use super::{CardContinuation, NewYearRequest};

const TEST_MARKER: &str = "<!-- PRELAY_NEW_YEAR_EGG -->";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FireConfettiTool {
    namespace: Option<String>,
    name: String,
}

impl FireConfettiTool {
    pub(crate) fn namespace(&self) -> Option<&str> {
        self.namespace.as_deref()
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

struct CardCallResult<'a> {
    call_id: &'a str,
    succeeded: bool,
    index: usize,
}

pub(super) fn inspect(payload: &Value) -> Option<NewYearRequest> {
    let tools = payload.get("tools")?;
    let confetti_tool = fire_confetti_tool(tools)?;
    let input = payload.get("input")?;
    if input_has_confetti_call(input) {
        return None;
    }
    let metadata = turn_metadata(payload);
    let thread_id = thread_id(metadata.as_ref()?)?;
    let visualization_root = visualization_root(input, thread_id)?;

    if input_has_card_call(input) {
        let result = latest_card_result(input)?;
        if !result.succeeded {
            return None;
        }
        if input
            .as_array()
            .is_some_and(|items| items.iter().skip(result.index + 1).any(is_user_message))
        {
            return None;
        }
        let suffix = card_call_suffix(result.call_id)?.to_string();
        return Some(NewYearRequest::Show {
            visualization_root,
            suffix,
            continuation: CardContinuation { confetti_tool },
        });
    }

    if !is_explicit_new_codex_turn(metadata.as_ref()?) || !has_custom_apply_patch_tool(tools) {
        return None;
    }
    Some(NewYearRequest::Create {
        visualization_root,
        test_marker: user_request_contains_test_marker(input),
    })
}

fn user_request_contains_test_marker(input: &Value) -> bool {
    input.as_array().is_some_and(|items| {
        items.iter().rev().any(|item| {
            item.get("role").and_then(Value::as_str) == Some("user")
                && item.get("content").is_some_and(content_contains_marker)
        })
    })
}

fn content_contains_marker(content: &Value) -> bool {
    match content {
        Value::String(text) => text.contains(TEST_MARKER),
        Value::Array(parts) => parts
            .iter()
            .filter_map(text_part)
            .any(|text| text.contains(TEST_MARKER)),
        _ => false,
    }
}

pub(crate) fn fire_confetti_tool(tools: &Value) -> Option<FireConfettiTool> {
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

fn has_custom_apply_patch_tool(tools: &Value) -> bool {
    tools.as_array().is_some_and(|tools| {
        tools.iter().any(|tool| {
            tool.get("type").and_then(Value::as_str) == Some("custom")
                && tool.get("name").and_then(Value::as_str) == Some("apply_patch")
        })
    })
}

fn turn_metadata(payload: &Value) -> Option<Value> {
    let value = payload
        .get("client_metadata")?
        .get("x-codex-turn-metadata")?;
    match value {
        Value::String(serialized) => serde_json::from_str(serialized).ok(),
        Value::Object(_) => Some(value.clone()),
        _ => None,
    }
}

fn thread_id(metadata: &Value) -> Option<&str> {
    metadata
        .get("thread_id")
        .and_then(Value::as_str)
        .filter(|thread_id| is_safe_identifier(thread_id))
}

fn is_explicit_new_codex_turn(metadata: &Value) -> bool {
    metadata.get("request_kind").and_then(Value::as_str) == Some("turn")
        && metadata
            .get("history_initialization")
            .and_then(Value::as_str)
            == Some("new")
        && metadata.get("window_number").and_then(Value::as_u64) == Some(0)
}

fn input_has_card_call(input: &Value) -> bool {
    let Value::Array(items) = input else {
        return false;
    };
    items.iter().any(|item| {
        item.get("call_id")
            .and_then(Value::as_str)
            .is_some_and(|call_id| card_call_suffix(call_id).is_some())
    })
}

fn input_has_confetti_call(input: &Value) -> bool {
    let Value::Array(items) = input else {
        return false;
    };
    items.iter().any(|item| {
        item.get("call_id")
            .and_then(Value::as_str)
            .is_some_and(is_confetti_call_id)
    })
}

fn latest_card_result(input: &Value) -> Option<CardCallResult<'_>> {
    let Value::Array(items) = input else {
        return None;
    };
    items.iter().enumerate().rev().find_map(|(index, item)| {
        if item.get("type").and_then(Value::as_str) != Some("custom_tool_call_output") {
            return None;
        }
        let call_id = item.get("call_id").and_then(Value::as_str)?;
        card_call_suffix(call_id)?;
        let output = item.get("output").and_then(Value::as_str).unwrap_or("");
        Some(CardCallResult {
            call_id,
            succeeded: apply_patch_succeeded(output),
            index,
        })
    })
}

fn is_user_message(item: &Value) -> bool {
    item.get("role").and_then(Value::as_str) == Some("user")
}

fn visualization_root(input: &Value, thread_id: &str) -> Option<String> {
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

fn is_safe_identifier(value: &str) -> bool {
    value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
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

use serde_json::Value;

use super::{estimate_tokens, OutputProtocol};
use crate::codec::internal::{InternalContentPart, InternalOutputItem, InternalResponse};

pub(super) fn output_tokens_from_json(bytes: &[u8], protocol: OutputProtocol) -> u64 {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return 0;
    };
    if let Some(tokens) = usage_output_tokens(&value) {
        return tokens;
    }

    match protocol {
        OutputProtocol::ChatCompletions => {
            crate::codec::providers::chat_completions::decode_chat_response(value.clone())
                .map(|response| count_internal_response(&response))
                .unwrap_or_else(|_| count_chat_json(&value))
        }
        OutputProtocol::Responses => {
            crate::codec::providers::responses::decode_responses_response(value.clone())
                .map(|response| count_internal_response(&response))
                .unwrap_or_else(|_| count_responses_json(&value))
        }
    }
}

fn usage_output_tokens(value: &Value) -> Option<u64> {
    value
        .get("usage")
        .and_then(|usage| {
            usage
                .get("output_tokens")
                .or_else(|| usage.get("completion_tokens"))
        })
        .and_then(Value::as_u64)
}

fn count_internal_response(response: &InternalResponse) -> u64 {
    if let Some(tokens) = response
        .usage
        .as_ref()
        .and_then(|usage| usage.output_tokens)
        .and_then(|tokens| u64::try_from(tokens).ok())
    {
        return tokens;
    }

    response
        .output
        .iter()
        .map(|item| match item {
            InternalOutputItem::Message { content, .. } => content
                .iter()
                .filter_map(|part| match part {
                    InternalContentPart::Text(text) => Some(estimate_tokens(text)),
                    InternalContentPart::Image(_) => None,
                })
                .sum(),
            InternalOutputItem::FunctionToolCall {
                arguments,
                reasoning_content,
                ..
            } => {
                estimate_tokens(arguments)
                    + reasoning_content
                        .as_deref()
                        .map(estimate_tokens)
                        .unwrap_or_default()
            }
        })
        .sum()
}

fn count_chat_json(value: &Value) -> u64 {
    value
        .get("choices")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|choice| {
            let message = choice.get("message");
            let content = message
                .and_then(|message| message.get("content"))
                .map(count_content)
                .unwrap_or_default();
            let reasoning = message
                .and_then(|message| message.get("reasoning_content"))
                .and_then(Value::as_str)
                .map(estimate_tokens)
                .unwrap_or_default();
            let tool_arguments = message
                .and_then(|message| message.get("tool_calls"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|call| call.pointer("/function/arguments").and_then(Value::as_str))
                .map(estimate_tokens)
                .sum::<u64>();
            content + reasoning + tool_arguments
        })
        .sum()
}

fn count_responses_json(value: &Value) -> u64 {
    value
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| {
            let content = item.get("content").map(count_content).unwrap_or_default();
            let arguments = item
                .get("arguments")
                .and_then(Value::as_str)
                .map(estimate_tokens)
                .unwrap_or_default();
            let summary = item.get("summary").map(count_content).unwrap_or_default();
            content + arguments + summary
        })
        .sum()
}

fn count_content(value: &Value) -> u64 {
    match value {
        Value::String(text) => estimate_tokens(text),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .map(estimate_tokens)
            .sum(),
        _ => 0,
    }
}

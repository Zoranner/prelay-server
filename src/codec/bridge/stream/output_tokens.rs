use serde_json::Value;

use super::{responses_sse_events, InternalStreamEvent};
use crate::codec::providers::spec::UpstreamProtocol;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct OutputToolCallKey {
    choice_index: usize,
    tool_index: usize,
}

impl OutputToolCallKey {
    fn new(choice_index: usize, tool_index: usize) -> Self {
        Self {
            choice_index,
            tool_index,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OutputTokenEvent {
    Delta(u64),
    ToolCallDelta { key: OutputToolCallKey, tokens: u64 },
    ToolCallDone { key: OutputToolCallKey, tokens: u64 },
    Usage(u64),
}

pub(crate) fn output_token_events_from_sse(
    frame: &[u8],
    protocol: UpstreamProtocol,
) -> Vec<OutputTokenEvent> {
    let text = String::from_utf8_lossy(frame);
    let mut event_name = None;
    let mut data_lines = Vec::new();

    for line in text.lines() {
        if let Some(event) = line.strip_prefix("event:") {
            event_name = Some(event.strip_prefix(' ').unwrap_or(event).to_string());
        } else if let Some(data) = line.strip_prefix("data:") {
            data_lines.push(data.strip_prefix(' ').unwrap_or(data).to_string());
        }
    }

    if data_lines.is_empty() {
        return Vec::new();
    }
    let data = data_lines.join("\n");
    if data.trim() == "[DONE]" {
        return Vec::new();
    }

    match protocol {
        UpstreamProtocol::ChatCompletions => chat_sse_output_events(&data),
        UpstreamProtocol::Responses => response_sse_output_events(event_name.as_deref(), &data),
        UpstreamProtocol::ImageGenerations => Vec::new(),
    }
}

fn chat_sse_output_events(data: &str) -> Vec<OutputTokenEvent> {
    let Ok(value) = serde_json::from_str::<Value>(data) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    if let Some(output_tokens) = usage_output_tokens(&value) {
        events.push(OutputTokenEvent::Usage(output_tokens));
    }

    let choices = value
        .get("choices")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    for (choice_index, choice) in choices.enumerate() {
        let Some(delta) = choice.get("delta") else {
            continue;
        };
        let mut delta_tokens = 0u64;
        for field in ["content", "refusal"] {
            delta_tokens = delta_tokens
                .saturating_add(delta.get(field).map(count_content).unwrap_or_default());
        }
        if let Some(reasoning) = delta
            .get("reasoning_content")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            delta_tokens = delta_tokens.saturating_add(estimate_tokens(reasoning));
        }
        if delta_tokens > 0 {
            events.push(OutputTokenEvent::Delta(delta_tokens));
        }

        if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for (tool_index, tool_call) in tool_calls.iter().enumerate() {
                if let Some(tokens) = tool_call
                    .pointer("/function/arguments")
                    .and_then(Value::as_str)
                    .map(estimate_tokens)
                    .filter(|tokens| *tokens > 0)
                {
                    events.push(OutputTokenEvent::ToolCallDelta {
                        key: OutputToolCallKey::new(choice_index, tool_index),
                        tokens,
                    });
                }
            }
        }
        if let Some(tokens) = delta
            .pointer("/function_call/arguments")
            .and_then(Value::as_str)
            .map(estimate_tokens)
            .filter(|tokens| *tokens > 0)
        {
            events.push(OutputTokenEvent::ToolCallDelta {
                key: OutputToolCallKey::new(choice_index, 0),
                tokens,
            });
        }
    }
    events
}

fn response_sse_output_events(event_name: Option<&str>, data: &str) -> Vec<OutputTokenEvent> {
    responses_sse_events(event_name, data)
        .into_iter()
        .filter_map(|event| match event {
            InternalStreamEvent::TextDelta(text) | InternalStreamEvent::ReasoningDelta(text) => {
                let tokens = estimate_tokens(&text);
                (tokens > 0).then_some(OutputTokenEvent::Delta(tokens))
            }
            InternalStreamEvent::ToolCallDelta {
                index,
                arguments: Some(arguments),
                ..
            } if !arguments.is_empty() => Some(OutputTokenEvent::ToolCallDelta {
                key: OutputToolCallKey::new(0, index),
                tokens: estimate_tokens(&arguments),
            }),
            InternalStreamEvent::ToolCallDone {
                index, arguments, ..
            } if !arguments.is_empty() => Some(OutputTokenEvent::ToolCallDone {
                key: OutputToolCallKey::new(0, index),
                tokens: estimate_tokens(&arguments),
            }),
            InternalStreamEvent::Usage(usage) => usage.output_tokens.map(OutputTokenEvent::Usage),
            _ => None,
        })
        .collect()
}

pub(crate) fn output_tokens_from_json(bytes: &[u8], protocol: UpstreamProtocol) -> u64 {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return 0;
    };
    if let Some(tokens) = usage_output_tokens(&value) {
        return tokens;
    }

    match protocol {
        UpstreamProtocol::ChatCompletions => count_chat_json(&value),
        UpstreamProtocol::Responses => count_responses_json(&value),
        UpstreamProtocol::ImageGenerations => 0,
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
            let refusal = message
                .and_then(|message| message.get("refusal"))
                .map(count_content)
                .unwrap_or_default();
            let tool_arguments = message
                .and_then(|message| message.get("tool_calls"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|call| call.pointer("/function/arguments").and_then(Value::as_str))
                .map(estimate_tokens)
                .sum::<u64>();
            let legacy_arguments = message
                .and_then(|message| message.pointer("/function_call/arguments"))
                .and_then(Value::as_str)
                .map(estimate_tokens)
                .unwrap_or_default();
            content + refusal + reasoning + tool_arguments + legacy_arguments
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
            .filter_map(|part| {
                part.as_str().or_else(|| {
                    part.get("text")
                        .or_else(|| part.get("refusal"))
                        .and_then(Value::as_str)
                })
            })
            .map(estimate_tokens)
            .sum(),
        _ => 0,
    }
}

fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut ascii = 0u64;
    let mut non_ascii = 0u64;
    for character in text.chars() {
        if character.is_ascii() {
            ascii = ascii.saturating_add(1);
        } else {
            non_ascii = non_ascii.saturating_add(1);
        }
    }
    ((ascii.saturating_add(3) / 4).saturating_add(non_ascii)).max(1)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn total_delta_tokens(events: &[OutputTokenEvent]) -> u64 {
        events
            .iter()
            .filter_map(|event| match event {
                OutputTokenEvent::Delta(tokens)
                | OutputTokenEvent::ToolCallDelta { tokens, .. }
                | OutputTokenEvent::ToolCallDone { tokens, .. } => Some(*tokens),
                OutputTokenEvent::Usage(_) => None,
            })
            .sum()
    }

    #[test]
    fn chat_sse_extracts_all_choices() {
        let events = output_token_events_from_sse(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}},{\"delta\":{\"content\":\"efgh\"}}]}\n\n",
            UpstreamProtocol::ChatCompletions,
        );

        assert_eq!(total_delta_tokens(&events), 2);
    }

    #[test]
    fn chat_sse_keeps_tool_calls_from_different_choices_distinct() {
        let events = output_token_events_from_sse(
            b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\"abcd\"}}]}},{\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\"efgh\"}}]}}]}\n\n",
            UpstreamProtocol::ChatCompletions,
        );
        let keys = events
            .iter()
            .filter_map(|event| match event {
                OutputTokenEvent::ToolCallDelta { key, .. } => Some(*key),
                _ => None,
            })
            .collect::<HashSet<_>>();

        assert_eq!(keys.len(), 2);
        assert_eq!(total_delta_tokens(&events), 2);
    }

    #[test]
    fn chat_json_counts_all_choices_without_usage() {
        let tokens = output_tokens_from_json(
            br#"{"choices":[{"message":{"content":"abcd"}},{"message":{"content":"efgh"}}]}"#,
            UpstreamProtocol::ChatCompletions,
        );

        assert_eq!(tokens, 2);
    }

    #[test]
    fn chat_json_counts_refusal_parts_without_usage() {
        let tokens = output_tokens_from_json(
            br#"{"choices":[{"message":{"content":[{"type":"refusal","refusal":"abcd"}]}}]}"#,
            UpstreamProtocol::ChatCompletions,
        );

        assert_eq!(tokens, 1);
    }

    #[test]
    fn chat_sse_counts_refusal_parts() {
        let events = output_token_events_from_sse(
            b"data: {\"choices\":[{\"delta\":{\"content\":[{\"type\":\"refusal\",\"refusal\":\"abcd\"}]}}]}\n\n",
            UpstreamProtocol::ChatCompletions,
        );

        assert_eq!(total_delta_tokens(&events), 1);
    }

    #[test]
    fn responses_json_counts_reasoning_without_usage() {
        let tokens = output_tokens_from_json(
            br#"{"output":[{"type":"reasoning","summary":[{"type":"summary_text","text":"abcd"}]}]}"#,
            UpstreamProtocol::Responses,
        );

        assert_eq!(tokens, 1);
    }

    #[test]
    fn responses_sse_extracts_final_usage() {
        let events = output_token_events_from_sse(
            b"event: response.completed\ndata: {\"response\":{\"usage\":{\"output_tokens\":4}}}\n\n",
            UpstreamProtocol::Responses,
        );

        assert_eq!(events, vec![OutputTokenEvent::Usage(4)]);
    }
}

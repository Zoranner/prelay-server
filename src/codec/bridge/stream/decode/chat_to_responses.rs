use std::collections::BTreeMap;

use axum::body::Bytes;
use serde_json::{json, Value};

use super::chat_event::decode_chat_sse_event;
use crate::codec::bridge::stream::{
    events::{ChatToolCallDelta, ChatToolCallState, InternalFinishReason},
    pipeline::{ByteStreamDecoder, SharedStreamStats},
    sse::drain_lines,
    InternalStreamEvent, ResponsesSseWriter, StreamUsage,
};

pub(crate) struct ChatToResponsesSseDecoder {
    line_buffer: Vec<u8>,
    data_lines: Vec<String>,
    tool_calls: BTreeMap<usize, ChatToolCallState>,
    response_id: String,
    completed: bool,
    usage: Option<StreamUsage>,
    finish_reason: Option<InternalFinishReason>,
    stats: Option<SharedStreamStats>,
    writer: ResponsesSseWriter,
}

impl Default for ChatToResponsesSseDecoder {
    fn default() -> Self {
        Self::new("resp_unknown".to_string())
    }
}

impl ChatToResponsesSseDecoder {
    pub(crate) fn new(response_id: String) -> Self {
        Self {
            line_buffer: Vec::new(),
            data_lines: Vec::new(),
            tool_calls: BTreeMap::new(),
            response_id,
            completed: false,
            usage: None,
            finish_reason: None,
            stats: None,
            writer: ResponsesSseWriter::new(),
        }
    }

    fn process_line(&mut self, line: &[u8]) -> Vec<Bytes> {
        if line.is_empty() {
            return self.flush_event();
        }

        let Ok(line) = std::str::from_utf8(line) else {
            return Vec::new();
        };
        let Some(data) = line.strip_prefix("data:") else {
            return Vec::new();
        };
        let data = data.strip_prefix(' ').unwrap_or(data);
        self.data_lines.push(data.to_string());
        Vec::new()
    }

    fn flush_event(&mut self) -> Vec<Bytes> {
        if self.data_lines.is_empty() {
            return Vec::new();
        }

        let data = std::mem::take(&mut self.data_lines).join("\n");
        if self.completed {
            return Vec::new();
        }
        if data.trim() == "[DONE]" {
            self.completed = true;
            return self.finish_response();
        }

        let Some(event) = decode_chat_sse_event(&data) else {
            return Vec::new();
        };

        let mut output = Vec::new();
        for event in event.to_internal_events() {
            if let InternalStreamEvent::Usage(usage) = &event {
                self.usage = Some(usage.clone());
            }
            self.record_internal_event(&event);
            output.extend(self.internal_event_to_responses_sse(event));
        }
        output
    }

    fn internal_event_to_responses_sse(&mut self, event: InternalStreamEvent) -> Vec<Bytes> {
        match event {
            InternalStreamEvent::TextDelta(delta) => {
                vec![Bytes::from(self.writer.output_text_delta(&delta))]
            }
            InternalStreamEvent::ToolCallDelta {
                index,
                id,
                name,
                arguments,
            } => self.tool_call_delta_to_responses_sse(ChatToolCallDelta {
                index,
                id,
                name,
                arguments,
            }),
            InternalStreamEvent::Finished(reason) => {
                self.finish_reason = Some(reason);
                Vec::new()
            }
            InternalStreamEvent::ToolCallDone { .. }
            | InternalStreamEvent::Usage(_)
            | InternalStreamEvent::ReasoningDelta(_) => Vec::new(),
        }
    }

    fn record_internal_event(&self, event: &InternalStreamEvent) {
        let Some(stats) = &self.stats else {
            return;
        };
        if let Ok(mut stats) = stats.lock() {
            stats.record_event(event);
        }
    }

    fn tool_call_delta_to_responses_sse(&mut self, delta: ChatToolCallDelta) -> Vec<Bytes> {
        let state = self.tool_calls.entry(delta.index).or_default();
        let mut output = Vec::new();

        if let Some(id) = delta.id {
            state.id = id;
        }
        if let Some(name) = delta.name {
            state.name = name;
        }

        if !state.added {
            state.added = true;
            output.push(Bytes::from(
                self.writer.function_call_added(delta.index, state),
            ));
        }

        if let Some(arguments) = delta.arguments {
            state.arguments.push_str(&arguments);
            output.push(Bytes::from(self.writer.function_call_arguments_delta(
                delta.index,
                state,
                &arguments,
            )));
        }

        output
    }

    fn finish_response(&mut self) -> Vec<Bytes> {
        let mut output = Vec::new();
        let mut events_to_record = Vec::new();
        for (index, tool_call) in self.tool_calls.iter_mut() {
            if !tool_call.done {
                tool_call.done = true;
                let event = InternalStreamEvent::ToolCallDone {
                    index: *index,
                    id: tool_call.id.clone(),
                    name: tool_call.name.clone(),
                    arguments: tool_call.arguments.clone(),
                };
                events_to_record.push(event.clone());
                output.push(Bytes::from(
                    self.writer.function_call_arguments_done(*index, tool_call),
                ));
                output.push(Bytes::from(
                    self.writer.function_call_done(*index, tool_call),
                ));
            }
        }
        for event in events_to_record {
            self.record_internal_event(&event);
        }
        let usage_event = InternalStreamEvent::Usage(self.usage.clone().unwrap_or_default());
        self.record_internal_event(&usage_event);
        output.extend(self.internal_event_to_responses_sse(usage_event));
        let finished_event =
            InternalStreamEvent::Finished(self.finish_reason.unwrap_or(InternalFinishReason::Stop));
        self.record_internal_event(&finished_event);
        self.record_response_id();
        let response_output = self.response_output_items();
        output.push(Bytes::from(self.writer.completed_with_usage(
            self.usage.as_ref(),
            &self.response_id,
            &response_output,
            true,
        )));
        output
    }

    fn record_response_id(&self) {
        let Some(stats) = &self.stats else {
            return;
        };
        let response_output_items = self.response_output_items();
        if let Ok(mut stats) = stats.lock() {
            stats.upstream_response_id = None;
            stats.response_output_items = response_output_items;
        }
    }

    fn response_output_items(&self) -> Vec<Value> {
        let output_text = self
            .stats
            .as_ref()
            .and_then(|stats| stats.lock().ok())
            .map(|stats| stats.output_text.clone())
            .unwrap_or_default();
        let mut items = Vec::new();
        if !output_text.is_empty() {
            items.push(json!({
                "type": "message",
                "id": "msg_0",
                "status": "completed",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": output_text,
                    "annotations": []
                }]
            }));
        }
        for tool_call in self.tool_calls.values() {
            if tool_call.id.is_empty() || tool_call.name.is_empty() {
                continue;
            }
            items.push(json!({
                "type": "function_call",
                "id": tool_call.id,
                "call_id": tool_call.id,
                "name": tool_call.name,
                "arguments": tool_call.arguments,
                "status": "completed"
            }));
        }
        items
    }
}

impl ByteStreamDecoder for ChatToResponsesSseDecoder {
    fn push_chunk(&mut self, chunk: &[u8]) -> Vec<Bytes> {
        self.line_buffer.extend_from_slice(chunk);
        let mut output = Vec::new();

        for line in drain_lines(&mut self.line_buffer) {
            output.extend(self.process_line(&line));
        }

        output
    }

    fn finish(&mut self) -> Vec<Bytes> {
        let mut output = Vec::new();
        if !self.line_buffer.is_empty() {
            let line = std::mem::take(&mut self.line_buffer);
            output.extend(self.process_line(&line));
            output.extend(self.flush_event());
        }
        // Accept finish_reason for providers that omit [DONE], but never
        // synthesize a completion from a bare EOF.
        if !self.completed && self.finish_reason.is_some() {
            self.completed = true;
            output.extend(self.finish_response());
        }
        output
    }

    fn set_stats(&mut self, stats: SharedStreamStats) {
        self.stats = Some(stats);
    }
}

#[cfg(test)]
#[path = "chat_to_responses_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "chat_to_responses_extra_tests.rs"]
mod extra_tests;

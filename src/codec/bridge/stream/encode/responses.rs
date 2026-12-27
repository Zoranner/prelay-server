#[cfg(test)]
use axum::body::Bytes;
use serde_json::{json, Value};

use super::super::events::ChatToolCallState;
use super::super::events::StreamUsage;

#[cfg(test)]
pub(crate) fn responses_text_delta_sse(delta: &str) -> Bytes {
    Bytes::from(ResponsesSseWriter::new().output_text_delta(delta))
}

#[cfg(test)]
pub(crate) fn responses_completed_sse() -> Bytes {
    Bytes::from(ResponsesSseWriter::new().completed_with_usage(None, "resp_unknown", &[], true))
}

pub(crate) struct ResponsesSseWriter {
    sequence_number: u64,
}

impl ResponsesSseWriter {
    pub(crate) fn new() -> Self {
        Self { sequence_number: 0 }
    }

    pub(crate) fn event(&mut self, event: &str, data: Value) -> String {
        let sequence_number = self.next_sequence_number();
        responses_sse_frame(event, &with_sequence_number(data, sequence_number))
    }

    pub(crate) fn response(&mut self, event: &str, response: &Value) -> String {
        let sequence_number = self.next_sequence_number();
        responses_response_frame(event, response, sequence_number)
    }

    pub(crate) fn output_item(&mut self, event: &str, index: usize, item: &Value) -> String {
        let sequence_number = self.next_sequence_number();
        responses_output_item_frame(event, index, item, sequence_number)
    }

    pub(crate) fn output_text_delta(&mut self, delta: &str) -> String {
        self.event(
            "response.output_text.delta",
            json!({
                "type": "response.output_text.delta",
                "delta": delta,
                "output_index": 0,
                "content_index": 0,
                "item_id": "msg_0"
            }),
        )
    }

    pub(crate) fn reasoning_text_delta(
        &mut self,
        index: usize,
        item_id: &str,
        delta: &str,
    ) -> String {
        self.event(
            "response.reasoning_text.delta",
            json!({
                "type": "response.reasoning_text.delta",
                "item_id": item_id,
                "output_index": index,
                "content_index": 0,
                "delta": delta
            }),
        )
    }

    pub(crate) fn reasoning_text_done(
        &mut self,
        index: usize,
        item_id: &str,
        text: &str,
    ) -> String {
        self.event(
            "response.reasoning_text.done",
            json!({
                "type": "response.reasoning_text.done",
                "item_id": item_id,
                "output_index": index,
                "content_index": 0,
                "text": text
            }),
        )
    }

    pub(crate) fn function_call_added(
        &mut self,
        index: usize,
        tool_call: &ChatToolCallState,
    ) -> String {
        self.output_item(
            "response.output_item.added",
            index,
            &json!({
                "type": "function_call",
                "id": tool_call.id,
                "call_id": tool_call.id,
                "name": tool_call.name,
                "arguments": ""
            }),
        )
    }

    pub(crate) fn function_call_arguments_delta(
        &mut self,
        index: usize,
        tool_call: &ChatToolCallState,
        delta: &str,
    ) -> String {
        self.function_call_arguments_delta_values(index, &tool_call.id, &tool_call.id, delta)
    }

    pub(crate) fn function_call_arguments_delta_values(
        &mut self,
        index: usize,
        item_id: &str,
        call_id: &str,
        delta: &str,
    ) -> String {
        let sequence_number = self.next_sequence_number();
        responses_function_call_arguments_delta_frame(
            index,
            item_id,
            call_id,
            delta,
            sequence_number,
        )
    }

    pub(crate) fn function_call_arguments_done(
        &mut self,
        index: usize,
        tool_call: &ChatToolCallState,
    ) -> String {
        self.function_call_arguments_done_values(
            index,
            &tool_call.id,
            &tool_call.id,
            &tool_call.name,
            &tool_call.arguments,
        )
    }

    pub(crate) fn function_call_arguments_done_values(
        &mut self,
        index: usize,
        item_id: &str,
        call_id: &str,
        name: &str,
        arguments: &str,
    ) -> String {
        let sequence_number = self.next_sequence_number();
        responses_function_call_arguments_done_frame(
            index,
            item_id,
            call_id,
            name,
            arguments,
            sequence_number,
        )
    }

    pub(crate) fn function_call_done(
        &mut self,
        index: usize,
        tool_call: &ChatToolCallState,
    ) -> String {
        self.output_item(
            "response.output_item.done",
            index,
            &json!({
                "type": "function_call",
                "id": tool_call.id,
                "call_id": tool_call.id,
                "name": tool_call.name,
                "arguments": tool_call.arguments
            }),
        )
    }

    pub(crate) fn completed_with_usage(
        &mut self,
        usage: Option<&StreamUsage>,
        response_id: &str,
        output: &[Value],
        append_done: bool,
    ) -> String {
        let response = json!({
            "id": response_id,
            "object": "response",
            "status": "completed",
            "output": output,
            "usage": usage.map(|usage| json!({
                "input_tokens": usage.input_tokens,
                "output_tokens": usage.output_tokens,
                "total_tokens": usage.total_tokens,
                "input_tokens_details": {
                    "cached_tokens": usage.cache_read_tokens,
                    "cache_write_tokens": usage.cache_write_tokens,
                }
            }))
        });
        let mut body = self.response("response.completed", &response);
        if append_done {
            body.push_str("data: [DONE]\n\n");
        }
        body
    }

    fn next_sequence_number(&mut self) -> u64 {
        let sequence_number = self.sequence_number;
        self.sequence_number += 1;
        sequence_number
    }
}

fn responses_response_frame(event: &str, response: &Value, sequence_number: u64) -> String {
    responses_sse_frame(
        event,
        &with_sequence_number(
            json!({
                "type": event,
                "response": response
            }),
            sequence_number,
        ),
    )
}

fn responses_output_item_frame(
    event: &str,
    index: usize,
    item: &Value,
    sequence_number: u64,
) -> String {
    let data = json!({
        "type": event,
        "output_index": index,
        "item": item
    });
    responses_sse_frame(event, &with_sequence_number(data, sequence_number))
}

fn responses_function_call_arguments_delta_frame(
    index: usize,
    item_id: &str,
    call_id: &str,
    delta: &str,
    sequence_number: u64,
) -> String {
    responses_sse_frame(
        "response.function_call_arguments.delta",
        &with_sequence_number(
            json!({
                "type": "response.function_call_arguments.delta",
                "item_id": item_id,
                "output_index": index,
                "call_id": call_id,
                "delta": delta
            }),
            sequence_number,
        ),
    )
}

fn responses_function_call_arguments_done_frame(
    index: usize,
    item_id: &str,
    call_id: &str,
    name: &str,
    arguments: &str,
    sequence_number: u64,
) -> String {
    responses_sse_frame(
        "response.function_call_arguments.done",
        &with_sequence_number(
            json!({
                "type": "response.function_call_arguments.done",
                "item_id": item_id,
                "output_index": index,
                "call_id": call_id,
                "name": name,
                "arguments": arguments
            }),
            sequence_number,
        ),
    )
}

fn responses_sse_frame(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

fn with_sequence_number(mut data: Value, sequence_number: u64) -> Value {
    data["sequence_number"] = json!(sequence_number);
    data
}

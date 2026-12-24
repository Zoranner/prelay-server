use std::sync::{Arc, Mutex};

use super::ChatToResponsesSseDecoder;
use crate::codec::bridge::stream::{
    pipeline::ByteStreamDecoder, responses_text_delta_sse, StreamStatsSnapshot,
};

fn sse_data(chunk: &[u8]) -> serde_json::Value {
    let text = std::str::from_utf8(chunk).expect("utf8 chunk");
    let data = text
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .expect("SSE data");
    serde_json::from_str(data).expect("SSE JSON")
}

#[test]
fn decodes_chat_sse_events_split_across_chunks() {
    let mut decoder = ChatToResponsesSseDecoder::default();

    assert!(decoder
        .push_chunk(b"data: {\"choices\":[{\"delta\":{\"content\":\"he")
        .is_empty());
    let chunks = decoder.push_chunk(b"l\"}}]}\n\ndata: [DONE]\n\n");

    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0], responses_text_delta_sse("hel"));
    let completed = sse_data(&chunks[1]);
    assert_eq!(completed["type"], "response.completed");
    assert_eq!(completed["sequence_number"], 1);
    assert_eq!(completed.pointer("/response/sequence_number"), None);
}

#[test]
fn finishes_trailing_event_without_blank_line() {
    let mut decoder = ChatToResponsesSseDecoder::default();

    assert!(decoder
        .push_chunk(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"hel\"},\"finish_reason\":\"stop\"}]}"
        )
        .is_empty());
    let chunks = decoder.finish();

    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0], responses_text_delta_sse("hel"));
    let completed = sse_data(&chunks[1]);
    assert_eq!(completed["type"], "response.completed");
    assert_eq!(completed["sequence_number"], 1);
}

#[test]
fn completed_event_carries_exact_output_items_and_state() {
    let mut decoder = ChatToResponsesSseDecoder::new("resp_local".to_string());
    let stats = Arc::new(Mutex::new(StreamStatsSnapshot::default()));
    decoder.set_stats(stats.clone());

    let chunks = decoder.push_chunk(
        br#"data: {"choices":[{"delta":{"content":"hello"}}]}

data: [DONE]

"#,
    );
    let output = chunks
        .iter()
        .map(|chunk| std::str::from_utf8(chunk).expect("utf8 chunk"))
        .collect::<String>();
    let completed = output
        .lines()
        .find(|line| line.contains("\"type\":\"response.completed\""))
        .and_then(|line| line.strip_prefix("data: "))
        .expect("completed event");
    let completed: serde_json::Value =
        serde_json::from_str(completed).expect("completed event json");

    assert_eq!(completed["response"]["id"], "resp_local");
    assert_eq!(
        completed["response"]["output"][0]["content"][0]["text"],
        "hello"
    );
    let stats = stats.lock().expect("stats lock");
    assert_eq!(stats.upstream_response_id, None);
    assert_eq!(
        stats.response_output_items,
        completed["response"]["output"]
            .as_array()
            .expect("output items")
            .clone()
    );
}

#[test]
fn decodes_chat_sse_tool_call_to_responses_sse() {
    let mut decoder = ChatToResponsesSseDecoder::default();

    let chunks = decoder.push_chunk(
        br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"get_weather","arguments":"{\"city\":\"Paris\"}"}}]}}]}

data: [DONE]

"#,
    );

    assert_eq!(chunks.len(), 5);
    let sequences = chunks
        .iter()
        .map(|chunk| {
            sse_data(chunk)["sequence_number"]
                .as_u64()
                .expect("sequence number")
        })
        .collect::<Vec<_>>();
    assert_eq!(sequences, vec![0, 1, 2, 3, 4]);
    let output = chunks
        .iter()
        .map(|chunk| std::str::from_utf8(chunk).expect("utf8 chunk"))
        .collect::<String>();
    assert!(output.contains("event: response.output_item.added"));
    assert!(output.contains(r#""type":"function_call""#));
    assert!(output.contains(r#""id":"call_1""#));
    assert!(output.contains(r#""name":"get_weather""#));
    assert!(output.contains("event: response.function_call_arguments.delta"));
    assert!(output.contains(r#""delta":"{\"city\":\"Paris\"}""#));
    assert!(output.contains("event: response.function_call_arguments.done"));
    assert!(output.contains(r#""arguments":"{\"city\":\"Paris\"}""#));
    assert!(output.contains("event: response.output_item.done"));
    assert!(output.contains("event: response.completed"));
    assert!(output.contains("\"type\":\"response.completed\""));
    assert!(output.ends_with("data: [DONE]\n\n"));
}

#[test]
fn decodes_chat_sse_split_tool_call_arguments_to_responses_sse() {
    let mut decoder = ChatToResponsesSseDecoder::default();

    let first_chunks = decoder.push_chunk(
        br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"get_weather","arguments":"{\"city\":\"Par"}}]}}]}

"#,
    );
    let second_chunks = decoder.push_chunk(
        br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"is\"}"}}]}}]}

data: [DONE]

"#,
    );

    assert_eq!(first_chunks.len(), 2);
    assert_eq!(second_chunks.len(), 4);
    let output = first_chunks
        .iter()
        .chain(second_chunks.iter())
        .map(|chunk| std::str::from_utf8(chunk).expect("utf8 chunk"))
        .collect::<String>();
    assert!(output.contains(r#""delta":"{\"city\":\"Par""#));
    assert!(output.contains(r#""delta":"is\"}""#));
    assert!(output.contains(r#""arguments":"{\"city\":\"Paris\"}""#));
}

#[test]
fn keeps_usage_chunk_received_after_finish_reason() {
    let mut decoder = ChatToResponsesSseDecoder::default();
    let chunks = decoder.push_chunk(
        br#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}

data: {"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":4,"total_tokens":7,"prompt_tokens_details":{"cached_tokens":1,"cache_write_tokens":2}}}

data: [DONE]

"#,
    );

    let output = chunks
        .iter()
        .map(|chunk| std::str::from_utf8(chunk).expect("utf8 chunk"))
        .collect::<String>();
    assert!(output.contains(r#""input_tokens":3"#));
    assert!(output.contains(r#""output_tokens":4"#));
    assert!(output.contains(r#""cached_tokens":1"#));
    assert!(output.contains(r#""cache_write_tokens":2"#));
}

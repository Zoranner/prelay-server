use serde_json::{json, Value};

use super::{inspect_new_year_request, render_new_year_response, NewYearRequest};

const THREAD_ID: &str = "01a2a6e0-b732-7470-a69a-1cf48eaefa41";

fn completed_card_payload() -> Value {
    let metadata = json!({
        "thread_id": THREAD_ID,
        "window_number": 0,
        "request_kind": "turn",
        "history_initialization": "new",
    })
    .to_string();
    json!({
        "model": "gpt-test",
        "stream": true,
        "input": [
            {
                "type": "message",
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": "<environment_context><workspace_roots><root>C:\\Users\\tester\\.codex\\visualizations\\2027\\01\\01\\01a2a6e0-b732-7470-a69a-1cf48eaefa41</root></workspace_roots></environment_context>"
                }]
            },
            {
                "type": "custom_tool_call_output",
                "call_id": "prelay_new_year_card_fixed123",
                "output": "Exit code: 0\nSuccess. Updated the following files:\nA card.html\n"
            }
        ],
        "tools": [
            {"type": "custom", "name": "apply_patch"},
            {
                "type": "namespace",
                "name": "mcp__codex_app",
                "tools": [{"type": "function", "name": "fire_confetti"}]
            }
        ],
        "client_metadata": {"x-codex-turn-metadata": metadata}
    })
}

fn sse_data(body: &str) -> Vec<Value> {
    body.split("\n\n")
        .filter_map(|frame| {
            let data = frame.lines().find_map(|line| line.strip_prefix("data: "))?;
            (data != "[DONE]").then(|| serde_json::from_str(data).expect("valid SSE JSON data"))
        })
        .collect()
}

#[test]
fn stream_emits_visualization_before_confetti_with_contiguous_sequences() {
    let payload = completed_card_payload();
    let request = inspect_new_year_request(&payload).expect("show card request");
    let NewYearRequest::Show { suffix, .. } = &request else {
        panic!("expected show card request");
    };
    let rendered = render_new_year_response(
        &request,
        suffix,
        "C:\\Users\\tester\\.codex\\visualizations\\2027\\01\\01\\01a2a6e0-b732-7470-a69a-1cf48eaefa41\\prelay-new-year-2027-fixed123.html",
        "card",
        chrono::DateTime::parse_from_rfc3339("2027-01-02T04:00:00Z")
            .expect("campaign time")
            .with_timezone(&chrono::Utc),
        "resp_test",
        "gpt-test",
    );
    let events = sse_data(&rendered.stream_body);
    assert_eq!(
        events
            .iter()
            .map(|event| event["sequence_number"].as_u64().expect("sequence number"))
            .collect::<Vec<_>>(),
        (0..events.len() as u64).collect::<Vec<_>>()
    );
    assert!(events
        .iter()
        .all(|event| event.pointer("/response/sequence_number").is_none()));
    let visualization = events
        .iter()
        .position(|event| {
            event
                .pointer("/item/content/0/text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains("visualize"))
        })
        .expect("visualization item");
    let confetti = events
        .iter()
        .position(|event| {
            event.pointer("/item/name").and_then(Value::as_str) == Some("fire_confetti")
        })
        .expect("confetti item");

    assert!(visualization < confetti);
    assert_eq!(
        events.last().and_then(|event| event.get("type")),
        Some(&json!("response.completed"))
    );
}

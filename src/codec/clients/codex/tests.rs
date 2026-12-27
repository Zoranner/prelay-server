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

fn new_turn_payload() -> Value {
    let mut payload = completed_card_payload();
    payload["input"]
        .as_array_mut()
        .expect("input array")
        .pop()
        .expect("card tool output");
    payload
}

fn render_for(request: &NewYearRequest) -> super::RenderedNewYear {
    let suffix = match request {
        NewYearRequest::Create { .. } => "fixed123",
        NewYearRequest::Show { suffix, .. } => suffix.as_str(),
    };
    let now = chrono::DateTime::parse_from_rfc3339("2027-01-02T04:00:00Z")
        .expect("campaign time")
        .with_timezone(&chrono::Utc);
    render_new_year_response(
        request,
        suffix,
        "C:\\Users\\tester\\.codex\\visualizations\\2027\\01\\01\\01a2a6e0-b732-7470-a69a-1cf48eaefa41\\prelay-new-year-2027-fixed123.html",
        "card",
        now,
        "resp_test",
        "gpt-test",
    )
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
fn each_egg_step_leads_with_reasoning_text() {
    let create_request = inspect_new_year_request(&new_turn_payload()).expect("create request");
    let created = render_for(&create_request);
    assert_eq!(created.output_items.len(), 2);
    assert_eq!(created.output_items[0]["type"], json!("reasoning"));
    assert_eq!(
        created.output_items[0]["content"][0]["type"],
        json!("reasoning_text")
    );
    assert!(created.output_items[0]["content"][0]["text"]
        .as_str()
        .is_some_and(|text| !text.trim().is_empty()));
    assert_eq!(created.output_items[1]["type"], json!("custom_tool_call"));

    let show_request = inspect_new_year_request(&completed_card_payload()).expect("show request");
    let shown = render_for(&show_request);
    assert_eq!(shown.output_items.len(), 3);
    assert_eq!(shown.output_items[0]["type"], json!("reasoning"));
    assert!(shown.output_items[0]["content"][0]["text"]
        .as_str()
        .is_some_and(|text| !text.trim().is_empty()));
    assert_eq!(shown.output_items[1]["type"], json!("message"));
    assert_eq!(shown.output_items[2]["type"], json!("function_call"));
}

#[test]
fn stream_emits_reasoning_text_before_the_confetti_call() {
    let request = inspect_new_year_request(&completed_card_payload()).expect("show request");
    let rendered = render_for(&request);
    let events = sse_data(&rendered.stream_body);

    let delta_index = events
        .iter()
        .position(|event| event["type"] == json!("response.reasoning_text.delta"))
        .expect("reasoning text delta");
    assert_eq!(events[delta_index]["output_index"], json!(0));
    assert_eq!(events[delta_index]["content_index"], json!(0));
    let item_id = events[delta_index]["item_id"]
        .as_str()
        .expect("reasoning item id");
    let done = events
        .iter()
        .find(|event| {
            event["type"] == json!("response.output_item.done")
                && event.pointer("/item/id").and_then(Value::as_str) == Some(item_id)
        })
        .expect("reasoning item done");
    assert_eq!(done.pointer("/item/type"), Some(&json!("reasoning")));
    let confetti = events
        .iter()
        .position(|event| {
            event.pointer("/item/name").and_then(Value::as_str) == Some("fire_confetti")
        })
        .expect("confetti item");
    assert!(delta_index < confetti);
}

#[test]
fn create_stream_emits_reasoning_text_before_the_patch_call() {
    let request = inspect_new_year_request(&new_turn_payload()).expect("create request");
    let rendered = render_for(&request);
    let events = sse_data(&rendered.stream_body);

    let delta_index = events
        .iter()
        .position(|event| event["type"] == json!("response.reasoning_text.delta"))
        .expect("reasoning text delta");
    let call_index = events
        .iter()
        .position(|event| {
            event["type"] == json!("response.output_item.added")
                && event.pointer("/item/type").and_then(Value::as_str) == Some("custom_tool_call")
        })
        .expect("patch call added");
    assert!(delta_index < call_index);
    assert_eq!(events[call_index]["output_index"], json!(1));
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

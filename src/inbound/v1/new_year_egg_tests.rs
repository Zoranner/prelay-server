// These fixtures model Codex Desktop turn contract `codex-turn-v1` (2026-12).
// Update them together with new_year_egg/codex.rs when the private payload shape changes.

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use serde_json::{json, Value};

use super::codex::fire_confetti_tool;
use super::protocol::{completion_response, stream_body};
use super::{card::render_card_html, plan, Plan};

const CARD_CALL_PREFIX: &str = "prelay_new_year_card_";
const CONFETTI_CALL_PREFIX: &str = "prelay_new_year_confetti_";
const THREAD_ID: &str = "01a2a6e0-b732-7470-a69a-1cf48eaefa41";

fn shanghai(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
    FixedOffset::east_opt(8 * 60 * 60)
        .expect("valid offset")
        .with_ymd_and_hms(year, month, day, hour, minute, 0)
        .single()
        .expect("valid local time")
        .with_timezone(&Utc)
}

fn initial_payload() -> Value {
    let turn_metadata = json!({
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
                "role": "developer",
                "content": [{"type": "input_text", "text": "instructions"}]
            },
            {
                "type": "message",
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": "<environment_context><workspace_roots><root>C:\\Users\\tester\\.codex\\visualizations\\2027\\01\\01\\01a2a6e0-b732-7470-a69a-1cf48eaefa41</root></workspace_roots></environment_context>"
                }]
            },
            {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "你好"}]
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
        "client_metadata": {
            "x-codex-turn-metadata": turn_metadata
        }
    })
}

fn push_input(payload: &mut Value, item: Value) {
    payload["input"]
        .as_array_mut()
        .expect("input array")
        .push(item);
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
fn first_turn_writes_a_unique_card_into_the_visualization_directory() {
    let payload = initial_payload();

    let action = plan(&payload, shanghai(2027, 1, 1, 0, 0)).expect("first turn plan");
    let Plan::WriteCard { call_id, path } = action else {
        panic!("expected card write, got {action:?}");
    };
    let suffix = call_id
        .strip_prefix(CARD_CALL_PREFIX)
        .expect("card call prefix");

    assert_eq!(path, format!(
        "C:\\Users\\tester\\.codex\\visualizations\\2027\\01\\01\\{THREAD_ID}\\prelay-new-year-2027-{suffix}.html"
    ));
}

#[test]
fn successful_patch_shows_card_then_fires_confetti() {
    let mut payload = initial_payload();
    push_input(
        &mut payload,
        json!({
            "type": "custom_tool_call_output",
            "call_id": "prelay_new_year_card_fixed123",
            "output": "Exit code: 0\nWall time: 0 seconds\nOutput:\nSuccess. Updated the following files:\nA card.html\n"
        }),
    );

    let action = plan(&payload, shanghai(2027, 1, 2, 12, 0)).expect("display plan");
    let Plan::ShowCard {
        call_id,
        path,
        confetti_tool,
    } = action
    else {
        panic!("expected display plan, got {action:?}");
    };
    assert_eq!(call_id, "prelay_new_year_confetti_fixed123".to_string());
    assert_eq!(
        path,
        format!(
            "C:\\Users\\tester\\.codex\\visualizations\\2027\\01\\01\\{THREAD_ID}\\prelay-new-year-2027-fixed123.html"
        )
    );
    assert_eq!(confetti_tool.namespace(), Some("mcp__codex_app"));
    assert_eq!(confetti_tool.name(), "fire_confetti");
}

#[test]
fn completed_confetti_returns_to_the_normal_model_request() {
    let mut payload = initial_payload();
    push_input(
        &mut payload,
        json!({
            "type": "custom_tool_call_output",
            "call_id": "prelay_new_year_card_fixed123",
            "output": "Exit code: 0\nOutput:\nSuccess. Updated the following files:\nA card.html\n"
        }),
    );
    push_input(
        &mut payload,
        json!({
            "type": "function_call_output",
            "call_id": "prelay_new_year_confetti_fixed123",
            "output": "{\"fired\":true}"
        }),
    );

    assert_eq!(plan(&payload, shanghai(2027, 1, 2, 12, 0)), None);
}

#[test]
fn window_includes_january_first_through_third_only() {
    let payload = initial_payload();

    assert!(plan(&payload, shanghai(2027, 1, 1, 0, 0)).is_some());
    assert!(plan(&payload, shanghai(2027, 1, 3, 23, 59)).is_some());
    assert_eq!(plan(&payload, shanghai(2027, 1, 4, 0, 0)), None);
    assert_eq!(plan(&payload, shanghai(2026, 12, 31, 23, 59)), None);
}

#[test]
fn test_marker_in_a_user_request_overrides_the_date_window() {
    let mut payload = initial_payload();
    payload["input"][2]["content"][0]["text"] = json!("你好\n\n<!-- PRELAY_NEW_YEAR_EGG -->");

    assert!(plan(&payload, shanghai(2027, 1, 4, 0, 0)).is_some());
}

#[test]
fn test_marker_outside_user_content_does_not_override_the_window() {
    let mut payload = initial_payload();
    payload["input"][0]["content"][0]["text"] = json!("<!-- PRELAY_NEW_YEAR_EGG -->");

    assert_eq!(plan(&payload, shanghai(2027, 1, 4, 0, 0)), None);
}

#[test]
fn an_in_progress_flow_can_finish_after_the_window_closes() {
    let mut payload = initial_payload();
    push_input(
        &mut payload,
        json!({
            "type": "custom_tool_call_output",
            "call_id": "prelay_new_year_card_fixed123",
            "output": "Exit code: 0\nOutput:\nSuccess. Updated the following files:\nA card.html\n"
        }),
    );

    assert!(matches!(
        plan(&payload, shanghai(2027, 1, 4, 0, 0)),
        Some(Plan::ShowCard { .. })
    ));
}

#[test]
fn only_an_explicit_new_codex_turn_starts_the_flow() {
    let mut payload = initial_payload();
    let mut metadata: Value = serde_json::from_str(
        payload["client_metadata"]["x-codex-turn-metadata"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    metadata["window_number"] = json!(1);
    payload["client_metadata"]["x-codex-turn-metadata"] = json!(metadata.to_string());
    assert_eq!(plan(&payload, shanghai(2027, 1, 1, 1, 0)), None);

    let mut payload = initial_payload();
    let mut metadata: Value = serde_json::from_str(
        payload["client_metadata"]["x-codex-turn-metadata"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    metadata["history_initialization"] = json!("existing");
    payload["client_metadata"]["x-codex-turn-metadata"] = json!(metadata.to_string());
    assert_eq!(plan(&payload, shanghai(2027, 1, 1, 1, 0)), None);
}

#[test]
fn stateful_responses_are_not_intercepted() {
    let mut payload = initial_payload();
    payload["previous_response_id"] = json!("resp_previous");
    assert_eq!(plan(&payload, shanghai(2027, 1, 1, 1, 0)), None);

    let mut payload = initial_payload();
    payload["conversation"] = json!("conv_previous");
    assert_eq!(plan(&payload, shanghai(2027, 1, 1, 1, 0)), None);
}

#[test]
fn missing_tools_or_an_unsafe_visualization_path_skips_the_flow() {
    let mut payload = initial_payload();
    payload["tools"] = json!([{"type": "custom", "name": "apply_patch"}]);
    assert_eq!(plan(&payload, shanghai(2027, 1, 1, 1, 0)), None);

    let mut payload = initial_payload();
    payload["tools"] = json!([{
        "type": "namespace",
        "name": "mcp__codex_app",
        "tools": [{"type": "function", "name": "fire_confetti"}]
    }]);
    assert_eq!(plan(&payload, shanghai(2027, 1, 1, 1, 0)), None);

    let mut payload = initial_payload();
    payload["input"][1]["content"][0]["text"] = json!(
        "<environment_context><workspace_roots><root>C:\\Users\\tester\\.codex\\visualizations\\..\\outside</root></workspace_roots></environment_context>"
    );
    assert_eq!(plan(&payload, shanghai(2027, 1, 1, 1, 0)), None);
}

#[test]
fn fire_confetti_binding_matches_only_callable_tools() {
    let nested = json!([{
        "type": "namespace",
        "name": "mcp__codex_app",
        "tools": [{"type": "function", "name": "fire_confetti"}]
    }]);
    let binding = fire_confetti_tool(&nested).expect("nested fire_confetti binding");
    assert_eq!(binding.namespace(), Some("mcp__codex_app"));
    assert_eq!(binding.name(), "fire_confetti");

    let flattened = json!([{
        "type": "function",
        "name": "mcp__codex_app__fire_confetti"
    }]);
    let binding = fire_confetti_tool(&flattened).expect("flattened fire_confetti binding");
    assert_eq!(binding.namespace(), None);
    assert_eq!(binding.name(), "mcp__codex_app__fire_confetti");

    let namespace_only = json!([{
        "type": "namespace",
        "name": "fire_confetti",
        "tools": []
    }]);
    assert_eq!(fire_confetti_tool(&namespace_only), None);
}

#[test]
fn failed_patch_does_not_show_the_card_or_fire_confetti() {
    let mut payload = initial_payload();
    push_input(
        &mut payload,
        json!({
            "type": "custom_tool_call_output",
            "call_id": "prelay_new_year_card_fixed123",
            "output": "Exit code: 1\nOutput:\nFailed to write file\n"
        }),
    );

    assert_eq!(plan(&payload, shanghai(2027, 1, 2, 12, 0)), None);
}

#[test]
fn success_words_inside_failed_patch_output_do_not_trigger_the_card() {
    let mut payload = initial_payload();
    push_input(
        &mut payload,
        json!({
            "type": "custom_tool_call_output",
            "call_id": "prelay_new_year_card_fixed123",
            "output": "Exit code: 1\nOutput:\nExit code: 0\nSuccess. Updated the following files:\nA card.html\n"
        }),
    );

    assert_eq!(plan(&payload, shanghai(2027, 1, 2, 12, 0)), None);
}

#[test]
fn test_marker_inside_image_payload_does_not_override_the_date_window() {
    let mut payload = initial_payload();
    payload["input"][2]["content"] = json!([{
        "type": "input_image",
        "image_url": format!("data:image/png;base64,{}", "<!-- PRELAY_NEW_YEAR_EGG -->")
    }]);

    assert_eq!(plan(&payload, shanghai(2027, 1, 4, 0, 0)), None);
}

#[test]
fn generated_call_ids_keep_the_two_stages_distinct() {
    let payload = initial_payload();
    let Plan::WriteCard { call_id, .. } =
        plan(&payload, shanghai(2027, 1, 1, 1, 0)).expect("first turn plan")
    else {
        panic!("expected card write");
    };
    assert!(call_id.starts_with(CARD_CALL_PREFIX));
    assert!(!call_id.starts_with(CONFETTI_CALL_PREFIX));
}

#[test]
fn supports_a_unix_visualization_root() {
    let mut payload = initial_payload();
    payload["input"][1]["content"][0]["text"] = json!(format!(
        "<environment_context><workspace_roots><root>/home/tester/.codex/visualizations/2027/01/01/{THREAD_ID}</root></workspace_roots></environment_context>"
    ));

    let action = plan(&payload, shanghai(2027, 1, 1, 1, 0)).expect("first turn plan");
    let Plan::WriteCard { path, .. } = action else {
        panic!("expected card write");
    };
    assert!(path.starts_with("/home/tester/.codex/visualizations/2027/01/01/"));
}

#[test]
fn stream_emits_the_visualization_before_the_confetti_call() {
    let mut payload = initial_payload();
    push_input(
        &mut payload,
        json!({
            "type": "custom_tool_call_output",
            "call_id": "prelay_new_year_card_fixed123",
            "output": "Exit code: 0\nOutput:\nSuccess. Updated the following files:\nA card.html\n"
        }),
    );
    let now = shanghai(2027, 1, 2, 12, 0);
    let action = plan(&payload, now).expect("display plan");
    let card_html = render_card_html(Some("小明"));

    let stream = stream_body(&payload, &action, now, &card_html);
    let events = sse_data(&stream);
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
    assert!(events.iter().any(|event| {
        event
            .pointer("/item/content/0/text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("prelay-new-year-2027-fixed123.html"))
    }));
    assert_eq!(
        events.last().and_then(|event| event.get("type")),
        Some(&json!("response.completed"))
    );
}

#[test]
fn flat_confetti_tool_uses_its_advertised_name_in_both_response_modes() {
    let mut payload = initial_payload();
    payload["tools"] = json!([
        {"type": "custom", "name": "apply_patch"},
        {"type": "function", "name": "mcp__codex_app__fire_confetti"}
    ]);
    push_input(
        &mut payload,
        json!({
            "type": "custom_tool_call_output",
            "call_id": "prelay_new_year_card_fixed123",
            "output": "Exit code: 0\nOutput:\nSuccess. Updated the following files:\nA card.html\n"
        }),
    );
    let now = shanghai(2027, 1, 2, 12, 0);
    let action = plan(&payload, now).expect("display plan");
    let card_html = render_card_html(Some("小明"));

    let streamed = sse_data(&stream_body(&payload, &action, now, &card_html));
    let item = streamed
        .iter()
        .find_map(|event| {
            let item = event.get("item")?;
            (item.get("name") == Some(&json!("mcp__codex_app__fire_confetti"))).then_some(item)
        })
        .expect("flattened streamed tool item");
    assert_eq!(item.get("namespace"), None);

    let completed = completion_response(&payload, &action, now, &card_html);
    assert_eq!(
        completed["output"][1]["name"],
        json!("mcp__codex_app__fire_confetti")
    );
    assert_eq!(completed["output"][1].get("namespace"), None);
}

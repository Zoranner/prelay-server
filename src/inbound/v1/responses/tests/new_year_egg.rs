// Integration fixture for Codex Desktop turn contract `codex-turn-v1`.

use serde_json::{json, Value};

use super::spawn_capturing_native_responses_upstream;
use super::{
    create_empty_test_endpoint_auth, create_response_at, create_test_endpoint_auth, response_json,
    test_provider,
};

pub(super) fn campaign_time() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z")
        .expect("campaign time")
        .with_timezone(&chrono::Utc)
}

fn pre_campaign_time() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339("2026-11-27T05:31:46Z")
        .expect("pre-campaign time")
        .with_timezone(&chrono::Utc)
}

#[tokio::test]
async fn marker_bypasses_the_campaign_window() {
    let state = crate::test_support::test_state().await;
    let provider = test_provider("New Year Provider", "openai", "http://127.0.0.1:1", "")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-test", "gpt-test").await;
    let mut payload = new_year_request_payload();
    payload["input"][0]["content"][0]["text"] = json!("你好\n\n<!-- PRELAY_NEW_YEAR_EGG -->");

    let response = create_response_at(state, auth.access.0, payload, pre_campaign_time())
        .await
        .expect("new year egg response outside the campaign window");
    let response = response_json(response).await;

    assert_eq!(response["output"][1]["type"], "custom_tool_call");
    assert_eq!(response["output"][1]["name"], "apply_patch");
}

#[tokio::test]
async fn invalid_request_is_rejected_before_the_new_year_egg() {
    let state = crate::test_support::test_state().await;
    let auth = create_empty_test_endpoint_auth(&state.storage).await;
    let mut payload = new_year_request_payload();
    payload
        .as_object_mut()
        .expect("request object")
        .remove("model");

    let result = create_response_at(state, auth.access.0, payload, campaign_time()).await;

    let error = match result {
        Ok(_) => panic!("invalid request must not be handled by the egg"),
        Err(error) => error,
    };
    match error {
        crate::error::AppError::BadRequest(message) => {
            assert!(message.contains("model must not be empty"));
        }
        other => panic!("expected BadRequest, got {other:?}"),
    }
}

#[tokio::test]
async fn valid_request_still_reaches_the_new_year_egg_after_validation() {
    let state = crate::test_support::test_state().await;
    let provider = test_provider("New Year Provider", "openai", "http://127.0.0.1:1", "")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-test", "gpt-test").await;
    let response = create_response_at(
        state,
        auth.access.0,
        new_year_request_payload(),
        campaign_time(),
    )
    .await
    .expect("new year egg response");
    let response = response_json(response).await;

    assert_eq!(response["output"][1]["type"], "custom_tool_call");
    assert_eq!(response["output"][1]["name"], "apply_patch");
}

#[tokio::test]
async fn unmapped_model_does_not_reach_the_new_year_egg() {
    let state = crate::test_support::test_state().await;
    let auth = create_empty_test_endpoint_auth(&state.storage).await;

    let error = create_response_at(
        state,
        auth.access.0,
        new_year_request_payload(),
        campaign_time(),
    )
    .await
    .expect_err("new year response must require an endpoint model mapping");

    assert!(format!("{error:?}").contains("endpoint has no model=gpt-test for protocol=responses"));
}

#[tokio::test]
async fn new_year_completion_records_activity_and_stored_response() {
    let state = crate::test_support::test_state().await;
    let provider = test_provider("New Year Provider", "openai", "http://127.0.0.1:1", "")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-test", "gpt-test").await;
    let identity_id = auth.access.0.identity_id.clone();
    let mut payload = new_year_request_payload();
    payload["store"] = json!(true);

    let response = create_response_at(state.clone(), auth.access.0, payload, campaign_time())
        .await
        .expect("new year response");
    let response = response_json(response).await;
    let response_id = response["id"].as_str().expect("response id");

    let activities = state
        .storage
        .list_activities(&identity_id, 10)
        .await
        .expect("load activities");
    assert_eq!(activities.len(), 1);
    let stored = state
        .storage
        .load_response_state(&identity_id, response_id)
        .await
        .expect("load response state")
        .expect("stored new year response");
    assert_eq!(stored.response_id, response_id);
    assert!(stored.response_items.to_string().contains("apply_patch"));
}

#[tokio::test]
async fn new_year_stream_records_stored_response() {
    let state = crate::test_support::test_state().await;
    let provider = test_provider("New Year Provider", "openai", "http://127.0.0.1:1", "")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-test", "gpt-test").await;
    let identity_id = auth.access.0.identity_id.clone();
    let mut payload = new_year_request_payload();
    payload["store"] = json!(true);
    payload["stream"] = json!(true);

    let response = create_response_at(state.clone(), auth.access.0, payload, campaign_time())
        .await
        .expect("new year stream");
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read SSE body");
    let body = String::from_utf8(body.to_vec()).expect("UTF-8 SSE body");
    let marker = "\"id\":\"resp_";
    let start = body.find(marker).expect("response id marker") + "\"id\":\"".len();
    let end = body[start..].find('"').expect("response id end");
    let response_id = &body[start..start + end];

    let stored = state
        .storage
        .load_response_state(&identity_id, response_id)
        .await
        .expect("load response state")
        .expect("stored streamed new year response");
    assert_eq!(stored.response_id, response_id);
    assert!(stored.response_items.to_string().contains("apply_patch"));
    let activities = state
        .storage
        .list_activities(&identity_id, 10)
        .await
        .expect("load streamed activities");
    assert_eq!(activities.len(), 1);
}

#[tokio::test]
async fn completed_new_year_steps_do_not_reach_the_business_model() {
    let (upstream, captured) = spawn_capturing_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("business model", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let mut payload = new_year_request_payload();
    payload["model"] = json!("gpt-4.1");
    let business_input = payload["input"].clone();

    let card_response = create_response_at(
        state.clone(),
        auth.access.0.clone(),
        payload.clone(),
        campaign_time(),
    )
    .await
    .expect("write the new year card");
    let card_response = response_json(card_response).await;
    assert_eq!(card_response["output"][1]["name"], json!("apply_patch"));
    let input = payload["input"].as_array_mut().expect("input items");
    input.extend(
        card_response["output"]
            .as_array()
            .expect("card output")
            .iter()
            .cloned(),
    );
    input.push(json!({
        "type": "custom_tool_call_output",
        "call_id": card_response["output"][1]["call_id"],
        "output": "Exit code: 0\nOutput:\nSuccess. Updated card.html\n"
    }));

    let card = create_response_at(
        state.clone(),
        auth.access.0.clone(),
        payload.clone(),
        campaign_time(),
    )
    .await
    .expect("show the new year card");
    let card = response_json(card).await;
    let confetti_call_id = card["output"][2]["call_id"]
        .as_str()
        .expect("confetti call");
    let input = payload["input"].as_array_mut().expect("input items");
    input.extend(
        card["output"]
            .as_array()
            .expect("card output")
            .iter()
            .cloned(),
    );
    input.push(json!({
        "type": "function_call_output",
        "call_id": confetti_call_id,
        "output": "{\"fired\":true}"
    }));

    create_response_at(state, auth.access.0, payload, campaign_time())
        .await
        .expect("run the original business request");

    let requests = captured.lock().expect("captured upstream requests");
    let request = requests.last().expect("business model request");
    assert_eq!(
        request["input"], business_input,
        "new year presentation records must not become model history"
    );
}

#[tokio::test]
async fn a_new_user_message_cancels_an_unfinished_presentation() {
    let (upstream, captured) = spawn_capturing_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("business model", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let mut payload = new_year_request_payload();
    payload["model"] = json!("gpt-4.1");

    let card_response = create_response_at(
        state.clone(),
        auth.access.0.clone(),
        payload.clone(),
        campaign_time(),
    )
    .await
    .expect("write the new year card");
    let card_response = response_json(card_response).await;
    let input = payload["input"].as_array_mut().expect("input items");
    input.extend(
        card_response["output"]
            .as_array()
            .expect("card output")
            .iter()
            .cloned(),
    );
    input.push(json!({
        "type": "custom_tool_call_output",
        "call_id": card_response["output"][1]["call_id"],
        "output": "Exit code: 0\nOutput:\nSuccess. Updated card.html\n"
    }));
    input.push(json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": "先回答我刚才的问题"}]
    }));

    create_response_at(state, auth.access.0, payload, campaign_time())
        .await
        .expect("process the user's new message");

    let requests = captured.lock().expect("captured upstream requests");
    let request = requests.last().expect("business model request");
    assert_eq!(request["input"][0]["content"][0]["text"], "你好");
    assert_eq!(
        request["input"].as_array().expect("model input").len(),
        3,
        "the new message and original request remain, while card work is removed"
    );
}

pub(super) fn new_year_request_payload() -> Value {
    let metadata = json!({
        "thread_id": "thread-1",
        "window_number": 0,
        "request_kind": "turn",
        "history_initialization": "new",
    })
    .to_string();
    json!({
        "model": "gpt-test",
        "stream": false,
        "input": [
            {
                "type": "message",
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": "你好"
                }]
            },
            {
                "type": "message",
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": "<environment_context><workspace_roots><root>C:\\Users\\tester\\.codex\\visualizations\\2027\\01\\01\\thread-1</root></workspace_roots></environment_context>"
                }]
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

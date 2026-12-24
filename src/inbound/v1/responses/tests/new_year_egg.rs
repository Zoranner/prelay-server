// Integration fixture for Codex Desktop turn contract `codex-turn-v1`.

use axum::extract::State;
use serde_json::{json, Value};

use super::{create_response, response_json, V1Json};

#[tokio::test]
async fn invalid_request_is_rejected_before_the_new_year_egg() {
    let state = crate::test_support::test_state().await;
    let mut payload = new_year_request_payload();
    payload
        .as_object_mut()
        .expect("request object")
        .remove("model");

    let result = create_response(
        State(state),
        axum::extract::Extension(new_year_test_access()),
        V1Json(payload),
    )
    .await;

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
    let response = create_response(
        State(state),
        axum::extract::Extension(new_year_test_access()),
        V1Json(new_year_request_payload()),
    )
    .await
    .expect("new year egg response");
    let response = response_json(response).await;

    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(response["output"][0]["name"], "apply_patch");
}

fn new_year_test_access() -> crate::inbound::v1::auth::CurrentProtocolAccess {
    crate::inbound::v1::auth::CurrentProtocolAccess {
        identity_id: "missing-identity".to_string(),
        endpoint_id: "missing-endpoint".to_string(),
        endpoint_name: "test".to_string(),
        session_id: None,
        thread_id: None,
        window_id: None,
        window_generation: None,
    }
}

fn new_year_request_payload() -> Value {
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
                    "text": "你好\n\n<!-- PRELAY_NEW_YEAR_EGG -->"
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

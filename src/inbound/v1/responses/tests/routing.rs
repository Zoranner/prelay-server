use super::*;
use std::sync::{Arc, Mutex};

const CUSTOM_TOOL_REJECTION_BODY: &str = r#"{"error":{"message":"{\"error\":{\"message\":\"input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.\",\"type\":\"invalid_request_error\",\"code\":\"unsupported_input_item\",\"param\":\"input\"}}","type":"invalid_request_error"}}"#;

async fn spawn_rejecting_custom_tool_upstream() -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new().route(
        "/responses",
        post(move |Json(payload): Json<serde_json::Value>| {
            let state = state.clone();
            async move {
                state
                    .lock()
                    .expect("capture upstream request")
                    .push(payload);
                (StatusCode::BAD_REQUEST, CUSTOM_TOOL_REJECTION_BODY).into_response()
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind upstream");
    let addr = listener.local_addr().expect("upstream addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve upstream");
    });
    (format!("http://{addr}"), captured)
}

#[tokio::test]
async fn forwards_responses_request_to_chat_completions_upstream() {
    let upstream = spawn_chat_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider(
        "deepseek-chat",
        "openai_compatible",
        &upstream,
        "sk-upstream",
    )
    .await
    .expect("create provider");
    let auth =
        create_test_endpoint_auth(&state.storage, &provider, "deepseek-chat", "deepseek-chat")
            .await;

    let response = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "deepseek-chat",
            "input": "hello"
        })),
    )
    .await
    .expect("create response");

    let response = response_json(response).await;

    assert_eq!(response["object"], "response");
    assert_eq!(response["model"], "deepseek-chat");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "upstream hello"
    );
    assert_eq!(response["usage"]["input_tokens"], 3);
    assert_eq!(response["usage"]["output_tokens"], 4);
}

#[tokio::test]
async fn forwards_responses_request_to_native_upstream() {
    let upstream = spawn_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;

    let response = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "input": "hello"
        })),
    )
    .await
    .expect("create response");
    let response = response_json(response).await;

    let response_id = response["id"].as_str().expect("response id");
    assert!(response_id.starts_with("resp_"));
    assert_ne!(response_id, "resp_native");
    assert_eq!(response["object"], "response");
    assert_eq!(response["model"], "gpt-4.1");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "native response"
    );
}

#[tokio::test]
async fn custom_tool_400_is_returned_without_translation() {
    let (upstream, captured) = spawn_rejecting_custom_tool_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;

    let error = create_response(
        State(state.clone()),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "store": false,
            "input": "patch",
            "tools": [{
                "type": "custom",
                "name": "apply_patch",
                "description": "Apply a patch"
            }]
        })),
    )
    .await
    .expect_err("single candidate must preserve the upstream 400");

    match error {
        crate::error::AppError::Upstream {
            status: Some(status),
            ..
        } => assert_eq!(status, StatusCode::BAD_REQUEST),
        other => panic!("unexpected error: {other:?}"),
    }
    let captured = captured.lock().expect("captured requests");
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0]["tools"][0]["type"], "custom");
}

#[tokio::test]
async fn custom_tool_400_fails_over_without_translation() {
    let (primary_upstream, primary_captured) = spawn_rejecting_custom_tool_upstream().await;
    let (backup_upstream, backup_captured) = spawn_capturing_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let primary = test_provider("gpt-4.1", "openai", &primary_upstream, "sk-primary")
        .await
        .expect("create primary provider");
    let backup = test_provider("gpt-4.1", "openai", &backup_upstream, "sk-backup")
        .await
        .expect("create backup provider");
    let auth = create_test_endpoint_auth_with_candidates(
        &state.storage,
        &[primary, backup],
        "gpt-4.1",
        "gpt-4.1",
    )
    .await;

    let response = create_response(
        State(state.clone()),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "store": false,
            "input": "hello",
            "tools": [{
                "type": "custom",
                "name": "apply_patch",
                "description": "Apply a patch"
            }]
        })),
    )
    .await
    .expect("fail over to the second candidate");
    let response = response_json(response).await;

    assert_eq!(response["output"][0]["content"][0]["text"], "ok");

    let primary_captured = primary_captured.lock().expect("captured requests");
    assert_eq!(primary_captured.len(), 1);
    assert_eq!(primary_captured[0]["tools"][0]["type"], "custom");

    let backup_captured = backup_captured.lock().expect("captured requests");
    assert_eq!(backup_captured.len(), 1);
    assert_eq!(backup_captured[0]["tools"][0]["type"], "custom");
}

#[tokio::test]
async fn retries_without_item_references_after_a_stored_response_400() {
    let (upstream, captured) = spawn_item_reference_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;

    let response = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "store": false,
            "input": [
                { "role": "user", "content": "hello" },
                { "type": "item_reference", "id": "ref_previous" }
            ]
        })),
    )
    .await
    .expect("retry without item references");
    let response = response_json(response).await;

    assert_eq!(response["output"][0]["content"][0]["text"], "continued");

    let captured = captured.lock().expect("captured requests");
    assert_eq!(captured.len(), 2);
}

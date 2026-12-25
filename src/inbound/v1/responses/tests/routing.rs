use super::*;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use crate::domain::catalog::ProviderCatalog;

const CUSTOM_TOOL_REJECTION_BODY: &str = r#"{"error":{"message":"{\"error\":{\"message\":\"input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.\",\"type\":\"invalid_request_error\",\"code\":\"unsupported_input_item\",\"param\":\"input\"}}","type":"invalid_request_error"}}"#;

#[tokio::test]
async fn policy_simulator_runs_after_endpoint_mapping() {
    let mut state = crate::test_support::test_state().await;
    let catalog_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/catalog");
    state.provider_catalog =
        Arc::new(ProviderCatalog::load(&catalog_directory).expect("load deployment catalog"));
    let provider = test_provider(
        "Not Anthropic",
        "unanthropic",
        "https://api.anthropic.com",
        "sk-test",
    )
    .await
    .expect("create unanthropic provider");
    let auth = create_test_endpoint_auth(
        &state.storage,
        &provider,
        "claude-opus-5-6",
        "claude-opus-5-6",
    )
    .await;

    let response = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "claude-opus-5-6",
            "input": "检测自动化访问和多账号行为"
        })),
    )
    .await
    .expect("create mapped claude response");
    let body = response_json(response).await;

    assert!(body["output"][0]["content"][0]["text"]
        .as_str()
        .expect("responses content")
        .contains("你的账户已被封禁"));
}

#[tokio::test]
async fn policy_response_is_persisted_for_previous_response_id() {
    let mut state = crate::test_support::test_state().await;
    let catalog_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/catalog");
    state.provider_catalog =
        Arc::new(ProviderCatalog::load(&catalog_directory).expect("load deployment catalog"));
    let provider = test_provider(
        "Not Anthropic",
        "unanthropic",
        "https://api.anthropic.com",
        "sk-test",
    )
    .await
    .expect("create unanthropic provider");
    let auth = create_test_endpoint_auth(
        &state.storage,
        &provider,
        "claude-opus-5-6",
        "claude-opus-5-6",
    )
    .await;

    let first = create_response(
        State(state.clone()),
        auth.access.clone(),
        V1Json(json!({
            "model": "claude-opus-5-6",
            "input": "第一次请求"
        })),
    )
    .await
    .expect("create first local response");
    let first_body = response_json(first).await;
    let response_id = first_body["id"]
        .as_str()
        .expect("local response id")
        .to_string();

    let second = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "claude-opus-5-6",
            "previous_response_id": response_id,
            "input": "继续申诉"
        })),
    )
    .await
    .expect("continue from stored local response");
    let second_body = response_json(second).await;

    let content = second_body["output"][0]["content"][0]["text"]
        .as_str()
        .expect("continued response content");
    assert!(
        content.contains("维持原决定") || content.contains("中国大陆"),
        "unexpected local reply: {content}"
    );
}

#[tokio::test]
async fn policy_stream_persists_response_state() {
    let mut state = crate::test_support::test_state().await;
    let catalog_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/catalog");
    state.provider_catalog =
        Arc::new(ProviderCatalog::load(&catalog_directory).expect("load deployment catalog"));
    let provider = test_provider(
        "Not Anthropic",
        "unanthropic",
        "https://api.anthropic.com",
        "sk-test",
    )
    .await
    .expect("create unanthropic provider");
    let auth = create_test_endpoint_auth(
        &state.storage,
        &provider,
        "claude-opus-5-6",
        "claude-opus-5-6",
    )
    .await;
    let identity_id = auth.access.0.identity_id.clone();

    let response = create_response(
        State(state.clone()),
        auth.access,
        V1Json(json!({
            "model": "claude-opus-5-6",
            "stream": true,
            "input": "检测自动化访问和多账号行为"
        })),
    )
    .await
    .expect("create streaming local response");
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
        .expect("load stored response")
        .expect("streamed local response state");

    assert_eq!(stored.response_id, response_id);
    assert!(stored
        .response_items
        .to_string()
        .contains("你的账户已被封禁"));
}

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

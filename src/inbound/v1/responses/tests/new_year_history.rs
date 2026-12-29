use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{routing::post, Json, Router};
use tokio::net::TcpListener;

use super::new_year_egg::{campaign_time, new_year_request_payload};
use super::*;

async fn complete_new_year(
    state: &crate::AppState,
    access: &crate::inbound::v1::auth::CurrentProtocolAccess,
    mut payload: serde_json::Value,
) -> serde_json::Value {
    let card_response = create_response_at(
        state.clone(),
        access.clone(),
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

    let card = create_response_at(
        state.clone(),
        access.clone(),
        payload.clone(),
        campaign_time(),
    )
    .await
    .expect("show the new year card");
    let card = response_json(card).await;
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
        "call_id": card["output"][2]["call_id"],
        "output": "{\"fired\":true}"
    }));
    payload
}

#[tokio::test]
async fn stored_parent_context_does_not_restore_new_year_records_to_the_model() {
    let (upstream, captured) = spawn_capturing_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("business model", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let mut payload = new_year_request_payload();
    payload["model"] = json!("gpt-4.1");
    payload["store"] = json!(true);
    let business_input = payload["input"].clone();

    let card_response = create_response_at(
        state.clone(),
        auth.access.0.clone(),
        payload,
        campaign_time(),
    )
    .await
    .expect("write the new year card");
    let card_response = response_json(card_response).await;
    let parent_id = card_response["id"].as_str().expect("stored parent id");
    let call_id = card_response["output"][1]["call_id"]
        .as_str()
        .expect("card call id");

    let next = json!({
        "model": "gpt-4.1",
        "store": true,
        "previous_response_id": parent_id,
        "input": [{
            "type": "custom_tool_call_output",
            "call_id": call_id,
            "output": "Exit code: 1\nOutput:\nFailed to apply patch\n"
        }],
        "tools": new_year_request_payload()["tools"],
        "client_metadata": new_year_request_payload()["client_metadata"]
    });
    create_response_at(state, auth.access.0, next, campaign_time())
        .await
        .expect("run the original business request with the stored parent");

    let requests = captured.lock().expect("captured upstream requests");
    let request = requests.last().expect("business model request");
    assert_eq!(request["input"], business_input);
}

#[tokio::test]
async fn failed_card_patch_does_not_reach_the_next_model_request() {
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
    .expect("attempt to write the new year card");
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
        "output": "Exit code: 1\nOutput:\nFailed to apply patch\n"
    }));

    create_response_at(state, auth.access.0, payload, campaign_time())
        .await
        .expect("run the original business request after the failed card");

    let requests = captured.lock().expect("captured upstream requests");
    assert_eq!(
        requests.last().expect("business model request")["input"],
        business_input
    );
}

#[tokio::test]
async fn streamed_business_request_does_not_receive_new_year_records() {
    let (upstream, captured) = spawn_capturing_streaming_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("business model", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let mut payload = new_year_request_payload();
    payload["model"] = json!("gpt-4.1");
    let business_input = payload["input"].clone();
    payload = complete_new_year(&state, &auth.access.0, payload).await;
    payload["stream"] = json!(true);

    let response = create_response_at(state, auth.access.0, payload, campaign_time())
        .await
        .expect("run the streamed business request");
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("consume response stream");

    let requests = captured.lock().expect("captured upstream requests");
    let request = requests.last().expect("streamed business model request");
    assert_eq!(request["stream"], json!(true));
    assert_eq!(request["input"], business_input);
}

#[tokio::test]
async fn candidate_failover_reuses_the_business_input() {
    let (primary_upstream, primary_captured) =
        spawn_rejecting_capturing_native_responses_upstream().await;
    let (backup_upstream, backup_captured) = spawn_capturing_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let primary = test_provider("primary", "openai", &primary_upstream, "sk-primary")
        .await
        .expect("create primary provider");
    let backup = test_provider("backup", "openai", &backup_upstream, "sk-backup")
        .await
        .expect("create backup provider");
    let auth = create_test_endpoint_auth_with_candidates(
        &state.storage,
        &[primary, backup],
        "gpt-4.1",
        "gpt-4.1",
    )
    .await;
    let mut payload = new_year_request_payload();
    payload["model"] = json!("gpt-4.1");
    let business_input = payload["input"].clone();
    payload = complete_new_year(&state, &auth.access.0, payload).await;

    create_response_at(state, auth.access.0, payload, campaign_time())
        .await
        .expect("fail over to the backup business model");

    assert_eq!(
        primary_captured.lock().expect("primary requests")[0]["input"],
        business_input
    );
    assert_eq!(
        backup_captured.lock().expect("backup requests")[0]["input"],
        business_input
    );
}

#[tokio::test]
async fn chat_bridge_receives_only_business_messages_after_the_new_year_steps() {
    let state = crate::test_support::test_state().await;
    let native_upstream = spawn_native_responses_upstream().await;
    let native_provider = test_provider("native new year", "openai", &native_upstream, "sk-native")
        .await
        .expect("create native provider");
    let native_auth =
        create_test_endpoint_auth(&state.storage, &native_provider, "gpt-4.1", "gpt-4.1").await;
    let mut payload = new_year_request_payload();
    payload["model"] = json!("gpt-4.1");
    payload = complete_new_year(&state, &native_auth.access.0, payload).await;

    let (upstream, captured) = spawn_capturing_chat_upstream().await;
    let chat_provider = test_provider(
        "business model",
        "openai_compatible",
        &upstream,
        "sk-upstream",
    )
    .await
    .expect("create provider");
    let auth = create_test_endpoint_auth(
        &state.storage,
        &chat_provider,
        "deepseek-chat",
        "deepseek-chat",
    )
    .await;
    payload["model"] = json!("deepseek-chat");
    payload["tools"] = json!([]);

    create_response_at(state, auth.access.0, payload, campaign_time())
        .await
        .expect("run the original business request");

    let requests = captured.lock().expect("captured upstream requests");
    let messages = requests.last().expect("chat request")["messages"]
        .as_array()
        .expect("chat messages");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], json!("user"));
    assert_eq!(messages[0]["content"], json!("你好"));
    assert_eq!(messages[1]["role"], json!("user"));
    assert!(messages[1]["content"]
        .as_str()
        .expect("environment content")
        .contains("<environment_context>"));
}

#[tokio::test]
async fn unsupported_chat_tools_do_not_start_a_new_year_presentation() {
    let (upstream, captured) = spawn_capturing_chat_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider(
        "business model",
        "openai_compatible",
        &upstream,
        "sk-upstream",
    )
    .await
    .expect("create provider");
    let auth =
        create_test_endpoint_auth(&state.storage, &provider, "deepseek-chat", "deepseek-chat")
            .await;
    let mut payload = new_year_request_payload();
    payload["model"] = json!("deepseek-chat");

    let error = create_response_at(state, auth.access.0, payload, campaign_time())
        .await
        .expect_err("the unsupported request must keep its bridge error");

    assert!(matches!(
        error,
        crate::error::AppError::BadRequest(message)
            if message.contains("does not support tool type `custom`")
    ));
    assert!(captured
        .lock()
        .expect("captured upstream requests")
        .is_empty());
}

async fn spawn_capturing_chat_upstream() -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new().route(
        "/chat/completions",
        post(move |Json(payload): Json<serde_json::Value>| {
            let state = state.clone();
            async move {
                state
                    .lock()
                    .expect("capture upstream request")
                    .push(payload.clone());
                Json(json!({
                    "id": "chatcmpl_test",
                    "model": payload["model"],
                    "choices": [{
                        "message": {"role": "assistant", "content": "ok"}
                    }],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1}
                }))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind upstream");
    let address = listener.local_addr().expect("upstream address");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve upstream");
    });
    (format!("http://{address}"), captured)
}

async fn spawn_capturing_streaming_native_responses_upstream(
) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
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
                Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(concat!(
                        "event: response.output_text.delta\ndata: ok\n\n",
                        "event: response.completed\ndata: ",
                        "{\"type\":\"response.completed\",\"response\":{",
                        "\"id\":\"resp_upstream\",\"output\":[{\"type\":\"message\",",
                        "\"id\":\"msg_upstream\",\"status\":\"completed\",\"role\":\"assistant\",",
                        "\"content\":[{\"type\":\"output_text\",\"text\":\"ok\",",
                        "\"annotations\":[]}]}],",
                        "\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
                    )))
                    .expect("streaming upstream response")
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind upstream");
    let address = listener.local_addr().expect("upstream address");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve upstream");
    });
    (format!("http://{address}"), captured)
}

async fn spawn_rejecting_capturing_native_responses_upstream(
) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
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
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": {"message": "candidate rejected"}})),
                )
                    .into_response()
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind upstream");
    let address = listener.local_addr().expect("upstream address");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve upstream");
    });
    (format!("http://{address}"), captured)
}

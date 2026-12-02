use std::sync::{Arc, Mutex};

use axum::response::IntoResponse;

use super::*;

/// custom 工具方言 400：错误码与引用错误相同，但 message 指向工具类型。
const COMPAT_ERROR_BODY: &str = r#"{"error":{"message":"custom tools are not supported; use function tools","type":"invalid_request_error","code":"unsupported_input_item","param":"tools"}}"#;

/// 上游不保存 Responses 存储时，`item_reference` 无法解析。
const ITEM_REFERENCE_ERROR_BODY: &str = r#"{"error":{"message":"input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.","type":"invalid_request_error","code":"unsupported_input_item","param":"input"}}"#;

pub(crate) async fn spawn_item_reference_native_responses_upstream(
) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new().route(
        "/responses",
        post(move |Json(payload): Json<serde_json::Value>| {
            let state = state.clone();
            async move {
                let attempt = {
                    let mut captured = state.lock().expect("capture upstream request");
                    let attempt = captured.len();
                    captured.push(payload.clone());
                    attempt
                };
                let items = payload["input"].as_array().expect("input items");
                if attempt == 0 {
                    assert!(items.iter().any(|item| item["type"] == "item_reference"));
                    return (
                        axum::http::StatusCode::BAD_REQUEST,
                        ITEM_REFERENCE_ERROR_BODY,
                    )
                        .into_response();
                }
                assert!(items.iter().all(|item| item["type"] != "item_reference"));
                Json(json!({
                    "id": "resp_reference",
                    "object": "response",
                    "model": "gpt-4.1",
                    "output": [{
                        "type": "message",
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": "continued" }]
                    }],
                    "usage": {"input_tokens": 3, "output_tokens": 4}
                }))
                .into_response()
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

pub(crate) async fn spawn_output_only_custom_tool_native_responses_upstream(
) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new().route(
        "/responses",
        post(move |Json(payload): Json<serde_json::Value>| {
            let state = state.clone();
            async move {
                let attempt = {
                    let mut captured = state.lock().expect("capture upstream request");
                    let attempt = captured.len();
                    captured.push(payload.clone());
                    attempt
                };
                let items = payload["input"].as_array().expect("input items");
                if attempt == 0 {
                    assert_eq!(payload["tools"][0]["type"], "custom");
                    return Json(json!({
                        "id": "resp_ready",
                        "object": "response",
                        "model": "gpt-4.1",
                        "output": [{
                            "type": "message",
                            "role": "assistant",
                            "content": [{ "type": "output_text", "text": "ready" }]
                        }],
                        "usage": {"input_tokens": 3, "output_tokens": 1}
                    }))
                    .into_response();
                }
                if attempt == 1 {
                    assert_eq!(items[0]["type"], "item_reference");
                    assert_eq!(items[1]["type"], "custom_tool_call_output");
                    return (
                        axum::http::StatusCode::BAD_REQUEST,
                        ITEM_REFERENCE_ERROR_BODY,
                    )
                        .into_response();
                }
                if attempt == 2 {
                    assert!(items.iter().all(|item| item["type"] != "item_reference"));
                    assert_eq!(items[0]["type"], "custom_tool_call_output");
                    return (
                        axum::http::StatusCode::BAD_REQUEST,
                        ITEM_REFERENCE_ERROR_BODY,
                    )
                        .into_response();
                }
                assert_eq!(items[0]["type"], "function_call_output");
                assert_eq!(items[0]["call_id"], "call_patch");
                assert_eq!(items[0]["output"], "Success");
                Json(json!({
                    "id": "resp_output_only",
                    "object": "response",
                    "model": "gpt-4.1",
                    "output": [{
                        "type": "function_call",
                        "id": "fc_output_only",
                        "call_id": "call_next",
                        "name": "apply_patch",
                        "arguments": "{\"input\":\"*** Begin Patch\\n*** End Patch\"}"
                    }],
                    "usage": {"input_tokens": 3, "output_tokens": 4}
                }))
                .into_response()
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

pub(crate) async fn spawn_custom_tool_native_responses_upstream(
) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new().route(
        "/responses",
        post(move |Json(payload): Json<serde_json::Value>| {
            let state = state.clone();
            async move {
                let attempt = {
                    let mut captured = state.lock().expect("capture upstream request");
                    let attempt = captured.len();
                    captured.push(payload.clone());
                    attempt
                };
                if attempt == 0 {
                    assert_eq!(payload["tools"][0]["type"], "custom");
                    return (axum::http::StatusCode::BAD_REQUEST, COMPAT_ERROR_BODY)
                        .into_response();
                }
                assert_eq!(payload["tools"][0]["type"], "function");
                Json(json!({
                    "id": "resp_custom",
                    "object": "response",
                    "model": "gpt-4.1",
                    "output": [{
                        "type": "function_call",
                        "id": "fc_custom",
                        "call_id": "call_custom",
                        "name": "apply_patch",
                        "arguments": "{\"input\":\"*** Begin Patch\\n*** End Patch\"}"
                    }],
                    "usage": {"input_tokens": 3, "output_tokens": 4}
                }))
                .into_response()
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

pub(crate) async fn spawn_always_rejected_custom_tool_native_responses_upstream(
) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new().route(
        "/responses",
        post(move |Json(payload): Json<serde_json::Value>| {
            let state = state.clone();
            async move {
                let attempt = {
                    let mut captured = state.lock().expect("capture upstream request");
                    let attempt = captured.len();
                    captured.push(payload.clone());
                    attempt
                };
                if attempt % 2 == 0 {
                    assert_eq!(payload["tools"][0]["type"], "custom");
                } else {
                    assert_eq!(payload["tools"][0]["type"], "function");
                }
                (axum::http::StatusCode::BAD_REQUEST, COMPAT_ERROR_BODY).into_response()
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

pub(crate) async fn spawn_streaming_custom_tool_native_responses_upstream(
) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new().route(
        "/responses",
        post(move |Json(payload): Json<serde_json::Value>| {
            let state = state.clone();
            async move {
                let attempt = {
                    let mut captured = state.lock().expect("capture upstream request");
                    let attempt = captured.len();
                    captured.push(payload.clone());
                    attempt
                };
                assert_eq!(payload["model"], "gpt-4.1");
                assert_eq!(payload["stream"], true);
                assert_eq!(payload["store"], false);
                if attempt == 0 {
                    assert_eq!(payload["tools"][0]["type"], "custom");
                    return (
                        axum::http::StatusCode::BAD_REQUEST,
                        COMPAT_ERROR_BODY,
                    )
                        .into_response();
                }
                assert_eq!(payload["tools"][0]["type"], "function");
                assert_eq!(payload["tools"][0]["name"], "apply_patch");
                assert_eq!(
                    payload["input"],
                    json!([{ "role": "user", "content": "hello" }])
                );
                let body = r#"event: response.created
data: {"type":"response.created","response":{"id":"resp_upstream","status":"in_progress"}}

event: response.output_item.added
data: {"type":"response.output_item.added","output_index":0,"item_id":"item_custom","item":{"type":"function_call","id":"item_custom","call_id":"call_custom","name":"apply_patch","arguments":""}}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","item_id":"item_custom","output_index":0,"delta":"{\"input\":\"*** Begin"}

event: response.function_call_arguments.done
data: {"type":"response.function_call_arguments.done","item_id":"item_custom","output_index":0,"name":"apply_patch","arguments":"{\"input\":\"*** Begin Patch\\n*** End Patch\"}"}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item_id":"item_custom","item":{"type":"function_call","id":"item_custom","call_id":"call_custom","name":"apply_patch","arguments":"{\"input\":\"*** Begin Patch\\n*** End Patch\"}"}}

event: response.completed
data: {"type":"response.completed","response_id":"resp_upstream","response":{"id":"resp_upstream","status":"completed","output":[{"type":"function_call","id":"item_custom","call_id":"call_custom","name":"apply_patch","arguments":"{\"input\":\"*** Begin Patch\\n*** End Patch\"}"}],"usage":{"input_tokens":3,"output_tokens":4}}}

data: [DONE]

"#;
                (
                    [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                    body,
                )
                    .into_response()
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

pub(crate) async fn spawn_invalid_custom_tool_native_responses_upstream(
    body: &'static str,
    content_type: &'static str,
) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new().route(
        "/responses",
        post(move |Json(payload): Json<serde_json::Value>| {
            let state = state.clone();
            async move {
                let attempt = {
                    let mut captured = state.lock().expect("capture upstream request");
                    let attempt = captured.len();
                    captured.push(payload.clone());
                    attempt
                };
                if attempt % 2 == 0 {
                    assert_eq!(payload["tools"][0]["type"], "custom");
                    return (axum::http::StatusCode::BAD_REQUEST, COMPAT_ERROR_BODY)
                        .into_response();
                }
                assert_eq!(payload["tools"][0]["type"], "function");
                ([(axum::http::header::CONTENT_TYPE, content_type)], body).into_response()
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

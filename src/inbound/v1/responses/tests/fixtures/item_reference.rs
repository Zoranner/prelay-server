use std::sync::{Arc, Mutex};

use axum::response::IntoResponse;

use super::*;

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

use super::*;

#[tokio::test]
async fn native_streaming_returns_local_id_and_persists_exact_state() {
    let upstream = spawn_rewriting_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let identity_id = auth.access.0.identity_id.clone();

    let response = create_response(
        State(state.clone()),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "input": "hello",
            "stream": true,
            "store": true
        })),
    )
    .await
    .expect("create response")
    .into_response();
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("read body");
    let body = String::from_utf8(body.to_vec()).expect("utf8 body");

    let completed = body
        .lines()
        .find(|line| line.contains("\"type\":\"response.completed\""))
        .and_then(|line| line.strip_prefix("data: "))
        .expect("completed event");
    let completed: serde_json::Value =
        serde_json::from_str(completed).expect("completed event json");
    let local_id = completed["response"]["id"]
        .as_str()
        .expect("local response id");

    assert!(local_id.starts_with("resp_"));
    assert_ne!(local_id, "resp_upstream");
    assert_eq!(completed["response_id"], local_id);
    assert!(body.contains(r#""item":{"id":"item_upstream""#));
    assert!(body.contains(r#""call_id":"call_1""#));
    assert!(body.contains(r#""item_id":"item_upstream""#));
    assert!(body.ends_with("data: [DONE]\n\n"));

    let stored = state
        .storage
        .load_response_state(&identity_id, local_id)
        .await
        .expect("load response state")
        .expect("response state exists");
    assert_eq!(
        stored.upstream_response_id.as_deref(),
        Some("resp_upstream")
    );
    assert_eq!(
        stored.request_items,
        json!([{ "role": "user", "content": "hello" }])
    );
    assert_eq!(stored.response_items[0]["type"], "reasoning");
    assert_eq!(stored.response_items[1]["call_id"], "call_1");
}

#[tokio::test]
async fn native_streaming_restores_custom_tool_calls_after_a_compat_retry() {
    let (upstream, captured) = spawn_streaming_custom_tool_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let identity_id = auth.access.0.identity_id.clone();

    let response = create_response(
        State(state.clone()),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "input": "hello",
            "stream": true,
            "store": true,
            "tools": [
                {
                    "type": "custom",
                    "name": "apply_patch",
                    "description": "Apply a patch"
                }
            ],
            "tool_choice": "auto"
        })),
    )
    .await
    .expect("create response")
    .into_response();
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("read body");
    let body = String::from_utf8(body.to_vec()).expect("utf8 body");

    assert!(body.contains(r#""type":"custom_tool_call""#));
    assert!(body.contains(r#""input":"*** Begin Patch\n*** End Patch""#));
    assert!(!body.contains("response.function_call_arguments"));
    assert!(!body.contains(r#""type":"function_call""#));
    {
        let captured = captured.lock().expect("captured requests");
        assert_eq!(captured.len(), 2);
        assert_eq!(captured[0]["tools"][0]["type"], "custom");
        assert_eq!(captured[1]["tools"][0]["type"], "function");
    }

    let completed = body
        .lines()
        .find(|line| line.contains("\"type\":\"response.completed\""))
        .and_then(|line| line.strip_prefix("data: "))
        .expect("completed event");
    let completed: serde_json::Value =
        serde_json::from_str(completed).expect("completed event json");
    assert_eq!(
        completed["response"]["output"][0]["type"],
        "custom_tool_call"
    );
    assert_eq!(
        completed["response"]["output"][0]["input"],
        "*** Begin Patch\n*** End Patch"
    );
    let local_id = completed["response"]["id"]
        .as_str()
        .expect("local response id");

    let stored = state
        .storage
        .load_response_state(&identity_id, local_id)
        .await
        .expect("load response state")
        .expect("response state exists");
    assert_eq!(stored.response_items[0]["type"], "custom_tool_call");
    assert_eq!(
        stored.response_items[0]["input"],
        "*** Begin Patch\n*** End Patch"
    );
    assert_eq!(
        stored.request_items,
        json!([{ "role": "user", "content": "hello" }])
    );
}

#[tokio::test]
async fn returns_responses_sse_when_stream_is_true() {
    let upstream = spawn_streaming_chat_upstream().await;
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
    let identity_id = auth.access.0.identity_id.clone();

    let response = create_response(
        State(state.clone()),
        auth.access,
        V1Json(json!({
            "model": "deepseek-chat",
            "input": "hello",
            "stream": true
        })),
    )
    .await
    .expect("create response")
    .into_response();
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("read body");
    let body = String::from_utf8(body.to_vec()).expect("utf8 body");

    assert!(content_type.starts_with("text/event-stream"));
    assert!(body.contains("event: response.output_text.delta"));
    assert!(body.contains("\"delta\":\"hel\""));
    assert!(body.contains("\"delta\":\"lo\""));
    assert!(body.ends_with("data: [DONE]\n\n"));

    let completed = body
        .lines()
        .find(|line| line.contains("\"type\":\"response.completed\""))
        .and_then(|line| line.strip_prefix("data: "))
        .expect("completed event");
    let completed: serde_json::Value =
        serde_json::from_str(completed).expect("completed event json");
    let local_id = completed["response"]["id"]
        .as_str()
        .expect("local response id");
    assert!(local_id.starts_with("resp_"));
    assert_eq!(
        completed["response"]["output"][0]["content"][0]["text"],
        "hello"
    );

    let stored = state
        .storage
        .load_response_state(&identity_id, local_id)
        .await
        .expect("load response state")
        .expect("response state exists");
    assert_eq!(stored.upstream_response_id, None);
    assert_eq!(stored.response_items, completed["response"]["output"]);
}

#[tokio::test]
async fn streams_responses_sse_delta_before_upstream_finishes() {
    let (upstream, release_tail) = spawn_delayed_streaming_chat_upstream().await;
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
    let app = Router::new().nest(
        "/v1",
        super::router()
            .with_state(state.clone())
            .layer(middleware::from_fn_with_state(
                state.clone(),
                crate::inbound::v1::auth::require_protocol_auth,
            )),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test server");
    let addr = listener.local_addr().expect("read test server address");
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve test app");
    });

    let response = reqwest::Client::new()
        .post(format!("http://{addr}/v1/responses"))
        .bearer_auth(&auth.token)
        .json(&json!({
            "model": "deepseek-chat",
            "input": "hello",
            "stream": true
        }))
        .send()
        .await
        .expect("send request");
    let mut stream = response.bytes_stream();
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("first chunk must arrive before the upstream tail is released")
        .expect("first response chunk")
        .expect("first response chunk ok");
    let first = String::from_utf8(first.to_vec()).expect("first chunk utf8");

    assert!(first.contains("event: response.output_text.delta"));
    assert!(first.contains("\"delta\":\"hel\""));
    release_tail.notify_one();

    server.abort();
}

#[tokio::test]
async fn streams_native_responses_sse_without_waiting_for_upstream_done() {
    let (upstream, release_tail) = spawn_streaming_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let app = Router::new().nest(
        "/v1",
        super::router()
            .with_state(state.clone())
            .layer(middleware::from_fn_with_state(
                state.clone(),
                crate::inbound::v1::auth::require_protocol_auth,
            )),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test server");
    let addr = listener.local_addr().expect("read test server address");
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve test app");
    });

    let response = reqwest::Client::new()
        .post(format!("http://{addr}/v1/responses"))
        .bearer_auth(&auth.token)
        .json(&json!({
            "model": "gpt-4.1",
            "input": "hello",
            "stream": true
        }))
        .send()
        .await
        .expect("send request");
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let mut stream = response.bytes_stream();
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("first chunk must arrive before the upstream tail is released")
        .expect("first response chunk")
        .expect("first response chunk ok");
    let first = String::from_utf8(first.to_vec()).expect("first chunk utf8");

    assert!(first.contains("event: response.output_text.delta"));
    assert!(first.contains("data: hel"));
    release_tail.notify_one();

    stream
        .try_collect::<Vec<_>>()
        .await
        .expect("read remaining response stream");
    let log = state
        .storage
        .list_activities(&auth.access.0.identity_id, 1)
        .await
        .expect("load activity")
        .pop()
        .expect("activity");
    assert_eq!(log.input_tokens, Some(11));
    assert_eq!(log.output_tokens, Some(7));

    server.abort();
}

#[test]
fn encodes_upstream_text_chunks_as_responses_sse_events() {
    let encoded = responses_sse_from_text_chunks(&["hel", "lo"]);

    assert!(encoded.contains("event: response.output_text.delta"));
    assert!(encoded.contains("\"delta\":\"hel\""));
    assert!(encoded.contains("\"delta\":\"lo\""));
    assert!(encoded.contains("event: response.completed"));
    assert!(encoded.contains("\"type\":\"response.completed\""));
    assert!(encoded.ends_with("data: [DONE]\n\n"));
}

#[tokio::test]
async fn invalid_sse_after_compat_retry_does_not_poison_the_cache() {
    let (upstream, captured) =
        spawn_invalid_custom_tool_native_responses_upstream("", "text/event-stream").await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let payload = json!({
        "model": "gpt-4.1",
        "stream": true,
        "store": false,
        "input": "hello",
        "tools": [{ "type": "custom", "name": "apply_patch", "description": "Apply a patch" }]
    });

    assert!(create_response(
        State(state.clone()),
        auth.access.clone(),
        V1Json(payload.clone())
    )
    .await
    .is_err());
    assert!(create_response(State(state), auth.access, V1Json(payload))
        .await
        .is_err());

    let captured = captured.lock().expect("captured requests");
    assert_eq!(captured.len(), 4);
    assert_eq!(captured[0]["tools"][0]["type"], "custom");
    assert_eq!(captured[1]["tools"][0]["type"], "function");
    assert_eq!(captured[2]["tools"][0]["type"], "custom");
    assert_eq!(captured[3]["tools"][0]["type"], "function");
}

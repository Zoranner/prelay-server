use super::*;

#[tokio::test]
async fn streams_chat_completion_without_waiting_for_upstream_done() {
    let (upstream, release_tail) = spawn_streaming_chat_upstream().await;
    let state = test_state().await;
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
        .post(format!("http://{addr}/v1/chat/completions"))
        .bearer_auth(&auth.token)
        .json(&json!({
            "model": "deepseek-chat",
            "stream": true,
            "messages": [
                { "role": "user", "content": "hello" }
            ]
        }))
        .send()
        .await
        .expect("send request");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .expect("stream response content type");
    assert!(
        content_type.starts_with("text/event-stream"),
        "unexpected content type: {content_type}"
    );

    let mut stream = response.bytes_stream();
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("first chunk must arrive before the upstream tail is released")
        .expect("first response chunk")
        .expect("first response chunk ok");
    let first = String::from_utf8(first.to_vec()).expect("first chunk utf8");

    assert!(first.contains("data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}"));
    release_tail.notify_one();

    let logs = state
        .storage
        .list_activities(&identity_id, 10)
        .await
        .expect("load stream activity");
    assert_eq!(logs.len(), 1);
    let first_token_ms = logs[0].first_token_ms;
    assert!(
        first_token_ms.is_some(),
        "first_token_ms should be recorded after the first stream chunk"
    );

    while let Some(chunk) = stream.next().await {
        chunk.expect("remaining stream chunk ok");
    }

    let logs = state
        .storage
        .list_activities(&identity_id, 10)
        .await
        .expect("load final stream activity");
    assert_eq!(logs[0].input_tokens, Some(3));
    assert_eq!(logs[0].output_tokens, Some(4));
    assert_eq!(logs[0].cache_read_tokens, Some(1));
    assert_eq!(logs[0].cache_write_tokens, Some(2));

    server.abort();
}

#[tokio::test]
async fn shared_chat_stream_is_paced_before_keepalive() {
    let (upstream, release_tail) = spawn_streaming_chat_upstream().await;
    let state = test_state().await;
    let auth =
        create_shared_test_endpoint_auth(&state.storage, &state.provider_catalog, &upstream, 10)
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

    let started = std::time::Instant::now();
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .bearer_auth(&auth.token)
        .json(&json!({
            "model": "deepseek-chat",
            "stream": true,
            "messages": [{ "role": "user", "content": "hello" }]
        }))
        .send()
        .await
        .expect("send request");
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let mut stream = response.bytes_stream();
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("first paced chunk")
        .expect("first response chunk")
        .expect("first response chunk ok");
    assert!(
        started.elapsed() >= Duration::from_millis(80),
        "the first shared chunk must be paced"
    );
    assert!(String::from_utf8_lossy(&first).contains("hel"));

    release_tail.notify_one();
    while let Some(chunk) = stream.next().await {
        chunk.expect("remaining stream chunk ok");
    }
    assert!(
        started.elapsed() >= Duration::from_millis(350),
        "the final usage must pace the stream to the configured speed"
    );

    server.abort();
}

#[tokio::test]
async fn shared_chat_completion_delays_the_whole_body() {
    let upstream = spawn_chat_upstream().await;
    let state = test_state().await;
    let auth =
        create_shared_test_endpoint_auth(&state.storage, &state.provider_catalog, &upstream, 20)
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

    let started = std::time::Instant::now();
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .bearer_auth(&auth.token)
        .json(&json!({
            "model": "deepseek-chat",
            "stream": false,
            "messages": [{ "role": "user", "content": "hello" }]
        }))
        .send()
        .await
        .expect("send request");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body = response.bytes().await.expect("read response body");
    assert!(
        started.elapsed() >= Duration::from_millis(150),
        "the non-streaming body must be delayed"
    );
    assert!(String::from_utf8_lossy(&body).contains("chat upstream hello"));

    server.abort();
}

#[tokio::test]
async fn shared_output_speed_does_not_delay_the_owner() {
    let upstream = spawn_chat_upstream().await;
    let state = test_state().await;
    let auth = create_shared_test_endpoint_auth_pair(
        &state.storage,
        &state.provider_catalog,
        &upstream,
        1,
    )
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

    let response = tokio::time::timeout(
        Duration::from_secs(3),
        reqwest::Client::new()
            .post(format!("http://{addr}/v1/chat/completions"))
            .bearer_auth(&auth.owner.token)
            .json(&json!({
                "model": "deepseek-chat",
                "stream": false,
                "messages": [{ "role": "user", "content": "hello" }]
            }))
            .send(),
    )
    .await
    .expect("owner response headers must not be waited on")
    .expect("send owner request");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body = tokio::time::timeout(Duration::from_secs(3), response.bytes())
        .await
        .expect("owner body must not be paced")
        .expect("read owner response body");
    assert!(String::from_utf8_lossy(&body).contains("chat upstream hello"));

    server.abort();
}

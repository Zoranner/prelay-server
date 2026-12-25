use std::time::{Duration, Instant};

use axum::http::StatusCode;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::error::AppError;

use super::{build_client, build_proxied_client, send_with_timeout, UpstreamPolicy};

const TEST_READ_TIMEOUT: Duration = Duration::from_millis(1000);
const CHUNK_INTERVAL: Duration = Duration::from_millis(250);
const CHUNK_COUNT: usize = 6;

fn test_policy() -> UpstreamPolicy {
    UpstreamPolicy {
        connect_timeout: Duration::from_secs(1),
        read_timeout: TEST_READ_TIMEOUT,
        request_timeout: Duration::from_secs(30),
        max_retries: 0,
        retry_backoff: Duration::ZERO,
        max_candidates: None,
    }
}

fn test_client() -> reqwest::Client {
    build_client(&test_policy()).expect("build test upstream client")
}

async fn accept_request(listener: &TcpListener) -> TcpStream {
    let (mut socket, _) = listener.accept().await.expect("accept test connection");
    let mut request = [0_u8; 1024];
    let bytes_read = socket.read(&mut request).await.expect("read test request");
    assert!(bytes_read > 0, "test client must send a request");
    socket
}

async fn accept_request_text(listener: &TcpListener) -> (TcpStream, String) {
    let (mut socket, _) = listener.accept().await.expect("accept test connection");
    let mut request = [0_u8; 2048];
    let bytes_read = socket.read(&mut request).await.expect("read test request");
    assert!(bytes_read > 0, "test client must send a request");
    (
        socket,
        String::from_utf8_lossy(&request[..bytes_read]).into_owned(),
    )
}

async fn respond_ok(socket: &mut TcpStream) {
    socket
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
        .await
        .expect("write test response");
}

fn assert_default_user_agent(request: &str) {
    let request = request.to_ascii_lowercase();
    let expected = format!("user-agent: prelay/{}\r\n", env!("CARGO_PKG_VERSION"));
    assert!(
        request.contains(&expected),
        "expected `{expected}` in upstream request: {request}"
    );
}

#[tokio::test]
async fn direct_upstream_client_sends_default_user_agent() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");

    let server = tokio::spawn(async move {
        let (mut socket, request) = accept_request_text(&listener).await;
        respond_ok(&mut socket).await;
        request
    });

    let response = test_client()
        .get(format!("http://{address}/"))
        .send()
        .await
        .expect("send test request");
    assert!(response.status().is_success());
    let request = server.await.expect("join test server");
    assert_default_user_agent(&request);
}

#[tokio::test]
async fn proxied_upstream_client_sends_default_user_agent() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");

    let server = tokio::spawn(async move {
        let (mut socket, request) = accept_request_text(&listener).await;
        respond_ok(&mut socket).await;
        request
    });

    let client = build_proxied_client(&test_policy(), &format!("http://{address}"))
        .expect("build proxied test client");
    let response = client
        .get("http://upstream.invalid/")
        .send()
        .await
        .expect("send proxied test request");
    assert!(response.status().is_success());
    let request = server.await.expect("join test server");
    assert_default_user_agent(&request);
}

#[tokio::test]
async fn read_timeout_allows_a_stream_that_keeps_flowing() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");

    let server = tokio::spawn(async move {
        let mut socket = accept_request(&listener).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .expect("write response header");
        for _ in 0..CHUNK_COUNT {
            socket
                .write_all(b"5\r\nhello\r\n")
                .await
                .expect("write response chunk");
            tokio::time::sleep(CHUNK_INTERVAL).await;
        }
        socket
            .write_all(b"0\r\n\r\n")
            .await
            .expect("write response terminator");
    });

    let started = Instant::now();
    let response = test_client()
        .get(format!("http://{address}/"))
        .send()
        .await
        .expect("send test request");
    let body = response.text().await.expect("read streaming response body");
    let elapsed = started.elapsed();

    assert_eq!(body, "hello".repeat(CHUNK_COUNT));
    assert!(
        elapsed > TEST_READ_TIMEOUT,
        "stream must outlast the read timeout: {elapsed:?}"
    );
    server.await.expect("join test server");
}

#[tokio::test]
async fn read_timeout_fails_when_a_stream_stalls() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");

    let server = tokio::spawn(async move {
        let mut socket = accept_request(&listener).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n")
            .await
            .expect("write response head");
        std::future::pending::<()>().await;
    });

    let response = test_client()
        .get(format!("http://{address}/"))
        .send()
        .await
        .expect("send test request");
    let started = Instant::now();
    let error = response.text().await.expect_err("stalled stream must fail");
    let elapsed = started.elapsed();

    assert!(
        elapsed >= TEST_READ_TIMEOUT,
        "stall must outlast the read timeout: {elapsed:?}"
    );
    assert!(error.is_timeout(), "expected a timeout error: {error:?}");
    server.abort();
}

#[tokio::test]
async fn response_head_timeout_fails_when_upstream_never_responds() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");

    let server = tokio::spawn(async move {
        let _socket = accept_request(&listener).await;
        std::future::pending::<()>().await;
    });

    let policy = UpstreamPolicy {
        connect_timeout: Duration::from_secs(1),
        read_timeout: Duration::from_millis(150),
        request_timeout: Duration::from_secs(30),
        max_retries: 0,
        retry_backoff: Duration::ZERO,
        max_candidates: None,
    };
    let client = build_client(&policy).expect("build test upstream client");
    let error = send_with_timeout(
        &policy,
        client.post(format!("http://{address}/")).body("{}"),
    )
    .await
    .expect_err("silent upstream must time out before returning headers");

    match error {
        AppError::Upstream {
            status: Some(StatusCode::GATEWAY_TIMEOUT),
            message,
        } => assert!(message.contains("did not return response headers")),
        other => panic!("expected a gateway timeout, got {other:?}"),
    }
    server.abort();
}

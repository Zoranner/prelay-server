use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::http::StatusCode;
use prelay_server::{
    error::AppError,
    outbound::client::{
        build_client, redact_proxy_url, send_with_retry, send_with_timeout, UpstreamPolicy,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn redacts_proxy_credentials_from_display_url() {
    let displayed = redact_proxy_url("http://user:secret@127.0.0.1:7890");

    assert!(!displayed.contains("user"));
    assert!(!displayed.contains("secret"));
    assert!(displayed.contains("127.0.0.1:7890"));
    assert_eq!(redact_proxy_url("not a url"), "[invalid proxy url]");
}

#[tokio::test]
async fn connection_errors_do_not_expose_the_upstream_url() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.expect("accept test connection");
        drop(socket);
    });

    let policy = UpstreamPolicy {
        connect_timeout: Duration::from_secs(1),
        read_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(30),
        max_retries: 0,
        retry_backoff: Duration::ZERO,
        max_candidates: None,
    };
    let client = build_client(&policy).expect("build test upstream client");
    let error = send_with_timeout(
        &policy,
        client
            .post(format!("http://user:secret@{address}/private?token=secret"))
            .body("{}"),
    )
    .await
    .expect_err("a dropped connection must fail");

    match error {
        AppError::Upstream {
            status: None,
            message,
        } => {
            assert_eq!(message, "upstream connect failed");
            assert!(!message.contains("secret"));
            assert!(!message.contains(&address.to_string()));
        }
        other => panic!("expected an upstream error, got {other:?}"),
    }
}

#[tokio::test]
async fn retries_a_retryable_status_on_the_same_http_exchange() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");

    let server = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept test connection");
            let mut request = [0_u8; 1024];
            let _ = socket.read(&mut request).await.expect("read test request");
            let response = if attempt == 0 {
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".as_slice()
            } else {
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".as_slice()
            };
            socket
                .write_all(response)
                .await
                .expect("write test response");
        }
    });

    let policy = UpstreamPolicy {
        connect_timeout: Duration::from_secs(1),
        read_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(30),
        max_retries: 1,
        retry_backoff: Duration::ZERO,
        max_candidates: None,
    };
    let client = build_client(&policy).expect("build test client");
    let response = send_with_retry(
        &policy,
        |_: &AppError| false,
        |status| status == StatusCode::SERVICE_UNAVAILABLE,
        client.get(format!("http://{address}/")),
    )
    .await
    .expect("retry the 503 response");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.expect("read response"), "ok");
    server.await.expect("join test server");
}

#[tokio::test]
async fn does_not_retry_a_candidate_rejection_status() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept test connection");
        let mut request = [0_u8; 1024];
        let _ = socket.read(&mut request).await.expect("read test request");
        seen.fetch_add(1, Ordering::SeqCst);
        socket
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .expect("write test response");
    });

    let policy = UpstreamPolicy {
        connect_timeout: Duration::from_secs(1),
        read_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(30),
        max_retries: 3,
        retry_backoff: Duration::ZERO,
        max_candidates: None,
    };
    let client = build_client(&policy).expect("build test client");
    let response = send_with_retry(
        &policy,
        |_: &AppError| false,
        |status| status == StatusCode::SERVICE_UNAVAILABLE,
        client.get(format!("http://{address}/")),
    )
    .await
    .expect("return the candidate rejection");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    server.await.expect("join test server");
}

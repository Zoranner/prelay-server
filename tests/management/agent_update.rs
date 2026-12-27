use axum::{
    body::{to_bytes, Body},
    http::{header, Request, StatusCode},
};
use prelay_server::outbound::integrations::agent_update::AgentUpdateStore;
use std::path::PathBuf;
use tower::ServiceExt;

use crate::{auth::register, http::request_json, test_context};

fn temporary_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "prelay-agent-update-route-{}",
        uuid::Uuid::new_v4()
    ))
}

#[tokio::test]
async fn agent_update_routes_require_device_credential() {
    let root = temporary_root();
    let context =
        test_context::test_context_with_agent_update(AgentUpdateStore::new(root.clone())).await;

    let (status, error): (StatusCode, serde_json::Value) = request_json(
        &context.app,
        "GET",
        "/api/updates/agent?platform=windows&architecture=x64",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(error["error"]["code"], "invalid_credential");

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn agent_update_routes_serve_available_package() {
    let root = temporary_root();
    let file_name = "OpenAI.Codex_26.1.0_x64.exe";
    let payload = b"installer bytes";
    let version_dir = root.join("windows").join("x64").join("26.1.0");
    tokio::fs::create_dir_all(&version_dir)
        .await
        .expect("create version directory");
    tokio::fs::write(version_dir.join(file_name), payload)
        .await
        .expect("write installer");

    let context =
        test_context::test_context_with_agent_update(AgentUpdateStore::new(root.clone())).await;
    let identity = register(&context.app, "machine-agent-update", "S-1-5-21-100").await;
    let credential = identity["credential"].as_str().expect("credential");

    let (status, response): (StatusCode, serde_json::Value) = request_json(
        &context.app,
        "GET",
        "/api/updates/agent?platform=windows&architecture=x64",
        Some(credential),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["version"], "26.1.0");
    assert_eq!(response["fileName"], file_name);
    assert_eq!(
        response["downloadPath"],
        "/api/updates/agent/download?platform=windows&architecture=x64"
    );

    let request = Request::builder()
        .method("GET")
        .uri("/api/updates/agent/download?platform=windows&architecture=x64")
        .header("authorization", format!("Bearer {credential}"))
        .body(Body::empty())
        .expect("build download request");
    let download = context
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("request download");
    assert_eq!(download.status(), StatusCode::OK);
    assert_eq!(
        download
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/octet-stream")
    );
    let expected_length = payload.len().to_string();
    assert_eq!(
        download
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()),
        Some(expected_length.as_str())
    );
    let expected_disposition = format!("attachment; filename=\"{file_name}\"");
    assert_eq!(
        download
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some(expected_disposition.as_str())
    );
    let body = to_bytes(download.into_body(), usize::MAX)
        .await
        .expect("read download body");
    assert_eq!(&body[..], payload);

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn missing_agent_package_returns_stable_not_found() {
    let root = temporary_root();
    let context =
        test_context::test_context_with_agent_update(AgentUpdateStore::new(root.clone())).await;
    let identity = register(&context.app, "machine-agent-missing", "S-1-5-21-100").await;
    let credential = identity["credential"].as_str().expect("credential");

    let (status, error): (StatusCode, serde_json::Value) = request_json(
        &context.app,
        "GET",
        "/api/updates/agent?platform=windows&architecture=x64",
        Some(credential),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error["error"]["code"], "agent_update_unavailable");

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn client_update_routes_expose_canonical_paths_and_keep_legacy_aliases() {
    let context = test_context::test_context().await;
    let identity = register(&context.app, "machine-client-update-alias", "S-1-5-21-100").await;
    let credential = identity["credential"].as_str().expect("credential");

    for path in [
        "/api/updates/client?platform=windows&architecture=x64",
        "/api/updates/client/download?platform=windows&architecture=x64",
        "/api/client-update?platform=windows&architecture=x64",
        "/api/client-update/download?platform=windows&architecture=x64",
    ] {
        let (status, error): (StatusCode, serde_json::Value) =
            request_json(&context.app, "GET", path, Some(credential), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(
            error["error"]["code"], "client_update_unavailable",
            "{path}"
        );
    }
}

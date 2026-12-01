use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use axum::{http::header, response::IntoResponse, routing::get, Json, Router};
use prelay_protocol::CatalogKind;
use prelay_server::outbound::integrations::extensions::{CatalogError, ExtensionCatalog};

use super::support::serve_catalog;

/// 首个 topics 请求按给定状态失败，之后成功；返回目录和 topics 请求次数。
async fn serve_transient_failure(
    failure: axum::http::StatusCode,
    retry_after: &'static str,
) -> (ExtensionCatalog, Arc<AtomicUsize>) {
    let attempts = Arc::new(AtomicUsize::new(0));
    let topics_attempts = attempts.clone();
    let app = Router::new()
        .route(
            "/api/v1/orgs/agents/repos",
            get(|| async { Json(serde_json::json!([{ "name": "rate-limited" }])) }),
        )
        .route(
            "/api/v1/repos/agents/rate-limited/topics",
            get(move || {
                let attempts = topics_attempts.clone();
                async move {
                    if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        return (
                            failure,
                            [(header::RETRY_AFTER, retry_after)],
                            "transient upstream failure",
                        )
                            .into_response();
                    }
                    Json(serde_json::json!({ "topics": [] })).into_response()
                }
            }),
        )
        .route(
            "/api/v1/repos/agents/rate-limited/tags",
            get(|| async {
                Json(serde_json::json!([{
                    "name": "v1.0.0",
                    "id": "a".repeat(40),
                    "commit": { "sha": "a".repeat(40), "created": "2026-11-27T00:00:00Z" }
                }]))
            }),
        )
        .route(
            "/api/v1/repos/agents/rate-limited/git/trees/:commit_sha",
            get(|| async {
                Json(serde_json::json!({
                    "tree": [{ "path": "skills/demo/SKILL.md", "type": "blob" }]
                }))
            }),
        );
    (serve_catalog(app).await, attempts)
}

#[tokio::test]
async fn retries_a_rate_limited_request_before_failing_the_scan() {
    let (catalog, attempts) =
        serve_transient_failure(axum::http::StatusCode::TOO_MANY_REQUESTS, "0").await;

    assert_eq!(catalog.list(CatalogKind::Plugin).await.unwrap().len(), 1);
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "429 必须重试一次后再判定失败"
    );
}

#[tokio::test]
async fn retries_a_transient_server_error_once() {
    let (catalog, attempts) =
        serve_transient_failure(axum::http::StatusCode::SERVICE_UNAVAILABLE, "0").await;

    assert_eq!(catalog.list(CatalogKind::Plugin).await.unwrap().len(), 1);
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "5xx 必须重试一次后再判定失败"
    );
}

#[tokio::test]
async fn gives_up_when_the_rate_limit_asks_to_wait_too_long() {
    let (catalog, attempts) =
        serve_transient_failure(axum::http::StatusCode::TOO_MANY_REQUESTS, "60").await;

    assert_eq!(
        catalog.list(CatalogKind::Plugin).await.unwrap_err(),
        CatalogError::Unavailable
    );
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "等待时间超过上限时不能重试，避免冷启动被拖住"
    );
}

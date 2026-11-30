use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::StatusCode;
use futures::{stream, StreamExt};
use serde_json::json;

use crate::codec::bridge::stream::{SharedStreamStats, StreamStatsSnapshot};
use crate::service::responses_compat::ResponseCompatibilityRegistry;

use super::compat::{
    is_custom_tool_compat_error, record_compatibility_on_completion, record_compatibility_result,
};

fn stats_with_completion(completed: bool) -> SharedStreamStats {
    Arc::new(Mutex::new(StreamStatsSnapshot {
        completed,
        ..Default::default()
    }))
}

#[test]
fn detects_the_unsupported_input_item_error() {
    let body = json!({
        "error": {
            "code": "unsupported_input_item",
            "message": "input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.",
            "type": "invalid_request_error",
            "param": "input"
        }
    })
    .to_string();

    assert!(is_custom_tool_compat_error(StatusCode::BAD_REQUEST, &body));
}

#[test]
fn ignores_other_bad_requests_and_statuses() {
    let body = json!({
        "error": {
            "code": "invalid_request_error",
            "message": "bad request"
        }
    })
    .to_string();
    assert!(!is_custom_tool_compat_error(StatusCode::BAD_REQUEST, &body));
    assert!(!is_custom_tool_compat_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        &body
    ));

    let unsupported = json!({
        "error": {
            "code": "unsupported_input_item",
            "message": "unsupported input item"
        }
    })
    .to_string();
    assert!(!is_custom_tool_compat_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        &unsupported
    ));
}

#[test]
fn detected_translation_marks_the_compatibility_cache() {
    let registry = ResponseCompatibilityRegistry::default();
    record_compatibility_result(&registry, "provider:model", true, false, true);

    assert!(registry.needs_translation("provider:model"));
}

#[test]
fn validated_native_success_clears_a_stale_compatibility_cache() {
    let registry = ResponseCompatibilityRegistry::default();
    registry.mark_translation("provider:model", std::time::Duration::from_secs(60));

    record_compatibility_result(&registry, "provider:model", false, false, true);

    assert!(!registry.needs_translation("provider:model"));
}

#[test]
fn cached_translation_success_does_not_extend_the_cache() {
    let registry = ResponseCompatibilityRegistry::default();
    registry.mark_translation("provider:model", std::time::Duration::from_secs(60));

    record_compatibility_result(&registry, "provider:model", false, true, true);

    assert!(registry.needs_translation("provider:model"));
}

#[tokio::test]
async fn completed_translated_stream_marks_the_compatibility_cache() {
    let registry = ResponseCompatibilityRegistry::default();
    let source = stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(
        b"data: [DONE]\n\n",
    ))]);

    let chunks = record_compatibility_on_completion(
        source,
        stats_with_completion(true),
        registry.clone(),
        "provider:model".to_string(),
        true,
        true,
        true,
    )
    .collect::<Vec<_>>()
    .await;

    assert_eq!(chunks.len(), 1);
    assert!(registry.needs_translation("provider:model"));
}

#[tokio::test]
async fn incomplete_stream_does_not_mark_the_compatibility_cache() {
    let registry = ResponseCompatibilityRegistry::default();
    let source = stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(
        b"data: [DONE]\n\n",
    ))]);

    record_compatibility_on_completion(
        source,
        stats_with_completion(false),
        registry.clone(),
        "provider:model".to_string(),
        true,
        true,
        true,
    )
    .collect::<Vec<_>>()
    .await;

    assert!(!registry.needs_translation("provider:model"));
}

#[tokio::test]
async fn failed_stream_does_not_mark_the_compatibility_cache() {
    let registry = ResponseCompatibilityRegistry::default();
    let source = stream::iter([Err::<Bytes, _>(std::io::Error::other("stream failed"))]);

    record_compatibility_on_completion(
        source,
        stats_with_completion(true),
        registry.clone(),
        "provider:model".to_string(),
        true,
        true,
        true,
    )
    .collect::<Vec<_>>()
    .await;

    assert!(!registry.needs_translation("provider:model"));
}

#[tokio::test]
async fn dropping_the_stream_before_completion_does_not_mark_the_cache() {
    let registry = ResponseCompatibilityRegistry::default();
    let source = stream::iter([
        Ok::<_, std::io::Error>(Bytes::from_static(b"data: {}\n\n")),
        Ok::<_, std::io::Error>(Bytes::from_static(b"data: [DONE]\n\n")),
    ]);
    let mut tracked = Box::pin(record_compatibility_on_completion(
        source,
        stats_with_completion(true),
        registry.clone(),
        "provider:model".to_string(),
        true,
        true,
        true,
    ));

    let first = tracked.next().await.expect("first chunk");
    assert!(first.is_ok());
    drop(tracked);

    assert!(!registry.needs_translation("provider:model"));
}

#[tokio::test]
async fn completed_native_stream_clears_a_stale_compatibility_cache() {
    let registry = ResponseCompatibilityRegistry::default();
    registry.mark_translation("provider:model", std::time::Duration::from_secs(60));
    let source = stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(
        b"data: [DONE]\n\n",
    ))]);

    record_compatibility_on_completion(
        source,
        stats_with_completion(true),
        registry.clone(),
        "provider:model".to_string(),
        false,
        false,
        true,
    )
    .collect::<Vec<_>>()
    .await;

    assert!(!registry.needs_translation("provider:model"));
}

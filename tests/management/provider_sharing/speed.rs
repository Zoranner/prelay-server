use axum::http::StatusCode;
use prelay_server::{bootstrap as app, test_support::test_state};

use crate::http::request_json;

use super::register_named;

#[tokio::test]
async fn provider_sharing_output_speed_preserves_clears_and_sets() {
    let app = app::router(test_state().await).await.expect("build app");
    let owner = register_named(&app, "speed-owner", "S-1-5-21-speed-owner", "Owner").await;
    let owner_credential = owner["credential"].as_str().expect("owner credential");

    let (status, provider): (StatusCode, serde_json::Value) = request_json(
        &app,
        "POST",
        "/api/providers",
        Some(owner_credential),
        Some(serde_json::json!({
            "name": "Speed Provider",
            "provider_type": "deepseek",
            "base_url": "https://provider.example",
            "api_key": "sk-speed-secret"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let provider_id = provider["id"].as_str().expect("provider id");
    let sharing_path = format!("/api/providers/{provider_id}/sharing");

    let (status, sharing): (StatusCode, serde_json::Value) = request_json(
        &app,
        "PATCH",
        &sharing_path,
        Some(owner_credential),
        Some(serde_json::json!({
            "visibility": "all",
            "users": [],
            "quota": null,
            "output_tokens_per_second": 240
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sharing["output_tokens_per_second"], 240);

    let (status, sharing): (StatusCode, serde_json::Value) = request_json(
        &app,
        "PATCH",
        &sharing_path,
        Some(owner_credential),
        Some(serde_json::json!({
            "visibility": "all",
            "users": [],
            "quota": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        sharing["output_tokens_per_second"], 240,
        "an omitted field must preserve the saved speed"
    );

    let (status, sharing): (StatusCode, serde_json::Value) = request_json(
        &app,
        "PATCH",
        &sharing_path,
        Some(owner_credential),
        Some(serde_json::json!({
            "visibility": "all",
            "users": [],
            "quota": null,
            "output_tokens_per_second": 0
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(sharing["output_tokens_per_second"].is_null());

    let (status, _): (StatusCode, serde_json::Value) = request_json(
        &app,
        "PATCH",
        &sharing_path,
        Some(owner_credential),
        Some(serde_json::json!({
            "visibility": "all",
            "users": [],
            "quota": null,
            "output_tokens_per_second": 240
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, sharing): (StatusCode, serde_json::Value) = request_json(
        &app,
        "PATCH",
        &sharing_path,
        Some(owner_credential),
        Some(serde_json::json!({
            "visibility": "all",
            "users": [],
            "quota": null,
            "output_tokens_per_second": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(sharing["output_tokens_per_second"].is_null());

    let (status, _): (StatusCode, serde_json::Value) = request_json(
        &app,
        "PATCH",
        &sharing_path,
        Some(owner_credential),
        Some(serde_json::json!({
            "visibility": "all",
            "users": [],
            "quota": null,
            "output_tokens_per_second": -1
        })),
    )
    .await;
    assert!(status.is_client_error());
}

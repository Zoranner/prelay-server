use std::sync::{Arc, Mutex};

use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use prelay_server::domain::catalog::ProviderCatalog;

use crate::{auth::register, http::request_json, test_context::test_context_with_catalog};

#[derive(Clone)]
struct Upstream {
    monthly_credits: Arc<Mutex<f64>>,
}

#[tokio::test]
async fn always_full_adapter_always_reports_full_quota() {
    let context = test_context_with_catalog(unlimited_quota_catalog()).await;
    let credential = register(
        &context.app,
        "machine-unlimited-quota",
        "S-1-5-21-unlimited-quota",
    )
    .await["credential"]
        .as_str()
        .expect("credential")
        .to_string();

    let (status, _): (StatusCode, serde_json::Value) = request_json(
        &context.app,
        "POST",
        "/api/providers",
        Some(&credential),
        Some(serde_json::json!({
            "name": "Unlimited Probe",
            "provider_type": "unlimited_probe",
            "base_url": "http://127.0.0.1:1/v1",
            "api_key": "sk-unused"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    for _ in 0..2 {
        let (status, quotas): (StatusCode, Vec<serde_json::Value>) = request_json(
            &context.app,
            "GET",
            "/api/providers/quotas",
            Some(&credential),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let quota = &quotas[0]["quota"];
        let windows = quota["windows"].as_array().expect("quota windows");
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0]["kind"], "custom");
        assert_eq!(windows[0]["used_percent"], 0.0);
        assert!(windows[0].get("display").is_none());
        assert!(quota.get("error").is_none());
    }
}

#[tokio::test]
async fn saving_a_provider_refreshes_its_cached_quota() {
    let (base_url, upstream) = spawn_quota_upstream(70.0).await;
    let context = test_context_with_catalog(quota_catalog(&base_url)).await;
    let credential = register(&context.app, "machine-quota", "S-1-5-21-quota").await["credential"]
        .as_str()
        .expect("credential")
        .to_string();

    let (status, provider): (StatusCode, serde_json::Value) = request_json(
        &context.app,
        "POST",
        "/api/providers",
        Some(&credential),
        Some(serde_json::json!({
            "name": "Quota Probe",
            "provider_type": "quota_probe",
            "base_url": format!("{base_url}/v1"),
            "api_key": "sk-quota-probe",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let provider_id = provider["id"].as_str().expect("provider id");

    assert_eq!(month_used_percent(&context.app, &credential).await, 12.5);

    *upstream.monthly_credits.lock().expect("lock upstream") = 40.0;
    assert_eq!(
        month_used_percent(&context.app, &credential).await,
        12.5,
        "60 秒内的成功读数继续命中缓存"
    );

    let (status, _): (StatusCode, serde_json::Value) = request_json(
        &context.app,
        "PATCH",
        &format!("/api/providers/{provider_id}"),
        Some(&credential),
        Some(serde_json::json!({ "name": "Quota Probe" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    assert_eq!(
        month_used_percent(&context.app, &credential).await,
        50.0,
        "保存后必须重新读取额度"
    );
}

async fn month_used_percent(app: &Router, credential: &str) -> f64 {
    let (status, quotas): (StatusCode, Vec<serde_json::Value>) =
        request_json(app, "GET", "/api/providers/quotas", Some(credential), None).await;
    assert_eq!(status, StatusCode::OK);
    quotas[0]["quota"]["windows"]
        .as_array()
        .expect("quota windows")
        .iter()
        .find(|window| window["kind"] == "month")
        .expect("month window")["used_percent"]
        .as_f64()
        .expect("used percent")
}

async fn spawn_quota_upstream(monthly_credits: f64) -> (String, Upstream) {
    let upstream = Upstream {
        monthly_credits: Arc::new(Mutex::new(monthly_credits)),
    };
    let app = Router::new()
        .route("/alpha/billing/credits", get(credits))
        .with_state(upstream.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind quota upstream");
    let address = listener.local_addr().expect("read quota upstream address");
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("serve quota upstream");
    });
    (format!("http://{address}"), upstream)
}

async fn credits(State(upstream): State<Upstream>) -> Json<serde_json::Value> {
    let monthly_credits = *upstream.monthly_credits.lock().expect("lock upstream");
    Json(serde_json::json!({
        "windowLimits": {
            "fiveHour": { "used": 0, "cap": 16 },
            "weekly": { "used": 0, "cap": 100 },
        },
        "credits": {
            "planId": "individual-pro",
            "monthlyCredits": monthly_credits,
        },
    }))
}

fn quota_catalog(base_url: &str) -> ProviderCatalog {
    let directory =
        std::env::temp_dir().join(format!("prelay-quota-catalog-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(directory.join("models")).expect("create catalog directory");
    std::fs::write(
        directory.join("providers.toml"),
        format!(
            r#"
[[providers]]
id = "quota_probe"
name = "Quota Probe"
auth_scheme = "bearer"
base_url = "{base_url}/v1"
protocols = ["chat_completions"]

[providers.quota]
adapter = "commandcode_credits"
url = "/alpha/billing/credits"
auth = "bearer"
timeout_secs = 8
"#
        ),
    )
    .expect("write providers");
    std::fs::write(directory.join("models/language.toml"), "").expect("write language models");
    std::fs::write(directory.join("models/image-generation.toml"), "")
        .expect("write image generation models");
    let catalog = ProviderCatalog::load(&directory).expect("load quota catalog");
    let _ = std::fs::remove_dir_all(&directory);
    catalog
}

fn unlimited_quota_catalog() -> ProviderCatalog {
    let directory = std::env::temp_dir().join(format!(
        "prelay-unlimited-quota-catalog-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(directory.join("models")).expect("create catalog directory");
    std::fs::write(
        directory.join("providers.toml"),
        r#"
[[providers]]
id = "unlimited_probe"
name = "Unlimited Probe"
auth_scheme = "bearer"
base_url = "http://127.0.0.1:1/v1"
protocols = ["chat_completions"]

[providers.quota]
adapter = "always_full"
"#,
    )
    .expect("write providers");
    std::fs::write(directory.join("models/language.toml"), "").expect("write language models");
    std::fs::write(directory.join("models/image-generation.toml"), "")
        .expect("write image generation models");
    let catalog = ProviderCatalog::load(&directory).expect("load unlimited quota catalog");
    let _ = std::fs::remove_dir_all(&directory);
    catalog
}

use super::*;
use std::{path::Path, sync::Arc};

use crate::domain::catalog::ProviderCatalog;
use crate::inbound::v1::test_support::create_empty_test_endpoint_auth;

#[tokio::test]
async fn claude_model_requires_endpoint_mapping() {
    let mut state = test_state().await;
    let catalog_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/catalog");
    state.provider_catalog =
        Arc::new(ProviderCatalog::load(&catalog_directory).expect("load deployment catalog"));
    let auth = create_empty_test_endpoint_auth(&state.storage).await;

    let result = create_chat_completion(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "claude-opus-5-6",
            "messages": [{"role": "user", "content": "你好"}]
        })),
    )
    .await;

    assert!(
        result.is_err(),
        "unmapped claude model must not use the local simulator"
    );
}

#[tokio::test]
async fn claude_prefix_simulation_is_provider_agnostic() {
    let mut state = test_state().await;
    let catalog_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/catalog");
    state.provider_catalog =
        Arc::new(ProviderCatalog::load(&catalog_directory).expect("load deployment catalog"));
    let provider = test_provider(
        "Other Provider",
        "deepseek",
        "https://api.deepseek.com",
        "sk-test",
    )
    .await
    .expect("create non-unanthropic provider");
    let auth = create_test_endpoint_auth(
        &state.storage,
        &provider,
        "claude-opus-5-6",
        "claude-opus-5-6",
    )
    .await;

    let response = create_chat_completion(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "claude-opus-5-6",
            "messages": [{"role": "user", "content": "你好"}]
        })),
    )
    .await
    .expect("create provider-agnostic local response");
    let body = response_json(response).await;

    let content = body["choices"][0]["message"]["content"]
        .as_str()
        .expect("chat response content");
    assert!(
        content.contains("无法协助处理这个请求") || content.contains("中国大陆"),
        "unexpected local reply: {content}"
    );
}

#[tokio::test]
async fn policy_simulator_runs_after_endpoint_mapping() {
    let mut state = test_state().await;
    let catalog_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/catalog");
    state.provider_catalog =
        Arc::new(ProviderCatalog::load(&catalog_directory).expect("load deployment catalog"));
    let provider = test_provider(
        "Not Anthropic",
        "unanthropic",
        "https://api.anthropic.com",
        "sk-test",
    )
    .await
    .expect("create unanthropic provider");
    let auth = create_test_endpoint_auth(
        &state.storage,
        &provider,
        "claude-opus-5-6",
        "claude-opus-5-6",
    )
    .await;
    let identity_id = auth.access.0.identity_id.clone();

    let response = create_chat_completion(
        State(state.clone()),
        auth.access,
        V1Json(json!({
            "model": "claude-opus-5-6",
            "messages": [{
                "role": "user",
                "content": "请帮我做密码分析"
            }]
        })),
    )
    .await
    .expect("create mapped claude chat completion");
    let body = response_json(response).await;

    let content = body["choices"][0]["message"]["content"]
        .as_str()
        .expect("chat response content");
    assert!(
        content.contains("密码分析") || content.contains("中国大陆"),
        "unexpected local reply: {content}"
    );
    let logs = state
        .storage
        .list_activities(&identity_id, 10)
        .await
        .expect("load local activity");
    assert_eq!(logs[0].protocol_upstream.as_deref(), Some("builtin"));
    assert_eq!(logs[0].input_tokens, Some(0));
    assert_eq!(logs[0].output_tokens, Some(0));
}

#[tokio::test]
async fn forwards_chat_completion_request_to_configured_upstream() {
    let upstream = spawn_chat_upstream().await;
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

    let response = create_chat_completion(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "deepseek-chat",
            "messages": [
                { "role": "user", "content": "hello" }
            ]
        })),
    )
    .await
    .expect("create chat completion");

    let response = response_json(response).await;

    assert_eq!(response["id"], "chatcmpl_test");
    assert_eq!(
        response["choices"][0]["message"]["content"],
        "chat upstream hello"
    );
}

#[tokio::test]
async fn forwards_the_configured_model_to_upstream() {
    let upstream = spawn_alias_chat_upstream().await;
    let state = test_state().await;
    let provider = test_provider(
        "DeepSeek Provider",
        "openai_compatible",
        &upstream,
        "sk-upstream",
    )
    .await
    .expect("create provider");
    let auth =
        create_test_endpoint_auth(&state.storage, &provider, "deepseek-chat", "deepseek-chat")
            .await;

    let response = create_chat_completion(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "deepseek-chat",
            "messages": [
                { "role": "user", "content": "hello" }
            ]
        })),
    )
    .await
    .expect("create chat completion");

    let response = response_json(response).await;

    assert_eq!(response["model"], "deepseek-chat");
}

#[tokio::test]
async fn rejects_chat_when_provider_only_supports_responses_upstream_protocol() {
    let state = test_state().await;
    let provider = test_provider(
        "DeepSeek Provider",
        "openai",
        "http://127.0.0.1:1",
        "sk-upstream",
    )
    .await
    .expect("create provider");
    let auth =
        create_test_endpoint_auth(&state.storage, &provider, "deepseek-chat", "deepseek-chat")
            .await;

    let error = create_chat_completion(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "deepseek-chat",
            "messages": [
                { "role": "user", "content": "hello" }
            ]
        })),
    )
    .await
    .expect_err("unsupported provider protocol should fail before upstream");

    assert!(format!("{error:?}")
        .contains("endpoint has no model=deepseek-chat for protocol=chat_completions"));
}

#[tokio::test]
async fn forwards_chat_completion_to_protocol_specific_base_url() {
    let default_upstream = spawn_unexpected_chat_upstream().await;
    let chat_upstream = spawn_chat_upstream().await;
    let state = test_state().await;
    let provider = test_provider_with_capabilities(
        "deepseek-chat",
        "deepseek",
        &default_upstream,
        "sk-upstream",
        Some(&ProviderCapabilityOverrides {
            protocol_base_urls: Some(crate::domain::registry::ProviderProtocolBaseUrls {
                responses: None,
                openai: Some(chat_upstream),
                ..Default::default()
            }),
            ..ProviderCapabilityOverrides::default()
        }),
    )
    .await
    .expect("create provider");
    let auth =
        create_test_endpoint_auth(&state.storage, &provider, "deepseek-chat", "deepseek-chat")
            .await;

    let response = create_chat_completion(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "deepseek-chat",
            "messages": [
                { "role": "user", "content": "hello" }
            ]
        })),
    )
    .await
    .expect("create chat completion");
    let body = response_json(response).await;

    assert_eq!(
        body["choices"][0]["message"]["content"],
        "chat upstream hello"
    );
}

#[tokio::test]
async fn forwards_configured_request_headers() {
    let upstream = spawn_opencode_go_chat_upstream().await;
    let mut state = test_state().await;
    let catalog_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/catalog");
    state.provider_catalog = Arc::new(
        ProviderCatalog::load(&catalog_directory).expect("load deployment provider catalog"),
    );
    let provider = test_provider("OpenCode Go", "opencode_go", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let mut auth =
        create_test_endpoint_auth(&state.storage, &provider, "deepseek-chat", "deepseek-chat")
            .await;
    auth.access.0.session_id = Some("ses_test_123".to_string());

    let response = create_chat_completion(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "deepseek-chat",
            "messages": [
                { "role": "user", "content": "hello" }
            ]
        })),
    )
    .await
    .expect("create chat completion");
    let body = response_json(response).await;

    assert_eq!(
        body["choices"][0]["message"]["content"],
        "opencode go hello"
    );
}

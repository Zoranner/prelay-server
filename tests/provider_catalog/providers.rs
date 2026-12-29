use std::{fs, path::Path};

use prelay_protocol::{ProviderProtocol, ProviderRating};
use prelay_server::domain::catalog::{
    CatalogRequestHeaderValue, ProviderCatalog, QuotaAdapterKind, QuotaAuth,
};

use super::write_catalog;

#[test]
fn deployment_catalog_orders_providers_by_id() {
    let source =
        fs::read_to_string("config/catalog/providers.toml").expect("read provider catalog");
    let providers = source
        .lines()
        .filter_map(|line| {
            line.strip_prefix("id = \"")
                .and_then(|line| line.strip_suffix('"'))
        })
        .collect::<Vec<_>>();

    assert_eq!(
        providers,
        vec![
            "bigmodel_coding_plan",
            "commandcode",
            "deepseek",
            "gotoken",
            "kimi",
            "minimax",
            "opencode_go",
            "unanthropic",
            "yescode",
        ]
    );
}

#[test]
fn deployment_catalog_declares_quota_adapters() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for (provider_id, adapter) in [
        ("deepseek", QuotaAdapterKind::DeepSeekBalance),
        ("bigmodel_coding_plan", QuotaAdapterKind::GlmCodingPlan),
        ("kimi", QuotaAdapterKind::KimiCodeUsages),
        ("minimax", QuotaAdapterKind::MiniMaxPlan),
        ("commandcode", QuotaAdapterKind::CommandCodeCredits),
        ("opencode_go", QuotaAdapterKind::OpenCodeGoUsage),
    ] {
        let provider = catalog.provider(provider_id).expect("provider");
        assert_eq!(
            provider.quota.as_ref().map(|quota| quota.adapter),
            Some(adapter),
            "{provider_id} quota adapter"
        );
    }
}

#[test]
fn rejects_an_unknown_quota_adapter() {
    let directory = write_catalog(
        "",
        "",
        r#"
[[providers]]
id = "test"
name = "Test"
auth_scheme = "bearer"
base_url = "https://example.test/v1"
protocols = ["chat_completions"]

[providers.quota]
adapter = "unknown"
url = "https://example.test/quota"
"#,
    );

    let error = ProviderCatalog::load(&directory).expect_err("unknown adapter is rejected");
    assert!(error.to_string().contains("额度适配器"));
}

#[test]
fn loads_a_provider_rating_from_the_catalog() {
    let directory = write_catalog(
        "",
        "",
        r#"
[[providers]]
id = "test"
name = "Test"
rating = "AA"
auth_scheme = "bearer"
base_url = "https://example.test/v1"
protocols = ["chat_completions"]
"#,
    );

    let catalog = ProviderCatalog::load(&directory).expect("load rated provider");
    let provider = catalog.provider("test").expect("provider");
    assert_eq!(provider.rating, Some(ProviderRating::Aa));
}

#[test]
fn rejects_an_unknown_provider_rating() {
    let directory = write_catalog(
        "",
        "",
        r#"
[[providers]]
id = "test"
name = "Test"
rating = "S"
auth_scheme = "bearer"
base_url = "https://example.test/v1"
protocols = ["chat_completions"]
"#,
    );

    let error = ProviderCatalog::load(&directory).expect_err("unknown rating is rejected");
    assert!(error.to_string().contains("评级无效"));
}

#[test]
fn deployment_catalog_assigns_provider_ratings() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for (provider_id, rating) in [
        ("deepseek", ProviderRating::Aaa),
        ("bigmodel_coding_plan", ProviderRating::Aa),
        ("kimi", ProviderRating::Aa),
        ("minimax", ProviderRating::Aa),
        ("commandcode", ProviderRating::A),
        ("opencode_go", ProviderRating::Aaa),
        ("gotoken", ProviderRating::C),
        ("yescode", ProviderRating::C),
    ] {
        let provider = catalog.provider(provider_id).expect("provider");
        assert_eq!(provider.rating, Some(rating), "{provider_id} rating");
    }
}

#[test]
fn deployment_catalog_configures_yescode() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");
    let provider = catalog.provider("yescode").expect("YesCode provider");

    assert_eq!(provider.name, "YesCode 套餐");
    assert_eq!(provider.base_url, "https://co.yes.vg/v1");
    assert_eq!(
        provider.protocols,
        vec![
            ProviderProtocol::ChatCompletions,
            ProviderProtocol::Responses,
        ]
    );
    assert_eq!(
        provider.language_models,
        vec![
            "gpt-6.3-astra".to_string(),
            "gpt-6.2-sol".to_string(),
            "gpt-6.1-terra".to_string(),
            "gpt-6-luna".to_string(),
        ]
    );
}

#[test]
fn loads_a_raw_quota_declaration() {
    let directory = write_catalog(
        "",
        "",
        r#"
[[providers]]
id = "test"
name = "Test"
auth_scheme = "bearer"
base_url = "https://example.test/v1"
protocols = ["chat_completions"]

[providers.quota]
adapter = "glm_coding_plan"
url = "https://example.test/quota"
auth = "raw"
timeout_secs = 6
"#,
    );

    let catalog = ProviderCatalog::load(&directory).expect("load raw quota");
    let quota = catalog
        .provider("test")
        .and_then(|provider| provider.quota.as_ref())
        .expect("quota");
    assert_eq!(quota.auth, QuotaAuth::Raw);
    assert_eq!(quota.timeout_secs, 6);
}

#[test]
fn deployment_catalog_excludes_retired_claude_models() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for model_id in [
        "claude-fable-5-1",
        "claude-fable-5",
        "claude-opus-5-5",
        "claude-opus-5",
        "claude-sonnet-5-5",
        "claude-sonnet-5",
    ] {
        assert!(
            catalog.language_model(model_id).is_none(),
            "{model_id} should be retired"
        );
    }
}

#[test]
fn deployment_catalog_excludes_shut_down_gpt_image_1() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    assert!(catalog.image_generation_model("gpt-image-1").is_none());
    assert!(catalog.image_generation_model("gpt-image-2").is_some());
}

#[test]
fn deployment_catalog_configures_opencode_go() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");
    let provider = catalog
        .provider("opencode_go")
        .expect("OpenCode Go provider");

    assert_eq!(provider.name, "OpenCode Go");
    assert_eq!(
        provider.base_url,
        "https://opencode.ai/inference/go/openai/v1"
    );
    assert_eq!(
        provider.protocols,
        vec![
            ProviderProtocol::ChatCompletions,
            ProviderProtocol::Responses,
        ]
    );
    assert_eq!(provider.request_headers.len(), 1);
    assert_eq!(
        provider.request_headers[0].name.as_str(),
        "x-opencode-session"
    );
    assert_eq!(
        provider.request_headers[0].value,
        CatalogRequestHeaderValue::SessionId
    );
    assert_eq!(catalog.provider_request_headers("opencode_go").len(), 1);
    assert!(catalog.provider_request_headers("deepseek").is_empty());
    assert_eq!(
        provider.language_models,
        vec![
            "deepseek-flash",
            "deepseek-v4-pro",
            "k3.1-pro",
            "MiniMax-M4",
            "MiniMax-M3.1-Flash",
            "gpt-6-luna",
            "qwen4-max",
            "qwen3.8-flash",
            "glm-5.4",
            "glm-5.3-flash",
        ]
    );
    assert_eq!(
        catalog.provider_upstream_model("opencode_go", "deepseek-flash"),
        "deepseek-v4.1-flash"
    );
    assert_eq!(
        catalog.provider_upstream_model("opencode_go", "k3.1-pro"),
        "kimi-k3.1-pro"
    );
    assert_eq!(
        catalog.provider_upstream_model("opencode_go", "MiniMax-M4"),
        "minimax-m4"
    );
    assert_eq!(
        catalog.provider_upstream_model("opencode_go", "MiniMax-M3.1-Flash"),
        "minimax-m3.1-flash"
    );
}

#[test]
fn deployment_catalog_configures_unanthropic_models() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");
    let anthropic = catalog
        .provider("unanthropic")
        .expect("unanthropic provider");

    assert_eq!(anthropic.name, "Not Anthropic");
    assert_eq!(
        anthropic.language_models,
        vec![
            "claude-opus-5-6".to_string(),
            "claude-sonnet-5-6".to_string(),
            "claude-haiku-5-5".to_string(),
            "claude-fable-5-2".to_string(),
        ]
    );
    for (model_id, display_name) in [
        ("claude-opus-5-6", "Claude Opus 5.6"),
        ("claude-sonnet-5-6", "Claude Sonnet 5.6"),
        ("claude-haiku-5-5", "Claude Haiku 5.5"),
        ("claude-fable-5-2", "Claude Fable 5.2"),
    ] {
        assert_eq!(
            catalog
                .language_model(model_id)
                .expect("registered Claude model")
                .display_name,
            display_name
        );
    }
    assert_eq!(
        anthropic.quota.as_ref().map(|quota| quota.adapter),
        Some(QuotaAdapterKind::AlwaysFull)
    );
}

#[test]
fn rejects_vendor_ids_with_surrounding_whitespace() {
    let directory = write_catalog(
        r#"
[[models]]
id = "text-model"
vendor_id = " openai "
display_name = "Text model"
"#,
        "",
        "",
    );

    let error = ProviderCatalog::load(&directory).expect_err("reject padded vendor ID");
    assert!(error.to_string().contains("厂商 ID 无效"));
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

#[test]
fn rejects_provider_protocols_out_of_standard_order() {
    let directory = write_catalog(
        r#"
[[models]]
id = "text-model"
display_name = "Text model"
reasoning_efforts = ["none", "low", "medium", "high", "xhigh", "max"]
default_reasoning_effort = "medium"
"#,
        "",
        r#"
[[providers]]
id = "provider"
name = "Provider"
auth_scheme = "bearer"
base_url = "https://api.example.com/v1"
protocols = ["responses", "chat_completions"]
language_models = ["text-model"]
"#,
    );

    let error = ProviderCatalog::load(&directory).expect_err("reject unordered protocols");

    assert!(error.to_string().contains("protocols"));
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

use std::path::Path;

use prelay_server::domain::catalog::ProviderCatalog;

const CLAUDE_MODELS: [(&str, &str); 4] = [
    ("claude-opus-5-6", "medium"),
    ("claude-sonnet-5-6", "medium"),
    ("claude-haiku-5-5", "medium"),
    ("claude-fable-5-2", "high"),
];

#[test]
fn deployment_catalog_declares_codex_model_profile_required_fields() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for model in catalog.language_models() {
        assert!(
            model.support_verbosity.is_some(),
            "{} missing support_verbosity",
            model.id
        );
        assert!(
            model.truncation_policy.is_some(),
            "{} missing truncation_policy",
            model.id
        );
    }
}

#[test]
fn deployment_catalog_declares_claude_model_capabilities() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for (model_id, default_effort) in CLAUDE_MODELS {
        let model = catalog
            .language_model(model_id)
            .expect("registered Claude model");
        let expected_efforts = ["low", "medium", "high", "xhigh", "max"]
            .map(str::to_string)
            .to_vec();

        assert_eq!(
            model.reasoning_efforts,
            Some(expected_efforts),
            "{model_id}"
        );
        assert_eq!(
            model.default_reasoning_effort.as_deref(),
            Some(default_effort),
            "{model_id}"
        );
        assert_eq!(model.context_window, Some(1_000_000), "{model_id}");
        assert_eq!(model.max_context_window, Some(1_000_000), "{model_id}");
        assert_eq!(
            model.effective_context_window_percent,
            Some(60),
            "{model_id}"
        );
        assert_eq!(
            model.input_modalities,
            Some(vec!["text".to_string(), "image".to_string()]),
            "{model_id}"
        );
        assert_eq!(model.supports_parallel_tool_calls, Some(true), "{model_id}");
        assert_eq!(model.support_verbosity, Some(false), "{model_id}");
        assert_eq!(
            model.apply_patch_tool_type.as_deref(),
            Some("freeform"),
            "{model_id}"
        );
        assert_eq!(
            model.web_search_tool_type.as_deref(),
            Some("text"),
            "{model_id}"
        );
        assert_eq!(
            model
                .truncation_policy
                .as_ref()
                .map(|policy| (policy.mode.as_str(), policy.limit)),
            Some(("tokens", 10000)),
            "{model_id}"
        );
        assert_eq!(
            model.default_reasoning_summary.as_deref(),
            Some("none"),
            "{model_id}"
        );
        assert_eq!(model.visibility.as_deref(), Some("list"), "{model_id}");
        assert_eq!(model.supported_in_api, Some(true), "{model_id}");
        assert_eq!(
            model.experimental_supported_tools,
            Some(Vec::new()),
            "{model_id}"
        );
    }
}

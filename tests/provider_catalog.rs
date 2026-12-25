use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use prelay_protocol::ProviderProtocol;
use prelay_server::domain::catalog::{ProviderCatalog, ProviderStatus};

#[path = "provider_catalog/claude_models.rs"]
mod claude_models;
#[path = "provider_catalog/headers.rs"]
mod headers;
#[path = "provider_catalog/instructions.rs"]
mod instructions;
#[path = "provider_catalog/providers.rs"]
mod providers;
#[path = "provider_catalog/upstream_models.rs"]
mod upstream_models;

static CATALOG_DIRECTORY_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

fn write_catalog(language_models: &str, image_generation_models: &str, providers: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "prelay-provider-catalog-{}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos(),
        CATALOG_DIRECTORY_SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    fs::create_dir_all(&directory).expect("create temporary catalog directory");
    let models_directory = directory.join("models");
    fs::create_dir_all(&models_directory).expect("create models directory");
    fs::write(models_directory.join("language.toml"), language_models)
        .expect("write language models catalog");
    fs::write(
        models_directory.join("image-generation.toml"),
        image_generation_models,
    )
    .expect("write image generation models catalog");
    fs::write(directory.join("providers.toml"), providers).expect("write provider catalog");
    directory
}

#[test]
fn loads_the_deployment_catalog() {
    ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");
}

#[test]
fn deployment_catalog_uses_dedicated_gpt_instruction_templates() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for model_id in [
        "gpt-6-luna",
        "gpt-6.3-astra",
        "gpt-6.2-sol",
        "gpt-6.1-terra",
    ] {
        let model = catalog.language_model(model_id).expect("gpt model");
        let template =
            fs::read_to_string(format!("config/catalog/models/instructions/{model_id}.md"))
                .expect("instruction template");
        assert_eq!(
            model.base_instructions.as_deref(),
            Some(template.as_str()),
            "{model_id} should use its dedicated instruction template"
        );
    }
}

#[test]
fn deployment_catalog_configures_gpt_6_3_astra() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    let model = catalog
        .language_model("gpt-6.3-astra")
        .expect("gpt 6.3 astra model");
    assert_eq!(model.display_name, "GPT-6.3 Astra");
    assert_eq!(model.vendor_id.as_deref(), Some("openai"));
    assert_eq!(model.context_window, Some(1_050_000));
    assert_eq!(model.max_context_window, Some(1_050_000));
    assert_eq!(model.effective_context_window_percent, Some(60));
    assert_eq!(
        model.reasoning_efforts,
        Some(
            ["low", "medium", "high", "xhigh", "max"]
                .map(str::to_string)
                .to_vec()
        )
    );
    assert!(catalog.language_model("gpt-6.2-astra").is_none());

    let provider = catalog
        .provider("commandcode")
        .expect("commandcode provider");
    assert!(provider
        .language_models
        .iter()
        .any(|id| id == "gpt-6.3-astra"));
}

#[test]
fn deployment_catalog_uses_total_context_windows_for_gpt_models() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for model_id in [
        "gpt-6.3-astra",
        "gpt-6.2-sol",
        "gpt-6.1-terra",
        "gpt-6-luna",
    ] {
        let model = catalog.language_model(model_id).expect("gpt model");
        assert_eq!(model.context_window, Some(1_050_000));
        assert_eq!(model.max_context_window, Some(1_050_000));
        assert_eq!(model.effective_context_window_percent, Some(60));
    }
}

#[test]
fn deployment_catalog_gpt_reasoning_efforts_match_official_support() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for model_id in ["gpt-6.1-terra", "gpt-6-luna"] {
        let model = catalog.language_model(model_id).expect("gpt model");
        let efforts = model.reasoning_efforts.as_deref().unwrap_or_default();
        assert!(
            efforts.iter().any(|effort| effort.as_str() == "none"),
            "{model_id} should expose none"
        );
    }

    for model_id in ["gpt-6.2-sol", "gpt-6.3-astra"] {
        let model = catalog.language_model(model_id).expect("gpt model");
        let efforts = model.reasoning_efforts.as_deref().unwrap_or_default();
        assert!(
            !efforts.iter().any(|effort| effort.as_str() == "none"),
            "{model_id} should not expose none"
        );
    }
}

#[test]
fn deployment_catalog_image_models_accept_image_input() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for model_id in ["gpt-image-2", "gpt-image-1.5"] {
        let model = catalog
            .image_generation_model(model_id)
            .expect("image generation model");
        assert_eq!(
            model.input_modalities,
            Some(vec!["text".to_string(), "image".to_string()])
        );
        assert_eq!(model.output_modalities, Some(vec!["image".to_string()]));
    }
}

#[test]
fn deployment_catalog_declares_context_limits_consistently() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for model in catalog.language_models() {
        if model.vendor_id.as_deref() == Some("prelay") {
            continue;
        }
        let context_window = model.context_window.expect("context window");
        assert!(context_window > 0);
        assert!(model
            .max_context_window
            .is_some_and(|maximum| maximum >= context_window));
        assert!(model.effective_context_window_percent.is_some());
    }

    assert_eq!(
        catalog
            .language_model("glm-5.4")
            .expect("glm-5.4")
            .effective_context_window_percent,
        Some(50)
    );
    assert_eq!(
        catalog
            .language_model("qwen4-max")
            .expect("qwen4-max")
            .context_window,
        Some(1_000_000)
    );
    assert_eq!(
        catalog
            .language_model("qwen4-max")
            .expect("qwen4-max")
            .max_context_window,
        Some(1_000_000)
    );
}

#[test]
fn deployment_catalog_configures_kimi_k3_2_flash() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    let model = catalog
        .language_model("k3.2-flash")
        .expect("kimi k3.2 flash model");
    assert_eq!(model.display_name, "Kimi K3.2 Flash");
    assert_eq!(model.default_reasoning_effort.as_deref(), Some("high"));
    assert_eq!(
        model.input_modalities,
        Some(vec!["text".to_string(), "image".to_string()])
    );
    assert!(catalog
        .provider("kimi")
        .expect("kimi provider")
        .language_models
        .contains(&"k3.2-flash".to_string()));
    assert_eq!(
        catalog.provider_upstream_model("kimi", "k3.2-flash"),
        "k3.2-flash"
    );
}

#[test]
fn deployment_catalog_excludes_retired_gpt_5_6_models() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    for model_id in ["gpt-5.6-luna", "gpt-5.6-terra", "gpt-5.6-sol"] {
        assert!(
            catalog.language_model(model_id).is_none(),
            "{model_id} should be retired"
        );
    }
}

#[test]
fn deployment_catalog_excludes_retired_supergpt_provider() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    assert!(catalog.provider("supergpt").is_none());
}

#[test]
fn deployment_catalog_excludes_retired_qwen_token_plan_provider() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    assert!(catalog.provider("qwen_token_plan").is_none());
}

#[test]
fn deployment_catalog_keeps_gotoken_active() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    let gotoken = catalog.provider("gotoken").expect("gotoken entry");
    assert_eq!(gotoken.status, ProviderStatus::Active);
}

#[test]
fn deployment_catalog_exposes_gpt_models_through_gotoken() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");
    let gotoken = catalog.provider("gotoken").expect("gotoken entry");

    let language_models = [
        "gpt-6.3-astra",
        "gpt-6.2-sol",
        "gpt-6.1-terra",
        "gpt-6-luna",
    ];
    assert_eq!(
        gotoken.language_models,
        vec![
            "gpt-6.3-astra".to_string(),
            "gpt-6.2-sol".to_string(),
            "gpt-6.1-terra".to_string(),
            "gpt-6-luna".to_string(),
        ]
    );
    assert_eq!(
        gotoken.image_generation_models,
        vec!["gpt-image-2".to_string(), "gpt-image-1.5".to_string()]
    );

    for model_id in language_models {
        assert!(gotoken.language_models.contains(&model_id.to_string()));
        assert!(catalog.language_model(model_id).is_some());
    }
    assert!(gotoken
        .image_generation_models
        .contains(&"gpt-image-2".to_string()));
    assert!(!gotoken
        .image_generation_models
        .contains(&"gpt-image-1".to_string()));
}

#[test]
fn deployment_catalog_orders_provider_models_by_vendor() {
    let catalog =
        ProviderCatalog::load(Path::new("config/catalog")).expect("load deployment catalog");

    assert_eq!(
        catalog
            .provider("deepseek")
            .expect("deepseek")
            .language_models,
        vec!["deepseek-flash".to_string(), "deepseek-v4-pro".to_string()]
    );
    let commandcode = catalog.provider("commandcode").expect("commandcode");
    assert_eq!(
        commandcode.language_models,
        vec![
            "deepseek-flash".to_string(),
            "deepseek-v4-pro".to_string(),
            "k3.1-pro".to_string(),
            "MiniMax-M4".to_string(),
            "MiniMax-M3.1-Flash".to_string(),
            "gpt-6.3-astra".to_string(),
            "gpt-6.2-sol".to_string(),
            "gpt-6.1-terra".to_string(),
            "gpt-6-luna".to_string(),
            "qwen4-max".to_string(),
            "qwen3.8-flash".to_string(),
            "glm-5.4".to_string(),
            "glm-5.3-flash".to_string(),
        ]
    );
    let opencode_go = catalog.provider("opencode_go").expect("opencode_go");
    assert_eq!(
        opencode_go.language_models,
        vec![
            "deepseek-flash".to_string(),
            "deepseek-v4-pro".to_string(),
            "k3.1-pro".to_string(),
            "MiniMax-M4".to_string(),
            "MiniMax-M3.1-Flash".to_string(),
            "gpt-6-luna".to_string(),
            "qwen4-max".to_string(),
            "qwen3.8-flash".to_string(),
            "glm-5.4".to_string(),
            "glm-5.3-flash".to_string(),
        ]
    );
}

#[test]
fn deployment_catalog_orders_model_files_by_vendor() {
    let ids = |path: &str| {
        fs::read_to_string(path)
            .expect("read model catalog")
            .lines()
            .filter_map(|line| {
                line.strip_prefix("id = \"")
                    .and_then(|line| line.strip_suffix('"'))
            })
            .map(str::to_string)
            .collect::<Vec<_>>()
    };

    assert_eq!(
        ids("config/catalog/models/language.toml"),
        vec![
            "claude-opus-5-6",
            "claude-sonnet-5-6",
            "claude-haiku-5-5",
            "claude-fable-5-2",
            "deepseek-flash",
            "deepseek-v4-pro",
            "k3.2-flash",
            "k3.1-pro",
            "k3.1-pro-highspeed",
            "MiniMax-M4",
            "MiniMax-M3.1-Flash",
            "gpt-6.3-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-6-luna",
            "qwen4-max",
            "qwen3.8-flash",
            "glm-5.4",
            "glm-5.3-flash",
        ]
    );
    assert_eq!(
        ids("config/catalog/models/image-generation.toml"),
        vec!["gpt-image-2", "gpt-image-1.5"]
    );
}

#[test]
fn loads_typed_models_and_ordered_provider_protocols() {
    let directory = write_catalog(
        "",
        r#"
[[models]]
id = "image-model"
vendor_id = "openai"
display_name = "Image model"
input_modalities = ["text"]
output_modalities = ["image"]
"#,
        r#"
[[providers]]
id = "provider"
name = "Provider"
auth_scheme = "bearer"
base_url = "https://api.example.com/v1"
protocols = ["chat_completions", "responses", "images_generations"]
image_generation_models = ["image-model"]
"#,
    );

    let catalog = ProviderCatalog::load(&directory).expect("load valid catalog");

    assert_eq!(
        catalog
            .image_generation_model("image-model")
            .expect("image model")
            .output_modalities,
        Some(vec!["image".to_string()])
    );
    assert_eq!(
        catalog
            .image_generation_model("image-model")
            .expect("image model")
            .vendor_id
            .as_deref(),
        Some("openai")
    );
    assert_eq!(
        catalog.provider("provider").expect("provider").protocols,
        vec![
            ProviderProtocol::ChatCompletions,
            ProviderProtocol::Responses,
            ProviderProtocol::ImagesGenerations,
        ]
    );
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

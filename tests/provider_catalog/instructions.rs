use std::fs;

use prelay_server::domain::catalog::ProviderCatalog;

use super::write_catalog;

#[test]
fn rejects_default_reasoning_effort_when_model_has_no_reasoning_efforts() {
    let directory = write_catalog(
        r#"
[[models]]
id = "text-model"
display_name = "Text model"
reasoning_efforts = []
default_reasoning_effort = "max"
"#,
        "",
        r#"
[[providers]]
id = "provider"
name = "Provider"
auth_scheme = "bearer"
base_url = "https://api.example.com/v1"
protocols = ["chat_completions"]
language_models = ["text-model"]
"#,
    );

    let error = ProviderCatalog::load(&directory).expect_err("reject inconsistent reasoning");

    assert!(error.to_string().contains("默认思考档位无效"));
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

#[test]
fn loads_instructions_from_model_file_when_unset() {
    let directory = write_catalog(
        r#"
[[models]]
id = "text-model"
display_name = "Text model"
base_instructions = ""
"#,
        "",
        "",
    );
    let instructions = directory.join("models/instructions");
    fs::create_dir_all(&instructions).expect("create instructions directory");
    fs::write(instructions.join("text-model.md"), "File instructions.\n")
        .expect("write instruction file");

    let catalog = ProviderCatalog::load(&directory).expect("load catalog");

    assert_eq!(
        catalog
            .language_model("text-model")
            .and_then(|model| model.base_instructions.as_deref()),
        Some("File instructions.\n")
    );
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

#[test]
fn configured_base_instructions_win_over_model_file() {
    let directory = write_catalog(
        r#"
[[models]]
id = "text-model"
display_name = "Text model"
base_instructions = "Configured instructions."
"#,
        "",
        "",
    );
    let instructions = directory.join("models/instructions");
    fs::create_dir_all(&instructions).expect("create instructions directory");
    fs::write(instructions.join("text-model.md"), "File instructions.\n")
        .expect("write instruction file");

    let catalog = ProviderCatalog::load(&directory).expect("load catalog");

    assert_eq!(
        catalog
            .language_model("text-model")
            .and_then(|model| model.base_instructions.as_deref()),
        Some("Configured instructions.")
    );
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

#[test]
fn falls_back_to_default_instruction_file() {
    let directory = write_catalog(
        r#"
[[models]]
id = "text-model"
display_name = "Text model"
"#,
        "",
        "",
    );
    let instructions = directory.join("models/instructions");
    fs::create_dir_all(&instructions).expect("create instructions directory");
    fs::write(instructions.join("_default.md"), "Default instructions.\n")
        .expect("write default instruction file");

    let catalog = ProviderCatalog::load(&directory).expect("load catalog");

    assert_eq!(
        catalog
            .language_model("text-model")
            .and_then(|model| model.base_instructions.as_deref()),
        Some("Default instructions.\n")
    );
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

#[test]
fn model_instruction_file_wins_over_default() {
    let directory = write_catalog(
        r#"
[[models]]
id = "text-model"
display_name = "Text model"
"#,
        "",
        "",
    );
    let instructions = directory.join("models/instructions");
    fs::create_dir_all(&instructions).expect("create instructions directory");
    fs::write(instructions.join("text-model.md"), "File instructions.\n")
        .expect("write instruction file");
    fs::write(instructions.join("_default.md"), "Default instructions.\n")
        .expect("write default instruction file");

    let catalog = ProviderCatalog::load(&directory).expect("load catalog");

    assert_eq!(
        catalog
            .language_model("text-model")
            .and_then(|model| model.base_instructions.as_deref()),
        Some("File instructions.\n")
    );
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

#[test]
fn keeps_base_instructions_unset_without_model_file() {
    let directory = write_catalog(
        r#"
[[models]]
id = "text-model"
display_name = "Text model"
"#,
        "",
        "",
    );

    let catalog = ProviderCatalog::load(&directory).expect("load catalog");

    assert_eq!(
        catalog
            .language_model("text-model")
            .and_then(|model| model.base_instructions.as_deref()),
        None
    );
    fs::remove_dir_all(directory).expect("remove temporary catalog directory");
}

#[test]
fn customized_instructions_cover_runtime_contract_without_team_rules() {
    let instruction_files = [
        (
            "deepseek-flash",
            include_str!("../../config/catalog/models/instructions/deepseek-flash.md"),
        ),
        (
            "deepseek-v4-pro",
            include_str!("../../config/catalog/models/instructions/deepseek-v4-pro.md"),
        ),
    ];

    for (name, instructions) in instruction_files {
        for required in [
            "apply_patch",
            "AGENTS.md",
            "SKILL.md",
            "阶段结论",
            "简单问题",
            "拦截信息",
            "未覆盖边界",
            "提问、质疑和要方案不构成修改授权",
            "先回答并停下",
            "先做只读取证",
        ] {
            assert!(
                instructions.contains(required),
                "{name} 基础指令缺少运行契约内容：{required}"
            );
        }

        for forbidden in [
            "## 核心原则",
            "## 协作与委派",
            "## 提交与发布",
            "## 文档与产物",
            "## DeepSeek 特有约束",
        ] {
            assert!(
                !instructions.contains(forbidden),
                "{name} 基础指令不应复制规则包章节：{forbidden}"
            );
        }

        assert!(
            !instructions.contains("Prelay"),
            "{name} 基础指令不应绑定具体分发产品"
        );

        assert!(
            !instructions.contains("大量文件"),
            "{name} 基础指令不应为破坏性操作留下数量漏洞"
        );

        assert!(
            !instructions.contains("\n\n\n"),
            "{name} 基础指令不应包含连续空行"
        );

        assert!(
            instructions.chars().count() < 3000,
            "{name} 基础指令体量过大，疑似重新承担规则包职责"
        );
    }

    assert_eq!(
        include_str!("../../config/catalog/models/instructions/deepseek-flash.md"),
        include_str!("../../config/catalog/models/instructions/deepseek-v4-pro.md"),
        "两份 DeepSeek 基础指令应保持一致"
    );
}

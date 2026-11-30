use prelay_protocol::{CatalogKind, ExtensionKind};
use prelay_server::outbound::integrations::extensions::{
    classify_paths, policy_from_topics, versions_from_tags, ExtensionCatalogConfig, GiteaTag,
    TopicPolicy,
};

#[test]
fn classifies_rule_plugin_and_hook_packages_by_standard_directories() {
    assert_eq!(classify_paths(&[".codex-plugin/plugin.json"]), None);
    assert_eq!(classify_paths(&[".prelay.json"]), None);
    assert_eq!(classify_paths(&["hooks/OTHER.json"]), None);
    assert_eq!(classify_paths(&["hooks/scripts/session-start.sh"]), None);

    let multi = classify_paths(&["server.json", "skills/server/SKILL.md"]).unwrap();
    assert_eq!(multi.catalog_kind, CatalogKind::Plugin);
    assert_eq!(multi.artifacts.len(), 2);
    assert_eq!(multi.artifacts[0].kind, ExtensionKind::Mcp);
    assert_eq!(multi.artifacts[1].kind, ExtensionKind::Skill);

    let skill = classify_paths(&["skills/engineering/SKILL.md", "AGENTS.md"]).unwrap();
    assert_eq!(skill.catalog_kind, CatalogKind::Plugin);
    assert_eq!(skill.artifacts.len(), 1);
    assert_eq!(skill.artifacts[0].kind, ExtensionKind::Skill);

    let rule = classify_paths(&["AGENTS.md"]).unwrap();
    assert_eq!(rule.catalog_kind, CatalogKind::Rule);
    assert_eq!(rule.artifacts.len(), 1);
    assert_eq!(rule.artifacts[0].kind, ExtensionKind::Rule);

    let hook = classify_paths(&["hooks/hooks.json"]).unwrap();
    assert_eq!(hook.catalog_kind, CatalogKind::Plugin);
    assert_eq!(hook.artifacts.len(), 1);
    assert_eq!(hook.artifacts[0].kind, ExtensionKind::Hook);
    assert_eq!(hook.artifacts[0].paths, vec!["hooks/hooks.json"]);

    let hooks = classify_paths(&[
        ".prelay.json",
        "AGENTS.md",
        "hooks/hooks.json",
        "hooks/other.json",
        "hooks/scripts/session-start.sh",
    ])
    .unwrap();
    assert_eq!(hooks.catalog_kind, CatalogKind::Plugin);
    assert_eq!(hooks.artifacts.len(), 1);
    assert_eq!(hooks.artifacts[0].kind, ExtensionKind::Hook);
    assert_eq!(
        hooks.artifacts[0].paths,
        vec![
            "hooks/hooks.json",
            "hooks/other.json",
            "hooks/scripts/session-start.sh"
        ]
    );
    assert_eq!(hooks.artifact_summaries()[0].file_count, 3);

    let unsafe_hook =
        classify_paths(&["hooks/hooks.json", "hooks/../escape.sh", "hooks//empty"]).unwrap();
    assert_eq!(unsafe_hook.artifacts.len(), 1);
    assert_eq!(unsafe_hook.artifacts[0].paths, vec!["hooks/hooks.json"]);

    assert_eq!(classify_paths(&["README.md"]), None);
}

#[test]
fn classifies_hook_artifacts_together_with_skill_and_mcp() {
    let all = classify_paths(&[
        "server.json",
        "skills/a/SKILL.md",
        "hooks/hooks.json",
        "hooks/scripts/run.sh",
    ])
    .unwrap();
    assert_eq!(all.catalog_kind, CatalogKind::Plugin);
    assert_eq!(all.artifacts.len(), 3);
    assert_eq!(all.artifacts[0].kind, ExtensionKind::Mcp);
    assert_eq!(all.artifacts[0].paths, vec!["server.json"]);
    assert_eq!(all.artifacts[1].kind, ExtensionKind::Skill);
    assert_eq!(all.artifacts[2].kind, ExtensionKind::Hook);
    assert_eq!(
        all.artifacts[2].paths,
        vec!["hooks/hooks.json", "hooks/scripts/run.sh"]
    );
}

#[test]
fn classifies_hook_with_mcp_and_with_skill() {
    let with_mcp = classify_paths(&["server.json", "hooks/hooks.json"]).unwrap();
    assert_eq!(with_mcp.artifacts.len(), 2);
    assert_eq!(with_mcp.artifacts[0].kind, ExtensionKind::Mcp);
    assert_eq!(with_mcp.artifacts[1].kind, ExtensionKind::Hook);
    assert_eq!(with_mcp.artifacts[1].paths, vec!["hooks/hooks.json"]);

    let with_skill = classify_paths(&["skills/a/SKILL.md", "hooks/hooks.json"]).unwrap();
    assert_eq!(with_skill.artifacts.len(), 2);
    assert_eq!(with_skill.artifacts[0].kind, ExtensionKind::Skill);
    assert_eq!(with_skill.artifacts[1].kind, ExtensionKind::Hook);
    assert_eq!(with_skill.artifacts[1].paths, vec!["hooks/hooks.json"]);
}

#[test]
fn keeps_only_fixed_semantic_release_tags_in_descending_order() {
    let versions = versions_from_tags(vec![
        GiteaTag::new(
            "v1.0.0",
            "a".repeat(40),
            Some("a".repeat(40)),
            Some("2026-08-27T08:30:00Z".to_string()),
        ),
        GiteaTag::new(
            "v1.2.0",
            "b".repeat(40),
            Some("b".repeat(40)),
            Some("2026-08-28T08:30:00Z".to_string()),
        ),
        GiteaTag::new(
            "main",
            "c".repeat(40),
            Some("c".repeat(40)),
            Some("2026-08-29T08:30:00Z".to_string()),
        ),
    ]);

    assert_eq!(
        versions
            .iter()
            .map(|version| version.tag.as_str())
            .collect::<Vec<_>>(),
        vec!["v1.2.0", "v1.0.0"]
    );
}

#[test]
fn extension_catalog_configuration_uses_its_own_environment_domain() {
    let config = ExtensionCatalogConfig::new(
        "https://git.example.test/",
        "agents",
        Some("read-token".to_string()),
        300,
    )
    .expect("valid extension catalog configuration");

    assert_eq!(config.gitea_url(), "https://git.example.test");
    assert_eq!(config.organization(), "agents");
    assert_eq!(config.cache_ttl().as_secs(), 300);
    assert!(ExtensionCatalogConfig::new("not-a-url", "agents", None, 300).is_err());
    assert!(
        ExtensionCatalogConfig::new("https://git.example.test", "bad/name", None, 300).is_err()
    );
    assert!(ExtensionCatalogConfig::new("https://git.example.test", "agents", None, 0).is_err());
}

#[test]
fn topic_policy_maps_reserved_topics_and_detects_conflicts() {
    assert_eq!(policy_from_topics(&[]), TopicPolicy::Normal);
    assert_eq!(
        policy_from_topics(&["docs".to_string()]),
        TopicPolicy::Normal
    );
    assert_eq!(
        policy_from_topics(&["required".to_string()]),
        TopicPolicy::Required
    );
    assert_eq!(
        policy_from_topics(&["deprecated".to_string()]),
        TopicPolicy::Deprecated
    );
    assert_eq!(
        policy_from_topics(&["required".to_string(), "deprecated".to_string()]),
        TopicPolicy::Conflict
    );
    assert_eq!(
        policy_from_topics(&["Required".to_string()]),
        TopicPolicy::Normal,
        "topic 按小写精确匹配"
    );
}

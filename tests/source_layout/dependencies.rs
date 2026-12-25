use std::fs;
use std::path::Path;

const LAYERS: [&str; 7] = [
    "bootstrap",
    "inbound",
    "service",
    "outbound",
    "store",
    "codec",
    "domain",
];

#[test]
fn layer_dependencies_point_downward() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut violations = Vec::new();

    for layer in LAYERS {
        collect_layer_violations(
            &source_root,
            &source_root.join(layer),
            layer,
            allowed_layers(layer),
            &mut violations,
        );
    }

    assert!(
        violations.is_empty(),
        "layer dependency violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn local_response_sources_do_not_own_runtime_lifecycle() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sources = source_root.join("service/response/sources");
    let forbidden = [
        "axum::response",
        "crate::AppState",
        "crate::service::recording",
        "crate::service::quota",
        "crate::store::storage",
        "ResponsesSseWriter",
        "PRELAY_NEW_YEAR_EGG",
        "fire_confetti",
        "prelay_new_year_card_",
        "x-codex-turn-metadata",
    ];
    let mut violations = Vec::new();
    collect_forbidden_references(&sources, &sources, &forbidden, &mut violations);
    assert!(
        violations.is_empty(),
        "local response sources own runtime lifecycle:\n{}",
        violations.join("\n")
    );
}

#[test]
fn protocol_handlers_only_adapt_http_requests() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let forbidden = [
        "crate::service::quota",
        "crate::service::recording",
        "crate::store::storage",
        "crate::service::response::admission",
        "crate::service::response::local",
        "crate::service::response::sources",
        "hold_reservation",
        "run_endpoint_model_candidates",
    ];
    let mut violations = Vec::new();
    for path in [
        "inbound/v1/chat/handler.rs",
        "inbound/v1/responses/handler.rs",
    ] {
        let file = source_root.join(path);
        let contents = fs::read_to_string(&file).expect("handler source must be readable");
        let normalized: String = contents.split_whitespace().collect();
        for reference in forbidden {
            if normalized.contains(reference) {
                violations.push(format!("{path} references {reference}"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "protocol handlers own response lifecycle:\n{}",
        violations.join("\n")
    );
}

fn allowed_layers(layer: &str) -> &'static [&'static str] {
    match layer {
        "domain" => &["domain"],
        "codec" => &["codec", "domain"],
        "store" => &["store", "codec", "domain"],
        "outbound" => &["outbound", "codec", "domain"],
        "service" => &["service", "store", "outbound", "codec", "domain"],
        "inbound" => &["inbound", "service", "store", "outbound", "codec", "domain"],
        _ => &LAYERS,
    }
}

fn collect_layer_violations(
    source_root: &Path,
    directory: &Path,
    layer: &str,
    allowed: &[&str],
    violations: &mut Vec<String>,
) {
    for entry in fs::read_dir(directory).expect("source directory must be readable") {
        let entry = entry.expect("source directory entries must be readable");
        let path = entry.path();

        if path.is_dir() {
            collect_layer_violations(source_root, &path, layer, allowed, violations);
            continue;
        }

        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }

        let mut contents = fs::read_to_string(&path).expect("source file must be readable");
        if let Some(test_start) = contents.find("#[cfg(test)]") {
            contents.truncate(test_start);
        }
        let normalized: String = contents.split_whitespace().collect();
        let relative_path = path
            .strip_prefix(source_root)
            .expect("source path must be below source root");

        for other in LAYERS {
            if other == layer || allowed.contains(&other) {
                continue;
            }
            let direct = format!("crate::{other}::");
            let grouped = format!("crate::{{{other}::");
            let grouped_item = format!(",{other}::");
            if normalized.contains(&direct)
                || normalized.contains(&grouped)
                || normalized.contains(&grouped_item)
            {
                violations.push(format!(
                    "{} in {layer} references higher layer {other}",
                    relative_path.display()
                ));
            }
        }
    }
}

fn collect_forbidden_references(
    root: &Path,
    directory: &Path,
    forbidden: &[&str],
    violations: &mut Vec<String>,
) {
    for entry in fs::read_dir(directory).expect("source directory must be readable") {
        let entry = entry.expect("source directory entries must be readable");
        let path = entry.path();
        if path.is_dir() {
            collect_forbidden_references(root, &path, forbidden, violations);
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let contents = fs::read_to_string(&path).expect("source file must be readable");
        let normalized: String = contents.split_whitespace().collect();
        let relative_path = path
            .strip_prefix(root)
            .expect("source path must be below root");
        for reference in forbidden {
            if normalized.contains(reference) {
                violations.push(format!(
                    "{} references {reference}",
                    relative_path.display()
                ));
            }
        }
    }
}

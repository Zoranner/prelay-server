use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub(super) const DEFAULT_UPDATES_DIRECTORY: &str = "updates";

pub(super) fn resolve_updates_root(
    updates_dir: Option<&OsStr>,
    client_update_dir: Option<&OsStr>,
) -> PathBuf {
    updates_dir
        .filter(|value| !value.is_empty())
        .or_else(|| client_update_dir.filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_UPDATES_DIRECTORY))
}

pub(super) fn updates_root_from_environment() -> PathBuf {
    let updates_dir = std::env::var_os("UPDATES_DIR");
    let client_update_dir = std::env::var_os("CLIENT_UPDATE_DIR");
    resolve_updates_root(updates_dir.as_deref(), client_update_dir.as_deref())
}

pub(super) fn target_directory(
    root: &Path,
    platform: &str,
    architecture: &str,
    version: &str,
) -> Option<PathBuf> {
    if !is_safe_path_component(platform)
        || !is_safe_path_component(architecture)
        || (!version.is_empty() && parse_version(version).is_none())
    {
        return None;
    }
    let directory = root.join(platform).join(architecture);
    (!version.is_empty())
        .then(|| directory.join(version))
        .or(Some(directory))
}

pub(super) async fn single_installer_file_name(directory: PathBuf) -> Option<String> {
    let mut entries = tokio::fs::read_dir(directory).await.ok()?;
    let mut file_name = None;
    while let Ok(Some(entry)) = entries.next_entry().await {
        if !entry.file_type().await.ok()?.is_file() {
            continue;
        }
        let candidate = entry.file_name().to_string_lossy().to_string();
        if !is_safe_file_name(&candidate) || is_temporary_download_file_name(&candidate) {
            continue;
        }
        if file_name.replace(candidate).is_some() {
            return None;
        }
    }
    file_name
}

pub(super) fn parse_version(value: &str) -> Option<[u64; 3]> {
    let parts = value.split('.').collect::<Vec<_>>();
    (parts.len() == 3).then_some(())?;
    Some([
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ])
}

pub(super) fn is_safe_path_component(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

pub(super) fn is_safe_file_name(value: &str) -> bool {
    !value.is_empty()
        && Path::new(value)
            .file_name()
            .is_some_and(|file_name| file_name == value)
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
}

pub(super) fn is_temporary_download_file_name(value: &str) -> bool {
    value.starts_with('.') || value.ends_with(".tmp")
}

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use prelay_protocol::AgentUpdateTarget;

use super::update_layout::{
    parse_version, single_installer_file_name, target_directory, updates_root_from_environment,
};

#[derive(Clone, Debug)]
pub struct AgentUpdateStore {
    root: PathBuf,
}

#[derive(Clone, Debug)]
pub struct CachedAgentUpdate {
    pub version: String,
    file_name: String,
}

impl CachedAgentUpdate {
    pub fn installer_path(&self, root: &Path, target: &AgentUpdateTarget) -> Option<PathBuf> {
        Some(
            target_directory(root, &target.platform, &target.architecture, &self.version)?
                .join(&self.file_name),
        )
    }

    pub fn file_name(&self) -> &str {
        &self.file_name
    }
}

impl AgentUpdateStore {
    pub fn from_environment() -> Self {
        Self::new(updates_root_from_environment().join("agent"))
    }

    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn unavailable() -> Self {
        Self::new(PathBuf::new())
    }

    pub fn root(&self) -> PathBuf {
        self.root.clone()
    }

    pub async fn latest(&self, target: &AgentUpdateTarget) -> Option<CachedAgentUpdate> {
        if self.root.as_os_str().is_empty() {
            return None;
        }
        let directory = target_directory(&self.root, &target.platform, &target.architecture, "")?;
        let mut entries = tokio::fs::read_dir(directory).await.ok()?;
        let mut latest: Option<CachedAgentUpdate> = None;
        while let Ok(Some(entry)) = entries.next_entry().await {
            if !entry.file_type().await.ok()?.is_dir() {
                continue;
            }
            let version = entry.file_name().to_string_lossy().to_string();
            let Some(parsed) = parse_version(&version) else {
                continue;
            };
            let Some(file_name) = single_installer_file_name(entry.path()).await else {
                continue;
            };
            let newer = latest.as_ref().is_none_or(|current| {
                parse_version(&current.version).is_some_and(|current| parsed > current)
            });
            if newer {
                latest = Some(CachedAgentUpdate { version, file_name });
            }
        }
        latest
    }
}

#[cfg(test)]
mod tests;

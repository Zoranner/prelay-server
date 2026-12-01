use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::Result;
use prelay_protocol::{
    CatalogKind, ExtensionInstallBundle, ExtensionPolicy, ExtensionSummary, ExtensionVersion,
};
use tokio::sync::RwLock;

use super::{
    config::ExtensionCatalogConfig,
    gitea::{GiteaClient, GiteaFileError},
    package::{valid_extension_file_path, valid_repository_name, versions_from_tags},
};

mod bundle;
mod cache;
mod required;
mod scan;

use cache::{Begin, CatalogCache, Lookup, RevalidationGuard};

const README_PATH: &str = "README.md";

#[derive(Clone)]
pub struct ExtensionCatalog {
    config: ExtensionCatalogConfig,
    gitea: GiteaClient,
    cache: Arc<CatalogCache>,
    files: Arc<RwLock<HashMap<FileCacheKey, Vec<u8>>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogError {
    Unavailable,
    ContentInvalid,
    ExtensionNotFound,
    VersionNotFound,
}

#[derive(Clone)]
struct CatalogEntry {
    summary: ExtensionSummary,
}

#[derive(Hash, Eq, PartialEq)]
struct FileCacheKey {
    repository: String,
    commit_sha: String,
    path: String,
}

impl ExtensionCatalog {
    pub fn from_environment(client: reqwest::Client) -> Result<Self> {
        Ok(Self::new(
            client,
            ExtensionCatalogConfig::from_environment()?,
        ))
    }

    pub fn unavailable(client: reqwest::Client) -> Self {
        Self::new(
            client,
            ExtensionCatalogConfig::new("http://127.0.0.1:9", "agents", None, 300)
                .expect("default extension catalog configuration is valid"),
        )
    }

    pub fn new(client: reqwest::Client, config: ExtensionCatalogConfig) -> Self {
        let cache = Arc::new(CatalogCache::new(config.cache_ttl()));
        Self {
            gitea: GiteaClient::new(client, config.clone()),
            config,
            cache,
            files: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn warm(&self) {
        if let Some(guard) = self.cache.begin_revalidation() {
            tracing::info!("extension catalog warm-up started");
            self.spawn_refresh(guard);
        }
    }

    pub async fn list(
        &self,
        catalog_kind: CatalogKind,
    ) -> Result<Vec<ExtensionSummary>, CatalogError> {
        Ok(self
            .entries()
            .await?
            .into_iter()
            .filter(|entry| entry.summary.catalog_kind == Some(catalog_kind))
            .map(|entry| entry.summary)
            .collect())
    }

    pub async fn versions(&self, repository: &str) -> Result<Vec<ExtensionVersion>, CatalogError> {
        self.entry(repository).await?;
        let versions = versions_from_tags(
            self.gitea
                .versions(repository)
                .await
                .map_err(|_| CatalogError::Unavailable)?,
        );
        (!versions.is_empty())
            .then_some(versions)
            .ok_or(CatalogError::VersionNotFound)
    }

    pub async fn readme(&self, repository: &str, tag: &str) -> Result<String, CatalogError> {
        let version = self.version(repository, tag).await?;
        String::from_utf8(
            self.file(repository, &version.commit_sha, README_PATH)
                .await?,
        )
        .map_err(|_| CatalogError::ContentInvalid)
    }

    pub async fn install_bundle(
        &self,
        repository: &str,
        tag: &str,
    ) -> Result<ExtensionInstallBundle, CatalogError> {
        self.entry(repository).await?;
        let version = self.version(repository, tag).await?;
        self.bundle_from_version(repository, &version).await
    }

    async fn entry(&self, repository: &str) -> Result<CatalogEntry, CatalogError> {
        if !valid_repository_name(repository) {
            return Err(CatalogError::ExtensionNotFound);
        }
        self.entries()
            .await?
            .into_iter()
            .find(|entry| {
                entry.summary.name == repository
                    && entry.summary.policy != ExtensionPolicy::Deprecated
            })
            .ok_or(CatalogError::ExtensionNotFound)
    }

    async fn version(&self, repository: &str, tag: &str) -> Result<ExtensionVersion, CatalogError> {
        self.versions(repository)
            .await?
            .into_iter()
            .find(|version| version.tag == tag)
            .ok_or(CatalogError::VersionNotFound)
    }

    /// 读取目录缓存：命中直接返回；过期先返回旧快照并排入一次后台重验证；
    /// 为空时等待 single-flight 刷新，或在上次失败后的退避窗口内快速失败。
    /// 逐请求的命中与过期走 debug，扫描、发布和退避等状态变化走 info。
    async fn entries(&self) -> Result<Vec<CatalogEntry>, CatalogError> {
        match self.cache.lookup().await {
            Lookup::Fresh { entries, age } => {
                tracing::debug!(
                    age_ms = age.as_millis() as u64,
                    "extension catalog cache hit"
                );
                Ok(entries)
            }
            Lookup::Stale { entries, age } => {
                tracing::debug!(
                    age_ms = age.as_millis() as u64,
                    ttl_seconds = self.cache.ttl().as_secs(),
                    "extension catalog cache expired"
                );
                self.revalidate_expired(age);
                Ok(entries)
            }
            Lookup::Empty => self.refresh().await,
        }
    }

    fn revalidate_expired(&self, age: Duration) {
        let Some(guard) = self.cache.begin_revalidation() else {
            return;
        };
        tracing::info!(
            age_ms = age.as_millis() as u64,
            ttl_seconds = self.cache.ttl().as_secs(),
            "extension catalog cache expired; revalidating in background"
        );
        self.spawn_refresh(guard);
    }

    fn spawn_refresh(&self, guard: RevalidationGuard) {
        let catalog = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let _ = catalog.refresh().await;
        });
    }

    /// single-flight 刷新：只有拿到闸门且缓存仍未新鲜的请求负责扫描；
    /// 等待者复用同一次结果，失败后的退避窗口内直接返回不可用。
    async fn refresh(&self) -> Result<Vec<CatalogEntry>, CatalogError> {
        match self.cache.begin().await {
            Begin::Reuse {
                entries,
                waited,
                reused_total,
            } => {
                tracing::info!(
                    waited_ms = waited.as_millis() as u64,
                    reused_total,
                    "extension catalog refresh reused a fresh snapshot"
                );
                Ok(entries)
            }
            Begin::Backoff {
                retry_in,
                consecutive_failures,
            } => {
                tracing::debug!(
                    retry_in_ms = retry_in.as_millis() as u64,
                    consecutive_failures,
                    "extension catalog refresh skipped during retry backoff"
                );
                Err(CatalogError::Unavailable)
            }
            Begin::Lead(lead) => match self.scan().await {
                Ok(entries) => {
                    let previous = lead.publish(entries.clone()).await;
                    log_policy_changes(&previous, &entries);
                    tracing::info!(entries = entries.len(), "extension catalog cache updated");
                    Ok(entries)
                }
                Err(error) => {
                    let backoff = lead.fail();
                    tracing::warn!(
                        error = %format!("{error:#}"),
                        retry_in_ms = backoff.retry_in.as_millis() as u64,
                        consecutive_failures = backoff.consecutive_failures,
                        "extension catalog scan failed"
                    );
                    Err(CatalogError::Unavailable)
                }
            },
        }
    }

    async fn file(
        &self,
        repository: &str,
        commit_sha: &str,
        path: &str,
    ) -> Result<Vec<u8>, CatalogError> {
        if !valid_extension_file_path(path) {
            return Err(CatalogError::VersionNotFound);
        }
        let key = FileCacheKey {
            repository: repository.to_string(),
            commit_sha: commit_sha.to_string(),
            path: path.to_string(),
        };
        if let Some(content) = self.files.read().await.get(&key) {
            return Ok(content.clone());
        }
        let content = match self.gitea.read_file(repository, commit_sha, path).await {
            Ok(content) => content,
            Err(GiteaFileError::Unavailable) => return Err(CatalogError::Unavailable),
            Err(GiteaFileError::ContentInvalid) => return Err(CatalogError::ContentInvalid),
        };
        self.files.write().await.insert(key, content.clone());
        Ok(content)
    }
}

/// 新快照与上一份快照的策略差异只在真正变化时记录，避免每轮扫描刷屏。
fn log_policy_changes(previous: &[CatalogEntry], entries: &[CatalogEntry]) {
    for entry in entries {
        let before = previous
            .iter()
            .find(|item| item.summary.name == entry.summary.name)
            .map(|item| item.summary.policy);
        if before != Some(entry.summary.policy) {
            tracing::info!(
                repository = %entry.summary.name,
                policy = ?entry.summary.policy,
                "extension policy updated"
            );
        }
    }
}

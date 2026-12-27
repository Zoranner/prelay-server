use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{bail, Context, Result};
use futures::StreamExt;
use prelay_protocol::ClientUpdateTarget;
use serde::Deserialize;
use tokio::{io::AsyncWriteExt, sync::Mutex};
use uuid::Uuid;

use super::update_layout::{
    is_safe_file_name, is_safe_path_component, is_temporary_download_file_name, parse_version,
    single_installer_file_name, target_directory, updates_root_from_environment,
};

const DEFAULT_REPOSITORY: &str = "Zoranner/prelay-client";
const CLIENT_UPDATE_PROXY_ENV: &str = "CLIENT_UPDATE_PROXY";
const GITHUB_API_BASE_URL: &str = "https://api.github.com";
const STAGING_DIRECTORY_NAME: &str = ".staging";
const STALE_STAGING_FILE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone)]
pub struct ClientUpdateCache {
    cache_directory: PathBuf,
    client: reqwest::Client,
    repository: String,
    refresh_lock: Arc<Mutex<()>>,
}

#[derive(Clone, Debug)]
pub struct CachedClientUpdate {
    pub version: String,
    file_name: String,
}

impl CachedClientUpdate {
    pub fn installer_path(
        &self,
        cache_directory: &Path,
        target: &ClientUpdateTarget,
    ) -> Option<PathBuf> {
        Some(
            cache_directory_for_target(cache_directory, target, &self.version)?
                .join(&self.file_name),
        )
    }

    pub fn file_name(&self) -> &str {
        &self.file_name
    }
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubReleaseAsset>,
}

#[derive(Deserialize)]
struct GithubReleaseAsset {
    name: String,
    browser_download_url: String,
}

impl ClientUpdateCache {
    pub async fn from_environment(client: reqwest::Client) -> Result<Self> {
        let repository = std::env::var("CLIENT_UPDATE_REPOSITORY")
            .unwrap_or_else(|_| DEFAULT_REPOSITORY.to_string());
        validate_repository(&repository)?;

        let cache_directory = updates_root_from_environment().join("client");
        Ok(Self::new(client, repository, cache_directory))
    }

    pub fn unavailable(client: reqwest::Client) -> Self {
        Self::new(client, DEFAULT_REPOSITORY.to_string(), PathBuf::new())
    }

    fn new(client: reqwest::Client, repository: String, cache_directory: PathBuf) -> Self {
        Self {
            cache_directory,
            client,
            repository,
            refresh_lock: Arc::new(Mutex::new(())),
        }
    }

    pub async fn latest(&self, target: &ClientUpdateTarget) -> Option<CachedClientUpdate> {
        self.load_cached_update(target).await
    }

    pub fn cache_directory(&self) -> PathBuf {
        self.cache_directory.clone()
    }

    pub async fn refresh(&self) -> Result<()> {
        let _refresh_guard = self.refresh_lock.lock().await;
        cleanup_stale_staged_installers(&self.staging_directory(), SystemTime::now()).await;
        let release = self.fetch_latest_release().await?;
        let updates = release
            .assets
            .iter()
            .filter_map(|asset| windows_nsis_target(&asset.name).map(|target| (asset, target)))
            .collect::<Vec<_>>();
        if updates.is_empty() {
            bail!("latest GitHub release does not contain a Windows NSIS installer");
        }
        let version = normalize_version(&release.tag_name)?;
        for (asset, target) in updates {
            let update = CachedClientUpdate {
                file_name: asset.name.clone(),
                version: version.clone(),
            };
            self.download_asset(asset, &update, &target).await?;
        }
        Ok(())
    }

    async fn fetch_latest_release(&self) -> Result<GithubRelease> {
        self.client
            .get(format!(
                "{GITHUB_API_BASE_URL}/repos/{}/releases/latest",
                self.repository
            ))
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .header(reqwest::header::USER_AGENT, "prelay-server")
            .send()
            .await
            .context("request latest client release")?
            .error_for_status()
            .context("latest client release request failed")?
            .json()
            .await
            .context("decode latest client release")
    }

    async fn download_asset(
        &self,
        asset: &GithubReleaseAsset,
        update: &CachedClientUpdate,
        target: &ClientUpdateTarget,
    ) -> Result<()> {
        let directory = cache_directory_for_target(&self.cache_directory, target, &update.version)
            .context("invalid client update target")?;
        let installer_path = directory.join(&update.file_name);
        if tokio::fs::try_exists(&installer_path)
            .await
            .unwrap_or(false)
        {
            remove_leftover_temporary_installers(&directory).await;
            tracing::info!(
                file_name = %update.file_name,
                version = %update.version,
                "client installer already cached"
            );
            return Ok(());
        }
        let response = self
            .client
            .get(&asset.browser_download_url)
            .header(reqwest::header::USER_AGENT, "prelay-server")
            .send()
            .await
            .context("download client installer")?
            .error_for_status()
            .context("client installer download failed")?;
        let staging_directory = self.staging_directory();
        tokio::fs::create_dir_all(&staging_directory)
            .await
            .context("create client update staging directory")?;
        let temporary =
            staging_directory.join(format!(".{}.{}.tmp", update.file_name, Uuid::new_v4()));
        let mut file = tokio::fs::File::create(&temporary)
            .await
            .context("create temporary client installer")?;
        let mut stream = response.bytes_stream();
        let write_result = async {
            while let Some(chunk) = stream.next().await {
                file.write_all(&chunk.context("read client installer download")?)
                    .await
                    .context("write client installer")?;
            }
            file.flush().await.context("flush client installer")
        }
        .await;
        if let Err(error) = write_result {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }

        tokio::fs::create_dir_all(&directory)
            .await
            .context("create client update cache directory")?;
        remove_leftover_temporary_installers(&directory).await;
        if tokio::fs::try_exists(&installer_path)
            .await
            .unwrap_or(false)
        {
            tokio::fs::remove_file(&installer_path)
                .await
                .context("replace cached client installer")?;
        }
        if let Err(error) = tokio::fs::rename(&temporary, &installer_path).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error).context("publish cached client installer");
        }
        Ok(())
    }

    async fn load_cached_update(&self, target: &ClientUpdateTarget) -> Option<CachedClientUpdate> {
        self.find_installer_in_cache_directory(target).await
    }

    async fn find_installer_in_cache_directory(
        &self,
        target: &ClientUpdateTarget,
    ) -> Option<CachedClientUpdate> {
        let directory = cache_directory_for_target(&self.cache_directory, target, "")?;
        let mut entries = tokio::fs::read_dir(directory).await.ok()?;
        let mut latest = None;
        while let Ok(Some(entry)) = entries.next_entry().await {
            if !entry.file_type().await.ok()?.is_dir() {
                continue;
            }
            let version = entry.file_name().to_string_lossy().to_string();
            if parse_version(&version).is_none() {
                continue;
            }
            let Some(update) = find_installer_in_version_directory(entry.path(), version).await
            else {
                continue;
            };
            latest = select_newer_update(latest, Some(update));
        }
        latest
    }

    fn staging_directory(&self) -> PathBuf {
        self.cache_directory.join(STAGING_DIRECTORY_NAME)
    }
}

async fn cleanup_stale_staged_installers(staging_directory: &Path, now: SystemTime) {
    let Ok(mut entries) = tokio::fs::read_dir(staging_directory).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let Ok(age) = now.duration_since(modified) else {
            continue;
        };
        if age < STALE_STAGING_FILE_AGE {
            continue;
        }
        if let Err(error) = tokio::fs::remove_file(entry.path()).await {
            tracing::debug!(
                error = %error,
                path = %entry.path().display(),
                "failed to remove stale staged client installer"
            );
        }
    }
}

async fn remove_leftover_temporary_installers(directory: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(directory).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        if !is_temporary_download_file_name(file_name) {
            continue;
        }
        let Ok(file_type) = entry.file_type().await else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        if let Err(error) = tokio::fs::remove_file(entry.path()).await {
            tracing::debug!(
                error = %error,
                path = %entry.path().display(),
                "failed to remove leftover client download"
            );
        }
    }
}

pub fn http_client_from_environment(
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Result<reqwest::Client> {
    let proxy = std::env::var(CLIENT_UPDATE_PROXY_ENV).ok();
    build_http_client(connect_timeout, read_timeout, proxy.as_deref())
}

fn build_http_client(
    connect_timeout: Duration,
    read_timeout: Duration,
    proxy: Option<&str>,
) -> Result<reqwest::Client> {
    let proxy = client_update_proxy_from_value(proxy)?;
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(connect_timeout)
        .read_timeout(read_timeout);
    if let Some(proxy) = proxy {
        let proxy = reqwest::Proxy::all(&proxy)
            .with_context(|| format!("{CLIENT_UPDATE_PROXY_ENV} must be a valid proxy URL"))?;
        builder = builder.proxy(proxy);
    }
    builder.build().context("build client update HTTP client")
}

fn client_update_proxy_from_value(value: Option<&str>) -> Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    reqwest::Url::parse(value)
        .with_context(|| format!("{CLIENT_UPDATE_PROXY_ENV} must be a valid proxy URL"))?;
    Ok(Some(value.to_string()))
}

fn validate_repository(repository: &str) -> Result<()> {
    let mut components = repository.split('/');
    let owner = components.next().unwrap_or_default();
    let name = components.next().unwrap_or_default();
    if owner.is_empty()
        || name.is_empty()
        || components.next().is_some()
        || repository.chars().any(char::is_whitespace)
    {
        bail!("CLIENT_UPDATE_REPOSITORY must use the owner/repository format");
    }
    Ok(())
}

fn normalize_version(tag_name: &str) -> Result<String> {
    let version = tag_name.strip_prefix('v').unwrap_or(tag_name);
    if version.is_empty()
        || !version.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
    {
        bail!("latest client release has an invalid version tag");
    }
    Ok(version.to_string())
}

fn is_windows_nsis_asset(name: &str) -> bool {
    is_safe_file_name(name) && name.to_ascii_lowercase().ends_with("-setup.exe")
}

fn windows_nsis_target(name: &str) -> Option<ClientUpdateTarget> {
    if !is_windows_nsis_asset(name) {
        return None;
    }
    let file_name = name.strip_suffix("-setup.exe")?;
    let (_, architecture) = file_name.rsplit_once('_')?;
    is_safe_path_component(architecture).then(|| ClientUpdateTarget {
        platform: "windows".to_string(),
        architecture: architecture.to_string(),
    })
}

fn cache_directory_for_target(
    cache_directory: &Path,
    target: &ClientUpdateTarget,
    version: &str,
) -> Option<PathBuf> {
    target_directory(
        cache_directory,
        &target.platform,
        &target.architecture,
        version,
    )
}

async fn find_installer_in_version_directory(
    directory: PathBuf,
    version: String,
) -> Option<CachedClientUpdate> {
    Some(CachedClientUpdate {
        version,
        file_name: single_installer_file_name(directory).await?,
    })
}

fn select_newer_update(
    first: Option<CachedClientUpdate>,
    second: Option<CachedClientUpdate>,
) -> Option<CachedClientUpdate> {
    match (first, second) {
        (Some(first), Some(second)) if is_newer_version(&second.version, &first.version) => {
            Some(second)
        }
        (Some(first), _) => Some(first),
        (None, second) => second,
    }
}

fn is_newer_version(candidate: &str, current: &str) -> bool {
    matches!(
        (parse_version(candidate), parse_version(current)),
        (Some(candidate), Some(current)) if candidate > current
    )
}

#[cfg(test)]
mod tests;

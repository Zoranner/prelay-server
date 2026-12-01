use std::{collections::BTreeSet, time::Duration};

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use rand::Rng;
use reqwest::{
    header::{HeaderMap, AUTHORIZATION, RETRY_AFTER},
    Client, StatusCode,
};
use serde::Deserialize;

use super::{config::ExtensionCatalogConfig, package::GiteaTag};

/// 同一请求最多尝试两次：限流和上游瞬时错误重试一次，仍失败就交给目录级退避。
const MAX_ATTEMPTS: usize = 2;
/// 上游没有给出可用的 `Retry-After` 时的默认等待。
const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis(250);
/// 单次重试的最长等待；超过这个值宁可让整轮扫描失败并进入退避，也不阻塞冷启动请求。
const MAX_RETRY_DELAY: Duration = Duration::from_secs(2);
/// 重试抖动上限，避免并发扫描在同一时刻再次撞上限流。
const RETRY_JITTER_MILLIS: u64 = 150;

#[derive(Debug)]
pub(super) enum GiteaFileError {
    Unavailable,
    ContentInvalid,
}

#[derive(Clone)]
pub(super) struct GiteaClient {
    client: Client,
    config: ExtensionCatalogConfig,
}

impl GiteaClient {
    pub(super) fn new(client: Client, config: ExtensionCatalogConfig) -> Self {
        Self { client, config }
    }

    pub(super) async fn repositories(&self) -> Result<Vec<String>> {
        let mut repositories = Vec::new();
        let mut page = 1;
        loop {
            let page_text = page.to_string();
            let current: Vec<GiteaRepository> = self
                .get_json(
                    &format!("orgs/{}/repos", self.config.organization()),
                    &[("limit", "50"), ("page", &page_text)],
                )
                .await?;
            let count = current.len();
            repositories.extend(current.into_iter().map(|repository| repository.name));
            if count < 50 {
                return Ok(repositories);
            }
            page += 1;
        }
    }

    pub(super) async fn versions(&self, repository: &str) -> Result<Vec<GiteaTag>> {
        let tags: Vec<GiteaTagResponse> = self
            .get_json(
                &format!("repos/{}/{repository}/tags", self.config.organization()),
                &[("limit", "100"), ("page", "1")],
            )
            .await?;
        Ok(tags
            .into_iter()
            .map(|tag| {
                let (commit_sha, updated_at) = match tag.commit {
                    Some(commit) => (Some(commit.sha), commit.created),
                    None => (None, None),
                };
                GiteaTag::new(tag.name, tag.id, commit_sha, updated_at)
            })
            .collect())
    }

    pub(super) async fn topics(&self, repository: &str) -> Result<Vec<String>> {
        const PAGE_SIZE: usize = 50;
        const MAX_PAGES: usize = 10;

        let mut topics = BTreeSet::new();
        for page in 1..=MAX_PAGES {
            let page_text = page.to_string();
            let response: GiteaTopics = self
                .get_json(
                    &format!("repos/{}/{repository}/topics", self.config.organization()),
                    &[("limit", "50"), ("page", &page_text)],
                )
                .await?;
            let count = response.topics.len();
            topics.extend(response.topics);
            if count < PAGE_SIZE {
                return Ok(topics.into_iter().collect());
            }
        }
        anyhow::bail!("Gitea topics pagination exceeded {MAX_PAGES} pages for {repository}");
    }

    pub(super) async fn tree_paths(
        &self,
        repository: &str,
        commit_sha: &str,
    ) -> Result<Vec<String>> {
        let tree: GiteaTree = self
            .get_json(
                &format!(
                    "repos/{}/{repository}/git/trees/{commit_sha}",
                    self.config.organization()
                ),
                &[("recursive", "true")],
            )
            .await?;
        let mut paths = tree
            .tree
            .into_iter()
            .filter(|entry| entry.kind == "blob")
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        paths.sort();
        Ok(paths)
    }

    pub(super) async fn read_file(
        &self,
        repository: &str,
        commit_sha: &str,
        path: &str,
    ) -> Result<Vec<u8>, GiteaFileError> {
        let content: GiteaContent = self
            .get_json(
                &format!(
                    "repos/{}/{repository}/contents/{path}",
                    self.config.organization()
                ),
                &[("ref", commit_sha)],
            )
            .await
            .map_err(|_| GiteaFileError::Unavailable)?;
        if content.encoding != "base64" {
            return Err(GiteaFileError::ContentInvalid);
        }
        BASE64
            .decode(content.content.replace(['\r', '\n'], ""))
            .map_err(|_| GiteaFileError::ContentInvalid)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T> {
        let url = format!("{}/api/v1/{path}", self.config.gitea_url());
        let mut attempt = 0;
        loop {
            attempt += 1;
            let mut request = self
                .client
                .get(&url)
                .query(query)
                .header("user-agent", "prelay-server");
            if let Some(token) = self.config.read_token() {
                request = request.header(AUTHORIZATION, format!("token {token}"));
            }
            let response = request
                .send()
                .await
                .context("request Gitea extension catalog")?;
            if response.status().is_success() {
                return response
                    .json()
                    .await
                    .context("decode Gitea extension catalog response");
            }
            if attempt < MAX_ATTEMPTS {
                if let Some(retry_in) = retry_delay(response.status(), response.headers()) {
                    tokio::time::sleep(retry_in).await;
                    continue;
                }
            }
            let error = match response.error_for_status() {
                Ok(_) => anyhow::anyhow!("Gitea returned an unexpected status"),
                Err(error) => anyhow::Error::new(error),
            };
            return Err(error.context("Gitea extension catalog request failed"));
        }
    }
}

/// 只对 429 与 5xx 重试；`Retry-After` 超过上限时放弃重试。
fn retry_delay(status: StatusCode, headers: &HeaderMap) -> Option<Duration> {
    if status != StatusCode::TOO_MANY_REQUESTS && !status.is_server_error() {
        return None;
    }
    let requested = headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_RETRY_DELAY);
    if requested > MAX_RETRY_DELAY {
        return None;
    }
    let jitter = Duration::from_millis(rand::thread_rng().gen_range(0..=RETRY_JITTER_MILLIS));
    Some(requested + jitter)
}

#[derive(Deserialize)]
struct GiteaRepository {
    name: String,
}

#[derive(Deserialize)]
struct GiteaTagResponse {
    name: String,
    id: String,
    commit: Option<GiteaCommit>,
}

#[derive(Deserialize)]
struct GiteaCommit {
    sha: String,
    created: Option<String>,
}

#[derive(Deserialize)]
struct GiteaTopics {
    topics: Vec<String>,
}

#[derive(Deserialize)]
struct GiteaTree {
    tree: Vec<GiteaTreeEntry>,
}

#[derive(Deserialize)]
struct GiteaTreeEntry {
    path: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct GiteaContent {
    content: String,
    encoding: String,
}

use std::time::Instant;

use anyhow::Context;
use futures::StreamExt;
use prelay_protocol::{CatalogKind, ExtensionPolicy, ExtensionSummary};

use super::super::package::{
    classify_paths, policy_from_topics, valid_repository_name, versions_from_tags,
    ClassifiedPackage, TopicPolicy,
};
use super::{CatalogEntry, CatalogError, ExtensionCatalog};

/// 单次扫描同时请求的仓库数。Gitea 是共享上游，限制并发以避免触发限流。
const SCAN_CONCURRENCY: usize = 6;

impl ExtensionCatalog {
    pub(super) async fn scan(&self) -> anyhow::Result<Vec<CatalogEntry>> {
        let started = Instant::now();
        let repositories = self.gitea.repositories().await?;
        let total = repositories.len();
        let mut stream = futures::stream::iter(
            repositories
                .into_iter()
                .filter(|repository| valid_repository_name(repository))
                .map(|repository| {
                    let catalog = self.clone();
                    async move { catalog.scan_repository(&repository).await }
                }),
        )
        .buffer_unordered(SCAN_CONCURRENCY);

        let mut entries = Vec::new();
        let mut failure = None;
        while let Some(scanned) = stream.next().await {
            match scanned {
                Ok(Some(entry)) => entries.push(entry),
                Ok(None) => {}
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        entries.sort_by(|left, right| left.summary.repository.cmp(&right.summary.repository));
        tracing::info!(
            repositories = total,
            concurrency = SCAN_CONCURRENCY,
            entries = entries.len(),
            failed = failure.is_some(),
            duration_ms = started.elapsed().as_millis() as u64,
            "extension catalog scan finished"
        );
        match failure {
            Some(error) => Err(error),
            None => Ok(entries),
        }
    }

    /// 为单仓库扫描的错误补上仓库名，失败日志才能定位到具体上游请求。
    async fn scan_repository(&self, repository: &str) -> anyhow::Result<Option<CatalogEntry>> {
        self.scan_repository_inner(repository)
            .await
            .with_context(|| format!("scan extension package {repository}"))
    }

    async fn scan_repository_inner(
        &self,
        repository: &str,
    ) -> anyhow::Result<Option<CatalogEntry>> {
        let topics = self.gitea.topics(repository).await?;
        let topic_policy = policy_from_topics(&topics);
        let Some(latest) = versions_from_tags(self.gitea.versions(repository).await?)
            .into_iter()
            .next()
        else {
            if topic_policy != TopicPolicy::Normal {
                tracing::warn!(
                    repository = %repository,
                    ?topic_policy,
                    "package topic ignored because it has no release tag"
                );
            }
            return Ok(None);
        };
        let paths = self
            .gitea
            .tree_paths(repository, &latest.commit_sha)
            .await?;
        let classification = match self.classify_version(&paths).await {
            Ok(Some(classification)) => classification,
            Ok(None) => {
                if topic_policy == TopicPolicy::Required {
                    anyhow::bail!(
                        "required extension package {repository} has no recognized artifact"
                    );
                }
                return Ok(None);
            }
            Err(error) => {
                if topic_policy == TopicPolicy::Required {
                    anyhow::bail!("required extension package {repository} is invalid");
                }
                tracing::warn!(
                    repository = %repository,
                    ?error,
                    "skipping extension package with invalid content"
                );
                return Ok(None);
            }
        };
        let policy = match (classification.catalog_kind, topic_policy) {
            (CatalogKind::Rule, TopicPolicy::Normal) => ExtensionPolicy::Normal,
            (CatalogKind::Rule, _) => {
                tracing::warn!(
                    repository = %repository,
                    "rule package ignores topic policy"
                );
                ExtensionPolicy::Normal
            }
            (CatalogKind::Plugin, TopicPolicy::Conflict) => {
                tracing::warn!(
                    repository = %repository,
                    "package has conflicting topic policy"
                );
                return Ok(None);
            }
            (CatalogKind::Plugin, TopicPolicy::Normal) => ExtensionPolicy::Normal,
            (CatalogKind::Plugin, TopicPolicy::Required) => ExtensionPolicy::Required,
            (CatalogKind::Plugin, TopicPolicy::Deprecated) => ExtensionPolicy::Deprecated,
        };
        if policy == ExtensionPolicy::Required {
            self.validate_required_package(repository, &latest, &classification)
                .await
                .map_err(|_| {
                    anyhow::anyhow!("required extension package {repository} is invalid")
                })?;
        }
        Ok(Some(CatalogEntry {
            summary: ExtensionSummary {
                name: repository.to_string(),
                repository: format!(
                    "{}/{}/{}",
                    self.config.gitea_url(),
                    self.config.organization(),
                    repository
                ),
                latest,
                catalog_kind: Some(classification.catalog_kind),
                artifacts: classification.artifact_summaries(),
                policy,
            },
        }))
    }

    pub(super) async fn classify_version(
        &self,
        paths: &[String],
    ) -> Result<Option<ClassifiedPackage>, CatalogError> {
        let path_refs = paths.iter().map(String::as_str).collect::<Vec<_>>();
        Ok(classify_paths(&path_refs))
    }
}

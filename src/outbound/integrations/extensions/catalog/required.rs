use prelay_protocol::{ExtensionKind, ExtensionMcpManifest, ExtensionVersion, HOOKS_MANIFEST_PATH};

use super::super::mcp::validate_mcp_manifest;
use super::super::package::ClassifiedPackage;
use super::{CatalogError, ExtensionCatalog};

impl ExtensionCatalog {
    pub(super) async fn validate_required_package(
        &self,
        repository: &str,
        version: &ExtensionVersion,
        classification: &ClassifiedPackage,
    ) -> Result<(), CatalogError> {
        for artifact in &classification.artifacts {
            match artifact.kind {
                ExtensionKind::Mcp => {
                    let path = artifact.paths.first().ok_or(CatalogError::ContentInvalid)?;
                    let content = self.file(repository, &version.commit_sha, path).await?;
                    let manifest = serde_json::from_slice::<ExtensionMcpManifest>(&content)
                        .map_err(|_| CatalogError::ContentInvalid)?;
                    validate_mcp_manifest(&manifest)?;
                }
                ExtensionKind::Hook => {
                    if !artifact
                        .paths
                        .iter()
                        .any(|path| path.as_str() == HOOKS_MANIFEST_PATH)
                    {
                        return Err(CatalogError::ContentInvalid);
                    }
                    let content = self
                        .file(repository, &version.commit_sha, HOOKS_MANIFEST_PATH)
                        .await?;
                    serde_json::from_slice::<serde_json::Value>(&content)
                        .map_err(|_| CatalogError::ContentInvalid)?;
                }
                ExtensionKind::Skill => {
                    for path in artifact
                        .paths
                        .iter()
                        .filter(|path| path.ends_with("/SKILL.md"))
                    {
                        let content = self.file(repository, &version.commit_sha, path).await?;
                        std::str::from_utf8(&content).map_err(|_| CatalogError::ContentInvalid)?;
                    }
                }
                ExtensionKind::Rule | ExtensionKind::Unknown => {}
            }
        }
        Ok(())
    }
}

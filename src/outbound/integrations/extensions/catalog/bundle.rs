use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use prelay_protocol::{
    ExtensionArtifact, ExtensionFile, ExtensionInstallBundle, ExtensionKind, ExtensionMcpManifest,
    ExtensionVersion, HOOKS_MANIFEST_PATH,
};

use super::super::mcp::validate_mcp_manifest;
use super::{CatalogError, ExtensionCatalog};

impl ExtensionCatalog {
    pub(super) async fn bundle_from_version(
        &self,
        repository: &str,
        version: &ExtensionVersion,
    ) -> Result<ExtensionInstallBundle, CatalogError> {
        let paths = self
            .gitea
            .tree_paths(repository, &version.commit_sha)
            .await
            .map_err(|_| CatalogError::Unavailable)?;
        let classification = self
            .classify_version(&paths)
            .await?
            .ok_or(CatalogError::VersionNotFound)?;
        let mut artifacts = Vec::with_capacity(classification.artifacts.len());
        for artifact in classification.artifacts {
            let mut files = Vec::with_capacity(artifact.paths.len());
            for path in artifact.paths {
                let content = self.file(repository, &version.commit_sha, &path).await?;
                if requires_utf8_content(artifact.kind, &path)
                    && std::str::from_utf8(&content).is_err()
                {
                    return Err(CatalogError::ContentInvalid);
                }
                if artifact.kind == ExtensionKind::Hook
                    && path == HOOKS_MANIFEST_PATH
                    && serde_json::from_slice::<serde_json::Value>(&content).is_err()
                {
                    return Err(CatalogError::ContentInvalid);
                }
                files.push(ExtensionFile {
                    content_base64: BASE64.encode(content),
                    path,
                });
            }
            if artifact.kind == ExtensionKind::Mcp {
                let content = BASE64
                    .decode(
                        files
                            .first()
                            .ok_or(CatalogError::ContentInvalid)?
                            .content_base64
                            .as_str(),
                    )
                    .map_err(|_| CatalogError::ContentInvalid)?;
                let manifest = serde_json::from_slice::<ExtensionMcpManifest>(&content)
                    .map_err(|_| CatalogError::ContentInvalid)?;
                validate_mcp_manifest(&manifest)?;
            }
            artifacts.push(ExtensionArtifact {
                kind: artifact.kind,
                files,
            });
        }
        Ok(ExtensionInstallBundle {
            name: repository.to_string(),
            version: version.clone(),
            artifacts,
        })
    }
}

fn requires_utf8_content(kind: ExtensionKind, path: &str) -> bool {
    match kind {
        ExtensionKind::Rule | ExtensionKind::Mcp => true,
        ExtensionKind::Hook => path == HOOKS_MANIFEST_PATH,
        ExtensionKind::Skill => path.ends_with("/SKILL.md"),
        ExtensionKind::Unknown => false,
    }
}

use axum::{
    extract::{Extension, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use prelay_protocol::{
    CreateIdentityRequest, CreateIdentityResponse, IdentityDirectoryEntry, ProtocolErrorCode,
    RotateCredentialRequest, RotateCredentialResponse,
};
use serde::Serialize;

use crate::AppState;

use super::auth::{extract_display_name, CurrentIdentity};
use super::{ApiError, ApiJson};

#[derive(Debug, Serialize)]
pub struct CurrentIdentityResponse {
    pub identity_id: String,
}

pub async fn current_identity(
    Extension(identity): Extension<CurrentIdentity>,
) -> Json<CurrentIdentityResponse> {
    Json(CurrentIdentityResponse {
        identity_id: identity.id,
    })
}

pub async fn directory(
    State(state): State<AppState>,
) -> Result<Json<Vec<IdentityDirectoryEntry>>, ApiError> {
    Ok(Json(state.storage.list_identity_directory().await?))
}

pub async fn create_identity(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<CreateIdentityRequest>,
) -> Result<(StatusCode, Json<CreateIdentityResponse>), ApiError> {
    let computer_domain = request.computer_domain.as_deref();
    if !state.client_domain_policy.allows(computer_domain) {
        tracing::warn!(
            computer_domain = computer_domain.unwrap_or(""),
            "client computer domain is not permitted"
        );
        return Err(ApiError::new(
            ProtocolErrorCode::ComputerDomainNotAllowed,
            "client computer domain is not permitted",
        ));
    }

    let header_display_name = extract_display_name(&headers);
    let response = state
        .storage
        .register_identity_with_display_name(
            request.machine_id.trim(),
            request.account_sid.trim(),
            &request.credential,
            request
                .display_name
                .as_deref()
                .or(header_display_name.as_deref()),
        )
        .await?;
    let status = if response.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(response)))
}

pub async fn rotate_credential(
    State(state): State<AppState>,
    Extension(identity): Extension<CurrentIdentity>,
    ApiJson(request): ApiJson<RotateCredentialRequest>,
) -> Result<Json<RotateCredentialResponse>, ApiError> {
    Ok(Json(
        state
            .storage
            .rotate_identity_credential(
                &identity.id,
                &identity.credential_hash,
                &request.new_credential,
            )
            .await?,
    ))
}

#[cfg(test)]
mod tests {
    use axum::extract::Extension;

    use super::{current_identity, CurrentIdentity};

    #[tokio::test]
    async fn current_identity_returns_only_identity_id() {
        let response = current_identity(Extension(CurrentIdentity {
            id: "identity-a".into(),
            credential_hash: "hash".into(),
        }))
        .await;

        assert_eq!(response.0.identity_id, "identity-a");
    }
}

use crate::inbound::v1::auth::CurrentProtocolAccess;

mod shared_test_support;
pub(crate) use shared_test_support::{
    create_shared_test_endpoint_auth, create_shared_test_endpoint_auth_for,
    create_shared_test_endpoint_auth_pair,
};

pub(crate) struct TestEndpointAuth {
    pub(crate) access: axum::extract::Extension<CurrentProtocolAccess>,
    pub(crate) token: String,
    pub(crate) provider_ids: Vec<String>,
}
#[cfg(test)]
pub(crate) async fn create_test_endpoint_auth(
    storage: &crate::store::storage::Storage,
    provider: &crate::domain::registry::ProviderConfig,
    model_name: &str,
    upstream_model: &str,
) -> TestEndpointAuth {
    create_test_endpoint_auth_with_candidates(
        storage,
        std::slice::from_ref(provider),
        model_name,
        upstream_model,
    )
    .await
}
#[cfg(test)]
pub(crate) async fn create_test_endpoint_auth_with_candidates(
    storage: &crate::store::storage::Storage,
    providers: &[crate::domain::registry::ProviderConfig],
    _model_name: &str,
    upstream_model: &str,
) -> TestEndpointAuth {
    let identity = storage
        .register_identity(
            "test-machine",
            &uuid::Uuid::new_v4().to_string(),
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register identity");
    let mut models = Vec::with_capacity(providers.len());
    let mut provider_ids = Vec::with_capacity(providers.len());
    for provider in providers {
        let provider_id = storage
            .create_provider(
                &identity.identity_id,
                prelay_protocol::CreateProviderRequest {
                    name: provider.name.clone(),
                    provider_type: provider.provider_type.clone(),
                    base_url: provider.base_url.clone(),
                    api_key: provider.api_key.clone(),
                    capabilities: provider
                        .capabilities_json
                        .as_deref()
                        .and_then(|value| serde_json::from_str(value).ok()),
                    models: Some(vec![upstream_model.to_string()]),
                },
            )
            .await
            .expect("create identity provider");
        provider_ids.push(provider_id.clone());
        models.push(prelay_protocol::EndpointModelInput {
            provider_id,
            upstream_model: upstream_model.to_string(),
        });
    }
    let endpoint = storage
        .create_interface(
            &identity.identity_id,
            prelay_protocol::CreateEndpointRequest {
                name: "Test Endpoint".to_string(),
                protocol: Some("test".to_string()),
                models,
            },
        )
        .await
        .expect("create identity endpoint");
    test_endpoint_auth(identity.identity_id, endpoint, provider_ids)
}

#[cfg(test)]
pub(crate) async fn create_empty_test_endpoint_auth(
    storage: &crate::store::storage::Storage,
) -> TestEndpointAuth {
    let identity = storage
        .register_identity(
            "test-machine",
            &uuid::Uuid::new_v4().to_string(),
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register identity");
    let endpoint = storage
        .create_interface(
            &identity.identity_id,
            prelay_protocol::CreateEndpointRequest {
                name: "Test Endpoint".to_string(),
                protocol: Some("test".to_string()),
                models: Vec::new(),
            },
        )
        .await
        .expect("create identity endpoint");
    test_endpoint_auth(identity.identity_id, endpoint, Vec::new())
}

#[cfg(test)]
pub(crate) async fn test_provider(
    name: &str,
    provider_type: &str,
    base_url: &str,
    api_key: &str,
) -> anyhow::Result<crate::domain::registry::ProviderConfig> {
    test_provider_with_capabilities(name, provider_type, base_url, api_key, None).await
}

#[cfg(test)]
pub(crate) async fn test_provider_with_capabilities(
    name: &str,
    provider_type: &str,
    base_url: &str,
    api_key: &str,
    capabilities: Option<&crate::domain::registry::ProviderCapabilityOverrides>,
) -> anyhow::Result<crate::domain::registry::ProviderConfig> {
    Ok(crate::domain::registry::ProviderConfig {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.to_string(),
        provider_type: provider_type.to_string(),
        base_url: base_url.to_string(),
        api_key: api_key.to_string(),
        capabilities_json: capabilities.map(serde_json::to_string).transpose()?,
        models: Vec::new(),
        created_at: chrono::Utc::now().to_rfc3339(),
    })
}

#[cfg(test)]
fn test_endpoint_auth(
    identity_id: String,
    endpoint: prelay_protocol::EndpointResponse,
    provider_ids: Vec<String>,
) -> TestEndpointAuth {
    TestEndpointAuth {
        access: axum::extract::Extension(CurrentProtocolAccess {
            identity_id,
            endpoint_id: endpoint.id,
            endpoint_name: endpoint.name,
            session_id: None,
            thread_id: None,
            window_id: None,
            window_generation: None,
        }),
        token: endpoint.token,
        provider_ids,
    }
}

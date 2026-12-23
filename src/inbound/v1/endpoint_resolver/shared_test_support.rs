use super::{test_endpoint_auth, TestEndpointAuth};

pub(crate) struct SharedTestEndpointAuth {
    pub(crate) owner: TestEndpointAuth,
    pub(crate) grantee: TestEndpointAuth,
}

pub(crate) async fn create_shared_test_endpoint_auth(
    storage: &crate::store::storage::Storage,
    catalog: &crate::domain::catalog::ProviderCatalog,
    upstream: &str,
    output_tokens_per_second: u32,
) -> TestEndpointAuth {
    create_shared_test_endpoint_auth_pair(storage, catalog, upstream, output_tokens_per_second)
        .await
        .grantee
}

pub(crate) async fn create_shared_test_endpoint_auth_for(
    storage: &crate::store::storage::Storage,
    catalog: &crate::domain::catalog::ProviderCatalog,
    upstream: &str,
    provider_type: &str,
    model: &str,
    output_tokens_per_second: u32,
) -> TestEndpointAuth {
    create_shared_test_endpoint_auth_pair_for(
        storage,
        catalog,
        upstream,
        provider_type,
        model,
        output_tokens_per_second,
    )
    .await
    .grantee
}

pub(crate) async fn create_shared_test_endpoint_auth_pair(
    storage: &crate::store::storage::Storage,
    catalog: &crate::domain::catalog::ProviderCatalog,
    upstream: &str,
    output_tokens_per_second: u32,
) -> SharedTestEndpointAuth {
    create_shared_test_endpoint_auth_pair_for(
        storage,
        catalog,
        upstream,
        "openai_compatible",
        "deepseek-chat",
        output_tokens_per_second,
    )
    .await
}

pub(crate) async fn create_shared_test_endpoint_auth_pair_for(
    storage: &crate::store::storage::Storage,
    catalog: &crate::domain::catalog::ProviderCatalog,
    upstream: &str,
    provider_type: &str,
    model: &str,
    output_tokens_per_second: u32,
) -> SharedTestEndpointAuth {
    let owner = storage
        .register_identity(
            "shared-owner-machine",
            &uuid::Uuid::new_v4().to_string(),
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register shared provider owner");
    let provider_id = storage
        .create_provider(
            &owner.identity_id,
            prelay_protocol::CreateProviderRequest {
                name: "Shared Test Provider".to_string(),
                provider_type: provider_type.to_string(),
                base_url: upstream.to_string(),
                api_key: "sk-upstream".to_string(),
                capabilities: None,
                models: Some(vec![model.to_string()]),
            },
        )
        .await
        .expect("create shared provider");
    storage
        .update_provider_sharing(
            &owner.identity_id,
            &provider_id,
            prelay_protocol::UpdateProviderSharingRequest {
                visibility: prelay_protocol::ProviderVisibility::All,
                users: Vec::new(),
                quota: None,
                output_tokens_per_second:
                    prelay_protocol::ShareOutputTokensPerSecondUpdate::Limited(
                        output_tokens_per_second,
                    ),
            },
            catalog,
        )
        .await
        .expect("share provider with output speed");

    let owner_endpoint = storage
        .create_interface(
            &owner.identity_id,
            prelay_protocol::CreateEndpointRequest {
                name: "Shared Owner Endpoint".to_string(),
                protocol: Some("test".to_string()),
                models: vec![prelay_protocol::EndpointModelInput {
                    provider_id: provider_id.clone(),
                    upstream_model: model.to_string(),
                }],
            },
        )
        .await
        .expect("create owner endpoint");
    let grantee = storage
        .register_identity(
            "shared-grantee-machine",
            &uuid::Uuid::new_v4().to_string(),
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register shared provider grantee");
    let endpoint = storage
        .create_interface(
            &grantee.identity_id,
            prelay_protocol::CreateEndpointRequest {
                name: "Shared Test Endpoint".to_string(),
                protocol: Some("test".to_string()),
                models: vec![prelay_protocol::EndpointModelInput {
                    provider_id: provider_id.clone(),
                    upstream_model: model.to_string(),
                }],
            },
        )
        .await
        .expect("create shared endpoint");
    SharedTestEndpointAuth {
        owner: test_endpoint_auth(owner.identity_id, owner_endpoint, vec![provider_id.clone()]),
        grantee: test_endpoint_auth(grantee.identity_id, endpoint, vec![provider_id]),
    }
}

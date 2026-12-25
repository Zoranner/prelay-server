use crate::{
    codec::providers::spec::UpstreamProtocol, domain::registry::ProviderConfig, error::AppError,
    store::storage::ProtocolAccess, AppState,
};

#[derive(Clone)]
pub(crate) struct ResolvedEndpointProvider {
    pub provider: ProviderConfig,
    pub model_upstream: String,
    pub upstream_protocol: UpstreamProtocol,
}

pub(crate) async fn resolve_candidates(
    state: &AppState,
    access: &ProtocolAccess,
    model: &str,
    downstream_protocol: &str,
    session_key: Option<&str>,
) -> Result<Vec<ResolvedEndpointProvider>, AppError> {
    let resolved = state.storage.resolve_protocol_models(access, model).await?;
    let mut not_enabled = false;
    let mut candidates = resolved
        .into_iter()
        .filter_map(|resolved| {
            if !resolved.provider.provides_model(model) {
                not_enabled = true;
                return None;
            }
            let provider_spec = crate::codec::providers::spec::ProviderSpec::from_provider_config(
                &state.provider_catalog,
                &resolved.provider,
            );
            provider_spec
                .upstream_for_downstream(downstream_protocol)
                .map(|upstream_protocol| ResolvedEndpointProvider {
                    provider: resolved.provider,
                    model_upstream: resolved.model.upstream_model,
                    upstream_protocol,
                })
        })
        .collect::<Vec<_>>();
    prefer_session_provider(
        state,
        &access.endpoint_id,
        model,
        session_key,
        &mut candidates,
    );
    if candidates.is_empty() {
        if not_enabled {
            return Err(AppError::BadRequest(format!(
                "model={model} is not enabled by the provider"
            )));
        }
        return Err(AppError::BadRequest(format!(
            "endpoint has no model={model} for protocol={downstream_protocol}"
        )));
    }
    Ok(candidates)
}

fn prefer_session_provider(
    state: &AppState,
    endpoint_id: &str,
    model: &str,
    session_key: Option<&str>,
    candidates: &mut Vec<ResolvedEndpointProvider>,
) {
    let Some(session_key) = session_key else {
        return;
    };
    let Some(provider_id) = state
        .session_routes
        .provider_for(endpoint_id, model, session_key)
    else {
        return;
    };
    let Some(index) = candidates
        .iter()
        .position(|candidate| candidate.provider.id == provider_id)
    else {
        return;
    };
    let preferred = candidates.remove(index);
    candidates.insert(0, preferred);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::stats::ActivityInsert;

    struct CandidateFixture {
        access: ProtocolAccess,
        identity_id: String,
        provider_ids: Vec<String>,
    }

    async fn candidate_fixture(state: &AppState) -> CandidateFixture {
        let identity = state
            .storage
            .register_identity(
                "candidate-machine",
                &uuid::Uuid::new_v4().to_string(),
                &crate::domain::identity::credential::generate_credential(),
            )
            .await
            .expect("register identity");
        let mut provider_ids = Vec::new();
        let mut models = Vec::new();
        for name in ["Primary", "Backup"] {
            let provider_id = state
                .storage
                .create_provider(
                    &identity.identity_id,
                    prelay_protocol::CreateProviderRequest {
                        name: name.to_string(),
                        provider_type: "openai_compatible".to_string(),
                        base_url: "http://127.0.0.1:1".to_string(),
                        api_key: String::new(),
                        capabilities: None,
                        models: Some(vec!["deepseek-chat".to_string()]),
                    },
                )
                .await
                .expect("create provider");
            provider_ids.push(provider_id.clone());
            models.push(prelay_protocol::EndpointModelInput {
                provider_id,
                upstream_model: "deepseek-chat".to_string(),
            });
        }
        let endpoint = state
            .storage
            .create_interface(
                &identity.identity_id,
                prelay_protocol::CreateEndpointRequest {
                    name: "Test Endpoint".to_string(),
                    protocol: Some("test".to_string()),
                    models,
                },
            )
            .await
            .expect("create endpoint");
        let identity_id = identity.identity_id;
        CandidateFixture {
            access: ProtocolAccess {
                identity_id: identity_id.clone(),
                endpoint_id: endpoint.id,
                endpoint_name: endpoint.name,
            },
            identity_id,
            provider_ids,
        }
    }

    fn activity(provider_id: &str, upstream_latency_ms: i64) -> ActivityInsert {
        ActivityInsert {
            protocol_in: "chat_completions".to_string(),
            protocol_out: "chat_completions".to_string(),
            protocol_upstream: "chat_completions".to_string(),
            endpoint_name: "Test Endpoint".to_string(),
            provider_id: provider_id.to_string(),
            provider_name: "test".to_string(),
            provider_type: "openai_compatible".to_string(),
            model_requested: "deepseek-chat".to_string(),
            model_upstream: "deepseek-chat".to_string(),
            status: "success".to_string(),
            http_status: 200,
            latency_ms: upstream_latency_ms,
            upstream_latency_ms: Some(upstream_latency_ms),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn ignores_observed_latency_and_keeps_the_configured_order() {
        let state = crate::test_support::test_state().await;
        let fixture = candidate_fixture(&state).await;
        state
            .storage
            .insert_activity_with_id(
                &fixture.identity_id,
                "slow-primary".to_string(),
                activity(&fixture.provider_ids[0], 900),
            )
            .await
            .expect("record primary latency");
        state
            .storage
            .insert_activity_with_id(
                &fixture.identity_id,
                "fast-backup".to_string(),
                activity(&fixture.provider_ids[1], 10),
            )
            .await
            .expect("record backup latency");

        let candidates = resolve_candidates(
            &state,
            &fixture.access,
            "deepseek-chat",
            "chat_completions",
            None,
        )
        .await
        .expect("resolve endpoint candidates");

        assert_eq!(candidates[0].provider.id, fixture.provider_ids[0]);
    }

    #[tokio::test]
    async fn prefers_the_session_provider_over_the_configured_order() {
        let state = crate::test_support::test_state().await;
        let fixture = candidate_fixture(&state).await;
        state.session_routes.remember(
            &fixture.access.endpoint_id,
            "deepseek-chat",
            "session-a",
            &fixture.provider_ids[1],
        );

        let sticky = resolve_candidates(
            &state,
            &fixture.access,
            "deepseek-chat",
            "chat_completions",
            Some("session-a"),
        )
        .await
        .expect("resolve sticky session");
        assert_eq!(sticky[0].provider.id, fixture.provider_ids[1]);

        let new_session = resolve_candidates(
            &state,
            &fixture.access,
            "deepseek-chat",
            "chat_completions",
            Some("session-b"),
        )
        .await
        .expect("resolve new session");
        assert_eq!(new_session[0].provider.id, fixture.provider_ids[0]);
    }
}

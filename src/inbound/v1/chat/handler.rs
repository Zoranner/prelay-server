use axum::{
    extract::{Extension, State},
    response::Response,
};
use serde_json::Value;

use crate::{
    error::AppError,
    inbound::v1::{
        auth::CurrentProtocolAccess,
        candidates::{hold_reservation, run_endpoint_model_candidates, CandidateAdmission},
        endpoint_resolver::resolve_language_model_candidates,
        error::V1Json,
        policy_egg,
    },
    service::recording::record_provider_observation_best_effort,
    store::storage::ProtocolAccess,
    AppState,
};

use super::candidate::{create_chat_completion_with_candidate, ChatCandidateRequest};

pub(super) async fn create_chat_completion(
    State(state): State<AppState>,
    Extension(access): Extension<CurrentProtocolAccess>,
    V1Json(payload): V1Json<Value>,
) -> Result<Response, AppError> {
    let started_at = std::time::Instant::now();
    let started_at_wall = chrono::Utc::now();
    let model = payload
        .get("model")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::BadRequest("model must not be empty".to_string()))?
        .to_string();
    let is_streaming = payload
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let session_key = access.optional_session_key();
    let session_id = access
        .session_id
        .clone()
        .unwrap_or_else(|| format!("conv_{}", uuid::Uuid::new_v4().simple()));
    let session = access.session_context(&session_id);
    let candidate = ChatCandidateRequest {
        session_id,
        session: session.clone(),
        model: model.clone(),
        session_key: session_key.clone(),
        is_streaming,
        started_at,
        started_at_wall,
    };
    let candidates = resolve_language_model_candidates(
        &state,
        &access,
        &model,
        "chat_completions",
        session_key.as_deref(),
    )
    .await?;
    if policy_egg::applies_to(&model) {
        let provider = candidates
            .first()
            .expect("resolved language model candidates are nonempty")
            .provider
            .clone();
        return policy_egg::execute_chat(policy_egg::ChatExecution {
            state: &state,
            access: &access,
            payload: &payload,
            model: &model,
            provider: &provider,
            session,
            is_streaming,
            started_at,
            started_at_wall,
        })
        .await;
    }
    let estimated_tokens = crate::service::quota::estimate_tokens(&payload);
    let quota = state.quota.clone();
    let storage = state.storage.clone();
    let identity_id = access.identity_id.clone();
    let (response, provider_id, admission) = run_endpoint_model_candidates(
        candidates,
        &state.failover,
        AppError::BadRequest(format!("endpoint is not configured for model={model}")),
        move |resolved| {
            let quota = quota.clone();
            let storage = storage.clone();
            let identity_id = identity_id.clone();
            let provider_id = resolved.provider.id.clone();
            async move {
                let reservation = quota
                    .reserve(&storage, &provider_id, &identity_id, estimated_tokens)
                    .await?;
                let output_tokens_per_second = storage
                    .shared_output_tokens_per_second(&provider_id, &identity_id)
                    .await?;
                Ok(CandidateAdmission {
                    reservation,
                    output_tokens_per_second,
                })
            }
        },
        |resolved, output_tokens_per_second| {
            create_chat_completion_with_candidate(
                &state,
                &access,
                payload.clone(),
                candidate.clone(),
                resolved.clone(),
                output_tokens_per_second,
            )
        },
    )
    .await?;
    if !is_streaming {
        if let Some(session_key) = session_key.as_deref() {
            state
                .session_routes
                .remember(&access.endpoint_id, &model, session_key, &provider_id);
        }
        record_provider_observation_best_effort(
            &state,
            &ProtocolAccess {
                identity_id: access.identity_id.clone(),
                endpoint_id: access.endpoint_id.clone(),
                endpoint_name: access.endpoint_name.clone(),
            },
            &model,
            &provider_id,
        )
        .await;
    }
    Ok(hold_reservation(
        response,
        admission.reservation,
        state.recording.is_some(),
    ))
}

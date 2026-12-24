use std::sync::Arc;

use axum::{
    extract::{Extension, State},
    response::Response,
};
use serde_json::Value;

use crate::{
    codec::{bridge::responses::decode::decode_responses_request, internal::InternalRequest},
    error::AppError,
    inbound::v1::{
        auth::CurrentProtocolAccess,
        candidates::{hold_reservation, run_endpoint_model_candidates, CandidateAdmission},
        endpoint_resolver::resolve_language_model_candidates,
        error::V1Json,
        new_year_egg, policy_egg,
    },
    service::recording::record_provider_observation_best_effort,
    store::storage::{ProtocolAccess, ResponseState},
    AppState,
};

use super::{
    candidate::create_response_with_candidate,
    state::{continuation_items, current_input_items},
};

pub(super) struct ResponseCandidateRequest {
    pub(super) payload: Arc<Value>,
    pub(super) request: Arc<InternalRequest>,
    pub(super) parent_state: Option<Arc<ResponseState>>,
    pub(super) response_id: String,
    pub(super) model_requested: String,
    pub(super) is_streaming: bool,
    pub(super) previous_response_id: Option<String>,
    pub(super) conversation_id: String,
    pub(super) output_tokens_per_second: Option<u32>,
    pub(super) started_at: std::time::Instant,
    pub(super) started_at_wall: chrono::DateTime<chrono::Utc>,
}

pub(super) async fn create_response(
    State(state): State<AppState>,
    Extension(access): Extension<CurrentProtocolAccess>,
    V1Json(payload): V1Json<Value>,
) -> Result<Response, AppError> {
    let now = chrono::Utc::now();
    let request = Arc::new(decode_responses_request(&payload)?);
    if let Some(prepared) = new_year_egg::prepare(&payload, now) {
        let user_name = if prepared.needs_user_name() {
            state
                .storage
                .identity_display_name(&access.identity_id)
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        return Ok(prepared.respond(user_name.as_deref()));
    }
    let started_at = std::time::Instant::now();
    let started_at_wall = chrono::Utc::now();
    let payload = Arc::new(payload);
    let model_requested = request.model.clone();
    let is_streaming = request.stream;
    let response_id = format!("resp_{}", uuid::Uuid::new_v4().simple());
    let previous_response_id = request.previous_response_id.clone();
    let parent_state = match previous_response_id.as_deref() {
        Some(previous_id) => {
            let pending = state.recording.as_ref().and_then(|recording| {
                recording.pending_response_state(&access.identity_id, previous_id)
            });
            match pending {
                Some(state) => Some(Arc::new(state)),
                None => state
                    .storage
                    .load_response_state(&access.identity_id, previous_id)
                    .await?
                    .map(Arc::new),
            }
        }
        None => None,
    };
    if previous_response_id.is_some() && parent_state.is_none() {
        return Err(AppError::openai_previous_response_not_found());
    }
    let conversation_id = parent_state
        .as_ref()
        .and_then(|parent| parent.conversation_id.clone())
        .unwrap_or_else(|| format!("conv_{}", uuid::Uuid::new_v4().simple()));
    let session_key = access.session_key(&conversation_id);
    let candidates = resolve_language_model_candidates(
        &state,
        &access,
        &request.model,
        "responses",
        Some(session_key.as_str()),
    )
    .await?;
    if policy_egg::applies_to(&model_requested) {
        let current_items = current_input_items(payload.as_ref())?;
        let input_items = match parent_state.as_deref() {
            Some(parent) => continuation_items(parent, &current_items),
            None => current_items,
        };
        let provider = candidates
            .first()
            .expect("resolved language model candidates are nonempty")
            .provider
            .clone();
        let session = access.session_context(&conversation_id);
        return policy_egg::execute_responses(policy_egg::ResponsesExecution {
            state: &state,
            access: &access,
            payload: payload.as_ref(),
            model: &model_requested,
            provider: &provider,
            response_id: &response_id,
            previous_response_id: previous_response_id.as_deref(),
            conversation_id: &conversation_id,
            input_items: &input_items,
            is_streaming,
            store: request.store,
            session,
            started_at,
            started_at_wall,
        })
        .await;
    }
    let estimated_tokens = crate::service::quota::estimate_tokens(payload.as_ref());
    let quota = state.quota.clone();
    let storage = state.storage.clone();
    let identity_id = access.identity_id.clone();
    let (response, provider_id, admission) = run_endpoint_model_candidates(
        candidates,
        &state.failover,
        AppError::BadRequest(format!(
            "endpoint is not configured for model={model_requested}"
        )),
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
            create_response_with_candidate(
                &state,
                &access,
                ResponseCandidateRequest {
                    payload: Arc::clone(&payload),
                    request: Arc::clone(&request),
                    parent_state: parent_state.clone(),
                    response_id: response_id.clone(),
                    model_requested: model_requested.clone(),
                    is_streaming,
                    previous_response_id: previous_response_id.clone(),
                    conversation_id: conversation_id.clone(),
                    output_tokens_per_second,
                    started_at,
                    started_at_wall,
                },
                resolved.clone(),
            )
        },
    )
    .await?;
    if !is_streaming {
        state.session_routes.remember(
            &access.endpoint_id,
            &model_requested,
            &session_key,
            &provider_id,
        );
        record_provider_observation_best_effort(
            &state,
            &ProtocolAccess {
                identity_id: access.identity_id.clone(),
                endpoint_id: access.endpoint_id.clone(),
                endpoint_name: access.endpoint_name.clone(),
            },
            &model_requested,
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

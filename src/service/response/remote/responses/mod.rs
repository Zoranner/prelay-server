use std::sync::Arc;

use axum::response::Response;
use serde_json::Value;

use self::candidate::create_response_with_candidate;
use self::state::{continuation_items, current_input_items};
use super::candidates::{hold_reservation, run_endpoint_model_candidates, CandidateAdmission};
use crate::{
    codec::{bridge::responses::decode::decode_responses_request, internal::InternalRequest},
    error::AppError,
    service::{
        recording::record_provider_observation_best_effort,
        response::{
            admission::resolve_candidates,
            local::{
                execute_new_year_responses, execute_responses as execute_policy_responses,
                ResponsesExecution,
            },
            sources::{new_year, policy},
            ResponseAccess,
        },
    },
    AppState,
};

pub(crate) mod activity;
pub(crate) mod candidate;
pub(crate) mod chat;
pub(crate) mod image_budget;
pub(crate) mod native;
pub(crate) mod native_input;
pub(crate) mod sessions;
pub(crate) mod state;
pub(crate) mod stream_rewrite;

pub(crate) struct ResponseCandidateRequest {
    pub(crate) payload: Arc<Value>,
    pub(crate) request: Arc<InternalRequest>,
    pub(crate) input_items: Arc<Vec<Value>>,
    pub(crate) response_id: String,
    pub(crate) model_requested: String,
    pub(crate) is_streaming: bool,
    pub(crate) previous_response_id: Option<String>,
    pub(crate) conversation_id: String,
    pub(crate) output_tokens_per_second: Option<u32>,
    pub(crate) started_at: std::time::Instant,
    pub(crate) started_at_wall: chrono::DateTime<chrono::Utc>,
}

pub(crate) async fn execute(
    state: AppState,
    access: ResponseAccess,
    payload: Value,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Response, AppError> {
    let request = Arc::new(decode_responses_request(&payload)?);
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
    let endpoint_access = access.endpoint_access();
    let candidates = resolve_candidates(
        &state,
        &endpoint_access,
        &request.model,
        "responses",
        Some(session_key.as_str()),
    )
    .await?;
    if candidates.iter().all(|candidate| {
        candidate.upstream_protocol == crate::codec::providers::spec::UpstreamProtocol::Responses
    }) {
        if let Some(prepared) = new_year::prepare(payload.as_ref(), now) {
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
            let current_items = current_input_items(payload.as_ref())?;
            let input_items = match parent_state.as_deref() {
                Some(parent) => continuation_items(parent, &current_items),
                None => current_items,
            };
            let session = access.session_context(&conversation_id);
            return execute_new_year_responses(
                ResponsesExecution {
                    state: &state,
                    identity_id: &access.identity_id,
                    endpoint_name: &access.endpoint_name,
                    payload: payload.as_ref(),
                    model: &model_requested,
                    provider: &candidates[0].provider,
                    response_id: &response_id,
                    previous_response_id: previous_response_id.as_deref(),
                    conversation_id: &conversation_id,
                    input_items: &input_items,
                    is_streaming,
                    store: request.store,
                    session,
                    started_at,
                    started_at_wall,
                },
                prepared,
                user_name.as_deref(),
            )
            .await;
        }
    }
    if policy::applies_to(&model_requested) {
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
        return execute_policy_responses(ResponsesExecution {
            state: &state,
            identity_id: &access.identity_id,
            endpoint_name: &access.endpoint_name,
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
    let current_items = current_input_items(payload.as_ref())?;
    let business_current_items =
        crate::codec::clients::codex::strip_new_year_presentation_records(&current_items);
    let estimated_payload = if business_current_items.len() == current_items.len() {
        payload.as_ref().clone()
    } else {
        let mut estimated = payload.as_ref().clone();
        estimated["input"] = Value::Array(business_current_items);
        estimated
    };
    let estimated_tokens = crate::service::quota::estimate_tokens(&estimated_payload);
    let raw_input_items = match parent_state.as_deref() {
        Some(parent) => continuation_items(parent, &current_items),
        None => current_items,
    };
    let business_input = Arc::new(
        crate::codec::clients::codex::strip_new_year_presentation_records(&raw_input_items),
    );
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
                    input_items: Arc::clone(&business_input),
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
            &endpoint_access,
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

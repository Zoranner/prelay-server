use axum::{
    body::Body,
    http::{header, StatusCode},
    response::Response,
};
use futures::TryStreamExt;
use serde_json::Value;

use crate::domain::activity::ActivityErrorCode;
use crate::{
    codec::activity::{
        conversation_events_from_image_request, conversation_events_from_image_response,
    },
    codec::bridge::stream::{upstream_bytes_stream, verify_upstream_sse_head, with_sse_keepalive},
    codec::providers::spec::{
        provider_upstream_base_url, with_provider_headers, RequestHeaderContext,
    },
    domain::activity::{RawStreamContentCapture, RawStreamProtocol, SessionContext},
    error::AppError,
    inbound::v1::auth::CurrentProtocolAccess,
    service::{
        failover::{failure_policy, upstream_status_policy},
        recording::{record_image_stream_with_journal, ImageStreamRecording, StreamRollout},
        response::admission::ResolvedEndpointProvider,
        response::remote::candidates::{StreamCompletion, StreamSettlement},
        upstream_errors::upstream_observability,
    },
    store::storage::ProtocolAccess,
    AppState,
};

use super::activity::{image_activity, record_image_activity, ImageActivityParams};

#[derive(Clone)]
pub(super) struct ImageCandidateRequest {
    pub(super) session_id: String,
    pub(super) session: SessionContext,
    pub(super) model: String,
    pub(super) session_key: Option<String>,
    pub(super) is_streaming: bool,
    pub(super) started_at: std::time::Instant,
    pub(super) started_at_wall: chrono::DateTime<chrono::Utc>,
}

pub(super) async fn create_image_generation_with_candidate(
    state: &AppState,
    access: &CurrentProtocolAccess,
    mut payload: Value,
    candidate: ImageCandidateRequest,
    resolved: ResolvedEndpointProvider,
) -> Result<Response, AppError> {
    let ImageCandidateRequest {
        session_id,
        session,
        model,
        session_key,
        is_streaming,
        started_at,
        started_at_wall,
    } = candidate;
    let provider = resolved.provider;
    let model_upstream = resolved.model_upstream;

    payload["model"] = Value::String(model_upstream.clone());
    let upstream_base_url = provider_upstream_base_url(&provider, resolved.upstream_protocol);
    let upstream_url = format!(
        "{}/images/generations",
        upstream_base_url.trim_end_matches('/')
    );
    let upstream_started_at = std::time::Instant::now();
    let client = state.provider_client(&provider.provider_type)?;
    let upstream_request = with_provider_headers(
        client.post(upstream_url).bearer_auth(&provider.api_key),
        state
            .provider_catalog
            .provider_request_headers(&provider.provider_type),
        &RequestHeaderContext {
            session_id: Some(&session_id),
        },
    )
    .json(&payload);
    let mut upstream_response = match crate::outbound::client::send_with_retry(
        crate::outbound::client::policy(),
        |error| failure_policy(error).retry_same_candidate,
        |status| upstream_status_policy(status).retry_same_candidate,
        upstream_request,
    )
    .await
    {
        Ok(response) => response,
        Err(error) => {
            let (status, error_code, safe_error_message) = match &error {
                AppError::Upstream {
                    status: Some(StatusCode::GATEWAY_TIMEOUT),
                    ..
                } => (
                    Some(StatusCode::GATEWAY_TIMEOUT),
                    ActivityErrorCode::UPSTREAM_RESPONSE_HEAD_TIMEOUT,
                    "upstream response head timed out",
                ),
                _ => (
                    None,
                    ActivityErrorCode::UPSTREAM_CONNECT,
                    "upstream connect failed",
                ),
            };
            record_image_activity(
                state,
                access,
                &session,
                started_at_wall,
                image_activity(ImageActivityParams {
                    access,
                    provider: &provider,
                    model_requested: model,
                    model_upstream,
                    status: "failed",
                    http_status: status.map_or(0, |status| status.as_u16() as i64),
                    error_code: Some(error_code),
                    is_streaming,
                    latency_ms: started_at.elapsed().as_millis() as i64,
                    upstream_latency_ms: None,
                    upstream_request_id: None,
                    error_message: Some(safe_error_message.to_string()),
                }),
                conversation_events_from_image_request(&payload),
                Vec::new(),
            )
            .await?;
            return Err(AppError::Upstream {
                status,
                message: safe_error_message.to_string(),
            });
        }
    };
    let upstream_latency_ms = upstream_started_at.elapsed().as_millis() as i64;
    let upstream_status = upstream_response.status();

    if !upstream_status.is_success() {
        let observability = upstream_observability(upstream_response.headers(), None);
        let safe_error_message = format!("upstream request failed: status={upstream_status}");
        record_image_activity(
            state,
            access,
            &session,
            started_at_wall,
            image_activity(ImageActivityParams {
                access,
                provider: &provider,
                model_requested: model.clone(),
                model_upstream,
                status: "failed",
                http_status: upstream_status.as_u16() as i64,
                error_code: Some(ActivityErrorCode::UPSTREAM_STATUS),
                is_streaming,
                latency_ms: started_at.elapsed().as_millis() as i64,
                upstream_latency_ms: None,
                upstream_request_id: observability.request_id,
                error_message: Some(safe_error_message.clone()),
            }),
            conversation_events_from_image_request(&payload),
            Vec::new(),
        )
        .await?;
        return Err(AppError::Upstream {
            status: Some(upstream_status),
            message: safe_error_message,
        });
    }

    let content_type = upstream_response
        .headers()
        .get(header::CONTENT_TYPE)
        .cloned();
    let upstream_request_id = upstream_observability(upstream_response.headers(), None).request_id;

    if is_streaming {
        let content_capture = RawStreamContentCapture::new(RawStreamProtocol::ImageGeneration);
        let settlement = StreamSettlement::new(
            state.clone(),
            ProtocolAccess {
                identity_id: access.identity_id.clone(),
                endpoint_id: access.endpoint_id.clone(),
                endpoint_name: access.endpoint_name.clone(),
            },
            model.clone(),
            session_key,
            provider.id.clone(),
            StreamCompletion::Signal(content_capture.completion()),
        );
        let log = image_activity(ImageActivityParams {
            access,
            provider: &provider,
            model_requested: model,
            model_upstream,
            status: "success",
            http_status: upstream_status.as_u16() as i64,
            error_code: None,
            is_streaming: true,
            latency_ms: started_at.elapsed().as_millis() as i64,
            upstream_latency_ms: Some(upstream_latency_ms),
            upstream_request_id,
            error_message: None,
        });
        let head = verify_upstream_sse_head(&mut upstream_response).await?;
        let stream = upstream_bytes_stream(upstream_response, head).map_err(std::io::Error::other);
        let recorded = record_image_stream_with_journal(
            state,
            access.identity_id.clone(),
            stream,
            log,
            started_at,
            started_at_wall,
            ImageStreamRecording {
                content_capture,
                rollout: StreamRollout {
                    request_events: conversation_events_from_image_request(&payload),
                    session: session.clone(),
                },
            },
        )
        .await?;
        let body = Body::from_stream(with_sse_keepalive(settlement.wrap(recorded)));
        return Ok(upstream_response_with_body(
            upstream_status,
            content_type,
            body,
        ));
    }

    let response_bytes = match upstream_response.bytes().await {
        Ok(response_bytes) => response_bytes,
        Err(_) => {
            let safe_error_message = "failed to read the upstream response body".to_string();
            record_image_activity(
                state,
                access,
                &session,
                started_at_wall,
                image_activity(ImageActivityParams {
                    access,
                    provider: &provider,
                    model_requested: model,
                    model_upstream,
                    status: "failed",
                    http_status: upstream_status.as_u16() as i64,
                    error_code: Some(ActivityErrorCode::UPSTREAM_BODY),
                    is_streaming: false,
                    latency_ms: started_at.elapsed().as_millis() as i64,
                    upstream_latency_ms: Some(upstream_latency_ms),
                    upstream_request_id,
                    error_message: Some(safe_error_message.clone()),
                }),
                conversation_events_from_image_request(&payload),
                Vec::new(),
            )
            .await?;
            return Err(AppError::Upstream {
                status: None,
                message: safe_error_message,
            });
        }
    };
    record_image_activity(
        state,
        access,
        &session,
        started_at_wall,
        image_activity(ImageActivityParams {
            access,
            provider: &provider,
            model_requested: model,
            model_upstream,
            status: "success",
            http_status: upstream_status.as_u16() as i64,
            error_code: None,
            is_streaming: false,
            latency_ms: started_at.elapsed().as_millis() as i64,
            upstream_latency_ms: Some(upstream_latency_ms),
            upstream_request_id,
            error_message: None,
        }),
        conversation_events_from_image_request(&payload),
        conversation_events_from_image_response(),
    )
    .await?;

    Ok(upstream_response_with_body(
        upstream_status,
        content_type,
        Body::from(response_bytes),
    ))
}

fn upstream_response_with_body(
    status: reqwest::StatusCode,
    content_type: Option<reqwest::header::HeaderValue>,
    body: Body,
) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    if let Some(content_type) = content_type {
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, content_type);
    }
    response
}

use axum::http::StatusCode;
use prelay_protocol::V1ErrorCode;

use crate::{error::AppError, service::failover::FailureClass};

pub(super) struct CandidateFailure {
    pub(super) provider_id: String,
    pub(super) provider_name: String,
    pub(super) class: FailureClass,
    pub(super) error: AppError,
}

/// 把每个候选的失败收敛成一个 502，并在 message 中保留逐条状态和原因。
///
/// 多个候选可能返回互相冲突的状态码；继续透传最后一个候选的状态会掩盖
/// 其他候选的真实问题，因此这里统一用网关失败表达“没有候选成功”。
pub(super) fn aggregate_candidate_failures(
    failures: &[CandidateFailure],
    total_candidates: usize,
    limit: usize,
) -> AppError {
    let mut message = if failures.len() < total_candidates {
        format!(
            "no provider candidate succeeded (attempted {} of {}; UPSTREAM_MAX_CANDIDATES={limit})",
            failures.len(),
            total_candidates
        )
    } else {
        format!("all {} provider candidates failed", failures.len())
    };
    message.push(':');
    for (index, failure) in failures.iter().enumerate() {
        message.push_str(&format!(
            "\n{}. {} ({}): {}",
            index + 1,
            failure.provider_name,
            short_provider_id(&failure.provider_id),
            summarize_candidate_error(&failure.error, failure.class),
        ));
    }
    AppError::OpenAi {
        status: StatusCode::BAD_GATEWAY,
        error_type: "api_error",
        code: V1ErrorCode::UpstreamStatus.as_str(),
        param: None,
        message,
    }
}

fn short_provider_id(provider_id: &str) -> &str {
    provider_id.get(..8).unwrap_or(provider_id)
}

fn summarize_candidate_error(error: &AppError, class: FailureClass) -> String {
    let (status, code, message) = match error {
        AppError::Upstream { status, message } => (
            status.unwrap_or(StatusCode::BAD_GATEWAY),
            "upstream_status",
            message.clone(),
        ),
        AppError::UpstreamInvalidResponse { message } => (
            StatusCode::BAD_GATEWAY,
            "upstream_invalid_response",
            message.clone(),
        ),
        AppError::RequestTimeout { message } => (
            StatusCode::GATEWAY_TIMEOUT,
            "upstream_status",
            message.clone(),
        ),
        AppError::OpenAi {
            status,
            code,
            message,
            ..
        } => (*status, *code, message.clone()),
        AppError::Protocol { code, message } => (
            crate::service::response::status::http_status_for(*code),
            code.as_str(),
            message.clone(),
        ),
        AppError::BadRequest(message) => (
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            message.clone(),
        ),
        AppError::PayloadTooLarge(message) => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            message.clone(),
        ),
        AppError::Unauthorized => (
            StatusCode::UNAUTHORIZED,
            "invalid_api_key",
            "invalid or missing API key".to_string(),
        ),
        AppError::NotFound(message) => (StatusCode::NOT_FOUND, "not_found", message.clone()),
        AppError::RecordingUnavailable(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "recording_unavailable",
            "recording service is unavailable".to_string(),
        ),
        AppError::Internal(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error".to_string(),
        ),
    };
    format!(
        "{} {} [{}] - {}; class={}",
        status.as_u16(),
        status.canonical_reason().unwrap_or("Upstream Error"),
        code,
        limit_summary(&message, 320),
        class.label(),
    )
}

fn limit_summary(message: &str, limit: usize) -> String {
    if message.chars().count() <= limit {
        return message.to_string();
    }
    let mut truncated = message.chars().take(limit).collect::<String>();
    truncated.push_str("...");
    truncated
}

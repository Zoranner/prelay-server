use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};

use prelay_protocol::{ProtocolErrorCode, V1ErrorCode};

#[derive(Debug)]
pub enum AppError {
    NotFound(String),
    Unauthorized,
    BadRequest(String),
    PayloadTooLarge(String),
    Upstream {
        status: Option<StatusCode>,
        message: String,
    },
    UpstreamInvalidResponse {
        message: String,
    },
    Protocol {
        code: ProtocolErrorCode,
        message: String,
    },
    OpenAi {
        status: StatusCode,
        error_type: &'static str,
        code: &'static str,
        param: Option<&'static str>,
        message: String,
    },
    RecordingUnavailable(String),
    Internal(anyhow::Error),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match &self {
            AppError::Protocol {
                code: ProtocolErrorCode::Internal,
                ..
            } => {
                tracing::error!(
                    error_code = ProtocolErrorCode::Internal.as_str(),
                    http_status = StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
                    "Internal protocol error"
                );
            }
            AppError::Internal(_) => {
                tracing::error!(
                    error_code = ProtocolErrorCode::Internal.as_str(),
                    http_status = StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
                    "Internal server error"
                );
            }
            AppError::RecordingUnavailable(_) => {
                tracing::error!(
                    error_code = V1ErrorCode::RecordingUnavailable.as_str(),
                    http_status = StatusCode::SERVICE_UNAVAILABLE.as_u16(),
                    "Recording service is unavailable"
                );
            }
            _ => {}
        }

        crate::inbound::v1::error::V1Error::from(self).into_response()
    }
}

impl AppError {
    pub(crate) fn openai_invalid(param: &'static str, message: impl Into<String>) -> Self {
        Self::OpenAi {
            status: StatusCode::BAD_REQUEST,
            error_type: "invalid_request_error",
            code: V1ErrorCode::InvalidRequestError.as_str(),
            param: Some(param),
            message: message.into(),
        }
    }

    pub(crate) fn openai_unsupported(param: &'static str, message: impl Into<String>) -> Self {
        Self::OpenAi {
            status: StatusCode::BAD_REQUEST,
            error_type: "invalid_request_error",
            code: V1ErrorCode::UnsupportedParameter.as_str(),
            param: Some(param),
            message: message.into(),
        }
    }

    pub(crate) fn openai_previous_response_not_found() -> Self {
        Self::OpenAi {
            status: StatusCode::BAD_REQUEST,
            error_type: "invalid_request_error",
            code: V1ErrorCode::PreviousResponseNotFound.as_str(),
            param: Some("previous_response_id"),
            message: "Previous response not found".to_string(),
        }
    }

    pub fn is_retryable_upstream(&self) -> bool {
        match self {
            Self::Upstream { status: None, .. } => true,
            Self::Upstream {
                status: Some(status),
                ..
            } => matches!(status.as_u16(), 408 | 429 | 500..=599),
            _ => false,
        }
    }

    pub fn is_failoverable_upstream(&self) -> bool {
        matches!(
            self,
            Self::Upstream { .. } | Self::UpstreamInvalidResponse { .. }
        )
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        AppError::Internal(e)
    }
}

#[cfg(test)]
#[path = "inbound/api/recording_error_tests.rs"]
mod extra_tests;

#[cfg(test)]
#[path = "inbound/api/error_tests.rs"]
mod tests;

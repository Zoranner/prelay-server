use axum::{
    async_trait,
    extract::{
        rejection::{JsonRejection, QueryRejection},
        FromRequest, FromRequestParts, Query, Request,
    },
    http::{request::Parts, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use prelay_protocol::{ProtocolErrorBody, ProtocolErrorCode, ProtocolErrorResponse};

use crate::error::AppError;
use crate::inbound::error_status::http_status_for;

/// 管理 API 的错误响应。
///
/// 管理面与 `/v1` 协议面共用 [`AppError`] 作为内部错误，但对外只输出稳定错误码：
/// `{"error": {"code": ..., "message": ...}}`。`message` 只承担诊断用途，
/// 管理面自写文本统一为 ASCII 英文；面向用户的文案由客户端按 `code` 决定。
///
/// 管理面自己产生的错误必须用 [`ApiError`] 的构造函数显式给出 `code`；
/// 只有存储层、共享工具函数返回的 [`AppError`] 才经 `From` 适配，
/// 此时按错误类别落到对应 code。
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: ProtocolErrorCode,
    message: String,
}

impl ApiError {
    pub fn new(code: ProtocolErrorCode, message: impl Into<String>) -> Self {
        Self {
            status: http_status_for(code),
            code,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ProtocolErrorCode::NotFound, message)
    }

    pub fn validation_failed(message: impl Into<String>) -> Self {
        Self::new(ProtocolErrorCode::ValidationFailed, message)
    }

    pub fn invalid_credential() -> Self {
        Self::new(
            ProtocolErrorCode::InvalidCredential,
            "invalid or missing device credential",
        )
    }

    pub fn internal(error: impl Into<anyhow::Error>) -> Self {
        // 与其他内部错误一致：只记录错误类别，不把诊断内容写进日志或响应。
        let error = error.into();
        let category = error_category(&error);
        Self::internal_response(category)
    }

    fn internal_response(category: &'static str) -> Self {
        internal_error_log(StatusCode::INTERNAL_SERVER_ERROR, category);
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: ProtocolErrorCode::Internal,
            message: "Internal server error".to_string(),
        }
    }

    fn with_status(mut self, status: Option<StatusCode>) -> Self {
        if let Some(status) = status {
            self.status = status;
        }
        self
    }

    fn from_json_rejection(rejection: JsonRejection) -> Self {
        Self::rejected_by_extractor(rejection.status(), rejection.body_text())
    }

    fn from_query_rejection(rejection: QueryRejection) -> Self {
        Self::rejected_by_extractor(rejection.status(), rejection.body_text())
    }

    /// 提取器拒绝：请求本身不合法，归到 validation_failed，保留原始状态与诊断。
    fn rejected_by_extractor(status: StatusCode, message: String) -> Self {
        if status.is_client_error() {
            return Self::validation_failed(message).with_status(Some(status));
        }
        Self::internal(anyhow::anyhow!(message))
    }
}

impl From<AppError> for ApiError {
    fn from(error: AppError) -> Self {
        match error {
            AppError::Protocol {
                code: ProtocolErrorCode::Internal,
                ..
            } => Self::internal_response("protocol_internal"),
            AppError::Protocol { code, message } => {
                Self::new(code, normalize_management_message(code, message))
            }
            AppError::NotFound(message) => Self::not_found(normalize_management_message(
                ProtocolErrorCode::NotFound,
                message,
            )),
            AppError::Unauthorized => Self::invalid_credential(),
            AppError::BadRequest(message) => Self::validation_failed(normalize_management_message(
                ProtocolErrorCode::ValidationFailed,
                message,
            )),
            AppError::PayloadTooLarge(message) => Self::validation_failed(
                normalize_management_message(ProtocolErrorCode::ValidationFailed, message),
            )
            .with_status(Some(StatusCode::PAYLOAD_TOO_LARGE)),
            AppError::OpenAi { status, code, .. } => {
                // 管理面不承载推理协议的错误；走到这里说明调用链放错了层。
                tracing::error!(
                    error_code = "internal",
                    http_status = status.as_u16(),
                    openai_code = code,
                    "openai error mapped onto the management surface"
                );
                Self::internal_response("openai_on_management_surface")
            }
            // 管理面不承载上游故障：上游结果通过 ProviderOperationResponse 返回。
            // 这里保留上游状态和消息，避免把诊断信息替换成通用的内部错误。
            AppError::Upstream { status, message } => {
                Self::new(ProtocolErrorCode::ProviderUpstreamUnavailable, message)
                    .with_status(status)
            }
            AppError::UpstreamInvalidResponse { message } => Self::new(
                ProtocolErrorCode::ProviderUpstreamUnavailable,
                normalize_management_message(
                    ProtocolErrorCode::ProviderUpstreamUnavailable,
                    message,
                ),
            )
            .with_status(Some(StatusCode::BAD_GATEWAY)),
            AppError::RequestTimeout { message } => Self::new(
                ProtocolErrorCode::ProviderUpstreamUnavailable,
                normalize_management_message(
                    ProtocolErrorCode::ProviderUpstreamUnavailable,
                    message,
                ),
            )
            .with_status(Some(StatusCode::GATEWAY_TIMEOUT)),
            AppError::RecordingUnavailable(_) => Self::new(
                ProtocolErrorCode::ServiceUnavailable,
                "Recording service unavailable".to_string(),
            ),
            AppError::Internal(error) => Self::internal(error),
        }
    }
}

impl From<crate::store::storage::StorageError> for ApiError {
    fn from(error: crate::store::storage::StorageError) -> Self {
        Self::from(AppError::from(error))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ProtocolErrorBody::new(self.code, self.message);
        (self.status, Json(ProtocolErrorResponse { error: body })).into_response()
    }
}

/// 管理 API 的 JSON 提取器。
///
/// 请求体解析失败（语法错误、字段不匹配、Content-Type 不对、超出体积上限）同样走
/// [`ApiError`]，保证管理面任何错误响应都是 `{"error": {"code", "message"}}`。
pub struct ApiJson<T>(pub T);

#[async_trait]
impl<S, T> FromRequest<S> for ApiJson<T>
where
    Json<T>: FromRequest<S, Rejection = JsonRejection>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(request, state)
            .await
            .map_err(ApiError::from_json_rejection)?;
        Ok(Self(value))
    }
}

/// 管理 API 的查询参数提取器，拒绝行为与 [`ApiJson`] 一致。
pub struct ApiQuery<T>(pub T);

#[async_trait]
impl<S, T> FromRequestParts<S> for ApiQuery<T>
where
    Query<T>: FromRequestParts<S, Rejection = QueryRejection>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(value) = Query::<T>::from_request_parts(parts, state)
            .await
            .map_err(ApiError::from_query_rejection)?;
        Ok(Self(value))
    }
}

fn error_category(error: &anyhow::Error) -> &'static str {
    if let Some(error) = error.downcast_ref::<crate::store::storage::StorageError>() {
        error.category()
    } else if error.downcast_ref::<sea_orm::DbErr>().is_some() {
        "database"
    } else if error.downcast_ref::<serde_json::Error>().is_some() {
        "serialization"
    } else if error.downcast_ref::<reqwest::Error>().is_some() {
        "http_client"
    } else if error.downcast_ref::<std::io::Error>().is_some() {
        "io"
    } else {
        "unknown"
    }
}

/// 管理面自写诊断统一为 ASCII 英文；上游透传的原文不经过这里。
fn normalize_management_message(code: ProtocolErrorCode, message: String) -> String {
    if message.is_ascii() {
        return message;
    }

    tracing::debug!(
        error_code = code.as_str(),
        "management error diagnostic contained non-ASCII text"
    );
    if code == ProtocolErrorCode::ValidationFailed {
        "request validation failed".to_string()
    } else {
        code.as_str().replace('_', " ")
    }
}

fn internal_error_log(status: StatusCode, category: &'static str) {
    tracing::error!(
        error_code = ProtocolErrorCode::Internal.as_str(),
        error_category = category,
        http_status = status.as_u16(),
        "Internal server error"
    );
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use serde_json::Value;

    use super::*;

    async fn error_payload(error: AppError) -> (StatusCode, Value) {
        let response = ApiError::from(error).into_response();
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("read error response");
        (
            status,
            serde_json::from_slice(&body).expect("error response is JSON"),
        )
    }

    #[tokio::test]
    async fn internal_error_variants_are_reported_with_their_code() {
        for (error, expected_status, expected_code) in [
            (
                AppError::NotFound("catalog entry does not exist".to_string()),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                AppError::Unauthorized,
                StatusCode::UNAUTHORIZED,
                "invalid_credential",
            ),
            (
                AppError::BadRequest("protocol is not supported".to_string()),
                StatusCode::BAD_REQUEST,
                "validation_failed",
            ),
            (
                AppError::Protocol {
                    code: ProtocolErrorCode::ProviderNotVisible,
                    message: "provider is not visible to identity".to_string(),
                },
                StatusCode::NOT_FOUND,
                "provider_not_visible",
            ),
        ] {
            let (status, payload) = error_payload(error).await;
            assert_eq!(status, expected_status);
            assert_eq!(payload["error"]["code"], expected_code);
            assert!(payload["error"]["message"].is_string());
        }
    }

    #[tokio::test]
    async fn internal_errors_hide_diagnostics_behind_a_stable_code() {
        let (status, payload) = error_payload(AppError::Internal(anyhow::anyhow!(
            "provider_key=provider-secret; credential=secret-value"
        )))
        .await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(payload["error"]["code"], "internal");
        assert_eq!(payload["error"]["message"], "Internal server error");
        assert!(!payload.to_string().contains("provider-secret"));
        assert!(!payload.to_string().contains("secret-value"));
    }

    #[tokio::test]
    async fn recording_unavailable_on_management_surface_uses_service_unavailable() {
        let (status, payload) = error_payload(AppError::RecordingUnavailable(
            "journal fsync timed out; payload=secret".to_string(),
        ))
        .await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(payload["error"]["code"], "service_unavailable");
        assert_eq!(payload["error"]["message"], "Recording service unavailable");
        assert!(!payload.to_string().contains("secret"));
    }

    #[tokio::test]
    async fn non_ascii_validation_diagnostics_are_normalized() {
        let (status, payload) = error_payload(AppError::Protocol {
            code: ProtocolErrorCode::ValidationFailed,
            message: "模型不存在".to_string(),
        })
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(payload["error"]["code"], "validation_failed");
        assert_eq!(payload["error"]["message"], "request validation failed");

        let (status, payload) = error_payload(AppError::BadRequest("模型不存在".to_string())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(payload["error"]["code"], "validation_failed");
        assert_eq!(payload["error"]["message"], "request validation failed");

        let (status, payload) = error_payload(AppError::UpstreamInvalidResponse {
            message: "上游响应格式无效".to_string(),
        })
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(payload["error"]["code"], "provider_upstream_unavailable");
        assert_eq!(payload["error"]["message"], "provider upstream unavailable");
    }

    #[test]
    fn storage_errors_keep_their_category() {
        let error = anyhow::Error::new(crate::store::storage::StorageError::Serialization(
            serde_json::from_str::<i32>("not json").expect_err("invalid json"),
        ));

        assert_eq!(error_category(&error), "storage.serialization");
    }

    #[test]
    fn storage_internal_errors_keep_their_error_chain() {
        let error = AppError::from(crate::store::storage::StorageError::Serialization(
            serde_json::from_str::<i32>("not json").expect_err("invalid json"),
        ));

        assert!(matches!(error, AppError::Internal(_)));
    }

    #[tokio::test]
    async fn upstream_failures_keep_their_status_and_diagnostic_message() {
        let (status, payload) = error_payload(AppError::Upstream {
            status: Some(StatusCode::TOO_MANY_REQUESTS),
            message: "upstream rejected the request".to_string(),
        })
        .await;

        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(payload["error"]["code"], "provider_upstream_unavailable");
        assert_eq!(payload["error"]["message"], "upstream rejected the request");
    }
}

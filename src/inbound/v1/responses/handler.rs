use axum::{
    extract::{Extension, State},
    response::Response,
};
use serde_json::Value;

use crate::{
    error::AppError,
    inbound::v1::{auth::CurrentProtocolAccess, error::V1Json},
    service::response::remote::responses,
    AppState,
};

pub(super) async fn create_response(
    State(state): State<AppState>,
    Extension(access): Extension<CurrentProtocolAccess>,
    V1Json(payload): V1Json<Value>,
) -> Result<Response, AppError> {
    responses::execute(state, access.response_access(), payload).await
}

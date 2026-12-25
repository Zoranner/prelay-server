use axum::{routing::post, Router};

use crate::AppState;

mod handler;

#[cfg(test)]
mod tests;

pub fn router() -> Router<AppState> {
    Router::new().route("/responses", post(handler::create_response))
}

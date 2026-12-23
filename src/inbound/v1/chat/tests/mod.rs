use axum::{
    body::Body,
    extract::State,
    http::{Request, StatusCode},
    middleware,
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use bytes::Bytes;
use futures::StreamExt;
use serde_json::json;
use std::{convert::Infallible, time::Duration};
use tokio::net::TcpListener;
use tower::ServiceExt;

use super::{handler::create_chat_completion, router};
pub(crate) use crate::inbound::v1::error::V1Json;
use crate::{
    domain::registry::ProviderCapabilityOverrides,
    inbound::v1::endpoint_resolver::{
        create_shared_test_endpoint_auth, create_shared_test_endpoint_auth_pair,
        create_test_endpoint_auth, create_test_endpoint_auth_with_candidates, test_provider,
        test_provider_with_capabilities,
    },
    AppState,
};

async fn test_state() -> AppState {
    crate::test_support::test_state().await
}

mod activities;
mod auth;
mod candidates;
mod fixtures;
mod routing;
mod streaming;

use fixtures::*;

use axum::body::Body;
use axum::{
    extract::State,
    http::{Request, StatusCode},
    middleware,
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use bytes::Bytes;
use futures::{StreamExt, TryStreamExt};
use serde_json::json;
use std::{convert::Infallible, time::Duration};
use tokio::net::TcpListener;
use tower::ServiceExt;

use super::{
    handler::{create_response, create_response_at},
    router,
};
pub(crate) use crate::inbound::v1::error::V1Json;
use crate::inbound::v1::test_support::{
    create_empty_test_endpoint_auth, create_shared_test_endpoint_auth,
    create_shared_test_endpoint_auth_for, create_test_endpoint_auth,
    create_test_endpoint_auth_with_candidates, test_provider,
};

mod activities;
mod auth;
mod candidates;
mod fixtures;
mod native_budget;
mod new_year_egg;
mod new_year_history;
mod routing;
mod sessions;
mod streaming;

use fixtures::*;

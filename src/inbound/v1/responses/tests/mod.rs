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

use super::{handler::create_response, router};
use crate::inbound::v1::endpoint_resolver::{
    create_empty_test_endpoint_auth, create_shared_test_endpoint_auth,
    create_shared_test_endpoint_auth_for, create_test_endpoint_auth,
    create_test_endpoint_auth_with_candidates, test_provider,
};
pub(crate) use crate::inbound::v1::error::V1Json;

mod activities;
mod auth;
mod candidates;
mod fixtures;
mod native_budget;
mod new_year_egg;
mod routing;
mod sessions;
mod streaming;

use fixtures::*;

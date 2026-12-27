use std::{
    convert::Infallible,
    io,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use super::{handler::create_image_generation, router};
pub(crate) use crate::inbound::v1::error::V1Json;
use crate::{
    inbound::v1::test_support::{
        create_test_endpoint_auth, create_test_endpoint_auth_with_candidates, test_provider,
        test_provider_with_capabilities,
    },
    AppState,
};
use axum::{
    body::{to_bytes, Body},
    extract::State,
    http::{header, HeaderValue, Response, StatusCode},
    middleware,
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use bytes::Bytes;
use futures::StreamExt;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde_json::{json, Value};
use tokio::{net::TcpListener, sync::Notify};

#[derive(Clone)]
struct UpstreamState {
    hits: Arc<AtomicUsize>,
    payloads: Arc<Mutex<Vec<Value>>>,
    status: StatusCode,
    body: Bytes,
    content_type: HeaderValue,
    request_id: Option<HeaderValue>,
}

struct UpstreamFixture {
    url: String,
    hits: Arc<AtomicUsize>,
    payloads: Arc<Mutex<Vec<Value>>>,
}

async fn test_state() -> AppState {
    crate::test_support::test_state().await
}

async fn test_state_with_connection() -> (AppState, DatabaseConnection) {
    let connection = crate::test_support::test_database_connection().await;
    let storage = crate::store::storage::Storage::from_connection(
        connection.clone(),
        crate::store::storage::MasterKey::from_bytes([0; 32]),
    );
    let activity_store = crate::service::activity::ActivityStore::new(
        storage.clone(),
        crate::store::rollout::RolloutStore::new(
            std::env::temp_dir().join(format!("prelay-rollout-test-{}", uuid::Uuid::new_v4())),
        ),
    );
    let provider_catalog = std::sync::Arc::new(crate::test_support::fixture_catalog());
    let state = AppState {
        provider_catalog: provider_catalog.clone(),
        storage,
        activity_store,
        client: reqwest::Client::new(),
        provider_clients: Default::default(),
        client_update: crate::outbound::integrations::client_update::ClientUpdateCache::unavailable(
            reqwest::Client::new(),
        ),
        agent_update: crate::outbound::integrations::agent_update::AgentUpdateStore::unavailable(),
        extensions: crate::outbound::integrations::extensions::ExtensionCatalog::unavailable(
            reqwest::Client::new(),
        ),
        failover: Default::default(),
        session_routes: Default::default(),
        quota: crate::service::quota::QuotaService::new(reqwest::Client::new(), provider_catalog),
        recording: None,
        client_domain_policy: Default::default(),
    };
    (state, connection)
}

/// 让活动插入必然失败，用于验证活动写入失败时的路由行为。
async fn reject_activity_inserts(connection: &DatabaseConnection) {
    connection
        .execute_unprepared(
            "CREATE OR REPLACE FUNCTION reject_activity_inserts() RETURNS trigger AS $$ \
             BEGIN RAISE EXCEPTION 'forced activity failure'; END $$ LANGUAGE plpgsql",
        )
        .await
        .expect("create activity failure function");
    connection
        .execute_unprepared(
            "CREATE TRIGGER reject_activity_inserts BEFORE INSERT ON identity_activities \
             FOR EACH ROW EXECUTE FUNCTION reject_activity_inserts()",
        )
        .await
        .expect("create activity failure trigger");
}

mod activities;
mod candidates;
mod fixtures;
mod routing;
mod streaming;

use fixtures::*;

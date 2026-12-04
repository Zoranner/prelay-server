//! 已完成 turn 的端到端物化用例。

use std::collections::BTreeMap;

use sea_orm::{DbBackend, MockDatabase, Value};
use serde_json::json;
use tempfile::tempdir;

use super::sink::usage_event;
use crate::{
    domain::{activity::SessionContext, stats::ActivityInsert},
    store::{
        recording_journal::{
            materializer::MaterializeSink,
            payload::{RecordedContentEvent, ResponseStateRecord, TurnCompletedRecord, TurnTiming},
            record::{RecordEnvelope, RecordKind},
            sink::ActivityMaterializeSink,
            PendingIdentities, PendingResponseStates,
        },
        rollout::RolloutStore,
        storage::{MasterKey, ResponseState, Storage},
    },
};

#[tokio::test]
async fn materializes_a_completed_turn_into_the_thread_and_database() {
    let directory = tempdir().expect("temporary rollout directory");
    let string = |value: &str| Value::String(Some(value.to_string()));
    let database = MockDatabase::new(DbBackend::Postgres)
        .append_query_results([
            vec![BTreeMap::from([(
                "id".to_string(),
                string("activity-sink"),
            )])],
            vec![BTreeMap::from([(
                "activity_id".to_string(),
                string("activity-sink"),
            )])],
            vec![BTreeMap::from([
                ("response_id".to_string(), string("resp-sink")),
                ("identity_id".to_string(), string("identity-1")),
            ])],
        ])
        .into_connection();
    let storage = Storage::from_connection(database.clone(), MasterKey::from_bytes([0; 32]));
    let rollouts = RolloutStore::new(directory.path().to_path_buf());
    let pending = PendingResponseStates::default();
    assert!(pending
        .insert_bounded(
            ResponseState {
                identity_id: "identity-1".to_string(),
                response_id: "resp-sink".to_string(),
                previous_response_id: None,
                conversation_id: Some("conversation-1".to_string()),
                provider_id: "provider-1".to_string(),
                model: "model-1".to_string(),
                upstream_response_id: Some("resp-upstream".to_string()),
                request_items: json!([]),
                response_items: json!([]),
                created_at: "2026-11-17T12:00:01+08:00".to_string(),
                expires_at: "2026-12-17T12:00:01+08:00".to_string(),
            },
            16
        )
        .is_none());
    let pending_identities = PendingIdentities::default();
    pending_identities.register("identity-1");
    let sink = ActivityMaterializeSink::new(
        storage,
        rollouts.clone(),
        pending.clone(),
        pending_identities.clone(),
    );
    let envelope = RecordEnvelope::from_payload(
        "activity-sink",
        "identity-1",
        RecordKind::TurnCompleted,
        "2026-11-17T12:00:00.000+08:00",
        &TurnCompletedRecord {
            activity: ActivityInsert {
                protocol_in: "responses".to_string(),
                protocol_out: "responses".to_string(),
                protocol_upstream: "chat_completions".to_string(),
                provider_id: "provider-1".to_string(),
                provider_name: "Provider One".to_string(),
                provider_type: "openai".to_string(),
                model_requested: "model-1".to_string(),
                model_upstream: "model-upstream".to_string(),
                status: "success".to_string(),
                http_status: 200,
                input_tokens: Some(10),
                output_tokens: Some(4),
                latency_ms: 100,
                ..Default::default()
            },
            session: SessionContext::new("thread-sink"),
            request_events: vec![RecordedContentEvent::new(
                "2026-11-17T12:00:00.100+08:00",
                usage_event(10, 0),
            )],
            response_events: vec![RecordedContentEvent::new(
                "2026-11-17T12:00:00.900+08:00",
                usage_event(10, 4),
            )],
            response_state: Some(ResponseStateRecord {
                response_id: "resp-sink".to_string(),
                previous_response_id: None,
                conversation_id: "conversation-1".to_string(),
                provider_id: "provider-1".to_string(),
                model: "model-1".to_string(),
                upstream_response_id: Some("resp-upstream".to_string()),
                request_items: json!([{"role": "user", "content": "hello"}]),
                response_items: json!([{"type": "message"}]),
            }),
            timing: TurnTiming {
                started_at: "2026-11-17T12:00:00.000+08:00".to_string(),
                first_token_at: None,
                finished_at: Some("2026-11-17T12:00:01.000+08:00".to_string()),
            },
        },
    )
    .expect("build envelope");

    sink.apply(envelope).await.expect("materialize turn");
    assert!(pending.get("identity-1", "resp-sink").is_none());
    assert!(
        !pending_identities.has("identity-1"),
        "materializing a committed record must clear the identity gate"
    );
    let file = rollouts
        .read_verified(&crate::store::rollout::thread_path_at(
            "identity-1",
            "thread-sink",
            "2026-11-17T12:00:00.000+08:00",
        ))
        .expect("read materialized thread");
    assert_eq!(file.events.last().expect("turn end").event_type, "turn_end");
    assert_eq!(
        file.events
            .iter()
            .find(|event| event.event_type == "turn_end")
            .expect("turn end")
            .time,
        "2026-11-17T12:00:01.000+08:00"
    );
    let transactions = database.into_transaction_log();
    let statements = transactions
        .iter()
        .flat_map(|transaction| transaction.statements())
        .collect::<Vec<_>>();
    assert!(statements
        .iter()
        .any(|statement| statement.sql.contains("identity_activities")));
    assert!(statements
        .iter()
        .any(|statement| statement.sql.contains("activity_rollouts")));
    assert!(statements
        .iter()
        .any(|statement| statement.sql.contains("identity_response_sessions")));
    let stored_times = statements
        .iter()
        .flat_map(|statement| statement.values.as_ref().into_iter())
        .flat_map(|values| values.0.iter())
        .filter_map(|value| match value {
            Value::String(Some(value)) => Some(value.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(stored_times.contains(&"2026-11-17T12:00:00.000+08:00"));
    assert!(stored_times.contains(&"2026-11-17T12:00:01.000+08:00"));
}

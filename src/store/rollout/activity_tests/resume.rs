//! 半写 turn 的续写与去重用例。

use serde_json::json;

use super::{
    completed_materialization, finished_materialization, message, session, started_materialization,
    turn,
};
use crate::domain::activity::{EventPhase, RolloutStatus};
use crate::store::rollout::{CompletedTurnMaterialization, RolloutStore, TimedContentDraft};

fn completed_materialization_with_responses(
    responses: &[(&str, &str)],
) -> CompletedTurnMaterialization {
    let mut materialization = completed_materialization();
    materialization.response_events = responses
        .iter()
        .map(|(observed_at, content)| {
            TimedContentDraft::new(
                observed_at.to_string(),
                message(EventPhase::Response, content),
            )
        })
        .collect();
    materialization
}

#[tokio::test]
async fn resumes_an_incomplete_turn_without_duplicating_written_response_events() {
    let root = tempfile::tempdir().expect("temp rollout root");
    let store = RolloutStore::new(root.path().to_path_buf());
    let session = session("thread-materialize");
    let writer = store
        .begin_at(
            "identity-1",
            &session,
            turn("activity-materialize"),
            "2026-11-17T12:00:00.000+08:00".to_string(),
            vec![TimedContentDraft::new(
                "2026-11-17T12:00:00.100+08:00",
                message(EventPhase::Request, "hello"),
            )],
        )
        .await
        .expect("begin incomplete turn");
    drop(writer);

    let (mut writer, written) = store
        .resume_activity_turn("identity-1", &session, "activity-materialize")
        .await
        .expect("resume half-written turn");
    assert!(matches!(&written, Some(events) if events.is_empty()));
    writer
        .append_content_at(
            message(EventPhase::Response, "answer"),
            "2026-11-17T12:00:00.900+08:00",
        )
        .expect("append the first response event");
    drop(writer);

    let summary = store
        .materialize_completed_turn(
            "identity-1",
            completed_materialization_with_responses(&[
                ("2026-11-17T12:00:00.900+08:00", "answer"),
                ("2026-11-17T12:00:00.950+08:00", "follow-up"),
            ]),
        )
        .await
        .expect("replay an incomplete turn");

    assert_eq!(summary.status, RolloutStatus::Completed);
    let events = store
        .read_events("identity-1/thread-materialize.jsonl")
        .expect("read materialized thread");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.payload["content"] == json!("answer"))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.payload["content"] == json!("follow-up"))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.event_type == "turn_end")
            .count(),
        1
    );
}

#[tokio::test]
async fn refuses_to_resume_an_incomplete_turn_that_conflicts_with_the_record() {
    let root = tempfile::tempdir().expect("temp rollout root");
    let store = RolloutStore::new(root.path().to_path_buf());
    let session = session("thread-materialize");
    let writer = store
        .begin_at(
            "identity-1",
            &session,
            turn("activity-materialize"),
            "2026-11-17T12:00:00.000+08:00".to_string(),
            vec![TimedContentDraft::new(
                "2026-11-17T12:00:00.100+08:00",
                message(EventPhase::Request, "hello"),
            )],
        )
        .await
        .expect("begin incomplete turn");
    drop(writer);

    let (mut writer, _) = store
        .resume_activity_turn("identity-1", &session, "activity-materialize")
        .await
        .expect("resume half-written turn");
    writer
        .append_content_at(
            message(EventPhase::Response, "something else"),
            "2026-11-17T12:00:00.900+08:00",
        )
        .expect("append a conflicting response event");
    drop(writer);

    assert!(store
        .materialize_completed_turn("identity-1", completed_materialization())
        .await
        .is_err());
}

#[tokio::test]
async fn resumes_an_incomplete_stream_turn_without_duplicating_response_events() {
    let root = tempfile::tempdir().expect("temp rollout root");
    let store = RolloutStore::new(root.path().to_path_buf());
    let session = session("thread-stream");
    store
        .materialize_started_turn("identity-1", started_materialization())
        .await
        .expect("start turn");

    let (mut writer, written) = store
        .resume_activity_turn("identity-1", &session, "activity-stream")
        .await
        .expect("resume started turn");
    assert!(matches!(&written, Some(events) if events.is_empty()));
    writer
        .append_content_at(
            message(EventPhase::Response, "answer"),
            "2026-11-17T12:00:00.900+08:00",
        )
        .expect("append the first response event");
    drop(writer);

    let summary = store
        .materialize_finished_turn("identity-1", finished_materialization())
        .await
        .expect("finish the resumed turn");

    assert_eq!(summary.status, RolloutStatus::Completed);
    let events = store
        .read_events("identity-1/thread-stream.jsonl")
        .expect("read finished thread");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.payload["content"] == json!("answer"))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.event_type == "turn_end")
            .count(),
        1
    );
}

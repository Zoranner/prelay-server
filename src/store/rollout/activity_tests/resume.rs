//! 半写 turn 的续写与去重用例。

use serde_json::json;

use super::{completed_materialization, message, session, turn};
use crate::domain::activity::{
    ContentDraft, ContentEventBody, ConversationUsage, EventPhase, RolloutStatus, SessionContext,
};
use crate::store::rollout::{
    CompletedTurnMaterialization, FinishedTurnMaterialization, RolloutStore, TimedContentDraft,
};

mod materialize;

fn finished_turn(
    session: &SessionContext,
    activity_id: &str,
    answers: &[&str],
) -> FinishedTurnMaterialization {
    finished_turn_with(
        session,
        activity_id,
        answers
            .iter()
            .map(|answer| message(EventPhase::Response, answer))
            .collect(),
    )
}

fn finished_turn_with(
    session: &SessionContext,
    activity_id: &str,
    response_events: Vec<ContentDraft>,
) -> FinishedTurnMaterialization {
    FinishedTurnMaterialization {
        session: session.clone(),
        activity_id: activity_id.to_string(),
        response_events: response_events
            .into_iter()
            .map(|draft| TimedContentDraft::new("2026-12-04T10:00:35.000+00:00", draft))
            .collect(),
        status: RolloutStatus::Completed,
        http_status: Some(200),
        error_code: None,
        error_message: None,
        finished_at: "2026-12-04T10:00:35.154+00:00".to_string(),
    }
}

fn usage() -> ContentDraft {
    ContentDraft::new(ContentEventBody::Usage(ConversationUsage {
        input_tokens: Some(11),
        output_tokens: Some(22),
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
    }))
}

fn dated_path(thread_id: &str, created_at: &str) -> String {
    super::super::layout::thread_day_path("identity-1", thread_id, created_at)
}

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

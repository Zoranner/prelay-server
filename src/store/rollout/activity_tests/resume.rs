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
async fn resumes_a_turn_whose_body_follows_a_newer_open_turn() {
    let root = tempfile::tempdir().expect("temp rollout root");
    let store = RolloutStore::new(root.path().to_path_buf());
    let session = session("thread-interleaved");
    // A 先开始；B 在 A 还没结束时就进入同一线程，形成交错包络。
    let first = store
        .begin_at(
            "identity-1",
            &session,
            turn("activity-a"),
            "2026-12-04T10:00:16.921+00:00".to_string(),
            vec![TimedContentDraft::new(
                "2026-12-04T10:00:16.921+00:00",
                message(EventPhase::Request, "a-request"),
            )],
        )
        .await
        .expect("begin earlier turn");
    drop(first);
    let second = store
        .begin_at(
            "identity-1",
            &session,
            turn("activity-b"),
            "2026-12-04T10:00:34.099+00:00".to_string(),
            vec![TimedContentDraft::new(
                "2026-12-04T10:00:34.099+00:00",
                message(EventPhase::Request, "b-request"),
            )],
        )
        .await
        .expect("begin later turn while the earlier one is still open");
    drop(second);

    // 先结束的一轮只能把正文追加到文件末尾，也就是落在后开轮的包络里。
    let earlier = store
        .materialize_finished_turn(
            "identity-1",
            finished_turn(&session, "activity-a", &["a-answer"]),
        )
        .await
        .expect("finish the earlier turn");
    assert_eq!(earlier.status, RolloutStatus::Completed);

    // 后结束的一轮不能把前一轮的正文当成自己已经落盘的事件。
    let later = store
        .materialize_finished_turn(
            "identity-1",
            finished_turn(&session, "activity-b", &["b-answer", "b-follow-up"]),
        )
        .await
        .expect("finish the later turn after an interleaved body");
    assert_eq!(later.status, RolloutStatus::Completed);

    let events = store
        .read_events(&dated_path(
            "thread-interleaved",
            "2026-12-04T10:00:16.921+00:00",
        ))
        .expect("read interleaved thread");
    for content in ["a-answer", "b-answer", "b-follow-up"] {
        assert_eq!(
            events
                .iter()
                .filter(|event| event.payload["content"] == json!(content))
                .count(),
            1,
            "{content} must be written exactly once"
        );
    }
    assert_eq!(
        events
            .iter()
            .filter(|event| event.event_type == "turn_end")
            .count(),
        2
    );
}

#[tokio::test]
async fn resumes_a_partial_body_that_already_ends_with_usage() {
    let root = tempfile::tempdir().expect("temp rollout root");
    let store = RolloutStore::new(root.path().to_path_buf());
    let session = session("thread-partial-usage");
    let writer = store
        .begin_at(
            "identity-1",
            &session,
            turn("activity-a"),
            "2026-12-04T10:00:16.921+00:00".to_string(),
            vec![TimedContentDraft::new(
                "2026-12-04T10:00:16.921+00:00",
                message(EventPhase::Request, "a-request"),
            )],
        )
        .await
        .expect("begin turn");
    drop(writer);

    // 崩溃前已经写完正文和 usage，只差 turn_end。
    let (mut writer, written) = store
        .resume_activity_turn("identity-1", &session, "activity-a")
        .await
        .expect("resume the turn");
    assert!(matches!(&written, Some(events) if events.is_empty()));
    writer
        .append_content_at(
            message(EventPhase::Response, "a-answer"),
            "2026-12-04T10:00:35.000+00:00",
        )
        .expect("append the response body");
    writer
        .append_content_at(usage(), "2026-12-04T10:00:35.000+00:00")
        .expect("append usage");
    drop(writer);

    let summary = store
        .materialize_finished_turn(
            "identity-1",
            finished_turn_with(
                &session,
                "activity-a",
                vec![message(EventPhase::Response, "a-answer"), usage()],
            ),
        )
        .await
        .expect("resume a body that already ends with usage");
    assert_eq!(summary.status, RolloutStatus::Completed);

    let events = store
        .read_events(&dated_path(
            "thread-partial-usage",
            "2026-12-04T10:00:16.921+00:00",
        ))
        .expect("read thread");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.event_type == "usage")
            .count(),
        1,
        "usage must not be appended twice"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.payload["content"] == json!("a-answer"))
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
async fn resumes_a_partial_body_written_into_a_newer_turn_envelope() {
    let root = tempfile::tempdir().expect("temp rollout root");
    let store = RolloutStore::new(root.path().to_path_buf());
    let session = session("thread-interleaved-crash");
    let first = store
        .begin_at(
            "identity-1",
            &session,
            turn("activity-a"),
            "2026-12-04T10:00:16.921+00:00".to_string(),
            vec![TimedContentDraft::new(
                "2026-12-04T10:00:16.921+00:00",
                message(EventPhase::Request, "a-request"),
            )],
        )
        .await
        .expect("begin earlier turn");
    drop(first);
    let second = store
        .begin_at(
            "identity-1",
            &session,
            turn("activity-b"),
            "2026-12-04T10:00:34.099+00:00".to_string(),
            vec![TimedContentDraft::new(
                "2026-12-04T10:00:34.099+00:00",
                message(EventPhase::Request, "b-request"),
            )],
        )
        .await
        .expect("begin later turn while the earlier one is still open");
    drop(second);

    // 前一轮的正文只写了一条，进程就中断了；它落在后开轮的包络里。
    let (mut writer, written) = store
        .resume_activity_turn("identity-1", &session, "activity-a")
        .await
        .expect("resume the earlier turn");
    assert!(matches!(&written, Some(events) if events.is_empty()));
    writer
        .append_content_at(
            message(EventPhase::Response, "a-answer"),
            "2026-12-04T10:00:35.000+00:00",
        )
        .expect("append the first response event");
    drop(writer);

    // 重放结束记录：已经落盘的那条不能再写第二遍。
    let summary = store
        .materialize_finished_turn(
            "identity-1",
            finished_turn(&session, "activity-a", &["a-answer", "a-follow-up"]),
        )
        .await
        .expect("resume the partially written turn");
    assert_eq!(summary.status, RolloutStatus::Completed);

    let events = store
        .read_events(&dated_path(
            "thread-interleaved-crash",
            "2026-12-04T10:00:16.921+00:00",
        ))
        .expect("read interleaved thread");
    for content in ["a-answer", "a-follow-up"] {
        assert_eq!(
            events
                .iter()
                .filter(|event| event.payload["content"] == json!(content))
                .count(),
            1,
            "{content} must be written exactly once"
        );
    }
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

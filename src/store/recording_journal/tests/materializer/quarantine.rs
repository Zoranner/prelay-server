use std::sync::Arc;

use tempfile::tempdir;

use crate::store::recording_journal::{journal::JournalRecord, materializer::Materializer};

use super::{open_writer, record, test_cipher, TestSink};

#[tokio::test]
async fn quarantines_a_conflicting_record_without_stalling_later_records() {
    let directory = tempdir().expect("temporary directory");
    {
        let mut writer = open_writer(directory.path(), 1024 * 1024);
        writer
            .append_and_commit(&[
                record("activity-1", 1),
                record("activity-2", 2),
                record("activity-3", 3),
            ])
            .expect("append records");
    }
    let sink = Arc::new(TestSink::default());
    sink.block_on("activity-2:turn_completed");
    let mut materializer =
        Materializer::open(directory.path(), Arc::clone(&sink)).expect("open materializer");

    let summary = materializer
        .replay_all(&test_cipher())
        .await
        .expect("a conflicting record must not block the pipeline");

    assert_eq!(summary.applied_records, 2);
    assert_eq!(summary.quarantined_records, 1);
    assert_eq!(
        sink.applied(),
        vec![
            "activity-1:turn_completed".to_string(),
            "activity-3:turn_completed".to_string()
        ]
    );

    let quarantine = directory.path().join("quarantine");
    let mut files = std::fs::read_dir(&quarantine)
        .expect("quarantine directory")
        .map(|entry| entry.expect("quarantine entry").path())
        .collect::<Vec<_>>();
    files.sort();
    assert_eq!(
        files.len(),
        2,
        "a quarantined record keeps sealed bytes and metadata"
    );
    let sealed = files
        .iter()
        .find(|path| path.extension().and_then(|value| value.to_str()) == Some("sealed"))
        .expect("sealed record");
    let bytes = std::fs::read(sealed).expect("read sealed record");
    assert!(
        !bytes
            .windows(b"activity-2".len())
            .any(|window| window == b"activity-2"),
        "quarantined content must stay encrypted"
    );

    let checkpoint = materializer.checkpoint().expect("checkpoint advanced");
    assert!(checkpoint.last_applied_sequence >= 3);

    let mut next =
        Materializer::open(directory.path(), Arc::clone(&sink)).expect("reopen materializer");
    let replay = next
        .replay_all(&test_cipher())
        .await
        .expect("quarantined record is not replayed");
    assert_eq!(replay.applied_records, 0);
    assert_eq!(replay.quarantined_records, 0);
}

#[tokio::test]
async fn quarantines_a_malformed_logical_record_and_keeps_later_records() {
    let directory = tempdir().expect("temporary directory");
    let receipt = {
        let mut writer = open_writer(directory.path(), 1024 * 1024);
        writer
            .append_and_commit(&[
                JournalRecord::new("activity-bad", "turn_completed", vec![b"not-json".to_vec()]),
                record("activity-2", 2),
            ])
            .expect("append malformed record")
    };
    let sink = Arc::new(TestSink::default());
    let mut materializer =
        Materializer::open(directory.path(), Arc::clone(&sink)).expect("open materializer");
    let summary = materializer
        .replay_all(&test_cipher())
        .await
        .expect("a malformed record is quarantined instead of blocking the pipeline");
    assert_eq!(summary.quarantined_records, 1);
    assert_eq!(
        sink.applied(),
        vec!["activity-2:turn_completed".to_string()]
    );
    let checkpoint = materializer.checkpoint().expect("checkpoint advanced");
    assert_eq!(checkpoint.last_applied_sequence, receipt.last_sequence);
}

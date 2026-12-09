use std::fs;

use super::test_activity;
use crate::{
    domain::activity::rollout::{RolloutStatus, RolloutSummary},
    service::activity::ActivityStore,
    store::rollout::RolloutStore,
};

#[tokio::test]
async fn drops_rollouts_whose_file_is_gone_and_marks_the_layout() {
    let storage = crate::test_support::test_storage().await;
    let identity = storage
        .register_identity(
            "layout-missing-machine",
            "S-layout-missing",
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register identity");
    let root = tempfile::tempdir().expect("temp rollout root");
    fs::create_dir_all(root.path().join(&identity.identity_id)).expect("create identity dir");
    storage
        .insert_activity_with_rollout(
            &identity.identity_id,
            "activity-missing".to_string(),
            test_activity(),
            RolloutSummary {
                activity_id: "activity-missing".to_string(),
                thread_id: String::new(),
                window_id: None,
                generation: 0,
                relative_path: format!("{}/thread-missing.jsonl", identity.identity_id),
                status: RolloutStatus::Writing,
                start_line: 1,
                end_line: 1,
                event_count: 0,
                byte_size: 0,
                sha256: "e".repeat(64),
            },
        )
        .await
        .expect("insert rollout without a thread id");

    let activity_store = ActivityStore::new(
        storage.clone(),
        RolloutStore::new(root.path().to_path_buf()),
    );
    assert_eq!(
        activity_store
            .migrate_rollout_layout()
            .await
            .expect("reconcile missing rollout"),
        0
    );
    assert!(storage
        .find_activity_rollout("activity-missing")
        .await
        .expect("find dropped rollout")
        .is_none());
    assert!(storage
        .rollout_layout_migrated()
        .await
        .expect("read layout marker"));
}

#[tokio::test]
async fn keeps_rollouts_when_the_identity_directory_is_missing() {
    let storage = crate::test_support::test_storage().await;
    let identity = storage
        .register_identity(
            "layout-unmounted-machine",
            "S-layout-unmounted",
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register identity");
    // 不创建身份目录：卷没挂载或目录被整体移走时不能把索引当垃圾清掉。
    let root = tempfile::tempdir().expect("temp rollout root");
    storage
        .insert_activity_with_rollout(
            &identity.identity_id,
            "activity-unmounted".to_string(),
            test_activity(),
            RolloutSummary {
                activity_id: "activity-unmounted".to_string(),
                thread_id: String::new(),
                window_id: None,
                generation: 0,
                relative_path: format!("{}/thread-unmounted.jsonl", identity.identity_id),
                status: RolloutStatus::Writing,
                start_line: 1,
                end_line: 1,
                event_count: 0,
                byte_size: 0,
                sha256: "f".repeat(64),
            },
        )
        .await
        .expect("insert rollout without a thread id");

    let activity_store = ActivityStore::new(
        storage.clone(),
        RolloutStore::new(root.path().to_path_buf()),
    );
    assert_eq!(
        activity_store
            .migrate_rollout_layout()
            .await
            .expect("skip reconciliation"),
        0
    );
    assert!(storage
        .find_activity_rollout("activity-unmounted")
        .await
        .expect("find kept rollout")
        .is_some());
    assert!(!storage
        .rollout_layout_migrated()
        .await
        .expect("read layout marker"));
}

#[tokio::test]
async fn keeps_rollouts_that_only_have_a_recovered_segment() {
    let storage = crate::test_support::test_storage().await;
    let identity = storage
        .register_identity(
            "layout-recovered-machine",
            "S-layout-recovered",
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register identity");
    let root = tempfile::tempdir().expect("temp rollout root");
    let identity_dir = root.path().join(&identity.identity_id);
    fs::create_dir_all(&identity_dir).expect("create identity dir");
    fs::write(
        identity_dir.join("thread-recovered.recovered.jsonl"),
        "{\"v\":1,\"type\":\"meta\",\"thread_id\":\"thread-recovered\",\"created_at\":\"2026-12-04T10:00:00+08:00\"}\n",
    )
    .expect("write recovered segment");
    storage
        .insert_activity_with_rollout(
            &identity.identity_id,
            "activity-recovered".to_string(),
            test_activity(),
            RolloutSummary {
                activity_id: "activity-recovered".to_string(),
                thread_id: "thread-recovered".to_string(),
                window_id: None,
                generation: 0,
                relative_path: format!("{}/thread-recovered.jsonl", identity.identity_id),
                status: RolloutStatus::Completed,
                start_line: 1,
                end_line: 1,
                event_count: 1,
                byte_size: 1,
                sha256: "a".repeat(64),
            },
        )
        .await
        .expect("insert rollout with recovered segment");

    let activity_store = ActivityStore::new(
        storage.clone(),
        RolloutStore::new(root.path().to_path_buf()),
    );
    activity_store
        .migrate_rollout_layout()
        .await
        .expect("migrate recovered thread");

    assert!(storage
        .find_activity_rollout("activity-recovered")
        .await
        .expect("find recovered rollout")
        .is_some());
    assert!(storage
        .rollout_layout_migrated()
        .await
        .expect("read layout marker"));
}

use std::fs;

use crate::{
    domain::{
        activity::rollout::{RolloutStatus, RolloutSummary},
        stats::ActivityInsert,
    },
    service::activity::ActivityStore,
    store::rollout::RolloutStore,
};

#[tokio::test]
async fn migrates_flat_threads_and_updates_the_database_path() {
    let storage = crate::test_support::test_storage().await;
    let identity = storage
        .register_identity(
            "layout-migration-machine",
            "S-layout-migration",
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register identity");
    let root = tempfile::tempdir().expect("temp rollout root");
    let identity_dir = root.path().join(&identity.identity_id);
    fs::create_dir_all(&identity_dir).expect("create identity dir");
    let old_relative = format!("{}/thread-layout.jsonl", identity.identity_id);
    fs::write(
        root.path().join(&old_relative),
        "{\"v\":1,\"type\":\"meta\",\"thread_id\":\"thread-layout\",\"created_at\":\"2026-12-04T10:00:00+08:00\"}\n",
    )
    .expect("write flat thread");
    let second_relative = format!("{}/thread-layout-2.jsonl", identity.identity_id);
    fs::write(
        root.path().join(&second_relative),
        "{\"v\":1,\"type\":\"meta\",\"thread_id\":\"thread-layout-2\",\"created_at\":\"2026-12-05T10:00:00+08:00\"}\n",
    )
    .expect("write second flat thread");
    let activity_id = "activity-layout-migration";
    storage
        .insert_activity_with_rollout(
            &identity.identity_id,
            activity_id.to_string(),
            test_activity(),
            RolloutSummary {
                activity_id: activity_id.to_string(),
                thread_id: "thread-layout".to_string(),
                window_id: None,
                generation: 0,
                relative_path: old_relative,
                status: RolloutStatus::Writing,
                start_line: 1,
                end_line: 1,
                event_count: 0,
                byte_size: 0,
                sha256: "a".repeat(64),
            },
        )
        .await
        .expect("insert old rollout path");
    storage
        .insert_activity_with_rollout(
            &identity.identity_id,
            "activity-layout-migration-2".to_string(),
            test_activity(),
            RolloutSummary {
                activity_id: "activity-layout-migration-2".to_string(),
                thread_id: "thread-layout-2".to_string(),
                window_id: None,
                generation: 0,
                relative_path: second_relative,
                status: RolloutStatus::Writing,
                start_line: 1,
                end_line: 1,
                event_count: 0,
                byte_size: 0,
                sha256: "b".repeat(64),
            },
        )
        .await
        .expect("insert second old rollout path");

    let rollouts = RolloutStore::new(root.path().to_path_buf());
    let activity_store = ActivityStore::new(storage.clone(), rollouts.clone());
    assert_eq!(
        activity_store
            .migrate_rollout_layout()
            .await
            .expect("migrate layout"),
        2
    );
    assert!(root
        .path()
        .join(&identity.identity_id)
        .join("2026/12/04/thread-layout.jsonl")
        .is_file());
    assert!(root
        .path()
        .join(&identity.identity_id)
        .join("2026/12/05/thread-layout-2.jsonl")
        .is_file());
    let found = storage
        .find_activity_rollout(activity_id)
        .await
        .expect("find rollout")
        .expect("rollout exists");
    assert_eq!(
        found.rollout_path,
        format!("{}/2026/12/04/thread-layout.jsonl", identity.identity_id)
    );
    let second = storage
        .find_activity_rollout("activity-layout-migration-2")
        .await
        .expect("find second rollout")
        .expect("second rollout exists");
    assert_eq!(
        second.rollout_path,
        format!("{}/2026/12/05/thread-layout-2.jsonl", identity.identity_id)
    );
    assert!(rollouts
        .load_pending_layout_migration()
        .expect("load migration manifest")
        .is_none());
}

#[tokio::test]
async fn reconciles_database_paths_when_only_the_database_was_restored() {
    let storage = crate::test_support::test_storage().await;
    let identity = storage
        .register_identity(
            "layout-restore-machine",
            "S-layout-restore",
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register identity");
    let root = tempfile::tempdir().expect("temp rollout root");
    let identity_dir = root.path().join(&identity.identity_id);
    fs::create_dir_all(&identity_dir).expect("create identity dir");
    let old_relative = format!("{}/thread-db-restore.jsonl", identity.identity_id);
    storage
        .insert_activity_with_rollout(
            &identity.identity_id,
            "activity-db-restore".to_string(),
            test_activity(),
            RolloutSummary {
                activity_id: "activity-db-restore".to_string(),
                thread_id: "thread-db-restore".to_string(),
                window_id: None,
                generation: 0,
                relative_path: old_relative,
                status: RolloutStatus::Writing,
                start_line: 1,
                end_line: 1,
                event_count: 0,
                byte_size: 0,
                sha256: "c".repeat(64),
            },
        )
        .await
        .expect("insert old rollout path");
    let created_at = storage
        .earliest_rollout_dates()
        .await
        .expect("load earliest rollout date")
        .get(&format!("{}/thread-db-restore", identity.identity_id))
        .cloned()
        .expect("rollout date exists");
    let restored_relative = crate::store::rollout::thread_path_at(
        &identity.identity_id,
        "thread-db-restore",
        &created_at,
    );
    let restored_path = root.path().join(&restored_relative);
    fs::create_dir_all(restored_path.parent().expect("restored parent"))
        .expect("create restored directory");
    fs::write(
        &restored_path,
        "{\"v\":1,\"type\":\"meta\",\"thread_id\":\"thread-db-restore\",\"created_at\":\"2026-12-04T10:00:00+08:00\"}\n",
    )
    .expect("write restored thread");

    let rollouts = RolloutStore::new(root.path().to_path_buf());
    let activity_store = ActivityStore::new(storage.clone(), rollouts);
    assert_eq!(
        activity_store
            .migrate_rollout_layout()
            .await
            .expect("reconcile restored database"),
        1
    );
    let found = storage
        .find_activity_rollout("activity-db-restore")
        .await
        .expect("find reconciled rollout")
        .expect("rollout exists");
    assert_eq!(found.rollout_path, restored_relative);
    assert_eq!(
        activity_store
            .migrate_rollout_layout()
            .await
            .expect("repeat migration"),
        0
    );
}

#[tokio::test]
async fn marks_an_empty_database_as_migrated() {
    let storage = crate::test_support::test_storage().await;
    let root = tempfile::tempdir().expect("temp rollout root");
    let activity_store = ActivityStore::new(
        storage.clone(),
        RolloutStore::new(root.path().to_path_buf()),
    );

    assert_eq!(
        activity_store
            .migrate_rollout_layout()
            .await
            .expect("migrate empty database"),
        0
    );
    assert!(storage
        .rollout_layout_migrated()
        .await
        .expect("read layout marker"));
}

#[tokio::test]
async fn reconciles_rollouts_without_a_thread_id_after_restoring_the_database() {
    let storage = crate::test_support::test_storage().await;
    let identity = storage
        .register_identity(
            "layout-untracked-machine",
            "S-layout-untracked",
            &crate::domain::identity::credential::generate_credential(),
        )
        .await
        .expect("register identity");
    let root = tempfile::tempdir().expect("temp rollout root");
    fs::create_dir_all(root.path().join(&identity.identity_id)).expect("create identity dir");
    let old_relative = format!("{}/thread-untracked.jsonl", identity.identity_id);
    storage
        .insert_activity_with_rollout(
            &identity.identity_id,
            "activity-untracked".to_string(),
            test_activity(),
            RolloutSummary {
                activity_id: "activity-untracked".to_string(),
                thread_id: String::new(),
                window_id: None,
                generation: 0,
                relative_path: old_relative,
                status: RolloutStatus::Writing,
                start_line: 1,
                end_line: 1,
                event_count: 0,
                byte_size: 0,
                sha256: "d".repeat(64),
            },
        )
        .await
        .expect("insert rollout without a thread id");
    // 文件实际所在的日期与数据库活动时间可以不同，对账必须以目录扫描为准。
    let restored_relative = format!("{}/2026/12/03/thread-untracked.jsonl", identity.identity_id);
    let restored_path = root.path().join(&restored_relative);
    fs::create_dir_all(restored_path.parent().expect("restored parent"))
        .expect("create restored directory");
    fs::write(
        &restored_path,
        "{\"v\":1,\"type\":\"meta\",\"thread_id\":\"thread-untracked\",\"created_at\":\"2026-12-04T10:00:00+08:00\"}\n",
    )
    .expect("write restored thread");

    let activity_store = ActivityStore::new(
        storage.clone(),
        RolloutStore::new(root.path().to_path_buf()),
    );
    assert_eq!(
        activity_store
            .migrate_rollout_layout()
            .await
            .expect("reconcile untracked rollout"),
        1
    );
    let found = storage
        .find_activity_rollout("activity-untracked")
        .await
        .expect("find reconciled rollout")
        .expect("rollout exists");
    assert_eq!(found.rollout_path, restored_relative);
    assert!(storage
        .rollout_layout_migrated()
        .await
        .expect("read layout marker"));
}

#[tokio::test]
async fn retries_the_layout_marker_when_an_untracked_rollout_file_is_missing() {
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
    assert!(!storage
        .rollout_layout_migrated()
        .await
        .expect("read layout marker"));
}

fn test_activity() -> ActivityInsert {
    ActivityInsert {
        protocol_in: "responses".to_string(),
        protocol_out: "responses".to_string(),
        protocol_upstream: "responses".to_string(),
        endpoint_name: "Codex".to_string(),
        provider_id: "provider-1".to_string(),
        provider_name: "DeepSeek".to_string(),
        provider_type: "deepseek".to_string(),
        model_requested: "deepseek-flash".to_string(),
        model_upstream: "deepseek-chat".to_string(),
        status: "success".to_string(),
        http_status: 200,
        error_code: None,
        error_message: None,
        is_streaming: false,
        input_tokens: None,
        output_tokens: None,
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        latency_ms: 1,
        upstream_latency_ms: None,
        first_token_ms: None,
        tool_call_count: None,
        upstream_request_id: None,
    }
}

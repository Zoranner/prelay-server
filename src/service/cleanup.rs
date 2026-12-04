pub const INACTIVE_IDENTITY_RETENTION_DAYS: i64 = 90;

use chrono::{Duration, Utc};

use crate::{
    service::{activity::ActivityStore, recording::RecordingRuntime},
    store::storage::StorageError,
};

/// 删除不活跃身份；仍有已提交但未物化记录的身份必须跳过。
///
/// 物化会按身份写活动行和 response state，身份先被删除会让这些记录永久卡在
/// 队头，最终把录制健康状态拖进 Blocked。
pub async fn delete_expired_identities(
    activity_store: &ActivityStore,
    recording: Option<&RecordingRuntime>,
) -> Result<u64, StorageError> {
    let now = Utc::now();
    let retention = Duration::days(INACTIVE_IDENTITY_RETENTION_DAYS);
    let Some(recording) = recording else {
        return activity_store
            .delete_inactive_identities(now, retention)
            .await;
    };
    let inactive = activity_store.inactive_identity_ids(now, retention).await?;
    let pending = recording.pending_identities(&inactive);
    if !pending.is_empty() {
        tracing::info!(
            skipped = pending.len(),
            "skipping identity cleanup while the recording journal still holds their records"
        );
    }
    activity_store
        .delete_inactive_identities_excluding(now, retention, &pending)
        .await
}

use std::sync::atomic::Ordering;

use crate::store::{
    recording_journal::{JournalRecord, RecordEnvelope},
    storage::ResponseState,
};

use super::{pending::pending_response_state, RecordingRuntime, RecordingRuntimeError};

impl RecordingRuntime {
    pub(crate) async fn commit_envelope(
        &self,
        envelope: RecordEnvelope,
    ) -> Result<(), RecordingRuntimeError> {
        self.preflight()?;
        let identity_id = envelope.identity_id.clone();
        let pending_state = pending_response_state(&envelope);
        if let Some(state) = pending_state.as_ref() {
            if self.inner.pending_response_states.len()
                >= self.inner.response_state_cache_max_entries
                && self
                    .inner
                    .pending_response_states
                    .get(&state.identity_id, &state.response_id)
                    .is_none()
            {
                self.inner
                    .health
                    .set_degraded("recording response state cache is full");
                return Err(RecordingRuntimeError::Capacity(
                    "recording response state cache is full".to_string(),
                ));
            }
        }
        let record = JournalRecord::from_envelope(envelope, self.inner.chunk_bytes)?;
        // 记录一旦进入组提交就可能已经 durable，先登记身份欠账；
        // 只有物化成功才会归还，清理任务据此跳过仍有待物化记录的身份。
        self.inner.pending_identities.register(&identity_id);
        let commit = self.inner.commit.clone();
        let timeout = self.inner.commit_timeout;
        let receipt = tokio::task::spawn_blocking(move || {
            commit.submit_blocking(vec![record])?.wait_timeout(timeout)
        })
        .await;
        let receipt = match receipt {
            Ok(Ok(receipt)) => receipt,
            Ok(Err(error)) => {
                tracing::error!(error = %error, "recording journal commit failed");
                self.inner.commit.mark_unhealthy(&error.to_string());
                self.inner
                    .health
                    .set_blocked("recording journal commit failed");
                return Err(RecordingRuntimeError::from(error));
            }
            Err(error) => {
                self.inner.health.set_blocked("recording worker failed");
                return Err(RecordingRuntimeError::Worker(error.to_string()));
            }
        };
        self.inner
            .health
            .durable_sequence
            .store(receipt.durable_sequence, Ordering::Release);
        self.inner.health.record_commit(receipt.last_sequence);
        // Commit 已经 durable，这里不能再返回失败：登记容量不足时淘汰最旧的待物化状态，
        // 保证刚完成响应的续接立即可用，旧状态在物化后仍可从数据库读取。
        if let Some(state) = pending_state.as_ref() {
            if let Some((evicted_identity, evicted_response)) = self
                .inner
                .pending_response_states
                .insert_bounded(state.clone(), self.inner.response_state_cache_max_entries)
            {
                tracing::warn!(
                    evicted_identity = %evicted_identity,
                    evicted_response = %evicted_response,
                    "evicted a pending response state after a durable commit"
                );
            }
        }
        Ok(())
    }

    /// 返回候选身份中仍有已提交但未物化记录的身份。
    pub(crate) fn pending_identities(&self, identity_ids: &[String]) -> Vec<String> {
        self.inner.pending_identities.pending(identity_ids)
    }

    pub(crate) fn pending_response_state(
        &self,
        identity_id: &str,
        response_id: &str,
    ) -> Option<ResponseState> {
        self.inner
            .pending_response_states
            .get(identity_id, response_id)
    }
}

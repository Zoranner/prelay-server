use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// 已提交但还没有物化完成的身份计数。
///
/// 身份清理按 `last_active_at` 选候选，但待物化的 WAL 可能仍然引用该身份；
/// 先删身份会让后续物化写活动行时触发外键错误，进而卡住整个记录管线。
/// 这里按“提交 +1、物化成功 -1”维护计数，清理只跳过仍有欠账的身份。
#[derive(Clone, Default)]
pub(crate) struct PendingIdentities {
    inner: Arc<Mutex<HashMap<String, usize>>>,
}

impl PendingIdentities {
    pub(crate) fn register(&self, identity_id: &str) {
        let mut counts = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counts.entry(identity_id.to_string()).or_default() += 1;
    }

    /// 物化成功后归还一次欠账；启动回放没有登记过的身份直接忽略。
    pub(crate) fn resolve(&self, identity_id: &str) {
        let mut counts = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(count) = counts.get_mut(identity_id) else {
            return;
        };
        if *count > 1 {
            *count -= 1;
        } else {
            counts.remove(identity_id);
        }
    }

    #[cfg(test)]
    pub(crate) fn has(&self, identity_id: &str) -> bool {
        self.inner
            .lock()
            .map(|counts| counts.contains_key(identity_id))
            .unwrap_or(false)
    }

    pub(crate) fn pending(&self, identity_ids: &[String]) -> Vec<String> {
        let counts = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        identity_ids
            .iter()
            .filter(|identity_id| counts.contains_key(identity_id.as_str()))
            .cloned()
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

#[cfg(test)]
mod tests {
    use super::PendingIdentities;

    #[test]
    fn keeps_an_identity_pending_until_every_committed_record_is_materialized() {
        let pending = PendingIdentities::default();
        pending.register("identity-1");
        pending.register("identity-1");

        pending.resolve("identity-1");
        assert!(pending.has("identity-1"));

        pending.resolve("identity-1");
        assert!(!pending.has("identity-1"));
        assert_eq!(pending.len(), 0);
    }

    #[test]
    fn ignores_identities_that_were_never_registered() {
        let pending = PendingIdentities::default();
        pending.resolve("identity-replayed-at-startup");
        assert!(!pending.has("identity-replayed-at-startup"));
    }

    #[test]
    fn filters_cleanup_candidates_by_pending_identities() {
        let pending = PendingIdentities::default();
        pending.register("identity-1");
        let candidates = vec!["identity-1".to_string(), "identity-2".to_string()];

        assert_eq!(pending.pending(&candidates), vec!["identity-1".to_string()]);
    }
}

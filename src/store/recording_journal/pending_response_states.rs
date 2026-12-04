use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

use crate::store::storage::ResponseState;

#[derive(Clone, Default)]
pub(crate) struct PendingResponseStates {
    inner: Arc<RwLock<HashMap<(String, String), ResponseState>>>,
}

impl PendingResponseStates {
    /// 登记一条待物化状态；达到上限时淘汰创建时间最早的一条。
    ///
    /// 这里必须保证“刚提交成功的响应”总能被登记：调用方已经拿到 durable 回执，
    /// 不能再因为缓存容量返回失败，否则会出现“WAL 已提交、客户端却收到本地错误”。
    /// 被淘汰的旧状态仍会在物化后从数据库读到，只是在物化前续接会返回不存在。
    /// 返回被淘汰的键，供调用方记录告警。
    pub(crate) fn insert_bounded(
        &self,
        state: ResponseState,
        max_entries: usize,
    ) -> Option<(String, String)> {
        let Ok(mut states) = self.inner.write() else {
            return None;
        };
        let key = (state.identity_id.clone(), state.response_id.clone());
        let mut evicted = None;
        if !states.contains_key(&key) && states.len() >= max_entries {
            let oldest = states
                .iter()
                .min_by(|left, right| left.1.created_at.cmp(&right.1.created_at))
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                states.remove(&oldest);
                evicted = Some(oldest);
            }
        }
        states.insert(key, state);
        evicted
    }

    pub(crate) fn get(&self, identity_id: &str, response_id: &str) -> Option<ResponseState> {
        self.inner.read().ok().and_then(|states| {
            states
                .get(&(identity_id.to_string(), response_id.to_string()))
                .cloned()
        })
    }

    pub(crate) fn remove(&self, identity_id: &str, response_id: &str) {
        if let Ok(mut states) = self.inner.write() {
            states.remove(&(identity_id.to_string(), response_id.to_string()));
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.inner
            .read()
            .map(|states| states.len())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::PendingResponseStates;
    use crate::store::storage::ResponseState;

    #[test]
    fn keeps_pending_state_until_materialization_removes_it() {
        let pending = PendingResponseStates::default();
        let state = ResponseState {
            identity_id: "identity-1".to_string(),
            response_id: "resp_1".to_string(),
            previous_response_id: None,
            conversation_id: Some("conversation-1".to_string()),
            provider_id: "provider-1".to_string(),
            model: "model-1".to_string(),
            upstream_response_id: None,
            request_items: json!([]),
            response_items: json!([]),
            created_at: "2026-11-17T12:00:00Z".to_string(),
            expires_at: "2026-12-17T12:00:00Z".to_string(),
        };

        assert!(pending.insert_bounded(state.clone(), 16).is_none());
        assert_eq!(pending.len(), 1);
        assert_eq!(pending.get("identity-1", "resp_1").as_ref(), Some(&state));

        pending.remove("identity-1", "resp_1");
        assert_eq!(pending.len(), 0);
        assert!(pending.get("identity-1", "resp_1").is_none());
    }
}

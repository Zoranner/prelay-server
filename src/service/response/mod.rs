use crate::{domain::activity::rollout::SessionContext, store::storage::ProtocolAccess};

pub(crate) mod admission;
pub(crate) mod limits;
pub(crate) mod local;
pub(crate) mod remote;
pub(crate) mod sources;
pub(crate) mod status;

#[derive(Clone, Debug)]
pub(crate) struct ResponseAccess {
    pub(crate) identity_id: String,
    pub(crate) endpoint_id: String,
    pub(crate) endpoint_name: String,
    pub(crate) session_id: Option<String>,
    pub(crate) thread_id: Option<String>,
    pub(crate) window_id: Option<String>,
    pub(crate) window_generation: Option<u64>,
}

impl ResponseAccess {
    pub(crate) fn endpoint_access(&self) -> ProtocolAccess {
        ProtocolAccess {
            identity_id: self.identity_id.clone(),
            endpoint_id: self.endpoint_id.clone(),
            endpoint_name: self.endpoint_name.clone(),
        }
    }

    pub(crate) fn optional_session_key(&self) -> Option<String> {
        self.thread_id.clone().or_else(|| self.session_id.clone())
    }

    pub(crate) fn session_key(&self, fallback: &str) -> String {
        self.thread_id
            .clone()
            .or_else(|| self.session_id.clone())
            .unwrap_or_else(|| fallback.to_string())
    }

    pub(crate) fn session_context(&self, fallback_thread_id: &str) -> SessionContext {
        let fallback_thread_id = if is_safe_session_segment(fallback_thread_id) {
            fallback_thread_id.to_string()
        } else {
            format!("conv_{}", uuid::Uuid::new_v4().simple())
        };
        let thread_id = self
            .thread_id
            .as_deref()
            .or(self.session_id.as_deref())
            .filter(|value| is_safe_session_segment(value))
            .map(str::to_string)
            .unwrap_or(fallback_thread_id);
        SessionContext::with_window(
            thread_id,
            self.window_id.clone(),
            self.window_generation.unwrap_or(0),
        )
    }
}

fn is_safe_session_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

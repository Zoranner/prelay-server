use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

mod activity;
mod cache;
mod index;
mod layout;
mod migration;
mod read;
mod scan;
mod support;
mod writer;

use self::cache::ThreadIndex;
use crate::domain::activity::rollout::{
    ContentEvent, ContentEventBody, ConversationEvent, ConversationFormat, ConversationMeta,
    RolloutError, DEFAULT_ACTIVITY_ROLLOUT_DIR,
};
use crate::domain::activity::rollout::{
    RolloutStatus, RolloutSummary, SessionContext, TurnContext,
};
use crate::domain::activity::ContentDraft;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TimedContentDraft {
    pub(crate) observed_at: String,
    pub(crate) draft: ContentDraft,
}

/// 一个活动在线程文件中的连续包络。
///
/// 交错轮次允许后续 turn 的事件落在前一个活动的包络内，因此不同活动的区间
/// 可以重叠。`event_count`、`byte_size` 和 `sha256` 按包络统计，不表示只包含
/// 该 turn 的正文；正文归属以 `turn` 和 `turn_end` 的 `turn_id` 为准。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ActivityTurn {
    pub(crate) relative_path: String,
    pub(crate) thread_id: String,
    pub(crate) window_id: Option<String>,
    pub(crate) generation: u64,
    pub(crate) status: RolloutStatus,
    pub(crate) start_line: u64,
    pub(crate) end_line: u64,
    pub(crate) event_count: u64,
    pub(crate) byte_size: u64,
    pub(crate) sha256: String,
    pub(crate) complete: bool,
}

impl ActivityTurn {
    pub(crate) fn summary(&self, activity_id: impl Into<String>) -> RolloutSummary {
        RolloutSummary {
            activity_id: activity_id.into(),
            thread_id: self.thread_id.clone(),
            window_id: self.window_id.clone(),
            generation: self.generation,
            relative_path: self.relative_path.clone(),
            status: self.status,
            start_line: self.start_line,
            end_line: self.end_line,
            event_count: self.event_count,
            byte_size: self.byte_size,
            sha256: self.sha256.clone(),
        }
    }
}

impl TimedContentDraft {
    pub(crate) fn new(observed_at: impl Into<String>, draft: ContentDraft) -> Self {
        Self {
            observed_at: observed_at.into(),
            draft,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CompletedTurnMaterialization {
    pub(crate) session: SessionContext,
    pub(crate) turn: TurnContext,
    pub(crate) created_at: String,
    pub(crate) request_events: Vec<TimedContentDraft>,
    pub(crate) response_events: Vec<TimedContentDraft>,
    pub(crate) status: RolloutStatus,
    pub(crate) http_status: Option<u16>,
    pub(crate) error_code: Option<String>,
    pub(crate) error_message: Option<String>,
    pub(crate) finished_at: String,
}

#[derive(Debug, Clone)]
pub(crate) struct StartedTurnMaterialization {
    pub(crate) session: SessionContext,
    pub(crate) turn: TurnContext,
    pub(crate) created_at: String,
    pub(crate) request_events: Vec<TimedContentDraft>,
}

#[derive(Debug, Clone)]
pub(crate) struct FinishedTurnMaterialization {
    pub(crate) session: SessionContext,
    pub(crate) activity_id: String,
    pub(crate) response_events: Vec<TimedContentDraft>,
    pub(crate) status: RolloutStatus,
    pub(crate) http_status: Option<u16>,
    pub(crate) error_code: Option<String>,
    pub(crate) error_message: Option<String>,
    pub(crate) finished_at: String,
}

#[derive(Debug, Clone)]
pub struct RolloutStore {
    root: PathBuf,
    locks: Arc<Mutex<HashMap<PathBuf, std::sync::Weak<AsyncMutex<()>>>>>,
    cache: Arc<Mutex<ThreadIndex>>,
    thread_paths: Arc<Mutex<HashMap<String, String>>>,
    scanned_identities: Arc<Mutex<HashSet<String>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RolloutFile {
    /// 文件头格式。混合文件表示没有 v1 头，但尾部可能已有 v1 事件。
    pub format: ConversationFormat,
    pub meta: Option<ConversationMeta>,
    pub events: Vec<ConversationEvent>,
    pub line_count: u64,
    pub event_count: u64,
    pub byte_size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RolloutSlice {
    pub events: Vec<ConversationEvent>,
    /// 解析出的事件数，不包含文件头或被忽略的 legacy 控制行。
    pub event_count: u64,
    pub byte_size: u64,
    pub sha256: String,
}

impl RolloutFile {
    pub fn content_events(&self) -> Vec<ContentEvent> {
        self.events
            .iter()
            .filter_map(ConversationEvent::content_event)
            .collect()
    }

    pub fn memory_events(&self) -> Vec<ContentEvent> {
        self.content_events()
            .into_iter()
            .filter(|event| {
                !matches!(
                    &event.body,
                    ContentEventBody::Error(_) | ContentEventBody::Usage(_)
                )
            })
            .collect()
    }

    pub fn resolve_refs(&self, refs: &[u64]) -> Vec<&ConversationEvent> {
        refs.iter()
            .filter_map(|seq| self.events.iter().find(|event| event.seq == *seq))
            .collect()
    }

    pub fn context_refs_for_turn(&self, turn_id: &str) -> Option<Vec<u64>> {
        let mut matched = false;
        for event in &self.events {
            if event.event_type == "turn"
                && event
                    .payload
                    .get("turn_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(turn_id)
            {
                matched = true;
            } else if matched && event.event_type == "context" {
                return event
                    .payload
                    .get("refs")
                    .and_then(serde_json::Value::as_array)
                    .map(|refs| {
                        refs.iter()
                            .filter_map(serde_json::Value::as_u64)
                            .collect::<Vec<_>>()
                    });
            }
        }
        None
    }
}

impl RolloutStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            locks: Arc::new(Mutex::new(HashMap::new())),
            cache: Arc::new(Mutex::new(ThreadIndex::default())),
            thread_paths: Arc::new(Mutex::new(HashMap::new())),
            scanned_identities: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn from_environment() -> Result<Self, String> {
        let root = std::env::var("ACTIVITY_ROLLOUT_DIR")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_ACTIVITY_ROLLOUT_DIR.to_string());
        let root = PathBuf::from(root);
        if root.as_os_str().is_empty() {
            return Err("ACTIVITY_ROLLOUT_DIR must not be empty".to_string());
        }
        Ok(Self::new(root))
    }

    pub fn validate(&self) -> Result<(), RolloutError> {
        fs::create_dir_all(&self.root)?;
        let probe = self
            .root
            .join(format!(".prelay-write-check-{}", Uuid::new_v4()));
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&probe)?;
        drop(file);
        fs::remove_file(probe)?;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn absolute_path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    pub fn checked_absolute_path(&self, relative: &str) -> Result<PathBuf, RolloutError> {
        if relative.is_empty()
            || Path::new(relative).is_absolute()
            || relative.starts_with('/')
            || relative.starts_with('\\')
            || relative.contains('\\')
            || relative.contains(':')
            || relative
                .split('/')
                .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        {
            return Err(RolloutError::InvalidPath(relative.to_string()));
        }
        Ok(self.absolute_path(relative))
    }

    pub(crate) fn path_exists(&self, relative: &str) -> bool {
        self.checked_absolute_path(relative)
            .is_ok_and(|path| path.is_file())
    }

    pub(crate) fn identity_dir_exists(&self, identity_id: &str) -> bool {
        self.checked_absolute_path(identity_id)
            .is_ok_and(|path| path.is_dir())
    }

    pub(super) fn lock_for(&self, path: &Path) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(path).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(path.to_path_buf(), Arc::downgrade(&lock));
        lock
    }
}

pub use writer::RolloutWriter;

pub(crate) use activity::activity_turn_end;

#[cfg(test)]
pub(super) fn thread_path(identity_id: &str, thread_id: &str) -> String {
    layout::thread_day_path(identity_id, thread_id, &support::readable_time())
}

#[cfg(test)]
pub(crate) fn thread_path_at(identity_id: &str, thread_id: &str, created_at: &str) -> String {
    layout::thread_day_path(identity_id, thread_id, created_at)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod thread_tests;

#[cfg(test)]
mod thread_cache_tests;

#[cfg(test)]
mod conversation_tests;

#[cfg(test)]
mod benchmark_tests;

#[cfg(test)]
mod activity_tests;

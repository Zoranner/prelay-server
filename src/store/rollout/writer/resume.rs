use std::{
    collections::HashSet,
    fs::OpenOptions,
    io::{BufWriter, Write},
    path::PathBuf,
    sync::Arc,
};

use sha2::{Digest, Sha256};

use super::{
    super::{
        layout::thread_base_relative,
        support::{is_content_event, is_safe_path_segment},
    },
    RolloutWriter,
};
use crate::{
    domain::activity::rollout::{
        ConversationEvent, RolloutError, RolloutStatus, SessionContext, TurnEvent, WindowEvent,
    },
    store::rollout::RolloutStore,
};

impl RolloutStore {
    /// 只负责续写已有 turn；调用方必须通过 `finish_activity_turn` 获取完整包络摘要。
    ///
    /// 同时返回该 turn 已经落盘的响应内容事件：中断重放时调用方必须跳过这部分，
    /// 否则会把同一批事件重复追加进线程文件。`None` 表示旧格式线程没有请求/响应
    /// 分界，无法判断已写内容属于哪一侧，调用方只能在不需要补写事件时继续。
    pub(in crate::store::rollout) async fn resume_activity_turn(
        &self,
        identity_id: &str,
        session: &SessionContext,
        activity_id: &str,
    ) -> Result<(RolloutWriter, Option<Vec<ConversationEvent>>), RolloutError> {
        if !is_safe_path_segment(identity_id) {
            return Err(RolloutError::InvalidPath(format!(
                "identity id is not a safe path segment: {identity_id}"
            )));
        }
        if !is_safe_path_segment(&session.thread_id) {
            return Err(RolloutError::InvalidPath(format!(
                "thread id is not a safe path segment: {}",
                session.thread_id
            )));
        }
        let cache_key = PathBuf::from(format!("{identity_id}/{}", session.thread_id));
        let lock = self.lock_for(&cache_key);
        let guard = lock.lock_owned().await;
        let base = self
            .locate_thread_base(identity_id, &session.thread_id)?
            .ok_or_else(|| {
                RolloutError::InvalidPath(format!("thread {} does not exist", session.thread_id))
            })?;
        let (state, thread) = self.load_thread_source_at(&base)?;
        let events = &thread.events;
        let turn_index = events
            .iter()
            .position(|event| {
                event.event_type == "turn"
                    && event
                        .payload
                        .get("activity_id")
                        .and_then(serde_json::Value::as_str)
                        == Some(activity_id)
            })
            .ok_or_else(|| {
                RolloutError::InvalidPath(format!("activity turn {activity_id} does not exist"))
            })?;
        if super::super::activity::turn_completion(&thread, turn_index)?.is_some() {
            return Err(RolloutError::InvalidPath(format!(
                "activity turn {activity_id} is already complete"
            )));
        }
        let turn: TurnEvent = serde_json::from_value(events[turn_index].payload.clone())
            .map_err(|error| RolloutError::InvalidPath(format!("invalid turn event: {error}")))?;
        let mut window_id = session.window_id.clone();
        let mut generation = session.generation;
        for event in &events[..=turn_index] {
            if event.event_type != "window" {
                continue;
            }
            if let Ok(window) = serde_json::from_value::<WindowEvent>(event.payload.clone()) {
                window_id = window.window_id;
                generation = window.generation;
            }
        }
        let previous_turn = events[..turn_index]
            .iter()
            .rposition(|event| event.event_type == "turn");
        let start_line = if previous_turn.is_some() {
            thread.lines.get(turn_index).copied().ok_or_else(|| {
                RolloutError::InvalidPath("turn event has no file position".to_string())
            })?
        } else {
            1
        };
        let final_path = self.checked_absolute_path(&state.relative_path)?;
        let file = OpenOptions::new().append(true).open(&final_path)?;
        let thread_relative =
            thread_base_relative(&state.relative_path).unwrap_or_else(|| base.clone());
        let thread_path = self.checked_absolute_path(&thread_relative)?;
        let index_path = self.checked_absolute_path(&format!("{thread_relative}.index"))?;
        let written = written_response_events(events, turn_index);
        let writer = RolloutWriter {
            activity_id: activity_id.to_string(),
            thread_id: session.thread_id.clone(),
            window_id,
            generation,
            format: state.format,
            turn_id: turn.turn_id,
            relative_path: state.relative_path,
            final_path,
            thread_relative,
            thread_path,
            index_path,
            file: Some(BufWriter::new(file)),
            _lock: Some(guard),
            hasher: Sha256::new(),
            seq: state.seq,
            line_count: state.line_count,
            start_line,
            end_line: state.line_count,
            byte_size: 0,
            expected_len: state.stamp.len,
            event_count: 0,
            content: state.content,
            event_refs: state.event_refs,
            item_refs: state.item_refs,
            content_event_count: state.content_event_count,
            window_state: state.window,
            cache_key,
            cache: Arc::clone(&self.cache),
            status: RolloutStatus::Writing,
            finished: false,
        };
        Ok((writer, written))
    }
}

/// 返回 turn 头部之后已经落盘的响应内容事件。
///
/// `begin_at` 写完 turn 头与请求事件后必定写入一条 `context` 事件，所以 turn 之后的
/// 第一条 `context` 就是请求区的结束位置；它之后到下一个 turn 之前的内容事件才属于
/// 响应。找不到这条分界时返回 `None`：调用方只能在无需补写事件时继续，否则必须
/// 拒绝猜测，避免把请求事件当成已写响应事件而跳过补写。
fn written_response_events(
    events: &[ConversationEvent],
    turn_index: usize,
) -> Option<Vec<ConversationEvent>> {
    let mut boundary = false;
    let mut written = Vec::new();
    for event in events.iter().skip(turn_index + 1) {
        if event.event_type == "turn" {
            break;
        }
        if !boundary {
            boundary = event.event_type == "context";
            continue;
        }
        if is_content_event(&event.event_type) {
            written.push(event.clone());
        }
    }
    boundary.then_some(written)
}

impl RolloutWriter {
    pub(crate) fn sync_progress(&mut self) -> Result<(), RolloutError> {
        let Some(file) = self.file.as_mut() else {
            return Ok(());
        };
        file.flush()?;
        file.get_ref().sync_all()?;
        Ok(())
    }
}

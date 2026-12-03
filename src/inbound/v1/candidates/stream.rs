use std::{io, time::Duration};

use axum::body::Bytes;
use futures::{stream, Stream, StreamExt};

use crate::{
    codec::bridge::stream::SharedStreamStats,
    service::recording::{
        record_provider_observation_best_effort, RecordedStream, RecordedStreamFailure,
    },
    store::storage::ProtocolAccess,
    AppState,
};

/// 流式响应的生命周期收口。
///
/// 候选循环在收到成功响应头后就会返回；此时客户端可能还要消费很久。只有流正常
/// 结束且收到完成事件，才把 Provider 记为成功并建立会话粘性；上游断流或没有完成
/// 事件时撤销本次粘性并短暂休息该 Provider。录制层错误撤销粘性，但不把 Provider
/// 记为不健康。
pub(crate) struct StreamSettlement {
    state: AppState,
    access: ProtocolAccess,
    model: String,
    session_key: Option<String>,
    provider_id: String,
    stats: Option<SharedStreamStats>,
}

impl StreamSettlement {
    pub(crate) fn new(
        state: AppState,
        access: ProtocolAccess,
        model: String,
        session_key: Option<String>,
        provider_id: String,
        stats: Option<SharedStreamStats>,
    ) -> Self {
        Self {
            state,
            access,
            model,
            session_key,
            provider_id,
            stats,
        }
    }

    pub(crate) fn wrap(
        self,
        stream: RecordedStream,
    ) -> impl Stream<Item = Result<Bytes, io::Error>> {
        stream::unfold(
            SettlementState {
                stream,
                settlement: Some(self),
                failed: false,
                saw_chunk: false,
                finished: false,
            },
            |mut state| async move {
                if state.finished {
                    return None;
                }
                match state.stream.next().await {
                    Some(Ok(chunk)) => {
                        state.saw_chunk = true;
                        Some((Ok(chunk), state))
                    }
                    Some(Err(error)) => {
                        state.failed = true;
                        state.finished = true;
                        if let Some(settlement) = state.settlement.take() {
                            if state.stream.failure() == Some(RecordedStreamFailure::Local) {
                                settlement.fail_local();
                            } else {
                                settlement.fail();
                            }
                        }
                        Some((Err(error), state))
                    }
                    None => {
                        state.finished = true;
                        if let Some(settlement) = state.settlement.take() {
                            let failure = state.stream.failure();
                            match stream_end(
                                state.failed,
                                settlement.completed(),
                                state.saw_chunk,
                                settlement.has_stats(),
                                failure,
                            ) {
                                StreamEnd::Success => settlement.succeed(),
                                StreamEnd::LocalFailure => settlement.fail_local(),
                                StreamEnd::UpstreamFailure => settlement.fail(),
                            }
                        }
                        None
                    }
                }
            },
        )
    }
}

struct SettlementState<S> {
    stream: S,
    settlement: Option<StreamSettlement>,
    failed: bool,
    saw_chunk: bool,
    finished: bool,
}

impl StreamSettlement {
    fn completed(&self) -> bool {
        stream_completed(self.stats.as_ref())
    }

    fn has_stats(&self) -> bool {
        self.stats.is_some()
    }

    fn succeed(self) {
        if let Some(session_key) = self.session_key.as_deref() {
            self.state.session_routes.remember(
                &self.access.endpoint_id,
                &self.model,
                session_key,
                &self.provider_id,
            );
        }
        let state = self.state.clone();
        let access = self.access.clone();
        let model = self.model;
        let provider_id = self.provider_id;
        tokio::spawn(async move {
            record_provider_observation_best_effort(&state, &access, &model, &provider_id).await;
        });
    }

    fn fail(self) {
        // 流式失败发生在候选循环之后，不能回退已经返回的响应，但必须撤销
        // “成功”的健康与会话状态。
        tracing::warn!(
            provider_id = %self.provider_id,
            model = %self.model,
            endpoint_id = %self.access.endpoint_id,
            "streaming response failed before completion; resting provider"
        );
        self.state
            .failover
            .rest(&self.provider_id, Duration::from_secs(60));
        if let Some(session_key) = self.session_key.as_deref() {
            self.state.session_routes.forget(
                &self.access.endpoint_id,
                &self.model,
                session_key,
                &self.provider_id,
            );
        }
    }

    fn fail_local(self) {
        tracing::warn!(
            provider_id = %self.provider_id,
            model = %self.model,
            endpoint_id = %self.access.endpoint_id,
            "stream recording failed; provider health unchanged"
        );
        if let Some(session_key) = self.session_key.as_deref() {
            self.state.session_routes.forget(
                &self.access.endpoint_id,
                &self.model,
                session_key,
                &self.provider_id,
            );
        }
    }
}

fn stream_completed(stats: Option<&SharedStreamStats>) -> bool {
    stats
        .map(|stats| {
            stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .completed
        })
        .unwrap_or(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamEnd {
    Success,
    LocalFailure,
    UpstreamFailure,
}

fn stream_end(
    failed: bool,
    completed: bool,
    saw_chunk: bool,
    has_stats: bool,
    failure: Option<RecordedStreamFailure>,
) -> StreamEnd {
    if failure == Some(RecordedStreamFailure::Local) {
        return StreamEnd::LocalFailure;
    }
    if failure == Some(RecordedStreamFailure::Upstream)
        || failed
        || !completed
        || (!has_stats && !saw_chunk)
    {
        return StreamEnd::UpstreamFailure;
    }
    StreamEnd::Success
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::codec::bridge::stream::{SharedStreamStats, StreamStatsSnapshot};

    fn stats(completed: bool) -> SharedStreamStats {
        Arc::new(Mutex::new(StreamStatsSnapshot {
            completed,
            ..Default::default()
        }))
    }

    #[test]
    fn only_a_completed_stream_counts_as_success() {
        assert!(super::stream_completed(Some(&stats(true))));
        assert!(!super::stream_completed(Some(&stats(false))));
        assert!(super::stream_completed(None));
    }

    #[test]
    fn stream_end_requires_a_completion_signal_or_at_least_one_chunk() {
        assert_eq!(
            super::stream_end(false, true, true, true, None),
            super::StreamEnd::Success
        );
        assert_eq!(
            super::stream_end(false, false, true, true, None),
            super::StreamEnd::UpstreamFailure
        );
        assert_eq!(
            super::stream_end(true, true, true, true, None),
            super::StreamEnd::UpstreamFailure
        );
        assert_eq!(
            super::stream_end(false, true, false, false, None),
            super::StreamEnd::UpstreamFailure
        );
        assert_eq!(
            super::stream_end(false, true, true, false, None),
            super::StreamEnd::Success
        );
        assert_eq!(
            super::stream_end(
                false,
                true,
                true,
                true,
                Some(crate::service::recording::RecordedStreamFailure::Local)
            ),
            super::StreamEnd::LocalFailure
        );
        assert_eq!(
            super::stream_end(
                false,
                true,
                true,
                true,
                Some(crate::service::recording::RecordedStreamFailure::Upstream)
            ),
            super::StreamEnd::UpstreamFailure
        );
    }
}

use std::{io, time::Duration};

use axum::body::Bytes;
use futures::{stream, Stream, StreamExt};

use crate::{
    codec::bridge::stream::SharedStreamStats,
    domain::activity::StreamCompletionSignal,
    service::recording::{
        record_provider_observation_best_effort, RecordedStream, RecordedStreamFailure,
    },
    store::storage::ProtocolAccess,
    AppState,
};

/// 流完成的唯一事实来源。Chat/Responses 由统计解码器给出，图片流没有统计
/// 解码器，完成状态只能来自录制层观察到的终止事件。
pub(crate) enum StreamCompletion {
    Stats(SharedStreamStats),
    Signal(StreamCompletionSignal),
}

impl StreamCompletion {
    fn completed(&self) -> bool {
        match self {
            Self::Stats(stats) => {
                stats
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .completed
            }
            Self::Signal(signal) => signal.observed(),
        }
    }

    fn has_stats(&self) -> bool {
        matches!(self, Self::Stats(_))
    }
}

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
    completion: StreamCompletion,
}

impl StreamSettlement {
    pub(crate) fn new(
        state: AppState,
        access: ProtocolAccess,
        model: String,
        session_key: Option<String>,
        provider_id: String,
        completion: StreamCompletion,
    ) -> Self {
        Self {
            state,
            access,
            model,
            session_key,
            provider_id,
            completion,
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
        self.completion.completed()
    }

    fn has_stats(&self) -> bool {
        self.completion.has_stats()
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

    use crate::{
        codec::bridge::stream::{SharedStreamStats, StreamStatsSnapshot},
        domain::activity::StreamCompletionSignal,
    };

    use super::StreamCompletion;

    fn stats(completed: bool) -> SharedStreamStats {
        Arc::new(Mutex::new(StreamStatsSnapshot {
            completed,
            ..Default::default()
        }))
    }

    #[test]
    fn only_an_observed_completion_counts_as_success() {
        assert!(StreamCompletion::Stats(stats(true)).completed());
        assert!(!StreamCompletion::Stats(stats(false)).completed());

        let signal = StreamCompletionSignal::default();
        assert!(!StreamCompletion::Signal(signal.clone()).completed());
        signal.mark_completed();
        assert!(StreamCompletion::Signal(signal).completed());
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
            super::stream_end(false, false, true, false, None),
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

use std::{
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures::{Stream, StreamExt};
use tokio::sync::mpsc;

use crate::{
    domain::stats::ActivityInsert, service::activity::ActivityStore, store::storage::StorageError,
};

use super::StreamRecordState;
use crate::service::recording::options::StreamRecordOptions;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordedStreamFailure {
    Upstream,
    Local,
}

#[derive(Clone, Default)]
pub(crate) struct RecordedStreamFailureState {
    value: Arc<AtomicU8>,
}

impl RecordedStreamFailureState {
    pub(crate) fn mark_upstream(&self) {
        let _ = self
            .value
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
    }

    pub(crate) fn mark_local(&self) {
        let _ = self
            .value
            .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire);
    }

    pub(crate) fn get(&self) -> Option<RecordedStreamFailure> {
        match self.value.load(Ordering::Acquire) {
            1 => Some(RecordedStreamFailure::Upstream),
            2 => Some(RecordedStreamFailure::Local),
            _ => None,
        }
    }
}

pub struct RecordedStream {
    inner: Pin<Box<dyn Stream<Item = Result<Bytes, io::Error>> + Send>>,
    failure: RecordedStreamFailureState,
}

impl RecordedStream {
    pub(crate) fn new(
        inner: Pin<Box<dyn Stream<Item = Result<Bytes, io::Error>> + Send>>,
        failure: RecordedStreamFailureState,
    ) -> Self {
        Self { inner, failure }
    }

    pub(crate) fn local_error(error: io::Error) -> Self {
        let failure = RecordedStreamFailureState::default();
        failure.mark_local();
        Self::new(
            Box::pin(futures::stream::once(async move { Err(error) })),
            failure,
        )
    }

    pub(crate) fn failure(&self) -> Option<RecordedStreamFailure> {
        self.failure.get()
    }
}

impl Stream for RecordedStream {
    type Item = Result<Bytes, io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

const DOWNSTREAM_DRAIN_TIMEOUT: Duration = Duration::from_secs(30);
const RECORDED_STREAM_CHANNEL_CAPACITY: usize = 16;

pub(crate) async fn prepare_stream_with_log_id<S>(
    activity_store: ActivityStore,
    identity_id: String,
    stream: S,
    log: ActivityInsert,
    started_at: Instant,
    options: StreamRecordOptions,
) -> Result<RecordedStream, StorageError>
where
    S: Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
{
    let mut upstream = Box::pin(stream);
    let first = upstream.next().await;
    let failure = RecordedStreamFailureState::default();
    let mut state = StreamRecordState {
        activity_store,
        identity_id,
        stream: upstream,
        log: Some(log),
        log_id: options.log_id,
        started_at,
        stats: options.stats,
        content_capture: options.content_capture,
        rollout: options.rollout,
        session: options.session,
        mode: options.mode,
        upstream_request_id: None,
        inserted: false,
        failed: false,
        usage_recorded: false,
        rollout_finalized: false,
    };

    let Some(first) = first else {
        state.record_empty_stream().await?;
        return Ok(RecordedStream::new(
            Box::pin(futures::stream::empty()),
            failure,
        ));
    };
    state.start(&first).await?;
    state.observe_item(&first).await;

    let (sender, receiver) = mpsc::channel(RECORDED_STREAM_CHANNEL_CAPACITY);
    tokio::spawn(forward_recorded_stream(
        state,
        first,
        sender,
        failure.clone(),
    ));
    Ok(RecordedStream::new(
        Box::pin(futures::stream::unfold(
            receiver,
            |mut receiver| async move { receiver.recv().await.map(|item| (item, receiver)) },
        )),
        failure,
    ))
}

async fn forward_recorded_stream(
    mut state: StreamRecordState,
    first: Result<Bytes, std::io::Error>,
    sender: mpsc::Sender<Result<Bytes, std::io::Error>>,
    failure: RecordedStreamFailureState,
) {
    let first_failed = first.is_err();
    if first_failed {
        failure.mark_upstream();
    }
    let mut sender = Some(sender);
    let mut drain_deadline = None;
    if let Some(current_sender) = sender.as_ref() {
        if current_sender.send(first).await.is_err() {
            sender = None;
            drain_deadline = Some(tokio::time::Instant::now() + DOWNSTREAM_DRAIN_TIMEOUT);
        }
    }
    if first_failed {
        return;
    }

    loop {
        let next = match drain_deadline {
            Some(deadline) => match tokio::time::timeout_at(deadline, state.stream.next()).await {
                Ok(item) => item,
                Err(_) => {
                    state.record_downstream_disconnect().await;
                    return;
                }
            },
            None => state.stream.next().await,
        };
        let Some(item) = next else {
            if drain_deadline.is_some() {
                state.record_downstream_disconnect().await;
            } else {
                state.record_stream_end().await;
            }
            return;
        };
        let item_failed = item.is_err();
        if item_failed {
            failure.mark_upstream();
        }
        state.observe_item(&item).await;
        if let Some(current_sender) = sender.as_ref() {
            if current_sender.send(item).await.is_err() {
                sender = None;
                drain_deadline = Some(tokio::time::Instant::now() + DOWNSTREAM_DRAIN_TIMEOUT);
            }
        }
        if item_failed {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RecordedStream, RecordedStreamFailure, RecordedStreamFailureState};

    #[test]
    fn local_recording_errors_are_marked_as_local() {
        let stream = RecordedStream::local_error(std::io::Error::other("recording unavailable"));

        assert_eq!(stream.failure(), Some(RecordedStreamFailure::Local));
    }

    #[test]
    fn the_first_stream_failure_kind_wins() {
        let failure = RecordedStreamFailureState::default();
        failure.mark_upstream();
        failure.mark_local();

        assert_eq!(failure.get(), Some(RecordedStreamFailure::Upstream));
    }
}

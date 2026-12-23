use std::{
    collections::HashSet,
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    body::{to_bytes, Body, Bytes},
    response::Response,
};
use futures::{stream, Stream};
use tokio::time::{sleep_until, Instant, Sleep};

use crate::codec::bridge::stream::{chat_sse_events, responses_sse_events, InternalStreamEvent};

mod json;
use json::output_tokens_from_json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutputProtocol {
    ChatCompletions,
    Responses,
}

pub(crate) fn pace_sse_stream<S>(
    stream: S,
    output_tokens_per_second: Option<u32>,
    protocol: OutputProtocol,
) -> Pin<Box<dyn Stream<Item = Result<Bytes, io::Error>> + Send>>
where
    S: Stream<Item = Result<Bytes, io::Error>> + Send + 'static,
{
    let Some(rate) = output_tokens_per_second.filter(|rate| *rate > 0) else {
        let unlimited: Pin<Box<dyn Stream<Item = Result<Bytes, io::Error>> + Send>> =
            Box::pin(stream);
        return unlimited;
    };

    let paced: Pin<Box<dyn Stream<Item = Result<Bytes, io::Error>> + Send>> =
        Box::pin(PacedSseStream {
            stream: Box::pin(stream),
            buffer: Vec::new(),
            pending: None,
            timer: None,
            pacer: OutputPacer::new(rate),
            protocol,
            finished: false,
        });
    paced
}

pub(crate) fn pace_json_body(
    body: Body,
    output_tokens_per_second: Option<u32>,
    protocol: OutputProtocol,
) -> Body {
    let Some(rate) = output_tokens_per_second.filter(|rate| *rate > 0) else {
        return body;
    };

    Body::from_stream(stream::once(async move {
        let bytes = to_bytes(body, usize::MAX).await?;
        let tokens = output_tokens_from_json(&bytes, protocol);
        wait_for_tokens(rate, tokens).await;
        Ok::<Bytes, axum::Error>(bytes)
    }))
}

pub(crate) fn pace_json_response(
    response: Response,
    output_tokens_per_second: Option<u32>,
    protocol: OutputProtocol,
) -> Response {
    let (parts, body) = response.into_parts();
    Response::from_parts(
        parts,
        pace_json_body(body, output_tokens_per_second, protocol),
    )
}

struct PendingFrame {
    bytes: Bytes,
    target: Instant,
}

struct PacedSseStream<S> {
    stream: Pin<Box<S>>,
    buffer: Vec<u8>,
    pending: Option<PendingFrame>,
    timer: Option<Pin<Box<Sleep>>>,
    pacer: OutputPacer,
    protocol: OutputProtocol,
    finished: bool,
}

impl<S> PacedSseStream<S> {
    fn queue_frame(&mut self, frame: Bytes) -> Option<Bytes> {
        if let Some(target) = self.pacer.prepare_frame(&frame, self.protocol) {
            if target > Instant::now() {
                self.pending = Some(PendingFrame {
                    bytes: frame,
                    target,
                });
                return None;
            }
        }
        Some(frame)
    }
}

impl<S> Stream for PacedSseStream<S>
where
    S: Stream<Item = Result<Bytes, io::Error>> + Send + 'static,
{
    type Item = Result<Bytes, io::Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(pending) = this.pending.as_ref() {
                let target = pending.target;
                if this.timer.is_none() {
                    this.timer = Some(Box::pin(sleep_until(target)));
                }
                let timer = this.timer.as_mut().expect("timer initialized");
                match timer.as_mut().poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(()) => {
                        this.timer = None;
                        let pending = this.pending.take().expect("pending frame");
                        return Poll::Ready(Some(Ok(pending.bytes)));
                    }
                }
            }

            if let Some(frame) = take_frame(&mut this.buffer) {
                if let Some(frame) = this.queue_frame(frame) {
                    return Poll::Ready(Some(Ok(frame)));
                }
                continue;
            }

            if this.finished {
                if this.buffer.is_empty() {
                    return Poll::Ready(None);
                }
                let frame = Bytes::from(std::mem::take(&mut this.buffer));
                if let Some(frame) = this.queue_frame(frame) {
                    return Poll::Ready(Some(Ok(frame)));
                }
                continue;
            }

            match this.stream.as_mut().poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok(chunk))) => this.buffer.extend_from_slice(&chunk),
                Poll::Ready(Some(Err(error))) => {
                    this.finished = true;
                    this.buffer.clear();
                    this.pending = None;
                    this.timer = None;
                    return Poll::Ready(Some(Err(error)));
                }
                Poll::Ready(None) => this.finished = true,
            }
        }
    }
}

struct OutputPacer {
    rate: u32,
    started_at: Option<Instant>,
    estimated_tokens: u64,
    authoritative_tokens: Option<u64>,
    counted_tool_calls: HashSet<usize>,
}

impl OutputPacer {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            started_at: None,
            estimated_tokens: 0,
            authoritative_tokens: None,
            counted_tool_calls: HashSet::new(),
        }
    }

    fn prepare_frame(&mut self, frame: &[u8], protocol: OutputProtocol) -> Option<Instant> {
        let events = parse_sse_frame(frame, protocol);
        let mut delta_tokens = 0u64;
        let mut usage_tokens = None;

        for event in &events {
            match event {
                InternalStreamEvent::TextDelta(text)
                | InternalStreamEvent::ReasoningDelta(text) => {
                    delta_tokens = delta_tokens.saturating_add(estimate_tokens(text));
                }
                InternalStreamEvent::ToolCallDelta {
                    index,
                    arguments: Some(arguments),
                    ..
                } if !arguments.is_empty() => {
                    self.counted_tool_calls.insert(*index);
                    delta_tokens = delta_tokens.saturating_add(estimate_tokens(arguments));
                }
                InternalStreamEvent::ToolCallDone {
                    index, arguments, ..
                } if !self.counted_tool_calls.contains(index) && !arguments.is_empty() => {
                    self.counted_tool_calls.insert(*index);
                    delta_tokens = delta_tokens.saturating_add(estimate_tokens(arguments));
                }
                InternalStreamEvent::Usage(usage) => {
                    if let Some(output_tokens) = usage.output_tokens {
                        usage_tokens = Some(
                            usage_tokens
                                .map_or(output_tokens, |current: u64| current.max(output_tokens)),
                        );
                    }
                }
                _ => {}
            }
        }

        self.estimated_tokens = self.estimated_tokens.saturating_add(delta_tokens);
        if let Some(usage_tokens) = usage_tokens {
            self.authoritative_tokens = Some(
                self.authoritative_tokens
                    .unwrap_or_default()
                    .max(usage_tokens),
            );
        }

        let target_tokens = self
            .estimated_tokens
            .max(self.authoritative_tokens.unwrap_or_default());
        if target_tokens == 0 {
            return None;
        }
        let started_at = *self.started_at.get_or_insert_with(Instant::now);
        Some(
            started_at
                .checked_add(target_duration(target_tokens, self.rate))
                .unwrap_or_else(Instant::now),
        )
    }
}

fn parse_sse_frame(frame: &[u8], protocol: OutputProtocol) -> Vec<InternalStreamEvent> {
    let text = String::from_utf8_lossy(frame);
    let mut event_name = None;
    let mut data_lines = Vec::new();

    for line in text.lines() {
        if let Some(event) = line.strip_prefix("event:") {
            event_name = Some(event.strip_prefix(' ').unwrap_or(event).to_string());
        } else if let Some(data) = line.strip_prefix("data:") {
            data_lines.push(data.strip_prefix(' ').unwrap_or(data).to_string());
        }
    }

    if data_lines.is_empty() {
        return Vec::new();
    }
    let data = data_lines.join("\n");
    if data.trim() == "[DONE]" {
        return Vec::new();
    }

    match protocol {
        OutputProtocol::ChatCompletions => chat_sse_events(&data),
        OutputProtocol::Responses => responses_sse_events(event_name.as_deref(), &data),
    }
}

fn take_frame(buffer: &mut Vec<u8>) -> Option<Bytes> {
    let mut index = 0;
    while index < buffer.len() {
        if buffer[index] == b'\n' && buffer.get(index + 1) == Some(&b'\n') {
            let end = index + 2;
            return Some(Bytes::from(buffer.drain(..end).collect::<Vec<_>>()));
        }
        if buffer[index] == b'\r'
            && buffer.get(index + 1) == Some(&b'\n')
            && buffer.get(index + 2) == Some(&b'\r')
            && buffer.get(index + 3) == Some(&b'\n')
        {
            let end = index + 4;
            return Some(Bytes::from(buffer.drain(..end).collect::<Vec<_>>()));
        }
        index += 1;
    }
    None
}

fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut ascii = 0u64;
    let mut non_ascii = 0u64;
    for character in text.chars() {
        if character.is_ascii() {
            ascii = ascii.saturating_add(1);
        } else {
            non_ascii = non_ascii.saturating_add(1);
        }
    }
    ((ascii.saturating_add(3) / 4).saturating_add(non_ascii)).max(1)
}

async fn wait_for_tokens(rate: u32, tokens: u64) {
    if tokens == 0 {
        return;
    }
    sleep_until(Instant::now() + target_duration(tokens, rate)).await;
}

fn target_duration(tokens: u64, rate: u32) -> Duration {
    let nanos = (u128::from(tokens) * 1_000_000_000u128) / u128::from(rate);
    Duration::from_nanos(nanos.min(u128::from(u64::MAX)) as u64)
}

#[cfg(test)]
mod tests;

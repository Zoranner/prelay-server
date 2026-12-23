#[path = "chat_event.rs"]
mod chat_event;
#[path = "chat_stats.rs"]
mod chat_stats;
#[path = "chat_to_responses.rs"]
mod chat_to_responses;

pub(crate) use chat_stats::ChatSseStatsDecoder;
pub(crate) use chat_to_responses::ChatToResponsesSseDecoder;

use super::super::InternalStreamEvent;

pub(crate) fn chat_sse_events(data: &str) -> Vec<InternalStreamEvent> {
    chat_event::decode_chat_sse_event(data)
        .map(|event| event.to_internal_events())
        .unwrap_or_default()
}

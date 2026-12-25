use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::body::Bytes;
use chrono::Utc;
use futures::{stream, Stream};
use serde_json::{json, Value};
use tokio::time::sleep;

use crate::codec::{
    bridge::{
        responses::encode::encode_responses_response,
        stream::{SharedStreamStats, StreamStatsSnapshot},
    },
    internal::{InternalContentPart, InternalOutputItem, InternalResponse, InternalRole},
};
use crate::service::response::sources::policy::PolicyReply;

const REVIEW_LINE_DELAY: Duration = Duration::from_millis(120);

pub(crate) fn chat_completion(reply: &PolicyReply, model: &str) -> Value {
    json!({
        "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
        "object": "chat.completion",
        "created": Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": reply.full_text()},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0}
    })
}

pub(crate) fn chat_stream(
    reply: &PolicyReply,
    model: &str,
) -> (
    impl Stream<Item = Result<Bytes, io::Error>> + Send + 'static,
    SharedStreamStats,
) {
    let id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
    let created = Utc::now().timestamp();
    let mut chunks = vec![immediate_sse(format!(
        "data: {}\n\n",
        chat_chunk(&id, created, model, json!({"role": "assistant"}), None)
    ))];
    for delta in reply.stream_chunks() {
        chunks.push(delayed_sse(
            format!(
                "data: {}\n\n",
                chat_chunk(&id, created, model, json!({"content": delta}), None)
            ),
            REVIEW_LINE_DELAY,
        ));
    }
    chunks.push(immediate_sse(format!(
        "data: {}\n\n",
        chat_chunk(&id, created, model, json!({}), Some("stop"))
    )));
    chunks.push(immediate_sse("data: [DONE]\n\n"));
    let stats = completed_stats(reply.full_text(), Vec::new());
    (sse_stream(chunks), stats)
}

pub(crate) fn responses_completion(reply: &PolicyReply, model: &str, response_id: &str) -> Value {
    let message_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
    encode_responses_response(InternalResponse {
        id: response_id.to_string(),
        model: model.to_string(),
        output: vec![InternalOutputItem::Message {
            id: message_id,
            role: InternalRole::Assistant,
            content: vec![InternalContentPart::Text(reply.full_text())],
        }],
        usage: None,
    })
}

pub(crate) fn responses_stream(
    reply: &PolicyReply,
    model: &str,
    response_id: &str,
) -> (
    impl Stream<Item = Result<Bytes, io::Error>> + Send + 'static,
    SharedStreamStats,
) {
    let message_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
    let created = Utc::now().timestamp();
    let full_text = reply.full_text();
    let output_items = responses_output_items(reply, &message_id);
    let mut sequence = 0_u64;
    let mut chunks = Vec::new();
    let mut push = |event: &str, data: Value, delay: Duration| {
        chunks.push(SseChunk {
            bytes: responses_sse_event(event, data, sequence),
            delay_before: delay,
        });
        sequence += 1;
    };

    push(
        "response.created",
        json!({
            "type": "response.created",
            "response": {
                "id": response_id,
                "object": "response",
                "created_at": created,
                "status": "in_progress",
                "model": model,
                "output": []
            }
        }),
        Duration::ZERO,
    );
    push(
        "response.output_item.added",
        json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": {
                "type": "message",
                "id": message_id,
                "status": "in_progress",
                "role": "assistant",
                "content": []
            }
        }),
        Duration::ZERO,
    );
    push(
        "response.content_part.added",
        json!({
            "type": "response.content_part.added",
            "item_id": message_id,
            "output_index": 0,
            "content_index": 0,
            "part": {"type": "output_text", "text": "", "annotations": []}
        }),
        Duration::ZERO,
    );
    for delta in reply.stream_chunks() {
        push(
            "response.output_text.delta",
            json!({
                "type": "response.output_text.delta",
                "item_id": message_id,
                "output_index": 0,
                "content_index": 0,
                "delta": delta
            }),
            REVIEW_LINE_DELAY,
        );
    }
    push(
        "response.output_text.done",
        json!({
            "type": "response.output_text.done",
            "item_id": message_id,
            "output_index": 0,
            "content_index": 0,
            "text": full_text
        }),
        Duration::ZERO,
    );
    push(
        "response.content_part.done",
        json!({
            "type": "response.content_part.done",
            "item_id": message_id,
            "output_index": 0,
            "content_index": 0,
            "part": {
                "type": "output_text",
                "text": full_text,
                "annotations": []
            }
        }),
        Duration::ZERO,
    );
    push(
        "response.output_item.done",
        json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {
                "type": "message",
                "id": message_id,
                "status": "completed",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": full_text,
                    "annotations": []
                }]
            }
        }),
        Duration::ZERO,
    );
    push(
        "response.completed",
        json!({
            "type": "response.completed",
            "response": {
                "id": response_id,
                "object": "response",
                "created_at": created,
                "status": "completed",
                "model": model,
                "output": output_items.clone(),
                "usage": null
            }
        }),
        Duration::ZERO,
    );
    chunks.push(SseChunk {
        bytes: Bytes::from_static(b"data: [DONE]\n\n"),
        delay_before: Duration::ZERO,
    });
    let stats = completed_stats(full_text, output_items);
    (sse_stream(chunks), stats)
}

fn responses_output_items(reply: &PolicyReply, message_id: &str) -> Vec<Value> {
    vec![json!({
        "type": "message",
        "id": message_id,
        "status": "completed",
        "role": "assistant",
        "content": [{
            "type": "output_text",
            "text": reply.full_text(),
            "annotations": []
        }]
    })]
}

fn completed_stats(output_text: String, output_items: Vec<Value>) -> SharedStreamStats {
    let stats = Arc::new(Mutex::new(StreamStatsSnapshot::default()));
    {
        let mut snapshot = stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        snapshot.input_tokens = Some(0);
        snapshot.output_tokens = Some(0);
        snapshot.total_tokens = Some(0);
        snapshot.cache_read_tokens = Some(0);
        snapshot.cache_write_tokens = Some(0);
        snapshot.response_output_items = output_items;
        snapshot.output_text = output_text;
        snapshot.completed = true;
        snapshot.final_usage_seen = true;
    }
    stats
}

fn chat_chunk(
    id: &str,
    created: i64,
    model: &str,
    delta: Value,
    finish_reason: Option<&str>,
) -> String {
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish_reason
        }]
    })
    .to_string()
}

fn responses_sse_event(event: &str, mut data: Value, sequence: u64) -> Bytes {
    data["sequence_number"] = json!(sequence);
    Bytes::from(format!("event: {event}\ndata: {data}\n\n"))
}

struct SseChunk {
    bytes: Bytes,
    delay_before: Duration,
}

fn immediate_sse(payload: impl AsRef<str>) -> SseChunk {
    SseChunk {
        bytes: Bytes::from(payload.as_ref().to_string()),
        delay_before: Duration::ZERO,
    }
}

fn delayed_sse(payload: impl AsRef<str>, delay: Duration) -> SseChunk {
    SseChunk {
        bytes: Bytes::from(payload.as_ref().to_string()),
        delay_before: delay,
    }
}

fn sse_stream(
    chunks: Vec<SseChunk>,
) -> impl Stream<Item = Result<Bytes, io::Error>> + Send + 'static {
    let stream = stream::unfold(chunks.into_iter(), |mut chunks| async move {
        let chunk = chunks.next()?;
        if !chunk.delay_before.is_zero() {
            sleep(chunk.delay_before).await;
        }
        Some((Ok::<Bytes, io::Error>(chunk.bytes), chunks))
    });
    stream
}

use super::*;
use futures::StreamExt;

fn chunks(values: Vec<&'static str>) -> impl Stream<Item = Result<Bytes, io::Error>> {
    stream::iter(
        values
            .into_iter()
            .map(|value| Ok(Bytes::from(value.to_string()))),
    )
}

#[tokio::test(start_paused = true)]
async fn streaming_paces_cumulative_tokens_and_reconciles_usage() {
    let mut stream = pace_sse_stream(
        chunks(vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"efgh\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"completion_tokens\":4}}\n\n",
            "data: [DONE]\n\n",
        ]),
        Some(2),
        UpstreamProtocol::ChatCompletions,
    );
    let started = Instant::now();

    let first = stream.next().await.expect("first").expect("first bytes");
    assert_eq!(
        &first[..],
        b"data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}}]}\n\n"
    );
    assert_eq!(started.elapsed(), Duration::from_millis(500));

    let second = stream.next().await.expect("second").expect("second bytes");
    assert_eq!(
        &second[..],
        b"data: {\"choices\":[{\"delta\":{\"content\":\"efgh\"}}]}\n\n"
    );
    assert_eq!(started.elapsed(), Duration::from_millis(1_000));

    let usage = stream.next().await.expect("usage").expect("usage bytes");
    assert_eq!(
        &usage[..],
        b"data: {\"choices\":[],\"usage\":{\"completion_tokens\":4}}\n\n"
    );
    assert_eq!(started.elapsed(), Duration::from_millis(2_000));

    let done = stream.next().await.expect("done").expect("done bytes");
    assert_eq!(&done[..], b"data: [DONE]\n\n");
    assert_eq!(started.elapsed(), Duration::from_millis(2_000));
    assert!(stream.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn streaming_uses_estimates_without_usage() {
    let mut stream = pace_sse_stream(
        chunks(vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"abcdefgh\"}}]}\n\n",
        ]),
        Some(2),
        UpstreamProtocol::ChatCompletions,
    );
    let started = Instant::now();

    stream.next().await.expect("frame").expect("bytes");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn streaming_counts_all_chat_choices() {
    let mut stream = pace_sse_stream(
        chunks(vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}},{\"delta\":{\"content\":\"efgh\"}}]}\n\n",
        ]),
        Some(1),
        UpstreamProtocol::ChatCompletions,
    );
    let started = Instant::now();

    stream.next().await.expect("frame").expect("bytes");
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn final_usage_lower_than_estimate_does_not_speed_up_the_stream() {
    let mut stream = pace_sse_stream(
        chunks(vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"efgh\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"completion_tokens\":1}}\n\n",
        ]),
        Some(1),
        UpstreamProtocol::ChatCompletions,
    );
    let started = Instant::now();

    stream.next().await.expect("first").expect("first bytes");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
    stream.next().await.expect("second").expect("second bytes");
    assert_eq!(started.elapsed(), Duration::from_secs(2));
    stream.next().await.expect("usage").expect("usage bytes");
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn streaming_does_not_double_count_tool_call_completion() {
    let mut stream = pace_sse_stream(
        chunks(vec![
            "event: response.function_call_arguments.delta\ndata: {\"output_index\":0,\"delta\":\"abcd\"}\n\n",
            "event: response.function_call_arguments.done\ndata: {\"output_index\":0,\"arguments\":\"abcd\"}\n\n",
        ]),
        Some(1),
        UpstreamProtocol::Responses,
    );
    let started = Instant::now();

    stream.next().await.expect("delta").expect("delta bytes");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
    stream.next().await.expect("done").expect("done bytes");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn streaming_buffers_split_sse_frames() {
    let mut stream = pace_sse_stream(
        chunks(vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}}]}",
            "\n\n",
        ]),
        Some(2),
        UpstreamProtocol::ChatCompletions,
    );
    let started = Instant::now();

    let frame = stream.next().await.expect("frame").expect("bytes");
    assert_eq!(
        &frame[..],
        b"data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}}]}\n\n"
    );
    assert_eq!(started.elapsed(), Duration::from_millis(500));
}

#[tokio::test(start_paused = true)]
async fn non_streaming_delays_the_whole_body() {
    let body = Body::from(r#"{"choices":[],"usage":{"completion_tokens":4}}"#);
    let body = pace_json_body(body, Some(2), UpstreamProtocol::ChatCompletions);
    let started = Instant::now();

    let bytes = to_bytes(body, usize::MAX).await.expect("body");
    assert_eq!(
        &bytes[..],
        br#"{"choices":[],"usage":{"completion_tokens":4}}"#
    );
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn non_streaming_without_usage_uses_output_text_estimate() {
    let body = Body::from(r#"{"choices":[{"message":{"content":"abcdefgh"}}]}"#);
    let body = pace_json_body(body, Some(2), UpstreamProtocol::ChatCompletions);
    let started = Instant::now();

    to_bytes(body, usize::MAX).await.expect("body");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn non_streaming_counts_all_chat_choices_without_usage() {
    let body = Body::from(
        r#"{"choices":[{"message":{"content":"abcd"}},{"message":{"content":"efgh"}}]}"#,
    );
    let body = pace_json_body(body, Some(1), UpstreamProtocol::ChatCompletions);
    let started = Instant::now();

    to_bytes(body, usize::MAX).await.expect("body");
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn non_streaming_counts_refusal_parts_without_usage() {
    let body = Body::from(
        r#"{"choices":[{"message":{"content":[{"type":"refusal","refusal":"abcd"}]}}]}"#,
    );
    let body = pace_json_body(body, Some(1), UpstreamProtocol::ChatCompletions);
    let started = Instant::now();

    to_bytes(body, usize::MAX).await.expect("body");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn non_streaming_responses_without_usage_counts_reasoning() {
    let body = Body::from(
        r#"{"output":[{"type":"reasoning","summary":[{"type":"summary_text","text":"abcd"}]}]}"#,
    );
    let body = pace_json_body(body, Some(1), UpstreamProtocol::Responses);
    let started = Instant::now();

    to_bytes(body, usize::MAX).await.expect("body");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn unlimited_responses_are_not_delayed() {
    let mut stream = pace_sse_stream(
        chunks(vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}}]}\n\n",
        ]),
        None,
        UpstreamProtocol::ChatCompletions,
    );
    let started = Instant::now();

    stream.next().await.expect("frame").expect("bytes");
    assert_eq!(started.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn concurrent_responses_keep_independent_schedules() {
    let mut first = pace_sse_stream(
        chunks(vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}}]}\n\n",
        ]),
        Some(2),
        UpstreamProtocol::ChatCompletions,
    );
    let mut second = pace_sse_stream(
        chunks(vec![
            "data: {\"choices\":[{\"delta\":{\"content\":\"abcd\"}}]}\n\n",
        ]),
        Some(2),
        UpstreamProtocol::ChatCompletions,
    );
    let started = Instant::now();

    let (first, second) = tokio::join!(first.next(), second.next());
    assert!(first.is_some());
    assert!(second.is_some());
    assert_eq!(started.elapsed(), Duration::from_millis(500));
}

#[tokio::test(start_paused = true)]
async fn responses_usage_reconciles_the_streaming_total() {
    let mut stream = pace_sse_stream(
        chunks(vec![
            "event: response.output_text.delta\ndata: {\"delta\":\"abcd\"}\n\n",
            "event: response.completed\ndata: {\"response\":{\"usage\":{\"output_tokens\":4}}}\n\n",
        ]),
        Some(2),
        UpstreamProtocol::Responses,
    );
    let started = Instant::now();

    stream.next().await.expect("delta").expect("delta bytes");
    assert_eq!(started.elapsed(), Duration::from_millis(500));
    stream
        .next()
        .await
        .expect("completed")
        .expect("completed bytes");
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn keepalive_is_not_blocked_by_pacing() {
    let frame = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{}\"}}}}]}}\n\n",
        "a".repeat(80)
    );
    let paced = pace_sse_stream(
        stream::iter(vec![Ok::<_, io::Error>(Bytes::from(frame))]),
        Some(1),
        UpstreamProtocol::ChatCompletions,
    );
    let mut stream = Box::pin(crate::codec::bridge::stream::with_sse_keepalive(paced));
    let started = Instant::now();

    let keepalive = stream
        .next()
        .await
        .expect("keepalive")
        .expect("keepalive bytes");
    assert_eq!(&keepalive[..], b": keep-alive\n\n");
    assert_eq!(started.elapsed(), Duration::from_secs(15));

    let data = stream.next().await.expect("data").expect("data bytes");
    assert!(data.starts_with(b"data:"));
    assert_eq!(started.elapsed(), Duration::from_secs(20));
}

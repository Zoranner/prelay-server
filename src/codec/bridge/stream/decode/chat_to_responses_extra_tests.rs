use super::ChatToResponsesSseDecoder;
use crate::codec::bridge::stream::pipeline::ByteStreamDecoder;

#[test]
fn does_not_synthesize_completion_without_a_terminal_event() {
    let mut decoder = ChatToResponsesSseDecoder::default();

    let first_chunks = decoder.push_chunk(
        br#"data: {"choices":[{"delta":{"content":"partial"}}]}

"#,
    );
    let chunks = first_chunks
        .into_iter()
        .chain(decoder.finish())
        .collect::<Vec<_>>();
    let output = chunks
        .iter()
        .map(|chunk| std::str::from_utf8(chunk).expect("utf8 chunk"))
        .collect::<String>();

    assert!(output.contains("partial"));
    assert!(!output.contains("response.completed"));
    assert!(!output.ends_with("data: [DONE]\n\n"));
}

#[test]
fn completed_event_uses_the_generated_response_id() {
    let mut decoder = ChatToResponsesSseDecoder::new("resp_local".to_string());

    let chunks = decoder.push_chunk(b"data: [DONE]\n\n");
    let output = chunks
        .iter()
        .map(|chunk| std::str::from_utf8(chunk).expect("utf8 chunk"))
        .collect::<String>();

    assert!(output.contains(r#""id":"resp_local""#));
    assert!(!output.contains("resp_unknown"));
}

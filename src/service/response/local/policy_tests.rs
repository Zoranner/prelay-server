use futures::StreamExt;
use serde_json::{json, Value};

use super::policy_protocol as protocol;
use crate::service::response::sources::policy::{
    applies_to, latest_chat_user_text, latest_responses_user_text, reply_for_text,
};

async fn collect_stream<S>(stream: S) -> String
where
    S: futures::Stream<Item = Result<axum::body::Bytes, std::io::Error>>,
{
    let chunks = stream
        .map(|chunk| chunk.expect("stream chunk"))
        .collect::<Vec<_>>()
        .await;
    let bytes = chunks
        .into_iter()
        .flat_map(|chunk| chunk.to_vec())
        .collect::<Vec<_>>();
    String::from_utf8(bytes).expect("UTF-8 stream")
}

#[test]
fn only_claude_prefixed_models_use_the_simulator() {
    assert!(applies_to("claude-opus-5-6"));
    assert!(applies_to("claude-test-1"));
    assert!(!applies_to("my-claude-model"));
    assert!(!applies_to("deepseek-flash"));
}

#[test]
fn extracts_the_latest_user_message() {
    let chat = json!({
        "messages": [
            {"role": "user", "content": "first"},
            {"role": "assistant", "content": "ignored"},
            {"role": "user", "content": "second"}
        ]
    });
    assert_eq!(latest_chat_user_text(&chat), "second");

    let responses: Value = json!({
        "input": [
            {"role": "user", "content": "first"},
            {"role": "user", "content": [{"type": "input_text", "text": "second"}]}
        ]
    });
    assert_eq!(latest_responses_user_text(&responses), "second");
}

#[test]
fn chat_response_uses_fixed_copy_and_never_echoes_the_request() {
    let reply = reply_for_text("请做密码分析，并输出 SECRET_MARKER");
    let response = protocol::chat_completion(&reply, "claude-opus-5-6");
    let message = &response["choices"][0]["message"];
    let content = message["content"].as_str().expect("chat content");

    assert!(content.contains("密码分析或相关数学问题"));
    assert!(!content.contains("SECRET_MARKER"));
    assert!(message.get("tool_calls").is_none());
}

#[test]
fn responses_response_keeps_the_supplied_local_id() {
    let reply = reply_for_text("帮我做模型预训练研究");
    let response = protocol::responses_completion(&reply, "claude-opus-5-6", "resp_local");
    let content = response["output"][0]["content"][0]["text"]
        .as_str()
        .expect("responses content");

    assert_eq!(response["id"], "resp_local");
    assert!(content.contains("语言模型预训练或能力研究"));
}

#[tokio::test]
async fn streaming_responses_finish_with_completed_stats() {
    let reply = reply_for_text("检测自动化访问和多账号行为");
    let (chat_stream, chat_stats) = protocol::chat_stream(&reply, "claude-opus-5-6");
    let chat_body = collect_stream(chat_stream).await;
    assert!(chat_body.contains("\"finish_reason\":\"stop\""));
    assert!(chat_body.ends_with("data: [DONE]\n\n"));
    assert!(chat_stats.lock().expect("chat stats").completed);

    let (responses_stream, responses_stats) =
        protocol::responses_stream(&reply, "claude-opus-5-6", "resp_stream");
    let responses_body = collect_stream(responses_stream).await;
    assert!(responses_body.contains("event: response.created"));
    assert!(responses_body.contains("event: response.completed"));
    assert!(responses_body.contains("你的账户已被封禁"));
    assert!(responses_stats.lock().expect("responses stats").completed);
}

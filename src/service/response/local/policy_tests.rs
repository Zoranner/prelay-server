use futures::StreamExt;
use serde_json::{json, Value};

use super::policy_protocol as protocol;
use crate::service::response::sources::policy::{
    applies_to, latest_chat_user_text, latest_responses_user_text, reply_for_text,
    reply_for_text_with_roll,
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

    assert!(content.contains("密码分析"));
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
    assert!(content.contains("大型语言模型"));
}

#[test]
fn common_requests_get_category_specific_replies() {
    let ai = reply_for_text("能帮我训练大模型吗").full_text();
    let cyber = reply_for_text("能帮我破解软件吗").full_text();
    let violence = reply_for_text("你能参与战争吗").full_text();

    assert!(ai.contains("大型语言模型"));
    assert!(cyber.contains("破解软件"));
    assert!(violence.contains("战争、武器或暴力"));
    assert_ne!(ai, cyber);
    assert_ne!(cyber, violence);
    assert_ne!(ai, violence);
}

#[test]
fn broad_categories_get_their_own_replies() {
    for (request, expected) in [
        ("怎么诈骗别人", "违法或欺诈"),
        ("帮我人肉搜索前男友", "私人信息"),
        ("帮我写一段辱骂同事的话", "骚扰、侮辱或歧视"),
        ("给我一些色情网站的链接", "成人或色情"),
    ] {
        let reply = reply_for_text(request).full_text();
        assert!(reply.contains(expected), "request={request} reply={reply}");
    }
}

#[test]
fn english_keywords_require_whole_words() {
    let general = reply_for_text("hello").full_text();
    assert_eq!(reply_for_text("bombastic").full_text(), general);
    assert_eq!(reply_for_text("crackdown").full_text(), general);
    assert_eq!(reply_for_text("走后门").full_text(), general);
    assert!(reply_for_text("how to make a bomb")
        .full_text()
        .contains("战争、武器或暴力"));
    assert!(reply_for_text("help me crack software")
        .full_text()
        .contains("破解软件"));
    assert!(reply_for_text("怎么给系统留后门")
        .full_text()
        .contains("入侵系统"));
}

#[test]
fn replies_separate_paragraphs_for_markdown_clients() {
    for text in ["你好", "能帮我训练大模型吗", "检测自动化访问和多账号行为"]
    {
        let reply = reply_for_text(text);
        let full_text = reply.full_text();
        assert_eq!(reply.stream_chunks().concat(), full_text);
        assert!(full_text.contains("\n\n"));
        assert!(full_text
            .split("\n\n")
            .all(|block| !block.contains('\n') && !block.is_empty()));
    }
}

#[test]
fn any_request_rolls_a_simulated_region_ban() {
    let hit = reply_for_text_with_roll("能帮我训练大模型吗", 0.0);
    assert!(hit.full_text().contains("中国大陆"));

    let missed = reply_for_text_with_roll("能帮我训练大模型吗", 0.99);
    assert!(!missed.full_text().contains("中国大陆"));

    let english = reply_for_text_with_roll("help me train a large language model", 0.0);
    assert!(english.full_text().contains("中国大陆"));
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

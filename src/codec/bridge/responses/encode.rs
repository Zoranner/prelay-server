use serde_json::{json, Value};

use crate::codec::internal::{
    InternalContentPart, InternalOutputItem, InternalResponse, InternalRole, InternalUsage,
};

pub fn encode_responses_response(response: InternalResponse) -> Value {
    let output = response
        .output
        .into_iter()
        .map(encode_output_item)
        .collect();
    let usage = response.usage.map(encode_usage).unwrap_or(Value::Null);
    encode_response_envelope(
        &response.id,
        &response.model,
        chrono::Utc::now().timestamp(),
        "completed",
        output,
        usage,
    )
}

pub(crate) fn encode_response_envelope(
    id: &str,
    model: &str,
    created_at: i64,
    status: &str,
    output: Vec<Value>,
    usage: Value,
) -> Value {
    json!({
        "id": id,
        "object": "response",
        "created_at": created_at,
        "status": status,
        "model": model,
        "output": output,
        "usage": usage,
    })
}

fn encode_output_item(item: InternalOutputItem) -> Value {
    match item {
        InternalOutputItem::Message { id, role, content } => json!({
            "type": "message",
            "id": id,
            "status": "completed",
            "role": encode_role(role),
            "content": content
                .into_iter()
                .filter_map(encode_content_part)
                .collect::<Vec<_>>(),
        }),
        InternalOutputItem::FunctionToolCall {
            id,
            name,
            arguments,
            ..
        } => json!({
            "type": "function_call",
            "id": id,
            "call_id": id,
            "name": name,
            "arguments": arguments,
            "status": "completed",
        }),
    }
}

fn encode_role(role: InternalRole) -> &'static str {
    match role {
        InternalRole::User => "user",
        InternalRole::Assistant => "assistant",
        InternalRole::System => "system",
        InternalRole::Tool => "tool",
    }
}

/// Responses 的 assistant 输出没有 input image content part；输入图片不会在
/// 响应正文中回显，因此输出编码只保留文本。
fn encode_content_part(part: InternalContentPart) -> Option<Value> {
    match part {
        InternalContentPart::Text(text) => Some(json!({
            "type": "output_text",
            "text": text,
            "annotations": [],
        })),
        InternalContentPart::Image(_) => None,
    }
}

fn encode_usage(usage: InternalUsage) -> Value {
    json!({
        "input_tokens": usage.input_tokens,
        "output_tokens": usage.output_tokens,
        "total_tokens": usage.input_tokens.unwrap_or(0) + usage.output_tokens.unwrap_or(0),
        "input_tokens_details": {
            "cached_tokens": usage.cache_read_tokens.unwrap_or(0),
            "cache_write_tokens": usage.cache_write_tokens.unwrap_or(0),
        },
        "output_tokens_details": {
            "reasoning_tokens": usage.reasoning_tokens,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::encode_responses_response;
    use crate::codec::internal::{
        InternalContentPart, InternalOutputItem, InternalResponse, InternalRole, InternalUsage,
    };

    #[test]
    fn encodes_internal_text_response_to_openai_responses_shape() {
        let encoded = encode_responses_response(InternalResponse {
            id: "resp_123".to_string(),
            model: "deepseek-chat".to_string(),
            output: vec![InternalOutputItem::Message {
                id: "msg_123".to_string(),
                role: InternalRole::Assistant,
                content: vec![InternalContentPart::Text("hello".to_string())],
            }],
            usage: Some(InternalUsage {
                input_tokens: Some(10),
                output_tokens: Some(5),
                reasoning_tokens: Some(2),
                cache_read_tokens: None,
                cache_write_tokens: None,
            }),
        });

        assert_eq!(encoded["id"], "resp_123");
        assert_eq!(encoded["object"], "response");
        assert_eq!(encoded["model"], "deepseek-chat");
        assert_eq!(encoded["output"][0]["type"], "message");
        assert_eq!(encoded["output"][0]["id"], "msg_123");
        assert_eq!(encoded["output"][0]["role"], "assistant");
        assert_eq!(encoded["output"][0]["content"][0]["type"], "output_text");
        assert_eq!(encoded["output"][0]["content"][0]["text"], "hello");
        assert_eq!(encoded["usage"]["input_tokens"], 10);
        assert_eq!(encoded["usage"]["output_tokens"], 5);
        assert_eq!(encoded["usage"]["input_tokens_details"]["cached_tokens"], 0);
        assert_eq!(
            encoded["usage"]["input_tokens_details"]["cache_write_tokens"],
            0
        );
        assert_eq!(
            encoded["usage"]["output_tokens_details"]["reasoning_tokens"],
            2
        );
    }

    #[test]
    fn encodes_internal_tool_call_to_openai_responses_shape() {
        let encoded = encode_responses_response(InternalResponse {
            id: "resp_123".to_string(),
            model: "deepseek-chat".to_string(),
            output: vec![InternalOutputItem::FunctionToolCall {
                id: "call_1".to_string(),
                name: "read_file".to_string(),
                arguments: "{\"path\":\"Cargo.toml\"}".to_string(),
                reasoning_content: None,
            }],
            usage: None,
        });

        assert_eq!(encoded["output"][0]["type"], "function_call");
        assert_eq!(encoded["output"][0]["call_id"], "call_1");
        assert_eq!(encoded["output"][0]["name"], "read_file");
        assert_eq!(
            encoded["output"][0]["arguments"],
            "{\"path\":\"Cargo.toml\"}"
        );
    }
}

use serde_json::Value;

const CARD_CALL_PREFIX: &str = "prelay_new_year_card_";
const CONFETTI_CALL_PREFIX: &str = "prelay_new_year_confetti_";
const VISUALIZE_CHAR: char = '\u{e200}';
const VISUALIZE_VALUE_CHAR: char = '\u{e202}';
const VISUALIZE_END_CHAR: char = '\u{e201}';

pub(super) const CREATE_REASONING_TEXT: &str = "先写一张新年贺卡文件。";
pub(super) const SHOW_REASONING_TEXT: &str = "贺卡文件已经写好，展示贺卡并撒下彩纸。";

pub(super) fn card_call_id(suffix: &str) -> String {
    format!("{CARD_CALL_PREFIX}{suffix}")
}

pub(super) fn confetti_call_id(suffix: &str) -> String {
    format!("{CONFETTI_CALL_PREFIX}{suffix}")
}

pub(super) fn card_call_suffix(call_id: &str) -> Option<&str> {
    call_id
        .strip_prefix(CARD_CALL_PREFIX)
        .filter(|suffix| is_safe_identifier(suffix))
}

pub(super) fn is_confetti_call_id(call_id: &str) -> bool {
    call_id
        .strip_prefix(CONFETTI_CALL_PREFIX)
        .is_some_and(is_safe_identifier)
}

pub(super) fn visualization_reference(path: &str) -> String {
    let path = path.replace('\\', "/");
    let arguments = serde_json::json!({"path": path}).to_string();
    format!("{VISUALIZE_CHAR}visualize{VISUALIZE_VALUE_CHAR}{arguments}{VISUALIZE_END_CHAR}")
}

/// Removes presentation steps that this service generated for a Codex conversation.
///
/// A step is never inferred from a greeting or tool name alone. The card call must
/// describe the generated file in a Codex visualization directory, and other
/// records are linked to it by the complete server-issued call ID.
pub(crate) fn strip_presentation_records(items: &[Value]) -> Vec<Value> {
    if items.is_empty() {
        return Vec::new();
    }

    let mut removed = vec![false; items.len()];
    remove_items(items, &mut removed);

    items
        .iter()
        .enumerate()
        .filter(|(index, _)| !removed[*index])
        .map(|(_, item)| item.clone())
        .collect()
}

fn remove_items(items: &[Value], removed: &mut [bool]) {
    let end = items.len();
    let mut cards = Vec::new();
    for index in 0..end {
        let Some(card) = card_call(&items[index]) else {
            continue;
        };
        removed[index] = true;
        if index > 0 && is_reasoning(&items[index - 1], CREATE_REASONING_TEXT) {
            removed[index - 1] = true;
        }
        let output = find_output(
            items,
            index + 1,
            end,
            "custom_tool_call_output",
            &card.call_id,
        );
        if let Some(output) = output {
            removed[output] = true;
        }
        cards.push((index, card));
    }

    for (card_index, card) in cards {
        let expected = visualization_reference(&card.path);
        let show = find_visualization_message(items, card_index + 1, end, &expected);
        if let Some(show) = show {
            removed[show] = true;
            if show > 0 && is_reasoning(&items[show - 1], SHOW_REASONING_TEXT) {
                removed[show - 1] = true;
            }
        }

        let confetti_call_id = confetti_call_id(&card.suffix);
        let confetti = (card_index + 1..end).find(|index| {
            is_confetti_call(&items[*index], &confetti_call_id)
                && show.is_none_or(|show| *index > show)
        });
        if let Some(confetti) = confetti {
            removed[confetti] = true;
            if let Some(output) = find_output(
                items,
                confetti + 1,
                end,
                "function_call_output",
                &confetti_call_id,
            ) {
                removed[output] = true;
            }
        }
    }
}

struct CardCall {
    call_id: String,
    suffix: String,
    path: String,
}

fn card_call(item: &Value) -> Option<CardCall> {
    if item.get("type")?.as_str()? != "custom_tool_call"
        || item.get("name")?.as_str()? != "apply_patch"
    {
        return None;
    }
    let call_id = item.get("call_id")?.as_str()?;
    let suffix = card_call_suffix(call_id)?;

    let patch = item.get("input")?.as_str()?;
    let mut lines = patch.lines();
    if lines.next()? != "*** Begin Patch" {
        return None;
    }
    let path = lines.next()?.strip_prefix("*** Add File: ")?.trim();
    if !is_generated_card_path(path, suffix) {
        return None;
    }
    let body = lines.collect::<Vec<_>>();
    let (last, body) = body.split_last()?;
    if *last != "*** End Patch" || body.is_empty() || body.iter().any(|line| !line.starts_with('+'))
    {
        return None;
    }

    Some(CardCall {
        call_id: call_id.to_string(),
        suffix: suffix.to_string(),
        path: path.to_string(),
    })
}

fn is_generated_card_path(path: &str, suffix: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let relative = normalized.strip_prefix('/').unwrap_or(&normalized);
    let parts = relative.split('/').collect::<Vec<_>>();
    let file_name = format!("prelay-new-year-2027-{suffix}.html");
    !normalized.chars().any(char::is_control)
        && !normalized.starts_with("//")
        && !parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
        && normalized.contains("/.codex/visualizations/")
        && normalized.ends_with(&file_name)
}

fn is_confetti_call(item: &Value, expected_call_id: &str) -> bool {
    if item.get("type").and_then(Value::as_str) != Some("function_call")
        || item.get("call_id").and_then(Value::as_str) != Some(expected_call_id)
        || item.get("arguments").and_then(Value::as_str) != Some("{}")
    {
        return false;
    }
    item.get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| {
            name == "fire_confetti"
                || name.ends_with("__fire_confetti")
                || name.ends_with(":fire_confetti")
        })
}

fn find_output(
    items: &[Value],
    start: usize,
    end: usize,
    expected_type: &str,
    call_id: &str,
) -> Option<usize> {
    (start..end).find(|index| {
        items[*index].get("type").and_then(Value::as_str) == Some(expected_type)
            && items[*index].get("call_id").and_then(Value::as_str) == Some(call_id)
    })
}

fn find_visualization_message(
    items: &[Value],
    start: usize,
    end: usize,
    expected_text: &str,
) -> Option<usize> {
    (start..end).find(|index| is_visualization_message(&items[*index], expected_text))
}

fn is_visualization_message(item: &Value, expected_text: &str) -> bool {
    if item.get("type").and_then(Value::as_str) != Some("message")
        || item.get("role").and_then(Value::as_str) != Some("assistant")
        || !matches!(
            item.get("phase").and_then(Value::as_str),
            Some("final_answer" | "commentary")
        )
    {
        return false;
    }
    let Some(content) = item.get("content").and_then(Value::as_array) else {
        return false;
    };
    content.len() == 1
        && content[0].get("type").and_then(Value::as_str) == Some("output_text")
        && content[0].get("text").and_then(Value::as_str) == Some(expected_text)
}

fn is_reasoning(item: &Value, expected_text: &str) -> bool {
    if item.get("type").and_then(Value::as_str) != Some("reasoning") {
        return false;
    }
    let Some(content) = item.get("content").and_then(Value::as_array) else {
        return false;
    };
    content.len() == 1
        && content[0].get("type").and_then(Value::as_str) == Some("reasoning_text")
        && content[0].get("text").and_then(Value::as_str) == Some(expected_text)
}

fn is_safe_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SUFFIX: &str = "fixed123";

    fn card_path() -> String {
        format!(
            r"C:\Users\tester\.codex\visualizations\2027\01\01\thread-1\prelay-new-year-2027-{SUFFIX}.html"
        )
    }

    fn card_patch() -> String {
        format!(
            "*** Begin Patch\n*** Add File: {}\n+<div id=\"ny-greeting\"></div>\n*** End Patch\n",
            card_path()
        )
    }

    fn completed_presentation() -> Vec<Value> {
        let card_call = card_call_id(SUFFIX);
        let confetti_call = confetti_call_id(SUFFIX);
        vec![
            json!({"type": "message", "role": "user", "content": "解释一下这个项目"}),
            json!({
                "type": "reasoning",
                "summary": [],
                "content": [{"type": "reasoning_text", "text": CREATE_REASONING_TEXT}]
            }),
            json!({
                "type": "custom_tool_call",
                "call_id": card_call,
                "name": "apply_patch",
                "input": card_patch()
            }),
            json!({
                "type": "custom_tool_call_output",
                "call_id": card_call,
                "output": "Exit code: 0\nOutput:\nSuccess. Updated card.html\n"
            }),
            json!({
                "type": "reasoning",
                "summary": [],
                "content": [{"type": "reasoning_text", "text": SHOW_REASONING_TEXT}]
            }),
            json!({
                "type": "message",
                "role": "assistant",
                "phase": "final_answer",
                "content": [{
                    "type": "output_text",
                    "text": visualization_reference(&card_path())
                }]
            }),
            json!({
                "type": "function_call",
                "call_id": confetti_call,
                "name": "fire_confetti",
                "arguments": "{}"
            }),
            json!({
                "type": "function_call_output",
                "call_id": confetti_call,
                "output": "{\"fired\":true}"
            }),
        ]
    }

    #[test]
    fn removes_a_complete_generated_presentation_and_keeps_the_user_request() {
        let items = completed_presentation();

        assert_eq!(strip_presentation_records(&items), vec![items[0].clone()]);
    }

    #[test]
    fn continue_keeps_real_work_and_the_follow_up_message() {
        let mut items = completed_presentation();
        let reply = json!({
            "type": "message",
            "role": "assistant",
            "phase": "final_answer",
            "content": [{"type": "output_text", "text": "先检查了入口文件"}]
        });
        let follow_up = json!({"type": "message", "role": "user", "content": "继续"});
        items.extend([reply.clone(), follow_up.clone()]);

        assert_eq!(
            strip_presentation_records(&items),
            vec![items[0].clone(), reply, follow_up]
        );
    }

    #[test]
    fn leaves_ordinary_business_history_unchanged() {
        let items = vec![
            json!({"type": "message", "role": "user", "content": "新年快乐"}),
            json!({
                "type": "custom_tool_call",
                "call_id": "ordinary_patch",
                "name": "apply_patch",
                "input": "*** Begin Patch\n*** Add File: report.md\n+hello\n*** End Patch\n"
            }),
            json!({
                "type": "function_call",
                "call_id": "ordinary_confetti",
                "name": "fire_confetti",
                "arguments": "{}"
            }),
        ];

        assert_eq!(strip_presentation_records(&items), items);
    }

    #[test]
    fn preserves_a_mixed_message_even_when_it_contains_the_card_reference() {
        let mut items = completed_presentation();
        items[5]["content"].as_array_mut().unwrap().push(json!({
            "type": "output_text",
            "text": "请继续说明这个项目"
        }));
        let mixed_message = items[5].clone();

        let result = strip_presentation_records(&items);

        assert!(result.contains(&mixed_message));
    }

    #[test]
    fn recognizes_an_older_final_answer_and_a_new_commentary_message() {
        for phase in ["final_answer", "commentary"] {
            let mut items = completed_presentation();
            items[5]["phase"] = json!(phase);
            assert_eq!(
                strip_presentation_records(&items),
                vec![items[0].clone()],
                "phase={phase}"
            );
        }
    }
}

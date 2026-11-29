use std::{borrow::Cow, collections::BTreeSet};

use serde_json::{json, Value};

/// 上游不接受 `custom` 工具类型时的协议适配计划。
///
/// 只做线上形状转换：客户端仍然声明和接收 `custom` 工具，服务端在发往
/// 该上游前把 custom 工具/消息改写为等价的 function 形式，返回时再还原。
#[derive(Debug, Clone, Default)]
pub struct CustomToolCompat {
    names: BTreeSet<String>,
}

impl CustomToolCompat {
    pub fn from_payload(payload: &Value, input_items: &[Value]) -> Self {
        let mut names = BTreeSet::new();
        if let Some(tools) = payload.get("tools").and_then(Value::as_array) {
            for tool in tools {
                if tool.get("type").and_then(Value::as_str) == Some("custom") {
                    if let Some(name) = tool.get("name").and_then(Value::as_str) {
                        names.insert(name.to_string());
                    }
                }
            }
        }
        for item in input_items {
            if item.get("type").and_then(Value::as_str) == Some("custom_tool_call") {
                if let Some(name) = item.get("name").and_then(Value::as_str) {
                    names.insert(name.to_string());
                }
            }
        }
        Self { names }
    }

    pub fn is_active(&self) -> bool {
        !self.names.is_empty()
    }

    pub fn prepare_request<'a>(
        &self,
        payload: &Value,
        input_items: &'a [Value],
    ) -> CustomToolRequest<'a> {
        CustomToolRequest {
            input_items: self.translate_input_items(input_items),
            tools: payload
                .get("tools")
                .and_then(Value::as_array)
                .and_then(|tools| self.translate_tools(tools)),
            tool_choice: payload
                .get("tool_choice")
                .and_then(|tool_choice| self.translate_tool_choice(tool_choice)),
        }
    }

    pub fn translate_input_items<'a>(&self, input_items: &'a [Value]) -> Cow<'a, [Value]> {
        if !input_items.iter().any(needs_input_translation) {
            return Cow::Borrowed(input_items);
        }
        Cow::Owned(
            input_items
                .iter()
                .map(|item| translate_input_item(item).unwrap_or_else(|| item.clone()))
                .collect(),
        )
    }

    pub fn translate_tools(&self, tools: &[Value]) -> Option<Vec<Value>> {
        let mut changed = false;
        let translated = tools
            .iter()
            .map(|tool| match translate_tool(tool) {
                Some(tool) => {
                    changed = true;
                    tool
                }
                None => tool.clone(),
            })
            .collect::<Vec<_>>();
        changed.then_some(translated)
    }

    pub fn translate_tool_choice(&self, tool_choice: &Value) -> Option<Value> {
        let object = tool_choice.as_object()?;
        if object.get("type").and_then(Value::as_str) != Some("custom") {
            return None;
        }
        let name = object.get("name").and_then(Value::as_str)?;
        if !self.names.contains(name) {
            return None;
        }
        Some(json!({ "type": "function", "name": name }))
    }

    pub fn translate_response(&self, response: &mut Value) {
        if let Some(output) = response.get_mut("output").and_then(Value::as_array_mut) {
            for item in output {
                self.translate_output_item(item);
            }
        }
    }

    /// 把上游的 `function_call` 还原成客户端声明的 `custom_tool_call`。
    /// 返回是否发生了转换。
    pub fn translate_output_item(&self, item: &mut Value) -> bool {
        let Some(object) = item.as_object_mut() else {
            return false;
        };
        if object.get("type").and_then(Value::as_str) != Some("function_call") {
            return false;
        }
        let Some(name) = object
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return false;
        };
        if !self.names.contains(&name) {
            return false;
        }
        let input = object
            .get("arguments")
            .map(|arguments| {
                arguments
                    .as_str()
                    .map(extract_custom_input)
                    .unwrap_or_else(|| value_as_text(arguments))
            })
            .unwrap_or_default();
        object.insert(
            "type".to_string(),
            Value::String("custom_tool_call".to_string()),
        );
        object.remove("arguments");
        object.insert("input".to_string(), Value::String(input));
        true
    }
}

pub struct CustomToolRequest<'a> {
    pub input_items: Cow<'a, [Value]>,
    pub tools: Option<Vec<Value>>,
    pub tool_choice: Option<Value>,
}

/// 流式响应中记录哪些 item 已被改写，用于丢弃上游的 function arguments 事件。
pub struct CustomToolStreamState {
    compat: CustomToolCompat,
    translated_items: BTreeSet<String>,
    translated_indexes: BTreeSet<u64>,
}

impl CustomToolStreamState {
    pub fn new(compat: CustomToolCompat) -> Self {
        Self {
            compat,
            translated_items: BTreeSet::new(),
            translated_indexes: BTreeSet::new(),
        }
    }

    /// 返回 `true` 表示该 SSE 事件不应再发给客户端。
    pub fn rewrite_event(&mut self, value: &mut Value) -> bool {
        if let Some(output) = value
            .get_mut("response")
            .and_then(|response| response.get_mut("output"))
            .and_then(Value::as_array_mut)
        {
            for item in output {
                self.compat.translate_output_item(item);
            }
        }

        match value.get("type").and_then(Value::as_str) {
            Some("response.output_item.added") | Some("response.output_item.done") => {
                let translated = value
                    .get_mut("item")
                    .map(|item| self.compat.translate_output_item(item))
                    .unwrap_or(false);
                if translated {
                    self.remember(value);
                }
                false
            }
            Some("response.function_call_arguments.delta")
            | Some("response.function_call_arguments.done") => self.is_translated_event(value),
            _ => false,
        }
    }

    fn remember(&mut self, value: &Value) {
        if let Some(item_id) = value.get("item_id").and_then(Value::as_str) {
            self.translated_items.insert(item_id.to_string());
        }
        if let Some(index) = value.get("output_index").and_then(Value::as_u64) {
            self.translated_indexes.insert(index);
        }
        if let Some(item) = value.get("item") {
            for key in ["id", "call_id"] {
                if let Some(id) = item.get(key).and_then(Value::as_str) {
                    self.translated_items.insert(id.to_string());
                }
            }
        }
    }

    fn is_translated_event(&self, value: &Value) -> bool {
        if value
            .get("output_index")
            .and_then(Value::as_u64)
            .is_some_and(|index| self.translated_indexes.contains(&index))
        {
            return true;
        }
        ["item_id", "call_id"].iter().any(|key| {
            value
                .get(*key)
                .and_then(Value::as_str)
                .is_some_and(|id| self.translated_items.contains(id))
        })
    }
}

fn needs_input_translation(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("custom_tool_call") | Some("custom_tool_call_output")
    )
}

fn translate_input_item(item: &Value) -> Option<Value> {
    let object = item.as_object()?;
    match object.get("type").and_then(Value::as_str)? {
        "custom_tool_call" => {
            let call_id = object
                .get("call_id")
                .and_then(Value::as_str)
                .or_else(|| object.get("id").and_then(Value::as_str))?;
            let name = object.get("name").and_then(Value::as_str)?;
            let input = object.get("input").map(value_as_text).unwrap_or_default();
            Some(json!({
                "type": "function_call",
                "call_id": call_id,
                "name": name,
                "arguments": serde_json::to_string(&json!({ "input": input }))
                    .expect("serializing tool arguments cannot fail"),
            }))
        }
        "custom_tool_call_output" => {
            let call_id = object.get("call_id").and_then(Value::as_str)?;
            let output = object
                .get("output")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new()));
            Some(json!({
                "type": "function_call_output",
                "call_id": call_id,
                "output": output,
            }))
        }
        _ => None,
    }
}

fn translate_tool(tool: &Value) -> Option<Value> {
    if tool.get("type").and_then(Value::as_str) != Some("custom") {
        return None;
    }
    let name = tool.get("name").and_then(Value::as_str)?;
    let mut description = tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if !description.is_empty() {
        description.push_str("\n\n");
    }
    description.push_str(
        "Pass the complete raw tool input in the `input` string field. \
         Do not wrap it in Markdown fences or add other fields.",
    );
    Some(json!({
        "type": "function",
        "name": name,
        "description": description,
        "parameters": {
            "type": "object",
            "properties": {
                "input": {
                    "type": "string",
                    "description": "Complete raw input for this tool."
                }
            },
            "required": ["input"]
        }
    }))
}

fn value_as_text(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| {
        serde_json::to_string(value).expect("serializing a JSON value cannot fail")
    })
}

/// 上游可能没有严格遵守单参数 schema：优先取 `input`，其次取唯一字符串字段，
/// 完全解析不了时保留原始 arguments，避免把补丁内容丢掉。
fn extract_custom_input(arguments: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(arguments) else {
        return arguments.to_string();
    };
    match value {
        Value::Object(object) => {
            if let Some(input) = object.get("input") {
                return value_as_text(input);
            }
            if object.is_empty() {
                return String::new();
            }
            if object.len() == 1 {
                if let Some(input) = object.values().next() {
                    return value_as_text(input);
                }
            }
            arguments.to_string()
        }
        Value::String(text) => text,
        _ => arguments.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::{CustomToolCompat, CustomToolStreamState};

    fn compat() -> CustomToolCompat {
        CustomToolCompat::from_payload(
            &json!({
                "tools": [
                    {
                        "type": "custom",
                        "name": "apply_patch",
                        "description": "Apply a patch",
                        "format": { "type": "grammar", "syntax": "lark", "definition": "..." }
                    },
                    {
                        "type": "function",
                        "name": "read_file",
                        "parameters": { "type": "object" }
                    }
                ],
                "tool_choice": { "type": "custom", "name": "apply_patch" }
            }),
            &[],
        )
    }

    #[test]
    fn converts_custom_tools_and_history_to_function_shape() {
        let compat = compat();
        let payload = json!({
            "tools": [
                { "type": "custom", "name": "apply_patch", "description": "Apply a patch" },
                { "type": "function", "name": "read_file", "parameters": { "type": "object" } }
            ],
            "tool_choice": { "type": "custom", "name": "apply_patch" }
        });
        let items = vec![
            json!({
                "type": "custom_tool_call",
                "id": "ctc_1",
                "call_id": "call_1",
                "name": "apply_patch",
                "input": "*** Begin Patch"
            }),
            json!({
                "type": "custom_tool_call_output",
                "call_id": "call_1",
                "output": "Success"
            }),
            json!({ "role": "user", "content": "continue" }),
        ];

        let request = compat.prepare_request(&payload, &items);
        let tools = request.tools.expect("converted tools");
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["name"], "apply_patch");
        assert_eq!(
            tools[0]["parameters"]["properties"]["input"]["type"],
            "string"
        );
        assert_eq!(tools[0]["parameters"]["required"], json!(["input"]));
        assert_eq!(tools[1]["type"], "function");
        assert_eq!(tools[1]["name"], "read_file");
        assert_eq!(
            request.tool_choice.expect("converted tool choice"),
            json!({ "type": "function", "name": "apply_patch" })
        );

        let input = request.input_items;
        assert_eq!(input[0]["type"], "function_call");
        assert_eq!(input[0]["call_id"], "call_1");
        assert_eq!(input[0]["name"], "apply_patch");
        assert!(input[0].get("id").is_none());
        let arguments: Value = serde_json::from_str(
            input[0]["arguments"]
                .as_str()
                .expect("function arguments string"),
        )
        .expect("arguments json");
        assert_eq!(arguments, json!({ "input": "*** Begin Patch" }));
        assert_eq!(input[1]["type"], "function_call_output");
        assert_eq!(input[1]["call_id"], "call_1");
        assert_eq!(input[1]["output"], "Success");
        assert_eq!(input[2]["role"], "user");
    }

    #[test]
    fn restores_function_calls_to_custom_tool_calls() {
        let compat = compat();
        let mut response = json!({
            "output": [
                {
                    "type": "function_call",
                    "id": "fc_1",
                    "call_id": "call_1",
                    "name": "apply_patch",
                    "arguments": "{\"input\":\"*** Begin Patch\"}"
                },
                {
                    "type": "function_call",
                    "call_id": "call_2",
                    "name": "read_file",
                    "arguments": "{\"path\":\"a.txt\"}"
                }
            ]
        });

        compat.translate_response(&mut response);

        assert_eq!(response["output"][0]["type"], "custom_tool_call");
        assert_eq!(response["output"][0]["input"], "*** Begin Patch");
        assert_eq!(response["output"][0]["id"], "fc_1");
        assert!(response["output"][0].get("arguments").is_none());
        assert_eq!(response["output"][1]["type"], "function_call");
        assert_eq!(response["output"][1]["arguments"], "{\"path\":\"a.txt\"}");
    }

    #[test]
    fn keeps_raw_arguments_when_the_upstream_ignores_the_schema() {
        let compat = compat();
        let mut response = json!({
            "output": [{
                "type": "function_call",
                "call_id": "call_1",
                "name": "apply_patch",
                "arguments": "*** Begin Patch\n*** End Patch"
            }]
        });

        compat.translate_response(&mut response);

        assert_eq!(response["output"][0]["type"], "custom_tool_call");
        assert_eq!(
            response["output"][0]["input"],
            "*** Begin Patch\n*** End Patch"
        );
    }

    #[test]
    fn rewrites_streaming_items_and_drops_function_argument_events() {
        let mut state = CustomToolStreamState::new(compat());
        let mut added = json!({
            "type": "response.output_item.added",
            "item_id": "item_1",
            "output_index": 0,
            "item": {
                "type": "function_call",
                "id": "item_1",
                "call_id": "call_1",
                "name": "apply_patch",
                "arguments": ""
            }
        });
        assert!(!state.rewrite_event(&mut added));
        assert_eq!(added["item"]["type"], "custom_tool_call");
        assert_eq!(added["item"]["input"], "");

        let mut delta = json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "item_1",
            "output_index": 0,
            "delta": "{\"input\":\"*** Begin"
        });
        assert!(state.rewrite_event(&mut delta));

        let mut done = json!({
            "type": "response.function_call_arguments.done",
            "item_id": "item_1",
            "output_index": 0,
            "name": "apply_patch",
            "arguments": "{\"input\":\"*** Begin Patch\"}"
        });
        assert!(state.rewrite_event(&mut done));

        let mut item_done = json!({
            "type": "response.output_item.done",
            "item_id": "item_1",
            "output_index": 0,
            "item": {
                "type": "function_call",
                "id": "item_1",
                "call_id": "call_1",
                "name": "apply_patch",
                "arguments": "{\"input\":\"*** Begin Patch\"}"
            }
        });
        assert!(!state.rewrite_event(&mut item_done));
        assert_eq!(item_done["item"]["type"], "custom_tool_call");
        assert_eq!(item_done["item"]["input"], "*** Begin Patch");

        let mut completed = json!({
            "type": "response.completed",
            "response": {
                "output": [{
                    "type": "function_call",
                    "id": "item_1",
                    "call_id": "call_1",
                    "name": "apply_patch",
                    "arguments": "{\"input\":\"*** Begin Patch\"}"
                }]
            }
        });
        assert!(!state.rewrite_event(&mut completed));
        assert_eq!(
            completed["response"]["output"][0]["type"],
            "custom_tool_call"
        );
        assert_eq!(
            completed["response"]["output"][0]["input"],
            "*** Begin Patch"
        );
    }

    #[test]
    fn leaves_regular_function_calls_untouched() {
        let mut state = CustomToolStreamState::new(compat());
        let mut delta = json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "item_2",
            "output_index": 1,
            "delta": "{\"path\":\"a.txt\"}"
        });
        assert!(!state.rewrite_event(&mut delta));

        let mut item = json!({
            "type": "function_call",
            "id": "item_2",
            "call_id": "call_2",
            "name": "read_file",
            "arguments": "{\"path\":\"a.txt\"}"
        });
        assert!(!state.compat.translate_output_item(&mut item));
        assert_eq!(item["type"], "function_call");
        assert_eq!(item["arguments"], "{\"path\":\"a.txt\"}");
    }

    #[test]
    fn stays_inactive_without_custom_tools() {
        let compat = CustomToolCompat::from_payload(
            &json!({
                "tools": [{ "type": "function", "name": "read_file" }]
            }),
            &[json!({ "type": "function_call", "name": "read_file" })],
        );

        assert!(!compat.is_active());
    }
}

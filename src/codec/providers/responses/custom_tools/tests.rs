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

#[test]
fn activates_for_output_only_custom_tool_continuations() {
    let items = vec![json!({
        "type": "custom_tool_call_output",
        "call_id": "call_patch",
        "output": "Success"
    })];
    let compat = CustomToolCompat::from_payload(&json!({}), &items);

    assert!(compat.is_active());
    let request = compat.prepare_request(&json!({}), &items);
    assert_eq!(request.input_items[0]["type"], "function_call_output");
    assert_eq!(request.input_items[0]["call_id"], "call_patch");
    assert_eq!(request.input_items[0]["output"], "Success");
    assert!(request.tools.is_none());
}

#[test]
fn restores_custom_calls_after_output_only_names_are_seeded() {
    let items = vec![json!({
        "type": "custom_tool_call_output",
        "call_id": "call_patch",
        "output": "Success"
    })];
    let mut compat = CustomToolCompat::from_payload(&json!({}), &items);
    compat.seed_names(["apply_patch".to_string()]);

    let mut response = json!({
        "output": [{
            "type": "function_call",
            "call_id": "call_next",
            "name": "apply_patch",
            "arguments": "{\"input\":\"*** Begin Patch\"}"
        }]
    });
    compat.translate_response(&mut response);

    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(response["output"][0]["input"], "*** Begin Patch");
}

#[test]
fn translates_custom_tool_choice_without_known_names() {
    let items = vec![json!({
        "type": "custom_tool_call_output",
        "call_id": "call_patch",
        "output": "Success"
    })];
    let compat = CustomToolCompat::from_payload(&json!({}), &items);

    assert_eq!(
        compat.translate_tool_choice(&json!({
            "type": "custom",
            "name": "apply_patch"
        })),
        Some(json!({ "type": "function", "name": "apply_patch" }))
    );
}

use super::*;

#[tokio::test]
async fn retries_output_only_custom_tools_after_item_references() {
    let (upstream, captured) = spawn_output_only_custom_tool_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;

    let first = create_response(
        State(state.clone()),
        auth.access.clone(),
        V1Json(json!({
            "model": "gpt-4.1",
            "store": false,
            "input": "hello",
            "tools": [{
                "type": "custom",
                "name": "apply_patch",
                "description": "Apply a patch",
                "format": { "type": "grammar", "syntax": "lark", "definition": "start: /.+/" }
            }]
        })),
    )
    .await
    .expect("prime custom tool names");
    let first = response_json(first).await;
    assert_eq!(first["output"][0]["content"][0]["text"], "ready");

    let response = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "store": false,
            "input": [
                { "type": "item_reference", "id": "ref_previous" },
                {
                    "type": "custom_tool_call_output",
                    "call_id": "call_patch",
                    "output": "Success"
                }
            ]
        })),
    )
    .await
    .expect("retry output-only custom tool after stripping references");
    let response = response_json(response).await;

    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(response["output"][0]["call_id"], "call_next");
    assert_eq!(
        response["output"][0]["input"],
        "*** Begin Patch\n*** End Patch"
    );

    let captured = captured.lock().expect("captured requests");
    assert_eq!(captured.len(), 4);
    assert_eq!(captured[0]["tools"][0]["type"], "custom");
    assert_eq!(captured[1]["input"][0]["type"], "item_reference");
    assert_eq!(captured[1]["input"][1]["type"], "custom_tool_call_output");
    assert_eq!(captured[2]["input"][0]["type"], "custom_tool_call_output");
    assert_eq!(captured[3]["input"][0]["type"], "function_call_output");
    assert_eq!(captured[3]["input"][0]["call_id"], "call_patch");
    assert_eq!(captured[3]["input"][0]["output"], "Success");
}

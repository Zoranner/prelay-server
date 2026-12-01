use super::*;

#[tokio::test]
async fn forwards_responses_request_to_chat_completions_upstream() {
    let upstream = spawn_chat_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider(
        "deepseek-chat",
        "openai_compatible",
        &upstream,
        "sk-upstream",
    )
    .await
    .expect("create provider");
    let auth =
        create_test_endpoint_auth(&state.storage, &provider, "deepseek-chat", "deepseek-chat")
            .await;

    let response = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "deepseek-chat",
            "input": "hello"
        })),
    )
    .await
    .expect("create response");

    let response = response_json(response).await;

    assert_eq!(response["object"], "response");
    assert_eq!(response["model"], "deepseek-chat");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "upstream hello"
    );
    assert_eq!(response["usage"]["input_tokens"], 3);
    assert_eq!(response["usage"]["output_tokens"], 4);
}

#[tokio::test]
async fn forwards_responses_request_to_native_upstream() {
    let upstream = spawn_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;

    let response = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "input": "hello"
        })),
    )
    .await
    .expect("create response");
    let response = response_json(response).await;

    let response_id = response["id"].as_str().expect("response id");
    assert!(response_id.starts_with("resp_"));
    assert_ne!(response_id, "resp_native");
    assert_eq!(response["object"], "response");
    assert_eq!(response["model"], "gpt-4.1");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "native response"
    );
}

#[tokio::test]
async fn retries_with_translation_after_a_custom_tool_400() {
    let (upstream, captured) = spawn_custom_tool_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let identity_id = auth.access.0.identity_id.clone();

    let response = create_response(
        State(state.clone()),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "store": false,
            "input": [
                { "role": "user", "content": "patch" },
                {
                    "type": "custom_tool_call",
                    "id": "ctc_previous",
                    "call_id": "call_previous",
                    "name": "apply_patch",
                    "input": "*** Begin Patch\n*** End Patch"
                },
                {
                    "type": "custom_tool_call_output",
                    "call_id": "call_previous",
                    "output": "Success"
                }
            ],
            "tools": [
                {
                    "type": "custom",
                    "name": "apply_patch",
                    "description": "Apply a patch",
                    "format": { "type": "grammar", "syntax": "lark", "definition": "start: /.+/" }
                },
                {
                    "type": "function",
                    "name": "read_file",
                    "parameters": {
                        "type": "object",
                        "properties": { "path": { "type": "string" } }
                    }
                }
            ],
            "tool_choice": { "type": "custom", "name": "apply_patch" }
        })),
    )
    .await
    .expect("create response");
    let response = response_json(response).await;

    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(
        response["output"][0]["input"],
        "*** Begin Patch\n*** End Patch"
    );
    assert!(response["output"][0].get("arguments").is_none());

    {
        let captured = captured.lock().expect("captured requests");
        assert_eq!(captured.len(), 2);
        let native = &captured[0];
        assert_eq!(native["tools"][0]["type"], "custom");
        assert_eq!(native["input"][1]["type"], "custom_tool_call");
        let request = &captured[1];
        assert_eq!(request["tools"][0]["type"], "function");
        assert_eq!(request["tools"][0]["name"], "apply_patch");
        assert!(request["tools"][0].get("format").is_none());
        assert_eq!(request["tools"][1]["type"], "function");
        assert_eq!(
            request["tool_choice"],
            json!({ "type": "function", "name": "apply_patch" })
        );
        assert_eq!(request["input"][0]["role"], "user");
        assert_eq!(request["input"][1]["type"], "function_call");
        assert_eq!(request["input"][1]["call_id"], "call_previous");
        let arguments: serde_json::Value = serde_json::from_str(
            request["input"][1]["arguments"]
                .as_str()
                .expect("function arguments"),
        )
        .expect("arguments json");
        assert_eq!(
            arguments,
            json!({ "input": "*** Begin Patch\n*** End Patch" })
        );
        assert_eq!(request["input"][2]["type"], "function_call_output");
        assert_eq!(request["input"][2]["call_id"], "call_previous");
    }

    let activities = state
        .storage
        .list_activities(&identity_id, 10)
        .await
        .expect("load activities");
    assert_eq!(activities.len(), 1);
    assert_eq!(activities[0].status, "success");
}

#[tokio::test]
async fn caches_translation_after_a_custom_tool_400() {
    let (upstream, captured) = spawn_custom_tool_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let payload = json!({
        "model": "gpt-4.1",
        "store": false,
        "input": "patch",
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Apply a patch"
        }]
    });

    create_response(
        State(state.clone()),
        auth.access.clone(),
        V1Json(payload.clone()),
    )
    .await
    .expect("first request detects the dialect");
    create_response(State(state), auth.access, V1Json(payload))
        .await
        .expect("second request uses the cached translation");

    let captured = captured.lock().expect("captured requests");
    assert_eq!(captured.len(), 3);
    assert_eq!(captured[0]["tools"][0]["type"], "custom");
    assert_eq!(captured[1]["tools"][0]["type"], "function");
    assert_eq!(captured[2]["tools"][0]["type"], "function");
}

#[tokio::test]
async fn retry_failure_does_not_poison_the_compat_cache() {
    let (upstream, captured) = spawn_always_rejected_custom_tool_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let payload = json!({
        "model": "gpt-4.1",
        "store": false,
        "input": [
            { "role": "user", "content": "patch" },
            { "type": "item_reference", "id": "ref_1" }
        ],
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Apply a patch"
        }]
    });

    assert!(create_response(
        State(state.clone()),
        auth.access.clone(),
        V1Json(payload.clone())
    )
    .await
    .is_err());
    assert!(create_response(State(state), auth.access, V1Json(payload))
        .await
        .is_err());

    let captured = captured.lock().expect("captured requests");
    assert_eq!(captured.len(), 4);
    assert_eq!(captured[0]["tools"][0]["type"], "custom");
    assert_eq!(captured[1]["tools"][0]["type"], "function");
    assert_eq!(captured[2]["tools"][0]["type"], "custom");
    assert_eq!(captured[3]["tools"][0]["type"], "function");
}

#[tokio::test]
async fn retries_without_item_references_after_a_stored_response_400() {
    let (upstream, captured) = spawn_item_reference_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;

    let response = create_response(
        State(state),
        auth.access,
        V1Json(json!({
            "model": "gpt-4.1",
            "store": false,
            "input": [
                { "role": "user", "content": "hello" },
                { "type": "item_reference", "id": "ref_previous" }
            ]
        })),
    )
    .await
    .expect("retry without item references");
    let response = response_json(response).await;

    assert_eq!(response["output"][0]["content"][0]["text"], "continued");

    let captured = captured.lock().expect("captured requests");
    assert_eq!(captured.len(), 2);
}

#[tokio::test]
async fn falls_over_after_a_failed_compat_retry() {
    let (primary_upstream, primary_captured) =
        spawn_always_rejected_custom_tool_native_responses_upstream().await;
    let backup_upstream = spawn_native_responses_upstream().await;
    let state = crate::test_support::test_state().await;
    let primary = test_provider("gpt-4.1", "openai", &primary_upstream, "sk-primary")
        .await
        .expect("create primary provider");
    let backup = test_provider("gpt-4.1", "openai", &backup_upstream, "sk-backup")
        .await
        .expect("create backup provider");
    let auth = create_test_endpoint_auth_with_candidates(
        &state.storage,
        &[primary, backup],
        "gpt-4.1",
        "gpt-4.1",
    )
    .await;

    let response = create_response(
        State(state.clone()),
        auth.access.clone(),
        V1Json(json!({
            "model": "gpt-4.1",
            "store": false,
            "input": "hello",
            "tools": [{
                "type": "custom",
                "name": "apply_patch",
                "description": "Apply a patch"
            }]
        })),
    )
    .await
    .expect("fall back to the native candidate");
    let response = response_json(response).await;
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "native response"
    );

    {
        let primary_captured = primary_captured.lock().expect("captured requests");
        assert_eq!(primary_captured.len(), 2);
        assert_eq!(primary_captured[0]["tools"][0]["type"], "custom");
        assert_eq!(primary_captured[1]["tools"][0]["type"], "function");
    }

    let activities = state
        .storage
        .list_activities(&auth.access.0.identity_id, 10)
        .await
        .expect("load activities");
    assert_eq!(activities.len(), 2);
    assert_eq!(
        activities
            .iter()
            .filter(|activity| activity.status == "failed")
            .count(),
        1
    );
    assert_eq!(
        activities
            .iter()
            .filter(|activity| activity.status == "success")
            .count(),
        1
    );
}

#[tokio::test]
async fn invalid_json_after_compat_retry_does_not_poison_the_cache() {
    let (upstream, captured) =
        spawn_invalid_custom_tool_native_responses_upstream("not-json", "application/json").await;
    let state = crate::test_support::test_state().await;
    let provider = test_provider("gpt-4.1", "openai", &upstream, "sk-upstream")
        .await
        .expect("create provider");
    let auth = create_test_endpoint_auth(&state.storage, &provider, "gpt-4.1", "gpt-4.1").await;
    let payload = json!({
        "model": "gpt-4.1",
        "store": false,
        "input": "hello",
        "tools": [{ "type": "custom", "name": "apply_patch", "description": "Apply a patch" }]
    });

    assert!(create_response(
        State(state.clone()),
        auth.access.clone(),
        V1Json(payload.clone())
    )
    .await
    .is_err());
    assert!(create_response(State(state), auth.access, V1Json(payload))
        .await
        .is_err());

    let captured = captured.lock().expect("captured requests");
    assert_eq!(captured.len(), 4);
    assert_eq!(captured[0]["tools"][0]["type"], "custom");
    assert_eq!(captured[1]["tools"][0]["type"], "function");
    assert_eq!(captured[2]["tools"][0]["type"], "custom");
    assert_eq!(captured[3]["tools"][0]["type"], "function");
}

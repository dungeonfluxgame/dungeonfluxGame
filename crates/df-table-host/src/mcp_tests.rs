use std::collections::BTreeMap;

use df_playground::controls::Controls;

use crate::mcp::{
    DeleteAction, MAX_CUSTOM_TOGGLES, MAX_TOGGLE_CATEGORY_LEN, MAX_TOGGLE_DESC_LEN,
    MAX_TOGGLE_KEY_LEN, RuntimeLogBuffer, ToggleError, ToggleRegistry,
};

#[test]
fn runtime_log_buffer_enforces_bound_and_filters() {
    let buffer = RuntimeLogBuffer::new(3);
    for idx in 1..=5 {
        buffer.record(
            if idx % 2 == 0 { "warn" } else { "info" },
            if idx <= 3 { "HOST" } else { "MCP_TOGGLE" },
            format!("event_{idx}"),
            BTreeMap::from([("seq".to_owned(), idx.to_string())]),
        );
    }
    assert_eq!(buffer.capacity(), 3);
    assert_eq!(buffer.len(), 3);

    let all = buffer.query(None, None, Some(10));
    let messages: Vec<&str> = all.iter().map(|entry| entry.message.as_str()).collect();
    assert_eq!(messages, vec!["event_3", "event_4", "event_5"]);

    let filtered = buffer.query(Some("mcp_toggle"), Some("WARN"), Some(5));
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].message, "event_4");
    assert_eq!(filtered[0].fields.get("seq").map(String::as_str), Some("4"));
}

#[test]
fn toggle_registry_unit_crud_and_errors() {
    let registry = ToggleRegistry::with_builtin_defaults(&Controls::default(), true);
    assert!(
        registry
            .list(None)
            .iter()
            .any(|t| t.key == "audio.tts_on" && t.built_in)
    );

    let created = registry
        .create(
            "custom.debug_overlay".to_owned(),
            true,
            "custom".to_owned(),
            "Debug overlay for testing".to_owned(),
        )
        .expect("creates custom toggle");
    assert!(!created.built_in);
    assert!(created.enabled);

    assert_eq!(
        registry.create(
            "custom.debug_overlay".to_owned(),
            false,
            "custom".to_owned(),
            "Duplicate".to_owned(),
        ),
        Err(ToggleError::DuplicateKey {
            key: "custom.debug_overlay".to_owned()
        })
    );

    let updated = registry
        .update(
            "custom.debug_overlay",
            Some(false),
            Some("Updated description".to_owned()),
        )
        .expect("updates custom toggle");
    assert!(!updated.enabled);
    assert_eq!(updated.description, "Updated description");

    let deleted = registry
        .delete("custom.debug_overlay")
        .expect("deletes custom toggle");
    assert_eq!(deleted.action, DeleteAction::Deleted);
    assert!(!deleted.built_in);
    assert!(matches!(
        registry.get("custom.debug_overlay"),
        Err(ToggleError::NotFound { .. })
    ));

    // Built-in toggle delete resets to default instead of removing.
    let _ = registry
        .update("audio.tts_on", Some(true), None)
        .expect("enables built-in toggle");
    let reset = registry
        .delete("audio.tts_on")
        .expect("resets built-in toggle");
    assert_eq!(reset.action, DeleteAction::ResetToDefault);
    assert!(reset.built_in);
    assert_eq!(reset.toggle.as_ref().map(|t| t.enabled), Some(false));
}

#[test]
fn toggle_registry_enforces_field_length_and_custom_capacity_limits() {
    let registry = ToggleRegistry::with_builtin_defaults(&Controls::default(), true);

    assert_eq!(
        registry.create(
            "k".repeat(MAX_TOGGLE_KEY_LEN + 1),
            true,
            "custom".to_owned(),
            "desc".to_owned(),
        ),
        Err(ToggleError::KeyTooLong {
            max_len: MAX_TOGGLE_KEY_LEN,
        })
    );
    assert_eq!(
        registry.create(
            "custom.valid_key".to_owned(),
            true,
            "c".repeat(MAX_TOGGLE_CATEGORY_LEN + 1),
            "desc".to_owned(),
        ),
        Err(ToggleError::CategoryTooLong {
            max_len: MAX_TOGGLE_CATEGORY_LEN,
        })
    );
    assert_eq!(
        registry.create(
            "custom.valid_key".to_owned(),
            true,
            "custom".to_owned(),
            "d".repeat(MAX_TOGGLE_DESC_LEN + 1),
        ),
        Err(ToggleError::DescriptionTooLong {
            max_len: MAX_TOGGLE_DESC_LEN,
        })
    );

    // Fill to MAX_CUSTOM_TOGGLES, verify the next create is rejected, and deleting frees a slot.
    for idx in 0..MAX_CUSTOM_TOGGLES {
        registry
            .create(
                format!("custom.toggle_{idx}"),
                false,
                "custom".to_owned(),
                "bounded".to_owned(),
            )
            .expect("within custom toggle cap");
    }
    assert_eq!(
        registry.create(
            "custom.overflow".to_owned(),
            false,
            "custom".to_owned(),
            "overflow".to_owned(),
        ),
        Err(ToggleError::TooManyCustomToggles {
            max: MAX_CUSTOM_TOGGLES,
        })
    );
    assert_eq!(
        registry.update(
            "custom.toggle_0",
            None,
            Some("d".repeat(MAX_TOGGLE_DESC_LEN + 1)),
        ),
        Err(ToggleError::DescriptionTooLong {
            max_len: MAX_TOGGLE_DESC_LEN,
        })
    );

    registry.delete("custom.toggle_0").expect("deletes toggle");
    registry
        .create(
            "custom.replacement".to_owned(),
            true,
            "custom".to_owned(),
            "fits again".to_owned(),
        )
        .expect("slot freed after delete");
}

#[cfg(feature = "dev-surfaces")]
mod router_tests {
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    use crate::client::post_json;
    use crate::mcp::{MAX_RUNTIME_LOG_ENTRIES, MCP_PATH};
    use crate::observe::EventLevel;
    use crate::test_support::{Running, STARTER_FILES, start};

    async fn call_mcp(running: &Running, payload: Value) -> (StatusCode, Value) {
        let response = post_json(running.port, MCP_PATH, &payload.to_string())
            .await
            .expect("MCP HTTP request succeeds");
        let parsed = if response.body.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&response.body).expect("MCP response is valid JSON")
        };
        (response.status, parsed)
    }

    async fn call_tool(running: &Running, id: u64, name: &str, arguments: Value) -> Value {
        let (status, body) = call_mcp(
            running,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": arguments
                }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["jsonrpc"], "2.0");
        assert_eq!(body["id"], id);
        body["result"].clone()
    }

    #[tokio::test]
    async fn mcp_initialize_notification_and_tools_list() {
        let running = start(&STARTER_FILES).await;

        let (status, init) = call_mcp(
            &running,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "test-client", "version": "0.1.0" }
                }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(init["jsonrpc"], "2.0");
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init["result"]["serverInfo"]["name"], "df-table-host-mcp");

        let (notif_status, _) = call_mcp(
            &running,
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
        )
        .await;
        assert_eq!(notif_status, StatusCode::ACCEPTED);

        let (list_status, listed) = call_mcp(
            &running,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }),
        )
        .await;
        assert_eq!(list_status, StatusCode::OK);
        let tools = listed["result"]["tools"]
            .as_array()
            .expect("tools array present");
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        for required in [
            "toggle_list",
            "toggle_get",
            "toggle_create",
            "toggle_update",
            "toggle_delete",
            "logs_query",
        ] {
            assert!(
                names.contains(&required),
                "tools/list must expose {required}, got {names:?}"
            );
        }

        // Unknown method returns JSON-RPC -32601.
        let (err_status, unknown) = call_mcp(
            &running,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "nonexistent/method"
            }),
        )
        .await;
        assert_eq!(err_status, StatusCode::OK);
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn mcp_toggle_full_crud_lifecycle_and_error_handling() {
        let running = start(&STARTER_FILES).await;

        // 1. Create custom toggle.
        let created = call_tool(
            &running,
            10,
            "toggle_create",
            json!({
                "key": "custom.cinematic_fog",
                "enabled": true,
                "category": "visual",
                "description": "Enable atmospheric fog pass"
            }),
        )
        .await;
        assert_eq!(created["isError"], false);
        assert_eq!(
            created["structuredContent"]["toggle"]["key"],
            "custom.cinematic_fog"
        );
        assert_eq!(created["structuredContent"]["toggle"]["enabled"], true);
        assert_eq!(created["structuredContent"]["toggle"]["built_in"], false);

        // Duplicate create is rejected with typed error.
        let dup = call_tool(
            &running,
            11,
            "toggle_create",
            json!({
                "key": "custom.cinematic_fog",
                "enabled": false,
                "category": "visual",
                "description": "Duplicate attempt"
            }),
        )
        .await;
        assert_eq!(dup["isError"], true);
        assert_eq!(dup["structuredContent"]["error"], "duplicate_toggle");

        // 2. Get created toggle.
        let fetched = call_tool(
            &running,
            12,
            "toggle_get",
            json!({ "key": "custom.cinematic_fog" }),
        )
        .await;
        assert_eq!(fetched["isError"], false);
        assert_eq!(fetched["structuredContent"]["toggle"]["enabled"], true);
        assert_eq!(fetched["structuredContent"]["toggle"]["category"], "visual");

        // Missing get returns toggle_not_found.
        let missing_get = call_tool(
            &running,
            13,
            "toggle_get",
            json!({ "key": "does.not.exist" }),
        )
        .await;
        assert_eq!(missing_get["isError"], true);
        assert_eq!(
            missing_get["structuredContent"]["error"],
            "toggle_not_found"
        );

        // 3. Update custom toggle.
        let updated = call_tool(
            &running,
            14,
            "toggle_update",
            json!({
                "key": "custom.cinematic_fog",
                "enabled": false,
                "description": "Fog disabled for clarity"
            }),
        )
        .await;
        assert_eq!(updated["isError"], false);
        assert_eq!(updated["structuredContent"]["toggle"]["enabled"], false);
        assert_eq!(
            updated["structuredContent"]["toggle"]["description"],
            "Fog disabled for clarity"
        );

        // 4. List toggles and verify custom toggle appears under its category.
        let listed = call_tool(&running, 15, "toggle_list", json!({ "category": "visual" })).await;
        assert_eq!(listed["isError"], false);
        assert_eq!(listed["structuredContent"]["count"], 1);
        assert_eq!(
            listed["structuredContent"]["toggles"][0]["key"],
            "custom.cinematic_fog"
        );

        // 5. Delete custom toggle.
        let deleted = call_tool(
            &running,
            16,
            "toggle_delete",
            json!({ "key": "custom.cinematic_fog" }),
        )
        .await;
        assert_eq!(deleted["isError"], false);
        assert_eq!(deleted["structuredContent"]["action"], "deleted");

        // Deleting again returns toggle_not_found.
        let missing_delete = call_tool(
            &running,
            17,
            "toggle_delete",
            json!({ "key": "custom.cinematic_fog" }),
        )
        .await;
        assert_eq!(missing_delete["isError"], true);
        assert_eq!(
            missing_delete["structuredContent"]["error"],
            "toggle_not_found"
        );
    }

    #[tokio::test]
    async fn mcp_builtin_toggle_syncs_live_state_and_emits_structured_logs() {
        let running = start(&STARTER_FILES).await;

        assert!(!running.state.playground().snapshot().controls.tts_on);
        assert_eq!(running.state.sink().level(), EventLevel::Verbose);

        // Enable built-in audio.tts_on via MCP.
        let tts_updated = call_tool(
            &running,
            20,
            "toggle_update",
            json!({
                "key": "audio.tts_on",
                "enabled": true
            }),
        )
        .await;
        assert_eq!(tts_updated["isError"], false);
        assert_eq!(tts_updated["structuredContent"]["toggle"]["enabled"], true);
        assert!(running.state.playground().snapshot().controls.tts_on);

        // Flip tabletop.verbose_events to false and confirm live EventSink level syncs.
        let verbose_updated = call_tool(
            &running,
            21,
            "toggle_update",
            json!({
                "key": "tabletop.verbose_events",
                "enabled": false
            }),
        )
        .await;
        assert_eq!(verbose_updated["isError"], false);
        assert_eq!(running.state.sink().level(), EventLevel::Always);

        // Reset built-in audio.tts_on via toggle_delete and confirm live state resets to default.
        let reset = call_tool(
            &running,
            22,
            "toggle_delete",
            json!({ "key": "audio.tts_on" }),
        )
        .await;
        assert_eq!(reset["isError"], false);
        assert_eq!(reset["structuredContent"]["action"], "reset_to_default");
        assert!(!running.state.playground().snapshot().controls.tts_on);

        // Query live structured logs via MCP logs_query.
        let logs = call_tool(
            &running,
            23,
            "logs_query",
            json!({
                "subsystem": "MCP_TOGGLE",
                "level": "info",
                "limit": 20
            }),
        )
        .await;
        assert_eq!(logs["isError"], false);
        assert_eq!(
            logs["structuredContent"]["capacity"],
            MAX_RUNTIME_LOG_ENTRIES
        );
        let entries = logs["structuredContent"]["entries"]
            .as_array()
            .expect("entries array");
        assert!(
            entries.iter().any(|entry| {
                entry["subsystem"] == "MCP_TOGGLE"
                    && entry["message"] == "toggle_updated"
                    && entry["fields"]["key"] == "audio.tts_on"
                    && entry["fields"]["enabled"] == "true"
            }),
            "expected audio.tts_on toggle_updated entry in logs_query, got {entries:?}"
        );
        assert!(
            entries.iter().any(|entry| {
                entry["subsystem"] == "MCP_TOGGLE"
                    && entry["message"] == "toggle_reset"
                    && entry["fields"]["key"] == "audio.tts_on"
            }),
            "expected audio.tts_on toggle_reset entry in logs_query, got {entries:?}"
        );

        // Confirm HTTP middleware also recorded mcp_served entries.
        let http_logs = call_tool(
            &running,
            24,
            "logs_query",
            json!({
                "subsystem": "HTTP",
                "limit": 20
            }),
        )
        .await;
        let http_entries = http_logs["structuredContent"]["entries"]
            .as_array()
            .expect("http entries array");
        assert!(
            http_entries.iter().any(|entry| {
                entry["subsystem"] == "HTTP"
                    && entry["message"] == "mcp_served"
                    && entry["fields"]["route"] == MCP_PATH
            }),
            "expected HTTP mcp_served entry in logs_query, got {http_entries:?}"
        );
    }
}

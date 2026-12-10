use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::catalog::LevelCatalog;
use crate::catalog_tests::catalog_directory;
use crate::hand::seats::OpenSeats;
use crate::mcp::{LogSink, MAX_LOG_ENTRIES, MCP_PATH};
use crate::routes::{BattleHost, BattleSettings};
use crate::serve::dev_server_router;

const ENCOUNTER: &str = r#"return {
    { id = "hero", name = "Hero", side = "heroes", col = 0, row = 0 },
    { id = "goblin", name = "Goblin", side = "enemies", col = 6, row = 0 },
}"#;

const TURNS: &str = r#"local turns = {}
local index = {}
function turns.start(encounter)
    local order = {}
    for _, spec in ipairs(encounter) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec.id, name = spec.name, side = spec.side,
            kind = spec.id, size = "medium" })
        ecs.set(entity, "Position", { col = spec.col, row = spec.row })
        ecs.set(entity, "Health", { hp = 7, max = 7, temp = 0 })
        index[spec.id] = entity
        order[#order + 1] = spec.id
    end
    ecs.set_resource("battle.turn", { round = 1, order = order, index = 1, active = "hero" })
    ecs.set_resource("battle.state", { phase = "running" })
end
function turns.tick()
    local turn = ecs.get_resource("battle.turn")
    turn.active = turn.active == "hero" and "goblin" or "hero"
    ecs.set_resource("battle.turn", turn)
end
return turns"#;

const LEVEL: &str = "aaaaaaaa";

fn write_file(directory: &Path, file: &str, text: &str) {
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
    std::fs::write(path, text).expect("write file");
}

async fn start_mcp_server() -> (Arc<BattleHost>, SocketAddr, [tempfile::TempDir; 3]) {
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("temp package dir");
    let assets = tempfile::tempdir().expect("temp assets dir");
    write_file(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write_file(assets.path(), "scripts/turns.lua", TURNS);
    let catalog = LevelCatalog::load(levels.path()).expect("catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 42,
        tick: Duration::from_secs(60),
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let host = Arc::new(BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        Arc::new(OpenSeats),
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("local addr");
    let router = dev_server_router(Arc::clone(&host));
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (host, address, [levels, package, assets])
}

async fn post_mcp(address: SocketAddr, body: &Value) -> (u16, Vec<u8>) {
    let payload = serde_json::to_vec(body).expect("serialize request");
    let mut stream = TcpStream::connect(address).await.expect("connect");
    let header = format!(
        "POST {MCP_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(header.as_bytes()).await.expect("write");
    stream.write_all(&payload).await.expect("write payload");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("header separator");
    let head = String::from_utf8_lossy(&response[..split]);
    let status = head[9..12].parse().expect("status code");
    (status, response[split + 4..].to_vec())
}

async fn mcp_rpc(address: SocketAddr, body: &Value) -> Value {
    let (status, bytes) = post_mcp(address, body).await;
    assert_eq!(
        status,
        200,
        "expected 200 OK, got {status}: {}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).expect("valid JSON-RPC response")
}

async fn call_tool(address: SocketAddr, id: u64, name: &str, arguments: Value) -> Value {
    let reply = mcp_rpc(
        address,
        &json!({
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
    assert!(
        reply.get("error").is_none(),
        "unexpected RPC error: {reply}"
    );
    reply["result"].clone()
}

#[tokio::test]
async fn mcp_initialize_and_tools_list() {
    let (_host, address, _dirs) = start_mcp_server().await;

    let init = mcp_rpc(
        address,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "1.0.0" }
            }
        }),
    )
    .await;
    assert_eq!(init["jsonrpc"], "2.0");
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["serverInfo"]["name"], "df-battle-host");
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");

    let (notif_status, _) = post_mcp(
        address,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    )
    .await;
    assert_eq!(notif_status, 202);

    let listed = mcp_rpc(
        address,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }),
    )
    .await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "toggle_list",
        "toggle_get",
        "toggle_create",
        "toggle_update",
        "toggle_delete",
        "logs_query",
    ] {
        assert!(names.contains(&expected), "missing MCP tool {expected}");
    }

    let unknown = mcp_rpc(
        address,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "nonexistent/method"
        }),
    )
    .await;
    assert_eq!(unknown["error"]["code"], -32601);
}

#[tokio::test]
async fn mcp_toggle_full_crud_lifecycle_and_errors() {
    let (_host, address, _dirs) = start_mcp_server().await;

    // 1. Create custom toggle.
    let created = call_tool(
        address,
        10,
        "toggle_create",
        json!({
            "key": "experimental_fog",
            "enabled": true,
            "category": "visuals",
            "description": "Enable volumetric fog experiment"
        }),
    )
    .await;
    assert_eq!(created["isError"], false);
    assert_eq!(
        created["structuredContent"]["toggle"]["key"],
        "experimental_fog"
    );
    assert_eq!(created["structuredContent"]["toggle"]["enabled"], true);
    assert_eq!(created["structuredContent"]["toggle"]["built_in"], false);

    // Duplicate create is rejected.
    let dup = call_tool(
        address,
        11,
        "toggle_create",
        json!({
            "key": "experimental_fog",
            "enabled": false,
            "category": "visuals",
            "description": "Duplicate"
        }),
    )
    .await;
    assert_eq!(dup["isError"], true);

    // 2. Get created toggle + missing toggle error.
    let fetched = call_tool(
        address,
        12,
        "toggle_get",
        json!({ "key": "experimental_fog" }),
    )
    .await;
    assert_eq!(fetched["isError"], false);
    assert_eq!(fetched["structuredContent"]["toggle"]["enabled"], true);

    let missing = call_tool(address, 13, "toggle_get", json!({ "key": "no_such_key" })).await;
    assert_eq!(missing["isError"], true);

    // 3. Update toggle enabled + description.
    let updated = call_tool(
        address,
        14,
        "toggle_update",
        json!({
            "key": "experimental_fog",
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

    // Update missing toggle returns error.
    let bad_update = call_tool(
        address,
        15,
        "toggle_update",
        json!({ "key": "no_such_key", "enabled": true }),
    )
    .await;
    assert_eq!(bad_update["isError"], true);

    // 4. List toggles (all and filtered by category).
    let list_all = call_tool(address, 16, "toggle_list", json!({})).await;
    assert_eq!(list_all["isError"], false);
    let keys: Vec<&str> = list_all["structuredContent"]["toggles"]
        .as_array()
        .expect("toggles array")
        .iter()
        .filter_map(|t| t["key"].as_str())
        .collect();
    assert!(keys.contains(&"paused"));
    assert!(keys.contains(&"narration_enabled"));
    assert!(keys.contains(&"grpc_streaming"));
    assert!(keys.contains(&"audio_enabled"));
    assert!(keys.contains(&"gauntlet_auto_advance"));
    assert!(keys.contains(&"show_debug_telemetry"));
    assert!(keys.contains(&"experimental_fog"));

    let list_visuals =
        call_tool(address, 17, "toggle_list", json!({ "category": "visuals" })).await;
    assert_eq!(
        list_visuals["structuredContent"]["toggles"]
            .as_array()
            .expect("filtered array")
            .len(),
        1
    );

    // 5. Delete toggle and verify subsequent get/delete fail.
    let deleted = call_tool(
        address,
        18,
        "toggle_delete",
        json!({ "key": "experimental_fog" }),
    )
    .await;
    assert_eq!(deleted["isError"], false);
    assert_eq!(
        deleted["structuredContent"]["deleted"]["key"],
        "experimental_fog"
    );

    let after_delete = call_tool(
        address,
        19,
        "toggle_get",
        json!({ "key": "experimental_fog" }),
    )
    .await;
    assert_eq!(after_delete["isError"], true);

    let double_delete = call_tool(
        address,
        20,
        "toggle_delete",
        json!({ "key": "experimental_fog" }),
    )
    .await;
    assert_eq!(double_delete["isError"], true);
}

#[tokio::test]
async fn mcp_paused_toggle_drives_live_arena_and_logs_query_returns_audit_events() {
    let (host, address, _dirs) = start_mcp_server().await;
    host.start(LEVEL, Vec::new()).await.expect("start battle");
    let arena = host.running(LEVEL).await.expect("running arena");
    assert!(!arena.paused(), "arena starts unpaused");

    let mut version_rx = host.subscribe_state_version();
    let version_before = *version_rx.borrow_and_update();

    // Pause live arena via MCP toggle_update.
    let pause_res = call_tool(
        address,
        30,
        "toggle_update",
        json!({ "key": "paused", "enabled": true }),
    )
    .await;
    assert_eq!(pause_res["isError"], false);
    assert_eq!(pause_res["structuredContent"]["toggle"]["enabled"], true);
    assert_eq!(pause_res["structuredContent"]["affected_arenas"], 1);
    assert!(arena.paused(), "live arena must now be paused");

    let version_after = *version_rx.borrow_and_update();
    assert!(
        version_after > version_before,
        "state_version must advance to notify gRPC watchers"
    );

    // Resume live arena via MCP toggle_update.
    let resume_res = call_tool(
        address,
        31,
        "toggle_update",
        json!({ "key": "paused", "enabled": false }),
    )
    .await;
    assert_eq!(resume_res["isError"], false);
    assert!(!arena.paused(), "live arena must now be resumed");

    // Query MCP audit logs.
    let mcp_logs = call_tool(
        address,
        32,
        "logs_query",
        json!({ "subsystem": "mcp", "level": "info", "limit": 10 }),
    )
    .await;
    assert_eq!(mcp_logs["isError"], false);
    let mcp_entries = mcp_logs["structuredContent"]["entries"]
        .as_array()
        .expect("mcp entries");
    assert!(
        mcp_entries.len() >= 2,
        "expected >= 2 mcp toggle_update entries, got {}",
        mcp_entries.len()
    );
    assert!(
        mcp_entries
            .iter()
            .any(|e| e["event"] == "toggle_update" && e["fields"]["key"] == "paused")
    );

    // Query arena lifecycle logs (start, pause, resume).
    let arena_logs = call_tool(
        address,
        33,
        "logs_query",
        json!({ "subsystem": "arena", "limit": 20 }),
    )
    .await;
    assert_eq!(arena_logs["isError"], false);
    let arena_events: Vec<&str> = arena_logs["structuredContent"]["entries"]
        .as_array()
        .expect("arena entries")
        .iter()
        .filter_map(|e| e["event"].as_str())
        .collect();
    assert!(arena_events.contains(&"arena_start"));
    assert!(arena_events.contains(&"arena_pause"));
    assert!(arena_events.contains(&"arena_resume"));
}

#[test]
fn log_sink_ring_buffer_is_bounded_at_max_entries() {
    let sink = LogSink::new();
    for i in 0..(MAX_LOG_ENTRIES + 25) {
        let mut fields = serde_json::Map::new();
        fields.insert("index".to_owned(), json!(i));
        sink.record("arena", "info", "tick", format!("event {i}"), fields);
    }
    let all = sink.query(None, None, Some(MAX_LOG_ENTRIES + 50));
    assert_eq!(all.len(), MAX_LOG_ENTRIES);
    assert_eq!(all.first().expect("first").seq, 26);
    assert_eq!(all.last().expect("last").seq, (MAX_LOG_ENTRIES + 25) as u64);
}

#[test]
fn toggle_registry_enforces_custom_count_and_field_length_limits() {
    use crate::mcp::{
        MAX_CUSTOM_TOGGLES, MAX_TOGGLE_CATEGORY_LEN, MAX_TOGGLE_DESCRIPTION_LEN,
        MAX_TOGGLE_KEY_LEN, ToggleError, ToggleRegistry,
    };

    let registry = ToggleRegistry::new();

    // Oversized key, category, and description are rejected.
    assert_eq!(
        registry.create(
            "k".repeat(MAX_TOGGLE_KEY_LEN + 1),
            true,
            "custom".to_owned(),
            "ok".to_owned(),
        ),
        Err(ToggleError::TooLong {
            field: "key",
            max: MAX_TOGGLE_KEY_LEN,
        })
    );
    assert_eq!(
        registry.create(
            "good_key".to_owned(),
            true,
            "c".repeat(MAX_TOGGLE_CATEGORY_LEN + 1),
            "ok".to_owned(),
        ),
        Err(ToggleError::TooLong {
            field: "category",
            max: MAX_TOGGLE_CATEGORY_LEN,
        })
    );
    assert_eq!(
        registry.create(
            "good_key".to_owned(),
            true,
            "custom".to_owned(),
            "d".repeat(MAX_TOGGLE_DESCRIPTION_LEN + 1),
        ),
        Err(ToggleError::TooLong {
            field: "description",
            max: MAX_TOGGLE_DESCRIPTION_LEN,
        })
    );

    // Custom toggles are capped at MAX_CUSTOM_TOGGLES.
    for index in 0..MAX_CUSTOM_TOGGLES {
        assert!(
            registry
                .create(
                    format!("custom_{index}"),
                    false,
                    "custom".to_owned(),
                    "desc".to_owned(),
                )
                .is_ok()
        );
    }
    assert_eq!(
        registry.create(
            "custom_overflow".to_owned(),
            false,
            "custom".to_owned(),
            "desc".to_owned(),
        ),
        Err(ToggleError::LimitReached(MAX_CUSTOM_TOGGLES))
    );

    // Updating an existing toggle also rejects oversized description/category.
    assert_eq!(
        registry.update(
            "custom_0",
            Some(true),
            Some("x".repeat(MAX_TOGGLE_DESCRIPTION_LEN + 1)),
            None,
        ),
        Err(ToggleError::TooLong {
            field: "description",
            max: MAX_TOGGLE_DESCRIPTION_LEN,
        })
    );
}

#[tokio::test]
async fn mcp_rejects_cross_origin_and_cross_site_post_requests() {
    let (_host, address, _dirs) = start_mcp_server().await;
    let payload = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

    // Cross-origin Origin header must be rejected with 403 Forbidden.
    let mut stream = TcpStream::connect(address).await.expect("connect");
    let req = format!(
        "POST {MCP_PATH} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.example\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(req.as_bytes()).await.expect("write");
    stream.write_all(payload).await.expect("write body");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let status: u16 = String::from_utf8_lossy(&response[9..12])
        .parse()
        .expect("status");
    assert_eq!(status, 403, "cross-origin POST /mcp must be rejected");

    // Cross-site Sec-Fetch-Site header must be rejected with 403 Forbidden.
    let mut stream = TcpStream::connect(address).await.expect("connect");
    let req = format!(
        "POST {MCP_PATH} HTTP/1.1\r\nHost: localhost\r\nSec-Fetch-Site: cross-site\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(req.as_bytes()).await.expect("write");
    stream.write_all(payload).await.expect("write body");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let status: u16 = String::from_utf8_lossy(&response[9..12])
        .parse()
        .expect("status");
    assert_eq!(status, 403, "cross-site POST /mcp must be rejected");
}

//! Structured battle log ring buffer ([`LogSink`]), live toggle registry ([`ToggleRegistry`]),
//! and JSON-RPC 2.0 MCP server (`POST /mcp`) for `df-battle-host`.
mod log_sink;
mod toggles;
mod tools;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::routes::BattleHost;

pub use self::log_sink::{BattleLogEntry, LogSink, MAX_LOG_ENTRIES};
pub use self::toggles::{
    MAX_CUSTOM_TOGGLES, MAX_TOGGLE_CATEGORY_LEN, MAX_TOGGLE_DESCRIPTION_LEN, MAX_TOGGLE_KEY_LEN,
    ToggleEntry, ToggleError, ToggleRegistry,
};

/// Route where the MCP JSON-RPC 2.0 server is mounted on [`crate::routes::dev_router`].
pub const MCP_PATH: &str = "/mcp";

/// MCP protocol version advertised in `initialize`.
const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Deserialize)]
pub(crate) struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Option<Value>,
}

#[derive(Serialize)]
pub(super) struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

impl JsonRpcResponse {
    pub(super) fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    pub(super) fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

/// Axum handler for `POST /mcp`, serving JSON-RPC 2.0 MCP requests.
pub(crate) async fn handle_mcp(
    State(host): State<std::sync::Arc<BattleHost>>,
    Json(request): Json<JsonRpcRequest>,
) -> Response {
    if request.jsonrpc != "2.0" {
        let id = request.id.unwrap_or(Value::Null);
        return Json(JsonRpcResponse::err(
            id,
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ))
        .into_response();
    }

    // Notifications carry no `id` and require no JSON-RPC response body.
    if request.method == "notifications/initialized" || request.method.starts_with("notifications/")
    {
        if let Some(id) = request.id {
            return Json(JsonRpcResponse::ok(id, json!({}))).into_response();
        }
        return StatusCode::ACCEPTED.into_response();
    }

    let id = request.id.unwrap_or(Value::Null);
    let response = match request.method.as_str() {
        "initialize" => JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "df-battle-host",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => JsonRpcResponse::ok(id, json!({ "tools": tools::tool_definitions() })),
        "tools/call" => tools::dispatch_tool_call(&host, id, request.params).await,
        other => JsonRpcResponse::err(id, -32601, format!("Method not found: {other}")),
    };
    Json(response).into_response()
}

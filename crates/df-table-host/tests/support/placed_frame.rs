//! What a placed host's tests share: a descriptor frame whose every secret is a canary, and the
//! portal's side of the control listener (`PortalFake`: it signs requests with the control key and
//! reads what the host answers). The frame is JSON, written the way the placer writes it.

#![allow(
    dead_code,
    reason = "shared by several test binaries and unit tests, each of which uses some of it"
)]

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use df_campaign::table_link::callback::{ControlAuthorization, ControlRequest};
use df_campaign::table_link::descriptor::ExpectedPlacement;
use df_campaign::table_link::status::StatusReport;
use df_campaign::table_link::token::{ControlKey, TokenNonce};
use df_campaign::table_link::{PlacementId, WireIdentity};

pub const PLACEMENT_BYTE: u8 = 0x11;
pub const GENERATION: u64 = 7;
/// The text provider's key in the frame.
pub const PROVIDER_KEY_CANARY: &str = "df-canary-provider-key-0123456789abcdef";
const LINK_KEY_BYTE: u8 = 0xc1;
const CONTROL_KEY_BYTE: u8 = 0xc2;
const EDGE_TOKEN_BYTE: u8 = 0xc3;
const CALLBACK_TOKEN_BYTE: u8 = 0xc4;

fn id_hex(byte: u8) -> String {
    format!("{byte:02x}").repeat(16)
}

fn key_hex(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

/// Every secret of the frame, as the text a leak would show.
pub fn canaries() -> Vec<String> {
    vec![
        PROVIDER_KEY_CANARY.to_owned(),
        key_hex(LINK_KEY_BYTE),
        key_hex(CONTROL_KEY_BYTE),
        key_hex(EDGE_TOKEN_BYTE),
        key_hex(CALLBACK_TOKEN_BYTE),
    ]
}

/// The placement and generation the frame names.
pub fn expected() -> ExpectedPlacement {
    ExpectedPlacement {
        placement_id: PlacementId::from_wire(&id_hex(PLACEMENT_BYTE)).expect("a placement id"),
        generation: GENERATION,
    }
}

/// The text of `--expect-placement` for [`expected`].
pub fn expect_argument() -> String {
    format!("{}:{GENERATION}", id_hex(PLACEMENT_BYTE))
}

/// The control key the frame carries.
pub fn control_key() -> ControlKey {
    ControlKey::from_bytes([CONTROL_KEY_BYTE; 32])
}

/// The descriptor frame for [`expected`] with `public_origin` and the text provider's `keys`.
pub fn frame_with(public_origin: &str, keys: serde_json::Value) -> Vec<u8> {
    let frame = json!({
        "version": 1,
        "placement_id": id_hex(PLACEMENT_BYTE),
        "generation": GENERATION,
        "placer_epoch": 3,
        "session": id_hex(0x22),
        "campaign": id_hex(0x33),
        "tenant": id_hex(0x44),
        "session_phase": "lobby",
        "adventure": {"catalog_id": "market-thread", "content_revision": "r1"},
        "grant": {"state": "none"},
        "head_session": null,
        "host_member": id_hex(0x55),
        "max_seats": 4,
        "public_origin": public_origin,
        "link_key": key_hex(LINK_KEY_BYTE),
        "link_generation": 1,
        "join_epoch": 1,
        "control_key": key_hex(CONTROL_KEY_BYTE),
        "edge_token": key_hex(EDGE_TOKEN_BYTE),
        "callback_token": key_hex(CALLBACK_TOKEN_BYTE),
        "members": {"revision": 1, "members": []},
        "credit": "ok",
        "safety": {"revision": 1, "lines": [], "veils": []},
        "providers": {
            "selection": [{"capability": "text", "provider": "api", "model": "m"}],
            "keys": keys,
        },
        "limits": {
            "max_pending_admissions": 8,
            "member_lease_ms": 60000,
            "claim_retry_window_ms": 30000,
            "heartbeat_interval_ms": 15000,
            "lease_safety_margin_ms": 5000,
        },
        "trace_parent": null,
    });
    serde_json::to_vec(&frame).expect("a frame")
}

/// The frame of a table at `public_origin`, with a text key.
pub fn frame(public_origin: &str) -> Vec<u8> {
    frame_with(
        public_origin,
        json!([{"provider": "api", "key": PROVIDER_KEY_CANARY}]),
    )
}

/// The portal's side of the control listener: it signs a request with the control key at the time
/// it is told, and reads the answer's status line and body.
pub struct PortalFake {
    pub port: u16,
    pub key: ControlKey,
    /// The `Host` the requests carry; the address and port connected to when none.
    pub host: Option<String>,
}

impl PortalFake {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            key: control_key(),
            host: None,
        }
    }

    /// The same fake sending `host` as the `Host` header, as the edge does.
    pub fn with_host(mut self, host: &str) -> Self {
        self.host = Some(host.to_owned());
        self
    }

    /// An `Authorization` value for `method target` with no body, signed at `ts_s` with a nonce
    /// of `nonce`.
    pub fn sign(&self, method: &str, target: &str, ts_s: u64, nonce: u8) -> ControlAuthorization {
        self.sign_body(method, target, &[], ts_s, nonce)
    }

    /// An `Authorization` value for a request that carries `body`.
    pub fn sign_body(
        &self,
        method: &str,
        target: &str,
        body: &[u8],
        ts_s: u64,
        nonce: u8,
    ) -> ControlAuthorization {
        let request = ControlRequest {
            method,
            path: target,
            body,
        };
        self.key
            .sign_request(&request, ts_s, &TokenNonce::from_bytes([nonce; 16]))
    }

    /// The status and body of `method target` sent with `authorization` (none: no header).
    pub async fn send(
        &self,
        method: &str,
        target: &str,
        authorization: Option<&ControlAuthorization>,
    ) -> (u16, String) {
        self.send_with_body(method, target, authorization, &[])
            .await
    }

    /// `send` with a request body.
    pub async fn send_with_body(
        &self,
        method: &str,
        target: &str,
        authorization: Option<&ControlAuthorization>,
        body: &[u8],
    ) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .expect("connects to the control listener");
        let header = authorization.map_or_else(String::new, |value| {
            format!("Authorization: {}\r\n", value.as_header_value())
        });
        let length = if body.is_empty() {
            String::new()
        } else {
            format!("Content-Length: {}\r\n", body.len())
        };
        let host = self
            .host
            .clone()
            .unwrap_or_else(|| format!("127.0.0.1:{}", self.port));
        let head = format!(
            "{method} {target} HTTP/1.1\r\nHost: {host}\r\n\
             {header}{length}Connection: close\r\n\r\n"
        );
        stream
            .write_all(head.as_bytes())
            .await
            .expect("sends the request");
        stream.write_all(body).await.expect("sends the body");
        let mut answer = Vec::new();
        stream
            .read_to_end(&mut answer)
            .await
            .expect("reads the answer");
        let text = String::from_utf8_lossy(&answer).into_owned();
        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or_else(|| panic!("no status line in {text:?}"));
        let body = text
            .split_once("\r\n\r\n")
            .map(|(_, body)| body.to_owned())
            .unwrap_or_default();
        (status, body)
    }

    /// `GET /control/status` signed at `ts_s`, read as the report the portal reads.
    pub async fn status(&self, ts_s: u64, nonce: u8) -> StatusReport {
        let authorization = self.sign("GET", "/control/status", ts_s, nonce);
        let (status, body) = self
            .send("GET", "/control/status", Some(&authorization))
            .await;
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).expect("a status report")
    }
}

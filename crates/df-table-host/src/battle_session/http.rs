//! Loopback HTTP/1.1 client and `df-battle-host` wire payloads for [`super::BattleSession`].

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use df_battle_script::HeroBattleState;
use df_commerce::margin::ModelKind;

use super::BattleSessionError;

const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HTTP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct LevelsCatalog {
    #[serde(default)]
    pub(super) levels: Vec<LevelEntry>,
}

#[derive(Deserialize)]
pub(super) struct LevelEntry {
    pub(super) id: String,
}

#[derive(Deserialize)]
pub(super) struct BattleSnapshot {
    #[serde(default)]
    pub(super) round: u32,
    #[serde(default)]
    pub(super) phase: String,
    #[serde(default)]
    pub(super) winner: Option<String>,
    #[serde(default)]
    pub(super) combatants: Vec<BattleCombatant>,
}

#[derive(Deserialize)]
pub(super) struct BattleHeroStatesPayload {
    #[serde(default)]
    pub(super) hero_states: Vec<HeroBattleState>,
}

#[derive(Serialize)]
pub(super) struct BattlePoolBudgetPayload {
    pub(super) enforced: bool,
    pub(super) available_micro_usd: u64,
    pub(super) profit_margin_bps: Option<u32>,
    pub(super) synced_through_id: Option<u64>,
}

fn default_battle_spend_kind() -> ModelKind {
    ModelKind::Video
}

#[derive(Deserialize)]
pub(super) struct BattleSpendPayload {
    #[serde(default)]
    pub(super) records: Vec<BattleVideoSpendItem>,
    #[serde(default)]
    pub(super) pending_count: usize,
}

#[derive(Deserialize)]
pub(super) struct BattleVideoSpendItem {
    pub(super) id: u64,
    #[serde(default = "default_battle_spend_kind")]
    pub(super) kind: ModelKind,
    #[serde(default)]
    pub(super) tier: String,
    #[serde(default)]
    pub(super) provider: String,
    #[serde(default)]
    pub(super) model: String,
    #[serde(default)]
    pub(super) fallback_from: Option<String>,
    #[serde(default)]
    pub(super) supplier_micro_usd: u64,
}

#[derive(Deserialize)]
pub(super) struct BattleCombatant {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) side: String,
    #[serde(default)]
    pub(super) hit_points: i64,
    #[serde(default)]
    pub(super) maximum: i64,
}

fn is_loopback_host(host: &str) -> bool {
    host == "127.0.0.1"
        || host.eq_ignore_ascii_case("localhost")
        || host == "::1"
        || host == "[::1]"
}

pub(crate) fn parse_http_host_port(base_url: &str) -> Result<(String, u16), BattleSessionError> {
    let invalid = || BattleSessionError::InvalidUrl(base_url.to_owned());
    if base_url
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(invalid());
    }
    let rest = base_url.strip_prefix("http://").ok_or_else(invalid)?;
    let authority = rest.trim_end_matches('/');
    if authority.is_empty() || authority.contains(['/', '?', '#', '@']) {
        return Err(invalid());
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let (bracketed, after_close) = after_open.split_once(']').ok_or_else(invalid)?;
        if bracketed != "::1" {
            return Err(invalid());
        }
        let port = match after_close {
            "" => 80_u16,
            _ => after_close
                .strip_prefix(':')
                .and_then(|port_str| port_str.parse::<u16>().ok())
                .filter(|&port| port > 0)
                .ok_or_else(invalid)?,
        };
        return Ok(("[::1]".to_owned(), port));
    }
    if authority == "::1" {
        return Ok(("[::1]".to_owned(), 80));
    }
    let (host, port) = if let Some((host, port_str)) = authority.rsplit_once(':') {
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|&port| port > 0)
            .ok_or_else(invalid)?;
        (host, port)
    } else {
        (authority, 80_u16)
    };
    if !is_loopback_host(host) {
        return Err(invalid());
    }
    Ok((host.to_ascii_lowercase(), port))
}

pub(super) fn ensure_http_ok(status: u16, body: String) -> Result<String, BattleSessionError> {
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(BattleSessionError::HttpStatus {
            status,
            detail: body,
        })
    }
}

pub(super) async fn http_request(
    base_url: &str,
    method: &str,
    path: &str,
) -> Result<(u16, String), BattleSessionError> {
    http_exchange(base_url, method, path, None, None).await
}

#[cfg(test)]
pub(super) async fn http_post_json(
    base_url: &str,
    path: &str,
    body: &[u8],
) -> Result<(u16, String), BattleSessionError> {
    http_exchange(base_url, "POST", path, Some(body), None).await
}

pub(super) async fn http_exchange(
    base_url: &str,
    method: &str,
    path: &str,
    json_body: Option<&[u8]>,
    extra_header: Option<(&str, &str)>,
) -> Result<(u16, String), BattleSessionError> {
    http_exchange_raw(
        base_url,
        method,
        path,
        json_body.map(|bytes| (bytes, "application/json")),
        extra_header,
    )
    .await
}

pub(super) async fn http_exchange_raw(
    base_url: &str,
    method: &str,
    path: &str,
    body: Option<(&[u8], &str)>,
    extra_header: Option<(&str, &str)>,
) -> Result<(u16, String), BattleSessionError> {
    let headers: Vec<(&str, &str)> = extra_header.into_iter().collect();
    let (status, text, _) = http_exchange_with_etag(base_url, method, path, body, &headers).await?;
    Ok((status, text))
}

pub(super) async fn http_exchange_with_etag(
    base_url: &str,
    method: &str,
    path: &str,
    body: Option<(&[u8], &str)>,
    extra_headers: &[(&str, &str)],
) -> Result<(u16, String, Option<String>), BattleSessionError> {
    let (host, port) = parse_http_host_port(base_url)?;
    let addr = format!("{host}:{port}");
    let body_len = body.map_or(0, |(bytes, _)| bytes.len());
    let content_type = match body {
        Some((_, mime)) => format!("Content-Type: {mime}\r\n"),
        None => String::new(),
    };
    let mut extra = String::new();
    for (name, value) in extra_headers {
        extra.push_str(name);
        extra.push_str(": ");
        extra.push_str(value);
        extra.push_str("\r\n");
    }
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         {extra}{content_type}Content-Length: {body_len}\r\n\r\n"
    );
    let fut = async {
        let mut stream = TcpStream::connect(&addr)
            .await
            .map_err(|error| BattleSessionError::Unreachable(format!("{addr}: {error}")))?;
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|error| BattleSessionError::Unreachable(error.to_string()))?;
        if let Some((bytes, _)) = body
            && !bytes.is_empty()
        {
            stream
                .write_all(bytes)
                .await
                .map_err(|error| BattleSessionError::Unreachable(error.to_string()))?;
        }
        let mut raw = Vec::with_capacity(8192);
        let mut chunk = [0_u8; 4096];
        loop {
            let n = stream
                .read(&mut chunk)
                .await
                .map_err(|error| BattleSessionError::Unreachable(error.to_string()))?;
            if n == 0 {
                break;
            }
            if raw.len().saturating_add(n) > MAX_HTTP_RESPONSE_BYTES {
                return Err(BattleSessionError::BadPayload(
                    "response exceeded maximum size".to_owned(),
                ));
            }
            raw.extend_from_slice(&chunk[..n]);
        }
        parse_http_response_with_etag(&raw)
    };
    tokio::time::timeout(HTTP_TIMEOUT, fut)
        .await
        .map_err(|_| BattleSessionError::Unreachable(format!("{addr}: timed out")))?
}

fn parse_http_response_with_etag(
    raw: &[u8],
) -> Result<(u16, String, Option<String>), BattleSessionError> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| BattleSessionError::BadPayload("missing HTTP header terminator".into()))?;
    let head = std::str::from_utf8(&raw[..split])
        .map_err(|error| BattleSessionError::BadPayload(error.to_string()))?;
    let status_line = head
        .lines()
        .next()
        .ok_or_else(|| BattleSessionError::BadPayload("empty HTTP status line".into()))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| BattleSessionError::BadPayload(format!("bad status line: {status_line}")))?;
    let etag = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("etag")
            .then(|| value.trim().to_owned())
            .filter(|tag| !tag.is_empty())
    });
    let is_chunked = head.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });
    let body_bytes = &raw[split + 4..];
    let decoded = if is_chunked {
        decode_chunked(body_bytes)?
    } else {
        body_bytes.to_vec()
    };
    let body = String::from_utf8(decoded)
        .map_err(|error| BattleSessionError::BadPayload(error.to_string()))?;
    Ok((status, body, etag))
}

#[cfg(test)]
pub(super) fn parse_http_response(raw: &[u8]) -> Result<(u16, String), BattleSessionError> {
    let (status, body, _) = parse_http_response_with_etag(raw)?;
    Ok((status, body))
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, BattleSessionError> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let size_str = std::str::from_utf8(&data[..pos])
            .map_err(|e| BattleSessionError::BadPayload(e.to_string()))?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|e| BattleSessionError::BadPayload(format!("bad chunk size: {e}")))?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            return Err(BattleSessionError::BadPayload("truncated chunk".into()));
        }
        out.extend_from_slice(&data[..size]);
        data = data.get(size + 2..).unwrap_or(&[]);
    }
    Ok(out)
}

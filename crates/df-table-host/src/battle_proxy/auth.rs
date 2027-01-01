//! Origin, path-classification, HTTP seat/role, and WebSocket authorization guards for the
//! same-origin `df-battle` reverse proxy.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::sync::watch;

use crate::battle_session::{BATTLE_ROLE_DISPLAY, BATTLE_ROLE_HOST, BATTLE_ROLE_SEAT};
use crate::seat::key::KeyHash;
use crate::state::{AppState, seat_key_candidates};

use super::inactive_battle_response;

const BATTLE_WS_REVOCATION_POLL: Duration = Duration::from_secs(5);

#[cfg(test)]
pub(crate) fn ws_origin_allowed(headers: &HeaderMap) -> bool {
    ws_origin_allowed_for(headers, false, None)
}

fn single_header(
    headers: &HeaderMap,
    name: impl axum::http::header::AsHeaderName,
) -> Result<Option<&HeaderValue>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    Ok(Some(first))
}

fn is_invalid_authority(authority: &str) -> bool {
    authority.is_empty()
        || authority
            .chars()
            .any(|ch| matches!(ch, '/' | '?' | '#' | '@') || ch.is_whitespace() || ch.is_control())
}

/// Validates WebSocket `Origin`, `Host`, `Sec-Fetch-Site`, and `X-Forwarded-Proto` headers.
///
/// Fails closed on duplicate or non-ASCII `Host`/`Origin`/`Sec-Fetch-Site`/`X-Forwarded-Proto`,
/// rejects path/query/fragment/userinfo in `Origin` or `Host`, reads only the rightmost
/// `X-Forwarded-Proto` entry when behind a trusted reverse proxy or loopback peer, and enforces
/// `https://` Origins whenever `require_https` is true (even if `X-Forwarded-Proto` is absent).
pub(crate) fn ws_origin_allowed_for(
    headers: &HeaderMap,
    require_https: bool,
    peer_ip: Option<IpAddr>,
) -> bool {
    // Reject duplicate Host, Origin, or Sec-Fetch-Site headers outright (fail closed).
    let Ok(host_opt) = single_header(headers, header::HOST) else {
        return false;
    };
    let Ok(site_opt) = single_header(headers, "sec-fetch-site") else {
        return false;
    };
    let Ok(origin_opt) = single_header(headers, header::ORIGIN) else {
        return false;
    };
    // Enforce Sec-Fetch-Site when sent by browsers: only same-origin or direct navigation (none).
    if let Some(site_header) = site_opt {
        let Ok(site) = site_header.to_str() else {
            return false;
        };
        if !matches!(site.trim(), "same-origin" | "none") {
            return false;
        }
    }
    let trust_forwarded = require_https || peer_ip.is_none_or(|ip| ip.is_loopback());
    let forwarded_https = if trust_forwarded {
        match crate::guard::rightmost_forwarded_proto_https(headers) {
            Ok(proto) => proto,
            Err(()) => return false,
        }
    } else {
        None
    };
    let expected_https = if require_https {
        Some(true)
    } else {
        forwarded_https
    };
    let Some(origin_header) = origin_opt else {
        return true;
    };
    let Ok(origin) = origin_header.to_str() else {
        return false;
    };
    let Some((scheme, rest)) = origin.trim().split_once("://") else {
        return false;
    };
    let origin_https = if scheme.eq_ignore_ascii_case("https") {
        true
    } else if scheme.eq_ignore_ascii_case("http") {
        false
    } else {
        return false;
    };
    if is_invalid_authority(rest) {
        return false;
    }
    if let Some(request_https) = expected_https
        && origin_https != request_https
    {
        return false;
    }
    let origin_default_port = if origin_https { 443_u16 } else { 80_u16 };
    let Some(host_header) = host_opt else {
        return false;
    };
    let Ok(host_raw) = host_header.to_str() else {
        return false;
    };
    let host = host_raw.trim();
    if is_invalid_authority(host) {
        return false;
    }
    same_authority(rest, host, origin_default_port, expected_https)
}

fn same_authority(
    origin: &str,
    host: &str,
    origin_default_port: u16,
    forwarded_https: Option<bool>,
) -> bool {
    let Some((o_host, o_port_opt)) = split_authority_opt(origin) else {
        return false;
    };
    let Some((h_host, h_port_opt)) = split_authority_opt(host) else {
        return false;
    };
    if !o_host.eq_ignore_ascii_case(h_host) {
        return false;
    }
    let o_port = o_port_opt.unwrap_or(origin_default_port);
    match forwarded_https {
        Some(request_https) => {
            let h_default = if request_https { 443_u16 } else { 80_u16 };
            o_port == h_port_opt.unwrap_or(h_default)
        }
        None => match h_port_opt {
            Some(h_port) => o_port == h_port,
            // When Host omits an explicit port and no X-Forwarded-Proto was supplied, only the
            // Origin scheme's own default port matches (preventing http://host:443 vs host).
            None => o_port == origin_default_port,
        },
    }
}

fn split_authority_opt(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (addr, after) = rest.split_once(']')?;
        if addr.is_empty() {
            return None;
        }
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':')?.parse::<u16>().ok()?),
        };
        return Some((addr, port));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        Some((host, Some(port)))
    } else if !authority.is_empty() {
        Some((authority, None))
    } else {
        None
    }
}

fn target_path(target: &str) -> &str {
    target.split('?').next().unwrap_or(target)
}

pub(super) fn has_dot_dot_segment(target: &str) -> bool {
    let path = target_path(target);
    if path.contains('\\') || path.contains("//") {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("%5c") {
        return true;
    }
    lower.split('/').any(|segment| {
        let decoded = segment.replace("%2e", ".");
        decoded == ".." || decoded == "."
    })
}

pub(super) fn is_internal_host_battle_path(target: &str) -> bool {
    let path = target_path(target);
    matches!(path, "/battle/launch" | "/battle/pool" | "/battle/spend")
        || path.starts_with("/battle/launch/")
        || path.starts_with("/battle/pool/")
        || path.starts_with("/battle/spend/")
}

pub(super) fn is_hand_path(target: &str) -> bool {
    let path = target_path(target);
    path == "/battle/hand" || path.starts_with("/battle/hand/")
}

pub(super) fn is_hand_action_path(target: &str) -> bool {
    let path = target_path(target);
    path.starts_with("/battle/hand/")
        && (path.ends_with("/claim")
            || path.ends_with("/release")
            || path.ends_with("/act")
            || path.ends_with("/roll"))
}

fn is_hand_view_path(target: &str) -> bool {
    let path = target_path(target);
    let Some(rest) = path.strip_prefix("/battle/hand/") else {
        return false;
    };
    let trimmed = rest.trim_end_matches('/');
    !trimmed.is_empty() && !trimmed.contains('/')
}

fn percent_decode_query_component(raw: &str) -> Result<String, ()> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err(());
                }
                let hi = (bytes[index + 1] as char).to_digit(16).ok_or(())?;
                let lo = (bytes[index + 2] as char).to_digit(16).ok_or(())?;
                out.push(((hi << 4) | lo) as u8);
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

/// Extracts the single non-empty `hero` query value from a `GET /battle/hand/{level}` target.
///
/// Returns `None` when the path is not a hand view or no non-empty `hero` parameter is present,
/// `Some(Ok(hero))` for a single decoded `hero`, and `Some(Err(()))` on malformed percent-encoding
/// or duplicate `hero` parameters (parameter pollution).
pub(super) fn hand_view_hero_query(target: &str) -> Option<Result<String, ()>> {
    if !is_hand_view_path(target) {
        return None;
    }
    let query = target.split_once('?')?.1;
    let mut found: Option<String> = None;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
        let Ok(key) = percent_decode_query_component(raw_key) else {
            return Some(Err(()));
        };
        if key != "hero" {
            continue;
        }
        let Ok(value) = percent_decode_query_component(raw_value) else {
            return Some(Err(()));
        };
        if value.is_empty() {
            continue;
        }
        if found.is_some() {
            return Some(Err(()));
        }
        found = Some(value);
    }
    found.map(Ok)
}

pub(super) fn is_telemetry_log_path(target: &str) -> bool {
    let path = target_path(target);
    path.starts_with("/battle/vfx-log/")
        || path.starts_with("/battle/audio-log/")
        || path.starts_with("/battle/finisher-log/")
}

pub(super) fn is_battle_state_read_path(target: &str) -> bool {
    let path = target_path(target);
    path.starts_with("/battle/state/")
        || path.starts_with("/battle/inspect/")
        || path.starts_with("/battle/timeline/")
        || path.starts_with("/battle/gauntlet/")
        || path.starts_with("/battle/finisher/")
}

pub(super) fn is_gauntlet_action_path(target: &str) -> bool {
    let path = target_path(target);
    path.starts_with("/battle/gauntlet/")
}

async fn is_seat_withheld(state: &AppState, seat: u64) -> bool {
    let Ok(engine) = state.engine() else {
        return false;
    };
    crate::seat::table::withheld_gate(engine, seat, false)
        .await
        .is_err()
}

async fn reject_if_seat_withheld(state: &AppState, seat: u64) -> Result<(), Box<Response>> {
    if is_seat_withheld(state, seat).await {
        return Err(Box::new(battle_reject(
            "seat_withheld",
            "This seat is currently held or revoked.".to_owned(),
        )));
    }
    Ok(())
}

pub(super) async fn resolve_seated_battle_hero(
    state: &AppState,
    headers: &HeaderMap,
) -> Option<(u64, String)> {
    let seat = state.seat_of_headers(headers).await?;
    if is_seat_withheld(state, seat).await {
        return None;
    }
    let status = state.battle_session().status();
    if !status.active {
        return None;
    }
    let hero = status.seat_actors.get(&seat)?.clone();
    Some((seat, hero))
}

async fn seat_and_hash_of_headers(state: &AppState, headers: &HeaderMap) -> Option<(u64, KeyHash)> {
    let hashes: Vec<KeyHash> = seat_key_candidates(headers)
        .into_iter()
        .filter(|raw| df_playground::seat::wire::is_seat_key(raw))
        .map(KeyHash::of)
        .collect();
    if hashes.is_empty() {
        return None;
    }
    let mut open = state.seats().open().await.ok()?;
    let books = open.books();
    hashes
        .into_iter()
        .find_map(|hash| books.seat_of(&hash).map(|record| (record.seat, hash)))
}

pub(super) fn seated_hero_or_seat_role(state: &AppState, seat: u64) -> String {
    let status = state.battle_session().status();
    if status.active
        && let Some(hero) = status.seat_actors.get(&seat)
    {
        return hero.clone();
    }
    BATTLE_ROLE_SEAT.to_owned()
}

pub(super) fn battle_reject(code: &str, message: String) -> Response {
    let payload = serde_json::json!({
        "outcome": "rejected",
        "error": code,
        "message": message,
    });
    (StatusCode::FORBIDDEN, axum::Json(payload)).into_response()
}

pub(super) async fn enforce_hand_unscoped_auth(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Box<Response>> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        return Err(Box::new(battle_reject(
            "auth_required",
            "A valid seat key is required to view battle hands.".to_owned(),
        )));
    };
    reject_if_seat_withheld(state, seat).await?;
    if state.seats().host_seat() != Some(seat) {
        return Err(Box::new(battle_reject(
            "hero_required",
            "A non-empty hero query parameter or host seat authorization is required for battle \
             hand routes."
                .to_owned(),
        )));
    }
    Ok((seat, BATTLE_ROLE_HOST.to_owned()))
}

pub(super) async fn enforce_battle_read_auth(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Box<Response>> {
    if state.has_valid_display_token(headers) {
        return Ok((0, BATTLE_ROLE_DISPLAY.to_owned()));
    }
    if let Some(seat) = state.seat_of_headers(headers).await {
        reject_if_seat_withheld(state, seat).await?;
        return Ok((seat, seated_hero_or_seat_role(state, seat)));
    }
    Err(Box::new(battle_reject(
        "auth_required",
        "A valid seat key or display token is required for battle read routes.".to_owned(),
    )))
}

pub(super) async fn enforce_telemetry_log_auth(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Box<Response>> {
    if state.has_valid_display_token(headers) {
        return Ok((0, BATTLE_ROLE_DISPLAY.to_owned()));
    }
    if let Some(seat) = state.seat_of_headers(headers).await {
        reject_if_seat_withheld(state, seat).await?;
        if state.seats().host_seat() == Some(seat) {
            return Ok((seat, BATTLE_ROLE_HOST.to_owned()));
        }
        return Ok((seat, seated_hero_or_seat_role(state, seat)));
    }
    Err(Box::new(battle_reject(
        "auth_required",
        "A valid seat key or display token is required for battle telemetry routes.".to_owned(),
    )))
}

pub(super) async fn precheck_seat_battle_hero(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Box<Response>> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        state.record_line("BATTLE proxy_refused route=hand_act reason=seat_required".to_owned());
        return Err(Box::new(battle_reject(
            "seat_required",
            "Join a seat on your phone to control a battle hero.".to_owned(),
        )));
    };
    reject_if_seat_withheld(state, seat).await?;
    let status = state.battle_session().status();
    if !status.active {
        state.record_line(format!(
            "BATTLE proxy_refused route=hand_act reason=battle_inactive seat={seat}"
        ));
        return Err(Box::new(battle_reject(
            "battle_inactive",
            "No active battle session is running.".to_owned(),
        )));
    }
    let Some(expected_hero) = status.seat_actors.get(&seat) else {
        state.record_line(format!(
            "BATTLE proxy_refused route=hand_act reason=not_your_hero seat={seat}"
        ));
        return Err(Box::new(battle_reject(
            "not_your_hero",
            format!("Seat {seat} does not control a hero in this battle."),
        )));
    };
    Ok((seat, expected_hero.clone()))
}

pub(super) async fn enforce_seated_battle_post(
    state: &AppState,
    headers: &HeaderMap,
    require_host: bool,
) -> Result<u64, Box<Response>> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        return Err(Box::new(battle_reject(
            "seat_required",
            "Join a seat on your phone before changing battle state.".to_owned(),
        )));
    };
    reject_if_seat_withheld(state, seat).await?;
    if require_host && state.seats().host_seat() != Some(seat) {
        return Err(Box::new(battle_reject(
            "host_only",
            "Only the host seat can advance the battle gauntlet.".to_owned(),
        )));
    }
    Ok(seat)
}

pub(super) async fn enforce_seat_hero_ownership(
    state: &AppState,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Result<(u64, String), Box<Response>> {
    let requested_hero = serde_json::from_slice::<serde_json::Value>(body_bytes)
        .ok()
        .and_then(|value| {
            value
                .get("hero")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        });
    enforce_seat_hero_ownership_for(state, headers, requested_hero.as_deref()).await
}

pub(super) async fn enforce_seat_hero_ownership_for(
    state: &AppState,
    headers: &HeaderMap,
    requested_hero: Option<&str>,
) -> Result<(u64, String), Box<Response>> {
    let (seat, expected_hero) = precheck_seat_battle_hero(state, headers).await?;
    if requested_hero != Some(expected_hero.as_str()) {
        let requested = requested_hero.unwrap_or("none");
        return Err(Box::new(battle_reject(
            "not_your_hero",
            format!("Seat {seat} plays {expected_hero}, not {requested}."),
        )));
    }
    Ok((seat, expected_hero))
}

#[derive(Debug, Clone)]
pub(super) enum BattleWsAuth {
    Display {
        level: String,
    },
    Seat {
        seat: u64,
        key_hash: KeyHash,
        mapped_hero: Option<String>,
        level: String,
    },
}

pub(super) async fn authorize_battle_ws(
    state: &AppState,
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
) -> Result<(BattleWsAuth, (u64, String), String), Box<Response>> {
    let status = state.battle_session().status();
    // Prefer an active seated caller over the display token when both cookies coexist in the same
    // browser (e.g. Playground Studio with TV + live phone on one loopback origin): a `<hero>`
    // grant authorizes BOTH `WatchBattle` (TV) and `WatchHand(hero)` (phone), whereas `*display`
    // is rejected by `WatchHand`.
    if let Some((seat, key_hash)) = seat_and_hash_of_headers(state, headers).await {
        if is_seat_withheld(state, seat).await {
            if !state.has_valid_display_token(headers) {
                return Err(Box::new(
                    (
                        StatusCode::FORBIDDEN,
                        "seat is currently held or revoked for battle websocket",
                    )
                        .into_response(),
                ));
            }
        } else if let Some(active_level) = status.battle.as_ref().map(|b| b.level.clone()) {
            let mapped_hero = status.seat_actors.get(&seat).cloned();
            let role = mapped_hero
                .clone()
                .unwrap_or_else(|| BATTLE_ROLE_SEAT.to_owned());
            return Ok((
                BattleWsAuth::Seat {
                    seat,
                    key_hash,
                    mapped_hero,
                    level: active_level,
                },
                (seat, role),
                format!("seat:{seat}"),
            ));
        } else if !state.has_valid_display_token(headers) {
            return Err(Box::new(inactive_battle_response()));
        }
    }
    if state.has_valid_display_token(headers) {
        let Some(active_level) = status
            .battle
            .as_ref()
            .map(|b| b.level.clone())
            .or_else(|| super::dev_playground_battle_level(state))
        else {
            return Err(Box::new(inactive_battle_response()));
        };
        let ip = crate::guard::client_ip_for_peer(peer_ip, headers)
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "local".to_owned());
        return Ok((
            BattleWsAuth::Display {
                level: active_level,
            },
            (0, BATTLE_ROLE_DISPLAY.to_owned()),
            format!("display:{ip}"),
        ));
    }
    Err(Box::new(
        (
            StatusCode::FORBIDDEN,
            "valid seat key or display token required for battle websocket",
        )
            .into_response(),
    ))
}

pub(super) async fn is_battle_ws_still_authorized(state: &AppState, auth: &BattleWsAuth) -> bool {
    let status = state.battle_session().status();
    let active_level = status
        .battle
        .as_ref()
        .map(|b| b.level.clone())
        .or_else(|| match auth {
            BattleWsAuth::Display { .. } => super::dev_playground_battle_level(state),
            BattleWsAuth::Seat { .. } => None,
        });
    let Some(active_level) = active_level else {
        return false;
    };
    match auth {
        BattleWsAuth::Display { level } => active_level == *level,
        BattleWsAuth::Seat {
            seat,
            key_hash,
            mapped_hero,
            level,
        } => {
            if active_level != *level {
                return false;
            }
            let Ok(mut open) = state.seats().open().await else {
                return false;
            };
            if open.books().seat_of(key_hash).map(|r| r.seat) != Some(*seat) {
                return false;
            }
            if is_seat_withheld(state, *seat).await {
                return false;
            }
            if let Some(expected_hero) = mapped_hero {
                return status.seat_actors.get(seat) == Some(expected_hero);
            }
            true
        }
    }
}

pub(super) async fn watch_battle_ws_revocation(
    state: Arc<AppState>,
    auth: BattleWsAuth,
    mut changes_rx: watch::Receiver<u64>,
) {
    loop {
        if !is_battle_ws_still_authorized(&state, &auth).await {
            break;
        }
        tokio::select! {
            changed = changes_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                let _ = *changes_rx.borrow_and_update();
            }
            () = tokio::time::sleep(BATTLE_WS_REVOCATION_POLL) => {}
        }
    }
}

//! Who may talk to the developer API.
//!
//! The API is for the person at this machine, so every request must name a loopback host, which
//! stops a web page that has been pointed at 127.0.0.1 by DNS from reading the canvas. A request
//! that changes something must also be JSON and must not come from another site, which stops a
//! web page from posting a form to it. The routes that take a recording (`RECORDING_ROUTES`: the
//! dev composer's and a seat's) require `audio/L16` instead of JSON: that is not a content type a
//! cross-site form can send without a preflight, which the origin checks refuse.
//! There is no password: a request without a browser can
//! name any host it likes, so on a shared machine any local process can drive the canvas.
//!
//! The player listener (`player`) answers phones on the network with the same rules, for its own
//! audience: a request must name one of this machine's addresses (or a loopback name) on the
//! player port, so a page elsewhere cannot use DNS to reach it under another name, and a request
//! that changes something must be same-origin JSON.
//!
//! It owns these rules as plain functions over headers, and never touches the canvas.

use std::net::IpAddr;

use axum::http::{HeaderMap, Method, StatusCode, header};
use serde::{Deserialize, Serialize};

use crate::speech::routes::path::SPEECH_TRANSCRIBE;

/// A route whose body is not JSON: what it takes, and the largest body it reads.
pub(crate) struct BodyRoute {
    pub(crate) path: &'static str,
    body: BodyType,
    pub(crate) limit: usize,
}

/// The routes that take a recording (`POST`, `audio/L16`), with the speech service's bound on a
/// recording. Every other route that changes something takes JSON.
pub(crate) const RECORDING_ROUTES: [BodyRoute; 2] = [
    BodyRoute {
        path: SPEECH_TRANSCRIBE,
        body: BodyType::Audio,
        limit: crate::speech::limits::MAXIMUM_ADMITTED_AUDIO_BYTES,
    },
    BodyRoute {
        path: df_playground::path::PLAY_SEAT_TRANSCRIBE,
        body: BodyType::Audio,
        limit: crate::speech::limits::MAXIMUM_ADMITTED_AUDIO_BYTES,
    },
];

/// The largest body the recording route `path` reads.
pub(crate) fn recording_limit(path: &str) -> usize {
    RECORDING_ROUTES
        .iter()
        .find(|route| route.path == path)
        .map_or(
            crate::speech::limits::MAXIMUM_ADMITTED_AUDIO_BYTES,
            |route| route.limit,
        )
}

/// Why a request was refused: a typed route error like every route's, answered as a `DevReply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum GuardError {
    ForeignHost,
    ForeignOrigin,
    CrossSiteRequest,
    NotJson,
    /// A recording route was not sent `audio/L16`.
    NotAudio,
    /// A developer header (`seat::key::DEV_HEADER_PREFIX`: acting as a seat) came to the player
    /// listener, which never takes one.
    DevHeader,
}

/// What a route that changes something takes as its body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyType {
    Json,
    /// `audio/L16`, with any parameters (the recording's `rate=16000`).
    Audio,
    /// `text/plain` battle telemetry log routes (`/battle/{audio,vfx,finisher}-log/*`).
    Text,
}

impl BodyType {
    /// The body type of the route at `path`, as the route table declares it: JSON unless listed.
    fn of(path: &str) -> Self {
        let path = df_playground::path::strip_session_prefix(path);
        if path.starts_with("/battle/audio-log/")
            || path.starts_with("/battle/vfx-log/")
            || path.starts_with("/battle/finisher-log/")
        {
            return Self::Text;
        }
        RECORDING_ROUTES
            .iter()
            .find(|route| route.path == path)
            .map_or(Self::Json, |route| route.body)
    }

    fn media_type(self) -> &'static str {
        match self {
            Self::Json => "application/json",
            Self::Audio => "audio/l16",
            Self::Text => "text/plain",
        }
    }

    fn refusal(self) -> GuardError {
        match self {
            Self::Json | Self::Text => GuardError::NotJson,
            Self::Audio => GuardError::NotAudio,
        }
    }
}

impl GuardError {
    pub const ALL: [Self; 6] = [
        Self::ForeignHost,
        Self::ForeignOrigin,
        Self::CrossSiteRequest,
        Self::NotJson,
        Self::NotAudio,
        Self::DevHeader,
    ];

    /// The status to answer with.
    pub fn status(self) -> StatusCode {
        match self {
            Self::NotJson | Self::NotAudio => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Self::ForeignHost | Self::ForeignOrigin | Self::CrossSiteRequest | Self::DevHeader => {
                StatusCode::FORBIDDEN
            }
        }
    }

    /// The sentence of the refusal, without an allocation (the `Display` text).
    pub fn message(self) -> &'static str {
        match self {
            Self::ForeignHost => "requests are accepted only for a local host name",
            Self::ForeignOrigin => "requests are accepted only from a page on this machine",
            Self::CrossSiteRequest => "requests are not accepted from another site",
            Self::NotJson => "changes are accepted only as JSON (Content-Type: application/json)",
            Self::NotAudio => {
                "a recording is accepted only as audio/L16 (Content-Type: audio/L16;rate=16000)"
            }
            Self::DevHeader => "developer headers are accepted only on the developer listener",
        }
    }
}

impl std::fmt::Display for GuardError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for GuardError {}

impl crate::dev_http::RouteError for GuardError {
    fn status(&self) -> StatusCode {
        (*self).status()
    }
}

/// The host name inside an authority such as `127.0.0.1:7878`, `localhost` or `[::1]:7878`.
fn host_name(authority: &str) -> &str {
    if let Some(bracketed) = authority.strip_prefix('[') {
        return bracketed.split(']').next().unwrap_or("");
    }
    authority
        .rsplit_once(':')
        .map_or(authority, |(name, _port)| name)
}

fn is_loopback_name(name: &str) -> bool {
    matches!(name, "127.0.0.1" | "localhost" | "::1")
}

/// The port an `http` authority names when it names none.
const HTTP_PORT: u16 = 80;

/// The port inside an authority such as `192.168.1.20:7880` or `[::1]:7880`, or `HTTP_PORT` when it
/// names none. A port that is not a number gives `None`.
fn port_of(authority: &str) -> Option<u16> {
    let port = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split_once(']')?.1.strip_prefix(':'),
        None => authority.rsplit_once(':').map(|(_name, port)| port),
    };
    port.map_or(Some(HTTP_PORT), |port| port.parse().ok())
}

/// The scheme and authority of an `Origin` header such as `https://127.0.0.1:7878`. Only `http`
/// and `https` schemes with a strict authority (no path, query, fragment, userinfo, whitespace,
/// or control characters) are accepted; `null` and anything else give `None`.
fn origin_parts(origin: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = origin.trim().split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    if rest.is_empty()
        || rest
            .chars()
            .any(|ch| matches!(ch, '/' | '?' | '#' | '@') || ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    Some((scheme, rest))
}

/// Additional developer header prefix refused on non-developer listeners as defense-in-depth.
const ALT_DEV_HEADER_PREFIX: &str = "x-dungeonflux-dev-";

/// Reads the rightmost valid IP address from `X-Forwarded-For` (the hop appended by a trusted
/// local reverse proxy, never a client-forged leftmost entry), falling back to `X-Real-IP`.
pub(crate) fn rightmost_forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    for value in headers.get_all("x-forwarded-for").iter().rev() {
        if let Ok(raw) = value.to_str() {
            for part in raw.split(',').rev() {
                if let Ok(ip) = part.trim().parse::<IpAddr>() {
                    return Some(ip);
                }
            }
        }
    }
    if let Some(raw) = headers
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok())
        && let Ok(ip) = raw.trim().parse::<IpAddr>()
    {
        return Some(ip);
    }
    None
}

/// Resolves the effective client IP for per-client rate limiting and concurrency caps.
///
/// When `peer_ip` is loopback (`127.0.0.1` / `::1`, i.e. a trusted local reverse proxy), extracts
/// the rightmost valid `IpAddr` from `X-Forwarded-For` (falling back to `X-Real-IP`, then
/// `peer_ip`). For any non-loopback peer, forwarded headers are untrusted and ignored.
pub(crate) fn client_ip_for_peer(peer_ip: Option<IpAddr>, headers: &HeaderMap) -> Option<IpAddr> {
    let peer = peer_ip?;
    if peer.is_loopback()
        && let Some(forwarded) = rightmost_forwarded_ip(headers)
    {
        return Some(forwarded);
    }
    Some(peer)
}

/// Reads the rightmost comma-separated `X-Forwarded-Proto` value (the entry appended by the
/// reverse proxy closest to this host). Returns `Ok(None)` when absent, `Ok(Some(true/false))`
/// for `https`/`http`, and `Err(())` on non-ASCII or unrecognised values (fail closed).
pub(crate) fn rightmost_forwarded_proto_https(headers: &HeaderMap) -> Result<Option<bool>, ()> {
    let Some(last) = headers.get_all("x-forwarded-proto").into_iter().next_back() else {
        return Ok(None);
    };
    let text = last.to_str().map_err(|_| ())?;
    let rightmost = text.rsplit(',').next().unwrap_or("").trim();
    if rightmost.eq_ignore_ascii_case("https") {
        Ok(Some(true))
    } else if rightmost.eq_ignore_ascii_case("http") {
        Ok(Some(false))
    } else {
        Err(())
    }
}

/// Who a listener answers: the host names a request may give and an origin may have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Audience {
    /// The developer API: a loopback name, on any port.
    Developer,
    /// The player listener: one of `addresses` (this machine's addresses on the network) or a
    /// loopback name, on `port` only.
    Players { addresses: Vec<IpAddr>, port: u16 },
    /// A standalone player listener behind a reverse proxy for one or more public origins: accepts
    /// any configured public authority as well as local/loopback proxy addresses on `port`.
    PublicPlayers {
        addresses: Vec<IpAddr>,
        port: u16,
        authorities: Vec<String>,
        https: bool,
    },
    /// A placed host's player listener, behind the edge: only requests for the table's own
    /// origin, whatever address they arrive on. `authorities` holds the origin's authority as
    /// the edge may write it (with and without the scheme's default port).
    Table {
        authorities: Vec<String>,
        https: bool,
    },
}

fn push_origin_authorities(out: &mut Vec<String>, origin: &str) -> bool {
    let trimmed = origin.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    let (scheme, authority) = trimmed.split_once("://").unwrap_or(("https", trimmed));
    let https = !scheme.eq_ignore_ascii_case("http");
    let default_port = if https { 443 } else { 80 };
    let lower = authority.to_ascii_lowercase();
    if !out.contains(&lower) {
        out.push(lower.clone());
    }
    match lower.rsplit_once(':') {
        Some((name, port)) if port.parse() == Ok(default_port) => {
            let bare = name.to_owned();
            if !out.contains(&bare) {
                out.push(bare);
            }
        }
        Some(_) => {}
        None => {
            let with_port = format!("{lower}:{default_port}");
            if !out.contains(&with_port) {
                out.push(with_port);
            }
        }
    }
    https
}

impl Audience {
    /// The audience of the table at `public_origin` (`https://<host>[:port]`, as the descriptor
    /// carries it): the `Host` header and an `Origin` must name that host and matching scheme.
    pub fn table(public_origin: &str) -> Self {
        let mut authorities = Vec::new();
        let https = push_origin_authorities(&mut authorities, public_origin);
        Self::Table { authorities, https }
    }

    /// A standalone player listener serving `public_origins` behind a reverse proxy while still
    /// accepting local/loopback proxy hops on `port`.
    pub fn public_players(addresses: Vec<IpAddr>, port: u16, public_origins: &[String]) -> Self {
        let mut authorities = Vec::new();
        let mut https = false;
        for origin in public_origins {
            https |= push_origin_authorities(&mut authorities, origin);
        }
        Self::PublicPlayers {
            addresses,
            port,
            authorities,
            https,
        }
    }

    /// Whether a request for `authority` (a `Host` header, or an origin's authority) is for this
    /// listener.
    fn accepts(&self, authority: &str) -> bool {
        let name = host_name(authority);
        match self {
            Self::Developer => is_loopback_name(name),
            Self::Players { addresses, port } => {
                let ours = is_loopback_name(name)
                    || name
                        .parse::<IpAddr>()
                        .is_ok_and(|address| addresses.contains(&address));
                ours && port_of(authority) == Some(*port)
            }
            Self::PublicPlayers {
                addresses,
                port,
                authorities,
                ..
            } => {
                authorities
                    .iter()
                    .any(|ours| ours.eq_ignore_ascii_case(authority))
                    || ((is_loopback_name(name)
                        || name
                            .parse::<IpAddr>()
                            .is_ok_and(|address| addresses.contains(&address)))
                        && port_of(authority) == Some(*port))
            }
            Self::Table { authorities, .. } => authorities
                .iter()
                .any(|ours| ours.eq_ignore_ascii_case(authority)),
        }
    }

    /// Whether `scheme` from an `Origin` header is valid for `authority` under this audience and
    /// request headers (rejecting `http://` downgrade on HTTPS / public tables).
    fn accepts_origin_scheme(
        &self,
        scheme: &str,
        authority: &str,
        headers: &HeaderMap,
        peer_ip: Option<IpAddr>,
    ) -> bool {
        let origin_https = scheme.eq_ignore_ascii_case("https");
        let trust_forwarded = matches!(self, Self::Table { .. } | Self::PublicPlayers { .. })
            || peer_ip.is_none_or(|ip| ip.is_loopback());
        if trust_forwarded {
            match rightmost_forwarded_proto_https(headers) {
                Ok(Some(true)) if !origin_https => return false,
                Err(()) => return false,
                _ => {}
            }
        }
        match self {
            Self::Table { https: true, .. } => origin_https,
            Self::Table { https: false, .. } => {
                if is_loopback_name(host_name(authority)) {
                    true
                } else {
                    !origin_https
                }
            }
            Self::PublicPlayers { https: true, .. } => {
                origin_https || is_loopback_name(host_name(authority))
            }
            Self::PublicPlayers { https: false, .. } | Self::Developer | Self::Players { .. } => {
                true
            }
        }
    }
}

fn single_header_value(
    headers: &HeaderMap,
    name: impl header::AsHeaderName,
) -> Result<Option<&axum::http::HeaderValue>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    Ok(Some(first))
}

fn header_text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    single_header_value(headers, name)
        .ok()
        .flatten()
        .and_then(|value| value.to_str().ok())
}

/// Applies the developer API's rules to one request for the route at `path`.
pub fn check(method: &Method, path: &str, headers: &HeaderMap) -> Result<(), GuardError> {
    check_for(&Audience::Developer, method, path, headers)
}

/// Applies the rules of the listener that answers `audience` to one request for the route at
/// `path`.
pub fn check_for(
    audience: &Audience,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
) -> Result<(), GuardError> {
    check_for_peer(audience, method, path, headers, None)
}

/// Applies the rules of the listener that answers `audience` to one request for `path`,
/// using `peer_ip` (when known from `ConnectInfo`) to gate trust in `X-Forwarded-Proto`.
pub fn check_for_peer(
    audience: &Audience,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
) -> Result<(), GuardError> {
    let host = header_text(headers, header::HOST).ok_or(GuardError::ForeignHost)?;
    if !audience.accepts(host) {
        return Err(GuardError::ForeignHost);
    }
    // Acting as a seat by its number is the developer's (the `dev` command line), never a phone's.
    if !matches!(audience, Audience::Developer)
        && headers.keys().any(|name| {
            let lower = name.as_str();
            lower.starts_with(crate::seat::key::DEV_HEADER_PREFIX)
                || lower.starts_with(ALT_DEV_HEADER_PREFIX)
        })
    {
        return Err(GuardError::DevHeader);
    }
    if method == Method::GET || method == Method::HEAD {
        return Ok(());
    }
    let body = BodyType::of(path);
    let sent_as_body = header_text(headers, header::CONTENT_TYPE).is_some_and(|content_type| {
        let media_type = content_type.split(';').next().unwrap_or("").trim();
        media_type.eq_ignore_ascii_case(body.media_type())
    });
    if !sent_as_body {
        return Err(body.refusal());
    }
    let origin_header =
        single_header_value(headers, header::ORIGIN).map_err(|()| GuardError::ForeignOrigin)?;
    if let Some(origin_header) = origin_header {
        let origin = origin_header
            .to_str()
            .map_err(|_| GuardError::ForeignOrigin)?;
        let allowed = origin_parts(origin).is_some_and(|(scheme, authority)| {
            audience.accepts(authority)
                && audience.accepts_origin_scheme(scheme, authority, headers, peer_ip)
        });
        if !allowed {
            return Err(GuardError::ForeignOrigin);
        }
    }
    let site_header = single_header_value(headers, "sec-fetch-site")
        .map_err(|()| GuardError::CrossSiteRequest)?;
    if let Some(site_header) = site_header {
        let site = site_header
            .to_str()
            .map_err(|_| GuardError::CrossSiteRequest)?;
        if !matches!(site.trim(), "same-origin" | "none") {
            return Err(GuardError::CrossSiteRequest);
        }
    }
    Ok(())
}

#[cfg(test)]
mod client_ip_tests {
    use std::net::IpAddr;

    use axum::http::{HeaderMap, HeaderValue};

    use super::client_ip_for_peer;

    #[test]
    fn client_ip_for_peer_uses_rightmost_forwarded_only_for_loopback_proxies() {
        let loopback_v4: IpAddr = "127.0.0.1".parse().unwrap();
        let loopback_v6: IpAddr = "::1".parse().unwrap();
        let direct_peer: IpAddr = "198.51.100.50".parse().unwrap();
        let client_a: IpAddr = "203.0.113.10".parse().unwrap();
        let client_b: IpAddr = "203.0.113.11".parse().unwrap();

        let mut xff_a = HeaderMap::new();
        xff_a.insert(
            "x-forwarded-for",
            HeaderValue::from_static("10.0.0.1, 203.0.113.10"),
        );
        let mut xff_b = HeaderMap::new();
        xff_b.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.11"));
        let mut real_ip = HeaderMap::new();
        real_ip.insert("x-real-ip", HeaderValue::from_static("203.0.113.10"));

        // Loopback proxy honors rightmost XFF and falls back to X-Real-IP, then peer_ip.
        assert_eq!(
            client_ip_for_peer(Some(loopback_v4), &xff_a),
            Some(client_a)
        );
        assert_eq!(
            client_ip_for_peer(Some(loopback_v6), &xff_b),
            Some(client_b)
        );
        assert_eq!(
            client_ip_for_peer(Some(loopback_v4), &real_ip),
            Some(client_a)
        );
        assert_eq!(
            client_ip_for_peer(Some(loopback_v4), &HeaderMap::new()),
            Some(loopback_v4)
        );

        // Non-loopback peers cannot spoof X-Forwarded-For or X-Real-IP.
        assert_eq!(
            client_ip_for_peer(Some(direct_peer), &xff_a),
            Some(direct_peer)
        );
        assert_eq!(
            client_ip_for_peer(Some(direct_peer), &real_ip),
            Some(direct_peer)
        );

        // Absent peer_ip never trusts forwarded headers.
        assert_eq!(client_ip_for_peer(None, &xff_a), None);
    }

    #[test]
    fn guard_rejects_duplicate_host_origin_and_sec_fetch_site_headers() {
        use axum::http::{Method, header};

        use super::{Audience, GuardError, check_for};

        let audience = Audience::Developer;

        let mut dup_host = HeaderMap::new();
        dup_host.append(header::HOST, HeaderValue::from_static("127.0.0.1:7891"));
        dup_host.append(header::HOST, HeaderValue::from_static("evil.example"));
        assert_eq!(
            check_for(&audience, &Method::GET, "/play/room", &dup_host),
            Err(GuardError::ForeignHost)
        );

        let mut dup_origin = HeaderMap::new();
        dup_origin.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7891"));
        dup_origin.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        dup_origin.append(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:7891"),
        );
        dup_origin.append(
            header::ORIGIN,
            HeaderValue::from_static("https://attacker.example"),
        );
        assert_eq!(
            check_for(&audience, &Method::POST, "/play/join", &dup_origin),
            Err(GuardError::ForeignOrigin)
        );

        let mut dup_site = HeaderMap::new();
        dup_site.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7891"));
        dup_site.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        dup_site.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
        dup_site.append("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert_eq!(
            check_for(&audience, &Method::POST, "/play/join", &dup_site),
            Err(GuardError::CrossSiteRequest)
        );
    }
}

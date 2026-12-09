//! Where a session's table lives, and which links to it the portal will hand to a browser.
//!
//! Each table has its own host name `<32-hex session>.<table domain>`, so a table page can never
//! read the portal's cookies: the table domain and the portal's host must not share a registrable
//! domain (checked once at boot against the Public Suffix List, `psl`, whose types stay in this
//! module). `check_display` and `check_join` refuse any link that is not exactly the table's own
//! origin, path and query shape, so a bad address from a placement owner never reaches a page
//! (`planning/placement-slices/P0-session-page.md` section 4).

/// Why the table origin could not be configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableOriginError {
    /// A host name with a character outside ASCII (write it as punycode), or an empty label.
    NotAscii,
    /// Not a host name (the table domain is `host` or `host:port`, the portal origin
    /// `scheme://host[:port]`).
    Malformed,
    /// The host is a public suffix itself, or has no registrable domain.
    NoRegistrableDomain,
    /// The portal and the tables share a registrable domain, so their cookies would be shared.
    SameRegistrableDomain,
}

impl std::fmt::Display for TableOriginError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotAscii => "the table domain must be ASCII (punycode)",
            Self::Malformed => "the table domain or portal origin is malformed",
            Self::NoRegistrableDomain => "a host has no registrable domain",
            Self::SameRegistrableDomain => {
                "the table domain and the portal share a registrable domain"
            }
        })
    }
}

impl std::error::Error for TableOriginError {}

/// Why a link was refused; the audit line carries the key, never the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkRefusal {
    Scheme,
    Host,
    Path,
    Query,
    RoomCode,
}

impl LinkRefusal {
    /// The word an audit line carries.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Scheme => "link_scheme",
            Self::Host => "link_host",
            Self::Path => "link_path",
            Self::Query => "link_query",
            Self::RoomCode => "room_code",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scheme {
    Https,
    Http,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Configured {
    scheme: Scheme,
    domain: String,
    /// The port in the address when it is not the scheme's own.
    port: Option<u16>,
}

/// The origin tables are served from: `none` (no link validates, so no table is ever ready) or
/// the configured table domain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableOrigin(Option<Configured>);

/// The one registrable domain of a host, by the Public Suffix List. Nothing of `psl` leaves here.
fn registrable_domain(host: &str) -> Option<String> {
    psl::domain_str(host).map(str::to_owned)
}

/// ASCII lowercase with one trailing dot dropped, or why it is not a host name.
fn canonical_host(text: &str) -> Result<String, TableOriginError> {
    if !text.is_ascii() {
        return Err(TableOriginError::NotAscii);
    }
    let host = text.strip_suffix('.').unwrap_or(text).to_ascii_lowercase();
    let well_formed = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        });
    if well_formed {
        Ok(host)
    } else {
        Err(TableOriginError::Malformed)
    }
}

/// The scheme, host and port of an origin `scheme://host[:port]`.
fn split_origin(origin: &str) -> Result<(Scheme, &str, Option<u16>), TableOriginError> {
    let (scheme, rest) = if let Some(rest) = origin.strip_prefix("https://") {
        (Scheme::Https, rest)
    } else if let Some(rest) = origin.strip_prefix("http://") {
        (Scheme::Http, rest)
    } else {
        return Err(TableOriginError::Malformed);
    };
    let (host, port) = split_port(rest)?;
    Ok((scheme, host, port))
}

fn split_port(authority: &str) -> Result<(&str, Option<u16>), TableOriginError> {
    match authority.split_once(':') {
        None => Ok((authority, None)),
        Some((host, port)) => port
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .map(|port| (host, Some(port)))
            .ok_or(TableOriginError::Malformed),
    }
}

impl TableOrigin {
    /// No table origin is configured: no link validates.
    pub const fn none() -> Self {
        Self(None)
    }

    /// The production origin `https://<session>.<table_domain>[:port]`. `table_domain` is a host
    /// or `host:port`; `portal_origin` is the portal's own `scheme://host[:port]`. Refused when
    /// either host has no registrable domain or both have the same one.
    pub fn configured(table_domain: &str, portal_origin: &str) -> Result<Self, TableOriginError> {
        let (host, port) = split_port(table_domain)?;
        let domain = canonical_host(host)?;
        let (_, portal_host, _) = split_origin(portal_origin)?;
        let portal_host = canonical_host(portal_host)?;
        let tables = registrable_domain(&domain).ok_or(TableOriginError::NoRegistrableDomain)?;
        let portal =
            registrable_domain(&portal_host).ok_or(TableOriginError::NoRegistrableDomain)?;
        if tables == portal {
            return Err(TableOriginError::SameRegistrableDomain);
        }
        Ok(Self(Some(Configured {
            scheme: Scheme::Https,
            domain,
            port: port.filter(|port| *port != 443),
        })))
    }

    /// A preview origin `http://<session>.<domain>:<port>`: the one place `http` is accepted.
    #[cfg(any(test, feature = "test-fakes"))]
    pub fn preview(domain: &str, port: u16) -> Self {
        Self(Some(Configured {
            scheme: Scheme::Http,
            domain: domain.to_ascii_lowercase(),
            port: Some(port),
        }))
    }

    /// Whether an origin is configured (otherwise no link validates).
    pub const fn is_configured(&self) -> bool {
        self.0.is_some()
    }

    /// The absolute address of `path` (with `query`, when it has one) on the session's own host,
    /// or `None` when no origin is configured.
    pub fn url_for(&self, session_hex: &str, path: &str, query: &str) -> Option<String> {
        let configured = self.0.as_ref()?;
        let scheme = match configured.scheme {
            Scheme::Https => "https",
            Scheme::Http => "http",
        };
        let port = configured
            .port
            .map_or_else(String::new, |port| format!(":{port}"));
        let query = if query.is_empty() {
            String::new()
        } else {
            format!("?{query}")
        };
        Some(format!(
            "{scheme}://{session_hex}.{}{port}{path}{query}",
            configured.domain
        ))
    }

    /// The television link: exactly this session's `/tv` with one nonempty `k`.
    pub fn check_display(&self, session_hex: &str, url: &str) -> Result<(), LinkRefusal> {
        let query = self.check_shape(session_hex, url, "/tv")?;
        match query_pairs(query)?.as_slice() {
            [("k", token)] if !token.is_empty() => Ok(()),
            _ => Err(LinkRefusal::Query),
        }
    }

    /// The phones' join link: exactly this session's `/play` with one nonempty `k` and one `code`
    /// that is a room code and equals `room_code`.
    pub fn check_join(
        &self,
        session_hex: &str,
        url: &str,
        room_code: &str,
    ) -> Result<(), LinkRefusal> {
        let query = self.check_shape(session_hex, url, "/play")?;
        let pairs = query_pairs(query)?;
        let mut token = None;
        let mut code = None;
        for (name, value) in &pairs {
            let slot = match *name {
                "k" => &mut token,
                "code" => &mut code,
                _ => return Err(LinkRefusal::Query),
            };
            if slot.replace(*value).is_some() {
                return Err(LinkRefusal::Query);
            }
        }
        if token.is_none_or(str::is_empty) {
            return Err(LinkRefusal::Query);
        }
        match code {
            Some(code) if df_campaign_wire::is_room_code(code) && code == room_code => Ok(()),
            _ => Err(LinkRefusal::RoomCode),
        }
    }

    /// Checks scheme, host, userinfo, fragment and path; the query text is returned.
    fn check_shape<'a>(
        &self,
        session_hex: &str,
        url: &'a str,
        path: &str,
    ) -> Result<&'a str, LinkRefusal> {
        let configured = self.0.as_ref().ok_or(LinkRefusal::Host)?;
        if !url.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(LinkRefusal::Host);
        }
        let scheme = match configured.scheme {
            Scheme::Https => "https://",
            Scheme::Http => "http://",
        };
        let rest = url.strip_prefix(scheme).ok_or(LinkRefusal::Scheme)?;
        if url.contains('#') {
            return Err(LinkRefusal::Query);
        }
        let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(authority_end);
        let port = configured
            .port
            .map_or_else(String::new, |port| format!(":{port}"));
        if authority != format!("{session_hex}.{}{port}", configured.domain) {
            return Err(LinkRefusal::Host);
        }
        let (found_path, query) = tail.split_once('?').unwrap_or((tail, ""));
        if found_path != path {
            return Err(LinkRefusal::Path);
        }
        Ok(query)
    }
}

/// The `name=value` pairs of a query, refusing an empty query, a pair without `=` and any
/// character outside the unreserved set (a signed token is base64url).
fn query_pairs(query: &str) -> Result<Vec<(&str, &str)>, LinkRefusal> {
    if query.is_empty() {
        return Err(LinkRefusal::Query);
    }
    let unreserved = |text: &str| {
        text.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~'))
    };
    query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) if !name.is_empty() && unreserved(name) && unreserved(value) => {
                Ok((name, value))
            }
            _ => Err(LinkRefusal::Query),
        })
        .collect()
}

#[cfg(test)]
#[path = "table_origin_tests.rs"]
mod tests;

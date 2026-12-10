//! Google's published ID-token signing keys: a bounded fetch port, a cache that follows the
//! response lifetime, and RS256 signature verification against the key named by `kid`.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url, redirect::Policy};
use serde::Deserialize;

use df_customer::OAuthFailure;

const CERTS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
const MAXIMUM_RESPONSE_BYTES: usize = 64 * 1024;
const MAXIMUM_KEYS: usize = 16;
const MINIMUM_MODULUS_BYTES: usize = 256;
const MAXIMUM_MODULUS_BYTES: usize = 1024;
/// An unknown `kid` cannot make the verifier refetch more often than this.
const MINIMUM_REFETCH_MS: u64 = 60_000;
/// After a failed refresh, lookups that need one are answered with that failure for this long.
const FAILED_REFETCH_MS: u64 = 5_000;
const MAXIMUM_CACHE_S: u64 = 86_400;
/// How long keys read from a file are reused.
const FILE_REREAD_S: u64 = 60;
/// Shorter than the token exchange's own deadline, so a slow key fetch fails inside it.
const FETCH_DEADLINE: Duration = Duration::from_secs(4);

/// Raw published key document and how long its publisher allows it to be reused.
pub struct FetchedKeys {
    /// The key document (a JWKS), at most 64 KiB.
    pub body: Vec<u8>,
    /// Seconds the publisher allows reuse, never extended; capped at one day. Zero (or an absent
    /// `max-age`) means the keys serve only the request that fetched them.
    pub max_age_s: u64,
}

/// A key fetch in flight; failures are typed [`OAuthFailure`]s.
pub type KeyCall<'a> = Pin<Box<dyn Future<Output = Result<FetchedKeys, OAuthFailure>> + Send + 'a>>;

/// Port to the key publisher; the real adapter is [`CertsEndpoint`], tests use `fake_keys`.
///
/// Implementations return the raw key document; parsing, `kid` lookup, caching and rotation
/// refetches belong to the verifier. A fetch must not retry past its own deadline.
pub trait KeySource: Send + Sync + 'static {
    /// Fetches the publisher's current key document. One bounded attempt, no retries; failures
    /// are typed (`Unavailable`, `Timeout`, `Oversize`).
    fn fetch(&self) -> KeyCall<'_>;
}

#[derive(Clone)]
pub(super) struct SigningKey {
    kid: String,
    public_key: Vec<u8>,
}

impl SigningKey {
    pub(super) fn verify(
        &self,
        signing_input: &[u8],
        signature: &[u8],
    ) -> Result<(), OAuthFailure> {
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &self.public_key)
            .verify(signing_input, signature)
            .map_err(|_| OAuthFailure::Rejected)
    }
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: String,
    kty: String,
    alg: Option<String>,
    r#use: Option<String>,
    n: String,
    e: String,
}

/// The usable RS256 signing keys of a JWKS (RFC 7517 5): every other entry (another key type, a
/// key for another use, an entry missing what RSA needs, a malformed modulus) is skipped, so one
/// unusable key never breaks sign-in with the others.
fn parse_keys(body: &[u8]) -> Result<Vec<SigningKey>, OAuthFailure> {
    if body.len() > MAXIMUM_RESPONSE_BYTES {
        return Err(OAuthFailure::Oversize);
    }
    let document: Jwks = serde_json::from_slice(body).map_err(|_| OAuthFailure::Malformed)?;
    if document.keys.len() > MAXIMUM_KEYS {
        return Err(OAuthFailure::Oversize);
    }
    Ok(document
        .keys
        .into_iter()
        .filter_map(|entry| serde_json::from_value::<Jwk>(entry).ok())
        .filter(|key| {
            key.kty == "RSA"
                && key.alg.as_deref().is_none_or(|alg| alg == "RS256")
                && key.r#use.as_deref().is_none_or(|usage| usage == "sig")
        })
        .filter_map(|key| {
            let modulus = significant(URL_SAFE_NO_PAD.decode(&key.n).ok()?);
            let exponent = significant(URL_SAFE_NO_PAD.decode(&key.e).ok()?);
            // An RSA modulus is odd and has the size the verifier accepts, counted in bits from
            // its highest set bit; the public exponent is odd, at least three, and fits four
            // bytes.
            let modulus_bits = modulus
                .first()
                .map_or(0, |high| modulus.len() * 8 - high.leading_zeros() as usize);
            ((MINIMUM_MODULUS_BYTES * 8..=MAXIMUM_MODULUS_BYTES * 8).contains(&modulus_bits)
                && modulus.last().is_some_and(|byte| byte & 1 == 1)
                && !exponent.is_empty()
                && exponent.len() <= 4
                && exponent.last().is_some_and(|byte| byte & 1 == 1)
                && exponent != [1])
            .then(|| SigningKey {
                kid: key.kid,
                public_key: rsa_public_key_der(&modulus, &exponent),
            })
        })
        // A `kid` names one key: of several usable entries the first stays, and an unusable
        // entry never hides a usable one (it was dropped above).
        .fold(Vec::new(), |mut kept: Vec<SigningKey>, key| {
            if !kept.iter().any(|held| held.kid == key.kid) {
                kept.push(key);
            }
            kept
        }))
}

/// The big-endian number without its leading zero bytes.
fn significant(mut bytes: Vec<u8>) -> Vec<u8> {
    let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
    bytes.drain(..zeros);
    bytes
}

/// PKCS#1 `RSAPublicKey ::= SEQUENCE { modulus INTEGER, publicExponent INTEGER }`.
fn rsa_public_key_der(modulus: &[u8], exponent: &[u8]) -> Vec<u8> {
    let mut body = der_unsigned_integer(modulus);
    body.extend(der_unsigned_integer(exponent));
    let mut out = vec![0x30];
    der_length(&mut out, body.len());
    out.extend(body);
    out
}

fn der_unsigned_integer(value: &[u8]) -> Vec<u8> {
    let start = value
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(value.len() - 1);
    let digits = &value[start..];
    let pad = digits[0] & 0x80 != 0;
    let mut out = vec![0x02];
    der_length(&mut out, digits.len() + usize::from(pad));
    out.extend(pad.then_some(0));
    out.extend_from_slice(digits);
    out
}

fn der_length(out: &mut Vec<u8>, length: usize) {
    if length < 0x80 {
        out.push(length as u8);
    } else {
        let bytes = length.to_be_bytes();
        let significant = &bytes[bytes.iter().position(|byte| *byte != 0).unwrap_or(7)..];
        out.push(0x80 | significant.len() as u8);
        out.extend_from_slice(significant);
    }
}

struct Cache {
    keys: Vec<SigningKey>,
    /// Monotonic milliseconds when the fetch that produced the keys was requested.
    requested_at: u64,
    expires_at: u64,
}

/// The most recent failed refresh: when it ended and why it failed.
#[derive(Clone, Copy)]
struct Failure {
    ended_at: u64,
    cause: OAuthFailure,
}

/// What one refresh produced, shared by everyone who waited for it.
type FlightResult = Arc<Result<Vec<SigningKey>, OAuthFailure>>;

/// The refresh in flight: its result appears once, when it ends.
type Flight = tokio::sync::watch::Receiver<Option<FlightResult>>;

#[derive(Default)]
struct State {
    cache: Option<Cache>,
    failure: Option<Failure>,
    in_flight: Option<Flight>,
    /// The task of the refresh in flight; the cache owns it and ends it when dropped.
    task: Option<tokio::task::JoinHandle<()>>,
}

/// Cached key set. A fetch happens when the set has expired, or when a token names a `kid`
/// the cache lacks and the last fetch is older than the minimum interval (rotation).
///
/// Freshness is judged at lookup time, read from the cache's own clock, never from the caller's
/// earlier timestamp. There is at most one refresh in flight, run as one task of its own that ends
/// within [`FETCH_DEADLINE`]; every caller that needs a refresh waits on that one, and a caller
/// that gives up (its own deadline) just stops waiting, so callers never add tasks or fetches. The
/// task stores its result either way. A fresh cached key is served without waiting for any
/// refresh. A failed refresh is remembered from the moment it ended, and every lookup that needs a
/// refresh is answered with that failure for [`FAILED_REFETCH_MS`] after it, so an outage costs one
/// fetch per interval however long each fetch takes. Keys published without a reuse lifetime
/// (`no-store`, `no-cache`) serve only the callers waiting on the request that fetched them and are
/// never held.
pub(super) struct Keys {
    inner: Arc<Inner>,
}

struct Inner {
    source: Arc<dyn KeySource>,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    state: std::sync::Mutex<State>,
}

/// Milliseconds since the first reading; monotonic, so a wall-clock step cannot lengthen an entry.
fn monotonic_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    u64::try_from(
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

/// What a lookup decided.
enum Lookup {
    Key(SigningKey),
    /// The cache is fresh and lacks the `kid`, and rotation refetching is not yet allowed.
    Unknown,
    /// A refresh failed too recently to try again.
    Failed(OAuthFailure),
    /// Wait for this refresh.
    Wait(Flight),
}

impl Keys {
    pub(super) fn new(source: Arc<dyn KeySource>) -> Self {
        Self::with_clock(source, Arc::new(monotonic_ms))
    }

    /// `clock` reads monotonic milliseconds.
    pub(super) fn with_clock(
        source: Arc<dyn KeySource>,
        clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                source,
                clock,
                state: std::sync::Mutex::new(State::default()),
            }),
        }
    }

    pub(super) async fn key_for(&self, kid: &str) -> Result<SigningKey, OAuthFailure> {
        let mut flight = match self.inner.decide(kid) {
            Lookup::Key(key) => return Ok(key),
            Lookup::Unknown => return Err(OAuthFailure::Rejected),
            Lookup::Failed(cause) => return Err(cause),
            Lookup::Wait(flight) => flight,
        };
        let result = flight
            .wait_for(Option::is_some)
            .await
            .map_err(|_| OAuthFailure::Unavailable)?
            .clone()
            .ok_or(OAuthFailure::Unavailable)?;
        match &*result {
            Ok(keys) => keys
                .iter()
                .find(|key| key.kid == kid)
                .cloned()
                .ok_or(OAuthFailure::Rejected),
            Err(cause) => Err(*cause),
        }
    }
}

impl Drop for Keys {
    /// Ends the refresh still in flight, if any: callers waiting on it are told the keys are
    /// unavailable.
    fn drop(&mut self) {
        let task = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .task
            .take();
        if let Some(task) = task {
            task.abort();
        }
    }
}

impl Inner {
    /// Reads the cache and, when a refresh is due and none is in flight, starts the one task.
    fn decide(self: &Arc<Self>, kid: &str) -> Lookup {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = (self.clock)();
        let needs_fetch = match state.cache.as_ref() {
            None => true,
            Some(held) if now >= held.expires_at => true,
            Some(held) => {
                if let Some(key) = held.keys.iter().find(|key| key.kid == kid) {
                    return Lookup::Key(key.clone());
                }
                now.saturating_sub(held.requested_at) >= MINIMUM_REFETCH_MS
            }
        };
        if !needs_fetch {
            return Lookup::Unknown;
        }
        if let Some(flight) = &state.in_flight {
            return Lookup::Wait(flight.clone());
        }
        if let Some(failure) = state.failure
            && now.saturating_sub(failure.ended_at) < FAILED_REFETCH_MS
        {
            return Lookup::Failed(failure.cause);
        }
        let (sender, receiver) = tokio::sync::watch::channel(None);
        state.in_flight = Some(receiver.clone());
        let inner = self.clone();
        state.task = Some(tokio::spawn(async move { inner.refresh(sender).await }));
        Lookup::Wait(receiver)
    }

    /// The one refresh: fetches, stores the keys or the failure, and wakes the waiters.
    async fn refresh(&self, sender: tokio::sync::watch::Sender<Option<FlightResult>>) {
        let requested_at = (self.clock)();
        let fetched = match tokio::time::timeout(FETCH_DEADLINE, self.source.fetch()).await {
            // A document with no usable key is a failed refresh: it must not replace keys that
            // still verify, nor suppress the next attempt for the rotation interval.
            Ok(Ok(fetched)) => parse_keys(&fetched.body)
                .and_then(|keys| {
                    if keys.is_empty() {
                        Err(OAuthFailure::Malformed)
                    } else {
                        Ok(keys)
                    }
                })
                .map(|keys| (keys, fetched.max_age_s)),
            Ok(Err(cause)) => Err(cause),
            Err(_) => Err(OAuthFailure::Timeout),
        };
        let result: FlightResult = match fetched {
            Ok((keys, max_age_s)) => {
                let mut state = self.lock();
                state.failure = None;
                // Freshness counts from when the request started, so download and parse time
                // earn the entry nothing; no reuse lifetime means nothing is held at all.
                state.cache = (max_age_s > 0).then(|| Cache {
                    keys: keys.clone(),
                    requested_at,
                    expires_at: requested_at
                        .saturating_add(max_age_s.min(MAXIMUM_CACHE_S).saturating_mul(1000)),
                });
                state.in_flight = None;
                Arc::new(Ok(keys))
            }
            Err(cause) => {
                let mut state = self.lock();
                state.failure = Some(Failure {
                    ended_at: (self.clock)(),
                    cause,
                });
                state.in_flight = None;
                Arc::new(Err(cause))
            }
        };
        let _ = sender.send(Some(result));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Google's certificate endpoint with the same bounds as the token exchange.
///
/// Constructed only by [`crate::Google::new`].
pub struct CertsEndpoint {
    client: Client,
    url: Url,
}

impl CertsEndpoint {
    pub(super) fn new() -> Result<Self, super::ConfigError> {
        Ok(Self {
            client: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(3))
                .read_timeout(Duration::from_secs(5))
                .timeout(FETCH_DEADLINE)
                .build()
                .map_err(|_| super::ConfigError::Transport)?,
            url: Url::parse(CERTS_URL).map_err(|_| super::ConfigError::Invalid)?,
        })
    }
}

impl KeySource for CertsEndpoint {
    fn fetch(&self) -> KeyCall<'_> {
        Box::pin(async move {
            let mut response = self
                .client
                .get(self.url.clone())
                .send()
                .await
                .map_err(super::client::transport_failure)?;
            if response.status() != reqwest::StatusCode::OK {
                return Err(OAuthFailure::Unavailable);
            }
            let values = |name: reqwest::header::HeaderName| -> Vec<String> {
                response
                    .headers()
                    .get_all(name)
                    .iter()
                    .map(|value| value.to_str().unwrap_or("").to_owned())
                    .collect()
            };
            let cache_control = values(reqwest::header::CACHE_CONTROL);
            let age = values(reqwest::header::AGE);
            let max_age_s = reuse_seconds(
                &cache_control.iter().map(String::as_str).collect::<Vec<_>>(),
                &age.iter().map(String::as_str).collect::<Vec<_>>(),
            );
            let mut body = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(super::client::transport_failure)?
            {
                if body.len().saturating_add(chunk.len()) > MAXIMUM_RESPONSE_BYTES {
                    return Err(OAuthFailure::Oversize);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(FetchedKeys { body, max_age_s })
        })
    }
}

/// Keys from a JWKS file, for environments that mirror Google's keys.
pub struct JwksFile {
    path: std::path::PathBuf,
}

impl JwksFile {
    pub(super) fn new(path: std::path::PathBuf) -> Self {
        Self { path }
    }
}

impl KeySource for JwksFile {
    fn fetch(&self) -> KeyCall<'_> {
        Box::pin(async move {
            use tokio::io::AsyncReadExt;
            let file = tokio::fs::File::open(&self.path)
                .await
                .map_err(|_| OAuthFailure::Unavailable)?;
            // One byte past the limit proves the file is too big without ever holding more,
            // whatever happens to the file while it is read.
            let mut body = Vec::new();
            file.take(MAXIMUM_RESPONSE_BYTES as u64 + 1)
                .read_to_end(&mut body)
                .await
                .map_err(|_| OAuthFailure::Unavailable)?;
            if body.len() > MAXIMUM_RESPONSE_BYTES {
                return Err(OAuthFailure::Oversize);
            }
            Ok(FetchedKeys {
                body,
                max_age_s: FILE_REREAD_S,
            })
        })
    }
}

/// Seconds the response may still be reused (RFC 9111), as the most restrictive reading of every
/// `Cache-Control` field and every `Age` field: zero for any `no-store` or `no-cache` (with or
/// without field names), for an absent or unreadable `max-age`, and for an unreadable `Age`;
/// otherwise the smallest `max-age` minus the largest `Age`.
fn reuse_seconds(cache_control: &[&str], age: &[&str]) -> u64 {
    let mut max_age: Option<u64> = None;
    for directive in cache_control
        .iter()
        .flat_map(|field| field.split(','))
        .map(|directive| directive.trim().to_ascii_lowercase())
    {
        if directive == "no-store" || directive.starts_with("no-cache") {
            return 0;
        }
        if let Some(seconds) = directive.strip_prefix("max-age=") {
            let Ok(seconds) = seconds.trim_matches('"').parse::<u64>() else {
                return 0;
            };
            max_age = Some(max_age.map_or(seconds, |held| held.min(seconds)));
        }
    }
    let mut oldest = 0;
    for value in age.iter().flat_map(|field| field.split(',')) {
        match value.trim().parse::<u64>() {
            Ok(seconds) => oldest = oldest.max(seconds),
            Err(_) => return 0,
        }
    }
    max_age.unwrap_or(0).saturating_sub(oldest)
}

#[cfg(test)]
mod tests {
    use super::reuse_seconds;

    #[test]
    fn reuse_follows_cache_control_and_age() {
        assert_eq!(reuse_seconds(&["public, max-age=300"], &[]), 300);
        assert_eq!(reuse_seconds(&["max-age=300"], &["120"]), 180);
        assert_eq!(reuse_seconds(&["max-age=30"], &["90"]), 0);
        assert_eq!(reuse_seconds(&["max-age=300, no-cache"], &[]), 0);
        assert_eq!(reuse_seconds(&["no-store, max-age=300"], &[]), 0);
        assert_eq!(reuse_seconds(&["public"], &[]), 0);
        assert_eq!(reuse_seconds(&[], &[]), 0);
        assert_eq!(reuse_seconds(&["max-age=soon"], &[]), 0);
    }

    #[test]
    fn reuse_takes_the_most_restrictive_of_every_field() {
        assert_eq!(reuse_seconds(&["max-age=300", "max-age=60"], &[]), 60);
        assert_eq!(reuse_seconds(&["max-age=300", "no-cache"], &[]), 0);
        assert_eq!(reuse_seconds(&["max-age=300", "no-cache=\"x\""], &[]), 0);
        assert_eq!(reuse_seconds(&["max-age=300"], &["10", "100"]), 200);
        assert_eq!(reuse_seconds(&["max-age=300"], &["10, 100"]), 200);
        assert_eq!(reuse_seconds(&["max-age=300"], &["10", "later"]), 0);
        assert_eq!(reuse_seconds(&["MAX-AGE=300, No-Store"], &[]), 0);
    }
}

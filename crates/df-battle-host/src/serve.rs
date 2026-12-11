//! `df-battle serve`, the development host: loads the catalog, lays each level's grid and serves
//! the play and dev routes on loopback until Ctrl-C, with open seats (any phone plays any hero).
//! Battles start when the page first asks for a level's state.
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::catalog::{CatalogError, LevelCatalog};
use crate::finisher::{self, settings::FinisherSetup};
use crate::hand::seats::{BATTLE_SEAT_SECRET_ENV, HeroSeats, OpenSeats, SignedBattleSeats};
use crate::narration::{self, DEFAULT_CACHE_DIRECTORY, Narration};
use crate::options::ServeOptions;
use crate::party::{PartyError, hero_names, read_party};
use crate::routes::{BattleHost, BattleSettings, dev_router, play_router};
use crate::tempo::compose::{self, DEFAULT_COMPOSED_DIRECTORY, MusicComposer};

/// Maximum concurrent open HTTP/WebSocket TCP connections accepted by `df-battle serve`.
pub const MAX_CONCURRENT_CONNECTIONS: usize = 256;
/// Maximum concurrent open TCP connections allowed from a single peer IP address.
pub const MAX_CONNECTIONS_PER_IP: usize = 32;
/// Maximum time allowed for a new TCP connection to finish sending its initial HTTP header block.
pub const HTTP_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum idle time between read/write progress on a non-WebSocket HTTP/1.1 connection.
pub const HTTP_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
/// Hard maximum wall-clock lifetime for a non-WebSocket HTTP/1.1 connection (slow-body /
/// keep-alive pinning protection).
pub const HTTP_MAX_CONNECTION_LIFETIME: Duration = Duration::from_secs(60);
/// Maximum idle time between read/write frames on an upgraded WebSocket connection.
pub const WS_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
/// Explicit opt-in environment variable (`=1`) required to bind non-loopback in dev mode.
pub const ALLOW_UNSAFE_DEV_BIND_ENV: &str = "DF_ALLOW_UNSAFE_DEV_BIND";

const WS_SWITCHING_PREFIX: &[u8] = b"HTTP/1.1 101 ";

/// Refuses non-loopback binds in development mode unless `DF_ALLOW_UNSAFE_DEV_BIND=1` is set.
pub(crate) fn check_dev_bind(
    production: bool,
    bind: IpAddr,
    allow_unsafe_env: Option<&str>,
) -> Result<(), ServeError> {
    if !production && !bind.is_loopback() {
        let allowed = allow_unsafe_env.is_some_and(|value| value.trim() == "1");
        if !allowed {
            return Err(ServeError::UnsafeDevBind(bind));
        }
    }
    Ok(())
}

/// Selects the seat-authorization policy: production mode or any configured
/// [`BATTLE_SEAT_SECRET_ENV`] enforces [`SignedBattleSeats`] (failing closed if invalid/missing);
/// local development without a secret retains [`OpenSeats`].
pub(crate) fn select_seats(production: bool, secret_env: Option<&str>) -> Arc<dyn HeroSeats> {
    let has_env = secret_env.is_some_and(|value| !value.trim().is_empty());
    if production || has_env {
        Arc::new(SignedBattleSeats::new(secret_env))
    } else {
        Arc::new(OpenSeats)
    }
}

/// Advances a `\r\n\r\n` header-end detector across `bytes`, returning `true` once seen.
fn advance_header_end(state: &mut u8, bytes: &[u8]) -> bool {
    for &byte in bytes {
        *state = match (*state, byte) {
            (0, b'\r') => 1,
            (1, b'\n') => 2,
            (1, b'\r') => 1,
            (2, b'\r') => 3,
            (3, b'\n') => return true,
            (3, b'\r') => 1,
            _ => 0,
        };
    }
    false
}

/// Tracks active TCP connections per peer IP so one host cannot exhaust global slots.
struct PerIpConnections {
    max_per_ip: usize,
    counts: Mutex<HashMap<IpAddr, usize>>,
}

impl PerIpConnections {
    fn new(max_per_ip: usize) -> Self {
        Self {
            max_per_ip: max_per_ip.max(1),
            counts: Mutex::new(HashMap::new()),
        }
    }

    fn try_acquire(self: &Arc<Self>, ip: IpAddr) -> Option<IpConnectionGuard> {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = counts.entry(ip).or_insert(0);
        if *entry >= self.max_per_ip {
            return None;
        }
        *entry += 1;
        Some(IpConnectionGuard {
            tracker: Arc::clone(self),
            ip,
        })
    }
}

/// RAII per-IP connection slot guard released automatically when [`PermittedStream`] drops.
struct IpConnectionGuard {
    tracker: Arc<PerIpConnections>,
    ip: IpAddr,
}

impl Drop for IpConnectionGuard {
    fn drop(&mut self) {
        let mut counts = self
            .tracker
            .counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.ip) {
            if *count <= 1 {
                counts.remove(&self.ip);
            } else {
                *count -= 1;
            }
        }
    }
}

/// TCP stream holding owned global and per-IP concurrency permits released on drop, enforcing an
/// initial HTTP header read timeout, post-header idle read/write timeout, and non-WebSocket
/// connection lifetime cap (Slowloris, stalled-body, and keep-alive pinning protection).
pub(crate) struct PermittedStream {
    inner: TcpStream,
    _permit: OwnedSemaphorePermit,
    _ip_guard: IpConnectionGuard,
    header_deadline: Option<Pin<Box<tokio::time::Sleep>>>,
    header_end_state: u8,
    idle_deadline: Option<Pin<Box<tokio::time::Sleep>>>,
    lifetime_deadline: Option<Pin<Box<tokio::time::Sleep>>>,
    http_idle_timeout: Duration,
    http_max_lifetime: Duration,
    ws_idle_timeout: Duration,
    is_websocket: bool,
    response_checked: bool,
    response_prefix: [u8; WS_SWITCHING_PREFIX.len()],
    response_prefix_len: usize,
}

impl PermittedStream {
    fn current_idle_timeout(&self) -> Duration {
        if self.is_websocket {
            self.ws_idle_timeout
        } else {
            self.http_idle_timeout
        }
    }

    fn reset_idle_deadline(&mut self) {
        let next = Instant::now() + self.current_idle_timeout();
        if let Some(deadline) = self.idle_deadline.as_mut() {
            deadline.as_mut().reset(next);
        } else {
            self.idle_deadline = Some(Box::pin(tokio::time::sleep_until(next)));
        }
    }

    fn check_post_header_deadlines(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        if let Some(deadline) = self.idle_deadline.as_mut()
            && deadline.as_mut().poll(cx).is_ready()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "HTTP idle timeout",
            ));
        }
        if let Some(deadline) = self.lifetime_deadline.as_mut()
            && deadline.as_mut().poll(cx).is_ready()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "HTTP connection lifetime exceeded",
            ));
        }
        Ok(())
    }

    /// Sniffs the server's first HTTP response line so only genuinely accepted `101 Switching
    /// Protocols` WebSocket upgrades switch to the long WS idle timeout (spoofed `Upgrade:`
    /// headers on normal HTTP routes cannot bypass HTTP idle/lifetime caps).
    fn note_response_bytes(&mut self, bytes: &[u8]) {
        if self.response_checked || bytes.is_empty() {
            return;
        }
        let remaining = self.response_prefix.len() - self.response_prefix_len;
        let take = bytes.len().min(remaining);
        self.response_prefix[self.response_prefix_len..self.response_prefix_len + take]
            .copy_from_slice(&bytes[..take]);
        self.response_prefix_len += take;
        if self.response_prefix_len >= self.response_prefix.len() || bytes[..take].contains(&b'\n')
        {
            self.response_checked = true;
            if self.response_prefix[..self.response_prefix_len]
                .eq_ignore_ascii_case(WS_SWITCHING_PREFIX)
            {
                self.is_websocket = true;
                self.lifetime_deadline = None;
            }
        }
    }
}

impl AsyncRead for PermittedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                let after = buf.filled().len();
                if after > before {
                    if self.header_deadline.is_some() {
                        let mut state = self.header_end_state;
                        let finished = advance_header_end(&mut state, &buf.filled()[before..after]);
                        self.header_end_state = state;
                        if finished {
                            self.header_deadline = None;
                            self.reset_idle_deadline();
                            if !self.is_websocket {
                                self.lifetime_deadline =
                                    Some(Box::pin(tokio::time::sleep(self.http_max_lifetime)));
                            }
                        } else if let Some(deadline) = self.header_deadline.as_mut()
                            && deadline.as_mut().poll(cx).is_ready()
                        {
                            return Poll::Ready(Err(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "HTTP header read timeout",
                            )));
                        }
                    } else {
                        self.reset_idle_deadline();
                        if let Err(error) = self.check_post_header_deadlines(cx) {
                            return Poll::Ready(Err(error));
                        }
                    }
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Pending => {
                if let Some(deadline) = self.header_deadline.as_mut()
                    && deadline.as_mut().poll(cx).is_ready()
                {
                    return Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "HTTP header read timeout",
                    )));
                }
                if let Err(error) = self.check_post_header_deadlines(cx) {
                    return Poll::Ready(Err(error));
                }
                Poll::Pending
            }
        }
    }
}

impl AsyncWrite for PermittedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match Pin::new(&mut self.inner).poll_write(cx, buf) {
            Poll::Ready(Ok(written)) => {
                if written > 0 {
                    self.note_response_bytes(&buf[..written]);
                    if self.header_deadline.is_none() {
                        self.reset_idle_deadline();
                    }
                }
                Poll::Ready(Ok(written))
            }
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Pending => {
                if let Err(error) = self.check_post_header_deadlines(cx) {
                    return Poll::Ready(Err(error));
                }
                Poll::Pending
            }
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// `TcpListener` wrapper capping global and per-IP concurrent TCP connections and enforcing HTTP
/// header, idle, and lifetime timeouts on each accepted stream.
pub(crate) struct BoundedTcpListener {
    inner: TcpListener,
    permits: Arc<Semaphore>,
    per_ip: Arc<PerIpConnections>,
    header_timeout: Duration,
    idle_timeout: Duration,
    max_http_lifetime: Duration,
}

impl BoundedTcpListener {
    pub(crate) fn new(inner: TcpListener, max_connections: usize) -> Self {
        Self::with_header_timeout(inner, max_connections, HTTP_HEADER_READ_TIMEOUT)
    }

    pub(crate) fn with_header_timeout(
        inner: TcpListener,
        max_connections: usize,
        header_timeout: Duration,
    ) -> Self {
        Self {
            inner,
            permits: Arc::new(Semaphore::new(max_connections.max(1))),
            per_ip: Arc::new(PerIpConnections::new(MAX_CONNECTIONS_PER_IP)),
            header_timeout,
            idle_timeout: HTTP_IDLE_TIMEOUT,
            max_http_lifetime: HTTP_MAX_CONNECTION_LIFETIME,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_limits(
        inner: TcpListener,
        max_connections: usize,
        max_per_ip: usize,
        header_timeout: Duration,
        idle_timeout: Duration,
        max_http_lifetime: Duration,
    ) -> (Self, Arc<Semaphore>) {
        let permits = Arc::new(Semaphore::new(max_connections.max(1)));
        let listener = Self {
            inner,
            permits: Arc::clone(&permits),
            per_ip: Arc::new(PerIpConnections::new(max_per_ip)),
            header_timeout,
            idle_timeout,
            max_http_lifetime,
        };
        (listener, permits)
    }
}

#[derive(Clone, Copy, Debug)]
struct BattlePeerAddr(SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, BoundedTcpListener>>
    for BattlePeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, BoundedTcpListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

fn with_battle_peer_connect_info(router: axum::Router) -> axum::Router {
    router.layer(axum::middleware::from_fn(
        |mut req: axum::http::Request<axum::body::Body>, next: axum::middleware::Next| async move {
            if let Some(axum::extract::ConnectInfo(BattlePeerAddr(addr))) = req
                .extensions()
                .get::<axum::extract::ConnectInfo<BattlePeerAddr>>()
                .copied()
            {
                req.extensions_mut()
                    .insert(axum::extract::ConnectInfo(addr));
            }
            next.run(req).await
        },
    ))
}

impl axum::serve::Listener for BoundedTcpListener {
    type Io = PermittedStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let permit = self
                .permits
                .clone()
                .acquire_owned()
                .await
                .expect("connection semaphore is never closed");
            let (stream, addr) = axum::serve::Listener::accept(&mut self.inner).await;
            let Some(ip_guard) = self.per_ip.try_acquire(addr.ip()) else {
                drop(stream);
                drop(permit);
                continue;
            };
            let _ = stream.set_nodelay(true);
            return (
                PermittedStream {
                    inner: stream,
                    _permit: permit,
                    _ip_guard: ip_guard,
                    header_deadline: Some(Box::pin(tokio::time::sleep(self.header_timeout))),
                    header_end_state: 0,
                    idle_deadline: None,
                    lifetime_deadline: None,
                    http_idle_timeout: self.idle_timeout,
                    http_max_lifetime: self.max_http_lifetime,
                    ws_idle_timeout: WS_IDLE_TIMEOUT,
                    is_websocket: false,
                    response_checked: false,
                    response_prefix: [0; WS_SWITCHING_PREFIX.len()],
                    response_prefix_len: 0,
                },
                addr,
            );
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// Why the host could not serve.
#[derive(Debug)]
pub enum ServeError {
    Catalog(CatalogError),
    /// The port could not be bound or the server failed.
    Listen(std::io::Error),
    /// Laying the levels' grids stopped before it finished.
    Loading,
    Party(PartyError),
    /// Development mode refused to bind a non-loopback interface without explicit opt-in.
    UnsafeDevBind(IpAddr),
}

impl fmt::Display for ServeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(error) => write!(formatter, "{error}"),
            Self::Listen(error) => write!(formatter, "cannot serve: {error}"),
            Self::Loading => formatter.write_str("loading the levels stopped"),
            Self::Party(error) => write!(formatter, "{error}"),
            Self::UnsafeDevBind(bind) => write!(
                formatter,
                "refusing non-loopback dev bind {bind}; pass --prod or set \
                 {ALLOW_UNSAFE_DEV_BIND_ENV}=1"
            ),
        }
    }
}

impl std::error::Error for ServeError {}

/// Logs the heroes read from the party's sheets.
pub fn log_party(heroes: &[serde_json::Value]) {
    df_observe::record_audit_line(
        "BATTLE",
        format!(
            "BATTLE party loaded heroes={} names={}",
            heroes.len(),
            hero_names(heroes).join(",")
        ),
    );
}

/// Every route of the development host: the play routes and the dev controls.
pub fn dev_server_router(host: Arc<BattleHost>) -> axum::Router {
    play_router(Arc::clone(&host)).merge(dev_router(host))
}

/// Production-safe routes only: play routes, gRPC stream, and health/readiness probes (no
/// `/dev/battle/*` and no `/mcp`).
pub fn prod_server_router(host: Arc<BattleHost>) -> axum::Router {
    play_router(host)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

/// Serves until Ctrl-C or SIGTERM.
pub async fn run_serve(options: ServeOptions) -> Result<(), ServeError> {
    let ServeOptions {
        bind,
        port,
        levels_directory,
        package_directory,
        assets_directory,
        seed,
        tick_ms,
        party,
        replays_directory,
        preset,
        production,
    } = options;
    let allow_unsafe = std::env::var(ALLOW_UNSAFE_DEV_BIND_ENV).ok();
    check_dev_bind(production, bind, allow_unsafe.as_deref())?;
    let heroes = match &party {
        Some(path) => read_party(path).map_err(ServeError::Party)?,
        None => Vec::new(),
    };
    if party.is_some() {
        log_party(&heroes);
    }
    // New battle music under its budget (`tempo::compose`); off with DF_BATTLE_MUSIC_COMPOSE=off.
    compose::install(Arc::new(MusicComposer::from_environment(PathBuf::from(
        DEFAULT_COMPOSED_DIRECTORY,
    ))));
    // The DM narrates aloud (`narration`); on with DF_BATTLE_NARRATION=on.
    if let Some(narrator) =
        Narration::from_environment(&assets_directory, PathBuf::from(DEFAULT_CACHE_DIRECTORY))
    {
        narration::install(Arc::new(narrator));
    }
    // The feature events the effect library has a look for, read again when it is saved.
    crate::vfx::install(&assets_directory);
    let settings = BattleSettings {
        assets_directory,
        seed,
        tick: Duration::from_millis(u64::from(tick_ms)),
        preset,
        party,
        replays_directory: replays_directory.clone(),
    };
    // Finishing-move clips: off unless DF_BATTLE_FINISHER says fake or fal (`finisher::settings`).
    let finisher = finisher::start(
        FinisherSetup::read(|name| std::env::var(name).ok().filter(|value| !value.is_empty())),
        &settings.assets_directory,
    )
    .await;
    let seat_secret = std::env::var(BATTLE_SEAT_SECRET_ENV).ok();
    let seats = select_seats(production, seat_secret.as_deref());
    let host = tokio::task::spawn_blocking(move || {
        let catalog = LevelCatalog::load(&levels_directory).map_err(ServeError::Catalog)?;
        Ok(
            BattleHost::new(catalog, settings, package_directory, heroes, seats)
                .with_spend_ledger(crate::spend::ledger())
                .with_finisher(finisher),
        )
    })
    .await
    .map_err(|_| ServeError::Loading)??;
    let address = SocketAddr::new(bind, port);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(ServeError::Listen)?;
    let listener = BoundedTcpListener::new(listener, MAX_CONCURRENT_CONNECTIONS);
    df_observe::record_audit_line(
        "BATTLE",
        format!(
            "BATTLE serve port={port} mode={} levels={} seed={seed} tick_ms={tick_ms} replays={:?}",
            if production { "prod" } else { "dev" },
            host.catalog().levels().len(),
            replays_directory.display().to_string()
        ),
    );
    let router = with_battle_peer_connect_info(if production {
        prod_server_router(Arc::new(host))
    } else {
        dev_server_router(Arc::new(host))
    });
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<BattlePeerAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .map_err(ServeError::Listen)?;
    df_observe::record_audit_line("BATTLE", "BATTLE stopped".to_owned());
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue};
    use df_battle_hand::wire::HandError;

    use super::*;
    use crate::hand::seats::{BATTLE_SEAT_GRANT_HEADER, sign_battle_seat_grant};

    #[tokio::test]
    async fn select_seats_enforces_signed_fail_closed_in_prod_and_when_secret_set() {
        let headers = HeaderMap::new();

        // Production without secret fails closed.
        let prod_no_secret = select_seats(true, None);
        assert_eq!(
            prod_no_secret.check(&headers, "lvl", "hero").await,
            Err(HandError::NotYourHero)
        );

        // Dev without secret keeps OpenSeats.
        let dev_open = select_seats(false, None);
        assert_eq!(dev_open.check(&headers, "lvl", "hero").await, Ok(()));

        // Dev with secret configured enforces SignedBattleSeats.
        let secret = "0123456789abcdef-seat-secret";
        let dev_signed = select_seats(false, Some(secret));
        assert_eq!(
            dev_signed.check(&headers, "lvl", "hero").await,
            Err(HandError::NotYourHero)
        );
        let grant = sign_battle_seat_grant(secret, 1, "hero", u64::MAX).expect("grant");
        let mut authed = HeaderMap::new();
        authed.insert(
            BATTLE_SEAT_GRANT_HEADER,
            HeaderValue::from_str(&grant).expect("header"),
        );
        assert_eq!(dev_signed.check(&authed, "lvl", "hero").await, Ok(()));
    }

    #[test]
    fn check_dev_bind_blocks_non_loopback_dev_unless_explicitly_opted_in() {
        let loopback: IpAddr = "127.0.0.1".parse().expect("ip");
        let any_v4: IpAddr = "0.0.0.0".parse().expect("ip");
        let any_v6: IpAddr = "::".parse().expect("ip");

        assert!(check_dev_bind(false, loopback, None).is_ok());
        assert!(check_dev_bind(true, any_v4, None).is_ok());
        assert!(check_dev_bind(true, any_v6, None).is_ok());

        assert!(matches!(
            check_dev_bind(false, any_v4, None),
            Err(ServeError::UnsafeDevBind(ip)) if ip == any_v4
        ));
        assert!(matches!(
            check_dev_bind(false, any_v6, Some("0")),
            Err(ServeError::UnsafeDevBind(ip)) if ip == any_v6
        ));
        assert!(check_dev_bind(false, any_v4, Some("1")).is_ok());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bounded_listener_enforces_http_header_read_timeout_and_releases_slot() {
        use axum::routing::get;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let raw = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = raw.local_addr().expect("addr");
        let listener = BoundedTcpListener::with_header_timeout(raw, 1, Duration::from_millis(80));
        let router = axum::Router::new().route("/ping", get(|| async { "pong" }));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        // Slowloris client sends partial HTTP headers without `\r\n\r\n` and stalls.
        let mut slow = TcpStream::connect(address).await.expect("connect");
        slow.write_all(b"GET /ping HTTP/1.1\r\nHost: loc")
            .await
            .expect("write partial");
        let mut buf = [0u8; 64];
        let read = tokio::time::timeout(Duration::from_secs(2), slow.read(&mut buf))
            .await
            .expect("header timeout closes connection promptly");
        assert!(
            matches!(read, Ok(0) | Err(_)),
            "stalled header connection must be dropped: {read:?}"
        );
        drop(slow);

        // The single connection permit is freed, so a normal HTTP request succeeds.
        let mut fast = TcpStream::connect(address).await.expect("connect fast");
        fast.write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .expect("write fast");
        let mut resp = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), fast.read_to_end(&mut resp))
            .await
            .expect("fast response arrives")
            .expect("read fast");
        let text = String::from_utf8_lossy(&resp);
        assert!(text.contains("200 OK"), "unexpected response: {text}");
        assert!(text.ends_with("pong"), "unexpected body: {text}");
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bounded_listener_enforces_per_ip_cap_without_exhausting_global_pool() {
        use axum::routing::get;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let raw = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = raw.local_addr().expect("addr");
        let (listener, global_permits) = BoundedTcpListener::with_limits(
            raw,
            4,
            2,
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_secs(30),
        );
        let router = axum::Router::new().route("/ping", get(|| async { "pong" }));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        // Open 2 keep-alive connections from 127.0.0.1 (hitting per-IP cap=2 while global cap=4).
        let req = b"GET /ping HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let mut held1 = TcpStream::connect(address).await.expect("connect 1");
        held1.write_all(req).await.expect("write 1");
        let mut buf = [0u8; 256];
        let n1 = held1.read(&mut buf).await.expect("read 1");
        assert!(String::from_utf8_lossy(&buf[..n1]).contains("200 OK"));

        let mut held2 = TcpStream::connect(address).await.expect("connect 2");
        held2.write_all(req).await.expect("write 2");
        let n2 = held2.read(&mut buf).await.expect("read 2");
        assert!(String::from_utf8_lossy(&buf[..n2]).contains("200 OK"));

        // Global pool still retains 2 free slots for other peers (one of which may already be
        // pre-acquired by the idle `accept()` loop waiting for the next TCP connection).
        assert!(
            matches!(global_permits.available_permits(), 1 | 2),
            "unexpected available global permits: {}",
            global_permits.available_permits()
        );

        // A 3rd simultaneous connection from the same IP is immediately closed.
        let mut excess = TcpStream::connect(address).await.expect("connect 3");
        let _ = excess.write_all(req).await;
        let read3 = tokio::time::timeout(Duration::from_secs(2), excess.read(&mut buf))
            .await
            .expect("excess connection closes promptly");
        assert!(
            matches!(read3, Ok(0) | Err(_)),
            "per-IP cap must close 3rd connection: {read3:?}"
        );
        drop(excess);
        assert!(
            matches!(global_permits.available_permits(), 1 | 2),
            "rejected excess connection must release its global permit: {}",
            global_permits.available_permits()
        );

        // Dropping one held connection frees the per-IP slot so a fresh request succeeds.
        drop(held1);
        let mut recovered = None;
        for _ in 0..40 {
            let mut probe = TcpStream::connect(address).await.expect("connect probe");
            if probe
                .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .await
                .is_ok()
            {
                let mut resp = Vec::new();
                if tokio::time::timeout(Duration::from_secs(1), probe.read_to_end(&mut resp))
                    .await
                    .is_ok_and(|res| res.is_ok())
                    && String::from_utf8_lossy(&resp).contains("200 OK")
                {
                    recovered = Some(resp);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            recovered.is_some(),
            "releasing a held connection must free its per-IP permit"
        );
        drop(held2);
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bounded_listener_closes_idle_keep_alive_and_stalled_body_and_releases_permits() {
        use axum::routing::{get, post};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let raw = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = raw.local_addr().expect("addr");
        let (listener, _global_permits) = BoundedTcpListener::with_limits(
            raw,
            1,
            1,
            Duration::from_millis(200),
            Duration::from_millis(80),
            Duration::from_secs(5),
        );
        let router = axum::Router::new()
            .route("/healthz", get(|| async { "ok" }))
            .route("/submit", post(|body: String| async move { body }));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        // 1. Idle HTTP/1.1 keep-alive connection after GET /healthz must close on idle timeout.
        let mut keep_alive = TcpStream::connect(address)
            .await
            .expect("connect keepalive");
        keep_alive
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .expect("write keepalive");
        let mut buf = [0u8; 256];
        let n = tokio::time::timeout(Duration::from_secs(2), keep_alive.read(&mut buf))
            .await
            .expect("healthz reply arrives")
            .expect("read healthz");
        assert!(String::from_utf8_lossy(&buf[..n]).contains("200 OK"));
        let closed = tokio::time::timeout(Duration::from_secs(2), keep_alive.read(&mut buf))
            .await
            .expect("idle keep-alive closes promptly");
        assert!(
            matches!(closed, Ok(0) | Err(_)),
            "idle keep-alive connection must be dropped: {closed:?}"
        );
        drop(keep_alive);

        // 2. Stalled-body POST (complete headers, truncated body) must close on idle timeout.
        let mut stalled = TcpStream::connect(address).await.expect("connect stalled");
        stalled
            .write_all(
                b"POST /submit HTTP/1.1\r\nHost: localhost\r\n\
                  Content-Length: 100\r\n\r\npartial",
            )
            .await
            .expect("write stalled post");
        let mut stalled_resp = Vec::new();
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            stalled.read_to_end(&mut stalled_resp),
        )
        .await
        .expect("stalled body closes promptly");
        assert!(
            !String::from_utf8_lossy(&stalled_resp).contains("200 OK"),
            "stalled body POST must not succeed: {}",
            String::from_utf8_lossy(&stalled_resp)
        );
        drop(stalled);

        // 3. The single slot was released after both timeouts so a normal request succeeds.
        let mut fast = TcpStream::connect(address).await.expect("connect fast");
        fast.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .expect("write fast");
        let mut resp = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), fast.read_to_end(&mut resp))
            .await
            .expect("fast response arrives")
            .expect("read fast");
        let text = String::from_utf8_lossy(&resp);
        assert!(text.contains("200 OK"), "unexpected response: {text}");
        assert!(text.ends_with("ok"), "unexpected body: {text}");
        server.abort();
    }
}

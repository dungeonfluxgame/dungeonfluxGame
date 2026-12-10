//! df-docker-proxy: listens on a unix socket for the trusted runner, checks every request against the policy, and forwards
//! the allowed ones to the Docker daemon's socket. One request per connection (`Connection: close`), bounded head and
//! body, bounded concurrency. It reads the digest allow-list on every request, so a verified release takes effect at once
//! and an image removed from the list stops being startable at once.
//!
//! usage: df-docker-proxy --listen /run/dungeonflux/runner/docker.sock --docker /var/run/docker.sock \
//!                        --allowed-images /etc/dungeonflux/allowed-images
//! The allow-list file has lines `key=reference`; the proxy takes the `campaign-runtime` lines.
//! STATUS: the policy and the HTTP framing are unit-tested (cargo test); the socket server below has NOT been run
//! (it needs Linux and a Docker daemon).

#[cfg(any(unix, test))]
mod connection_slots {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Dedicated capacity for non-`/wait` control requests (`create`, `start`, `stop`, `kill`,
    /// `delete`, `stats`, `json`, `_ping`).
    pub const MAX_CONTROL_CONNECTIONS: usize = 32;
    /// Cap on concurrent blocking `/wait` requests (covers `max_slot = 99` plus reconnect margin)
    /// so `/wait` calls can never starve control slots.
    pub const MAX_WAIT_CONNECTIONS: usize = 128;
    #[cfg(test)]
    pub const MAX_CONNECTIONS: usize = MAX_CONTROL_CONNECTIONS + MAX_WAIT_CONNECTIONS;

    /// RAII reservation guard: decrements its slot counter on normal return and on panic unwind.
    #[derive(Debug)]
    pub struct SlotGuard {
        counter: Arc<AtomicUsize>,
    }

    impl Drop for SlotGuard {
        fn drop(&mut self) {
            self.counter.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn try_increment(counter: &AtomicUsize, limit: usize) -> bool {
        let mut current = counter.load(Ordering::Acquire);
        loop {
            if current >= limit {
                return false;
            }
            match counter.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(observed) => current = observed,
            }
        }
    }

    #[derive(Clone, Debug)]
    pub struct ConnectionSlots {
        total: Arc<AtomicUsize>,
        wait: Arc<AtomicUsize>,
        max_total: usize,
        max_wait: usize,
    }

    impl ConnectionSlots {
        pub fn new(max_control: usize, max_wait: usize) -> Self {
            Self {
                total: Arc::new(AtomicUsize::new(0)),
                wait: Arc::new(AtomicUsize::new(0)),
                max_total: max_control + max_wait,
                max_wait,
            }
        }

        #[cfg(unix)]
        pub fn standard() -> Self {
            Self::new(MAX_CONTROL_CONNECTIONS, MAX_WAIT_CONNECTIONS)
        }

        pub fn try_acquire_connection(&self) -> Option<SlotGuard> {
            try_increment(&self.total, self.max_total).then(|| SlotGuard {
                counter: Arc::clone(&self.total),
            })
        }

        pub fn try_acquire_wait(&self) -> Option<SlotGuard> {
            try_increment(&self.wait, self.max_wait).then(|| SlotGuard {
                counter: Arc::clone(&self.wait),
            })
        }

        #[cfg(test)]
        pub fn active_connections(&self) -> usize {
            self.total.load(Ordering::Acquire)
        }

        #[cfg(test)]
        pub fn active_waits(&self) -> usize {
            self.wait.load(Ordering::Acquire)
        }
    }
}

#[cfg(any(unix, test))]
mod deadline_io {
    use df_docker_proxy::http::MAX_HEAD_BYTES;
    use std::io::{self, Read, Write};
    use std::time::{Duration, Instant};

    pub const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
    pub const BODY_TIMEOUT: Duration = Duration::from_secs(10);
    #[cfg(unix)]
    pub const UPSTREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
    pub const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
    #[cfg(unix)]
    pub const CONTROL_RELAY_TIMEOUT: Duration = Duration::from_secs(60);
    #[cfg(unix)]
    pub const WAIT_RELAY_TIMEOUT: Duration = Duration::from_secs(330);

    pub trait DeadlineStream: Read {
        fn set_deadline_timeout(&mut self, timeout: Duration) -> io::Result<()>;
    }

    pub trait RelayRead: Read {
        fn set_relay_read_timeout(&mut self, timeout: Duration) -> io::Result<()>;
    }

    pub trait RelayWrite: Write {
        fn set_relay_write_timeout(&mut self, timeout: Duration) -> io::Result<()>;
    }

    fn remaining_until(deadline: Instant, message: &'static str) -> io::Result<Duration> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, message));
        }
        Ok(remaining)
    }

    pub fn read_head_with_timeout<S: DeadlineStream>(
        stream: &mut S,
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut head = Vec::with_capacity(1024);
        let mut byte = [0u8; 1];
        while head.len() < MAX_HEAD_BYTES {
            let remaining = remaining_until(deadline, "request head timed out")?;
            stream.set_deadline_timeout(remaining)?;
            match stream.read(&mut byte) {
                Ok(1) => {
                    head.push(byte[0]);
                    if head.ends_with(b"\r\n\r\n") {
                        return Ok(head);
                    }
                }
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "connection closed inside the request head",
                    ));
                }
                Ok(_) => unreachable!("single-byte buffer cannot read more than one byte"),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "request head timed out",
                    ));
                }
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "request head too large",
        ))
    }

    pub fn read_body_with_timeout<S: DeadlineStream>(
        stream: &mut S,
        len: usize,
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        let mut body = vec![0u8; len];
        if len == 0 {
            return Ok(body);
        }
        let deadline = Instant::now() + timeout;
        let mut offset = 0;
        while offset < len {
            let remaining = remaining_until(deadline, "request body timed out")?;
            stream.set_deadline_timeout(remaining)?;
            match stream.read(&mut body[offset..]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "short request body",
                    ));
                }
                Ok(n) => offset += n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "request body timed out",
                    ));
                }
                Err(err) => return Err(err),
            }
        }
        Ok(body)
    }

    /// Relays the upstream response to the client within a bounded wall-clock deadline.
    pub fn relay_with_deadline<R: RelayRead, W: RelayWrite>(
        upstream: &mut R,
        client: &mut W,
        budget: Duration,
    ) -> io::Result<u64> {
        let deadline = Instant::now() + budget;
        let mut buf = [0u8; 8192];
        let mut copied = 0u64;
        loop {
            let remaining = remaining_until(deadline, "response relay timed out")?;
            upstream.set_relay_read_timeout(remaining)?;
            let n = match upstream.read(&mut buf) {
                Ok(0) => return Ok(copied),
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "response relay timed out",
                    ));
                }
                Err(err) => return Err(err),
            };
            let mut written = 0;
            while written < n {
                let remaining = remaining_until(deadline, "response relay timed out")?;
                client.set_relay_write_timeout(remaining.min(CLIENT_WRITE_TIMEOUT))?;
                match client.write(&buf[written..n]) {
                    Ok(0) => {
                        return Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "client closed during response relay",
                        ));
                    }
                    Ok(w) => written += w,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err)
                        if matches!(
                            err.kind(),
                            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "response relay timed out",
                        ));
                    }
                    Err(err) => return Err(err),
                }
            }
            copied += n as u64;
        }
    }
}

#[cfg(unix)]
mod server {
    use crate::connection_slots::ConnectionSlots;
    use crate::deadline_io::{
        BODY_TIMEOUT, CLIENT_WRITE_TIMEOUT, CONTROL_RELAY_TIMEOUT, DeadlineStream, HEAD_TIMEOUT,
        RelayRead, RelayWrite, UPSTREAM_WRITE_TIMEOUT, WAIT_RELAY_TIMEOUT, read_body_with_timeout,
        read_head_with_timeout, relay_with_deadline,
    };
    use df_docker_proxy::http::{forward_head_with_target, parse_head, refusal_response};
    use df_docker_proxy::policy::{FsProbe, Policy, canonical_request};
    use std::fs::DirBuilder;
    use std::io::{self, Write};
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    impl DeadlineStream for UnixStream {
        fn set_deadline_timeout(&mut self, timeout: Duration) -> io::Result<()> {
            self.set_read_timeout(Some(timeout))
        }
    }

    impl RelayRead for UnixStream {
        fn set_relay_read_timeout(&mut self, timeout: Duration) -> io::Result<()> {
            self.set_read_timeout(Some(timeout))
        }
    }

    impl RelayWrite for UnixStream {
        fn set_relay_write_timeout(&mut self, timeout: Duration) -> io::Result<()> {
            self.set_write_timeout(Some(timeout))
        }
    }

    struct Settings {
        listen: String,
        docker: String,
        allowed_images: String,
    }

    fn settings() -> Result<Settings, String> {
        let mut listen = None;
        let mut docker = None;
        let mut allowed = None;
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--listen" => listen = Some(value),
                "--docker" => docker = Some(value),
                "--allowed-images" => allowed = Some(value),
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(Settings {
            listen: listen.ok_or("--listen is required")?,
            docker: docker.ok_or("--docker is required")?,
            allowed_images: allowed.ok_or("--allowed-images is required")?,
        })
    }

    fn read_allowed(path: &str) -> Vec<String> {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.lines()
            .filter_map(|line| line.strip_prefix("campaign-runtime="))
            .map(|r| r.trim().to_string())
            .collect()
    }

    fn read_head(stream: &mut UnixStream) -> io::Result<Vec<u8>> {
        read_head_with_timeout(stream, HEAD_TIMEOUT)
    }

    fn read_body(stream: &mut UnixStream, len: usize) -> io::Result<Vec<u8>> {
        read_body_with_timeout(stream, len, BODY_TIMEOUT)
    }

    fn reject_over_limit(mut stream: UnixStream) {
        // Non-blocking best-effort write so a stalled peer can never block the accept thread.
        let _ = stream.set_nonblocking(true);
        let _ = stream.write(&refusal_response("too many connections"));
    }

    /// Binds a Unix socket inside a private `0700` staging directory, sets its permissions to
    /// `0660`, and atomically renames it into `listen_path` so there is never a window where the
    /// live socket has world-accessible permissions.
    pub(crate) fn bind_socket_atomically(listen_path: &Path) -> Result<UnixListener, String> {
        let parent = listen_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| {
                format!(
                    "listen path has no parent directory: {}",
                    listen_path.display()
                )
            })?;
        let pid = std::process::id();
        let mut stage_dir = None;
        for attempt in 0..64u32 {
            let candidate = parent.join(format!(".df-docker-proxy-bind-{pid}-{attempt}"));
            match DirBuilder::new().mode(0o700).create(&candidate) {
                Ok(()) => {
                    stage_dir = Some(candidate);
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(format!(
                        "cannot create private bind directory {}: {err}",
                        candidate.display()
                    ));
                }
            }
        }
        let stage_dir = stage_dir.ok_or_else(|| {
            format!(
                "cannot allocate private bind directory in {}",
                parent.display()
            )
        })?;
        let staged_socket = stage_dir.join("docker.sock");
        let result = (|| -> Result<UnixListener, String> {
            let listener = UnixListener::bind(&staged_socket)
                .map_err(|e| format!("cannot listen on {}: {e}", listen_path.display()))?;
            // Only the runner's group may connect: socket is 0660 before it becomes visible.
            std::fs::set_permissions(&staged_socket, std::fs::Permissions::from_mode(0o660))
                .map_err(|e| e.to_string())?;
            std::fs::rename(&staged_socket, listen_path)
                .map_err(|e| format!("cannot move socket into {}: {e}", listen_path.display()))?;
            Ok(listener)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&staged_socket);
        }
        let _ = std::fs::remove_dir(&stage_dir);
        result
    }

    fn handle(mut client: UnixStream, settings: &Settings, slots: &ConnectionSlots) {
        let _ = client.set_write_timeout(Some(CLIENT_WRITE_TIMEOUT));
        let raw = match read_head(&mut client) {
            Ok(raw) => raw,
            Err(err) => {
                let reason = match err.kind() {
                    io::ErrorKind::TimedOut => "request head timed out",
                    io::ErrorKind::InvalidData => "request head too large",
                    _ => "connection closed inside the request head",
                };
                let _ = client.write_all(&refusal_response(reason));
                return;
            }
        };
        let head = match parse_head(&raw) {
            Ok(head) => head,
            Err(why) => {
                eprintln!("df-docker-proxy: refused: {}", why.0);
                let _ = client.write_all(&refusal_response(why.0));
                return;
            }
        };
        let body = match read_body(&mut client, head.content_length) {
            Ok(body) => body,
            Err(err) => {
                let reason = if err.kind() == io::ErrorKind::TimedOut {
                    "request body timed out"
                } else {
                    "short request body"
                };
                let _ = client.write_all(&refusal_response(reason));
                return;
            }
        };
        let policy = Policy::standard(read_allowed(&settings.allowed_images), Arc::new(FsProbe));
        // Forward only the canonical target and canonical JSON body validated by the policy.
        let canonical = match canonical_request(&policy, &head.method, &head.target, &body) {
            Ok(canonical) => canonical,
            Err(refusal) => {
                eprintln!(
                    "df-docker-proxy: refused {} {}: {}",
                    head.method,
                    head.target.split('?').next().unwrap_or(""),
                    refusal.0
                );
                let _ = client.write_all(&refusal_response(&refusal.0));
                return;
            }
        };
        // Reserve a dedicated `/wait` slot so blocking waits can never starve control calls.
        let _wait_guard = if canonical.is_wait {
            match slots.try_acquire_wait() {
                Some(guard) => Some(guard),
                None => {
                    let _ = client.write_all(&refusal_response("too many wait connections"));
                    return;
                }
            }
        } else {
            None
        };
        let mut upstream = match UnixStream::connect(&settings.docker) {
            Ok(upstream) => upstream,
            Err(error) => {
                eprintln!("df-docker-proxy: cannot reach the Docker daemon: {error}");
                let _ = client.write_all(&refusal_response("the Docker daemon is unreachable"));
                return;
            }
        };
        let _ = upstream.set_write_timeout(Some(UPSTREAM_WRITE_TIMEOUT));
        let forwarded_head =
            forward_head_with_target(&head.method, &canonical.target, canonical.body.len());
        if upstream
            .write_all(&forwarded_head)
            .and_then(|_| upstream.write_all(&canonical.body))
            .is_err()
        {
            return;
        }
        let relay_budget = if canonical.is_wait || canonical.is_stop {
            WAIT_RELAY_TIMEOUT
        } else {
            CONTROL_RELAY_TIMEOUT
        };
        // The daemon closes the connection after the response (Connection: close).
        let _ = relay_with_deadline(&mut upstream, &mut client, relay_budget);
    }

    pub fn run() -> Result<(), String> {
        let settings = Arc::new(settings()?);
        let listener = bind_socket_atomically(Path::new(&settings.listen))?;
        let slots = ConnectionSlots::standard();
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let Some(conn_guard) = slots.try_acquire_connection() else {
                reject_over_limit(stream);
                continue;
            };
            let settings = Arc::clone(&settings);
            let slots_for_thread = slots.clone();
            if std::thread::Builder::new()
                .spawn(move || {
                    let _guard = conn_guard;
                    handle(stream, &settings, &slots_for_thread);
                })
                .is_err()
            {
                eprintln!("df-docker-proxy: failed to spawn connection handler thread");
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn main() {
    if let Err(message) = server::run() {
        eprintln!("df-docker-proxy: {message}");
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!(
        "df-docker-proxy serves a unix socket and runs on Linux only; the policy is tested with `cargo test`."
    );
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use crate::connection_slots::{
        ConnectionSlots, MAX_CONNECTIONS, MAX_CONTROL_CONNECTIONS, MAX_WAIT_CONNECTIONS,
    };
    use crate::deadline_io::{
        BODY_TIMEOUT, DeadlineStream, HEAD_TIMEOUT, RelayRead, RelayWrite, read_body_with_timeout,
        read_head_with_timeout, relay_with_deadline,
    };
    use std::io::{self, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    impl DeadlineStream for TcpStream {
        fn set_deadline_timeout(&mut self, timeout: Duration) -> io::Result<()> {
            self.set_read_timeout(Some(timeout))
        }
    }

    impl RelayRead for TcpStream {
        fn set_relay_read_timeout(&mut self, timeout: Duration) -> io::Result<()> {
            self.set_read_timeout(Some(timeout))
        }
    }

    impl RelayWrite for TcpStream {
        fn set_relay_write_timeout(&mut self, timeout: Duration) -> io::Result<()> {
            self.set_write_timeout(Some(timeout))
        }
    }

    #[test]
    fn read_head_enforces_total_wall_clock_deadline_against_slow_drip() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let writer_stop = Arc::clone(&stop);

        // Drip 1 byte every 50 ms for up to 1000 ms: each gap is well below the 200 ms budget,
        // so only a total wall-clock deadline cuts off this slowloris peer.
        let writer = thread::spawn(move || {
            let (mut peer, _) = listener.accept().expect("accept");
            for _ in 0..20 {
                if writer_stop.load(Ordering::Relaxed) || peer.write_all(b"A").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        let started = Instant::now();
        let err = read_head_with_timeout(&mut client, Duration::from_millis(200))
            .expect_err("slow drip must time out");
        let elapsed = started.elapsed();

        stop.store(true, Ordering::Relaxed);
        drop(client);
        writer.join().expect("writer thread");

        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(
            elapsed < Duration::from_millis(800),
            "total deadline did not cut off slow drip: elapsed={elapsed:?}"
        );
    }

    #[test]
    fn read_body_enforces_total_wall_clock_deadline_against_slow_drip() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let writer_stop = Arc::clone(&stop);

        let writer = thread::spawn(move || {
            let (mut peer, _) = listener.accept().expect("accept");
            for _ in 0..20 {
                if writer_stop.load(Ordering::Relaxed) || peer.write_all(b"x").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        let started = Instant::now();
        let err = read_body_with_timeout(&mut client, 32, Duration::from_millis(200))
            .expect_err("slow body drip must time out");
        let elapsed = started.elapsed();

        stop.store(true, Ordering::Relaxed);
        drop(client);
        writer.join().expect("writer thread");

        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(
            elapsed < Duration::from_millis(800),
            "body deadline did not cut off slow drip: elapsed={elapsed:?}"
        );
    }

    #[test]
    fn read_head_and_body_succeed_within_deadline() {
        assert!(!HEAD_TIMEOUT.is_zero() && HEAD_TIMEOUT <= Duration::from_secs(15));
        assert!(!BODY_TIMEOUT.is_zero() && BODY_TIMEOUT <= Duration::from_secs(15));

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let writer = thread::spawn(move || {
            let (mut peer, _) = listener.accept().expect("accept");
            peer.write_all(b"POST /containers/x/start HTTP/1.1\r\nContent-Length: 5\r\n\r\nhello")
                .expect("write request");
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        let head = read_head_with_timeout(&mut client, HEAD_TIMEOUT).expect("read head");
        assert_eq!(
            head,
            b"POST /containers/x/start HTTP/1.1\r\nContent-Length: 5\r\n\r\n"
        );
        let body = read_body_with_timeout(&mut client, 5, BODY_TIMEOUT).expect("read body");
        assert_eq!(body, b"hello");

        writer.join().expect("writer thread");
    }

    #[test]
    fn slot_guard_releases_on_drop_and_panic() {
        assert_eq!(
            MAX_CONNECTIONS,
            MAX_CONTROL_CONNECTIONS + MAX_WAIT_CONNECTIONS
        );
        assert!(MAX_WAIT_CONNECTIONS > 99);
        assert!(MAX_CONTROL_CONNECTIONS >= 16);

        let slots = ConnectionSlots::new(2, 2);
        {
            let _g1 = slots.try_acquire_connection().expect("first slot");
            assert_eq!(slots.active_connections(), 1);
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _g2 = slots.try_acquire_connection().expect("second slot");
                let _w1 = slots.try_acquire_wait().expect("wait slot");
                assert_eq!(slots.active_connections(), 2);
                assert_eq!(slots.active_waits(), 1);
                panic!("simulated worker panic");
            }));
            assert!(panicked.is_err());
            assert_eq!(slots.active_connections(), 1);
            assert_eq!(slots.active_waits(), 0);
        }
        assert_eq!(slots.active_connections(), 0);
        assert_eq!(slots.active_waits(), 0);
    }

    #[test]
    fn wait_connections_never_starve_control_slots() {
        let slots = ConnectionSlots::new(3, 4);
        let mut wait_guards = Vec::new();
        for _ in 0..4 {
            let conn = slots.try_acquire_connection().expect("connection slot");
            let wait = slots.try_acquire_wait().expect("wait slot");
            wait_guards.push((conn, wait));
        }
        // Wait pool is now full, so an extra /wait is rejected.
        assert!(slots.try_acquire_wait().is_none());
        assert_eq!(slots.active_waits(), 4);

        // Control connections still have their full dedicated capacity (3).
        let mut control_guards = Vec::new();
        for _ in 0..3 {
            control_guards.push(
                slots
                    .try_acquire_connection()
                    .expect("control slot must remain available"),
            );
        }
        assert_eq!(slots.active_connections(), 7);
        assert!(slots.try_acquire_connection().is_none());

        drop(control_guards);
        drop(wait_guards);
        assert_eq!(slots.active_connections(), 0);
        assert_eq!(slots.active_waits(), 0);
    }

    #[test]
    fn relay_with_deadline_cuts_off_slow_drip_upstream() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").expect("bind upstream");
        let upstream_addr = upstream_listener.local_addr().expect("upstream addr");
        let client_listener = TcpListener::bind("127.0.0.1:0").expect("bind client");
        let client_addr = client_listener.local_addr().expect("client addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_writer = Arc::clone(&stop);

        let upstream_writer = thread::spawn(move || {
            let (mut peer, _) = upstream_listener.accept().expect("accept upstream");
            for _ in 0..20 {
                if stop_writer.load(Ordering::Relaxed) || peer.write_all(b"chunk").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let client_reader = thread::spawn(move || {
            let (mut peer, _) = client_listener.accept().expect("accept client");
            let mut sink = Vec::new();
            let _ = io::Read::read_to_end(&mut peer, &mut sink);
            sink
        });

        let mut upstream = TcpStream::connect(upstream_addr).expect("connect upstream");
        let mut client = TcpStream::connect(client_addr).expect("connect client");
        let started = Instant::now();
        let err = relay_with_deadline(&mut upstream, &mut client, Duration::from_millis(200))
            .expect_err("slow upstream drip must time out");
        let elapsed = started.elapsed();

        stop.store(true, Ordering::Relaxed);
        drop(upstream);
        drop(client);
        upstream_writer.join().expect("upstream writer");
        let received = client_reader.join().expect("client reader");

        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(!received.is_empty());
        assert!(
            elapsed < Duration::from_millis(800),
            "relay deadline did not cut off slow drip: elapsed={elapsed:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bind_socket_atomically_sets_0660_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("df-docker-proxy-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let sock_path = dir.join("docker.sock");
        let listener =
            crate::server::bind_socket_atomically(&sock_path).expect("atomic bind succeeds");
        let mode = std::fs::symlink_metadata(&sock_path)
            .expect("socket metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o660);
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

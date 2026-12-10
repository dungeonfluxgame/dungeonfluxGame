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
mod deadline_io {
    use df_docker_proxy::http::MAX_HEAD_BYTES;
    use std::io::{self, Read};
    use std::time::{Duration, Instant};

    pub const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
    pub const BODY_TIMEOUT: Duration = Duration::from_secs(10);

    pub trait DeadlineStream: Read {
        fn set_deadline_timeout(&mut self, timeout: Duration) -> io::Result<()>;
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
}

#[cfg(unix)]
mod server {
    use crate::deadline_io::{
        BODY_TIMEOUT, DeadlineStream, HEAD_TIMEOUT, read_body_with_timeout, read_head_with_timeout,
    };
    use df_docker_proxy::http::{forward_head, parse_head, refusal_response};
    use df_docker_proxy::policy::{FsProbe, Policy, canonical_body};
    use std::io::{self, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    const MAX_CONNECTIONS: usize = 16;

    impl DeadlineStream for UnixStream {
        fn set_deadline_timeout(&mut self, timeout: Duration) -> io::Result<()> {
            self.set_read_timeout(Some(timeout))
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

    fn handle(mut client: UnixStream, settings: &Settings) {
        let _ = client.set_write_timeout(Some(Duration::from_secs(30)));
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
        // The body that is forwarded is the canonical serialisation of what the policy checked (never the received bytes), with its
        // own Content-Length: duplicate keys, escapes and odd spacing cannot make the daemon decode something else.
        let forwarded_body = match canonical_body(&policy, &head.method, &head.target, &body) {
            Ok(forwarded) => forwarded,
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
        let mut upstream = match UnixStream::connect(&settings.docker) {
            Ok(upstream) => upstream,
            Err(error) => {
                eprintln!("df-docker-proxy: cannot reach the Docker daemon: {error}");
                let _ = client.write_all(&refusal_response("the Docker daemon is unreachable"));
                return;
            }
        };
        let _ = upstream.set_read_timeout(Some(Duration::from_secs(330)));
        if upstream
            .write_all(&forward_head(&head, forwarded_body.len()))
            .and_then(|_| upstream.write_all(&forwarded_body))
            .is_err()
        {
            return;
        }
        // The daemon closes the connection after the response (Connection: close); relay it unchanged.
        let _ = std::io::copy(&mut upstream, &mut client);
    }

    pub fn run() -> Result<(), String> {
        let settings = Arc::new(settings()?);
        let _ = std::fs::remove_file(&settings.listen);
        let listener = UnixListener::bind(&settings.listen)
            .map_err(|e| format!("cannot listen on {}: {e}", settings.listen))?;
        // Only the runner's group may connect: the socket is 0660 and the directory is owned by the runner's group.
        std::fs::set_permissions(&settings.listen, std::fs::Permissions::from_mode(0o660))
            .map_err(|e| e.to_string())?;
        let active = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                active.fetch_sub(1, Ordering::SeqCst);
                let mut stream = stream;
                let _ = stream.write_all(&refusal_response("too many connections"));
                continue;
            }
            let settings = Arc::clone(&settings);
            let active = Arc::clone(&active);
            std::thread::spawn(move || {
                handle(stream, &settings);
                active.fetch_sub(1, Ordering::SeqCst);
            });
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
    use crate::deadline_io::{
        BODY_TIMEOUT, DeadlineStream, HEAD_TIMEOUT, read_body_with_timeout, read_head_with_timeout,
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
}

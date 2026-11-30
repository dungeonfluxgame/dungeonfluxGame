use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use super::{StopSignals, Timeouts, serve};

const LIMIT: usize = 4;
/// How long a connection may take to send a request head in these tests.
const HEADER_TIMEOUT: Duration = Duration::from_millis(300);

/// `start_with` deadlines no test reaches.
async fn start() -> (
    u16,
    Arc<AtomicUsize>,
    watch::Sender<bool>,
    watch::Sender<bool>,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    start_with(Timeouts {
        header: Duration::from_secs(60),
        write_stall: Duration::from_secs(60),
    })
    .await
}

/// Serves a one-route router with `LIMIT` connections and the given header deadline, and returns
/// its port, the most connection tasks it held at once, and the senders that stop it.
async fn start_with(
    timeouts: Timeouts,
) -> (
    u16,
    Arc<AtomicUsize>,
    watch::Sender<bool>,
    watch::Sender<bool>,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("binds");
    let port = listener.local_addr().expect("an address").port();
    let (graceful, graceful_signal) = watch::channel(false);
    let (cut, cut_signal) = watch::channel(false);
    let most = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&most);
    let routes = Router::new().route("/", get(|| async { "ok" }));
    let serving = tokio::spawn(serve(
        listener,
        routes,
        StopSignals {
            graceful: graceful_signal,
            cut: cut_signal,
        },
        LIMIT,
        timeouts,
        move |held| {
            seen.fetch_max(held, Ordering::Relaxed);
        },
    ));
    (port, most, graceful, cut, serving)
}

async fn get_once(port: u16) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connects");
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .expect("sends");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("reads");
    answer
}

#[tokio::test]
async fn many_short_connections_do_not_grow_what_the_listener_holds() {
    let (port, most, graceful, _cut, serving) = start().await;

    for _ in 0..300 {
        assert!(get_once(port).await.contains("200"));
    }

    assert!(
        most.load(Ordering::Relaxed) <= LIMIT,
        "the listener held {} connection tasks",
        most.load(Ordering::Relaxed)
    );
    graceful.send(true).expect("stops");
    assert!(serving.await.expect("ends").is_ok());
}

#[tokio::test]
async fn connections_past_the_limit_wait_until_one_ends() {
    let (port, most, graceful, cut, serving) = start().await;
    let mut held = Vec::new();
    for _ in 0..LIMIT {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connects");
        // A request that keeps its connection open, answered: the listener holds this connection.
        stream
            .write_all(
                b"GET / HTTP/1.1
Host: x

",
            )
            .await
            .expect("sends");
        let mut answer = [0_u8; 1];
        stream.read_exact(&mut answer).await.expect("is answered");
        held.push(stream);
    }
    assert_eq!(most.load(Ordering::Relaxed), LIMIT);
    let mut extra = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("queued by the system");
    extra
        .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .expect("sends");
    let mut answer = String::new();
    let early = tokio::time::timeout(
        Duration::from_millis(300),
        extra.read_to_string(&mut answer),
    )
    .await;
    assert!(
        early.is_err(),
        "the extra connection was served at once: {answer}"
    );

    drop(held.pop());
    let late =
        tokio::time::timeout(Duration::from_secs(5), extra.read_to_string(&mut answer)).await;
    assert!(late.is_ok() && answer.contains("200"), "{answer}");
    assert_eq!(
        most.load(Ordering::Relaxed),
        LIMIT,
        "the listener never held more than its limit"
    );
    graceful.send(true).expect("stops");
    cut.send(true).expect("cuts");
    assert!(serving.await.expect("ends").is_ok());
}

#[tokio::test]
async fn connections_that_never_finish_their_headers_are_closed_and_free_their_slots() {
    let (port, _most, graceful, cut, serving) = start_with(Timeouts {
        header: HEADER_TIMEOUT,
        write_stall: Duration::from_secs(60),
    })
    .await;
    // Four ways to stall, one per slot: nothing at all, one byte, half a request line, a head
    // that lacks its blank line.
    let stalls: [&[u8]; LIMIT] = [
        b"",
        b"G",
        b"GET / HT",
        b"GET / HTTP/1.1
Host: x
",
    ];
    let mut stalled = Vec::new();
    for stall in stalls {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connects");
        if !stall.is_empty() {
            stream.write_all(stall).await.expect("sends what it sends");
        }
        stalled.push(stream);
    }

    // Every slot is held by a stalled peer, yet the next request is served once they time out.
    let answer = tokio::time::timeout(Duration::from_secs(5), get_once(port))
        .await
        .expect("a slot is freed by the header deadline");
    assert!(answer.contains("200"), "{answer}");
    for mut stream in stalled {
        let mut left = Vec::new();
        let read =
            tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut left)).await;
        assert!(read.is_ok(), "the host closed the stalled connection");
    }
    graceful.send(true).expect("stops");
    cut.send(true).expect("cuts");
    assert!(serving.await.expect("ends").is_ok());
}

#[tokio::test]
async fn a_peer_that_stops_reading_an_answer_loses_its_slot() {
    let (graceful, graceful_signal) = watch::channel(false);
    let (cut, cut_signal) = watch::channel(false);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("binds");
    let port = listener.local_addr().expect("an address").port();
    // One slot, and an answer no socket buffer can hold.
    let routes = Router::new().route("/", get(|| async { "ok" })).route(
        "/big",
        get(|| async {
            // An answer that never ends, so no socket buffer holds all of it.
            let chunks = futures_util::stream::repeat_with(|| {
                Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(vec![b'x'; 65_536]))
            });
            axum::body::Body::from_stream(chunks)
        }),
    );
    let serving = tokio::spawn(serve(
        listener,
        routes,
        StopSignals {
            graceful: graceful_signal,
            cut: cut_signal,
        },
        1,
        Timeouts {
            header: Duration::from_secs(60),
            write_stall: Duration::from_millis(300),
        },
        |_| {},
    ));
    let mut slow = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connects");
    slow.write_all(
        b"GET /big HTTP/1.1
Host: x

",
    )
    .await
    .expect("sends");
    // It reads nothing: the host's write stalls, the deadline passes, and the one slot is free.
    let answer = tokio::time::timeout(Duration::from_secs(10), get_once(port))
        .await
        .expect("the stalled answer freed the slot");
    assert!(answer.contains("200"), "{answer}");
    drop(slow);
    graceful.send(true).expect("stops");
    cut.send(true).expect("cuts");
    assert!(serving.await.expect("ends").is_ok());
}

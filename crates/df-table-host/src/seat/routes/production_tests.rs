//! The production host's join: a friend profile is never left waiting for an approval that only
//! the dev routes can give.

use std::net::IpAddr;
use std::sync::Arc;

use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use df_table::canvas::Canvas;
use df_table::kind::KindRegistry;

use crate::event_log::EventLog;
use crate::guard::Audience;
use crate::observe::{HostEventSink, WallClock};
use crate::playground::PlaygroundFiles;
use crate::state::AppState;

#[tokio::test]
async fn a_friend_profile_is_neither_listed_at_hello_nor_joined_and_never_awaits_approval() {
    let directory = TempDir::new().expect("a directory");
    let sink = HostEventSink::new(Arc::new(EventLog::default()), Arc::new(WallClock));
    let state = Arc::new(AppState::new(
        Canvas::new(KindRegistry::default()),
        sink,
        None,
        directory.path().join("kinds"),
        PlaygroundFiles::new(
            directory.path().join("assets"),
            directory.path().join("pkg"),
        ),
    ));
    // A friends book left by a development host.
    let players = directory.path().join("assets").join("players");
    std::fs::create_dir_all(&players).expect("a players directory");
    std::fs::write(
        players.join("friends.json"),
        r#"{"friends":[{"id":7,"name":"Remembered Friend"}]}"#,
    )
    .expect("a friends book");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("binds");
    let port = listener.local_addr().expect("an address").port();
    let audience = Audience::Players {
        addresses: Vec::<IpAddr>::new(),
        port,
    };
    let routes = crate::player::router(Arc::clone(&state), audience)
        .into_make_service_with_connect_info::<std::net::SocketAddr>();
    let serving = tokio::spawn(async move {
        let _ = axum::serve(listener, routes).await;
    });
    let key = "a".repeat(64);
    let exchange = |request: String| async move {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connects");
        stream.write_all(request.as_bytes()).await.expect("sends");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.expect("reads");
        answer
    };
    let post = |path: &str, body: &str| {
        let head =
            format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nx-df-seat-key: {key}\r\n");
        let tail = format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ) + &format!("Connection: close\r\n\r\n{body}");
        head + &tail
    };

    let hello = exchange(post("/play/hello", "{}")).await;
    assert!(hello.starts_with("HTTP/1.1 200"), "{hello}");
    assert!(!hello.contains("Remembered Friend"), "{hello}");
    assert!(hello.contains(r#""friends":[]"#), "{hello}");

    let join = format!(
        r#"{{"kind":"friend","profile":7,"code":"{}"}}"#,
        state.seats().room_code()
    );
    let answer = exchange(post("/play/join", &join)).await;
    assert!(answer.starts_with("HTTP/1.1 501"), "{answer}");
    assert!(answer.contains("accounts_not_available"), "{answer}");
    assert!(!answer.contains("awaiting_approval"), "{answer}");
    serving.abort();
}

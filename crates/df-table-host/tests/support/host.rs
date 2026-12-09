//! Booting the production host in a test and talking to its player listener.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use df_table_host::options::{ServeOptions, parse_serve_options};
use df_table_host::serve::{ServeError, run_serve_until};

use crate::support::repository_playground;

const PHONE_PAGE_PREFIX: &str = "phone page: http://";
/// The blank line that ends an answer's head.
const HEAD_END: &str = "\r\n\r\n";
/// How long a test waits for the host to announce its player listener.
pub const WAIT: Duration = Duration::from_secs(30);

pub fn options_in(directory: &Path, package: PathBuf, players_port: Option<u16>) -> ServeOptions {
    let mut options = parse_serve_options(&[]).expect("the defaults parse");
    options.kind_directory = directory.join("no-kinds");
    options.playground_directory = repository_playground();
    options.package_directory = package;
    options.players_port = players_port;
    options.telemetry_root = Some(directory.join("telemetry"));
    options.echoes_lines = false;
    options
}

/// The status and body of the answer to `method path` on the player listener at `port`.
pub async fn answer_of(port: u16, method: &str, path: &str) -> (u16, String) {
    answer_with(port, method, path, true).await
}

/// `answer_of`, with a media type on the body or (`typed` false) none, as a probe sends it.
pub async fn answer_with(port: u16, method: &str, path: &str, typed: bool) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connects to the player listener");
    let body = if matches!(method, "POST" | "PUT" | "DELETE") {
        "{}"
    } else {
        ""
    };
    // The guard checks the body's media type by address before any route is looked for.
    let media_type = if path.ends_with("/transcribe") {
        "audio/L16;rate=16000"
    } else {
        "application/json"
    };
    let headers = if body.is_empty() {
        String::new()
    } else {
        let content_type = if typed {
            format!("Content-Type: {media_type}\r\n")
        } else {
            String::new()
        };
        format!("{content_type}Content-Length: {}\r\n", body.len())
    };
    let request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}")
        + &format!("Connection: close\r\n\r\n{body}");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("sends the request");
    let mut answer = Vec::new();
    stream
        .read_to_end(&mut answer)
        .await
        .expect("reads the answer");
    let text = String::from_utf8_lossy(&answer).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no status line in {text:?}"));
    let body = text.split_once(HEAD_END).map(|(_, body)| body.to_owned());
    (status, body.unwrap_or_default())
}

pub type Announced = Arc<Mutex<Vec<String>>>;
pub type Serving = tokio::task::JoinHandle<Result<(), ServeError>>;

/// Starts the production host on a free player port with the repository's own playground files
/// and `package`, until `interrupt` completes. Returns the port, what it announced and the task.
pub async fn start_host(
    directory: &Path,
    package: PathBuf,
    interrupt: tokio::sync::oneshot::Receiver<()>,
) -> (u16, Announced, Serving) {
    let announced = Announced::default();
    let heard = Arc::clone(&announced);
    let options = options_in(directory, package, Some(0));
    let serving = tokio::spawn(run_serve_until(
        options,
        move |line| heard.lock().expect("the lock").push(line.to_owned()),
        async move {
            let _ = interrupt.await;
            Ok(())
        },
    ));
    let port = tokio::time::timeout(WAIT, async {
        loop {
            let link = announced
                .lock()
                .expect("the lock")
                .iter()
                .find_map(|line| line.strip_prefix(PHONE_PAGE_PREFIX).map(str::to_owned));
            if let Some(link) = link {
                let authority = link.split('/').next().expect("an authority");
                return authority
                    .rsplit(':')
                    .next()
                    .and_then(|port| port.parse::<u16>().ok())
                    .expect("a port in the phone page link");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the player listener announces its phone page");
    (port, announced, serving)
}

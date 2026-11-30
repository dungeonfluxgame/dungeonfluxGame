//! A placed production host, started the way the supervisor starts it: arguments for the
//! placement, the descriptor on stdin, nothing else. The portal's side is the fake in
//! `support/placed_frame.rs`. It compiles only without the `dev-surfaces` feature:
//! `cargo test -p df-table-host --no-default-features --features unowned-world --test placed_start`.
#![cfg(all(not(feature = "dev-surfaces"), feature = "unowned-world"))]

#[path = "support/placed_frame.rs"]
mod placed_frame;
mod support;

use std::io::Cursor;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use df_campaign::table_link::status::StatusReport;
use df_table_host::custody::CustodyMode;
use df_table_host::descriptor::{BindRole, PlacedError};
use df_table_host::options::{PlacedOptions, ServeOptions, parse_serve_options};
use df_table_host::serve::{ServeError, run_placed_until, run_serve_until};

use self::placed_frame::{PortalFake, canaries, expected, frame, frame_with};
use self::support::{release_package_of, repository_playground};

const WAIT: Duration = Duration::from_secs(30);
const LOCAL_ORIGIN: &str = "http://127.0.0.1:7100";

type Announced = Arc<Mutex<Vec<String>>>;
type Serving = tokio::task::JoinHandle<Result<(), ServeError>>;

fn options_for(
    directory: &Path,
    package: PathBuf,
    bind: SocketAddr,
    control: SocketAddr,
) -> ServeOptions {
    let mut options = parse_serve_options(&[]).expect("the defaults parse");
    options.kind_directory = directory.join("no-kinds");
    options.playground_directory = repository_playground();
    options.package_directory = package;
    options.telemetry_root = Some(directory.join("telemetry"));
    options.echoes_lines = false;
    options.placement = Some(PlacedOptions {
        expected: expected(),
        bind,
        control,
        custody: CustodyMode::Preview,
    });
    options
}

fn free() -> SocketAddr {
    "127.0.0.1:0".parse().expect("an address")
}

fn start(
    options: ServeOptions,
    frame: Vec<u8>,
    interrupt: tokio::sync::oneshot::Receiver<()>,
) -> (Announced, Serving) {
    let announced = Announced::default();
    let heard = Arc::clone(&announced);
    let serving = tokio::spawn(run_placed_until(
        options,
        Cursor::new(frame),
        move |line| heard.lock().expect("the lock").push(line.to_owned()),
        async move {
            let _ = interrupt.await;
            Ok(())
        },
    ));
    (announced, serving)
}

/// The port after `prefix` in the first announced line that starts with it.
async fn announced_port(announced: &Announced, prefix: &str) -> u16 {
    tokio::time::timeout(WAIT, async {
        loop {
            let found = announced
                .lock()
                .expect("the lock")
                .iter()
                .find_map(|line| line.strip_prefix(prefix).map(str::to_owned));
            if let Some(rest) = found {
                let authority = rest.split('/').next().expect("an authority");
                return authority
                    .rsplit(':')
                    .next()
                    .and_then(|port| port.parse::<u16>().ok())
                    .expect("a port");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the host never announced {prefix}"))
}

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs()
}

/// Whether any file under `root` holds `needle` in its bytes (the store's database, its journal
/// and its spool included).
fn files_hold(root: &Path, needle: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return files_hold(&path, needle);
        }
        std::fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
        })
    })
}

/// Whether any committed record of the store under `root` holds `needle`.
fn store_holds(root: &Path, needle: &str) -> bool {
    use df_telemetry::{DiagnosticReader, QueryFilter};
    let mut reader = DiagnosticReader::open(root).expect("a read-only reader");
    let mut after = 0;
    loop {
        let page = reader
            .query(&QueryFilter::default(), after, 100)
            .expect("a page");
        if page.records.is_empty() {
            return false;
        }
        if page.records.iter().any(|record| {
            record
                .otlp
                .windows(needle.len())
                .any(|bytes| bytes == needle.as_bytes())
        }) {
            return true;
        }
        after = page.next_cursor;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_host_starts_from_its_frame_reports_not_ready_and_leaks_no_canary() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (stop, interrupt) = tokio::sync::oneshot::channel();
    let options = options_for(directory.path(), package, free(), free());
    let (announced, serving) = start(options, frame(LOCAL_ORIGIN), interrupt);
    let player_port = announced_port(&announced, "phone page: http://").await;
    let control_port = announced_port(&announced, "listener role=control port=").await;

    // The portal's fake asks the control listener and reads what the portal would read.
    let portal = PortalFake::new(control_port);
    let authorization = portal.sign("GET", "/control/status", now_s(), 1);
    let (status, body) = portal
        .send("GET", "/control/status", Some(&authorization))
        .await;
    assert_eq!(status, 200);
    let report: StatusReport = serde_json::from_str(&body).expect("a status report");
    assert_eq!(report.generation, placed_frame::GENERATION);
    assert!(!report.engine, "the host is not ready until runner S5");
    assert!(!report.revision.is_empty(), "the release the host runs");
    // The player listener answers on the address `--bind` named, and the control port is not it.
    let players = PortalFake::new(player_port);
    assert_eq!(players.send("GET", "/play", None).await.0, 200);
    assert_ne!(player_port, control_port);
    // No `/control` route is on the player listener, and no player route on the control one.
    assert_eq!(players.send("GET", "/control/status", None).await.0, 404);

    stop.send(())
        .expect("the host is waiting for the interrupt");
    let ended = tokio::time::timeout(WAIT, serving)
        .await
        .expect("the host stops")
        .expect("the task ends");
    assert_eq!(ended, Ok(()));

    // The started host's output holds no secret of the frame: not what it announced, not what the
    // control listener answered, not the telemetry store (records and files).
    let lines = announced.lock().expect("the lock").join("\n");
    let root = directory.path().join("telemetry");
    assert!(
        store_holds(&root, "PLACEMENT host_started"),
        "the start is in the record, so the absence below is a real absence"
    );
    for canary in canaries() {
        assert!(!lines.contains(&canary), "announced: {canary}");
        assert!(!body.contains(&canary), "status: {canary}");
        assert!(!store_holds(&root, &canary), "store records: {canary}");
        assert!(!files_hold(&root, &canary), "store files: {canary}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listener_that_cannot_bind_exits_68_and_names_which() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port to take");
    let taken_address = taken.local_addr().expect("its address");
    for (role, bind, control) in [
        (BindRole::Players, taken_address, free()),
        (BindRole::Control, free(), taken_address),
    ] {
        let (_stop, interrupt) = tokio::sync::oneshot::channel();
        let options = options_for(directory.path(), package.clone(), bind, control);
        let (_announced, serving) = start(options, frame(LOCAL_ORIGIN), interrupt);
        let ended = tokio::time::timeout(WAIT, serving)
            .await
            .expect("the host stops")
            .expect("the task ends");
        let error = ended.expect_err("a port that is taken");
        assert!(
            matches!(error, ServeError::Placed(PlacedError::Bind(refused, _)) if refused == role),
            "{error:?}"
        );
        assert_eq!(error.exit_code(), 68);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_frame_the_host_refuses_exits_64_or_65_before_it_listens() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let mut other_generation: serde_json::Value =
        serde_json::from_slice(&frame(LOCAL_ORIGIN)).expect("json");
    other_generation["generation"] = serde_json::json!(placed_frame::GENERATION + 1);
    let cases = [
        (Vec::new(), 64),
        (b"not a descriptor".to_vec(), 64),
        (serde_json::to_vec(&other_generation).expect("json"), 64),
        (frame_with(LOCAL_ORIGIN, serde_json::json!([])), 65),
    ];
    for (bytes, code) in cases {
        let (_stop, interrupt) = tokio::sync::oneshot::channel();
        let options = options_for(directory.path(), package.clone(), free(), free());
        let (announced, serving) = start(options, bytes, interrupt);
        let error = tokio::time::timeout(WAIT, serving)
            .await
            .expect("the host stops")
            .expect("the task ends")
            .expect_err("a refused frame");
        assert_eq!(error.exit_code(), code, "{error}");
        assert!(
            announced.lock().expect("the lock").is_empty(),
            "nothing was announced or listened on"
        );
    }
}

#[tokio::test]
async fn a_placed_start_is_not_a_plain_start() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let options = options_for(directory.path(), package, free(), free());
    let ended = run_serve_until(options, |_| {}, std::future::pending()).await;
    assert_eq!(ended, Err(ServeError::Placed(PlacedError::PlacedEntry)));
}

//! A placed production host, started the way the supervisor starts it: arguments for the
//! placement, the descriptor on stdin, nothing else. The portal's side is the fake in
//! `support/placed_frame.rs`. It compiles only without the `dev-surfaces` feature:
//! `cargo test -p df-table-host --no-default-features --test placed_start`.
#![cfg(not(feature = "dev-surfaces"))]

#[path = "support/placed_frame.rs"]
mod placed_frame;
#[path = "support/release_file.rs"]
mod release_file;
mod support;

use std::io::Cursor;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use df_campaign::table_link::descriptor::ProviderCapability;
use df_campaign::table_link::status::StatusReport;
use df_table_host::custody::CustodyMode;
use df_table_host::descriptor::{BindRole, PlacedError};
use df_table_host::options::{PlacedOptions, ServeOptions, parse_serve_options};
use df_table_host::serve::{ServeError, run_placed_until, run_serve_until};

use self::placed_frame::{PortalFake, canaries, expected, frame, frame_with};
use self::release_file::release_file_for;
use self::support::{VERSION, release_package_of, repository_playground};

const WAIT: Duration = Duration::from_secs(30);
const LOCAL_ORIGIN: &str = "http://127.0.0.1:7100";
const TRACE_ID: &str = "0af7651916cd43dd8448eb211c80319c";
const TRACE_PARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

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
    options.package_directory = package.clone();
    options.telemetry_root = Some(directory.join("telemetry"));
    options.echoes_lines = false;
    options.placement = Some(
        PlacedOptions::new(
            expected(),
            bind,
            control,
            release_file_for(&package.join(VERSION), directory),
            CustodyMode::Preview,
        )
        .expect("loopback addresses"),
    );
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

/// Every file under `root` with its bytes (the store's database, its journal and its spool
/// included). A directory that cannot be listed or a file that cannot be read fails the test: a
/// scan that skipped something proves nothing about it.
fn files_under(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root).unwrap_or_else(|error| panic!("{root:?}: {error}")) {
        let path = entry
            .unwrap_or_else(|error| panic!("an entry of {root:?}: {error}"))
            .path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else {
            let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
            found.push((path, bytes));
        }
    }
    found
}

fn holds(bytes: &[u8], needle: &str) -> bool {
    bytes
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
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
    let mut with_trace: serde_json::Value =
        serde_json::from_slice(&frame(LOCAL_ORIGIN)).expect("json");
    with_trace["trace_parent"] = serde_json::json!(TRACE_PARENT);
    let (announced, serving) = start(
        options,
        serde_json::to_vec(&with_trace).expect("json"),
        interrupt,
    );
    let player_port = announced_port(&announced, "listener role=players port=").await;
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
    assert_eq!(report.revision, "release-test-1", "the release.json's name");
    assert_eq!(
        report.assets_digest.len(),
        64,
        "the digest of the verified client"
    );
    // While the host runs it holds the descriptor's key and no other.
    let text_key = df_table_host::credentials::key(ProviderCapability::Text).expect("the key");
    assert_eq!(text_key.as_str(), placed_frame::PROVIDER_KEY_CANARY);
    // The player listener answers on the address `--bind` named, and the control port is not it.
    // A request for the table's own origin is served; one for any other host is not.
    let table_host = LOCAL_ORIGIN.trim_start_matches("http://");
    let players = PortalFake::new(player_port).with_host(table_host);
    assert_eq!(players.send("GET", "/play", None).await.0, 200);
    let elsewhere = PortalFake::new(player_port);
    assert_ne!(elsewhere.send("GET", "/play", None).await.0, 200);
    let foreign = PortalFake::new(player_port).with_host("evil.example");
    assert_ne!(foreign.send("GET", "/play", None).await.0, 200);
    // The boot module is served beside the page, from the verified package.
    let (status, boot) = players.send("GET", "/playground/boot.js", None).await;
    assert_eq!(status, 200);
    assert!(boot.contains("/playground/pkg/df_playground.js"));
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
    // Positive controls: every surface inspected below was read, and holds what it should.
    assert!(
        store_holds(&root, "PLACEMENT host_started"),
        "the start is in the telemetry records"
    );
    assert!(
        store_holds(&root, &format!("trace={TRACE_ID}")),
        "the start joins the portal's trace"
    );
    assert!(
        lines.contains("listener role=control port="),
        "the announce lines"
    );
    assert!(body.contains("\"invocation_id\""), "the status body");
    let files = files_under(&root);
    assert!(
        files.iter().any(|(_, bytes)| !bytes.is_empty()),
        "the telemetry store has files with bytes: {} files",
        files.len()
    );
    for canary in canaries() {
        assert!(!lines.contains(&canary), "announced: {canary}");
        assert!(!body.contains(&canary), "status: {canary}");
        assert!(!store_holds(&root, &canary), "store records: {canary}");
        for (path, bytes) in &files {
            assert!(!holds(bytes, &canary), "{path:?} holds {canary}");
        }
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

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_is_not_its_release_exits_72_and_listens_nowhere() {
    use df_table_host::descriptor::PackSource;
    type Spoil = Box<dyn Fn(&Path, &Path)>;
    let edit_release = |change: fn(&mut serde_json::Value)| -> Spoil {
        Box::new(move |_package: &Path, release: &Path| {
            let mut value: serde_json::Value =
                serde_json::from_slice(&std::fs::read(release).expect("release.json"))
                    .expect("json");
            change(&mut value);
            std::fs::write(release, serde_json::to_vec(&value).expect("json")).expect("written");
        })
    };
    let cases: Vec<(&str, PackSource, Spoil)> = vec![
        (
            "no release.json",
            PackSource::Release,
            Box::new(|_, release| std::fs::remove_file(release).expect("removes it")),
        ),
        (
            "a digest that is not the boot module's",
            PackSource::Release,
            edit_release(|value| value["entries"][0]["sha256"] = serde_json::json!("0".repeat(64))),
        ),
        (
            "an assets digest that is not the entries'",
            PackSource::Release,
            edit_release(|value| value["assets_digest"] = serde_json::json!("1".repeat(64))),
        ),
        (
            "an entry for a file nobody serves",
            PackSource::Release,
            edit_release(|value| {
                let extra = value["entries"][0].clone();
                value["entries"]
                    .as_array_mut()
                    .expect("entries")
                    .push(extra);
            }),
        ),
        (
            "a release.json that is not one",
            PackSource::Release,
            edit_release(|value| *value = serde_json::json!({"entries": "none"})),
        ),
        (
            "a boot module changed after the build",
            PackSource::Package,
            Box::new(|package, _| {
                std::fs::write(package.join("release-test/boot.js"), "changed").expect("changed")
            }),
        ),
        (
            "no package",
            PackSource::Package,
            Box::new(|package, _| {
                std::fs::remove_file(package.join("release-test/manifest.json"))
                    .expect("removes it")
            }),
        ),
    ];
    for (what, source, spoil) in cases {
        let directory = tempfile::TempDir::new().expect("a directory");
        let package = release_package_of(directory.path(), 8);
        let options = options_for(directory.path(), package.clone(), free(), free());
        let release = directory.path().join("release.json");
        spoil(&package, &release);
        let (_stop, interrupt) = tokio::sync::oneshot::channel();
        let (announced, serving) = start(options, frame(LOCAL_ORIGIN), interrupt);
        let error = tokio::time::timeout(WAIT, serving)
            .await
            .expect("the host stops")
            .expect("the task ends")
            .expect_err(what);
        assert_eq!(
            error,
            ServeError::Placed(PlacedError::PackInvalid(source)),
            "{what}"
        );
        assert_eq!(error.exit_code(), 72, "{what}");
        let lines = announced.lock().expect("the lock").join(
            "
",
        );
        assert!(
            !lines.contains("listener role="),
            "{what}: listened: {lines}"
        );
        assert!(!lines.is_empty(), "{what}: it said why");
    }
}

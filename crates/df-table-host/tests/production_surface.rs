//! The production host (`--no-default-features`) has no developer API: no loopback listener, no
//! dev routes, no phone-link page, no dev-only options, and it serves only a release client
//! package. Its own test binary, because `run_serve` makes its log the process's audit sink. It
//! compiles only without the `dev-surfaces` feature:
//! `cargo test -p df-table-host --no-default-features --test production_surface`.
//!
//! The client package here is a fixture (a manifest and stand-in script files): the release WASM
//! needs `wasm-bindgen`, which these tests do not run. They check what the host serves of a
//! package, not the compiled client's contents.
#![cfg(not(feature = "dev-surfaces"))]

#[path = "support/host.rs"]
mod host;
mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use df_table_host::options::{OptionError, parse_serve_options};
use df_table_host::playground::package::{FaultKind, ManifestFault, PackageError};
use df_table_host::serve::{ServeError, run_serve};

use self::host::{WAIT, answer_of, answer_with, options_in, start_host};
use self::support::{
    LOBBY_FIXTURE_FILE, PAGE, ROLES, VERSION, release_package_of, release_package_with,
    repository_playground,
};

/// A line end.
const RN: &str = "\r\n";
const METHODS: [&str; 5] = ["GET", "POST", "PUT", "DELETE", "HEAD"];
/// The page's script, as `release_package_of` names it.
const PAGE_SCRIPT: &str = "df_playground.js";

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// `address` with each `{placeholder}` replaced by `x`.
fn filled(address: &str) -> String {
    let mut filled = String::new();
    let mut inside = false;
    for character in address.chars() {
        match character {
            '{' => {
                inside = true;
                filled.push('x');
            }
            '}' => inside = false,
            _ if !inside => filled.push(character),
            _ => {}
        }
    }
    filled
}

/// Every `/dev/` address the host's and the client's source name, with each placeholder filled.
fn dev_addresses() -> Vec<String> {
    fn collect(directory: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(directory).expect("a source directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                collect(&path, found);
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source file");
            for piece in text.split("\"/dev/").skip(1) {
                let Some((address, _)) = piece.split_once('"') else {
                    continue;
                };
                let address = filled(&format!("/dev/{address}"));
                if !address.contains(['{', ' ', '\\']) && !found.contains(&address) {
                    found.push(address);
                }
            }
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    collect(&manifest.join("src"), &mut found);
    collect(&manifest.join("../df-playground/src"), &mut found);
    found
}

#[test]
fn the_options_only_the_developer_api_needs_are_refused_with_a_typed_error() {
    for option in ["--port", "--scenario", "--scenario-shell", "--engine-store"] {
        assert_eq!(
            parse_serve_options(&strings(&[option, "7"])),
            Err(OptionError::DevOnly(option.to_owned())),
            "{option}"
        );
    }
}

#[test]
fn the_built_production_executable_refuses_the_dev_verbs_and_the_dev_options() {
    let run = |arguments: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_df-table"))
            .args(arguments)
            .output()
            .expect("the production executable runs")
    };
    for arguments in [
        &["dev", "status"][..],
        &["dev", "repl"],
        &["serve", "--players", "0", "--port", "7"],
        &["serve", "--players", "0", "--scenario", "beats.txt"],
    ] {
        let output = run(arguments);
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!output.status.success(), "{arguments:?} was accepted");
        assert!(output.stdout.is_empty(), "{arguments:?} printed: {said}");
        assert!(
            !said.contains("df-table dev"),
            "{arguments:?} names the dev verbs: {said}"
        );
    }
    let usage = String::from_utf8_lossy(&run(&["dev", "status"]).stderr).into_owned();
    assert!(usage.starts_with("df-table serve ..."), "{usage}");
}

#[test]
fn the_built_executable_checks_a_package_as_the_host_would_and_refuses_what_it_would_refuse() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let container = release_package_of(directory.path(), 8);
    let version = container.join(VERSION);
    let check = |path: &Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_df-table"))
            .arg("check-package")
            .arg(path)
            .output()
            .expect("the production executable runs")
    };
    let accepted = check(&version);
    assert!(accepted.status.success(), "{accepted:?}");
    assert!(String::from_utf8_lossy(&accepted.stdout).contains("package ok"));

    // The same bytes with a die picture that is not a picture: the host would refuse the package,
    // so the check does, and says why.
    std::fs::write(version.join("d20.png"), b"not a picture").expect("a spoiled file");
    let refused = check(&version);
    assert!(!refused.status.success());
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(said.contains("d20.png"), "{said}");
    // And a directory that is no package at all.
    assert!(!check(directory.path()).status.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_does_not_start_without_a_durable_telemetry_store() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);

    let mut options = options_in(directory.path(), package.clone(), Some(0));
    options.telemetry_root = None;
    assert_eq!(
        run_serve(options, |_| {}).await,
        Err(ServeError::TelemetryRequired)
    );

    // A root that is a file cannot hold a store: composing the path fails, and that is fatal.
    let blocked = directory.path().join("not-a-directory");
    std::fs::write(&blocked, "a file").expect("a file");
    let mut options = options_in(directory.path(), package, Some(0));
    options.telemetry_root = Some(blocked);
    assert_eq!(
        run_serve(options, |_| {}).await,
        Err(ServeError::TelemetryUnavailable)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_boots_from_the_package_with_its_srd_and_its_store_is_drained_at_the_stop() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, announced, serving) = start_host(directory.path(), package, interrupt).await;

    // The ruleset the host plays by is the one the package carries.
    let installed = df_rules::srd::ruleset().identity().to_string();
    let shipped = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/srd-5.2.1/manifest.json"),
    )
    .expect("the SRD manifest");
    let shipped: serde_json::Value = serde_json::from_str(&shipped).expect("JSON");
    let content = shipped["content"].as_str().expect("a content name");
    assert!(installed.starts_with(content), "{installed} / {content}");
    let revision = shipped["revision"].as_u64().expect("a revision");
    assert!(
        installed.starts_with(&format!("{content} r{revision} ")),
        "the ruleset held is the shipped one, by content and revision: {installed}"
    );
    assert_eq!(answer_of(port, "GET", "/play").await.0, 200);

    stop.send(())
        .expect("the host is waiting for the interrupt");
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), serving)
            .await
            .expect("the host stops")
            .expect("the task ends"),
        Ok(())
    );
    let lines = announced.lock().expect("the lock").clone();
    assert!(
        !lines.iter().any(|line| line.contains("did not confirm")),
        "the store confirmed every record: {lines:?}"
    );
    let stored = std::fs::read_dir(directory.path().join("telemetry"))
        .expect("the telemetry store exists")
        .count();
    assert!(stored > 0, "the store holds files");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_whose_package_carries_another_ruleset_than_the_process_holds_is_refused() {
    let directory = tempfile::TempDir::new().expect("a directory");
    // The first host (or an earlier test's) puts the repository's ruleset in the process.
    let (stop, interrupt) = tokio::sync::oneshot::channel();
    let package = release_package_of(directory.path(), 8);
    let (_, _, serving) = start_host(directory.path(), package, interrupt).await;
    let held = df_rules::srd::ruleset().identity().to_string();

    // A package whose SRD manifest has another revision is another ruleset: refused at startup,
    // after its package and telemetry were found good, and the process keeps what it held.
    let other = tempfile::TempDir::new().expect("a directory");
    let package = release_package_with(other.path(), 8, Some(9_999));
    let options = options_in(other.path(), package, Some(0));
    assert_eq!(
        run_serve(options, |_| {}).await,
        Err(ServeError::RulesetConflict)
    );
    assert_eq!(df_rules::srd::ruleset().identity().to_string(), held);
    stop.send(())
        .expect("the host is waiting for the interrupt");
    assert_eq!(serving.await.expect("the task ends"), Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_that_cannot_bind_pins_no_ruleset_in_the_process() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let taken = std::net::TcpListener::bind(("0.0.0.0", 0)).expect("a port to take");
    let port = taken.local_addr().expect("its address").port();
    // A package with another ruleset than any other test's, on a port that is taken: the start
    // fails at the bind, and since nothing was installed it is the bind that fails it (a ruleset
    // pinned first would make this a conflict with whatever an earlier host installed).
    let package = release_package_with(directory.path(), 8, Some(7_777));
    let options = options_in(directory.path(), package, Some(port));
    let served = run_serve(options, |_| {}).await;
    assert!(
        matches!(served, Err(ServeError::ListenPlayers { port: refused, .. }) if refused == port),
        "{served:?}"
    );
    drop(taken);

    // The process still takes the repository's ruleset: nothing of the failed start is held.
    let other = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(other.path(), 8);
    let (stop, interrupt) = tokio::sync::oneshot::channel();
    let (_, _, serving) = start_host(other.path(), package, interrupt).await;
    let shipped = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/srd-5.2.1/manifest.json"),
    )
    .expect("the SRD manifest");
    let revision = serde_json::from_str::<serde_json::Value>(&shipped).expect("JSON")["revision"]
        .as_u64()
        .expect("a revision");
    assert!(
        df_rules::srd::ruleset()
            .identity()
            .to_string()
            .contains(&format!(" r{revision} ")),
        "the repository's revision {revision} is the one held"
    );
    stop.send(())
        .expect("the host is waiting for the interrupt");
    assert_eq!(serving.await.expect("the task ends"), Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_player_listener_is_refused_because_it_would_listen_nowhere() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);

    let served = run_serve(options_in(directory.path(), package, None), |_| {}).await;

    assert_eq!(served, Err(ServeError::NoPlayerListener));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_package_that_is_not_a_release_build_with_a_manifest_is_refused() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = directory.path().join("pkg");
    let version = package.join("v1");
    std::fs::create_dir_all(&version).expect("a package directory");
    let refused = |package: PathBuf| {
        let options = options_in(directory.path(), package, Some(0));
        async move { run_serve(options, |_| {}).await }
    };

    assert_eq!(
        refused(package.clone()).await,
        Err(ServeError::Package(PackageError::Missing))
    );
    std::fs::write(package.join("current"), "v1").expect("the pointer");
    std::fs::write(
        version.join("manifest.json"),
        format!(
            concat!(
                r#"{{"profile":"debug","roles":{},"files":[],"pages":[],"dice":[],"#,
                r#""fixtures":[],"srd":[]}}"#
            ),
            ROLES
        ),
    )
    .expect("a manifest");
    assert_eq!(
        refused(package.clone()).await,
        Err(ServeError::Package(PackageError::NotRelease {
            profile: "debug".to_owned()
        }))
    );
    std::fs::write(version.join("manifest.json"), "not json").expect("a manifest");
    assert!(matches!(
        refused(package).await,
        Err(ServeError::Package(PackageError::Malformed(
            ManifestFault {
                kind: FaultKind::Syntax,
                ..
            }
        )))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn every_dev_address_in_the_source_is_answered_404_with_or_without_a_body_type() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (_stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, _announced, serving) = start_host(directory.path(), package, interrupt).await;
    let mut addresses = dev_addresses();
    assert!(
        addresses.len() > 40,
        "the scan found {} addresses",
        addresses.len()
    );
    let timeline = filled(df_playground::path::CLIENT_TIMELINE);
    for extra in [
        timeline.as_str(),
        "/playground",
        "/playground/",
        "/playground/phone-link",
        "/playground/revision",
        "/playground/controls.json",
        "/playground/clients.json",
        "/playground/media.json",
        "/",
        "/canvas.json",
        "/events.json",
    ] {
        addresses.push(extra.to_owned());
    }
    for address in &addresses {
        for method in METHODS {
            for typed in [true, false] {
                let (status, _) = answer_with(port, method, address, typed).await;
                assert_eq!(status, 404, "{method} {address} typed={typed}");
            }
        }
    }
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_player_listener_serves_exactly_the_fixtures_the_manifest_names() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (_stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, _announced, serving) = start_host(directory.path(), package, interrupt).await;

    let (status, list) = answer_of(port, "GET", "/playground/fixtures.json").await;
    assert_eq!(status, 200);
    let names: Vec<String> = serde_json::from_str(&list).expect("a list of names");
    assert_eq!(names, vec![LOBBY_FIXTURE_FILE.to_owned()]);
    let in_repository = std::fs::read_dir(repository_playground().join("fixtures"))
        .expect("the fixtures")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name != LOBBY_FIXTURE_FILE);
    for name in in_repository {
        let (status, body) = answer_of(port, "GET", &format!("/playground/fixtures/{name}")).await;
        assert_eq!(status, 404, "{name}");
        assert!(!body.contains("--help"), "{name}: {body}");
    }
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fixture_the_frame_names_is_served_and_the_table_is_closed_until_the_runner_exists() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (_stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, _announced, serving) = start_host(directory.path(), package, interrupt).await;

    let named = tokio::time::timeout(WAIT, async {
        loop {
            let (status, frame) = answer_of(port, "GET", "/playground/frame").await;
            if status == 200
                && let Ok(frame) = serde_json::from_str::<serde_json::Value>(&frame)
                && let Some(name) = frame
                    .pointer("/controls/controls/fixture")
                    .and_then(|name| name.as_str())
            {
                return name.to_owned();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the frame names a fixture once the lobby opens");

    assert_eq!(named, LOBBY_FIXTURE_FILE);
    let (status, _) = answer_of(port, "GET", &format!("/playground/fixtures/{named}")).await;
    assert_eq!(status, 200, "the phone fetches what the frame names");
    // The production host has no table engine until the in-host runner exists (#1856), so its
    // lobby cannot open: the room answers its honest closed state, and a phone shows that.
    let (status, room) = answer_of(port, "GET", "/play/room").await;
    assert_eq!(status, 200);
    let room: serde_json::Value = serde_json::from_str(&room).expect("a room reply");
    assert_eq!(
        room.pointer("/value/state")
            .and_then(|state| state.as_str()),
        Some("closed"),
        "{room}"
    );
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_phone_page_and_the_package_are_served_and_the_manifest_is_not() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (_stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, _announced, serving) =
        start_host(directory.path(), package.clone(), interrupt).await;

    let (status, page) = answer_of(port, "GET", "/play").await;

    assert_eq!(status, 200);
    assert_eq!(page, PAGE, "the page served is the package's own");
    for marker in [
        "toolbar",
        "studio",
        "/dev/",
        "gallery",
        "playground.sh",
        "--help",
    ] {
        assert!(!page.contains(marker), "the page mentions {marker}");
    }
    assert_eq!(
        answer_of(port, "GET", "/playground/pkg/df_playground.js")
            .await
            .0,
        200
    );
    assert_eq!(
        answer_of(port, "GET", "/playground/pkg/manifest.json")
            .await
            .0,
        404
    );
    // The page's one script is the boot module, which imports the script the manifest is checked
    // for; the page itself has no inline script.
    assert!(
        page.contains("src=\"/playground/boot.js\"") && !page.contains("import("),
        "index.html loads the boot module and carries no script of its own"
    );
    let (status, boot) = answer_of(port, "GET", "/playground/boot.js").await;
    assert_eq!(status, 200);
    assert!(
        boot.contains(&format!("/playground/pkg/{}", PAGE_SCRIPT)),
        "the boot module imports the package's page script"
    );
    // What is served is what was verified at startup, not what is on disk now: the module, the
    // page, the stylesheet and a dice picture are replaced after the host booted.
    for name in [
        "df_playground_bg.wasm",
        "index.html",
        "theme.css",
        "d20.png",
    ] {
        std::fs::write(package.join(VERSION).join(name), b"swapped").expect("a replaced file");
    }
    let (status, served) = answer_of(port, "GET", "/playground/pkg/df_playground_bg.wasm").await;
    assert_eq!(status, 200);
    assert!(served.starts_with("\0asm"), "{served:?}");
    assert_eq!(answer_of(port, "GET", "/play").await, (200, page.clone()));
    let (status, theme) = answer_of(port, "GET", "/playground/theme.css").await;
    assert_eq!((status, theme.as_str()), (200, "body { margin: 0; }"));
    assert_eq!(
        answer_of(port, "GET", "/playground/dice/d20.png").await.0,
        200
    );
    assert_eq!(
        answer_of(port, "GET", "/playground/dice/tray.png").await.0,
        404,
        "a picture the manifest does not list is not served"
    );
    let unlisted = package.join(VERSION).join("other.js");
    std::fs::write(&unlisted, "export {}").expect("an unlisted script");
    assert_eq!(
        answer_of(port, "GET", "/playground/pkg/other.js").await.0,
        404,
        "a client file the manifest does not list is not served"
    );
    let (status, capabilities) = answer_of(port, "GET", "/playground/capabilities.json").await;
    assert_eq!(
        (status, capabilities.trim()),
        (200, r#"{"dev_surfaces":false,"dev_speech":false}"#)
    );
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_still_being_sent_at_an_interrupt_is_finished_within_the_grace_period() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let size = 16 * 1024 * 1024;
    let package = release_package_of(directory.path(), size);
    let (stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, announced, serving) = start_host(directory.path(), package, interrupt).await;
    // A request sent in full whose answer is not read: the host is still writing it.
    let mut slow = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connects");
    let request =
        format!("GET /playground/pkg/df_playground_bg.wasm HTTP/1.1{RN}Host: 127.0.0.1:{port}{RN}")
            + &format!("Connection: close{RN}{RN}");
    slow.write_all(request.as_bytes()).await.expect("sends");
    // The first bytes of the answer arrive: the host is writing it, and the rest (the module is
    // larger than the socket's buffers) waits for this reader.
    let mut answer = vec![0_u8; 1];
    slow.read_exact(&mut answer)
        .await
        .expect("the answer starts");

    stop.send(())
        .expect("the host is waiting for the interrupt");
    slow.read_to_end(&mut answer)
        .await
        .expect("reads the whole answer");

    assert!(
        answer.len() > size,
        "the answer was cut short: {} bytes",
        answer.len()
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), serving)
            .await
            .expect("the host stops")
            .expect("the task ends"),
        Ok(())
    );
    let lines = announced.lock().expect("the lock").clone();
    assert!(
        !lines.iter().any(|line| line.contains("did not finish")),
        "the answer finished inside the grace period: {lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_closes_connections_that_outlive_the_grace_period() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package = release_package_of(directory.path(), 8);
    let (stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, announced, serving) = start_host(directory.path(), package, interrupt).await;
    // Two connections the host cannot finish by itself: a long poll that waits for a change that
    // does not come, and a request whose head is never completed.
    let (_, frame) = answer_of(port, "GET", "/playground/frame").await;
    let count = serde_json::from_str::<serde_json::Value>(&frame)
        .expect("a frame")
        .get("frame")
        .and_then(|count| count.as_u64())
        .expect("a frame count");
    let mut polling = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connects");
    let poll =
        format!("GET /playground/frame?after={count} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    polling.write_all(poll.as_bytes()).await.expect("sends");
    let mut half = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connects");
    half.write_all(b"GET /play HTTP/1.1\r\nHost: 127")
        .await
        .expect("sends");
    // A probe on a third connection is answered only after the listener accepted the first two,
    // which it does in order: both are open when the host is told to stop.
    assert_eq!(
        answer_of(port, "GET", "/playground/capabilities.json")
            .await
            .0,
        200
    );

    let started = tokio::time::Instant::now();
    stop.send(())
        .expect("the host is waiting for the interrupt");
    let ended = tokio::time::timeout(Duration::from_secs(10), serving)
        .await
        .expect("the host stops within its grace period and the cut that follows")
        .expect("the task ends");

    assert_eq!(ended, Ok(()));
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "{:?}",
        started.elapsed()
    );
    let lines = announced.lock().expect("the lock").clone();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("open connections did not finish in time")),
        "{lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("open connections did not close")),
        "the cut ended every connection: {lines:?}"
    );
    // The host closed both connections itself: each read ends, with nothing left to wait for.
    for (name, mut stream) in [("the long poll", polling), ("the half request", half)] {
        let mut left = Vec::new();
        let read =
            tokio::time::timeout(Duration::from_millis(500), stream.read_to_end(&mut left)).await;
        assert!(read.is_ok(), "{name} is still open");
        // Neither was answered: both were still waiting (for a change, for the rest of a head)
        // when the host cut them. That the poll had entered its handler cannot be seen from
        // outside the host; the half request alone is what outlives the grace period.
        assert!(left.is_empty(), "{name} was answered: {left:?}");
    }
    assert!(
        TcpStream::connect(("127.0.0.1", port)).await.is_err(),
        "no new connection"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the real release package: development/playground.sh build --release"]
async fn the_real_release_package_boots_and_its_files_are_served() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let package =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/playground/pkg-release");
    let (_stop, interrupt) = tokio::sync::oneshot::channel();
    let (port, _announced, serving) = start_host(directory.path(), package, interrupt).await;

    for file in ["df_playground.js", "df_playground_bg.wasm"] {
        let (status, _) = answer_of(port, "GET", &format!("/playground/pkg/{file}")).await;
        assert_eq!(status, 200, "{file}");
    }
    let (status, list) = answer_of(port, "GET", "/playground/fixtures.json").await;
    assert_eq!(status, 200);
    assert_eq!(list, r#"["painters_day.json"]"#);
    let (status, theme) = answer_of(port, "GET", "/playground/theme.css").await;
    assert_eq!(status, 200);
    assert!(
        !theme.to_lowercase().contains("studio"),
        "the release stylesheet has no studio"
    );
    let (status, page) = answer_of(port, "GET", "/play").await;
    assert_eq!(status, 200);
    assert!(page.contains("/playground/boot.js"));
    let (status, boot) = answer_of(port, "GET", "/playground/boot.js").await;
    assert_eq!(status, 200);
    assert!(boot.contains("/playground/pkg/df_playground.js"));
    for marker in [
        "Rebuild the client",
        "dev_surfaces",
        "development-only",
        "Development:",
    ] {
        assert!(
            !page.contains(marker) && !boot.contains(marker),
            "the shipped page or boot module mentions {marker}"
        );
    }
    assert!(
        !theme.to_lowercase().contains("toolbar")
            && !theme.to_lowercase().contains("scenario strip"),
        "the shipped stylesheet describes no developer controls"
    );
    // The SRD content the package ships is the ruleset the host plays by.
    assert!(
        df_rules::srd::ruleset()
            .identity()
            .to_string()
            .starts_with("srd-manifest")
    );
    assert_eq!(
        answer_of(port, "GET", "/playground/dice/d20.png").await.0,
        200
    );
    serving.abort();
}

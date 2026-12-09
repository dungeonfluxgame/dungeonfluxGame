//! The built host over a file store ends the way the runner's design says (F1): a store that
//! cannot be used is refused before anything listens, and a store that is lost while serving ends
//! the process with the right exit code. Each test runs the real `df-table` binary on a port the
//! system picks, with its own store directory.
#![cfg(feature = "dev-surfaces")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use df_table_host::engine::commit::{
    CommitStore, Digest, FileCommitStore, OpenOutcome, RealFs, RestoreError,
};

const WAIT: Duration = Duration::from_secs(60);
const LISTENER_LINE: &str = "listener role=developer address=";

/// A running `df-table serve` over a store directory.
struct Host {
    child: Child,
    lines: Receiver<String>,
    seen: Vec<String>,
}

impl Host {
    fn start(store: &Path, scratch: &Path) -> Self {
        // The host reads the repository's content from where it runs.
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        // The host builds heroes from the SRD manifest it is configured with (`DF_SRD_MANIFEST`).
        let manifest = repository.join("content/srd-5.2.1/manifest.json");
        let mut child = Command::new(env!("CARGO_BIN_EXE_df-table"))
            .env("DF_SRD_MANIFEST", manifest)
            .current_dir(repository)
            .args(["serve", "--port", "0", "--quiet"])
            .arg("--kinds")
            .arg(scratch.join("no-kinds"))
            .arg("--playground")
            .arg(scratch.join("playground"))
            .arg("--package")
            .arg(scratch.join("package"))
            .arg("--engine-store")
            .arg(store)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the host starts");
        let stdout = child.stdout.take().expect("a piped stdout");
        let stderr = child.stderr.take().expect("a piped stderr");
        let (sender, lines) = channel();
        let errors = sender.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if errors.send(format!("stderr: {line}")).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            lines,
            seen: Vec::new(),
        }
    }

    /// The loopback address the developer API listens on, once it says so.
    fn address(&mut self) -> String {
        let started = Instant::now();
        loop {
            if let Some(line) = self.seen.iter().find(|line| line.contains(LISTENER_LINE)) {
                let (_, address) = line.split_once(LISTENER_LINE).expect("the marker");
                return address.trim().to_owned();
            }
            assert!(
                started.elapsed() < WAIT,
                "the host never listened: {:?}",
                self.seen
            );
            if let Ok(line) = self.lines.recv_timeout(Duration::from_millis(100)) {
                self.seen.push(line);
            }
        }
    }

    /// The exit code, once the process ends.
    fn exit_code(&mut self) -> Option<i32> {
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("the status") {
                while let Ok(line) = self.lines.try_recv() {
                    self.seen.push(line);
                }
                return status.code();
            }
            assert!(
                started.elapsed() < WAIT,
                "the host did not end: {:?}",
                self.seen
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn listened(&mut self) -> bool {
        while let Ok(line) = self.lines.try_recv() {
            self.seen.push(line);
        }
        self.seen.iter().any(|line| line.contains(LISTENER_LINE))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // A host that already ended has nothing left to stop.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The answer to one POST of `body` to `path`, as its status and body.
fn post(address: &str, path: &str, body: &str) -> Option<(u16, String)> {
    let mut stream = TcpStream::connect(address).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .ok()?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut answer = String::new();
    // A reset after the host ends is an answer of its own: none.
    stream.read_to_string(&mut answer).ok()?;
    let status = answer.split(' ').nth(1)?.parse().ok()?;
    let body = answer.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    Some((status, body.to_owned()))
}

fn get(address: &str, path: &str) -> Option<(u16, String)> {
    let mut stream = TcpStream::connect(address).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .ok()?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    let status = answer.split(' ').nth(1)?.parse().ok()?;
    let body = answer.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    Some((status, body.to_owned()))
}

fn join(address: &str, seat: u64) -> Option<(u16, String)> {
    let body = format!(r#"{{"input":{{"kind":"tap","seat":{seat},"action":"join"}}}}"#);
    post(address, "/dev/engine/input", &body)
}

fn paths(directory: &Path) -> (PathBuf, PathBuf) {
    (directory.join("store"), directory.join("scratch"))
}

/// Writes the files of a well-formed generation 2 over the store's first commit, as another owner
/// would: a new engine segment (the same document at commit 2), a manifest naming it with the old
/// head as parent, and a head naming that manifest.
fn another_owner_commits(store: &Path) {
    let root = store.join("store");
    let head: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("head")).expect("a head")).expect("json");
    let first = head["manifest"]
        .as_str()
        .expect("a manifest digest")
        .to_owned();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("manifests").join(&first)).expect("it"))
            .expect("json");
    let segment = manifest["segments"][0][1]
        .as_str()
        .expect("a segment")
        .to_owned();
    let mut payload: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("segments").join(&segment)).expect("it"))
            .expect("json");
    payload["commit"] = 2.into();
    payload["document"]["dump"]["commit"] = 2.into();
    let payload = serde_json::to_vec(&payload).expect("bytes");
    let segment_digest = Digest::of(&payload).to_string();
    std::fs::write(root.join("segments").join(&segment_digest), &payload).expect("a segment");
    let manifest = serde_json::to_vec(&serde_json::json!({
        "format": 1,
        "generation": 2,
        "commit": 2,
        "parent": {"generation": 1, "manifest": first},
        "segments": [["engine", segment_digest]],
    }))
    .expect("bytes");
    let manifest_digest = Digest::of(&manifest).to_string();
    std::fs::write(root.join("manifests").join(&manifest_digest), &manifest).expect("a manifest");
    let head = serde_json::to_vec(&serde_json::json!({
        "format": 1,
        "generation": 2,
        "commit": 2,
        "manifest": manifest_digest,
    }))
    .expect("bytes");
    std::fs::write(root.join("head.intruder"), &head).expect("a head");
    std::fs::rename(root.join("head.intruder"), root.join("head")).expect("the head moves");
}

#[test]
fn a_store_lost_to_another_owner_while_serving_ends_the_host_with_70_and_leaves_the_store_whole() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let (store, scratch) = paths(directory.path());
    let mut host = Host::start(&store, &scratch);
    let address = host.address();
    let (status, body) = join(&address, 1).expect("an answer");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"commit\":\"committed\""), "{body}");

    another_owner_commits(&store);
    let lost = join(&address, 2);

    assert_ne!(
        lost.map(|answer| answer.0),
        Some(200),
        "the write did not stand"
    );
    assert_eq!(host.exit_code(), Some(70), "{:?}", host.seen);
    let mut reopened = FileCommitStore::new(RealFs, store);
    let opened = reopened
        .open()
        .expect("the lock is free and the store verifies");
    let OpenOutcome::At(head) = opened.outcome else {
        panic!("a head");
    };
    assert_eq!(
        (head.generation, head.commit.get()),
        (2, 2),
        "the other owner's head stands, untouched"
    );
    let parent = reopened.load(1).expect("the retained parent still loads");
    assert_eq!((parent.generation, parent.commit.get()), (1, 1));
}

#[test]
fn a_garbage_head_ends_the_host_with_69_before_it_listens() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let (store, scratch) = paths(directory.path());
    std::fs::create_dir_all(store.join("store")).expect("the store directory");
    std::fs::write(store.join("store").join("head"), b"garbage").expect("a head");
    let mut host = Host::start(&store, &scratch);

    assert_eq!(host.exit_code(), Some(69), "{:?}", host.seen);
    assert!(!host.listened(), "{:?}", host.seen);
}

/// The commit and the names segment of the head `store` holds, read as another process would.
fn head_of(store: &Path) -> (u64, serde_json::Value) {
    let mut reopened = FileCommitStore::new(RealFs, store.to_path_buf());
    let OpenOutcome::At(head) = reopened.open().expect("the store opens").outcome else {
        panic!("a head");
    };
    let names = head.segments.get("world_names").expect("a names segment");
    (
        head.commit.get(),
        serde_json::from_slice(names).expect("json"),
    )
}

/// F2 (#1957, the world's part): a host killed after it answered a change of the world, started
/// again over the same store, serves the same world; a transfer it answered is not done twice when
/// the same operation is sent again; and the second process's own commit is the head's child.
#[test]
fn a_restart_over_a_saved_head_serves_the_world_and_never_repeats_a_transfer_it_answered() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let (store, scratch) = paths(directory.path());
    let transfer = r#"{"from":"hero","to":"stash","item":"rope","count":1,"operation":"op-1"}"#;
    {
        let mut first = Host::start(&store, &scratch);
        let address = first.address();
        let (status, _) = join(&address, 1).expect("an answer");
        assert_eq!(status, 200);
        let (status, body) =
            post(&address, "/dev/world/names", r#"{"name":"Mara"}"#).expect("an answer");
        assert_eq!((status, body.contains("Mara")), (200, true), "{body}");
        for (owner, count) in [("hero", 2), ("stash", 0)] {
            let seed = format!(
                concat!(
                    r#"{{"owner":"{owner}","kind":"character","operation":"seed-{owner}","items":"#,
                    r#"[{{"id":"rope","name":"rope","look":"a rope","count":{count}}}]}}"#,
                ),
                owner = owner,
                count = count,
            );
            let (status, body) =
                post(&address, "/dev/world/inventory/set", &seed).expect("an answer");
            assert_eq!(status, 200, "{body}");
        }
        let (status, body) =
            post(&address, "/dev/world/inventory/transfer", transfer).expect("an answer");
        assert_eq!(status, 200, "{body}");
        let _ = first.child.kill();
        let _ = first.child.wait();
    }
    let (first_commit, _) = head_of(&store);
    let mut host = Host::start(&store, &scratch);
    let address = host.address();

    let (status, names) = get(&address, "/dev/world/names").expect("an answer");
    assert_eq!(status, 200);
    assert!(names.contains("Mara"), "the name given is back: {names:?}");
    let counts = |address: &str| {
        let rope = |owner: &str| {
            let path = format!("/dev/world/inventory/owner?owner={owner}");
            let (status, body) = get(address, &path).expect("an answer");
            assert_eq!(status, 200, "{body}");
            let view: serde_json::Value = serde_json::from_str(&body).expect("json");
            view["value"]["inventory"]["items"][0]["count"]
                .as_u64()
                .expect("a count")
        };
        (rope("hero"), rope("stash"))
    };
    assert_eq!(
        counts(&address),
        (1, 1),
        "the transfer that was answered is back"
    );
    // The same operation sent again after the restart is answered as it was and moves nothing.
    let (status, body) =
        post(&address, "/dev/world/inventory/transfer", transfer).expect("an answer");
    assert_eq!(status, 200, "{body}");
    assert_eq!(counts(&address), (1, 1), "no second rope moved");
    let (status, _) = post(&address, "/dev/world/names", r#"{"name":"Aldric"}"#).expect("answer");
    assert_eq!(
        status, 200,
        "the restarted host commits over the saved head"
    );
    let _ = host.child.kill();
    let _ = host.child.wait();

    let (last_commit, names) = head_of(&store);
    assert!(
        last_commit > first_commit,
        "the second process's commit {last_commit} follows the first's {first_commit}"
    );
    let names = names["names"].as_array().expect("names");
    assert!(names.iter().any(|name| name == "Aldric"), "{names:?}");
    assert!(names.iter().any(|name| name == "Mara"), "{names:?}");
}

#[test]
fn a_store_held_by_another_process_is_refused_with_67() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let (store, scratch) = paths(directory.path());
    let mut holder = FileCommitStore::new(RealFs, store.clone());
    holder.open().expect("the test holds the store");
    let mut host = Host::start(&store, &scratch);

    assert_eq!(host.exit_code(), Some(67), "{:?}", host.seen);
    assert!(!host.listened());
    assert_eq!(
        FileCommitStore::new(RealFs, store).open().err(),
        Some(RestoreError::Locked)
    );
}

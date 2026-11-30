//! The placed host as a process, the way the supervisor starts it: its stdin is a pipe, and a pipe
//! the placer holds open must not hold the host. It compiles only without the `dev-surfaces`
//! feature: `cargo test -p df-table-host --no-default-features --test placed_process`.
#![cfg(not(feature = "dev-surfaces"))]

#[path = "support/placed_frame.rs"]
mod placed_frame;

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use df_table_host::descriptor::FRAME_DEADLINE;

use self::placed_frame::{expect_argument, frame};

fn host(directory: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_df-table"));
    command
        .args(["serve", "--expect-placement", &expect_argument()])
        .args(["--bind", "127.0.0.1:0", "--control", "127.0.0.1:0"])
        .arg("--release")
        .arg(directory.join("release.json"))
        .args(["--custody-checks", "preview", "--quiet", "--telemetry"])
        .arg(directory.join("telemetry"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Waits for `child` to exit within `limit`; kills it and fails when it does not.
fn exit_within(child: &mut std::process::Child, limit: Duration) -> (i32, Duration) {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("the child is watched") {
            return (status.code().expect("an exit code"), started.elapsed());
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            panic!("the host was still running after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_pipe_the_placer_holds_open_does_not_hold_the_host_past_the_deadline() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let mut child = host(directory.path()).spawn().expect("the host starts");
    // Part of a frame, and the pipe stays open.
    let mut stdin = child.stdin.take().expect("a pipe");
    stdin.write_all(b"{\"version\":1").expect("a partial frame");
    let (code, took) = exit_within(&mut child, FRAME_DEADLINE + Duration::from_secs(10));
    assert_eq!(code, 64, "the typed exit for a frame that never ended");
    assert!(took >= FRAME_DEADLINE, "it waited its deadline: {took:?}");
    drop(stdin);
}

#[test]
fn a_frame_for_another_placement_ends_the_process_with_its_typed_exit_at_once() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let mut child = host(directory.path()).spawn().expect("the host starts");
    let mut stdin = child.stdin.take().expect("a pipe");
    let mut value: serde_json::Value =
        serde_json::from_slice(&frame("http://127.0.0.1:7100")).expect("json");
    value["generation"] = serde_json::json!(placed_frame::GENERATION + 1);
    stdin
        .write_all(&serde_json::to_vec(&value).expect("json"))
        .expect("the frame");
    // The pipe is closed after the frame, as the supervisor closes it.
    drop(stdin);
    let (code, took) = exit_within(&mut child, Duration::from_secs(8));
    assert_eq!(code, 64);
    assert!(took < FRAME_DEADLINE, "no waiting for a deadline: {took:?}");
    let mut message = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().expect("stderr"), &mut message)
        .expect("a message");
    assert!(message.contains("another placement"), "{message}");
    for canary in placed_frame::canaries() {
        assert!(!message.contains(&canary));
    }
}

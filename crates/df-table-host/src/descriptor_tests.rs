#[path = "../tests/support/placed_frame.rs"]
mod placed_frame;

use std::fs;
use std::io::ErrorKind;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use df_campaign::table_link::descriptor::{DescriptorCause, MAXIMUM_FRAME_BYTES};
use df_campaign::table_link::status::StartExit;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};

use self::placed_frame::{canaries, expect_argument, expected, frame, frame_with};
use crate::custody::{CustodyCause, CustodyMode, CustodyPaths};
use crate::descriptor::{
    BindRole, FRAME_DEADLINE, FrameError, PlacedError, PlacedStart, read_descriptor,
};
use crate::options::{PlacedOptions, parse_serve_options};

const ORIGIN: &str = "https://abc.tables.example";

fn placed(custody: CustodyMode) -> PlacedOptions {
    PlacedOptions {
        expected: expected(),
        bind: "127.0.0.1:0".parse().expect("an address"),
        control: "127.0.0.1:0".parse().expect("an address"),
        custody,
    }
}

/// A machine that passes every custody fact.
fn hardened_paths(root: &std::path::Path) -> CustodyPaths {
    let paths = CustodyPaths::under(root);
    fs::write(&paths.swaps, "Filename Type Size Used Priority\n").expect("swaps");
    fs::write(&paths.core_pattern, "|/bin/false\n").expect("core pattern");
    fs::write(
        &paths.limits,
        "Max core size             0                    0                    bytes\n",
    )
    .expect("limits");
    fs::write(
        &paths.coredump_conf,
        "[Coredump]\nStorage=none\nProcessSizeMax=0\n",
    )
    .expect("coredump.conf");
    paths
}

/// A reader that says whether it was ever read.
struct Tripwire(Arc<AtomicBool>);

impl AsyncRead for Tripwire {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.0.store(true, Ordering::SeqCst);
        Poll::Ready(Ok(()))
    }
}

/// A reader whose every read fails.
struct Broken;

impl AsyncRead for Broken {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Err(std::io::Error::from(ErrorKind::BrokenPipe)))
    }
}

async fn refusal_of(bytes: &[u8]) -> FrameError {
    read_descriptor(bytes, &expected())
        .await
        .expect_err("a refused frame")
}

#[tokio::test]
async fn a_frame_for_the_expected_placement_is_read_with_its_secrets_in_the_descriptor() {
    let bytes = frame(ORIGIN);
    let descriptor = read_descriptor(&bytes[..], &expected())
        .await
        .expect("the frame is read");
    assert_eq!(descriptor.generation, expected().generation);
    assert_eq!(descriptor.public_origin, ORIGIN);
    assert_eq!(descriptor.control_key, placed_frame::control_key());
    // The descriptor prints field names only: a canary never shows in its `Debug`.
    let shown = format!("{descriptor:?}");
    assert!(canaries().iter().all(|canary| !shown.contains(canary)));
}

#[tokio::test]
async fn every_refusal_of_the_frame_maps_to_its_typed_exit() {
    let big = vec![b' '; MAXIMUM_FRAME_BYTES + 1];
    let at_the_bound = vec![b' '; MAXIMUM_FRAME_BYTES];
    let mut unknown_field: serde_json::Value =
        serde_json::from_slice(&frame(ORIGIN)).expect("json");
    unknown_field["surprise"] = json!(1);
    let no_text_key = frame_with(ORIGIN, json!([]));
    let mut other_generation: serde_json::Value =
        serde_json::from_slice(&frame(ORIGIN)).expect("json");
    other_generation["generation"] = json!(8);
    let mut other_placement: serde_json::Value =
        serde_json::from_slice(&frame(ORIGIN)).expect("json");
    other_placement["placement_id"] = json!("12".repeat(16));
    let cases: Vec<(Vec<u8>, DescriptorCause, StartExit)> = vec![
        (
            big,
            DescriptorCause::TooLarge,
            StartExit::DescriptorRejected,
        ),
        (
            at_the_bound,
            DescriptorCause::Malformed,
            StartExit::DescriptorRejected,
        ),
        (
            Vec::new(),
            DescriptorCause::Malformed,
            StartExit::DescriptorRejected,
        ),
        (
            b"{\"version\":1".to_vec(),
            DescriptorCause::Malformed,
            StartExit::DescriptorRejected,
        ),
        (
            serde_json::to_vec(&unknown_field).expect("json"),
            DescriptorCause::Malformed,
            StartExit::DescriptorRejected,
        ),
        (
            serde_json::to_vec(&other_generation).expect("json"),
            DescriptorCause::PlacementMismatch,
            StartExit::DescriptorRejected,
        ),
        (
            serde_json::to_vec(&other_placement).expect("json"),
            DescriptorCause::PlacementMismatch,
            StartExit::DescriptorRejected,
        ),
        (
            no_text_key,
            DescriptorCause::ProviderKeyMissing,
            StartExit::ProviderKeyMissing,
        ),
    ];
    for (bytes, cause, exit) in cases {
        let error = refusal_of(&bytes).await;
        assert!(
            matches!(error, FrameError::Refused(refused) if refused.cause == cause),
            "{cause:?}: {error:?}"
        );
        assert_eq!(error.exit(), exit);
        assert_eq!(PlacedError::Frame(error).exit_code(), exit.code());
    }
}

#[tokio::test]
async fn an_unreadable_stdin_is_a_refused_frame() {
    let error = read_descriptor(Broken, &expected())
        .await
        .expect_err("an unreadable frame");
    assert_eq!(error, FrameError::Unreadable(ErrorKind::BrokenPipe));
    assert_eq!(error.exit(), StartExit::DescriptorRejected);
}

#[tokio::test(start_paused = true)]
async fn a_pipe_the_placer_never_closes_is_refused_at_the_deadline_on_a_controlled_clock() {
    let (mut writer, reader) = tokio::io::duplex(1024);
    writer
        .write_all(b"{\"version\":1")
        .await
        .expect("a partial frame");
    let started = tokio::time::Instant::now();
    let error = read_descriptor(reader, &expected())
        .await
        .expect_err("a frame that never ends");
    assert_eq!(error, FrameError::TimedOut);
    assert_eq!(started.elapsed(), FRAME_DEADLINE);
    assert_eq!(error.exit(), StartExit::DescriptorRejected);
    drop(writer);
}

#[test]
fn the_exit_of_each_start_failure_is_typed_or_one() {
    let io = ErrorKind::AddrInUse;
    assert_eq!(
        PlacedError::OriginScheme.exit(),
        Some(StartExit::DescriptorRejected)
    );
    assert_eq!(
        PlacedError::Bind(BindRole::Players, io).exit(),
        Some(StartExit::BindFailed)
    );
    assert_eq!(PlacedError::Bind(BindRole::Control, io).exit_code(), 68);
    // No typed exit for these: the supervisor reads exit 1 as an early exit.
    let custody = PlacedError::Custody(crate::custody::CustodyRefusal {
        cause: CustodyCause::Swap,
    });
    for error in [
        custody,
        PlacedError::Entropy,
        PlacedError::PlacedEntry,
        PlacedError::DevelopmentBuild,
    ] {
        assert_eq!(error.exit(), None);
        assert_eq!(error.exit_code(), 1);
    }
}

#[tokio::test]
async fn the_custody_check_comes_before_any_byte_of_the_frame_is_read() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened_paths(directory.path());
    fs::write(&paths.core_pattern, "core\n").expect("a pattern that keeps dumps");
    let read = Arc::new(AtomicBool::new(false));
    let error = PlacedStart::begin(
        Tripwire(Arc::clone(&read)),
        &placed(CustodyMode::Enforced),
        paths,
    )
    .await
    .expect_err("a machine that keeps dumps");
    assert_eq!(
        error,
        PlacedError::Custody(crate::custody::CustodyRefusal {
            cause: CustodyCause::CorePattern
        })
    );
    assert!(!read.load(Ordering::SeqCst), "stdin was not read");
}

#[tokio::test]
async fn an_enforced_start_needs_an_https_origin_and_a_relaxed_one_takes_http() {
    let directory = tempfile::tempdir().expect("a directory");
    let paths = hardened_paths(directory.path());
    let http = frame("http://127.0.0.1:7100");
    let refused = PlacedStart::begin(&http[..], &placed(CustodyMode::Enforced), paths.clone())
        .await
        .expect_err("http is refused when enforced");
    assert_eq!(refused, PlacedError::OriginScheme);
    let https = frame(ORIGIN);
    let start = PlacedStart::begin(&https[..], &placed(CustodyMode::Enforced), paths)
        .await
        .expect("https and a hardened machine start");
    assert_eq!(start.custody.key(), "verified");
    // A relaxed run reads no custody file and takes the local origin.
    let absent = CustodyPaths::under(&directory.path().join("absent"));
    let relaxed = PlacedStart::begin(&http[..], &placed(CustodyMode::Preview), absent)
        .await
        .expect("a local run starts");
    assert_eq!(relaxed.custody.key(), "relaxed");
}

#[tokio::test]
async fn each_start_gets_its_own_invocation_id_and_no_canary_shows_in_the_started_value() {
    let directory = tempfile::tempdir().expect("a directory");
    let absent = CustodyPaths::under(&directory.path().join("absent"));
    let bytes = frame("http://127.0.0.1:7100");
    let first = PlacedStart::begin(&bytes[..], &placed(CustodyMode::Preview), absent.clone())
        .await
        .expect("starts");
    let second = PlacedStart::begin(&bytes[..], &placed(CustodyMode::Preview), absent)
        .await
        .expect("starts");
    assert_eq!(first.invocation_id.len(), 32);
    assert!(
        first
            .invocation_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    );
    assert_ne!(first.invocation_id, second.invocation_id);
    let shown = format!("{first:?}");
    assert!(canaries().iter().all(|canary| !shown.contains(canary)));
}

#[test]
fn the_expect_argument_names_the_placement_the_frame_must_carry() {
    let options = parse_serve_options(&[
        "--expect-placement".to_owned(),
        expect_argument(),
        "--bind".to_owned(),
        "127.0.0.1:7100".to_owned(),
        "--control".to_owned(),
        "127.0.0.1:7101".to_owned(),
    ])
    .expect("parses");
    assert_eq!(options.placement.expect("placed").expected, expected());
}

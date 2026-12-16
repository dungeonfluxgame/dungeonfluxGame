use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use image::{DynamicImage, ImageFormat};
use sha2::{Digest, Sha256};

use crate::backends::codex_cli::ImageKind;
use crate::backends::codex_cli::process::ProcessRunner;

use super::aspect::{
    ASPECT_TOLERANCE_PERCENT, framing_preserving_crop, normalize_edit_aspect,
    should_normalize_edit_aspect, within_aspect_tolerance,
};
use super::staging::{
    AttemptFolder, NEXT_ATTEMPT, cleanup_line, describe, read_delivered, stage_pictures,
};
use super::types::map_work_folder_failure;
use super::{
    CleanupCause, CleanupError, MAXIMUM_PICTURES, OneShotConfig, OneShotError, OneShotRequest,
    generate, generate_with_runner,
};

#[test]
fn the_attempt_future_can_move_between_worker_threads() {
    fn assert_send<T: Send>(_: &T) {}
    let config = OneShotConfig {
        executable: PathBuf::from("codex"),
        work_root: std::env::temp_dir(),
        agent_model: None,
        codex_home: None,
        extra_args: Vec::new(),
        reasoning_effort: None,
        deadline: Duration::from_secs(1),
    };
    let request = OneShotRequest {
        prompt: "a lake".to_owned(),
        width_px: 16,
        height_px: 9,
        base: None,
        references: Vec::new(),
    };
    assert_send(&generate(&config, &request));
}

#[test]
fn a_png_header_gives_its_real_size() {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&13_u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&1672_u32.to_be_bytes());
    bytes.extend_from_slice(&941_u32.to_be_bytes());
    assert_eq!(describe(&bytes), Some(("image/png", 1672, 941)));
}

fn tiny_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbImage::new(2, 2)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

#[tokio::test]
async fn references_are_staged_in_order_after_the_base() {
    let work_root = attempt_work_root("references");
    let (folder, attempt) = AttemptFolder::create(&work_root).await.unwrap();
    let picture = tiny_png();
    let request = OneShotRequest {
        prompt: "the two of them".to_owned(),
        width_px: 16,
        height_px: 9,
        base: Some(picture.clone()),
        references: vec![picture.clone(), picture],
    };
    let (kind, staged) = stage_pictures(attempt.inputs(), &request).await.unwrap();
    let names: Vec<_> = staged
        .iter()
        .map(|reference| reference.path().file_name().unwrap().to_owned())
        .collect();
    folder.remove().await.unwrap();
    let _ = std::fs::remove_dir_all(&work_root);
    assert_eq!(kind, ImageKind::Edit);
    assert_eq!(names, ["base.png", "reference-1.png", "reference-2.png"]);
}

#[tokio::test]
async fn references_without_a_base_make_a_generation_that_follows_them() {
    let work_root = attempt_work_root("references-only");
    let (folder, attempt) = AttemptFolder::create(&work_root).await.unwrap();
    let request = OneShotRequest {
        prompt: "him again".to_owned(),
        width_px: 16,
        height_px: 9,
        base: None,
        references: vec![tiny_png()],
    };
    let (kind, staged) = stage_pictures(attempt.inputs(), &request).await.unwrap();
    folder.remove().await.unwrap();
    let _ = std::fs::remove_dir_all(&work_root);
    assert_eq!(kind, ImageKind::Generate);
    assert_eq!(staged.len(), 1);
}

#[tokio::test]
async fn a_reference_that_is_not_a_picture_is_refused_by_name() {
    let work_root = attempt_work_root("reference-unreadable");
    let (folder, attempt) = AttemptFolder::create(&work_root).await.unwrap();
    let request = OneShotRequest {
        prompt: "him again".to_owned(),
        width_px: 16,
        height_px: 9,
        base: None,
        references: vec![b"not a picture".to_vec()],
    };
    let error = stage_pictures(attempt.inputs(), &request)
        .await
        .expect_err("text is no reference");
    folder.remove().await.unwrap();
    let _ = std::fs::remove_dir_all(&work_root);
    assert_eq!(
        error,
        OneShotError::InvalidRequest("a reference is not a readable picture")
    );
}

#[tokio::test]
async fn more_pictures_than_the_backend_takes_are_refused_before_any_work() {
    let work = std::env::temp_dir();
    let config = OneShotConfig {
        executable: work.join("no-such-codex-executable.exe"),
        work_root: work,
        agent_model: None,
        codex_home: None,
        extra_args: Vec::new(),
        reasoning_effort: None,
        deadline: Duration::from_secs(5),
    };
    let request = OneShotRequest {
        prompt: "a crowd".to_owned(),
        width_px: 16,
        height_px: 9,
        base: Some(tiny_png()),
        references: vec![tiny_png(); MAXIMUM_PICTURES],
    };
    let error = generate(&config, &request)
        .await
        .expect_err("one picture too many");
    assert_eq!(
        error,
        OneShotError::InvalidRequest("the request attaches more pictures than the backend takes")
    );
}

#[test]
fn bytes_that_are_not_a_picture_describe_as_nothing() {
    assert_eq!(describe(b"not a picture at all, just text"), None);
}

#[tokio::test]
async fn an_unusable_request_is_refused_before_any_work() {
    let config = OneShotConfig {
        executable: PathBuf::from("codex"),
        work_root: std::env::temp_dir(),
        agent_model: None,
        codex_home: None,
        extra_args: Vec::new(),
        reasoning_effort: None,
        deadline: Duration::from_secs(1),
    };
    let request = OneShotRequest {
        prompt: "a lake".to_owned(),
        width_px: 16,
        height_px: 9,
        base: None,
        references: Vec::new(),
    };
    let error = generate(&config, &request)
        .await
        .expect_err("a relative path is refused");
    assert_eq!(error.key(), "invalid_config");
}

#[tokio::test]
async fn a_missing_executable_is_a_transport_failure() {
    let work = std::env::temp_dir();
    let config = OneShotConfig {
        executable: work.join("no-such-codex-executable.exe"),
        work_root: work,
        agent_model: None,
        codex_home: None,
        extra_args: Vec::new(),
        reasoning_effort: None,
        deadline: Duration::from_secs(5),
    };
    let request = OneShotRequest {
        prompt: "a lake".to_owned(),
        width_px: 16,
        height_px: 9,
        base: None,
        references: Vec::new(),
    };
    let error = generate(&config, &request)
        .await
        .expect_err("nothing to run");
    assert_eq!(error.key(), "transport", "{error:?}");
}

#[tokio::test]
async fn a_work_root_that_cannot_hold_folders_is_invalid_config_not_an_unreadable_picture() {
    let blocker = std::env::temp_dir().join(format!(
        "df-imagery-oneshot-blocker-{}-{}",
        std::process::id(),
        NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&blocker, b"a file, not a folder").unwrap();
    let config = OneShotConfig {
        executable: std::env::temp_dir().join("no-such-codex-executable.exe"),
        work_root: blocker.clone(),
        agent_model: None,
        codex_home: None,
        extra_args: Vec::new(),
        reasoning_effort: None,
        deadline: Duration::from_secs(5),
    };
    let request = OneShotRequest {
        prompt: "a lake".to_owned(),
        width_px: 16,
        height_px: 9,
        base: None,
        references: Vec::new(),
    };
    let error = generate(&config, &request)
        .await
        .expect_err("no folder can be made");
    std::fs::remove_file(&blocker).unwrap();
    assert_eq!(error.key(), "invalid_config", "{error:?}");
}

fn attempt_work_root(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "df-imagery-oneshot-{name}-{}-{}",
        std::process::id(),
        NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed)
    ))
}

#[tokio::test]
async fn a_cancelled_attempt_folder_dropped_on_a_worker_is_removed_on_the_blocking_pool() {
    let work_root = attempt_work_root("cancelled");
    let (folder, _attempt) = AttemptFolder::create(&work_root).await.unwrap();
    let root = folder.root.clone().expect("a new folder has its root");
    assert!(root.is_dir());
    drop(folder);
    // The delete runs detached on the blocking pool: wait for it, bounded.
    for _ in 0..500 {
        if !root.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let removed = !root.exists();
    let _ = std::fs::remove_dir_all(&work_root);
    assert!(removed, "the cancelled attempt's folder was left behind");
}

#[test]
fn an_attempt_folder_dropped_outside_a_runtime_is_removed_on_the_spot() {
    let work_root = attempt_work_root("unscheduled");
    let (folder, _attempt) = AttemptFolder::create_blocking(&work_root).unwrap();
    let root = folder.root.clone().expect("a new folder has its root");
    assert!(root.is_dir());
    drop(folder);
    let removed = !root.exists();
    let _ = std::fs::remove_dir_all(&work_root);
    assert!(removed, "the attempt's folder was left behind");
}

#[tokio::test]
async fn a_folder_that_cannot_be_removed_surfaces_its_cause() {
    let work_root = attempt_work_root("cleanup");
    let (folder, _attempt) = AttemptFolder::create(&work_root).await.unwrap();
    let root = folder.root.clone().expect("a new folder has its root");
    // Removed out from under the attempt, so its own removal fails.
    std::fs::remove_dir_all(&root).unwrap();
    let cleanup = folder.remove().await;
    let _ = std::fs::remove_dir_all(&work_root);
    assert_eq!(
        cleanup,
        Err(CleanupError {
            cause: CleanupCause::NotFound
        })
    );
}

#[tokio::test]
async fn a_removed_folder_reports_success() {
    let work_root = attempt_work_root("cleanup-ok");
    let (folder, _attempt) = AttemptFolder::create(&work_root).await.unwrap();
    let root = folder.root.clone().expect("a new folder has its root");
    let cleanup = folder.remove().await;
    let removed = !root.exists();
    let _ = std::fs::remove_dir_all(&work_root);
    assert_eq!(cleanup, Ok(()));
    assert!(removed);
}

#[test]
fn a_cleanup_line_holds_closed_keys_only() {
    let failure = CleanupError {
        cause: CleanupCause::from_io(std::io::ErrorKind::PermissionDenied),
    };
    let error = OneShotError::Refused {
        detail: "free text that never reaches the line".to_owned(),
    };
    assert_eq!(
        cleanup_line(failure, &error),
        "IMAGERY cleanup_failed kind=permission_denied outcome=refused"
    );
    for cause in CleanupCause::ALL {
        assert_eq!(CleanupCause::from_key(cause.key()), Some(*cause));
    }
    assert_eq!(
        CleanupCause::from_io(std::io::ErrorKind::AddrInUse),
        CleanupCause::Other
    );
}

#[test]
fn a_full_disk_or_locked_file_under_the_work_root_is_an_internal_failure_not_invalid_config() {
    for kind in [
        std::io::ErrorKind::StorageFull,
        std::io::ErrorKind::QuotaExceeded,
        std::io::ErrorKind::ResourceBusy,
        std::io::ErrorKind::Other,
    ] {
        let error = map_work_folder_failure(kind);
        assert_eq!(error.key(), "internal", "{kind:?} gave {error:?}");
    }
}

#[test]
fn a_denied_or_read_only_work_root_is_invalid_config_naming_the_cause() {
    assert_eq!(
        map_work_folder_failure(std::io::ErrorKind::PermissionDenied),
        OneShotError::InvalidConfig("the work folder does not let this process create folders")
    );
    assert_eq!(
        map_work_folder_failure(std::io::ErrorKind::ReadOnlyFilesystem),
        OneShotError::InvalidConfig("the work folder is on a read-only file system")
    );
}

#[tokio::test]
async fn read_delivered_enforces_size_bound_and_sha256_digest() {
    let work_root = attempt_work_root("read-delivered");
    let (folder, attempt) = AttemptFolder::create(&work_root).await.unwrap();
    let file = attempt.outputs().join("delivered.png");
    let bytes = tiny_png();
    let digest = crate::lower_hex(&Sha256::digest(&bytes));
    std::fs::write(&file, &bytes).unwrap();

    let ok = read_delivered(file.clone(), digest.clone(), bytes.len() as u64)
        .await
        .unwrap();
    assert_eq!(ok, bytes);

    // Oversized file beyond the receipt's byte length is rejected.
    assert!(matches!(
        read_delivered(file.clone(), digest.clone(), (bytes.len() - 1) as u64).await,
        Err(OneShotError::Unreadable { .. })
    ));

    // Tampered file failing SHA-256 re-verification is rejected.
    let mut tampered = bytes.clone();
    tampered[0] ^= 0xff;
    std::fs::write(&file, &tampered).unwrap();
    assert!(matches!(
        read_delivered(file, digest, bytes.len() as u64).await,
        Err(OneShotError::Unreadable { .. })
    ));

    let _ = folder.remove().await;
}

struct ScriptedMultiRunner {
    attempts: std::sync::Mutex<std::collections::VecDeque<Vec<Vec<u8>>>>,
    spawns: std::sync::atomic::AtomicUsize,
    write_png_on_spawn: Option<usize>,
}

struct ScriptedSession {
    lines: std::collections::VecDeque<Vec<u8>>,
}

impl crate::backends::codex_cli::process::ProcessSession for ScriptedSession {
    async fn send(
        &mut self,
        _bytes: &[u8],
    ) -> Result<(), crate::backends::codex_cli::process::ProcessError> {
        Ok(())
    }

    async fn next_line(
        &mut self,
        _max_line_bytes: usize,
    ) -> Result<Option<Vec<u8>>, crate::backends::codex_cli::process::ProcessError> {
        Ok(self.lines.pop_front())
    }

    async fn finish(&mut self) -> Result<(), crate::backends::codex_cli::process::ProcessError> {
        Ok(())
    }

    async fn kill(&mut self) -> Result<(), crate::backends::codex_cli::process::ProcessError> {
        Ok(())
    }
}

impl ProcessRunner for ScriptedMultiRunner {
    type Session = ScriptedSession;

    async fn spawn(
        &self,
        spec: &crate::backends::codex_cli::process::ProcessSpec,
        _limits: &crate::backends::codex_cli::process::StreamLimits,
    ) -> Result<Self::Session, crate::backends::codex_cli::process::ProcessError> {
        let spawn_index = self.spawns.fetch_add(1, Ordering::SeqCst);
        let mut lines = self
            .attempts
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_default();
        if self.write_png_on_spawn == Some(spawn_index) {
            let outputs = spec.cwd.parent().unwrap().join("outputs");
            let file = outputs.join("retried.png");
            std::fs::write(&file, tiny_png()).unwrap();
            let completed = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {
                    "threadId": "thread-1",
                    "turn": {
                        "id": "turn-1",
                        "status": "completed",
                        "items": [{
                            "id": "item-retry",
                            "type": "imageGeneration",
                            "status": "completed",
                            "savedPath": file.to_string_lossy(),
                        }]
                    }
                }
            })
            .to_string()
            .into_bytes();
            lines.push(completed);
        }
        Ok(ScriptedSession {
            lines: lines.into(),
        })
    }
}

fn base_handshake_lines() -> Vec<Vec<u8>> {
    vec![
        br#"{"jsonrpc":"2.0","id":0,"result":{"codexHome":"/tmp"}}"#.to_vec(),
        br#"{"jsonrpc":"2.0","id":1,"result":{"thread":{"id":"thread-1"}}}"#.to_vec(),
        br#"{"jsonrpc":"2.0","id":2,"result":{"turn":{"id":"turn-1"}}}"#.to_vec(),
    ]
}

#[tokio::test]
async fn oneshot_retries_once_on_no_artifact_and_never_retries_moderation_or_unknown() {
    let work_root = attempt_work_root("retry");
    std::fs::create_dir_all(&work_root).unwrap();
    let config = OneShotConfig {
        executable: work_root.join("fake-codex.exe"),
        work_root: work_root.clone(),
        agent_model: None,
        codex_home: None,
        extra_args: Vec::new(),
        reasoning_effort: Some("low".to_owned()),
        deadline: Duration::from_secs(10),
    };
    let req = OneShotRequest {
        prompt: "a stone lantern".to_owned(),
        width_px: 16,
        height_px: 16,
        base: None,
        references: Vec::new(),
    };

    // Attempt 1 returns NoArtifact; attempt 2 succeeds.
    let mut first = base_handshake_lines();
    let no_artifact_turn = concat!(
        r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"thread-1","#,
        r#""turn":{"id":"turn-1","status":"completed","items":[]}}}"#,
    );
    first.push(no_artifact_turn.as_bytes().to_vec());
    let second = base_handshake_lines();
    let runner = ScriptedMultiRunner {
        attempts: std::sync::Mutex::new([first.clone(), second].into()),
        spawns: std::sync::atomic::AtomicUsize::new(0),
        write_png_on_spawn: Some(1),
    };
    let image = generate_with_runner(&config, &req, &runner)
        .await
        .expect("retry after NoArtifact succeeds");
    assert_eq!(runner.spawns.load(Ordering::SeqCst), 2);
    assert_eq!(image.mime, "image/png");

    // Moderation refusal must NEVER retry and maps to ModerationBlocked.
    let mut moderated = base_handshake_lines();
    let policy_turn = concat!(
        r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"thread-1","#,
        r#""turn":{"id":"turn-1","status":"failed","items":[],"#,
        r#""error":{"codexErrorInfo":"cyberPolicy","httpStatusCode":400}}}}"#,
    );
    moderated.push(policy_turn.as_bytes().to_vec());
    let mod_runner = ScriptedMultiRunner {
        attempts: std::sync::Mutex::new([moderated, first.clone()].into()),
        spawns: std::sync::atomic::AtomicUsize::new(0),
        write_png_on_spawn: None,
    };
    let err = generate_with_runner(&config, &req, &mod_runner)
        .await
        .expect_err("moderation refused");
    assert_eq!(err, OneShotError::ModerationBlocked);
    assert_eq!(mod_runner.spawns.load(Ordering::SeqCst), 1);

    // Child EOF (LostOutput) must NEVER retry and surfaces child_eof detail.
    let eof_runner = ScriptedMultiRunner {
        attempts: std::sync::Mutex::new([base_handshake_lines()].into()),
        spawns: std::sync::atomic::AtomicUsize::new(0),
        write_png_on_spawn: None,
    };
    let err = generate_with_runner(&config, &req, &eof_runner)
        .await
        .expect_err("eof interrupted");
    assert_eq!(
        err,
        OneShotError::Interrupted {
            detail: "child_eof".to_owned()
        }
    );
    assert_eq!(eof_runner.spawns.load(Ordering::SeqCst), 1);

    let _ = std::fs::remove_dir_all(&work_root);
}

fn png_with_center_marker(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(width, height, |x, y| {
        let in_center =
            x >= width / 3 && x < (width * 2) / 3 && y >= height / 3 && y < (height * 2) / 3;
        if in_center {
            image::Rgb([220, 40, 40])
        } else {
            image::Rgb([40, 80, 160])
        }
    });
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .unwrap();
    bytes
}

#[test]
fn continuity_edit_aspect_normalization_fixes_1602x981_drift_to_crisp_1536x1024() {
    // Reproduces ALPHA-150: asked=1672x1115 (3:2), base=1536x1024 (3:2),
    // Codex edit delivered 1602x981 (~8.2% aspect drift).
    let asked = (1672, 1115);
    let base = (1536, 1024);
    let drifted = (1602, 981);

    assert!(should_normalize_edit_aspect(asked, drifted));
    // Already-crisp 1536x1024 edit needs zero normalization.
    assert!(!should_normalize_edit_aspect(asked, (1536, 1024)));
    // Catastrophic orientation flip (> 25% drift) must not be destructively cropped.
    assert!(!should_normalize_edit_aspect(asked, (1024, 1536)));

    // Framing-preserving crop trims only 65px from left/right (4%), 0px vertically.
    assert_eq!(framing_preserving_crop(drifted, base), (65, 0, 1472, 981));

    let delivered_bytes = png_with_center_marker(1602, 981);
    let normalized = normalize_edit_aspect(&delivered_bytes, drifted, asked, base).unwrap();
    assert_eq!((normalized.width_px, normalized.height_px), (1536, 1024));
    assert_eq!(normalized.mime, "image/png");
    assert!(within_aspect_tolerance(
        asked,
        (normalized.width_px, normalized.height_px),
        ASPECT_TOLERANCE_PERCENT,
    ));

    let decoded = image::load_from_memory(&normalized.bytes)
        .unwrap()
        .to_rgb8();
    assert_eq!(decoded.dimensions(), (1536, 1024));
    assert_eq!(decoded.get_pixel(768, 512).0, [220, 40, 40]);
}

#[tokio::test]
async fn oneshot_edit_normalizes_1602x981_to_base_1536x1024_and_keeps_fresh_untouched() {
    struct FixedOutputRunner {
        output_png: Vec<u8>,
    }

    impl ProcessRunner for FixedOutputRunner {
        type Session = ScriptedSession;

        async fn spawn(
            &self,
            spec: &crate::backends::codex_cli::process::ProcessSpec,
            _limits: &crate::backends::codex_cli::process::StreamLimits,
        ) -> Result<Self::Session, crate::backends::codex_cli::process::ProcessError> {
            let outputs = spec.cwd.parent().unwrap().join("outputs");
            let file = outputs.join("delivered.png");
            std::fs::write(&file, &self.output_png).unwrap();
            let mut lines = base_handshake_lines();
            let completed = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {
                    "threadId": "thread-1",
                    "turn": {
                        "id": "turn-1",
                        "status": "completed",
                        "items": [{
                            "id": "item-edit",
                            "type": "imageGeneration",
                            "status": "completed",
                            "savedPath": file.to_string_lossy(),
                        }]
                    }
                }
            })
            .to_string()
            .into_bytes();
            lines.push(completed);
            Ok(ScriptedSession {
                lines: lines.into(),
            })
        }
    }

    let work_root = attempt_work_root("alpha-150");
    std::fs::create_dir_all(&work_root).unwrap();
    let config = OneShotConfig {
        executable: work_root.join("fake-codex.exe"),
        work_root: work_root.clone(),
        agent_model: None,
        codex_home: None,
        extra_args: Vec::new(),
        reasoning_effort: Some("low".to_owned()),
        deadline: Duration::from_secs(10),
    };
    let drifted_png = png_with_center_marker(1602, 981);
    let base_3_2_png = png_with_center_marker(1536, 1024);
    let runner = FixedOutputRunner {
        output_png: drifted_png.clone(),
    };

    // Continuity edit (`base: Some(1536x1024)`): 1602x981 normalizes to crisp 1536x1024.
    let edit_req = OneShotRequest {
        prompt: "The baker hands over a loaf.".to_owned(),
        width_px: 1672,
        height_px: 1115,
        base: Some(base_3_2_png),
        references: Vec::new(),
    };
    let edited = generate_with_runner(&config, &edit_req, &runner)
        .await
        .expect("continuity edit succeeds");
    assert_eq!((edited.width_px, edited.height_px), (1536, 1024));
    assert_eq!(
        edited.sha256_hex,
        crate::lower_hex(&Sha256::digest(&edited.bytes))
    );

    // Fresh render (`base: None`): delivered bytes stay untouched.
    let fresh_req = OneShotRequest {
        prompt: "A bakery interior.".to_owned(),
        width_px: 1672,
        height_px: 1115,
        base: None,
        references: Vec::new(),
    };
    let fresh = generate_with_runner(&config, &fresh_req, &runner)
        .await
        .expect("fresh render succeeds");
    assert_eq!((fresh.width_px, fresh.height_px), (1602, 981));

    let _ = std::fs::remove_dir_all(&work_root);
}

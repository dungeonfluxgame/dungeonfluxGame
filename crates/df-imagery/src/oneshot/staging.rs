//! Per-attempt workspace folder management, picture staging, header inspection, and verified reads.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::backends::codex_cli::{AttemptDirs, ImageKind, StagedReference};

use super::types::{
    CleanupCause, CleanupError, OneShotError, OneShotRequest, map_work_folder_failure,
};

pub(super) static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(0);

/// A folder of its own for one attempt. `remove` deletes it off the async thread; dropping it
/// unremoved (a cancelled attempt) deletes it on the blocking pool, or on the spot outside a
/// runtime.
pub(super) struct AttemptFolder {
    pub(super) root: Option<PathBuf>,
}

impl AttemptFolder {
    /// Creates the attempt's folders on a blocking thread.
    pub(super) async fn create(work_root: &Path) -> Result<(Self, AttemptDirs), OneShotError> {
        let work_root = work_root.to_owned();
        tokio::task::spawn_blocking(move || Self::create_blocking(&work_root))
            .await
            .map_err(|_| OneShotError::Internal)?
            .map_err(|error| map_work_folder_failure(error.kind()))
    }

    pub(super) fn create_blocking(work_root: &Path) -> std::io::Result<(Self, AttemptDirs)> {
        let number = NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let root = work_root.join(format!("oneshot-{}-{stamp:x}-{number}", std::process::id()));
        let scratch = root.join("scratch");
        let inputs = root.join("inputs");
        let outputs = root.join("outputs");
        for directory in [&scratch, &inputs, &outputs] {
            std::fs::create_dir_all(directory)?;
        }
        let folder = Self { root: Some(root) };
        Ok((folder, AttemptDirs::new(scratch, inputs, outputs)))
    }

    /// Removes the folder on a blocking thread. A leftover costs only disk space, never the
    /// picture, so the caller decides how to record a failure.
    pub(super) async fn remove(mut self) -> Result<(), CleanupError> {
        let Some(root) = self.root.take() else {
            return Ok(());
        };
        tokio::task::spawn_blocking(move || std::fs::remove_dir_all(root))
            .await
            .map_err(|_| CleanupError {
                cause: CleanupCause::Stopped,
            })?
            .map_err(|error| CleanupError {
                cause: CleanupCause::from_io(error.kind()),
            })
    }
}

impl Drop for AttemptFolder {
    fn drop(&mut self) {
        let Some(root) = self.root.take() else {
            return;
        };
        // The folder is ours and holds only this attempt; leftovers are only disk space. A
        // cancelled attempt is dropped on an async worker, so inside a runtime the delete goes to
        // the blocking pool; outside one there is no worker to keep free.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(move || std::fs::remove_dir_all(root));
            }
            Err(_) => {
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }
}

/// The real size and type of verified bytes: the PNG header directly, otherwise the container
/// header.
pub(super) fn describe(bytes: &[u8]) -> Option<(&'static str, u32, u32)> {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() >= 24 && bytes.starts_with(PNG) && &bytes[12..16] == b"IHDR" {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some(("image/png", width, height));
    }
    let header = crate::source_header(bytes).ok()?;
    let mime = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::WebP => "image/webp",
        image::ImageFormat::Png => "image/png",
        _ => return None,
    };
    Some((
        mime,
        header.dimensions.width_px(),
        header.dimensions.height_px(),
    ))
}

/// Stages the request's pictures in the attempt's inputs, the base first: an edit when there is a
/// base, otherwise a generation that follows the references.
pub(super) async fn stage_pictures(
    inputs: &Path,
    request: &OneShotRequest,
) -> Result<(ImageKind, Vec<StagedReference>), OneShotError> {
    let mut staged = Vec::with_capacity(request.references.len() + 1);
    if let Some(base) = &request.base {
        staged
            .push(stage_picture(inputs, "base", base, "the base is not a readable picture").await?);
    }
    for (index, reference) in request.references.iter().enumerate() {
        let stem = format!("reference-{}", index + 1);
        staged.push(
            stage_picture(
                inputs,
                &stem,
                reference,
                "a reference is not a readable picture",
            )
            .await?,
        );
    }
    let kind = if request.base.is_some() {
        ImageKind::Edit
    } else {
        ImageKind::Generate
    };
    Ok((kind, staged))
}

/// Stages `picture` in the attempt's inputs as `<stem>.<its own type's extension>` with its digest,
/// so the backend's preflight checks it like any staged reference. A picture that does not read is
/// refused with `unreadable`.
async fn stage_picture(
    inputs: &Path,
    stem: &str,
    picture: &[u8],
    unreadable: &'static str,
) -> Result<StagedReference, OneShotError> {
    let (mime, _, _) = describe(picture).ok_or(OneShotError::InvalidRequest(unreadable))?;
    let extension = match mime {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "png",
    };
    let path = inputs.join(format!("{stem}.{extension}"));
    let digest = crate::lower_hex(&Sha256::digest(picture));
    let (target, bytes) = (path.clone(), picture.to_vec());
    tokio::task::spawn_blocking(move || std::fs::write(target, bytes))
        .await
        .map_err(|_| OneShotError::Internal)?
        .map_err(|error| map_work_folder_failure(error.kind()))?;
    StagedReference::new(path, &digest).map_err(|_| OneShotError::Internal)
}

/// A failed attempt returns only its error, so a folder it also left behind is recorded here:
/// `IMAGERY cleanup_failed kind=<cleanup key> outcome=<error key>`.
pub(super) fn record_unreturned_cleanup(cleanup: Result<(), CleanupError>, error: &OneShotError) {
    if let Err(failure) = cleanup {
        df_observe::record_audit_line("IMAGERY", cleanup_line(failure, error));
    }
}

pub(super) fn cleanup_line(failure: CleanupError, error: &OneShotError) -> String {
    format!(
        "IMAGERY cleanup_failed kind={} outcome={}",
        failure.cause.key(),
        error.key()
    )
}

/// Reads the verified artifact's bytes on a blocking thread with strict size and SHA-256 checks.
pub(super) async fn read_delivered(
    path: PathBuf,
    expected_digest_hex: String,
    max_bytes: u64,
) -> Result<Vec<u8>, OneShotError> {
    tokio::task::spawn_blocking(move || {
        crate::backends::codex_cli::artifact::read_verified_bytes(
            &path,
            &expected_digest_hex,
            max_bytes,
        )
    })
    .await
    .map_err(|_| OneShotError::Internal)?
    .map_err(|error| OneShotError::Unreadable {
        kind: format!("{error:?}"),
    })
}

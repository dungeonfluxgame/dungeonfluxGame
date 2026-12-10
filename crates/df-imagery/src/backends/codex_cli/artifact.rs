//! Owned-output artifact verification for Codex image receipts.
//!
//! A `savedPath` from the CLI is a normalized absolute path claim, not proof:
//! it may point outside the attempt, at missing bytes, or at undecodable
//! content. This module confines the claim to the service-owned output
//! directory (lexically on normalized Windows-equivalent forms, then through
//! canonical symlink resolution), reads one open handle under a max-plus-one
//! bound with checked arithmetic, records its SHA-256, runs the asset owner
//! decoder for MIME, pixel bounds and dimensions, and scans decoded pixels
//! for actual transparency when the request requires alpha.
//!
//! What stays explicit: the digest is recorded, never compared against a
//! server value that does not exist; symlink resolution narrows but cannot
//! fully close a replace-between-check-and-read race, so the service imports
//! verified bytes into the owned directory and revalidates the digest.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use df_assets::{ImageRejection, validate_image};

use crate::output::OutputFormat;

/// Length of a lowercase hex SHA-256 digest.
pub(crate) const SHA256_HEX_CHARS: usize = 64;

/// Why a claimed artifact path was refused before publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtifactError {
    NotAbsolute,
    ForeignPath,
    InvalidRoot,
    Missing,
    /// Observed prefix length (`max_bytes + 1`): a truthful lower bound on
    /// the file length, never the full length, because reading stays bounded.
    TooLarge {
        bytes: u64,
    },
    Unreadable,
    UnknownExtension,
    Rejected(ImageRejection),
    AlphaMismatch,
    FormatMismatch,
    DigestMismatch,
}

impl std::fmt::Display for ArtifactError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAbsolute => formatter.write_str("the artifact path is not absolute"),
            Self::ForeignPath => formatter.write_str("the artifact path is outside the job folder"),
            Self::InvalidRoot => formatter.write_str("the artifact root is invalid"),
            Self::Missing => formatter.write_str("the artifact is missing"),
            Self::TooLarge { bytes } => write!(
                formatter,
                "the artifact is at least {bytes} bytes, too large"
            ),
            Self::Unreadable => formatter.write_str("the artifact could not be read"),
            Self::UnknownExtension => formatter.write_str("the artifact has an unknown extension"),
            Self::Rejected(rejection) => {
                write!(formatter, "the artifact image was rejected: {rejection:?}")
            }
            Self::AlphaMismatch => {
                formatter.write_str("the artifact alpha does not match the request")
            }
            Self::FormatMismatch => {
                formatter.write_str("the artifact format does not match the request")
            }
            Self::DigestMismatch => formatter.write_str("the artifact digest does not match"),
        }
    }
}

impl std::error::Error for ArtifactError {}

/// Bytes the asset owner decoded and measured, with their recorded digest.
/// Carrying the bytes lets publication import without a second trusting read.
#[derive(Clone, PartialEq)]
pub(crate) struct VerifiedArtifact {
    path: PathBuf,
    digest_sha256_hex: String,
    mime: String,
    width_px: u32,
    height_px: u32,
    byte_len: usize,
    bytes: Vec<u8>,
    has_alpha: bool,
}

/// Debug keeps routing facts and the digest but never the image bytes: this
/// is the verified-data boundary, so a format here must not dump raster
/// content into logs or diagnostics.
impl fmt::Debug for VerifiedArtifact {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VerifiedArtifact")
            .field("path", &self.path)
            .field("digest_sha256_hex", &self.digest_sha256_hex)
            .field("mime", &self.mime)
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .field("byte_len", &self.byte_len)
            .field("has_alpha", &self.has_alpha)
            .finish()
    }
}

impl VerifiedArtifact {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn digest_sha256_hex(&self) -> &str {
        &self.digest_sha256_hex
    }

    pub(crate) fn mime(&self) -> &str {
        &self.mime
    }

    pub(crate) fn width_px(&self) -> u32 {
        self.width_px
    }

    pub(crate) fn height_px(&self) -> u32 {
        self.height_px
    }

    pub(crate) fn byte_len(&self) -> usize {
        self.byte_len
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn has_alpha(&self) -> bool {
        self.has_alpha
    }

    /// Rebinds verified bytes to their imported location: digest, decoded
    /// facts and bytes are unchanged, only the identifying path moves from
    /// the mutable helper claim to the owned service import.
    pub(crate) fn imported_at(&self, path: PathBuf) -> Self {
        Self {
            path,
            digest_sha256_hex: self.digest_sha256_hex.clone(),
            mime: self.mime.clone(),
            width_px: self.width_px,
            height_px: self.height_px,
            byte_len: self.byte_len,
            bytes: self.bytes.clone(),
            has_alpha: self.has_alpha,
        }
    }
}

fn lexical_clean(path: &Path) -> Result<PathBuf, ArtifactError> {
    if !path.is_absolute() {
        if is_windows_absolute(&path.to_string_lossy()) {
            return lexical_clean_windows(&path.to_string_lossy());
        }
        return Err(ArtifactError::NotAbsolute);
    }
    if is_windows_path(&path.to_string_lossy()) {
        return lexical_clean_windows(&path.to_string_lossy());
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => clean.push(prefix.as_os_str()),
            Component::RootDir => clean.push(Component::RootDir),
            Component::CurDir => {}
            Component::ParentDir => {
                if !clean.pop() {
                    return Err(ArtifactError::ForeignPath);
                }
            }
            Component::Normal(part) => clean.push(part),
        }
    }
    Ok(clean)
}

fn is_windows_absolute(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() >= 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return bytes[0].is_ascii_alphabetic();
    }
    text.starts_with("\\\\?\\") || text.starts_with("//?/")
}

fn is_windows_path(text: &str) -> bool {
    text.contains('\\') || is_windows_absolute(text)
}

fn lexical_clean_windows(raw: &str) -> Result<PathBuf, ArtifactError> {
    let normalized = normalize_windows(raw);
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('\\') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if parts.pop().is_none() {
                return Err(ArtifactError::ForeignPath);
            }
            continue;
        }
        parts.push(part);
    }
    Ok(PathBuf::from(parts.join("\\")))
}

fn normalize_windows(raw: &str) -> String {
    let mut text = raw.replace('/', "\\");
    if let Some(stripped) = text
        .strip_prefix("\\\\?\\UNC\\")
        .or_else(|| text.strip_prefix("\\\\?\\unc\\"))
    {
        text = format!("\\\\{stripped}");
    } else if let Some(stripped) = text
        .strip_prefix("\\\\?\\")
        .or_else(|| text.strip_prefix("//?/"))
    {
        text = stripped.to_owned();
    }
    text.to_ascii_lowercase()
}

fn windows_equivalent(first: &str, second: &str) -> bool {
    normalize_windows(first) == normalize_windows(second)
}

fn windows_starts_with(path: &str, root: &str) -> bool {
    let path = normalize_windows(path);
    let root = normalize_windows(root);
    path == root || path.starts_with(&format!("{root}\\"))
}

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn is_symlink_or_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Walks every relative component beneath `root` and refuses any symlink or reparse point.
fn verify_no_symlink_segments<I, S>(root: &Path, segments: I) -> Result<(), ArtifactError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut current = root.to_path_buf();
    let mut saw_any = false;
    for segment in segments {
        saw_any = true;
        current.push(segment.as_ref());
        let meta = std::fs::symlink_metadata(&current).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => ArtifactError::Missing,
            _ => ArtifactError::Unreadable,
        })?;
        if is_symlink_or_reparse(&meta) {
            return Err(ArtifactError::ForeignPath);
        }
    }
    if !saw_any {
        return Err(ArtifactError::ForeignPath);
    }
    Ok(())
}

/// Confines a claimed path to the owned output directory: lexical first on
/// normalized equivalent forms so `C:\...` and `\\?\C:\...` compare equal,
/// then symlink-free relative component walk beneath the canonical root,
/// then canonical confinement with the same equivalence so verbatim roots match.
pub(crate) fn contained_path(raw: &str, root: &Path) -> Result<PathBuf, ArtifactError> {
    if raw.is_empty() {
        return Err(ArtifactError::NotAbsolute);
    }
    let raw_windows = is_windows_path(raw);
    let root_text = root.to_string_lossy().into_owned();
    let root_windows = is_windows_path(&root_text);
    if raw_windows || root_windows {
        // A bare relative claim or a rooted-but-driveless claim (`\x`) is not
        // absolute on Windows; it is refused before confinement downgrades it.
        if !Path::new(raw).is_absolute() && !is_windows_absolute(raw) {
            return Err(ArtifactError::NotAbsolute);
        }
        if !root.is_absolute() && !is_windows_absolute(&root_text) {
            return Err(ArtifactError::InvalidRoot);
        }
        let clean = lexical_clean_windows(raw)?;
        let clean_root =
            lexical_clean_windows(&root_text).map_err(|_| ArtifactError::InvalidRoot)?;
        let clean_text = clean.to_string_lossy().into_owned();
        let root_clean_text = clean_root.to_string_lossy().into_owned();
        if windows_equivalent(&clean_text, &root_clean_text)
            || !windows_starts_with(&clean_text, &root_clean_text)
        {
            return Err(ArtifactError::ForeignPath);
        }
        let canonical_root = std::fs::canonicalize(root).map_err(|_| ArtifactError::InvalidRoot)?;
        let suffix = clean_text
            .get(root_clean_text.len() + 1..)
            .ok_or(ArtifactError::ForeignPath)?;
        verify_no_symlink_segments(
            &canonical_root,
            suffix.split('\\').filter(|segment| !segment.is_empty()),
        )?;
        let canonical =
            std::fs::canonicalize(Path::new(raw)).map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => ArtifactError::Missing,
                _ => ArtifactError::Unreadable,
            })?;
        let canonical_text = canonical.to_string_lossy().into_owned();
        let canonical_root_text = canonical_root.to_string_lossy().into_owned();
        if windows_equivalent(&canonical_text, &canonical_root_text)
            || !windows_starts_with(&canonical_text, &canonical_root_text)
        {
            return Err(ArtifactError::ForeignPath);
        }
        return Ok(canonical);
    }
    let clean = lexical_clean(Path::new(raw))?;
    let clean_root = lexical_clean(root).map_err(|_| ArtifactError::InvalidRoot)?;
    if clean == clean_root || !clean.starts_with(&clean_root) {
        return Err(ArtifactError::ForeignPath);
    }
    let canonical_root =
        std::fs::canonicalize(&clean_root).map_err(|_| ArtifactError::InvalidRoot)?;
    let relative = clean
        .strip_prefix(&clean_root)
        .map_err(|_| ArtifactError::ForeignPath)?;
    let mut segments = Vec::new();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(ArtifactError::ForeignPath);
        };
        segments.push(part);
    }
    verify_no_symlink_segments(&canonical_root, segments)?;
    let canonical = std::fs::canonicalize(&clean).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ArtifactError::Missing,
        _ => ArtifactError::Unreadable,
    })?;
    if canonical == canonical_root || !canonical.starts_with(&canonical_root) {
        return Err(ArtifactError::ForeignPath);
    }
    Ok(canonical)
}

/// Opens a regular file without following symlinks or reparse points, and re-verifies handle
/// identity and metadata after opening.
fn open_regular_file_nofollow(path: &Path) -> Result<File, ArtifactError> {
    let link_meta = std::fs::symlink_metadata(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ArtifactError::Missing,
        _ => ArtifactError::Unreadable,
    })?;
    if !link_meta.is_file() || is_symlink_or_reparse(&link_meta) {
        return Err(ArtifactError::Unreadable);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ArtifactError::Missing,
        _ => ArtifactError::Unreadable,
    })?;
    let metadata = file.metadata().map_err(|_| ArtifactError::Unreadable)?;
    if !metadata.is_file() || is_symlink_or_reparse(&metadata) {
        return Err(ArtifactError::Unreadable);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.dev() != link_meta.dev() || metadata.ino() != link_meta.ino() {
            return Err(ArtifactError::Unreadable);
        }
    }
    Ok(file)
}

/// Reads one open regular-file handle under a max-plus-one bound with checked
/// arithmetic: a growing file cannot allocate beyond the bound before refusal.
/// `TooLarge` therefore reports the observed `max_bytes + 1` prefix length, a
/// truthful lower bound on the file length, not the full length.
pub(crate) fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ArtifactError> {
    let file = open_regular_file_nofollow(path)?;
    let limit = max_bytes.checked_add(1).ok_or(ArtifactError::Unreadable)?;
    // The observed prefix must be addressable before any byte is read.
    usize::try_from(limit).map_err(|_| ArtifactError::Unreadable)?;
    let mut handle = file.take(limit);
    let mut bytes = Vec::new();
    handle
        .read_to_end(&mut bytes)
        .map_err(|_| ArtifactError::Unreadable)?;
    let len_u64 = bytes.len() as u64;
    if len_u64 > max_bytes {
        return Err(ArtifactError::TooLarge { bytes: len_u64 });
    }
    Ok(bytes)
}

/// Re-walks all relative path components beneath `root` to verify no intermediate directory
/// became a symlink before opening `path` with no-follow semantics.
fn read_bounded_under(root: &Path, path: &Path, max_bytes: u64) -> Result<Vec<u8>, ArtifactError> {
    let canonical_root = std::fs::canonicalize(root).map_err(|_| ArtifactError::InvalidRoot)?;
    if let Ok(relative) = path.strip_prefix(&canonical_root) {
        let mut segments = Vec::new();
        for component in relative.components() {
            let Component::Normal(part) = component else {
                return Err(ArtifactError::ForeignPath);
            };
            segments.push(part);
        }
        verify_no_symlink_segments(&canonical_root, segments)?;
    } else {
        let path_text = normalize_windows(&path.to_string_lossy());
        let root_text = normalize_windows(&canonical_root.to_string_lossy());
        if path_text == root_text || !path_text.starts_with(&format!("{root_text}\\")) {
            return Err(ArtifactError::ForeignPath);
        }
        let suffix = &path_text[root_text.len() + 1..];
        verify_no_symlink_segments(
            &canonical_root,
            suffix.split('\\').filter(|segment| !segment.is_empty()),
        )?;
    }
    read_bounded(path, max_bytes)
}

/// Lowercase hex SHA-256 of complete bytes.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    crate::lower_hex(&Sha256::digest(bytes))
}

/// Re-reads an artifact under a strict byte cap and verifies its SHA-256 digest matches
/// `expected_sha256_hex`, returning the verified bytes.
pub(crate) fn read_verified_bytes(
    path: &Path,
    expected_sha256_hex: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, ArtifactError> {
    let bytes = read_bounded(path, max_bytes)?;
    if sha256_hex(&bytes) == expected_sha256_hex {
        Ok(bytes)
    } else {
        Err(ArtifactError::DigestMismatch)
    }
}

/// Re-reads a staged reference and compares it against the digest the service
/// recorded when staging, so substituted bytes fail before any CLI launch.
pub(crate) fn check_staged_bytes(
    path: &Path,
    expected_sha256_hex: &str,
    max_bytes: u64,
) -> Result<(), ArtifactError> {
    read_verified_bytes(path, expected_sha256_hex, max_bytes).map(|_| ())
}

fn extension_claim(file_name: &str) -> Result<(&'static str, &'static str), ArtifactError> {
    let extension = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Ok(("image/png", "png")),
        "jpg" | "jpeg" => Ok(("image/jpeg", "jpg")),
        "webp" => Ok(("image/webp", "webp")),
        _ => Err(ArtifactError::UnknownExtension),
    }
}

/// Verifies one claimed artifact: ownership, bounded complete bytes, asset
/// decoding, metadata-stripping re-encoding, dimensions and format against
/// the frozen request, and actual pixel transparency when required.
pub(crate) fn verify_artifact(
    raw_path: &str,
    outputs_root: &Path,
    max_bytes: u64,
    format: OutputFormat,
    require_alpha: bool,
) -> Result<VerifiedArtifact, ArtifactError> {
    let path = contained_path(raw_path, outputs_root)?;
    let raw_bytes = read_bounded_under(outputs_root, &path, max_bytes)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let (mime, extension) = extension_claim(file_name)?;
    let validated = validate_image(&raw_bytes, mime, extension).map_err(ArtifactError::Rejected)?;
    if validated.mime != format.mime() {
        return Err(ArtifactError::FormatMismatch);
    }
    let bytes = validated.bytes;
    let has_alpha =
        decoded_has_transparency(&bytes, format, validated.width_px, validated.height_px);
    if require_alpha && !has_alpha {
        return Err(ArtifactError::AlphaMismatch);
    }
    let byte_len = bytes.len();
    Ok(VerifiedArtifact {
        path,
        digest_sha256_hex: sha256_hex(&bytes),
        mime: validated.mime.to_owned(),
        width_px: validated.width_px,
        height_px: validated.height_px,
        byte_len,
        bytes,
        has_alpha,
    })
}

/// Hard cap on decoder allocations when scanning verified pixels for alpha (128 MiB).
const MAX_ALPHA_SCAN_ALLOC_BYTES: u64 = 128 * 1024 * 1024;

fn decoded_has_transparency(
    bytes: &[u8],
    format: OutputFormat,
    width_px: u32,
    height_px: u32,
) -> bool {
    let image_format = match format {
        OutputFormat::Png => image::ImageFormat::Png,
        OutputFormat::Jpeg => image::ImageFormat::Jpeg,
        OutputFormat::WebP => image::ImageFormat::WebP,
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(width_px);
    limits.max_image_height = Some(height_px);
    limits.max_alloc = Some(MAX_ALPHA_SCAN_ALLOC_BYTES);
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image_format);
    reader.limits(limits);
    let Ok(image) = reader.decode() else {
        return false;
    };
    match image {
        image::DynamicImage::ImageRgba8(map) => map.pixels().any(|pixel| pixel[3] < 255),
        image::DynamicImage::ImageRgba16(map) => map.pixels().any(|pixel| pixel[3] < u16::MAX),
        image::DynamicImage::ImageRgba32F(map) => map.pixels().any(|pixel| pixel[3] < 1.0),
        image::DynamicImage::ImageLumaA8(map) => map.pixels().any(|pixel| pixel[1] < 255),
        image::DynamicImage::ImageLumaA16(map) => map.pixels().any(|pixel| pixel[1] < u16::MAX),
        _ => false,
    }
}

#[cfg(test)]
#[path = "artifact_tests.rs"]
mod tests;

#[cfg(test)]
mod symlink_hardening_tests {
    use std::fs;

    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let root = base.join(format!(
            "df-codex-artifact-sym-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("outputs")).unwrap();
        fs::create_dir_all(root.join("elsewhere")).unwrap();
        root
    }

    #[test]
    fn symlinked_intermediate_dirs_and_files_are_rejected() {
        let root = scratch_dir("reject");
        let outputs = root.join("outputs");
        let elsewhere = root.join("elsewhere");
        let real_inside = outputs.join("real.png");
        let outside_file = elsewhere.join("outside.png");
        fs::write(&real_inside, b"inside").unwrap();
        fs::write(&outside_file, b"outside").unwrap();

        // 1. Intermediate symlinked/junctioned directory beneath outputs_root is rejected.
        let linked_dir = outputs.join("linked-dir");
        let created_dir_link = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&elsewhere, &linked_dir).is_ok()
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_dir(&elsewhere, &linked_dir).is_ok()
            }
        };
        if created_dir_link {
            let via_dir_link = linked_dir.join("outside.png");
            assert_eq!(
                contained_path(&via_dir_link.to_string_lossy(), &outputs),
                Err(ArtifactError::ForeignPath)
            );
            assert_eq!(
                read_bounded_under(&outputs, &via_dir_link, 1024),
                Err(ArtifactError::ForeignPath)
            );
        }

        // 2. Symlinked artifact file (even pointing inside outputs_root) is rejected.
        let linked_file = outputs.join("link.png");
        let created_file_link = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&real_inside, &linked_file).is_ok()
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_file(&real_inside, &linked_file).is_ok()
            }
        };
        if created_file_link {
            assert_eq!(
                contained_path(&linked_file.to_string_lossy(), &outputs),
                Err(ArtifactError::ForeignPath)
            );
            assert_eq!(
                read_bounded(&linked_file, 1024),
                Err(ArtifactError::Unreadable)
            );
        }

        // 3. Regular file under real nested directory still succeeds.
        let nested = outputs.join("sub");
        fs::create_dir_all(&nested).unwrap();
        let nested_file = nested.join("ok.png");
        fs::write(&nested_file, b"ok").unwrap();
        let confined = contained_path(&nested_file.to_string_lossy(), &outputs).unwrap();
        assert_eq!(
            read_bounded_under(&outputs, &confined, 1024).unwrap(),
            b"ok"
        );

        let _ = fs::remove_dir_all(&root);
    }
}

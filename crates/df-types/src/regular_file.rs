//! Symlink- and reparse-point-safe regular file opening and bounded reading for native hosts.
//!
//! Unifies platform-specific `O_NOFOLLOW` / `FILE_FLAG_OPEN_REPARSE_POINT` handling so file-backed
//! stores, save files, replays, and provider artifact readers share one vetted boundary.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read};
use std::path::Path;

/// Platform `O_NOFOLLOW` open flag on Unix targets (`0` on unsupported Unix targets).
#[cfg(unix)]
pub const O_NOFOLLOW: i32 = {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "arm", target_arch = "aarch64"),
    ))]
    {
        0o100_000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "arm", target_arch = "aarch64")),
    ))]
    {
        0o400_000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android",
    )))]
    {
        0
    }
};

/// Platform `ELOOP` errno returned when `O_NOFOLLOW` encounters a symbolic link.
#[cfg(unix)]
pub const ELOOP_ERRNO: i32 = {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    {
        62
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    )))]
    {
        40
    }
};

/// Windows `CreateFile` flag that opens a reparse point itself rather than following it.
#[cfg(windows)]
pub const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Windows file attribute bit marking symlinks, junctions, and other reparse points.
#[cfg(windows)]
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Returns `true` when `metadata` describes a symlink or Windows reparse point.
#[must_use]
pub fn is_symlink_or_reparse(metadata: &Metadata) -> bool {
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

/// Applies platform no-follow flags (`O_NOFOLLOW` on Unix, `FILE_FLAG_OPEN_REPARSE_POINT` on
/// Windows) to `options` for opening a path without traversing a symlink or reparse point.
pub fn apply_no_follow_flags(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        if O_NOFOLLOW != 0 {
            options.custom_flags(O_NOFOLLOW);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
}

/// Returns `true` when `name` matches a Windows reserved DOS device name (such as `CON`, `NUL`,
/// `COM1`..`COM9`, `LPT1`..`LPT9`), ignoring any extension and trailing spaces or dots.
#[must_use]
pub fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.']);
    matches!(
        stem.to_ascii_lowercase().as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

/// Opens `path` read-only without following symlinks or Windows reparse points, verifying both
/// pre-open `symlink_metadata` and post-open handle metadata describe the same regular file.
pub fn open_regular_file_no_follow(path: &Path) -> io::Result<(File, Metadata)> {
    let link_meta = fs::symlink_metadata(path)?;
    if is_symlink_or_reparse(&link_meta) || !link_meta.file_type().is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "path is not a regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    apply_no_follow_flags(&mut options);
    let file = options.open(path)?;
    let opened_meta = file.metadata()?;
    if is_symlink_or_reparse(&opened_meta) || !opened_meta.file_type().is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "opened handle is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if opened_meta.dev() != link_meta.dev() || opened_meta.ino() != link_meta.ino() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "opened handle changed identity",
            ));
        }
    }
    Ok((file, opened_meta))
}

/// Reads a regular file without following symlinks or reparse points, rejecting files larger than
/// `max_bytes` both before reading and while streaming from the open handle.
pub fn read_bounded_regular_file(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let (file, opened_meta) = open_regular_file_no_follow(path)?;
    if opened_meta.len() > max_bytes {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "file exceeded maximum size",
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "file exceeded maximum size",
        ));
    }
    Ok(bytes)
}

/// Reads a bounded regular UTF-8 text file without following symlinks or reparse points.
pub fn read_bounded_regular_file_string(path: &Path, max_bytes: u64) -> io::Result<String> {
    let bytes = read_bounded_regular_file(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::ErrorKind;

    use super::{read_bounded_regular_file, read_bounded_regular_file_string};

    #[test]
    fn reads_bounded_regular_file_and_rejects_oversized_or_directory() {
        let dir =
            std::env::temp_dir().join(format!("df-types-regular-file-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test directory");
        let file = dir.join("sample.txt");
        fs::write(&file, b"hello world").expect("write test file");

        assert_eq!(
            read_bounded_regular_file_string(&file, 32).expect("read bounded text"),
            "hello world"
        );
        let too_large = read_bounded_regular_file(&file, 4).expect_err("reject oversize");
        assert_eq!(too_large.kind(), ErrorKind::InvalidData);
        let is_dir = read_bounded_regular_file(&dir, 32).expect_err("reject directory");
        assert_eq!(is_dir.kind(), ErrorKind::InvalidData);

        let _ = fs::remove_dir_all(&dir);
    }
}

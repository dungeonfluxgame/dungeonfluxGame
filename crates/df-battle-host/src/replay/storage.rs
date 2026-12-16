//! Replay file storage, hardened no-follow regular-file reads, replay ID validation, and directory
//! listing.
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use df_battlefield::timeline::{ReplayEntry, ReplayList};

use crate::limits::{
    MAXIMUM_LISTED_REPLAYS, MAXIMUM_REPLAY_FILE_BYTES, MAXIMUM_REPLAY_ID_CHARS,
};

use super::{REPLAY_FORMAT_VERSION, Recording, ReplayError, ReplayLine};

/// A replay file's extension.
const REPLAY_EXTENSION: &str = "jsonl";

/// Hard upper bound on bytes read when loading a saved replay file (`32 MiB`).
const MAX_REPLAY_READ_BYTES: u64 = 32 * 1024 * 1024;

/// An open replay file, written a line at a time.
pub(super) struct ReplayFile {
    writer: BufWriter<File>,
    bytes: u64,
}

impl ReplayFile {
    pub(super) fn create(directory: &Path, id: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(replay_path(directory, id))?;
        Ok(Self {
            writer: BufWriter::new(file),
            bytes: 0,
        })
    }

    /// Writes and flushes one line; returns its length in bytes.
    pub(super) fn write(&mut self, line: &ReplayLine) -> std::io::Result<u64> {
        let mut text = serde_json::to_vec(line)?;
        text.push(b'\n');
        self.writer.write_all(&text)?;
        self.writer.flush()?;
        let length = u64::try_from(text.len()).unwrap_or(u64::MAX);
        self.bytes += length;
        Ok(length)
    }

    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }
}

pub(super) fn replay_path(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{id}.{REPLAY_EXTENSION}"))
}

#[cfg(unix)]
const O_NOFOLLOW: i32 = {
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

fn open_regular_file_no_follow(path: &Path) -> std::io::Result<File> {
    let link_meta = std::fs::symlink_metadata(path)?;
    if is_symlink_or_reparse(&link_meta) || !link_meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "replay path is not a regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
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
    let file = options.open(path)?;
    let opened_meta = file.metadata()?;
    if is_symlink_or_reparse(&opened_meta) || !opened_meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "replay path is not a regular file",
        ));
    }
    Ok(file)
}

fn is_windows_reserved_device_name(name: &str) -> bool {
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

/// Whether `id` can name a replay file: letters, digits, `-` and `_`, not too long, and never a
/// Windows reserved DOS device name.
pub fn is_replay_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAXIMUM_REPLAY_ID_CHARS
        && id
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || "-_".contains(letter))
        && !is_windows_reserved_device_name(id)
}

/// Reads saved replay `id` from `directory`.
pub fn read_replay(directory: &Path, id: &str) -> Result<Recording, ReplayError> {
    read_replay_with_limit(
        directory,
        id,
        MAX_REPLAY_READ_BYTES.min(MAXIMUM_REPLAY_FILE_BYTES),
    )
}

fn read_replay_with_limit(
    directory: &Path,
    id: &str,
    max_bytes: u64,
) -> Result<Recording, ReplayError> {
    if !is_replay_id(id) {
        return Err(ReplayError::InvalidId);
    }
    let path = replay_path(directory, id);
    let unreadable = |reason: String| ReplayError::Unreadable {
        id: id.to_owned(),
        reason,
    };
    let link_meta = std::fs::symlink_metadata(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ReplayError::Unknown(id.to_owned())
        } else {
            unreadable(error.to_string())
        }
    })?;
    if is_symlink_or_reparse(&link_meta) || !link_meta.file_type().is_file() {
        return Err(unreadable("replay path is not a regular file".to_owned()));
    }
    if link_meta.len() > max_bytes {
        return Err(ReplayError::TooLarge(id.to_owned()));
    }
    let file = open_regular_file_no_follow(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ReplayError::Unknown(id.to_owned())
        } else {
            unreadable(error.to_string())
        }
    })?;
    if file.metadata().is_ok_and(|meta| meta.len() > max_bytes) {
        return Err(ReplayError::TooLarge(id.to_owned()));
    }
    let mut raw = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|error| unreadable(error.to_string()))?;
    if u64::try_from(raw.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(ReplayError::TooLarge(id.to_owned()));
    }
    let mut lines = BufReader::new(raw.as_slice()).lines();
    let first = lines
        .next()
        .ok_or_else(|| unreadable("it is empty".to_owned()))?
        .map_err(|error| unreadable(error.to_string()))?;
    let header = match serde_json::from_str::<ReplayLine>(&first) {
        Ok(ReplayLine::Header(header)) => header,
        Ok(_) => return Err(unreadable("its first line is not a header".to_owned())),
        Err(error) => return Err(unreadable(format!("line 1: {error}"))),
    };
    if header.version != REPLAY_FORMAT_VERSION {
        return Err(unreadable(format!(
            "it is format version {}, this host reads {REPLAY_FORMAT_VERSION}",
            header.version
        )));
    }
    let mut recording = Recording {
        header,
        steps: Vec::new(),
        checkpoints: BTreeMap::new(),
        revisions: BTreeMap::new(),
        narrations: BTreeMap::new(),
    };
    for (index, line) in lines.enumerate() {
        let number = index + 2;
        let line = line.map_err(|error| unreadable(error.to_string()))?;
        match serde_json::from_str::<ReplayLine>(&line) {
            Ok(ReplayLine::Step(step)) if step.step == recording.end() + 1 => {
                recording.push_step(step);
            }
            Ok(ReplayLine::Step(step)) => {
                return Err(unreadable(format!(
                    "line {number}: step {} is out of order",
                    step.step
                )));
            }
            Ok(ReplayLine::Checkpoint { step, checkpoint }) if step <= recording.end() => {
                recording.insert_checkpoint(step, checkpoint);
            }
            Ok(ReplayLine::Checkpoint { step, .. }) => {
                return Err(unreadable(format!(
                    "line {number}: checkpoint {step} comes before its step"
                )));
            }
            Ok(ReplayLine::Revision {
                step,
                script_revision,
            }) => {
                recording.revisions.insert(step, script_revision);
            }
            Ok(ReplayLine::Narration { step, narration }) if step <= recording.end() => {
                recording.narrations.insert(step, narration);
            }
            Ok(ReplayLine::Narration { step, .. }) => {
                return Err(unreadable(format!(
                    "line {number}: narration {step} comes before its step"
                )));
            }
            Ok(ReplayLine::Header(_)) => {
                return Err(unreadable(format!("line {number}: a second header")));
            }
            Err(error) => return Err(unreadable(format!("line {number}: {error}"))),
        }
    }
    if !recording.checkpoints.contains_key(&0) {
        return Err(unreadable("it has no checkpoint at step 0".to_owned()));
    }
    Ok(recording)
}

/// The saved replays in `directory` (of `level` when given), newest first. Files that are not
/// replays are left out.
pub fn list_replays(directory: &Path, level: Option<&str>) -> ReplayList {
    let mut replays: Vec<ReplayEntry> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some(REPLAY_EXTENSION) {
                return None;
            }
            let bytes = entry.metadata().ok()?.len();
            let mut first = String::new();
            BufReader::new(File::open(&path).ok()?)
                .read_line(&mut first)
                .ok()?;
            let ReplayLine::Header(header) = serde_json::from_str(&first).ok()? else {
                return None;
            };
            Some(ReplayEntry {
                id: header.id,
                level: header.level,
                recorded_at_ms: header.recorded_at_ms,
                parent: header.parent.map(|parent| parent.id),
                bytes,
            })
        })
        .filter(|entry| level.is_none_or(|level| entry.level == level))
        .collect();
    replays.sort_by(|first, second| {
        (second.recorded_at_ms, &second.id).cmp(&(first.recorded_at_ms, &first.id))
    });
    replays.truncate(MAXIMUM_LISTED_REPLAYS);
    ReplayList { replays }
}

#[cfg(test)]
mod replay_hardening_tests {
    use super::*;

    #[test]
    fn replay_id_rejects_windows_reserved_dos_device_names() {
        for reserved in [
            "con", "CON", "prn", "aux", "AUX", "nul", "NUL", "com1", "COM9", "lpt1", "LPT9",
        ] {
            assert!(
                !is_replay_id(reserved),
                "reserved DOS device name {reserved} must be rejected"
            );
            assert!(matches!(
                read_replay(Path::new("."), reserved),
                Err(ReplayError::InvalidId)
            ));
        }
        assert!(is_replay_id("console-1"));
        assert!(is_replay_id("church-1234-0"));
    }

    #[test]
    fn read_replay_rejects_oversized_files_and_symlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let big = dir.path().join("oversized.jsonl");
        std::fs::write(&big, vec![b'x'; 512]).expect("write oversized");
        assert!(matches!(
            read_replay_with_limit(dir.path(), "oversized", 128),
            Err(ReplayError::TooLarge(id)) if id == "oversized"
        ));

        let outside = dir.path().join("outside-target.txt");
        std::fs::write(&outside, b"{}").expect("write outside");
        let link = dir.path().join("linked.jsonl");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
        if linked {
            assert!(matches!(
                read_replay(dir.path(), "linked"),
                Err(ReplayError::Unreadable { .. })
            ));
        }
    }
}

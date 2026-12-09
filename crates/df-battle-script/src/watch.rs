//! Notices saved files in the watched folders by polling their size and modification time, which
//! works the same on every platform and needs no watcher thread.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::modules::WATCHED_FOLDERS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    length: u64,
}

/// The last seen stamp of every `.lua` and `.json` file under the watched folders.
pub(crate) struct SourceWatch {
    root: PathBuf,
    seen: BTreeMap<String, Stamp>,
    /// The files' revision since the last scan that found a change; worked out when first asked.
    revision: Option<String>,
}

impl SourceWatch {
    pub(crate) fn new(root: &Path) -> Self {
        let mut watch = Self {
            root: root.to_path_buf(),
            seen: BTreeMap::new(),
            revision: None,
        };
        watch.seen = watch.scan();
        watch
    }

    /// Files added, changed or deleted since the last call, relative to the root with `/`
    /// separators, in path order.
    pub(crate) fn changed_files(&mut self) -> Vec<String> {
        let current = self.scan();
        let mut changed: Vec<String> = current
            .iter()
            .filter(|(file, stamp)| self.seen.get(*file) != Some(stamp))
            .map(|(file, _)| file.clone())
            .collect();
        changed.extend(
            self.seen
                .keys()
                .filter(|file| !current.contains_key(*file))
                .cloned(),
        );
        changed.sort();
        if !changed.is_empty() || current.len() != self.seen.len() {
            self.revision = None;
        }
        self.seen = current;
        changed
    }

    /// [`script_revision`] of the files as the last scan found them. Hashing every file is the
    /// costly part of a turn start (measured 2026-12-08: 17 ms of a 43 ms tick), so it is done
    /// again only after a scan finds a file added, changed or removed.
    pub(crate) fn revision(&mut self) -> &str {
        self.revision
            .get_or_insert_with(|| script_revision(&self.root))
    }

    fn scan(&self) -> BTreeMap<String, Stamp> {
        let mut found = BTreeMap::new();
        for folder in WATCHED_FOLDERS {
            collect_files(&self.root.join(folder), folder, &mut found);
        }
        found
    }
}

/// The revision of the battle scripts and data under `root`: an FNV-1a 64 hash of every watched
/// `.lua` and `.json` file's path and bytes, in path order, as 16 hex digits. Two roots with the
/// same files have the same revision; a replay records it to tell when the scripts changed since.
fn script_revision(root: &Path) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut files = BTreeMap::new();
    for folder in WATCHED_FOLDERS {
        collect_files(&root.join(folder), folder, &mut files);
    }
    let mut hash = OFFSET;
    let mut add = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(PRIME);
        }
    };
    for file in files.keys() {
        add(file.as_bytes());
        add(&[0]);
        // A file that vanished between the scan and the read counts as empty.
        add(&std::fs::read(root.join(file)).unwrap_or_default());
        add(&[0]);
    }
    format!("{hash:016x}")
}

/// A folder that cannot be read (not created yet, or removed) holds no files for this scan.
fn collect_files(directory: &Path, relative: &str, found: &mut BTreeMap<String, Stamp>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let is_dir = metadata.is_dir();
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if !is_dir && !name.ends_with(".lua") && !name.ends_with(".json") {
            continue;
        }
        let relative_path = format!("{relative}/{name}");
        if is_dir {
            collect_files(&entry.path(), &relative_path, found);
        } else {
            let stamp = Stamp {
                modified: metadata.modified().ok(),
                length: metadata.len(),
            };
            found.insert(relative_path, stamp);
        }
    }
}

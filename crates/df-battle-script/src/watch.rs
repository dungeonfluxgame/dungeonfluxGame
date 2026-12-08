//! Notices saved files in the watched folders by polling their size and modification time, which
//! works the same on every platform and needs no watcher thread.
use crate::modules::WATCHED_FOLDERS;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    length: u64,
}

/// The last seen stamp of every `.lua` and `.json` file under the watched folders.
pub(crate) struct SourceWatch {
    root: PathBuf,
    seen: BTreeMap<String, Stamp>,
}

impl SourceWatch {
    pub(crate) fn new(root: &Path) -> Self {
        let mut watch = Self {
            root: root.to_path_buf(),
            seen: BTreeMap::new(),
        };
        watch.seen = watch.scan();
        watch
    }

    /// Files added or changed since the last call, relative to the root with `/` separators.
    pub(crate) fn changed_files(&mut self) -> Vec<String> {
        let current = self.scan();
        let changed = current
            .iter()
            .filter(|(file, stamp)| self.seen.get(*file) != Some(stamp))
            .map(|(file, _)| file.clone())
            .collect();
        self.seen = current;
        changed
    }

    fn scan(&self) -> BTreeMap<String, Stamp> {
        let mut found = BTreeMap::new();
        for folder in WATCHED_FOLDERS {
            collect_files(&self.root.join(folder), folder, &mut found);
        }
        found
    }
}

/// A folder that cannot be read (not created yet, or removed) holds no files for this scan.
fn collect_files(directory: &Path, relative: &str, found: &mut BTreeMap<String, Stamp>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative_path = format!("{relative}/{name}");
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            collect_files(&entry.path(), &relative_path, found);
        } else if name.ends_with(".lua") || name.ends_with(".json") {
            let stamp = Stamp {
                modified: metadata.modified().ok(),
                length: metadata.len(),
            };
            found.insert(relative_path, stamp);
        }
    }
}

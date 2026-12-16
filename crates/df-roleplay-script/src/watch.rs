//! Lightweight mtime + size snapshot scanner over `scripts_dir` (`*.lua` recursively, bounded
//! file count) requiring no background watcher threads, with a 250ms stat throttle.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// Upper bound on `.lua` files tracked in a single scan.
const MAX_WATCHED_FILES: usize = 512;
/// Upper bound on directory recursion depth under `scripts_dir`.
const MAX_SCAN_DEPTH: usize = 8;

/// Default minimum interval between automatic filesystem scans in [`ScriptWatch::poll_changed`].
pub const DEFAULT_RELOAD_THROTTLE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    length: u64,
}

/// Tracks the last-seen `(modified, length)` snapshot of every `.lua` file under a root folder.
#[derive(Debug, Clone)]
pub struct ScriptWatch {
    root: PathBuf,
    seen: BTreeMap<String, FileStamp>,
    min_poll_interval: Duration,
    last_scan: Instant,
}

impl ScriptWatch {
    /// Captures the initial snapshot of all `.lua` files under `root` with the default
    /// [`DEFAULT_RELOAD_THROTTLE`] (250ms) poll interval.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_min_interval(root, DEFAULT_RELOAD_THROTTLE)
    }

    /// Captures the initial snapshot of all `.lua` files under `root` with a custom minimum poll
    /// interval.
    pub fn with_min_interval(root: impl Into<PathBuf>, min_poll_interval: Duration) -> Self {
        let root = root.into();
        let seen = scan_root(&root);
        Self {
            root,
            seen,
            min_poll_interval,
            last_scan: Instant::now(),
        }
    }

    /// Updates the minimum interval between automatic [`Self::poll_changed`] filesystem scans.
    pub fn set_min_interval(&mut self, min_poll_interval: Duration) {
        self.min_poll_interval = min_poll_interval;
    }

    /// Returns the configured minimum poll interval.
    pub const fn min_interval(&self) -> Duration {
        self.min_poll_interval
    }

    /// Re-scans `root` at most once per `min_poll_interval` (default 250ms) and returns the
    /// relative path (using `/` separators) of the first added, modified, or removed `.lua` file
    /// since the previous snapshot, if any.
    pub fn poll_changed(&mut self) -> Option<String> {
        if !self.min_poll_interval.is_zero() && self.last_scan.elapsed() < self.min_poll_interval {
            return None;
        }
        self.poll_changed_now()
    }

    /// Immediately re-scans `root`, bypassing the throttle interval, and returns the relative path
    /// of the first added, modified, or removed `.lua` file since the previous snapshot, if any.
    pub fn poll_changed_now(&mut self) -> Option<String> {
        self.last_scan = Instant::now();
        let current = scan_root(&self.root);
        let mut first_changed: Option<String> = None;

        for (path, stamp) in &current {
            if self.seen.get(path) != Some(stamp) {
                first_changed = Some(path.clone());
                break;
            }
        }

        if first_changed.is_none() {
            for path in self.seen.keys() {
                if !current.contains_key(path) {
                    first_changed = Some(path.clone());
                    break;
                }
            }
        }

        self.seen = current;
        first_changed
    }
}

fn scan_root(root: &Path) -> BTreeMap<String, FileStamp> {
    let mut found = BTreeMap::new();
    collect_lua_files(root, "", 0, &mut found);
    found
}

fn collect_lua_files(
    directory: &Path,
    relative_prefix: &str,
    depth: usize,
    found: &mut BTreeMap<String, FileStamp>,
) {
    if depth > MAX_SCAN_DEPTH || found.len() >= MAX_WATCHED_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut paths: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, entry.path())
        })
        .collect();
    paths.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in paths {
        if found.len() >= MAX_WATCHED_FILES {
            return;
        }
        // Use symlink_metadata to avoid following directory symlink cycles.
        let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let file_type = sym_meta.file_type();
        if file_type.is_symlink() {
            continue;
        }
        let relative = if relative_prefix.is_empty() {
            name.clone()
        } else {
            format!("{relative_prefix}/{name}")
        };
        if file_type.is_dir() {
            collect_lua_files(&path, &relative, depth + 1, found);
        } else if file_type.is_file() && name.ends_with(".lua") {
            let stamp = FileStamp {
                modified: sym_meta.modified().ok(),
                length: sym_meta.len(),
            };
            found.insert(relative, stamp);
        }
    }
}

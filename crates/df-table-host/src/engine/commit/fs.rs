//! The filesystem under the file commit store: the `StoreFs` port, its real adapter and the
//! in-memory one the dev engine and the tests use.
//!
//! The file store (`file`) is written against this port and nothing else, so one algorithm runs
//! over the real disk (`RealFs`), over memory (`MemFs`, which `MemoryCommitStore` is built on) and
//! over the crash-simulating filesystem of the tests. Every operation fails with an `FsError`
//! that names the operation and a closed kind, never a platform error.
//!
//! Contract of the operations (Linux ext4 `data=ordered` or XFS on a local disk): `write_new`
//! creates a file that does not exist and syncs its bytes; `rename` replaces its target atomically
//! within one directory; `sync_dir` persists the entries created, renamed or removed in that
//! directory; `open_lock` creates or opens a file and takes an exclusive advisory lock that ends
//! with the returned guard (or the process). Windows development builds report
//! `Durability::ProcessCrashOnly`: `sync_dir` is a no-op there, so a head is visible to later
//! processes but not power-safe.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::format::Digest;

/// Which operation of the port failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FsOp {
    CreateDir,
    SyncDir,
    OpenLock,
    Read,
    WriteNew,
    SyncFile,
    Rename,
    Remove,
    Hash,
    List,
}

impl FsOp {
    /// The closed key of the operation (its serde name), as the log lines and records write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::CreateDir => "create_dir",
            Self::SyncDir => "sync_dir",
            Self::OpenLock => "open_lock",
            Self::Read => "read",
            Self::WriteNew => "write_new",
            Self::SyncFile => "sync_file",
            Self::Rename => "rename",
            Self::Remove => "remove",
            Self::Hash => "hash",
            Self::List => "list",
        }
    }
}

/// The closed set of reasons a filesystem operation fails, as far as the store tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoKind {
    NotFound,
    PermissionDenied,
    AlreadyExists,
    /// The lock is held by another owner.
    WouldBlock,
    StorageFull,
    Interrupted,
    /// The file is longer than the bound the caller gave.
    TooLarge,
    /// The operation did not finish in the time allowed.
    TimedOut,
    Other,
}

impl IoKind {
    /// The closed key of the reason (its serde name), as the log lines and records write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::PermissionDenied => "permission_denied",
            Self::AlreadyExists => "already_exists",
            Self::WouldBlock => "would_block",
            Self::StorageFull => "storage_full",
            Self::Interrupted => "interrupted",
            Self::TooLarge => "too_large",
            Self::TimedOut => "timed_out",
            Self::Other => "other",
        }
    }
}

impl From<std::io::ErrorKind> for IoKind {
    fn from(kind: std::io::ErrorKind) -> Self {
        match kind {
            std::io::ErrorKind::NotFound => Self::NotFound,
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            std::io::ErrorKind::AlreadyExists => Self::AlreadyExists,
            std::io::ErrorKind::WouldBlock => Self::WouldBlock,
            std::io::ErrorKind::StorageFull => Self::StorageFull,
            std::io::ErrorKind::Interrupted => Self::Interrupted,
            std::io::ErrorKind::TimedOut => Self::TimedOut,
            _ => Self::Other,
        }
    }
}

/// A failed filesystem operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsError {
    /// What the operating system said, in the store's closed vocabulary.
    pub kind: IoKind,
    /// The operation that failed.
    pub op: FsOp,
}

impl FsError {
    /// The failure of `op` with `kind`: what a `StoreFs` adapter (a fake included) answers when an
    /// operation does not happen.
    pub const fn new(op: FsOp, kind: IoKind) -> Self {
        Self { kind, op }
    }

    fn from_io(op: FsOp, error: &std::io::Error) -> Self {
        Self::new(op, error.kind().into())
    }
}

impl std::fmt::Display for FsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} failed: {}", self.op.key(), self.kind.key())
    }
}

impl std::error::Error for FsError {}

/// How much of a power loss the filesystem's own barriers survive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Durability {
    /// Directory entries are synced: a completed commit survives a power loss.
    PowerSafe,
    /// A completed commit survives the process ending, not a power loss (Windows development
    /// builds, and memory).
    ProcessCrashOnly,
}

impl Durability {
    /// The closed key of the durability (its serde name), as the log lines and records write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::PowerSafe => "power_safe",
            Self::ProcessCrashOnly => "process_crash_only",
        }
    }
}

/// The names of one directory page in ascending order, and whether more follow the last of them.
pub type Listing = (Vec<String>, bool);

/// The operations the file commit store needs of a filesystem. No operation but `create_dir`
/// crosses directories.
pub trait StoreFs: Send + 'static {
    /// Held for the store's life; dropping it releases the lock.
    type Lock: Send;

    /// Makes the directory (and its missing parents); one that exists is not an error.
    fn create_dir(&self, path: &Path) -> Result<(), FsError>;
    /// Makes the entries created, renamed or removed in the directory durable.
    fn sync_dir(&self, path: &Path) -> Result<(), FsError>;
    /// Creates or opens `path` and takes its exclusive lock; a lock held elsewhere is
    /// `IoKind::WouldBlock`.
    fn open_lock(&self, path: &Path) -> Result<Self::Lock, FsError>;
    /// The whole file, at most `limit` bytes (`IoKind::TooLarge` past that).
    fn read(&self, path: &Path, limit: u64) -> Result<Vec<u8>, FsError>;
    /// Creates `path` (it must not exist), writes `bytes` and syncs them.
    fn write_new(&self, path: &Path, bytes: &[u8]) -> Result<(), FsError>;
    /// Makes the bytes of an existing file durable.
    fn sync_file(&self, path: &Path) -> Result<(), FsError>;
    /// Moves `from` over `to` in one directory, atomically.
    fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError>;
    /// Removes a file (never a directory).
    fn remove(&self, path: &Path) -> Result<(), FsError>;
    /// The SHA-256 of the file, streamed, at most `limit` bytes.
    fn hash(&self, path: &Path, limit: u64) -> Result<Digest, FsError>;
    /// At most `max` entry names of the directory that follow `after` (the first ones when `None`)
    /// in the directory's own order, which holds while the directory is unchanged, and whether more
    /// follow the last one. An `after` the directory no longer holds (the name was removed) starts
    /// again from the first name. The read stops at the page's end. A caller that goes on from the
    /// last name it was given reaches every entry that stays, whatever it does with the others.
    fn list(&self, dir: &Path, after: Option<&str>, max: usize) -> Result<Listing, FsError>;
    /// What a completed commit on this filesystem survives.
    fn durability(&self) -> Durability;
}

/// The real disk.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealFs;

impl StoreFs for RealFs {
    type Lock = File;

    fn create_dir(&self, path: &Path) -> Result<(), FsError> {
        std::fs::create_dir_all(path).map_err(|error| FsError::from_io(FsOp::CreateDir, &error))
    }

    fn sync_dir(&self, path: &Path) -> Result<(), FsError> {
        if cfg!(windows) {
            return Ok(());
        }
        File::open(path)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| FsError::from_io(FsOp::SyncDir, &error))
    }

    fn open_lock(&self, path: &Path) -> Result<File, FsError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|error| FsError::from_io(FsOp::OpenLock, &error))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                Err(FsError::new(FsOp::OpenLock, IoKind::WouldBlock))
            }
            Err(std::fs::TryLockError::Error(error)) => {
                Err(FsError::from_io(FsOp::OpenLock, &error))
            }
        }
    }

    fn read(&self, path: &Path, limit: u64) -> Result<Vec<u8>, FsError> {
        let file = File::open(path).map_err(|error| FsError::from_io(FsOp::Read, &error))?;
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| FsError::from_io(FsOp::Read, &error))?;
        if bytes.len() as u64 > limit {
            return Err(FsError::new(FsOp::Read, IoKind::TooLarge));
        }
        Ok(bytes)
    }

    fn write_new(&self, path: &Path, bytes: &[u8]) -> Result<(), FsError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| FsError::from_io(FsOp::WriteNew, &error))?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| FsError::from_io(FsOp::WriteNew, &error))
    }

    fn sync_file(&self, path: &Path) -> Result<(), FsError> {
        OpenOptions::new()
            .write(true)
            .open(path)
            .and_then(|file| file.sync_all())
            .map_err(|error| FsError::from_io(FsOp::SyncFile, &error))
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        std::fs::rename(from, to).map_err(|error| FsError::from_io(FsOp::Rename, &error))
    }

    fn remove(&self, path: &Path) -> Result<(), FsError> {
        std::fs::remove_file(path).map_err(|error| FsError::from_io(FsOp::Remove, &error))
    }

    fn hash(&self, path: &Path, limit: u64) -> Result<Digest, FsError> {
        let mut file = File::open(path).map_err(|error| FsError::from_io(FsOp::Hash, &error))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        let mut total = 0_u64;
        loop {
            let count = file
                .read(&mut buffer)
                .map_err(|error| FsError::from_io(FsOp::Hash, &error))?;
            if count == 0 {
                break;
            }
            total += count as u64;
            if total > limit {
                return Err(FsError::new(FsOp::Hash, IoKind::TooLarge));
            }
            hasher.update(&buffer[..count]);
        }
        Ok(Digest::from_hasher(hasher))
    }

    fn list(&self, dir: &Path, after: Option<&str>, max: usize) -> Result<Listing, FsError> {
        let mut resumed = after.is_none();
        let mut page = Vec::new();
        for _ in 0..2 {
            let entries =
                std::fs::read_dir(dir).map_err(|error| FsError::from_io(FsOp::List, &error))?;
            // The directory is read lazily and the read stops at the page's end, so one page
            // costs the names up to the cursor and the page, never the whole directory.
            for entry in entries {
                let entry = entry.map_err(|error| FsError::from_io(FsOp::List, &error))?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !resumed {
                    resumed = after == Some(name.as_str());
                    continue;
                }
                if page.len() == max {
                    return Ok((page, true));
                }
                page.push(name);
            }
            if resumed {
                break;
            }
            // The cursor is no longer in the directory (the name was removed): start again from
            // the first name.
            resumed = true;
        }
        Ok((page, false))
    }

    fn durability(&self) -> Durability {
        if cfg!(windows) {
            Durability::ProcessCrashOnly
        } else {
            Durability::PowerSafe
        }
    }
}

/// One node of an in-memory tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Node {
    Directory,
    File(Arc<Vec<u8>>),
}

/// A tree of nodes keyed by full path: the state of `MemFs` and of each layer of the simulated
/// filesystem.
#[derive(Debug, Clone, Default)]
pub(super) struct Tree {
    pub(super) nodes: BTreeMap<PathBuf, Node>,
}

impl Tree {
    pub(super) fn create_dir(&mut self, path: &Path) {
        let mut current = PathBuf::new();
        for part in path.components() {
            current.push(part);
            self.nodes.entry(current.clone()).or_insert(Node::Directory);
        }
    }

    fn parent_exists(&self, path: &Path) -> bool {
        match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => {
                self.nodes.get(parent) == Some(&Node::Directory)
            }
            _ => true,
        }
    }

    pub(super) fn read(&self, path: &Path, limit: u64) -> Result<Arc<Vec<u8>>, IoKind> {
        match self.nodes.get(path) {
            Some(Node::File(bytes)) if bytes.len() as u64 <= limit => Ok(Arc::clone(bytes)),
            Some(Node::File(_)) => Err(IoKind::TooLarge),
            Some(Node::Directory) => Err(IoKind::Other),
            None => Err(IoKind::NotFound),
        }
    }

    pub(super) fn write_new(&mut self, path: &Path, bytes: &[u8]) -> Result<(), IoKind> {
        if !self.parent_exists(path) {
            return Err(IoKind::NotFound);
        }
        if self.nodes.contains_key(path) {
            return Err(IoKind::AlreadyExists);
        }
        self.nodes
            .insert(path.to_path_buf(), Node::File(Arc::new(bytes.to_vec())));
        Ok(())
    }

    pub(super) fn rename(&mut self, from: &Path, to: &Path) -> Result<(), IoKind> {
        if from.parent() != to.parent() {
            return Err(IoKind::Other);
        }
        let node = self.nodes.remove(from).ok_or(IoKind::NotFound)?;
        self.nodes.insert(to.to_path_buf(), node);
        Ok(())
    }

    pub(super) fn remove(&mut self, path: &Path) -> Result<(), IoKind> {
        match self.nodes.get(path) {
            Some(Node::File(_)) => {
                self.nodes.remove(path);
                Ok(())
            }
            Some(Node::Directory) => Err(IoKind::Other),
            None => Err(IoKind::NotFound),
        }
    }

    pub(super) fn list(
        &self,
        dir: &Path,
        after: Option<&str>,
        max: usize,
    ) -> Result<Listing, IoKind> {
        if self.nodes.get(dir) != Some(&Node::Directory) {
            return Err(IoKind::NotFound);
        }
        // The tree's own order is the names' order. A cursor the directory no longer holds starts
        // again from the first name, as the real disk's does.
        let names: Vec<String> = self
            .nodes
            .keys()
            .filter(|path| path.parent() == Some(dir))
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        let start = after
            .and_then(|after| names.iter().position(|name| name == after))
            .map_or(0, |position| position + 1);
        let rest = &names[start..];
        Ok((rest.iter().take(max).cloned().collect(), rest.len() > max))
    }

    pub(super) fn digest(&self, path: &Path, limit: u64) -> Result<Digest, IoKind> {
        self.read(path, limit).map(|bytes| Digest::of(&bytes))
    }
}

#[derive(Debug, Default)]
struct MemState {
    tree: Tree,
    locked: bool,
}

/// An in-memory filesystem with no volatile layer: what is written is what is there. It backs
/// `MemoryCommitStore`, so the dev engine runs the same commit algorithm as the file store. A
/// clone shares the same files.
#[derive(Debug, Clone, Default)]
pub struct MemFs {
    state: Arc<Mutex<MemState>>,
}

/// The lock of a `MemFs`: held until dropped.
#[derive(Debug)]
pub struct MemLock {
    state: Arc<Mutex<MemState>>,
}

impl Drop for MemLock {
    fn drop(&mut self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .locked = false;
    }
}

impl MemFs {
    fn with<T>(&self, action: impl FnOnce(&mut MemState) -> T) -> T {
        action(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl StoreFs for MemFs {
    type Lock = MemLock;

    fn create_dir(&self, path: &Path) -> Result<(), FsError> {
        self.with(|state| state.tree.create_dir(path));
        Ok(())
    }

    fn sync_dir(&self, _path: &Path) -> Result<(), FsError> {
        Ok(())
    }

    fn open_lock(&self, path: &Path) -> Result<MemLock, FsError> {
        self.with(|state| {
            if state.locked {
                return Err(FsError::new(FsOp::OpenLock, IoKind::WouldBlock));
            }
            if !state.tree.nodes.contains_key(path) {
                state
                    .tree
                    .write_new(path, &[])
                    .map_err(|kind| FsError::new(FsOp::OpenLock, kind))?;
            }
            state.locked = true;
            Ok(())
        })?;
        Ok(MemLock {
            state: Arc::clone(&self.state),
        })
    }

    fn read(&self, path: &Path, limit: u64) -> Result<Vec<u8>, FsError> {
        self.with(|state| state.tree.read(path, limit))
            .map(|bytes| bytes.as_ref().clone())
            .map_err(|kind| FsError::new(FsOp::Read, kind))
    }

    fn write_new(&self, path: &Path, bytes: &[u8]) -> Result<(), FsError> {
        self.with(|state| state.tree.write_new(path, bytes))
            .map_err(|kind| FsError::new(FsOp::WriteNew, kind))
    }

    fn sync_file(&self, path: &Path) -> Result<(), FsError> {
        self.with(|state| state.tree.read(path, u64::MAX))
            .map(|_| ())
            .map_err(|kind| FsError::new(FsOp::SyncFile, kind))
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        self.with(|state| state.tree.rename(from, to))
            .map_err(|kind| FsError::new(FsOp::Rename, kind))
    }

    fn remove(&self, path: &Path) -> Result<(), FsError> {
        self.with(|state| state.tree.remove(path))
            .map_err(|kind| FsError::new(FsOp::Remove, kind))
    }

    fn hash(&self, path: &Path, limit: u64) -> Result<Digest, FsError> {
        self.with(|state| state.tree.digest(path, limit))
            .map_err(|kind| FsError::new(FsOp::Hash, kind))
    }

    fn list(&self, dir: &Path, after: Option<&str>, max: usize) -> Result<Listing, FsError> {
        self.with(|state| state.tree.list(dir, after, max))
            .map_err(|kind| FsError::new(FsOp::List, kind))
    }

    fn durability(&self) -> Durability {
        Durability::ProcessCrashOnly
    }
}

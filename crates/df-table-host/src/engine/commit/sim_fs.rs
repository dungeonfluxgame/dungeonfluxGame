//! A filesystem that can crash, for the tests of the file store.
//!
//! `SimFs` keeps two views of one tree: the volatile one every operation sees, and the durable one
//! that a power loss leaves. A file's bytes are durable when `write_new` returns (it syncs them);
//! its directory entry is durable only after `sync_dir` of that directory. Between syncs the
//! namespace operations (create, rename, remove, make a directory) wait in a journal, and
//! `power_loss_variants` returns one filesystem for each subset of the journal applied to the
//! durable tree in order, so every combination of "this rename happened or did not" is checked.
//! `crash` is a process crash: the volatile view survives whole. Every operation is numbered from
//! 1; `crash_at(n)` makes operation `n` and every later one fail without effect, and
//! `fail_at(n, kind)` fails just that one, so a test can stop a commit between any two steps.
//! `removed` is the log of every file the store removed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::format::Digest;
use super::fs::{Durability, FsError, FsOp, IoKind, Listing, Node, StoreFs, Tree};

#[derive(Debug, Clone)]
enum Op {
    CreateDir,
    Create(Arc<Vec<u8>>),
    Remove,
    Rename(PathBuf),
}

#[derive(Debug, Clone)]
struct Entry {
    path: PathBuf,
    op: Op,
}

#[derive(Debug, Default)]
struct Sim {
    volatile: Tree,
    durable: Tree,
    journal: Vec<Entry>,
    locked: bool,
    operations: u64,
    crash_at: Option<u64>,
    fail_at: Option<(u64, IoKind)>,
    /// Runs when the numbered operation starts, before it takes effect.
    hook: Option<(u64, Hook)>,
    removed: Vec<PathBuf>,
    /// Files whose removal is refused, as a permission or a busy file would.
    refused: Vec<PathBuf>,
}

#[derive(Clone)]
struct Hook(Arc<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for Hook {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Hook")
    }
}

fn apply(tree: &mut Tree, entry: &Entry) {
    match &entry.op {
        Op::CreateDir => tree.create_dir(&entry.path),
        Op::Create(bytes) => {
            tree.nodes
                .insert(entry.path.clone(), Node::File(Arc::clone(bytes)));
        }
        Op::Remove => {
            tree.nodes.remove(&entry.path);
        }
        Op::Rename(to) => {
            if let Some(node) = tree.nodes.remove(&entry.path) {
                tree.nodes.insert(to.clone(), node);
            }
        }
    }
}

/// The crash-simulating filesystem. A clone shares the same files. A new one holds one durable
/// directory, `var`, for the stores to live under.
#[derive(Debug, Clone)]
pub struct SimFs {
    state: Arc<Mutex<Sim>>,
}

impl Default for SimFs {
    fn default() -> Self {
        let mut tree = Tree::default();
        tree.create_dir(Path::new("var"));
        Self::fresh(tree)
    }
}

impl SimFs {
    /// A filesystem with nothing durable in it, not even a directory to put a root under.
    pub fn empty() -> Self {
        Self::fresh(Tree::default())
    }
}

/// The lock of a `SimFs`, held until dropped.
#[derive(Debug)]
pub struct SimLock {
    state: Arc<Mutex<Sim>>,
}

impl Drop for SimLock {
    fn drop(&mut self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .locked = false;
    }
}

impl SimFs {
    fn with<T>(&self, action: impl FnOnce(&mut Sim) -> T) -> T {
        action(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Counts one operation, failing it when a fault or the crash point says so.
    fn step(&self, op: FsOp) -> Result<(), FsError> {
        let hook = self.with(|sim| {
            sim.operations += 1;
            match &sim.hook {
                Some((at, hook)) if *at == sim.operations => Some(hook.clone()),
                _ => None,
            }
        });
        if let Some(hook) = hook {
            (hook.0)();
        }
        self.with(|sim| {
            if sim.crash_at.is_some_and(|at| sim.operations >= at) {
                return Err(FsError::new(op, IoKind::Other));
            }
            match sim.fail_at {
                Some((at, kind)) if at == sim.operations => {
                    sim.fail_at = None;
                    Err(FsError::new(op, kind))
                }
                _ => Ok(()),
            }
        })
    }

    /// The number of operations performed so far.
    pub fn operations(&self) -> u64 {
        self.with(|sim| sim.operations)
    }

    /// Makes operation `operation` and every one after it fail without effect.
    pub fn crash_at(&self, operation: u64) {
        self.with(|sim| sim.crash_at = Some(operation));
    }

    /// Makes operation `operation`, and only it, fail with `kind` without effect.
    pub fn fail_at(&self, operation: u64, kind: IoKind) {
        self.with(|sim| sim.fail_at = Some((operation, kind)));
    }

    /// Runs `action` when operation `operation` starts, before it takes effect: a test uses it to
    /// poison a write or to change what is on disk at an exact step.
    pub fn on_operation(&self, operation: u64, action: impl Fn() + Send + Sync + 'static) {
        self.with(|sim| sim.hook = Some((operation, Hook(Arc::new(action)))));
    }

    /// Lets every refused removal through again.
    pub fn allow_remove_all(&self) {
        self.with(|sim| sim.refused.clear());
    }

    /// Makes the removal of `path` fail until `allow_remove_all`, with no effect.
    pub fn refuse_remove(&self, path: &Path) {
        self.with(|sim| sim.refused.push(path.to_path_buf()));
    }

    /// The files the store removed, in order.
    pub fn removed(&self) -> Vec<PathBuf> {
        self.with(|sim| sim.removed.clone())
    }

    /// Whether a file exists in the volatile view.
    pub fn exists(&self, path: &Path) -> bool {
        self.with(|sim| sim.volatile.nodes.contains_key(path))
    }

    /// The bytes of a file in the volatile view.
    pub fn bytes(&self, path: &Path) -> Option<Vec<u8>> {
        self.with(|sim| sim.volatile.read(path, u64::MAX).ok())
            .map(|bytes| bytes.as_ref().clone())
    }

    /// Writes a file directly, as a repair or an intruder would, durable at once.
    pub fn plant(&self, path: &Path, bytes: &[u8]) {
        self.with(|sim| {
            let entry = Entry {
                path: path.to_path_buf(),
                op: Op::Create(Arc::new(bytes.to_vec())),
            };
            apply(&mut sim.volatile, &entry);
            apply(&mut sim.durable, &entry);
        });
    }

    /// Names in a directory of the volatile view.
    pub fn names(&self, directory: &Path) -> Vec<String> {
        self.with(|sim| {
            sim.volatile
                .list(directory, None, usize::MAX)
                .map(|(names, _)| names)
                .unwrap_or_default()
        })
    }

    /// The filesystem after the process crashed: everything done is still there, and what was
    /// not yet durable still waits for a power loss to decide.
    pub fn crash(&self) -> Self {
        self.with(|sim| Self {
            state: Arc::new(Mutex::new(Sim {
                volatile: sim.volatile.clone(),
                durable: sim.durable.clone(),
                journal: sim.journal.clone(),
                ..Sim::default()
            })),
        })
    }

    /// The filesystems a power loss can leave: the durable tree with each subset of the
    /// unsynced namespace operations applied in order. At most `limit` subsets are returned,
    /// the smallest first (none, each alone, then more); the full set is always included.
    pub fn power_loss_variants(&self, limit: usize) -> Vec<Self> {
        self.with(|sim| {
            let count = sim.journal.len();
            let masks: Vec<u64> = if count <= 12 {
                (0..1_u64 << count).collect()
            } else {
                let mut masks = vec![0, (1_u64 << count.min(63)) - 1];
                masks.extend((0..count.min(63)).map(|bit| 1_u64 << bit));
                masks
            };
            masks
                .into_iter()
                .take(limit)
                .map(|mask| {
                    let mut tree = sim.durable.clone();
                    for (index, entry) in sim.journal.iter().enumerate() {
                        if mask >> index & 1 == 1 {
                            apply(&mut tree, entry);
                        }
                    }
                    Self::fresh(drop_orphans(tree))
                })
                .collect()
        })
    }

    fn fresh(tree: Tree) -> Self {
        Self {
            state: Arc::new(Mutex::new(Sim {
                volatile: tree.clone(),
                durable: tree,
                ..Sim::default()
            })),
        }
    }
}

/// Removes entries whose directory is gone: what a power loss cannot keep.
fn drop_orphans(mut tree: Tree) -> Tree {
    loop {
        let orphans: Vec<PathBuf> = tree
            .nodes
            .keys()
            .filter(|path| {
                path.parent().is_some_and(|parent| {
                    !parent.as_os_str().is_empty()
                        && tree.nodes.get(parent) != Some(&Node::Directory)
                })
            })
            .cloned()
            .collect();
        if orphans.is_empty() {
            return tree;
        }
        for orphan in orphans {
            tree.nodes.remove(&orphan);
        }
    }
}

impl StoreFs for SimFs {
    type Lock = SimLock;

    fn create_dir(&self, path: &Path) -> Result<(), FsError> {
        self.step(FsOp::CreateDir)?;
        self.with(|sim| {
            let mut current = PathBuf::new();
            for part in path.components() {
                current.push(part);
                if !sim.volatile.nodes.contains_key(&current) {
                    let entry = Entry {
                        path: current.clone(),
                        op: Op::CreateDir,
                    };
                    apply(&mut sim.volatile, &entry);
                    sim.journal.push(entry);
                }
            }
        });
        Ok(())
    }

    fn sync_dir(&self, path: &Path) -> Result<(), FsError> {
        self.step(FsOp::SyncDir)?;
        // The current directory is the parent of a relative root's first level.
        let path = if path == Path::new(".") {
            Path::new("")
        } else {
            path
        };
        self.with(|sim| {
            let (synced, rest): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut sim.journal)
                .into_iter()
                .partition(|entry| {
                    entry.path.parent() == Some(path)
                        || matches!(&entry.op, Op::Rename(to) if to.parent() == Some(path))
                });
            for entry in &synced {
                apply(&mut sim.durable, entry);
            }
            sim.journal = rest;
        });
        Ok(())
    }

    fn open_lock(&self, path: &Path) -> Result<SimLock, FsError> {
        self.step(FsOp::OpenLock)?;
        self.with(|sim| {
            if sim.locked {
                return Err(FsError::new(FsOp::OpenLock, IoKind::WouldBlock));
            }
            if !sim.volatile.nodes.contains_key(path) {
                sim.volatile
                    .write_new(path, &[])
                    .map_err(|kind| FsError::new(FsOp::OpenLock, kind))?;
                sim.journal.push(Entry {
                    path: path.to_path_buf(),
                    op: Op::Create(Arc::new(Vec::new())),
                });
            }
            sim.locked = true;
            Ok(())
        })?;
        Ok(SimLock {
            state: Arc::clone(&self.state),
        })
    }

    fn read(&self, path: &Path, limit: u64) -> Result<Vec<u8>, FsError> {
        self.step(FsOp::Read)?;
        self.with(|sim| sim.volatile.read(path, limit))
            .map(|bytes| bytes.as_ref().clone())
            .map_err(|kind| FsError::new(FsOp::Read, kind))
    }

    fn write_new(&self, path: &Path, bytes: &[u8]) -> Result<(), FsError> {
        self.step(FsOp::WriteNew)?;
        self.with(|sim| {
            sim.volatile
                .write_new(path, bytes)
                .map_err(|kind| FsError::new(FsOp::WriteNew, kind))?;
            sim.journal.push(Entry {
                path: path.to_path_buf(),
                op: Op::Create(Arc::new(bytes.to_vec())),
            });
            Ok(())
        })
    }

    fn sync_file(&self, path: &Path) -> Result<(), FsError> {
        self.step(FsOp::SyncFile)?;
        self.with(|sim| sim.volatile.read(path, u64::MAX))
            .map(|_| ())
            .map_err(|kind| FsError::new(FsOp::SyncFile, kind))
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        self.step(FsOp::Rename)?;
        self.with(|sim| {
            sim.volatile
                .rename(from, to)
                .map_err(|kind| FsError::new(FsOp::Rename, kind))?;
            sim.journal.push(Entry {
                path: from.to_path_buf(),
                op: Op::Rename(to.to_path_buf()),
            });
            Ok(())
        })
    }

    fn remove(&self, path: &Path) -> Result<(), FsError> {
        self.step(FsOp::Remove)?;
        self.with(|sim| {
            if sim.refused.iter().any(|refused| refused == path) {
                return Err(FsError::new(FsOp::Remove, IoKind::PermissionDenied));
            }
            sim.volatile
                .remove(path)
                .map_err(|kind| FsError::new(FsOp::Remove, kind))?;
            sim.journal.push(Entry {
                path: path.to_path_buf(),
                op: Op::Remove,
            });
            sim.removed.push(path.to_path_buf());
            Ok(())
        })
    }

    fn hash(&self, path: &Path, limit: u64) -> Result<Digest, FsError> {
        self.step(FsOp::Hash)?;
        self.with(|sim| sim.volatile.digest(path, limit))
            .map_err(|kind| FsError::new(FsOp::Hash, kind))
    }

    fn list(&self, dir: &Path, after: Option<&str>, max: usize) -> Result<Listing, FsError> {
        self.step(FsOp::List)?;
        self.with(|sim| sim.volatile.list(dir, after, max))
            .map_err(|kind| FsError::new(FsOp::List, kind))
    }

    fn durability(&self) -> Durability {
        Durability::PowerSafe
    }
}

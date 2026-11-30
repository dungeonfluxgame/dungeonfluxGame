//! The store that keeps checkpoints as files: one algorithm over a `StoreFs`.
//!
//! Layout under `<root>/store/`: `head.lock` (empty, created once, never renamed or deleted),
//! `head` (which manifest is current), `pins`, `manifests/<sha256>` and `segments/<sha256>`; every
//! temporary is `.<name>.<pid>.<n>.tmp` in its destination's directory, so a rename never crosses
//! directories. A name under `manifests/` or `segments/` is only ever bound to bytes that hash to
//! it.
//!
//! Crash proof. A crash keeps completed operations; a power loss keeps synced state plus either
//! outcome of each unsynced rename, create or remove. The invariant is that every file a visible
//! or durable head or pin set names exists and is valid.
//! (a) Commit removes nothing and syncs every new name before it renames the head, so a crash
//! leaves the old head or, from the rename, the new one, both complete; after `Committed`, the new
//! one. (b) Open removes nothing before it has synced the recovered head, pins and every file they
//! name; after that the visible state is durable, so no other can reappear, and its sweep removes
//! only what neither names. (c) The compound case (rename, crash, open, sweep, power loss) is (b).
//! (d) Pins write likewise. (e) In-process sweeps run only after `open`, between jobs. Ancestors
//! are never needed to load the head: they are history, kept up to `MAXIMUM_RETAINED_HEADS`.
//!
//! One writer: the lock is held from `open` to drop, and every write of the head or the pins is a
//! compare-and-set against the bytes this store last made durable (a mismatch is `AuthorityLost`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::engine::limits::{
    MAXIMUM_CHECKPOINT_BYTES, MAXIMUM_HEAD_BYTES, MAXIMUM_LISTED_ENTRIES, MAXIMUM_MANIFEST_BYTES,
    MAXIMUM_PIN_AGE_GENERATIONS, MAXIMUM_PINS, MAXIMUM_RETAINED_HEADS,
};

use super::format::{
    self, FORMAT, HeadFile, ManifestFile, ParentRef, PinEntry, PinsFile, decode_head,
    decode_manifest, decode_pins, encode,
};
use super::{
    Checkpoint, CheckpointError, CommitId, CommitOutcome, CommitStep, CommitStore, CorruptCause,
    Digest, FsError, Head, IoKind, OpenOutcome, Opened, Parent, PinCause, PinOutcome, RestoreError,
    Segments, StoreCause, StoreFs, SweepOutcome, SweepReport,
};

/// What the store knows about the durable head.
#[derive(Debug, Clone, Copy)]
struct Linked {
    generation: u64,
    commit: u64,
    manifest: Digest,
}

impl Linked {
    fn parent(self) -> Parent {
        Parent::At {
            generation: self.generation,
            manifest: self.manifest,
        }
    }
}

/// What the store made durable and the live cache of verified objects.
struct Stable {
    head: Option<Linked>,
    /// The hash of the `head` file this store made durable.
    head_file: Option<Digest>,
    pins: PinsFile,
    /// The hash of the `pins` file, `None` when there is none.
    pins_file: Option<Digest>,
    /// Digests known to exist and to hash right, kept apart per directory: the same bytes may
    /// be a manifest and a segment, and a hit in one directory says nothing of the other.
    verified: Verified,
}

/// The verified digests of each directory.
#[derive(Debug, Default)]
struct Verified {
    segments: HashSet<Digest>,
    manifests: HashSet<Digest>,
}

enum State {
    Closed,
    Stable(Box<Stable>),
    /// The committer ended after a terminal outcome; nothing more is written.
    Ended,
}

/// The file store over a filesystem port.
pub struct FileCommitStore<F: StoreFs> {
    fs: F,
    store: PathBuf,
    root: PathBuf,
    listed_entries: usize,
    pin_age: u64,
    /// Where the next sweep goes on in each directory: the last name the previous page held. A
    /// name that cannot be removed is passed by the cursor and met again when it wraps.
    cursors: HashMap<PathBuf, String>,
    temporaries: u64,
    process: u32,
    /// Held from `open` until the store is dropped, whatever ends the store before that: a
    /// store that has ended still owns the table.
    lock: Option<F::Lock>,
    state: State,
}

fn unavailable(error: FsError) -> RestoreError {
    RestoreError::Unavailable {
        cause: error.into(),
    }
}

fn corrupt(cause: CorruptCause) -> RestoreError {
    RestoreError::Corrupt { cause }
}

/// A manifest read and decoded, with the digest it was found under.
struct Link {
    digest: Digest,
    manifest: ManifestFile,
}

/// The head and its retained ancestors, newest first, and why the walk stopped.
struct Chain {
    links: Vec<Link>,
    cut: Option<CorruptCause>,
}

impl<F: StoreFs> FileCommitStore<F> {
    /// A store whose directory `root` lives on `fs`. Nothing is read or created until `open`.
    pub fn new(fs: F, root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            fs,
            store: root.join("store"),
            root,
            listed_entries: MAXIMUM_LISTED_ENTRIES,
            pin_age: MAXIMUM_PIN_AGE_GENERATIONS,
            cursors: HashMap::new(),
            temporaries: 0,
            process: std::process::id(),
            lock: None,
            state: State::Closed,
        }
    }

    /// The same store with a smaller sweep pass, so a test can fill it.
    #[cfg(test)]
    pub(super) fn with_listed_entries(mut self, listed_entries: usize) -> Self {
        self.listed_entries = listed_entries;
        self
    }

    /// The same store with pins that age out after `generations`, so a test need not make
    /// thousands of commits.
    #[cfg(test)]
    pub(super) fn with_pin_age(mut self, generations: u64) -> Self {
        self.pin_age = generations;
        self
    }

    fn head_path(&self) -> PathBuf {
        self.store.join("head")
    }

    fn pins_path(&self) -> PathBuf {
        self.store.join("pins")
    }

    fn manifests(&self) -> PathBuf {
        self.store.join("manifests")
    }

    fn segments(&self) -> PathBuf {
        self.store.join("segments")
    }

    fn manifest_path(&self, digest: Digest) -> PathBuf {
        self.manifests().join(digest.to_string())
    }

    fn segment_path(&self, digest: Digest) -> PathBuf {
        self.segments().join(digest.to_string())
    }

    fn temporary(&mut self, directory: &Path, name: &str) -> PathBuf {
        self.temporaries += 1;
        directory.join(format!(".{name}.{}.{}.tmp", self.process, self.temporaries))
    }

    /// Writes `bytes` under `directory/<digest>` unless a valid file is there already.
    fn put(
        &mut self,
        directory: &Path,
        digest: Digest,
        bytes: &[u8],
        verified: &mut HashSet<Digest>,
    ) -> Result<(), FsError> {
        if verified.contains(&digest) {
            return Ok(());
        }
        let target = directory.join(digest.to_string());
        if self
            .fs
            .hash(&target, MAXIMUM_CHECKPOINT_BYTES)
            .is_ok_and(|found| found == digest)
        {
            verified.insert(digest);
            return Ok(());
        }
        let temporary = self.temporary(directory, &digest.to_string());
        self.fs.write_new(&temporary, bytes)?;
        self.fs.rename(&temporary, &target)?;
        verified.insert(digest);
        Ok(())
    }

    // ---- open ----

    /// O1: makes the root (every missing level of it), `store/`, `manifests/` and `segments/`,
    /// syncing the parent of each directory made, the current directory included for a relative
    /// root, so the path to an acknowledged head is durable level by level.
    fn create_directories(&self) -> Result<(), RestoreError> {
        let mut directories = Vec::new();
        let mut level = PathBuf::new();
        for part in self.root.components() {
            level.push(part);
            if matches!(part, Component::Normal(_)) {
                directories.push(level.clone());
            }
        }
        directories.extend([self.store.clone(), self.manifests(), self.segments()]);
        for directory in directories {
            self.fs.create_dir(&directory).map_err(unavailable)?;
            let parent = match directory.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            };
            self.fs.sync_dir(parent).map_err(unavailable)?;
        }
        Ok(())
    }

    /// `read_manifest`, reading each manifest digest from the disk once across the lookups that
    /// share `cache`.
    fn read_manifest_cached(
        &self,
        cache: &mut HashMap<Digest, ManifestFile>,
        digest: Digest,
    ) -> Result<ManifestFile, RestoreError> {
        if let Some(manifest) = cache.get(&digest) {
            return Ok(manifest.clone());
        }
        let manifest = self.read_manifest(digest)?;
        cache.insert(digest, manifest.clone());
        Ok(manifest)
    }

    fn read_manifest(&self, digest: Digest) -> Result<ManifestFile, RestoreError> {
        let bytes = match self
            .fs
            .read(&self.manifest_path(digest), MAXIMUM_MANIFEST_BYTES)
        {
            Ok(bytes) => bytes,
            Err(error) if error.kind == IoKind::NotFound => {
                return Err(corrupt(CorruptCause::ManifestMissing));
            }
            Err(error) if error.kind == IoKind::TooLarge => {
                return Err(corrupt(CorruptCause::ManifestMalformed));
            }
            Err(error) => return Err(unavailable(error)),
        };
        if Digest::of(&bytes) != digest {
            return Err(corrupt(CorruptCause::DigestMismatch));
        }
        decode_manifest(&bytes)
    }

    /// The segments of a verified manifest, read into memory (at most 256 MiB together).
    fn read_segments(&self, manifest: &ManifestFile) -> Result<Segments, RestoreError> {
        self.read_segments_cached(manifest, &mut HashMap::new())
    }

    /// `read_segments`, reading each segment digest from the disk once across the manifests that
    /// share `cache`; the aggregate cap still holds for each manifest.
    fn read_segments_cached(
        &self,
        manifest: &ManifestFile,
        cache: &mut HashMap<Digest, Vec<u8>>,
    ) -> Result<Segments, RestoreError> {
        let mut files = BTreeMap::new();
        let mut remaining = MAXIMUM_CHECKPOINT_BYTES;
        for (name, digest) in &manifest.segments {
            if let Some(bytes) = cache.get(digest) {
                if bytes.len() as u64 > remaining {
                    return Err(corrupt(CorruptCause::DigestMismatch));
                }
                remaining = remaining.saturating_sub(bytes.len() as u64);
                files.insert(name.clone(), bytes.clone());
                continue;
            }
            let bytes = match self.fs.read(&self.segment_path(*digest), remaining) {
                Ok(bytes) => bytes,
                Err(error) if error.kind == IoKind::NotFound => {
                    return Err(corrupt(CorruptCause::SegmentMissing));
                }
                Err(error) if error.kind == IoKind::TooLarge => {
                    return Err(corrupt(CorruptCause::DigestMismatch));
                }
                Err(error) => return Err(unavailable(error)),
            };
            if Digest::of(&bytes) != *digest {
                return Err(corrupt(CorruptCause::DigestMismatch));
            }
            remaining = remaining.saturating_sub(bytes.len() as u64);
            cache.insert(*digest, bytes.clone());
            files.insert(name.clone(), bytes);
        }
        Ok(format::segments_from(files))
    }

    fn read_head_file(&self) -> Result<Option<(HeadFile, Digest)>, RestoreError> {
        match self.fs.read(&self.head_path(), MAXIMUM_HEAD_BYTES) {
            Ok(bytes) => decode_head(&bytes).map(|head| Some((head, Digest::of(&bytes)))),
            Err(error) if error.kind == IoKind::NotFound => Ok(None),
            Err(error) if error.kind == IoKind::TooLarge => {
                Err(corrupt(CorruptCause::HeadMalformed))
            }
            Err(error) => Err(unavailable(error)),
        }
    }

    fn read_pins_file(&self) -> Result<Option<(PinsFile, Digest)>, RestoreError> {
        match self.fs.read(&self.pins_path(), MAXIMUM_HEAD_BYTES) {
            Ok(bytes) => decode_pins(&bytes).map(|pins| Some((pins, Digest::of(&bytes)))),
            Err(error) if error.kind == IoKind::NotFound => Ok(None),
            Err(error) if error.kind == IoKind::TooLarge => {
                Err(corrupt(CorruptCause::PinsMalformed))
            }
            Err(error) => Err(unavailable(error)),
        }
    }

    /// O3: reads and verifies the visible head and pins.
    fn recover(&self) -> Result<Recovered, RestoreError> {
        let mut verified = Verified::default();
        // Each manifest is read from the disk once, however many lookups reach it.
        let mut manifests: HashMap<Digest, ManifestFile> = HashMap::new();
        let head = match self.read_head_file()? {
            None => None,
            Some((file, file_digest)) => {
                let manifest = self.read_manifest_cached(&mut manifests, file.manifest)?;
                if manifest.generation != file.generation {
                    return Err(corrupt(CorruptCause::GenerationMismatch));
                }
                if manifest.commit != file.commit {
                    return Err(corrupt(CorruptCause::CommitMismatch));
                }
                let segments = self.read_segments(&manifest)?;
                Checkpoint::new(CommitId::new(file.commit), 0, segments.clone())
                    .validate()
                    .map_err(|cause| corrupt(CorruptCause::Checkpoint(cause)))?;
                verified.manifests.insert(file.manifest);
                verified
                    .segments
                    .extend(manifest.segments.iter().map(|(_, digest)| *digest));
                Some(RecoveredHead {
                    file,
                    file_digest,
                    segments,
                })
            }
        };
        let pins = match self.read_pins_file()? {
            None => None,
            Some((pins, digest)) => {
                let Some(head) = &head else {
                    return Err(corrupt(CorruptCause::PinsWithoutHead));
                };
                // Each distinct manifest is read and validated once, and each segment read once,
                // however many pins name it.
                let mut generations: HashMap<Digest, u64> = HashMap::new();
                let mut cache: HashMap<Digest, Vec<u8>> = HashMap::new();
                let head_link = Linked {
                    generation: head.file.generation,
                    commit: head.file.commit,
                    manifest: head.file.manifest,
                };
                generations.insert(head.file.manifest, head.file.generation);
                for pin in &pins.pins {
                    // A pin is made at a generation no earlier than the one it pins.
                    if pin.generation > head.file.generation
                        || pin.made_at > head.file.generation
                        || pin.made_at < pin.generation
                    {
                        return Err(corrupt(CorruptCause::PinsMalformed));
                    }
                    let (generation, fresh) = match generations.get(&pin.manifest) {
                        Some(generation) => (*generation, None),
                        None => {
                            let manifest = self
                                .read_manifest_cached(&mut manifests, pin.manifest)
                                .map_err(|error| match error {
                                    RestoreError::Corrupt {
                                        cause: CorruptCause::ManifestMissing,
                                    } => corrupt(CorruptCause::PinTargetMissing),
                                    other => other,
                                })?;
                            (manifest.generation, Some(manifest))
                        }
                    };
                    if generation != pin.generation {
                        return Err(corrupt(CorruptCause::GenerationMismatch));
                    }
                    // A pin names the checkpoint the chain has for its generation: another valid
                    // checkpoint of the same generation (an orphan of an attempt that never
                    // committed) is not it. Only a generation outside the retention has no chain
                    // to ask; a chain that cannot be read or is broken fails the recovery.
                    match self.locate(head_link, pin.generation, &mut manifests) {
                        Ok((digest, _)) if digest != pin.manifest => {
                            return Err(corrupt(CorruptCause::GenerationMismatch));
                        }
                        Ok(_) | Err(RestoreError::NotRetained { .. }) => {}
                        Err(error) => return Err(error),
                    }
                    if let Some(manifest) = fresh {
                        // One bounded read: the aggregate cap applies as the segments are read,
                        // so a malformed pin cannot cost more than it.
                        let segments = self.read_segments_cached(&manifest, &mut cache)?;
                        Checkpoint::new(CommitId::new(manifest.commit), 0, segments)
                            .validate()
                            .map_err(|cause| corrupt(CorruptCause::Checkpoint(cause)))?;
                        verified.manifests.insert(pin.manifest);
                        verified
                            .segments
                            .extend(manifest.segments.iter().map(|(_, digest)| *digest));
                        generations.insert(pin.manifest, manifest.generation);
                    }
                    // What is buffered for the next pin is bounded by one checkpoint's worth.
                    let buffered: usize = cache.values().map(Vec::len).sum();
                    if buffered as u64 > MAXIMUM_CHECKPOINT_BYTES {
                        cache.clear();
                    }
                }
                Some((pins, digest))
            }
        };
        Ok(Recovered {
            head,
            pins,
            verified,
        })
    }

    /// O4: makes the visible head, pins and every file they name durable.
    fn stabilize(&self, recovered: &Recovered) -> Result<(), RestoreError> {
        if recovered.head.is_some() {
            self.fs.sync_file(&self.head_path()).map_err(unavailable)?;
        }
        if recovered.pins.is_some() {
            self.fs.sync_file(&self.pins_path()).map_err(unavailable)?;
        }
        let head_manifest = recovered.head.as_ref().map(|head| head.file.manifest);
        let pinned = recovered
            .pins
            .iter()
            .flat_map(|(pins, _)| pins.pins.iter().map(|pin| pin.manifest));
        let named_manifests: Vec<Digest> = head_manifest.into_iter().chain(pinned).collect();
        for digest in &named_manifests {
            self.fs
                .sync_file(&self.manifest_path(*digest))
                .map_err(unavailable)?;
        }
        for digest in &recovered.verified.segments {
            self.fs
                .sync_file(&self.segment_path(*digest))
                .map_err(unavailable)?;
        }
        for directory in [self.segments(), self.manifests(), self.store.clone()] {
            self.fs.sync_dir(&directory).map_err(unavailable)?;
        }
        Ok(())
    }

    // ---- reading the chain ----

    /// The manifest of `generation`, which must be the head or one of its `MAXIMUM_RETAINED_HEADS`
    /// ancestors, found by walking down from the head and reading only what the walk needs. A
    /// generation outside the retention is `NotRetained`; a file the walk needs that is missing
    /// or wrong is `Corrupt` with its own cause, an unreadable one `Unavailable`.
    fn locate(
        &self,
        head: Linked,
        generation: u64,
        cache: &mut HashMap<Digest, ManifestFile>,
    ) -> Result<(Digest, ManifestFile), RestoreError> {
        let not_retained = RestoreError::NotRetained { generation };
        if generation == 0 || generation > head.generation {
            return Err(not_retained);
        }
        // Outside the retention, and not the head: no file need be read to say so.
        if generation != head.generation
            && head.generation - generation >= MAXIMUM_RETAINED_HEADS as u64
        {
            return Err(not_retained);
        }
        let mut digest = head.manifest;
        let mut manifest = self.read_manifest_cached(cache, digest)?;
        if manifest.generation == generation {
            return Ok((digest, manifest));
        }
        loop {
            let Some(parent) = manifest.parent else {
                return Err(not_retained);
            };
            let next = self.read_manifest_cached(cache, parent.manifest)?;
            if manifest.generation.checked_sub(1) != Some(next.generation)
                || next.commit >= manifest.commit
            {
                return Err(corrupt(CorruptCause::GenerationMismatch));
            }
            digest = parent.manifest;
            manifest = next;
            if manifest.generation == generation {
                return Ok((digest, manifest));
            }
        }
    }

    /// The head's manifest and its ancestors by `parent`, newest first, at most
    /// `MAXIMUM_RETAINED_HEADS`. The walk stops at the first ancestor that is missing or invalid
    /// (each must be one generation below its child, with a smaller commit); only an unreadable
    /// file is an error.
    fn walk(&self, head: Linked) -> Result<Chain, FsError> {
        let first = match self.read_manifest(head.manifest) {
            Ok(manifest) => manifest,
            Err(RestoreError::Unavailable { cause }) => return Err(store_cause_error(cause)),
            Err(_) => {
                return Err(FsError::new(super::FsOp::Read, IoKind::NotFound));
            }
        };
        let mut links = vec![Link {
            digest: head.manifest,
            manifest: first,
        }];
        let mut cut = None;
        while links.len() < MAXIMUM_RETAINED_HEADS {
            let Some(child) = links.last() else {
                break;
            };
            let Some(parent) = child.manifest.parent else {
                break;
            };
            match self.read_manifest(parent.manifest) {
                Ok(manifest)
                    if manifest.generation.checked_add(1) == Some(child.manifest.generation)
                        && manifest.commit < child.manifest.commit =>
                {
                    links.push(Link {
                        digest: parent.manifest,
                        manifest,
                    });
                }
                Ok(_) => {
                    cut = Some(CorruptCause::GenerationMismatch);
                    break;
                }
                Err(RestoreError::Corrupt { cause }) => {
                    cut = Some(cause);
                    break;
                }
                Err(RestoreError::Unavailable { cause }) => return Err(store_cause_error(cause)),
                Err(_) => {
                    cut = Some(CorruptCause::ManifestMalformed);
                    break;
                }
            }
        }
        Ok(Chain { links, cut })
    }

    /// Whether the files on disk are still the head and pins this store made durable.
    fn holds_authority(&self, stable: &Stable) -> Result<bool, FsError> {
        let head = match self.fs.read(&self.head_path(), MAXIMUM_HEAD_BYTES) {
            Ok(bytes) => Some(Digest::of(&bytes)),
            Err(error) if error.kind == IoKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let pins = match self.fs.read(&self.pins_path(), MAXIMUM_HEAD_BYTES) {
            Ok(bytes) => Some(Digest::of(&bytes)),
            Err(error) if error.kind == IoKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(head == stable.head_file && pins == stable.pins_file)
    }

    // ---- commit ----

    fn commit_stable(
        &mut self,
        stable: &mut Stable,
        checkpoint: &Checkpoint,
        expected: Parent,
        poison: &AtomicBool,
    ) -> CommitOutcome {
        let current = stable.head.map_or(Parent::Empty, Linked::parent);
        if expected != current {
            return CommitOutcome::AuthorityLost {
                found: Some(current),
            };
        }
        if poison.load(Ordering::Acquire) {
            return not_committed(StoreCause::Poisoned);
        }
        if let Err(cause) = checkpoint.validate() {
            return CommitOutcome::Rejected { cause };
        }
        let commit = checkpoint.commit().get();
        if stable.head.is_some_and(|head| commit <= head.commit) {
            return CommitOutcome::Rejected {
                cause: CheckpointError::CommitNotAfterParent,
            };
        }
        let Some(generation) = expected.generation().checked_add(1) else {
            return CommitOutcome::Rejected {
                cause: CheckpointError::CounterExhausted,
            };
        };
        // S2: the segments, then their directory.
        let mut names = Vec::with_capacity(checkpoint.segments().len());
        for (name, bytes) in checkpoint.segments().iter() {
            let digest = Digest::of(bytes);
            let segments = self.segments();
            if let Err(error) = self.put(&segments, digest, bytes, &mut stable.verified.segments) {
                return not_committed(error.into());
            }
            names.push((name.to_owned(), digest));
        }
        if let Err(error) = self.fs.sync_dir(&self.segments()) {
            return not_committed(error.into());
        }
        // S3: the manifest, its directory and the head's temporary.
        let manifest = ManifestFile {
            format: FORMAT,
            generation,
            commit,
            parent: match expected {
                Parent::Empty => None,
                Parent::At {
                    generation,
                    manifest,
                } => Some(ParentRef {
                    generation,
                    manifest,
                }),
            },
            segments: names,
        };
        let manifest_bytes = encode(&manifest);
        let manifest_digest = Digest::of(&manifest_bytes);
        let manifests = self.manifests();
        if let Err(error) = self.put(
            &manifests,
            manifest_digest,
            &manifest_bytes,
            &mut stable.verified.manifests,
        ) {
            return not_committed(error.into());
        }
        if let Err(error) = self.fs.sync_dir(&self.manifests()) {
            return not_committed(error.into());
        }
        let head_bytes = encode(&HeadFile {
            format: FORMAT,
            generation,
            commit,
            manifest: manifest_digest,
        });
        let store = self.store.clone();
        let temporary = self.temporary(&store, "head");
        if let Err(error) = self.fs.write_new(&temporary, &head_bytes) {
            return not_committed(error.into());
        }
        // S4: the commit-point check.
        if poison.load(Ordering::Acquire) {
            return not_committed(StoreCause::Poisoned);
        }
        match self.read_head_file() {
            Ok(Some((found, _))) => {
                let named = Parent::At {
                    generation: found.generation,
                    manifest: found.manifest,
                };
                if named != expected {
                    return CommitOutcome::AuthorityLost { found: Some(named) };
                }
                // The same generation and manifest with another commit is a head that reopening
                // would refuse: not ours to overwrite.
                if stable.head.is_some_and(|head| head.commit != found.commit) {
                    return CommitOutcome::Corrupt {
                        cause: CorruptCause::CommitMismatch,
                    };
                }
            }
            Ok(None) if expected == Parent::Empty => {}
            Ok(None) => {
                return CommitOutcome::Corrupt {
                    cause: CorruptCause::HeadMissing,
                };
            }
            Err(RestoreError::Corrupt { cause }) => return CommitOutcome::Corrupt { cause },
            Err(RestoreError::Unsupported { .. }) => {
                return CommitOutcome::Corrupt {
                    cause: CorruptCause::HeadMalformed,
                };
            }
            Err(RestoreError::Unavailable { cause }) => {
                return CommitOutcome::Indeterminate {
                    step: CommitStep::CheckHead,
                    cause,
                };
            }
            Err(_) => {
                return CommitOutcome::Indeterminate {
                    step: CommitStep::CheckHead,
                    cause: StoreCause::Io {
                        kind: IoKind::Other,
                        op: super::FsOp::Read,
                    },
                };
            }
        }
        // The read may have been slow: the owner may have given up on it meanwhile.
        if poison.load(Ordering::Acquire) {
            return not_committed(StoreCause::Poisoned);
        }
        // S5: nothing cancels from here.
        if let Err(error) = self.fs.rename(&temporary, &self.head_path()) {
            return CommitOutcome::Indeterminate {
                step: CommitStep::Rename,
                cause: error.into(),
            };
        }
        // S6.
        if let Err(error) = self.fs.sync_dir(&self.store) {
            return CommitOutcome::Indeterminate {
                step: CommitStep::SyncHead,
                cause: error.into(),
            };
        }
        stable.head = Some(Linked {
            generation,
            commit,
            manifest: manifest_digest,
        });
        stable.head_file = Some(Digest::of(&head_bytes));
        CommitOutcome::Committed {
            generation,
            manifest: manifest_digest,
        }
    }

    // ---- pins ----

    /// Writes the pins file for `pins` as the successor of the current one.
    fn write_pins(&mut self, stable: &mut Stable, pins: Vec<PinEntry>) -> PinOutcome {
        let Some(version) = stable.pins.version.checked_add(1) else {
            return PinOutcome::Refused {
                cause: PinCause::Capacity,
            };
        };
        let file = PinsFile {
            format: FORMAT,
            version,
            pins,
        };
        let bytes = encode(&file);
        let store = self.store.clone();
        let temporary = self.temporary(&store, "pins");
        if let Err(error) = self.fs.write_new(&temporary, &bytes) {
            return PinOutcome::NotDone {
                cause: error.into(),
            };
        }
        // The compare-and-set is at the rename: whatever arrived while the file was staged is
        // seen here.
        match self.holds_authority(stable) {
            Ok(true) => {}
            Ok(false) => return PinOutcome::AuthorityLost,
            Err(error) => {
                return PinOutcome::NotDone {
                    cause: error.into(),
                };
            }
        }
        if let Err(error) = self.fs.rename(&temporary, &self.pins_path()) {
            return PinOutcome::Indeterminate {
                cause: error.into(),
            };
        }
        if let Err(error) = self.fs.sync_dir(&self.store) {
            return PinOutcome::Indeterminate {
                cause: error.into(),
            };
        }
        stable.pins = file;
        stable.pins_file = Some(Digest::of(&bytes));
        PinOutcome::Done { version }
    }

    fn pin_stable(&mut self, stable: &mut Stable, generation: u64, pinned: bool) -> PinOutcome {
        let already = stable
            .pins
            .pins
            .iter()
            .any(|pin| pin.generation == generation);
        if already == pinned {
            return PinOutcome::Unchanged;
        }
        let mut pins = stable.pins.pins.clone();
        if !pinned {
            pins.retain(|pin| pin.generation != generation);
            return self.write_pins(stable, pins);
        }
        let Some(head) = stable.head else {
            return PinOutcome::Refused {
                cause: PinCause::NotRetained,
            };
        };
        let refuse = |error: RestoreError| match error {
            RestoreError::Unavailable { cause } => PinOutcome::NotDone { cause },
            RestoreError::Corrupt { .. } => PinOutcome::Refused {
                cause: PinCause::Corrupt,
            },
            _ => PinOutcome::Refused {
                cause: PinCause::NotRetained,
            },
        };
        let (digest, manifest) = match self.locate(head, generation, &mut HashMap::new()) {
            Ok(found) => found,
            Err(error) => return refuse(error),
        };
        match self
            .read_segments(&manifest)
            .map(|segments| Checkpoint::new(CommitId::new(manifest.commit), 0, segments).validate())
        {
            Ok(Ok(())) => {
                stable
                    .verified
                    .segments
                    .extend(manifest.segments.iter().map(|(_, digest)| *digest));
            }
            Ok(Err(_)) => {
                return PinOutcome::Refused {
                    cause: PinCause::Corrupt,
                };
            }
            Err(error) => return refuse(error),
        }
        if pins.len() >= MAXIMUM_PINS {
            return PinOutcome::Refused {
                cause: PinCause::Capacity,
            };
        }
        pins.push(PinEntry {
            generation,
            manifest: digest,
            made_at: head.generation,
        });
        pins.sort_by_key(|pin| pin.generation);
        self.write_pins(stable, pins)
    }

    // ---- sweep ----

    fn sweep_stable(&mut self, stable: &mut Stable) -> SweepOutcome {
        let mut report = SweepReport::default();
        if let Some(head) = stable.head {
            let aged: Vec<u64> = stable
                .pins
                .pins
                .iter()
                .filter(|pin| head.generation.saturating_sub(pin.made_at) > self.pin_age)
                .map(|pin| pin.generation)
                .collect();
            if !aged.is_empty() {
                let kept: Vec<PinEntry> = stable
                    .pins
                    .pins
                    .iter()
                    .filter(|pin| !aged.contains(&pin.generation))
                    .copied()
                    .collect();
                match self.write_pins(stable, kept) {
                    PinOutcome::Done { version } => {
                        report.expired_pins = aged;
                        report.pins_version = Some(version);
                    }
                    PinOutcome::AuthorityLost => {
                        return SweepOutcome::AuthorityLost(report);
                    }
                    PinOutcome::NotDone { cause } => return SweepOutcome::Failed { cause },
                    PinOutcome::Indeterminate { cause } => {
                        return SweepOutcome::Indeterminate { cause };
                    }
                    PinOutcome::Unchanged => {}
                    // The pins file cannot take another version: the aged pins stay and the pass
                    // says so, so it is never a silent no-progress.
                    PinOutcome::Refused { .. } => {
                        report.failure.get_or_insert(StoreCause::Io {
                            kind: IoKind::StorageFull,
                            op: super::FsOp::WriteNew,
                        });
                    }
                }
            }
        }
        match self.holds_authority(stable) {
            Ok(true) => {}
            Ok(false) => return SweepOutcome::AuthorityLost(report),
            Err(error) => {
                report.failure.get_or_insert(error.into());
                return SweepOutcome::Swept(report);
            }
        }
        let mut live_manifests: HashSet<Digest> = HashSet::new();
        let mut live_segments: HashSet<Digest> = HashSet::new();
        if let Some(head) = stable.head {
            match self.walk(head) {
                Ok(chain) => {
                    report.chain_cut = chain.cut;
                    for link in &chain.links {
                        live_manifests.insert(link.digest);
                        live_segments.extend(link.manifest.segments.iter().map(|(_, d)| *d));
                    }
                }
                Err(error) => {
                    report.failure.get_or_insert(error.into());
                    return SweepOutcome::Swept(report);
                }
            }
        }
        for pin in &stable.pins.pins {
            match self.read_manifest(pin.manifest) {
                Ok(manifest) => {
                    live_manifests.insert(pin.manifest);
                    live_segments.extend(manifest.segments.iter().map(|(_, d)| *d));
                }
                Err(RestoreError::Unavailable { cause }) => {
                    report.failure.get_or_insert(cause);
                    return SweepOutcome::Swept(report);
                }
                Err(_) => {
                    report.failure.get_or_insert(StoreCause::Io {
                        kind: IoKind::NotFound,
                        op: super::FsOp::Read,
                    });
                    return SweepOutcome::Swept(report);
                }
            }
        }
        let passes = [
            (self.segments(), Some(live_segments)),
            (self.manifests(), Some(live_manifests)),
            (self.store.clone(), None),
        ];
        for (directory, live) in passes {
            // The page goes on after the last name of the previous one, so what could not be
            // removed before is passed, not met again at the front, and a name behind a page of
            // them is reached.
            let after = self.cursors.get(&directory).cloned();
            let (names, more) =
                match self
                    .fs
                    .list(&directory, after.as_deref(), self.listed_entries)
                {
                    Ok(listing) => listing,
                    Err(error) => {
                        report.failure.get_or_insert(error.into());
                        continue;
                    }
                };
            report.more |= more;
            match names.last() {
                Some(last) if more => {
                    self.cursors.insert(directory.clone(), last.clone());
                }
                // The end of the directory: the next pass starts again at the front.
                _ => {
                    self.cursors.remove(&directory);
                }
            }
            let mut changed = false;
            for name in names {
                let digest = Digest::parse(&name);
                let keep = match (&live, digest) {
                    (Some(live), Some(digest)) => live.contains(&digest),
                    (Some(_), None) => false,
                    (None, _) => !is_temporary(&name),
                };
                if keep {
                    report.kept += 1;
                    continue;
                }
                if let Err(error) = self.fs.remove(&directory.join(&name)) {
                    // The first failure is the one reported; the rest of the page still runs.
                    report.failure.get_or_insert(StoreCause::from(error));
                    continue;
                }
                changed = true;
                report.deleted += 1;
                if let Some(digest) = digest {
                    if directory == self.segments() {
                        stable.verified.segments.remove(&digest);
                    } else if directory == self.manifests() {
                        stable.verified.manifests.remove(&digest);
                    }
                }
            }
            if changed && let Err(error) = self.fs.sync_dir(&directory) {
                report.failure.get_or_insert(StoreCause::from(error));
            }
        }
        SweepOutcome::Swept(report)
    }

    /// Runs `action` over the stable state, which is taken out of the store for its duration.
    fn with_stable<T>(
        &mut self,
        not_open: T,
        action: impl FnOnce(&mut Self, &mut Stable) -> T,
    ) -> T {
        let State::Stable(mut stable) = std::mem::replace(&mut self.state, State::Closed) else {
            return not_open;
        };
        let answer = action(self, &mut stable);
        self.state = State::Stable(stable);
        answer
    }
}

/// What `recover` verified.
struct Recovered {
    head: Option<RecoveredHead>,
    pins: Option<(PinsFile, Digest)>,
    verified: Verified,
}

struct RecoveredHead {
    file: HeadFile,
    file_digest: Digest,
    segments: Segments,
}

/// The `FsError` a store cause stands for.
fn store_cause_error(cause: StoreCause) -> FsError {
    match cause {
        StoreCause::Io { kind, op } => FsError::new(op, kind),
        StoreCause::Poisoned => FsError::new(super::FsOp::Read, IoKind::Other),
    }
}

fn not_committed(cause: StoreCause) -> CommitOutcome {
    CommitOutcome::NotCommitted { cause }
}

/// A temporary this store made: `.<name>.<pid>.<n>.tmp`.
fn is_temporary(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".tmp")
}

impl<F: StoreFs> CommitStore for FileCommitStore<F> {
    fn open(&mut self) -> Result<Opened, RestoreError> {
        if !matches!(self.state, State::Closed) {
            return Err(RestoreError::Locked);
        }
        self.create_directories()?;
        let lock = self
            .fs
            .open_lock(&self.store.join("head.lock"))
            .map_err(|error| {
                if error.kind == IoKind::WouldBlock {
                    RestoreError::Locked
                } else {
                    unavailable(error)
                }
            })?;
        self.fs.sync_dir(&self.store).map_err(unavailable)?;
        let recovered = self.recover()?;
        self.stabilize(&recovered)?;
        let Recovered {
            head,
            pins,
            verified,
        } = recovered;
        let (pins, pins_file) = match pins {
            Some((pins, digest)) => (pins, Some(digest)),
            None => (
                PinsFile {
                    format: FORMAT,
                    version: 0,
                    pins: Vec::new(),
                },
                None,
            ),
        };
        let (linked, head_file, outcome) = match head {
            None => (None, None, OpenOutcome::Empty),
            Some(head) => {
                let linked = Linked {
                    generation: head.file.generation,
                    commit: head.file.commit,
                    manifest: head.file.manifest,
                };
                let outcome = OpenOutcome::At(Head {
                    generation: linked.generation,
                    commit: CommitId::new(linked.commit),
                    manifest: linked.manifest,
                    segments: head.segments,
                });
                (Some(linked), Some(head.file_digest), outcome)
            }
        };
        self.lock = Some(lock);
        let mut stable = Box::new(Stable {
            head: linked,
            head_file,
            pins,
            pins_file,
            verified,
        });
        let sweep = self.sweep_stable(&mut stable);
        match &sweep {
            SweepOutcome::AuthorityLost(_) => return Err(RestoreError::AuthorityLost),
            SweepOutcome::Indeterminate { cause } => {
                return Err(RestoreError::Unavailable { cause: *cause });
            }
            SweepOutcome::Swept(_) | SweepOutcome::Failed { .. } => {}
        }
        let durability = self.fs.durability();
        self.state = State::Stable(stable);
        Ok(Opened {
            outcome,
            durability,
            sweep,
        })
    }

    fn commit(
        &mut self,
        checkpoint: &Checkpoint,
        expected: Parent,
        poison: &AtomicBool,
        _remaining: Duration,
    ) -> CommitOutcome {
        let not_open = match self.state {
            State::Ended => CommitOutcome::AuthorityLost { found: None },
            _ => not_committed(StoreCause::Io {
                kind: IoKind::Other,
                op: super::FsOp::OpenLock,
            }),
        };
        let outcome = self.with_stable(not_open, |store, stable| {
            store.commit_stable(stable, checkpoint, expected, poison)
        });
        self.end_after(&outcome);
        outcome
    }

    fn pin(&mut self, generation: u64, pinned: bool) -> PinOutcome {
        let outcome = self.with_stable(PinOutcome::AuthorityLost, |store, stable| {
            store.pin_stable(stable, generation, pinned)
        });
        if matches!(
            outcome,
            PinOutcome::AuthorityLost | PinOutcome::Indeterminate { .. }
        ) {
            self.state = State::Ended;
        }
        outcome
    }

    fn load(&mut self, generation: u64) -> Result<Head, RestoreError> {
        let State::Stable(stable) = &self.state else {
            return Err(RestoreError::Locked);
        };
        let (digest, manifest) = match stable.head {
            Some(head) if head.generation == generation => {
                (head.manifest, self.read_manifest(head.manifest)?)
            }
            head => {
                let pinned = stable
                    .pins
                    .pins
                    .iter()
                    .find(|pin| pin.generation == generation);
                // The chain is asked first, as the lookup order says: a pin is the way to a
                // generation the chain no longer retains, and never stands in for one it does.
                let in_chain = match head {
                    Some(head) => match self.locate(head, generation, &mut HashMap::new()) {
                        Ok(found) => Some(found),
                        Err(RestoreError::NotRetained { .. }) => None,
                        Err(error) => return Err(error),
                    },
                    None => None,
                };
                match (in_chain, pinned) {
                    (Some((digest, _)), Some(pin)) if digest != pin.manifest => {
                        return Err(corrupt(CorruptCause::GenerationMismatch));
                    }
                    (Some(found), _) => found,
                    (None, Some(pin)) => {
                        let manifest =
                            self.read_manifest(pin.manifest)
                                .map_err(|error| match error {
                                    RestoreError::Corrupt {
                                        cause: CorruptCause::ManifestMissing,
                                    } => corrupt(CorruptCause::PinTargetMissing),
                                    other => other,
                                })?;
                        (pin.manifest, manifest)
                    }
                    (None, None) => return Err(RestoreError::NotRetained { generation }),
                }
            }
        };
        let segments = self.read_segments(&manifest)?;
        Checkpoint::new(CommitId::new(manifest.commit), 0, segments.clone())
            .validate()
            .map_err(|cause| corrupt(CorruptCause::Checkpoint(cause)))?;
        Ok(Head {
            generation,
            commit: CommitId::new(manifest.commit),
            manifest: digest,
            segments,
        })
    }

    fn sweep(&mut self) -> SweepOutcome {
        let outcome = self.with_stable(
            SweepOutcome::AuthorityLost(SweepReport::default()),
            |store, stable| store.sweep_stable(stable),
        );
        if matches!(
            outcome,
            SweepOutcome::AuthorityLost(_) | SweepOutcome::Indeterminate { .. }
        ) {
            self.state = State::Ended;
        }
        outcome
    }
}

impl<F: StoreFs> FileCommitStore<F> {
    /// After a terminal commit outcome the store takes no more calls, so the committer's end is
    /// also the store's.
    fn end_after(&mut self, outcome: &CommitOutcome) {
        if matches!(
            outcome,
            CommitOutcome::AuthorityLost { .. }
                | CommitOutcome::Corrupt { .. }
                | CommitOutcome::Indeterminate { .. }
        ) || matches!(
            outcome,
            CommitOutcome::NotCommitted {
                cause: StoreCause::Poisoned
            }
        ) {
            self.state = State::Ended;
        }
    }
}

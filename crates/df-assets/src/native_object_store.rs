//! The key-addressed [`ObjectStore`] over local files, for development and self-hosting. Each
//! object key is a directory `<root>/keyed/<domain>/<path>.obj/` of immutable version files, so a
//! write is a complete temporary file hard-linked into place: a reader never sees partial bytes and
//! two racing writers cannot both create the same version. File work runs on the blocking pool.
//!
//! `PrivateMedia` and `Backups` keep every version (as their hosted buckets are versioned); the
//! other domains keep only the newest, matching `versioning_status`.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::native_file_store::sync_directory;
use crate::object_store::{
    ConditionalWrites, Deadline, ListPage, ListedObject, ObjectKey, ObjectPrefix, ObjectStore,
    ObjectStoreError, ObjectVersion, StorageDomain, StoredObject, VersionListing, VersioningStatus,
};
use crate::{AssetManifest, NativeFileStore};

const KEYED_DIRECTORY: &str = "keyed";
const TEMPORARY_DIRECTORY: &str = "keyed-tmp";
const OBJECT_SUFFIX: &str = ".obj";
const VERSION_SUFFIX: &str = ".bin";
/// A leftover temporary file older than this was abandoned by a crashed write.
const STALE_TEMPORARY_AGE: std::time::Duration = std::time::Duration::from_secs(60 * 60);
const MAXIMUM_TEMPORARY_NAME_ATTEMPTS: usize = 8;
/// Pages are small; this only caps the up-front allocation for a huge requested limit.
const MAXIMUM_PAGE_PREALLOCATION: usize = 1024;
/// Hard ceiling on file size hashed by `head` (512 MiB); prevents unbounded reads on disk.
const MAXIMUM_HEAD_BYTES: u64 = 512 * 1024 * 1024;
/// Fixed stack buffer size used when stream-hashing version files in `head`.
const HEAD_HASH_CHUNK_BYTES: usize = 8 * 1024;

#[cfg(unix)]
pub(crate) const O_NOFOLLOW: i32 = {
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

#[cfg(unix)]
pub(crate) const ELOOP_ERRNO: i32 = {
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

#[cfg(windows)]
pub(crate) const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

pub(crate) fn is_symlink_or_reparse(metadata: &fs::Metadata) -> bool {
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

/// Walks every relative component of `target` beneath `root` and refuses any symlink or
/// reparse point along the path. When `allow_missing` is true, stops once a non-existent
/// component is reached (used before directory creation or optional reads).
fn verify_no_symlink_components(
    root: &Path,
    target: &Path,
    allow_missing: bool,
) -> Result<(), ObjectStoreError> {
    let relative = target
        .strip_prefix(root)
        .map_err(|_| ObjectStoreError::Denied)?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(ObjectStoreError::Denied);
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(ObjectStoreError::Denied);
                }
            }
            Err(error) if allow_missing && error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_error(&error)),
        }
    }
    Ok(())
}

/// Opens a regular file beneath `root` without following symlinks or reparse points on any
/// path component or on the target itself, and re-verifies handle metadata after open.
fn open_regular_file_nofollow(
    root: &Path,
    path: &Path,
) -> Result<(fs::File, fs::Metadata), ObjectStoreError> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| ObjectStoreError::Denied)?;
    let mut current = root.to_path_buf();
    let mut leaf_meta = None;
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(ObjectStoreError::Denied);
        };
        current.push(part);
        let meta = fs::symlink_metadata(&current).map_err(|error| io_error(&error))?;
        if is_symlink_or_reparse(&meta) {
            return Err(ObjectStoreError::Denied);
        }
        leaf_meta = Some(meta);
    }
    let link_meta = leaf_meta.ok_or(ObjectStoreError::Denied)?;
    if !link_meta.is_file() {
        return Err(ObjectStoreError::Denied);
    }

    let mut options = fs::OpenOptions::new();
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
    let file = options.open(path).map_err(|error| {
        #[cfg(unix)]
        if error.raw_os_error() == Some(ELOOP_ERRNO) {
            return ObjectStoreError::Denied;
        }
        io_error(&error)
    })?;
    let opened_meta = file.metadata().map_err(|error| io_error(&error))?;
    if !opened_meta.is_file() || is_symlink_or_reparse(&opened_meta) {
        return Err(ObjectStoreError::Denied);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if opened_meta.dev() != link_meta.dev() || opened_meta.ino() != link_meta.ino() {
            return Err(ObjectStoreError::Denied);
        }
    }
    Ok((file, opened_meta))
}

/// The owned, clonable view of a store that moves onto the blocking pool.
#[derive(Clone)]
struct KeyedFiles {
    root: PathBuf,
    max_object_bytes: u64,
}

fn manifest_of(bytes: &[u8]) -> AssetManifest {
    AssetManifest {
        byte_len: bytes.len() as u64,
        sha256: Sha256::digest(bytes).into(),
    }
}

fn keeps_history(domain: StorageDomain) -> bool {
    matches!(domain, StorageDomain::PrivateMedia | StorageDomain::Backups)
}

fn io_error(error: &std::io::Error) -> ObjectStoreError {
    match error.kind() {
        ErrorKind::NotFound => ObjectStoreError::NotFound,
        ErrorKind::PermissionDenied => ObjectStoreError::Denied,
        _ => ObjectStoreError::Unavailable,
    }
}

fn version_file_name(generation: u64) -> String {
    format!("{generation:020}{VERSION_SUFFIX}")
}

fn version_of(generation: u64) -> Result<ObjectVersion, ObjectStoreError> {
    ObjectVersion::new(generation.to_string()).ok_or(ObjectStoreError::Unavailable)
}

fn generation_of(version: &ObjectVersion) -> Option<u64> {
    version.as_str().parse().ok()
}

impl KeyedFiles {
    fn object_dir(&self, key: &ObjectKey) -> PathBuf {
        let mut dir = self.domain_dir(key.domain());
        let mut segments = key.path().split('/').peekable();
        while let Some(segment) = segments.next() {
            if segments.peek().is_some() {
                dir.push(segment);
            } else {
                dir.push(format!("{segment}{OBJECT_SUFFIX}"));
            }
        }
        dir
    }

    fn domain_dir(&self, domain: StorageDomain) -> PathBuf {
        self.root.join(KEYED_DIRECTORY).join(domain.label())
    }

    /// Ascending generations of the version files in an object directory.
    fn generations(dir: &Path) -> Result<Vec<u64>, ObjectStoreError> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_error(&error)),
        };
        let mut generations = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| io_error(&error))?;
            let name = entry.file_name();
            let generation = name
                .to_str()
                .and_then(|name| name.strip_suffix(VERSION_SUFFIX))
                .and_then(|stem| stem.parse::<u64>().ok());
            generations.extend(generation);
        }
        generations.sort_unstable();
        Ok(generations)
    }

    fn write_temporary(&self, body: &[u8]) -> Result<PathBuf, ObjectStoreError> {
        let directory = self.root.join(TEMPORARY_DIRECTORY);
        verify_no_symlink_components(&self.root, &directory, true)?;
        fs::create_dir_all(&directory).map_err(|error| io_error(&error))?;
        verify_no_symlink_components(&self.root, &directory, false)?;
        for _ in 0..MAXIMUM_TEMPORARY_NAME_ATTEMPTS {
            let path = directory.join(random_name());
            let opened = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path);
            let mut file = match opened {
                Ok(file) => file,
                // A name collision (a leftover or a rare repeat) only needs another name.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(io_error(&error)),
            };
            let written = file.write_all(body).and_then(|()| file.sync_all());
            if let Err(error) = written {
                // The temporary is unreachable by readers; a leftover is reaped at start-up.
                let _removed = fs::remove_file(&path);
                return Err(io_error(&error));
            }
            return Ok(path);
        }
        Err(ObjectStoreError::Unavailable)
    }

    fn put(
        &self,
        key: &ObjectKey,
        current: Option<&ObjectVersion>,
        body: &[u8],
        expected: AssetManifest,
    ) -> Result<StoredObject, ObjectStoreError> {
        if body.len() as u64 > self.max_object_bytes {
            return Err(ObjectStoreError::TooLarge);
        }
        if manifest_of(body) != expected {
            return Err(ObjectStoreError::IntegrityMismatch);
        }
        let dir = self.object_dir(key);
        verify_no_symlink_components(&self.root, &dir, true)?;
        fs::create_dir_all(&dir).map_err(|error| io_error(&error))?;
        verify_no_symlink_components(&self.root, &dir, false)?;
        let existing = Self::generations(&dir)?;
        let generation = match (current, existing.last()) {
            (None, Some(_)) => return Err(ObjectStoreError::AlreadyExists),
            (None, None) => 1,
            (Some(required), Some(head)) if generation_of(required) == Some(*head) => head + 1,
            (Some(_), _) => return Err(ObjectStoreError::PreconditionFailed),
        };
        let target_path = dir.join(version_file_name(generation));
        verify_no_symlink_components(&self.root, &target_path, true)?;
        let temporary = self.write_temporary(body)?;
        let linked = fs::hard_link(&temporary, &target_path);
        // The version file now holds the bytes (or the link lost a race); the temporary is spent.
        let _removed = fs::remove_file(&temporary);
        match linked {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                return Err(if current.is_none() {
                    ObjectStoreError::AlreadyExists
                } else {
                    ObjectStoreError::PreconditionFailed
                });
            }
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                return Err(ObjectStoreError::Denied);
            }
            // Any other refusal means the filesystem cannot hard-link (FAT, some shares).
            Err(_) => return Err(ObjectStoreError::Unsupported),
        }
        // The link is durable only once its directory entry and the directory's own entry are.
        sync_directory(&dir).map_err(|error| io_error(&error))?;
        if let Some(parent) = dir.parent() {
            sync_directory(parent).map_err(|error| io_error(&error))?;
        }
        if !keeps_history(key.domain()) {
            for older in existing {
                // An older version already gone is the wanted state.
                let _removed = fs::remove_file(dir.join(version_file_name(older)));
            }
        }
        Ok(StoredObject {
            key: key.clone(),
            version: version_of(generation)?,
            manifest: expected,
        })
    }

    fn head(&self, key: &ObjectKey) -> Result<Option<StoredObject>, ObjectStoreError> {
        // `max_object_bytes` is the future-write cap (retained objects written under a higher cap
        // or `put_new_with_bound` must stay readable); `MAXIMUM_HEAD_BYTES` is a hard ceiling that
        // `head` never exceeds even if `max_object_bytes` is configured higher.
        self.head_with_limit(key, MAXIMUM_HEAD_BYTES)
    }

    fn head_with_limit(
        &self,
        key: &ObjectKey,
        max_bytes: u64,
    ) -> Result<Option<StoredObject>, ObjectStoreError> {
        let dir = self.object_dir(key);
        verify_no_symlink_components(&self.root, &dir, true)?;
        let Some(head) = Self::generations(&dir)?.last().copied() else {
            return Ok(None);
        };
        let path = dir.join(version_file_name(head));
        let (mut file, opened_meta) = match open_regular_file_nofollow(&self.root, &path) {
            Ok(opened) => opened,
            // Deleted between the listing and the stat/open: the key has no current version.
            Err(ObjectStoreError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        if opened_meta.len() > max_bytes {
            return Err(ObjectStoreError::TooLarge);
        }
        let mut hasher = Sha256::new();
        let mut buf = [0u8; HEAD_HASH_CHUNK_BYTES];
        let mut total: u64 = 0;
        loop {
            let read = file.read(&mut buf).map_err(|error| io_error(&error))?;
            if read == 0 {
                break;
            }
            total = total
                .checked_add(read as u64)
                .ok_or(ObjectStoreError::TooLarge)?;
            if total > max_bytes {
                return Err(ObjectStoreError::TooLarge);
            }
            hasher.update(&buf[..read]);
        }
        Ok(Some(StoredObject {
            key: key.clone(),
            version: version_of(head)?,
            manifest: AssetManifest {
                byte_len: total,
                sha256: hasher.finalize().into(),
            },
        }))
    }

    fn read(&self, object: &StoredObject) -> Result<Vec<u8>, ObjectStoreError> {
        // Retained objects written under an earlier higher cap or `put_new_with_bound` must stay
        // readable after lowering `max_object_bytes`, while `MAXIMUM_HEAD_BYTES` remains a hard
        // ceiling that a larger `max_object_bytes` can never bypass.
        self.read_with_limit(object, MAXIMUM_HEAD_BYTES)
    }

    fn read_with_limit(
        &self,
        object: &StoredObject,
        max_bytes: u64,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        if object.manifest.byte_len > max_bytes {
            return Err(ObjectStoreError::TooLarge);
        }
        let generation = generation_of(&object.version).ok_or(ObjectStoreError::NotFound)?;
        let path = self
            .object_dir(&object.key)
            .join(version_file_name(generation));
        let (file, opened_meta) = open_regular_file_nofollow(&self.root, &path)?;
        if opened_meta.len() > max_bytes {
            return Err(ObjectStoreError::TooLarge);
        }
        let limit = object
            .manifest
            .byte_len
            .checked_add(1)
            .ok_or(ObjectStoreError::TooLarge)?;
        let mut bytes = Vec::new();
        // One byte past the recorded length is enough to see that the file grew.
        file.take(limit)
            .read_to_end(&mut bytes)
            .map_err(|error| io_error(&error))?;
        if manifest_of(&bytes) != object.manifest {
            return Err(ObjectStoreError::IntegrityMismatch);
        }
        Ok(bytes)
    }

    fn list_versions(&self, key: &ObjectKey) -> Result<Vec<ObjectVersion>, ObjectStoreError> {
        let dir = self.object_dir(key);
        verify_no_symlink_components(&self.root, &dir, true)?;
        Self::generations(&dir)?
            .into_iter()
            .map(version_of)
            .collect()
    }

    fn delete_version(
        &self,
        key: &ObjectKey,
        version: &ObjectVersion,
    ) -> Result<(), ObjectStoreError> {
        let Some(generation) = generation_of(version) else {
            return Ok(());
        };
        let dir = self.object_dir(key);
        verify_no_symlink_components(&self.root, &dir, true)?;
        match fs::remove_file(dir.join(version_file_name(generation))) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(&error)),
        }
        // Fails while versions remain or when a writer just added one; either outcome is correct.
        let _removed = fs::remove_dir(&dir);
        Ok(())
    }

    fn list_page(
        &self,
        prefix: &ObjectPrefix,
        after: Option<&str>,
        limit: usize,
    ) -> Result<ListPage, ObjectStoreError> {
        let wanted = limit.saturating_add(1);
        let mut found = Vec::with_capacity(wanted.min(MAXIMUM_PAGE_PREALLOCATION));
        let bounds = ListBounds {
            prefix: prefix.path(),
            after,
            wanted,
        };
        let domain_dir = self.domain_dir(prefix.domain());
        verify_no_symlink_components(&self.root, &domain_dir, true)?;
        Self::collect_objects(&domain_dir, "", &bounds, &mut found)?;
        let mut objects = Vec::with_capacity(found.len());
        for (path, dir) in found {
            let Some(version) = Self::generations(&dir)?.last().copied() else {
                continue;
            };
            let length = match fs::symlink_metadata(dir.join(version_file_name(version))) {
                Ok(metadata) => {
                    if !metadata.is_file() || is_symlink_or_reparse(&metadata) {
                        continue;
                    }
                    metadata.len()
                }
                // Deleted between the listing and the stat: no longer listed.
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(&error)),
            };
            objects.push(ListedObject {
                path,
                version: version_of(version)?,
                byte_len: length,
            });
        }
        let next_after = if objects.len() > limit {
            objects.truncate(limit);
            objects.last().map(|last| last.path.clone())
        } else {
            None
        };
        Ok(ListPage {
            objects,
            next_after,
        })
    }

    /// Walks the tree in key-path order and stops once `bounds.wanted` matching objects are found,
    /// skipping subtrees that cannot hold a match, so a page costs its own size, not the domain's.
    fn collect_objects(
        dir: &Path,
        relative: &str,
        bounds: &ListBounds<'_>,
        found: &mut Vec<(String, PathBuf)>,
    ) -> Result<(), ObjectStoreError> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_error(&error)),
        };
        let mut children = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| io_error(&error))?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let entry_path = entry.path();
            let entry_meta = match fs::symlink_metadata(&entry_path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(&error)),
            };
            if is_symlink_or_reparse(&entry_meta) || !entry_meta.is_dir() {
                continue;
            }
            // A directory sorts as `name/` and an object as its stem, which is key-path order.
            let (sort_key, is_object) = match name.strip_suffix(OBJECT_SUFFIX) {
                Some(stem) => (stem.to_owned(), true),
                None => (format!("{name}/"), false),
            };
            children.push((sort_key, is_object, entry_path));
        }
        children.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        for (sort_key, is_object, path) in children {
            if found.len() >= bounds.wanted {
                return Ok(());
            }
            let full = format!("{relative}{sort_key}");
            if is_object {
                if full.starts_with(bounds.prefix)
                    && bounds.after.is_none_or(|after| full.as_str() > after)
                {
                    found.push((full, path));
                }
            } else if bounds.can_hold_match(&full) {
                Self::collect_objects(&path, &full, bounds, found)?;
            }
        }
        Ok(())
    }
}

/// The page being listed: the prefix, the cursor and how many matches to find.
struct ListBounds<'a> {
    prefix: &'a str,
    after: Option<&'a str>,
    wanted: usize,
}

impl ListBounds<'_> {
    /// Whether any key path starting with `subtree` (ending in `/`) can match the prefix and lie
    /// after the cursor.
    fn can_hold_match(&self, subtree: &str) -> bool {
        let overlaps_prefix = subtree.starts_with(self.prefix) || self.prefix.starts_with(subtree);
        // Every path under `subtree` starts with it, so all are before the cursor exactly when the
        // cursor does not start with it and sorts after it.
        let is_wholly_before_cursor = self
            .after
            .is_some_and(|after| !after.starts_with(subtree) && after > subtree);
        overlaps_prefix && !is_wholly_before_cursor
    }
}

/// An unpredictable 16-hex-digit name: process-random hash keys over a counter, the process id and
/// the clock, so concurrent writers and crashed leftovers never share a name.
fn random_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    // Relaxed: only the uniqueness of the counter matters.
    hasher.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    hasher.write_u128(nanos);
    format!("{:016x}", hasher.finish())
}

/// Removes temporary files a crashed write left behind. Best effort at start-up: a file that
/// cannot be inspected or removed is left for the next start, and a younger one may belong to a
/// write in flight in another process.
pub(crate) fn reap_stale_temporaries(root: &Path) -> usize {
    let tmp_dir = root.join(TEMPORARY_DIRECTORY);
    let Ok(dir_meta) = fs::symlink_metadata(&tmp_dir) else {
        return 0;
    };
    if is_symlink_or_reparse(&dir_meta) || !dir_meta.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(&tmp_dir) else {
        return 0;
    };
    let mut reaped = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_symlink_or_reparse(&metadata) || !metadata.is_file() {
            continue;
        }
        let is_stale = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= STALE_TEMPORARY_AGE);
        if is_stale && fs::remove_file(&path).is_ok() {
            reaped += 1;
        }
    }
    if reaped > 0 {
        df_observe::record_audit_line("ASSET", format!("ASSET temp_reaped count={reaped}"));
    }
    reaped
}

fn domain_versioning(domain: StorageDomain) -> VersioningStatus {
    if keeps_history(domain) {
        VersioningStatus::Enabled
    } else {
        VersioningStatus::NeverEnabled
    }
}

/// Runs file work on the blocking pool; a pool failure is the store being unavailable.
async fn blocking<T: Send + 'static>(
    deadline: Deadline,
    work: impl FnOnce() -> Result<T, ObjectStoreError> + Send + 'static,
) -> Result<T, ObjectStoreError> {
    if deadline.has_passed() {
        return Err(ObjectStoreError::DeadlineExceeded);
    }
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ObjectStoreError::Unavailable)?
}

impl NativeFileStore {
    fn keyed(&self) -> KeyedFiles {
        KeyedFiles {
            root: self.root().to_path_buf(),
            max_object_bytes: self.max_object_bytes(),
        }
    }
}

impl ObjectStore for NativeFileStore {
    fn conditional_writes(&self) -> ConditionalWrites {
        ConditionalWrites {
            create_if_absent: true,
            replace_if_match: true,
        }
    }

    async fn put_new(
        &self,
        key: &ObjectKey,
        body: &[u8],
        expected: AssetManifest,
        deadline: Deadline,
    ) -> Result<StoredObject, ObjectStoreError> {
        let (files, key, body) = (self.keyed(), key.clone(), body.to_vec());
        blocking(deadline, move || files.put(&key, None, &body, expected)).await
    }

    async fn put_new_with_bound(
        &self,
        key: &ObjectKey,
        body: &[u8],
        expected: AssetManifest,
        maximum_bytes: u64,
        deadline: Deadline,
    ) -> Result<StoredObject, ObjectStoreError> {
        crate::object_store::check_write_bound(maximum_bytes, body.len(), expected)?;
        let files = KeyedFiles {
            root: self.root().to_path_buf(),
            max_object_bytes: maximum_bytes,
        };
        let (key, body) = (key.clone(), body.to_vec());
        blocking(deadline, move || files.put(&key, None, &body, expected)).await
    }

    async fn put_if_match(
        &self,
        key: &ObjectKey,
        current: &ObjectVersion,
        body: &[u8],
        expected: AssetManifest,
        deadline: Deadline,
    ) -> Result<StoredObject, ObjectStoreError> {
        let (files, key, current, body) =
            (self.keyed(), key.clone(), current.clone(), body.to_vec());
        blocking(deadline, move || {
            files.put(&key, Some(&current), &body, expected)
        })
        .await
    }

    async fn head(
        &self,
        key: &ObjectKey,
        deadline: Deadline,
    ) -> Result<Option<StoredObject>, ObjectStoreError> {
        let (files, key) = (self.keyed(), key.clone());
        blocking(deadline, move || files.head(&key)).await
    }

    async fn get_version(
        &self,
        object: &StoredObject,
        deadline: Deadline,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        let (files, object) = (self.keyed(), object.clone());
        blocking(deadline, move || files.read(&object)).await
    }

    async fn list_versions(
        &self,
        key: &ObjectKey,
        deadline: Deadline,
    ) -> Result<Vec<ObjectVersion>, VersionListing> {
        let (files, key) = (self.keyed(), key.clone());
        blocking(deadline, move || files.list_versions(&key))
            .await
            .map_err(VersionListing::Failed)
    }

    async fn delete_version(
        &self,
        key: &ObjectKey,
        version: &ObjectVersion,
        deadline: Deadline,
    ) -> Result<(), ObjectStoreError> {
        let (files, key, version) = (self.keyed(), key.clone(), version.clone());
        blocking(deadline, move || files.delete_version(&key, &version)).await
    }

    async fn list_page(
        &self,
        prefix: &ObjectPrefix,
        after: Option<&str>,
        limit: usize,
        deadline: Deadline,
    ) -> Result<ListPage, ObjectStoreError> {
        let (files, prefix, after) = (self.keyed(), prefix.clone(), after.map(str::to_owned));
        blocking(deadline, move || {
            files.list_page(&prefix, after.as_deref(), limit)
        })
        .await
    }

    async fn versioning_status(
        &self,
        domain: StorageDomain,
        deadline: Deadline,
    ) -> Result<VersioningStatus, ObjectStoreError> {
        if deadline.has_passed() {
            return Err(ObjectStoreError::DeadlineExceeded);
        }
        Ok(domain_versioning(domain))
    }
}

#[cfg(test)]
mod head_stream_tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "df-assets-head-{tag}-{}-{}",
            std::process::id(),
            random_name()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn head_stream_hashes_multi_chunk_files_enforces_limit_and_rejects_non_files() {
        let root = temp_root("stream");
        let files = KeyedFiles {
            root: root.clone(),
            max_object_bytes: 1024 * 1024,
        };
        let key = ObjectKey::from_stored(StorageDomain::PublicStatic, "sprites/hero").unwrap();
        let body: Vec<u8> = (0..(HEAD_HASH_CHUNK_BYTES * 3 + 137))
            .map(|i| (i % 251) as u8)
            .collect();
        let expected = manifest_of(&body);
        let stored = files.put(&key, None, &body, expected).unwrap();

        let headed = files.head(&key).unwrap().unwrap();
        assert_eq!(headed, stored);

        // Tight ceiling rejects oversized files before finishing.
        assert_eq!(
            files.head_with_limit(&key, (body.len() - 1) as u64),
            Err(ObjectStoreError::TooLarge)
        );

        // Replacing the version path with a non-regular entry (directory) is denied.
        let dir = files.object_dir(&key);
        let next_version = dir.join(version_file_name(2));
        fs::create_dir(&next_version).unwrap();
        assert_eq!(files.head(&key), Err(ObjectStoreError::Denied));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_enforces_size_limit_and_rejects_non_regular_and_symlink_entries() {
        let root = temp_root("read-bounds");
        let files = KeyedFiles {
            root: root.clone(),
            max_object_bytes: 1024,
        };
        let key = ObjectKey::from_stored(StorageDomain::PublicStatic, "sprites/hero").unwrap();
        let body = b"regular-object-bytes".to_vec();
        let stored = files.put(&key, None, &body, manifest_of(&body)).unwrap();

        assert_eq!(files.read(&stored).unwrap(), body);

        // Oversized manifest is rejected before opening or allocating.
        let mut huge_manifest = stored.clone();
        huge_manifest.manifest.byte_len = MAXIMUM_HEAD_BYTES + 1;
        assert_eq!(files.read(&huge_manifest), Err(ObjectStoreError::TooLarge));

        // Tight per-read limit rejects both manifest and on-disk file exceeding the ceiling.
        assert_eq!(
            files.read_with_limit(&stored, (body.len() - 1) as u64),
            Err(ObjectStoreError::TooLarge)
        );

        // A directory at the version file path is rejected as non-regular.
        let dir_path = files.object_dir(&key).join(version_file_name(2));
        fs::create_dir(&dir_path).unwrap();
        let dir_object = StoredObject {
            key: key.clone(),
            version: version_of(2).unwrap(),
            manifest: manifest_of(&body),
        };
        assert_eq!(files.read(&dir_object), Err(ObjectStoreError::Denied));

        // On Unix, a symlink pointing to an outside file is also rejected before opening.
        #[cfg(unix)]
        {
            let outside = root.join("outside.bin");
            fs::write(&outside, &body).unwrap();
            let link_path = files.object_dir(&key).join(version_file_name(3));
            std::os::unix::fs::symlink(&outside, &link_path).unwrap();
            let link_object = StoredObject {
                key: key.clone(),
                version: version_of(3).unwrap(),
                manifest: manifest_of(&body),
            };
            assert_eq!(files.read(&link_object), Err(ObjectStoreError::Denied));
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hard_head_and_read_ceiling_cannot_be_raised_by_large_max_object_bytes() {
        let root = temp_root("hard-ceiling");
        let files = KeyedFiles {
            root: root.clone(),
            max_object_bytes: MAXIMUM_HEAD_BYTES + 4096,
        };
        let key = ObjectKey::from_stored(StorageDomain::PublicStatic, "sprites/hero").unwrap();
        let body = b"small-retained-object".to_vec();
        let stored = files.put(&key, None, &body, manifest_of(&body)).unwrap();

        // A manifest exceeding MAXIMUM_HEAD_BYTES is still rejected even when max_object_bytes
        // was configured above MAXIMUM_HEAD_BYTES.
        let mut over_cap = stored.clone();
        over_cap.manifest.byte_len = MAXIMUM_HEAD_BYTES + 1;
        assert_eq!(files.read(&over_cap), Err(ObjectStoreError::TooLarge));

        // Lowering max_object_bytes for future writes still keeps previously retained objects
        // readable via head/read, while tighter explicit bounds reject them.
        let lowered = KeyedFiles {
            root: root.clone(),
            max_object_bytes: 1,
        };
        assert_eq!(lowered.head(&key).unwrap(), Some(stored.clone()));
        assert_eq!(lowered.read(&stored).unwrap(), body);
        assert_eq!(
            lowered.head_with_limit(&key, 1),
            Err(ObjectStoreError::TooLarge)
        );
        assert_eq!(
            lowered.read_with_limit(&stored, 1),
            Err(ObjectStoreError::TooLarge)
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn symlinked_dirs_and_files_are_rejected_across_put_head_read_and_list_page() {
        let root = temp_root("symlink-hardening");
        let files = KeyedFiles {
            root: root.clone(),
            max_object_bytes: 1024,
        };
        let outside_dir = root.join("outside-dir");
        fs::create_dir_all(&outside_dir).unwrap();
        let outside_file = outside_dir.join("secret.bin");
        let body = b"outside-secret-payload".to_vec();
        fs::write(&outside_file, &body).unwrap();

        let domain_dir = files.domain_dir(StorageDomain::PublicStatic);
        fs::create_dir_all(&domain_dir).unwrap();

        // 1. Intermediate directory symlink (or Windows directory junction) is rejected on
        // put/head/read/list_page.
        let linked_subdir = domain_dir.join("linked");
        let created_dir_link = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&outside_dir, &linked_subdir).is_ok()
            }
            #[cfg(windows)]
            {
                if std::os::windows::fs::symlink_dir(&outside_dir, &linked_subdir).is_ok() {
                    true
                } else {
                    std::process::Command::new("cmd")
                        .args(["/C", "mklink", "/J"])
                        .arg(&linked_subdir)
                        .arg(&outside_dir)
                        .status()
                        .is_ok_and(|status| status.success())
                }
            }
        };
        if created_dir_link {
            let escaped_key =
                ObjectKey::from_stored(StorageDomain::PublicStatic, "linked/item").unwrap();
            assert_eq!(
                files.put(&escaped_key, None, &body, manifest_of(&body)),
                Err(ObjectStoreError::Denied)
            );
            assert_eq!(files.head(&escaped_key), Err(ObjectStoreError::Denied));
            let fake_stored = StoredObject {
                key: escaped_key.clone(),
                version: version_of(1).unwrap(),
                manifest: manifest_of(&body),
            };
            assert_eq!(files.read(&fake_stored), Err(ObjectStoreError::Denied));
            let prefix = crate::object_store::KeyLayout::new(
                crate::object_store::ObjectEnvironment::new("linked").unwrap(),
            )
            .domain_prefix(StorageDomain::PublicStatic);
            let page = files.list_page(&prefix, None, 10).unwrap();
            assert!(
                page.objects.is_empty(),
                "list_page must skip symlinked/junction directories"
            );
        }

        // 2. Symlinked version file is rejected by head/read and skipped by list_page.
        let sym_key = ObjectKey::from_stored(StorageDomain::PublicStatic, "real/sym").unwrap();
        let sym_obj_dir = files.object_dir(&sym_key);
        fs::create_dir_all(&sym_obj_dir).unwrap();
        let sym_version_path = sym_obj_dir.join(version_file_name(1));
        let created_file_link = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&outside_file, &sym_version_path).is_ok()
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_file(&outside_file, &sym_version_path).is_ok()
            }
        };
        if created_file_link {
            assert_eq!(files.head(&sym_key), Err(ObjectStoreError::Denied));
            let sym_stored = StoredObject {
                key: sym_key.clone(),
                version: version_of(1).unwrap(),
                manifest: manifest_of(&body),
            };
            assert_eq!(files.read(&sym_stored), Err(ObjectStoreError::Denied));
            let prefix = crate::object_store::KeyLayout::new(
                crate::object_store::ObjectEnvironment::new("real").unwrap(),
            )
            .domain_prefix(StorageDomain::PublicStatic);
            let page = files.list_page(&prefix, None, 10).unwrap();
            assert!(
                page.objects.is_empty(),
                "list_page must not report symlinked version files"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reap_stale_temporaries_skips_symlinks_and_reaps_only_stale_regular_files() {
        let root = temp_root("reap-symlinks");
        let tmp_dir = root.join(TEMPORARY_DIRECTORY);
        fs::create_dir_all(&tmp_dir).unwrap();

        let old_time = std::time::SystemTime::now()
            - STALE_TEMPORARY_AGE
            - std::time::Duration::from_secs(120);

        // Stale regular temporary file should be reaped.
        let stale_path = tmp_dir.join("stale.tmp");
        let stale_file = fs::File::create(&stale_path).unwrap();
        stale_file.set_modified(old_time).unwrap();
        drop(stale_file);

        // Fresh regular temporary file should remain.
        let fresh_path = tmp_dir.join("fresh.tmp");
        fs::write(&fresh_path, b"in-flight").unwrap();

        // Subdirectory inside keyed-tmp should not be removed.
        let sub_dir = tmp_dir.join("nested");
        fs::create_dir(&sub_dir).unwrap();

        // Symlink inside keyed-tmp pointing at a stale outside file must be skipped.
        let outside_stale = root.join("outside-stale.bin");
        let outside_file = fs::File::create(&outside_stale).unwrap();
        outside_file.set_modified(old_time).unwrap();
        drop(outside_file);
        let symlink_path = tmp_dir.join("linked-stale.tmp");
        let created_link = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&outside_stale, &symlink_path).is_ok()
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_file(&outside_stale, &symlink_path).is_ok()
            }
        };

        let reaped = reap_stale_temporaries(&root);
        assert_eq!(reaped, 1);
        assert!(!stale_path.exists());
        assert!(fresh_path.exists());
        assert!(sub_dir.is_dir());
        assert!(outside_stale.exists());
        if created_link {
            assert!(fs::symlink_metadata(&symlink_path).is_ok());
        }

        // If `keyed-tmp` itself is a symlink/junction to an outside directory, nothing is reaped.
        let linked_root = temp_root("reap-linked-dir");
        let target_dir = linked_root.join("outside-dir");
        fs::create_dir_all(&target_dir).unwrap();
        let target_stale = target_dir.join("victim.tmp");
        let victim = fs::File::create(&target_stale).unwrap();
        victim.set_modified(old_time).unwrap();
        drop(victim);
        let linked_tmp = linked_root.join(TEMPORARY_DIRECTORY);
        let created_dir_link = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&target_dir, &linked_tmp).is_ok()
            }
            #[cfg(windows)]
            {
                if std::os::windows::fs::symlink_dir(&target_dir, &linked_tmp).is_ok() {
                    true
                } else {
                    std::process::Command::new("cmd")
                        .args(["/C", "mklink", "/J"])
                        .arg(&linked_tmp)
                        .arg(&target_dir)
                        .status()
                        .is_ok_and(|status| status.success())
                }
            }
        };
        if created_dir_link {
            assert_eq!(reap_stale_temporaries(&linked_root), 0);
            assert!(target_stale.exists());
        }

        let _ = fs::remove_dir_all(&linked_root);
        let _ = fs::remove_dir_all(&root);
    }
}

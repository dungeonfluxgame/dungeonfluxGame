//! Swappable storage and embedding ports, typed errors, and native JSON file persistence.
//!
//! No third-party crate types appear in the public API of these traits or errors. Native file I/O
//! for [`JsonStoryMemoryStore`] is gated behind `#[cfg(not(target_arch = "wasm32"))]`.

use std::fmt::{self, Display, Formatter};
use std::future::Future;
use std::pin::Pin;
use std::sync::RwLock;

#[cfg(not(target_arch = "wasm32"))]
use std::fs::{self, File};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Write as _;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use sha2::{Digest, Sha256};

use super::config::MemoryEngineConfig;
use super::index::{InMemoryFactGraph, tokenize_lexical};
use super::retrieval::{ContextPack, RetrievalQuery, retrieve_context};
use super::types::{CanonicalFact, EntityCard, EntityDossier, EntityId, FactDelta, FactId};

/// Boxed `Send` future alias used by [`AsyncStoryMemoryStore`] and [`EmbeddingPort`].
pub type MemoryFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, MemoryError>> + Send + 'a>>;

/// Closed failure category for storage and codec errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StorageCause {
    NotFound,
    PermissionDenied,
    Serialization,
    Deserialization,
    WriteFailed,
    AtomicRenameFailed,
    LockPoisoned,
    BackendUnavailable,
}

/// Typed boundary error returned by story memory stores and embedding ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryError {
    EntityNotFound(EntityId),
    FactNotFound(FactId),
    BeliefNotFound(String),
    InvalidEntityId,
    InvalidFactText,
    InvalidEmbeddingDimensions { expected: usize, actual: usize },
    Storage { cause: StorageCause, detail: String },
}

impl Display for MemoryError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::EntityNotFound(id) => write!(formatter, "entity not found: {id}"),
            Self::FactNotFound(id) => write!(formatter, "fact not found: {id}"),
            Self::BeliefNotFound(id) => write!(formatter, "belief not found: {id}"),
            Self::InvalidEntityId => formatter.write_str("entity id must not be empty"),
            Self::InvalidFactText => formatter.write_str("fact text must not be empty"),
            Self::InvalidEmbeddingDimensions { expected, actual } => write!(
                formatter,
                "invalid embedding dimensions: expected {expected}, got {actual}"
            ),
            Self::Storage { cause, detail } => {
                write!(formatter, "memory storage error ({cause:?}): {detail}")
            }
        }
    }
}

impl std::error::Error for MemoryError {}

/// Synchronous hot-path storage contract for local in-memory and JSON-backed story memory.
pub trait StoryMemoryStore: Send + Sync {
    fn apply_delta(&mut self, delta: FactDelta) -> Result<Option<FactId>, MemoryError>;

    fn apply_deltas(&mut self, deltas: Vec<FactDelta>) -> Result<Vec<FactId>, MemoryError>;

    fn retrieve_context(
        &self,
        query: &RetrievalQuery,
        config: &MemoryEngineConfig,
    ) -> Result<ContextPack, MemoryError>;

    fn active_facts_at(&self, world_min: u64) -> Result<Vec<CanonicalFact>, MemoryError>;

    fn entity(&self, id: &str) -> Result<Option<EntityCard>, MemoryError>;

    fn resolve_entity_id(&self, name_or_id: &str) -> Result<Option<EntityId>, MemoryError>;

    fn entities_needing_dossier(&self, threshold: u32) -> Result<Vec<EntityId>, MemoryError>;

    fn upsert_dossier(&mut self, dossier: EntityDossier) -> Result<(), MemoryError>;

    fn rewind_to_turn_seq(&mut self, max_seq: u64) -> Result<(), MemoryError>;

    fn snapshot_json(&self) -> Result<String, MemoryError>;

    fn restore_snapshot_json(&mut self, json: &str) -> Result<(), MemoryError>;
}

impl StoryMemoryStore for InMemoryFactGraph {
    fn apply_delta(&mut self, delta: FactDelta) -> Result<Option<FactId>, MemoryError> {
        Self::apply_delta(self, delta)
    }

    fn apply_deltas(&mut self, deltas: Vec<FactDelta>) -> Result<Vec<FactId>, MemoryError> {
        Self::apply_deltas(self, deltas)
    }

    fn retrieve_context(
        &self,
        query: &RetrievalQuery,
        config: &MemoryEngineConfig,
    ) -> Result<ContextPack, MemoryError> {
        Ok(retrieve_context(self, query, config))
    }

    fn active_facts_at(&self, world_min: u64) -> Result<Vec<CanonicalFact>, MemoryError> {
        Ok(Self::active_facts_at(self, world_min)
            .into_iter()
            .cloned()
            .collect())
    }

    fn entity(&self, id: &str) -> Result<Option<EntityCard>, MemoryError> {
        Ok(Self::entity(self, id).cloned())
    }

    fn resolve_entity_id(&self, name_or_id: &str) -> Result<Option<EntityId>, MemoryError> {
        Ok(Self::resolve_entity_id(self, name_or_id).map(str::to_owned))
    }

    fn entities_needing_dossier(&self, threshold: u32) -> Result<Vec<EntityId>, MemoryError> {
        Ok(Self::entities_needing_dossier(self, threshold))
    }

    fn upsert_dossier(&mut self, dossier: EntityDossier) -> Result<(), MemoryError> {
        Self::upsert_dossier(self, dossier);
        Ok(())
    }

    fn rewind_to_turn_seq(&mut self, max_seq: u64) -> Result<(), MemoryError> {
        Self::rewind_to_turn_seq(self, max_seq);
        Ok(())
    }

    fn snapshot_json(&self) -> Result<String, MemoryError> {
        Self::snapshot_json(self)
    }

    fn restore_snapshot_json(&mut self, json: &str) -> Result<(), MemoryError> {
        let restored = Self::from_snapshot_json(json)?;
        *self = restored;
        Ok(())
    }
}

/// Asynchronous storage contract implemented by hosted PostgreSQL adapters and async wrappers.
pub trait AsyncStoryMemoryStore: Send + Sync {
    fn apply_delta_async(&self, delta: FactDelta) -> MemoryFuture<'_, Option<FactId>>;

    fn apply_deltas_async(&self, deltas: Vec<FactDelta>) -> MemoryFuture<'_, Vec<FactId>>;

    fn retrieve_context_async<'a>(
        &'a self,
        query: &'a RetrievalQuery,
        config: &'a MemoryEngineConfig,
    ) -> MemoryFuture<'a, ContextPack>;

    fn active_facts_at_async(&self, world_min: u64) -> MemoryFuture<'_, Vec<CanonicalFact>>;

    fn entity_async<'a>(&'a self, id: &'a str) -> MemoryFuture<'a, Option<EntityCard>>;

    fn resolve_entity_id_async<'a>(
        &'a self,
        name_or_id: &'a str,
    ) -> MemoryFuture<'a, Option<EntityId>>;

    fn entities_needing_dossier_async(&self, threshold: u32) -> MemoryFuture<'_, Vec<EntityId>>;

    fn upsert_dossier_async(&self, dossier: EntityDossier) -> MemoryFuture<'_, ()>;

    fn rewind_to_turn_seq_async(&self, max_seq: u64) -> MemoryFuture<'_, ()>;

    fn snapshot_json_async(&self) -> MemoryFuture<'_, String>;

    fn restore_snapshot_json_async<'a>(&'a self, json: &'a str) -> MemoryFuture<'a, ()>;
}

/// Bridges any synchronous [`StoryMemoryStore`] into [`AsyncStoryMemoryStore`] behind an `RwLock`.
#[derive(Debug)]
pub struct SyncStoreAsyncAdapter<S: StoryMemoryStore> {
    inner: RwLock<S>,
}

impl<S: StoryMemoryStore> SyncStoreAsyncAdapter<S> {
    #[must_use]
    pub const fn new(store: S) -> Self {
        Self {
            inner: RwLock::new(store),
        }
    }

    fn lock_read(&self) -> Result<std::sync::RwLockReadGuard<'_, S>, MemoryError> {
        self.inner.read().map_err(|_| MemoryError::Storage {
            cause: StorageCause::LockPoisoned,
            detail: "story memory read lock poisoned".to_owned(),
        })
    }

    fn lock_write(&self) -> Result<std::sync::RwLockWriteGuard<'_, S>, MemoryError> {
        self.inner.write().map_err(|_| MemoryError::Storage {
            cause: StorageCause::LockPoisoned,
            detail: "story memory write lock poisoned".to_owned(),
        })
    }
}

impl<S: StoryMemoryStore> AsyncStoryMemoryStore for SyncStoreAsyncAdapter<S> {
    fn apply_delta_async(&self, delta: FactDelta) -> MemoryFuture<'_, Option<FactId>> {
        let result = self
            .lock_write()
            .and_then(|mut guard| guard.apply_delta(delta));
        Box::pin(async move { result })
    }

    fn apply_deltas_async(&self, deltas: Vec<FactDelta>) -> MemoryFuture<'_, Vec<FactId>> {
        let result = self
            .lock_write()
            .and_then(|mut guard| guard.apply_deltas(deltas));
        Box::pin(async move { result })
    }

    fn retrieve_context_async<'a>(
        &'a self,
        query: &'a RetrievalQuery,
        config: &'a MemoryEngineConfig,
    ) -> MemoryFuture<'a, ContextPack> {
        let result = self
            .lock_read()
            .and_then(|guard| guard.retrieve_context(query, config));
        Box::pin(async move { result })
    }

    fn active_facts_at_async(&self, world_min: u64) -> MemoryFuture<'_, Vec<CanonicalFact>> {
        let result = self
            .lock_read()
            .and_then(|guard| guard.active_facts_at(world_min));
        Box::pin(async move { result })
    }

    fn entity_async<'a>(&'a self, id: &'a str) -> MemoryFuture<'a, Option<EntityCard>> {
        let result = self.lock_read().and_then(|guard| guard.entity(id));
        Box::pin(async move { result })
    }

    fn resolve_entity_id_async<'a>(
        &'a self,
        name_or_id: &'a str,
    ) -> MemoryFuture<'a, Option<EntityId>> {
        let result = self
            .lock_read()
            .and_then(|guard| guard.resolve_entity_id(name_or_id));
        Box::pin(async move { result })
    }

    fn entities_needing_dossier_async(&self, threshold: u32) -> MemoryFuture<'_, Vec<EntityId>> {
        let result = self
            .lock_read()
            .and_then(|guard| guard.entities_needing_dossier(threshold));
        Box::pin(async move { result })
    }

    fn upsert_dossier_async(&self, dossier: EntityDossier) -> MemoryFuture<'_, ()> {
        let result = self
            .lock_write()
            .and_then(|mut guard| guard.upsert_dossier(dossier));
        Box::pin(async move { result })
    }

    fn rewind_to_turn_seq_async(&self, max_seq: u64) -> MemoryFuture<'_, ()> {
        let result = self
            .lock_write()
            .and_then(|mut guard| guard.rewind_to_turn_seq(max_seq));
        Box::pin(async move { result })
    }

    fn snapshot_json_async(&self) -> MemoryFuture<'_, String> {
        let result = self.lock_read().and_then(|guard| guard.snapshot_json());
        Box::pin(async move { result })
    }

    fn restore_snapshot_json_async<'a>(&'a self, json: &'a str) -> MemoryFuture<'a, ()> {
        let result = self
            .lock_write()
            .and_then(|mut guard| guard.restore_snapshot_json(json));
        Box::pin(async move { result })
    }
}

/// Swappable dense text-embedding port for optional semantic recall.
pub trait EmbeddingPort: Send + Sync {
    fn dimensions(&self) -> usize;

    fn embed(&self, text: &str) -> Result<Option<Vec<f32>>, MemoryError>;

    fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>, MemoryError> {
        texts.iter().map(|text| self.embed(text)).collect()
    }

    fn embed_async<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Option<Vec<f32>>> {
        let result = self.embed(text);
        Box::pin(async move { result })
    }
}

/// Disabled embedding provider used when semantic vectors are turned off in local development.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopEmbeddingProvider;

impl EmbeddingPort for NoopEmbeddingProvider {
    fn dimensions(&self) -> usize {
        0
    }

    fn embed(&self, _text: &str) -> Result<Option<Vec<f32>>, MemoryError> {
        Ok(None)
    }
}

/// Deterministic, offline, unit-normalized token-hash embedding provider for testing and fakes.
#[derive(Debug, Clone, Copy)]
pub struct FakeEmbeddingProvider {
    dimensions: usize,
}

impl Default for FakeEmbeddingProvider {
    fn default() -> Self {
        Self { dimensions: 64 }
    }
}

impl FakeEmbeddingProvider {
    #[must_use]
    pub fn new(dimensions: usize) -> Self {
        Self {
            dimensions: dimensions.max(1),
        }
    }
}

impl EmbeddingPort for FakeEmbeddingProvider {
    fn dimensions(&self) -> usize {
        self.dimensions
    }

    fn embed(&self, text: &str) -> Result<Option<Vec<f32>>, MemoryError> {
        let tokens = tokenize_lexical(text);
        let mut vector = vec![0.0_f32; self.dimensions];
        if tokens.is_empty() {
            return Ok(Some(vector));
        }
        for token in tokens {
            let digest = Sha256::digest(token.as_bytes());
            let bucket_raw = u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]]);
            let bucket = (bucket_raw as usize) % self.dimensions;
            let sign = if digest[4] & 1 == 0 {
                1.0_f32
            } else {
                -1.0_f32
            };
            if let Some(slot) = vector.get_mut(bucket) {
                *slot += sign;
            }
        }
        let norm: f32 = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm > f32::EPSILON {
            for value in &mut vector {
                *value /= norm;
            }
        }
        Ok(Some(vector))
    }
}

#[cfg(not(target_arch = "wasm32"))]
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Local filesystem [`StoryMemoryStore`] backed by [`InMemoryFactGraph`] with atomic JSON writes.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct JsonStoryMemoryStore {
    path: PathBuf,
    graph: InMemoryFactGraph,
}

#[cfg(not(target_arch = "wasm32"))]
impl JsonStoryMemoryStore {
    /// Opens an existing JSON snapshot or initializes an empty graph if the file does not exist.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, MemoryError> {
        let path = path.into();
        let graph = match fs::read_to_string(&path) {
            Ok(contents) => InMemoryFactGraph::from_snapshot_json(&contents)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => InMemoryFactGraph::new(),
            Err(error) => {
                return Err(MemoryError::Storage {
                    cause: map_io_cause(error.kind(), StorageCause::BackendUnavailable),
                    detail: error.to_string(),
                });
            }
        };
        Ok(Self { path, graph })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub const fn graph(&self) -> &InMemoryFactGraph {
        &self.graph
    }

    /// Mutates the underlying [`InMemoryFactGraph`] in place and flushes the JSON snapshot once.
    pub fn batch_mutate<R>(
        &mut self,
        f: impl FnOnce(&mut InMemoryFactGraph) -> R,
    ) -> Result<R, MemoryError> {
        let output = f(&mut self.graph);
        self.flush()?;
        Ok(output)
    }

    /// Writes the full graph snapshot via temp-file + fsync + atomic rename.
    pub fn flush(&self) -> Result<(), MemoryError> {
        let payload = self.graph.snapshot_json()?;
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|error| MemoryError::Storage {
                cause: map_io_cause(error.kind(), StorageCause::WriteFailed),
                detail: error.to_string(),
            })?;
        }

        let seq = TEMP_FILE_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let pid = std::process::id();
        let file_name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("story-memory.json");
        let temp_path = self
            .path
            .with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));

        let write_result = (|| -> std::io::Result<()> {
            let mut file = File::create(&temp_path)?;
            file.write_all(payload.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(error) = write_result {
            // Cleanup is best-effort; the original write error is returned.
            let _ = fs::remove_file(&temp_path);
            return Err(MemoryError::Storage {
                cause: map_io_cause(error.kind(), StorageCause::WriteFailed),
                detail: error.to_string(),
            });
        }

        if let Err(error) = fs::rename(&temp_path, &self.path) {
            // Cleanup is best-effort; the original rename error is returned.
            let _ = fs::remove_file(&temp_path);
            return Err(MemoryError::Storage {
                cause: map_io_cause(error.kind(), StorageCause::AtomicRenameFailed),
                detail: error.to_string(),
            });
        }

        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn map_io_cause(kind: std::io::ErrorKind, fallback: StorageCause) -> StorageCause {
    match kind {
        std::io::ErrorKind::NotFound => StorageCause::NotFound,
        std::io::ErrorKind::PermissionDenied => StorageCause::PermissionDenied,
        _ => fallback,
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl StoryMemoryStore for JsonStoryMemoryStore {
    fn apply_delta(&mut self, delta: FactDelta) -> Result<Option<FactId>, MemoryError> {
        let created = self.graph.apply_delta(delta)?;
        self.flush()?;
        Ok(created)
    }

    fn apply_deltas(&mut self, deltas: Vec<FactDelta>) -> Result<Vec<FactId>, MemoryError> {
        let created = self.graph.apply_deltas(deltas)?;
        self.flush()?;
        Ok(created)
    }

    fn retrieve_context(
        &self,
        query: &RetrievalQuery,
        config: &MemoryEngineConfig,
    ) -> Result<ContextPack, MemoryError> {
        Ok(retrieve_context(&self.graph, query, config))
    }

    fn active_facts_at(&self, world_min: u64) -> Result<Vec<CanonicalFact>, MemoryError> {
        Ok(self
            .graph
            .active_facts_at(world_min)
            .into_iter()
            .cloned()
            .collect())
    }

    fn entity(&self, id: &str) -> Result<Option<EntityCard>, MemoryError> {
        Ok(self.graph.entity(id).cloned())
    }

    fn resolve_entity_id(&self, name_or_id: &str) -> Result<Option<EntityId>, MemoryError> {
        Ok(self.graph.resolve_entity_id(name_or_id).map(str::to_owned))
    }

    fn entities_needing_dossier(&self, threshold: u32) -> Result<Vec<EntityId>, MemoryError> {
        Ok(self.graph.entities_needing_dossier(threshold))
    }

    fn upsert_dossier(&mut self, dossier: EntityDossier) -> Result<(), MemoryError> {
        self.graph.upsert_dossier(dossier);
        self.flush()
    }

    fn rewind_to_turn_seq(&mut self, max_seq: u64) -> Result<(), MemoryError> {
        self.graph.rewind_to_turn_seq(max_seq);
        self.flush()
    }

    fn snapshot_json(&self) -> Result<String, MemoryError> {
        self.graph.snapshot_json()
    }

    fn restore_snapshot_json(&mut self, json: &str) -> Result<(), MemoryError> {
        let restored = InMemoryFactGraph::from_snapshot_json(json)?;
        self.graph = restored;
        self.flush()
    }
}

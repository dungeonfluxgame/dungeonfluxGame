//! Core host-owned state, atomic sidecar persistence, error boundary, and hero snapshot contract
//! for Narrative Engine v2.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use df_knowledge::memory::{
    InMemoryFactGraph, JsonStoryMemoryStore, MemoryError, StoryMemoryStore,
};
use df_narrative::engine::{NarrativeEngineConfig, StoryRuntimeState};

use crate::atomic_file::write_atomically;

/// Atomic sidecar filename storing the bi-temporal fact/entity/history graph.
pub const STORY_MEMORY_FILE: &str = "story-memory.json";
/// Atomic sidecar filename storing [`StoryRuntimeState`] (charter, factions, Fronts, clocks).
pub const STORY_RUNTIME_V2_FILE: &str = "story-runtime-v2.json";

static NEXT_V2_OPERATION: AtomicU64 = AtomicU64::new(1);

/// Allocates the next monotonic operation ordinal shared across Narrative Engine v2 calls.
pub(super) fn next_v2_operation() -> u64 {
    NEXT_V2_OPERATION.fetch_add(1, Ordering::Relaxed)
}

/// Closed failure category for [`NarrativeV2Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NarrativeV2Cause {
    Io,
    Serialization,
    Deserialization,
    Memory,
    TextUnavailable,
    InvalidRoute,
    ValidationFailed,
}

/// Typed boundary error returned by Narrative Engine v2 host orchestration helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeV2Error {
    pub cause: NarrativeV2Cause,
    pub detail: String,
}

impl NarrativeV2Error {
    #[must_use]
    pub fn new(cause: NarrativeV2Cause, detail: impl Into<String>) -> Self {
        Self {
            cause,
            detail: detail.into(),
        }
    }
}

impl Display for NarrativeV2Error {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "narrative v2 error ({:?}): {}",
            self.cause, self.detail
        )
    }
}

impl std::error::Error for NarrativeV2Error {}

impl From<MemoryError> for NarrativeV2Error {
    fn from(error: MemoryError) -> Self {
        Self::new(NarrativeV2Cause::Memory, error.to_string())
    }
}

/// Complete hero sheet snapshot supplied to World Forge and Pass-1 context packs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HeroSnapshot {
    pub seat: u64,
    pub id: String,
    pub name: String,
    pub species: String,
    pub class: String,
    pub level: u8,
    pub hp: Option<u32>,
    pub max_hp: Option<u32>,
    pub armor_class: Option<i16>,
    pub ability_modifiers: BTreeMap<String, i8>,
    pub proficient_skills: Vec<String>,
    pub inventory: Vec<String>,
    pub coins_gp: Option<u32>,
    pub backstory: String,
    pub visual_condition: Option<String>,
}

/// Unified host-owned state for Narrative Engine v2: env-driven config, atomic JSON story memory,
/// and canonical [`StoryRuntimeState`].
#[derive(Debug)]
pub struct NarrativeV2State {
    pub config: NarrativeEngineConfig,
    pub memory: JsonStoryMemoryStore,
    pub runtime: StoryRuntimeState,
    players_dir: PathBuf,
}

impl NarrativeV2State {
    /// Loads existing `story-memory.json` and `story-runtime-v2.json` from `players_dir` (or
    /// initializes empty state), reading all `DF_NARRATIVE_*` and `DF_MEMORY_*` env vars.
    pub fn load_or_new(players_dir: impl Into<PathBuf>) -> Result<Self, NarrativeV2Error> {
        Self::load_or_new_with_config(players_dir, NarrativeEngineConfig::from_env())
    }

    /// Loads or initializes Narrative Engine v2 state using an explicit [`NarrativeEngineConfig`].
    pub fn load_or_new_with_config(
        players_dir: impl Into<PathBuf>,
        config: NarrativeEngineConfig,
    ) -> Result<Self, NarrativeV2Error> {
        let dir = players_dir.into();
        let memory = JsonStoryMemoryStore::open(dir.join(STORY_MEMORY_FILE))?;
        let runtime_path = dir.join(STORY_RUNTIME_V2_FILE);
        let runtime = match std::fs::read(&runtime_path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                NarrativeV2Error::new(NarrativeV2Cause::Deserialization, error.to_string())
            })?,
            Err(error) if error.kind() == ErrorKind::NotFound => StoryRuntimeState::default(),
            Err(error) => {
                return Err(NarrativeV2Error::new(
                    NarrativeV2Cause::Io,
                    error.to_string(),
                ));
            }
        };
        Ok(Self {
            config: config.sanitized(),
            memory,
            runtime,
            players_dir: dir,
        })
    }

    /// Creates an empty in-memory state bound to `players_dir` without failing on disk read errors.
    #[must_use]
    pub fn empty_in_dir(players_dir: impl Into<PathBuf>) -> Self {
        let dir = players_dir.into();
        let path = dir.join(STORY_MEMORY_FILE);
        let memory = JsonStoryMemoryStore::open(&path).unwrap_or_else(|_| {
            let scratch = std::env::temp_dir().join(format!(
                "df-story-memory-{}-{}.json",
                std::process::id(),
                next_v2_operation()
            ));
            // Fallback path is in the writable OS temp directory and does not exist yet.
            JsonStoryMemoryStore::open(scratch)
                .unwrap_or_else(|_| panic!("in-memory fallback store path should be creatable"))
        });
        Self {
            config: NarrativeEngineConfig::from_env(),
            memory,
            runtime: StoryRuntimeState::default(),
            players_dir: dir,
        }
    }

    /// Returns the directory holding `story-memory.json` and `story-runtime-v2.json`.
    #[must_use]
    pub fn players_dir(&self) -> &Path {
        &self.players_dir
    }

    /// Returns a read-only reference to the in-memory bi-temporal fact graph.
    #[must_use]
    pub fn graph(&self) -> &InMemoryFactGraph {
        self.memory.graph()
    }

    fn save_runtime(&self) -> Result<(), NarrativeV2Error> {
        let bytes = serde_json::to_vec_pretty(&self.runtime).map_err(|error| {
            NarrativeV2Error::new(NarrativeV2Cause::Serialization, error.to_string())
        })?;
        write_atomically(&self.players_dir, STORY_RUNTIME_V2_FILE, &bytes)
            .map_err(|error| NarrativeV2Error::new(NarrativeV2Cause::Io, error.to_string()))?;
        Ok(())
    }

    /// Atomically persists both `story-memory.json` and `story-runtime-v2.json`.
    pub fn save_all(&self) -> Result<(), NarrativeV2Error> {
        self.memory.flush()?;
        self.save_runtime()
    }

    /// Applies a pure mutation over `(&mut StoryRuntimeState, &mut InMemoryFactGraph)` and
    /// atomically persists both stores.
    pub fn with_graph_and_runtime_mut<R>(
        &mut self,
        mutate: impl FnOnce(&mut StoryRuntimeState, &mut InMemoryFactGraph) -> R,
    ) -> Result<R, NarrativeV2Error> {
        let runtime = &mut self.runtime;
        let output = self
            .memory
            .batch_mutate(|graph| mutate(runtime, graph))?;
        self.save_runtime()?;
        Ok(output)
    }

    /// Replaces the graph and runtime with a freshly seeded pair and persists both atomically.
    pub fn replace_state(
        &mut self,
        runtime: StoryRuntimeState,
        graph: InMemoryFactGraph,
    ) -> Result<(), NarrativeV2Error> {
        self.memory.batch_mutate(|slot| *slot = graph)?;
        self.runtime = runtime;
        self.save_runtime()
    }

    /// Rewinds `story-memory.json` to `max_seq`, updates `runtime.current_turn`, and persists.
    pub fn rewind_to_turn_seq(&mut self, max_seq: u64) -> Result<(), NarrativeV2Error> {
        self.memory.rewind_to_turn_seq(max_seq)?;
        let capped = u32::try_from(max_seq).unwrap_or(u32::MAX);
        if self.runtime.current_turn > capped {
            self.runtime.current_turn = capped;
        }
        self.save_runtime()
    }

    /// Removes `story-memory.json` and `story-runtime-v2.json` from `players_dir`.
    pub fn clear_files(players_dir: &Path) {
        for file_name in [STORY_MEMORY_FILE, STORY_RUNTIME_V2_FILE] {
            let path = players_dir.join(file_name);
            // Best-effort cleanup on adventure reset; missing files are expected.
            let _ = std::fs::remove_file(path);
        }
    }
}

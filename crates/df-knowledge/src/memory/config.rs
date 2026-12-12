//! Configuration and safe environment parsing for the bi-temporal memory and retrieval engine.
//!
//! All numeric parameters are clamped into safe bounds on parse so malformed or extreme
//! environment values never panic or disable retrieval budgets.

use serde::{Deserialize, Serialize};

pub const MAX_PROMPT_FACTS_VARIABLE: &str = "DF_MEMORY_MAX_PROMPT_FACTS";
pub const MAX_NPC_FACTS_VARIABLE: &str = "DF_MEMORY_MAX_NPC_FACTS";
pub const MAX_HISTORY_FACTS_VARIABLE: &str = "DF_MEMORY_MAX_HISTORY_FACTS";
pub const MAX_ROOM_BEATS_VARIABLE: &str = "DF_MEMORY_MAX_ROOM_BEATS";
pub const DOSSIER_THRESHOLD_VARIABLE: &str = "DF_MEMORY_DOSSIER_THRESHOLD";
pub const BM25_WEIGHT_VARIABLE: &str = "DF_MEMORY_BM25_WEIGHT";
pub const VECTOR_WEIGHT_VARIABLE: &str = "DF_MEMORY_VECTOR_WEIGHT";
pub const ENTITY_WEIGHT_VARIABLE: &str = "DF_MEMORY_ENTITY_WEIGHT";
pub const SALIENCE_WEIGHT_VARIABLE: &str = "DF_MEMORY_SALIENCE_WEIGHT";
pub const RECENCY_WEIGHT_VARIABLE: &str = "DF_MEMORY_RECENCY_WEIGHT";
pub const MAX_CONTEXT_CHARS_VARIABLE: &str = "DF_MEMORY_MAX_CONTEXT_CHARS";
pub const EMBEDDINGS_ENABLED_VARIABLE: &str = "DF_MEMORY_EMBEDDINGS_ENABLED";
pub const BACKEND_VARIABLE: &str = "DF_MEMORY_BACKEND";

pub const MINIMUM_PROMPT_FACTS: usize = 1;
pub const MAXIMUM_PROMPT_FACTS: usize = 256;
pub const MINIMUM_NPC_FACTS: usize = 1;
pub const MAXIMUM_NPC_FACTS: usize = 128;
pub const MAXIMUM_HISTORY_FACTS: usize = 64;
pub const MAXIMUM_ROOM_BEATS: usize = 128;
pub const MINIMUM_DOSSIER_THRESHOLD: u32 = 1;
pub const MAXIMUM_DOSSIER_THRESHOLD: u32 = 500;
pub const MINIMUM_WEIGHT: f32 = 0.0;
pub const MAXIMUM_WEIGHT: f32 = 10.0;
pub const MINIMUM_CONTEXT_CHARS: usize = 512;
pub const MAXIMUM_CONTEXT_CHARS: usize = 200_000;

/// Configured storage backend selected for a runtime environment.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum MemoryBackend {
    #[default]
    Json,
    InMemory,
    Postgres,
}

impl MemoryBackend {
    pub const ALL: [Self; 3] = [Self::Json, Self::InMemory, Self::Postgres];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::InMemory => "in_memory",
            Self::Postgres => "postgres",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "in_memory" | "in-memory" | "memory" => Some(Self::InMemory),
            "postgres" | "postgresql" | "pg" => Some(Self::Postgres),
            _ => None,
        }
    }
}

/// Tunable retrieval budgets, hybrid scoring weights, and backend selection for story memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryEngineConfig {
    pub max_prompt_facts: usize,
    pub max_npc_facts: usize,
    pub max_history_facts: usize,
    pub max_room_beats: usize,
    pub dossier_threshold: u32,
    pub bm25_weight: f32,
    pub vector_weight: f32,
    pub entity_weight: f32,
    pub salience_weight: f32,
    pub recency_weight: f32,
    pub max_context_chars: usize,
    pub embeddings_enabled: bool,
    pub backend: MemoryBackend,
}

impl Default for MemoryEngineConfig {
    fn default() -> Self {
        Self {
            max_prompt_facts: 24,
            max_npc_facts: 16,
            max_history_facts: 6,
            max_room_beats: 16,
            dossier_threshold: 12,
            bm25_weight: 0.45,
            vector_weight: 0.35,
            entity_weight: 0.25,
            salience_weight: 0.15,
            recency_weight: 0.15,
            max_context_chars: 12_000,
            embeddings_enabled: false,
            backend: MemoryBackend::Json,
        }
    }
}

impl MemoryEngineConfig {
    /// Reads documented `DF_MEMORY_*` environment variables, clamping or falling back safely.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Parses configuration from a caller-supplied key lookup without mutating process env.
    #[must_use]
    pub fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let defaults = Self::default();
        Self {
            max_prompt_facts: parse_usize_clamped(
                lookup(MAX_PROMPT_FACTS_VARIABLE).as_deref(),
                defaults.max_prompt_facts,
                MINIMUM_PROMPT_FACTS,
                MAXIMUM_PROMPT_FACTS,
            ),
            max_npc_facts: parse_usize_clamped(
                lookup(MAX_NPC_FACTS_VARIABLE).as_deref(),
                defaults.max_npc_facts,
                MINIMUM_NPC_FACTS,
                MAXIMUM_NPC_FACTS,
            ),
            max_history_facts: parse_usize_clamped(
                lookup(MAX_HISTORY_FACTS_VARIABLE).as_deref(),
                defaults.max_history_facts,
                0,
                MAXIMUM_HISTORY_FACTS,
            ),
            max_room_beats: parse_usize_clamped(
                lookup(MAX_ROOM_BEATS_VARIABLE).as_deref(),
                defaults.max_room_beats,
                0,
                MAXIMUM_ROOM_BEATS,
            ),
            dossier_threshold: parse_u32_clamped(
                lookup(DOSSIER_THRESHOLD_VARIABLE).as_deref(),
                defaults.dossier_threshold,
                MINIMUM_DOSSIER_THRESHOLD,
                MAXIMUM_DOSSIER_THRESHOLD,
            ),
            bm25_weight: parse_f32_clamped(
                lookup(BM25_WEIGHT_VARIABLE).as_deref(),
                defaults.bm25_weight,
                MINIMUM_WEIGHT,
                MAXIMUM_WEIGHT,
            ),
            vector_weight: parse_f32_clamped(
                lookup(VECTOR_WEIGHT_VARIABLE).as_deref(),
                defaults.vector_weight,
                MINIMUM_WEIGHT,
                MAXIMUM_WEIGHT,
            ),
            entity_weight: parse_f32_clamped(
                lookup(ENTITY_WEIGHT_VARIABLE).as_deref(),
                defaults.entity_weight,
                MINIMUM_WEIGHT,
                MAXIMUM_WEIGHT,
            ),
            salience_weight: parse_f32_clamped(
                lookup(SALIENCE_WEIGHT_VARIABLE).as_deref(),
                defaults.salience_weight,
                MINIMUM_WEIGHT,
                MAXIMUM_WEIGHT,
            ),
            recency_weight: parse_f32_clamped(
                lookup(RECENCY_WEIGHT_VARIABLE).as_deref(),
                defaults.recency_weight,
                MINIMUM_WEIGHT,
                MAXIMUM_WEIGHT,
            ),
            max_context_chars: parse_usize_clamped(
                lookup(MAX_CONTEXT_CHARS_VARIABLE).as_deref(),
                defaults.max_context_chars,
                MINIMUM_CONTEXT_CHARS,
                MAXIMUM_CONTEXT_CHARS,
            ),
            embeddings_enabled: parse_bool_default(
                lookup(EMBEDDINGS_ENABLED_VARIABLE).as_deref(),
                defaults.embeddings_enabled,
            ),
            backend: lookup(BACKEND_VARIABLE)
                .as_deref()
                .and_then(MemoryBackend::from_key)
                .unwrap_or(defaults.backend),
        }
    }

    /// Returns a clamped copy enforcing all invariants even when constructed programmatically.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let defaults = Self::default();
        Self {
            max_prompt_facts: self
                .max_prompt_facts
                .clamp(MINIMUM_PROMPT_FACTS, MAXIMUM_PROMPT_FACTS),
            max_npc_facts: self
                .max_npc_facts
                .clamp(MINIMUM_NPC_FACTS, MAXIMUM_NPC_FACTS),
            max_history_facts: self.max_history_facts.min(MAXIMUM_HISTORY_FACTS),
            max_room_beats: self.max_room_beats.min(MAXIMUM_ROOM_BEATS),
            dossier_threshold: self
                .dossier_threshold
                .clamp(MINIMUM_DOSSIER_THRESHOLD, MAXIMUM_DOSSIER_THRESHOLD),
            bm25_weight: sanitize_weight(self.bm25_weight, defaults.bm25_weight),
            vector_weight: sanitize_weight(self.vector_weight, defaults.vector_weight),
            entity_weight: sanitize_weight(self.entity_weight, defaults.entity_weight),
            salience_weight: sanitize_weight(self.salience_weight, defaults.salience_weight),
            recency_weight: sanitize_weight(self.recency_weight, defaults.recency_weight),
            max_context_chars: self
                .max_context_chars
                .clamp(MINIMUM_CONTEXT_CHARS, MAXIMUM_CONTEXT_CHARS),
            embeddings_enabled: self.embeddings_enabled,
            backend: self.backend,
        }
    }
}

fn sanitize_weight(value: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MINIMUM_WEIGHT, MAXIMUM_WEIGHT)
    } else {
        default
    }
}

fn parse_usize_clamped(raw: Option<&str>, default: usize, min: usize, max: usize) -> usize {
    raw.and_then(|value| value.trim().parse::<usize>().ok())
        .map_or(default, |parsed| parsed.clamp(min, max))
}

fn parse_u32_clamped(raw: Option<&str>, default: u32, min: u32, max: u32) -> u32 {
    raw.and_then(|value| value.trim().parse::<u32>().ok())
        .map_or(default, |parsed| parsed.clamp(min, max))
}

fn parse_f32_clamped(raw: Option<&str>, default: f32, min: f32, max: f32) -> f32 {
    raw.and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|parsed| parsed.is_finite())
        .map_or(default, |parsed| parsed.clamp(min, max))
}

fn parse_bool_default(raw: Option<&str>, default: bool) -> bool {
    let Some(value) = raw else {
        return default;
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

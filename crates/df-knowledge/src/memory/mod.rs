//! Unified bi-temporal fact, entity, world-history, and epistemic memory core.
//!
//! Owns canonical entity cards, append-only bi-temporal facts with supersession lineage,
//! subjective NPC beliefs, witness-scoped room beats, rolling entity dossiers, swappable storage
//! and embedding ports, and strict audience-before-ranking hybrid retrieval.

pub mod config;
pub mod index;
pub mod retrieval;
pub mod store;
pub mod types;

#[cfg(test)]
mod tests;

pub use config::{MemoryBackend, MemoryEngineConfig};
pub use index::InMemoryFactGraph;
pub use retrieval::{ContextPack, RetrievalQuery, RetrievalTier, ScoredFact, retrieve_context};
#[cfg(not(target_arch = "wasm32"))]
pub use store::JsonStoryMemoryStore;
pub use store::{
    AsyncStoryMemoryStore, EmbeddingPort, FakeEmbeddingProvider, MemoryError, MemoryFuture,
    NoopEmbeddingProvider, StorageCause, StoryMemoryStore, SyncStoreAsyncAdapter,
};
pub use types::{
    Attitude, BeliefConfidence, BeliefSource, CanonicalFact, CharacterBackstoryProfile,
    EmotionalState, EmotionalTone, EntityCard, EntityDossier, EntityId, EntityKind, EntityStatus,
    FactDelta, FactId, FactKind, FactStatus, FactVisibility, MemoryAudience, NewFact, NpcBelief,
    VoiceProfile, WitnessedBeat, WorldHistoryEntry, compute_digest_set_hash, compute_fact_digest,
    contains_entity_id, normalize_entity_id,
};

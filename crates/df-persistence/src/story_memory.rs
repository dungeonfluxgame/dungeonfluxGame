//! The PostgreSQL side of the story memory (STORY-MEM): an append-only event table in the run's
//! own database, its full-text and pgvector indexes, the recall record and the entity dossier
//! cache. This module stores and searches; it decides nothing about meaning, ranking policy or
//! who may hear what beyond filtering rows by the audience it is handed. The engine in the
//! gameplay crate owns capture, embedding, recall, consistency and the dev surface.
//!
//! Every read takes a [`Scope`] whose audience filter is part of the SQL, applied before any
//! ranking or nearest-neighbour selection, so a private row can never be ranked into a public
//! result. The engine rechecks the audience on the rows it gets back.
//!
//! The schema is `df_story` (migrations 0003 and 0004). 0003 is core and always applies; 0004
//! needs the pgvector extension and its failure only disables the semantic half.

mod adapter;
mod bitemporal;
mod mutations;
mod projections;
mod queries;
mod sql;
mod store;
mod types;

#[cfg(test)]
mod tests;

const CORE_MIGRATION: &str = include_str!("../migrations/0003_story_memory.sql");
const BITEMPORAL_MIGRATION: &str = include_str!("../migrations/0096_story_memory_bitemporal.sql");
const VECTOR_MIGRATION: &str = include_str!("../migrations/0004_story_memory_vector.sql");

pub use adapter::PostgresStoryMemoryAdapter;
pub use store::{StoryMemoryDb, ensure_story_memory};
pub use types::{
    Audience, Counts, DossierRow, EMBEDDING_DIMENSIONS, ERASED_TEXT, Entities, EventKind, Inserted,
    MAXIMUM_BODY_CHARACTERS, MAXIMUM_ENTITIES_PER_KIND, MAXIMUM_QUERY_EVENTS, NewEvent,
    PendingEmbedding, RecallRecord, Relevance, Removed, Scope, Scored, Status, StoredEvent,
    StoryMemoryError, VectorState, Visibility, vector_literal,
};

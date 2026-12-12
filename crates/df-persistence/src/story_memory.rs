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
use std::collections::HashSet;
use std::fmt::{self, Write as _};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::{
    sync::{Mutex, RwLock},
    task::JoinHandle,
    time::timeout,
};
use tokio_postgres::{Client, Config, NoTls, Row, types::ToSql};

use df_knowledge::memory::{
    AsyncStoryMemoryStore, CanonicalFact, ContextPack, EntityCard, EntityDossier, EntityId,
    FactDelta, FactId, FactKind, FactStatus, FactVisibility, InMemoryFactGraph, MemoryAudience,
    MemoryEngineConfig, MemoryError, MemoryFuture, NewFact, RetrievalQuery, StorageCause,
    compute_fact_digest, normalize_entity_id, retrieve_context,
};

/// The width of every stored embedding (OpenAI `text-embedding-3-small`).
pub const EMBEDDING_DIMENSIONS: usize = 1536;
/// The longest stored event text, in characters.
pub const MAXIMUM_BODY_CHARACTERS: usize = 2000;
/// The most rows any one read returns (the policy's per-query event bound).
pub const MAXIMUM_QUERY_EVENTS: usize = 64;
/// The most entity ids of one kind an event carries.
pub const MAXIMUM_ENTITIES_PER_KIND: usize = 16;

const OPERATION_DEADLINE: Duration = Duration::from_secs(8);
const CONNECT_DEADLINE: Duration = Duration::from_secs(5);
const CORE_MIGRATION: &str = include_str!("../migrations/0003_story_memory.sql");
const BITEMPORAL_MIGRATION: &str = include_str!("../migrations/0096_story_memory_bitemporal.sql");
const VECTOR_MIGRATION: &str = include_str!("../migrations/0004_story_memory_vector.sql");
const DEFAULT_EMBEDDING_MODEL: &str = "text-embedding-3-small";
const FACT_SOURCE: &str = "canonical_fact";
const PRIVATE_TO_DM_ONLY: &str = "__dm_only__";
const PRIVATE_TO_WITNESSED: &str = "__witnessed__";
const PRIVATE_TO_MULTI: &str = "__private__";
const MAXIMUM_WITNESS_ENTITY_IDS: usize = 64;
/// Placeholder text of an erased event: its words are gone, its place in the record is not.
pub const ERASED_TEXT: &str = "[erased]";

/// What kind of happening an event records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EventKind {
    HeroSpeech,
    NpcSpeech,
    Narration,
    ActionRuling,
    CheckRoll,
    CombatOutcome,
    SceneChange,
    CanonFact,
    GrievanceAttitude,
    PromiseThread,
    Transaction,
}

impl EventKind {
    pub const ALL: [Self; 11] = [
        Self::HeroSpeech,
        Self::NpcSpeech,
        Self::Narration,
        Self::ActionRuling,
        Self::CheckRoll,
        Self::CombatOutcome,
        Self::SceneChange,
        Self::CanonFact,
        Self::GrievanceAttitude,
        Self::PromiseThread,
        Self::Transaction,
    ];

    /// The closed label stored in the table (and typed at the dev CLI).
    pub const fn label(self) -> &'static str {
        match self {
            Self::HeroSpeech => "hero_speech",
            Self::NpcSpeech => "npc_speech",
            Self::Narration => "narration",
            Self::ActionRuling => "action_ruling",
            Self::CheckRoll => "check_roll",
            Self::CombatOutcome => "combat_outcome",
            Self::SceneChange => "scene_change",
            Self::CanonFact => "canon_fact",
            Self::GrievanceAttitude => "grievance_attitude",
            Self::PromiseThread => "promise_thread",
            Self::Transaction => "transaction",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.label() == label)
    }
}

/// Who may be told an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Visibility {
    /// Said or done at the table; any line may repeat it.
    Public,
    /// Known to the heroes as a party, not shown on the public table.
    Party,
    /// A clue for one hero ([`NewEvent::private_to`]); never recalled into a public line.
    Private,
}

impl Visibility {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Party => "party",
            Self::Private => "private",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "public" => Some(Self::Public),
            "party" => Some(Self::Party),
            "private" => Some(Self::Private),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Active,
    Superseded,
}

impl Status {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
        }
    }
}

/// The audience a recall serves. It is part of every query.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Audience {
    /// A line the whole table sees: public events only.
    Public,
    /// The heroes together: public and party events.
    Party,
    /// One hero's private view: public, party and that hero's own private clues.
    Member(String),
}

impl Audience {
    /// Whether an event with this visibility (and private recipient) may be told to this audience.
    pub fn allows(&self, visibility: Visibility, private_to: Option<&str>) -> bool {
        match (self, visibility) {
            (_, Visibility::Public) => true,
            (Self::Public, _) => false,
            (_, Visibility::Party) => true,
            (Self::Party, Visibility::Private) => false,
            (Self::Member(hero), Visibility::Private) => private_to == Some(hero.as_str()),
        }
    }

    fn sql_parts(&self) -> (bool, Option<String>) {
        match self {
            Self::Public => (false, None),
            Self::Party => (true, None),
            Self::Member(hero) => (true, Some(hero.clone())),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Public => "public".to_owned(),
            Self::Party => "party".to_owned(),
            Self::Member(hero) => format!("member:{hero}"),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "public" => Some(Self::Public),
            "party" => Some(Self::Party),
            other => other
                .strip_prefix("member:")
                .filter(|hero| !hero.is_empty())
                .map(|hero| Self::Member(hero.to_owned())),
        }
    }

    /// The audience a cached dossier is kept for: private clues never enter a shared summary.
    pub fn dossier_tier(&self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Party | Self::Member(_) => "party",
        }
    }
}

/// The entity ids an event involves, by kind. The ids are the game's own stable ids (the NPC id,
/// the hero's name, the place key, the item id); there is no frozen EntityId binding yet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Entities {
    pub npc: Vec<String>,
    pub hero: Vec<String>,
    pub place: Vec<String>,
    pub item: Vec<String>,
}

impl Entities {
    /// Every id, kinds together.
    pub fn all(&self) -> Vec<&str> {
        self.npc
            .iter()
            .chain(&self.hero)
            .chain(&self.place)
            .chain(&self.item)
            .map(String::as_str)
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.npc.is_empty() && self.hero.is_empty() && self.place.is_empty() && self.item.is_empty()
    }

    /// Trimmed, lowercase, de-duplicated, bounded ids.
    #[must_use]
    pub fn normalised(self) -> Self {
        normalised_entities(&self)
    }
}

fn clean_entity_ids(ids: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(ids.len().min(MAXIMUM_ENTITIES_PER_KIND));
    for id in ids {
        if out.len() >= MAXIMUM_ENTITIES_PER_KIND {
            break;
        }
        let trimmed = id.trim();
        if trimmed.is_empty() {
            continue;
        }
        let id: String = trimmed.to_lowercase().chars().take(128).collect();
        if !id.is_empty() && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn normalised_entities(entities: &Entities) -> Entities {
    Entities {
        npc: clean_entity_ids(&entities.npc),
        hero: clean_entity_ids(&entities.hero),
        place: clean_entity_ids(&entities.place),
        item: clean_entity_ids(&entities.item),
    }
}

/// One event to append.
#[derive(Debug, Clone)]
pub struct NewEvent {
    pub run_id: String,
    /// The source event's identity. A second write with the same key (a replay, a restart) is
    /// recognised and adds nothing.
    pub natural_key: String,
    /// Which capture path made it (`table_log`, `canon`, `social`, `journal`, ...).
    pub source: String,
    /// The source's own lifetime marker and position, when it has one (a table log sequence).
    pub source_epoch: Option<String>,
    pub source_seq: Option<i64>,
    /// The committed game revision the event belongs to, when the source knows it.
    pub game_revision: Option<i64>,
    pub kind: EventKind,
    pub visibility: Visibility,
    /// Required exactly when the visibility is private.
    pub private_to: Option<String>,
    pub text: String,
    pub scene: Option<String>,
    pub entities: Entities,
    /// A canonical source can write this event again.
    pub rebuildable: bool,
    /// The older event this one replaces (belief-level events only; the engine decides).
    pub supersedes: Option<i64>,
}

/// What an insert found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inserted {
    pub event_id: i64,
    /// False when the natural key was already stored.
    pub created: bool,
}

/// One stored event as read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEvent {
    pub event_id: i64,
    pub run_id: String,
    pub natural_key: String,
    pub source: String,
    pub game_revision: Option<i64>,
    pub created_ms: i64,
    pub kind: EventKind,
    pub visibility: Visibility,
    pub private_to: Option<String>,
    pub text: String,
    pub scene: Option<String>,
    pub entities: Entities,
    pub rebuildable: bool,
    pub status: Status,
    pub supersedes_id: Option<i64>,
    pub superseded_by: Option<i64>,
    pub retired_reason: Option<String>,
    pub embedding_model: Option<String>,
    pub embedded: bool,
}

impl StoredEvent {
    pub fn erased(&self) -> bool {
        self.retired_reason.as_deref() == Some("erased")
    }
}

/// What a read may see.
#[derive(Debug, Clone)]
pub struct Scope {
    pub run_id: String,
    pub audience: Audience,
    pub include_superseded: bool,
    /// Only these kinds; empty means every kind.
    pub kinds: Vec<EventKind>,
}

impl Scope {
    pub fn active(run_id: &str, audience: Audience) -> Self {
        Self {
            run_id: run_id.to_owned(),
            audience,
            include_superseded: false,
            kinds: Vec::new(),
        }
    }
}

/// Narrows a selection to what bears on the named things. An empty relevance selects everything.
#[derive(Debug, Clone, Default)]
pub struct Relevance {
    pub entities: Vec<String>,
    pub scene: Option<String>,
    /// Also select events that name no entity at all (a party-wide promise).
    pub unattached: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scored {
    pub event_id: i64,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEmbedding {
    pub event_id: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Counts {
    /// `(kind label, active, superseded)`.
    pub by_kind: Vec<(String, i64, i64)>,
    pub total: i64,
    pub rebuildable: i64,
    pub embedded: i64,
    /// Events with no vector for the current model.
    pub backlog: i64,
    /// `(model, events)`.
    pub models: Vec<(String, i64)>,
    pub recalls: i64,
    pub dossiers: i64,
}

/// One recall, as recorded for replay.
#[derive(Debug, Clone, PartialEq)]
pub struct RecallRecord {
    pub run_id: String,
    pub purpose: String,
    pub scene: Option<String>,
    pub speaker: Option<String>,
    pub addressee: Option<String>,
    pub audience: String,
    pub query_text: String,
    pub mode: String,
    pub embedding_model: Option<String>,
    pub query_vector_digest: Option<String>,
    pub pinned_ids: Vec<i64>,
    pub related_ids: Vec<i64>,
    pub scores: Vec<f64>,
    pub pack_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DossierRow {
    pub entity_id: String,
    pub audience: String,
    pub event_set_hash: String,
    pub covered_ids: Vec<i64>,
    pub summary: String,
    pub writer: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Removed {
    pub events: u64,
    pub recalls: u64,
    pub dossiers: u64,
}

#[derive(Debug)]
pub enum StoryMemoryError {
    Connect(String),
    Timeout,
    Invalid(&'static str),
    Database(String),
}

impl fmt::Display for StoryMemoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(reason) => {
                write!(formatter, "story memory database unavailable: {reason}")
            }
            Self::Timeout => formatter.write_str("story memory database deadline expired"),
            Self::Invalid(reason) => write!(formatter, "story memory input refused: {reason}"),
            Self::Database(reason) => write!(formatter, "story memory database error: {reason}"),
        }
    }
}

impl std::error::Error for StoryMemoryError {}

fn database(error: tokio_postgres::Error) -> StoryMemoryError {
    StoryMemoryError::Database(
        error
            .as_db_error()
            .map_or_else(|| error.to_string(), |db| db.message().to_owned()),
    )
}

/// Whether the semantic half of the schema exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VectorState {
    Ready,
    /// pgvector is not usable here; the reason is the database's own message.
    Unavailable(String),
}

/// Applies migrations 0003, 0084 (bi-temporal), and 0004 (idempotent, serialised by an advisory
/// lock). 0003 or 0084 failing is an error; 0004 failing is reported as [`VectorState::Unavailable`].
pub async fn ensure_story_memory(client: &mut Client) -> Result<VectorState, StoryMemoryError> {
    {
        let transaction = client.transaction().await.map_err(database)?;
        transaction
            .batch_execute("SELECT pg_advisory_xact_lock(7283410001)")
            .await
            .map_err(database)?;
        transaction
            .batch_execute(CORE_MIGRATION)
            .await
            .map_err(database)?;
        transaction
            .batch_execute(BITEMPORAL_MIGRATION)
            .await
            .map_err(database)?;
        transaction.commit().await.map_err(database)?;
    }
    let attempt = async {
        let transaction = client.transaction().await?;
        transaction
            .batch_execute("SELECT pg_advisory_xact_lock(7283410001)")
            .await?;
        transaction.batch_execute(VECTOR_MIGRATION).await?;
        transaction.commit().await
    }
    .await;
    Ok(match attempt {
        Ok(()) => VectorState::Ready,
        Err(error) => VectorState::Unavailable(
            error
                .as_db_error()
                .map_or_else(|| error.to_string(), |db| db.message().to_owned()),
        ),
    })
}

/// pgvector's text form of a vector.
pub fn vector_literal(vector: &[f32]) -> Result<String, StoryMemoryError> {
    if vector.len() != EMBEDDING_DIMENSIONS || vector.iter().any(|value| !value.is_finite()) {
        return Err(StoryMemoryError::Invalid("embedding width or value"));
    }
    let mut text = String::with_capacity(vector.len() * 10 + 2);
    text.push('[');
    for (index, value) in vector.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        let _ = write!(text, "{value}");
    }
    text.push(']');
    Ok(text)
}

struct Slot {
    client: Option<Client>,
    driver: Option<JoinHandle<()>>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(driver) = self.driver.take() {
            driver.abort();
        }
    }
}

/// The story memory's connection to the run's database. One connection, used one operation at a
/// time; it reconnects when the server dropped it.
pub struct StoryMemoryDb {
    config: Config,
    slot: Mutex<Slot>,
    vector: bool,
    vector_reason: Option<String>,
}

#[derive(Default)]
struct Params {
    values: Vec<Box<dyn ToSql + Sync + Send>>,
}

impl Params {
    fn add<T: ToSql + Sync + Send + 'static>(&mut self, value: T) -> String {
        self.values.push(Box::new(value));
        format!("${}", self.values.len())
    }

    fn refs(&self) -> Vec<&(dyn ToSql + Sync)> {
        self.values
            .iter()
            .map(|value| &**value as &(dyn ToSql + Sync))
            .collect()
    }
}

fn event_columns(vector: bool) -> &'static str {
    if vector {
        "event_id, run_id, natural_key, source, game_revision, \
         (extract(epoch FROM created_at) * 1000)::bigint AS created_ms, kind, visibility, \
         private_to, body, scene, npc_ids, hero_ids, place_ids, item_ids, rebuildable, status, \
         supersedes_id, superseded_by, retired_reason, \
         embedding_model, (embedding IS NOT NULL) AS embedded"
    } else {
        "event_id, run_id, natural_key, source, game_revision, \
         (extract(epoch FROM created_at) * 1000)::bigint AS created_ms, kind, visibility, \
         private_to, body, scene, npc_ids, hero_ids, place_ids, item_ids, rebuildable, status, \
         supersedes_id, superseded_by, retired_reason, \
         NULL::text AS embedding_model, false AS embedded"
    }
}

fn event_from_row(row: &Row) -> Result<StoredEvent, StoryMemoryError> {
    let invalid_stored_row = |_| StoryMemoryError::Invalid("stored event shape");
    let kind: &str = row.try_get("kind").map_err(invalid_stored_row)?;
    let visibility: &str = row.try_get("visibility").map_err(invalid_stored_row)?;
    let status: &str = row.try_get("status").map_err(invalid_stored_row)?;
    Ok(StoredEvent {
        event_id: row.try_get("event_id").map_err(invalid_stored_row)?,
        run_id: row.try_get("run_id").map_err(invalid_stored_row)?,
        natural_key: row.try_get("natural_key").map_err(invalid_stored_row)?,
        source: row.try_get("source").map_err(invalid_stored_row)?,
        game_revision: row.try_get("game_revision").map_err(invalid_stored_row)?,
        created_ms: row.try_get("created_ms").map_err(invalid_stored_row)?,
        kind: EventKind::parse(kind).ok_or(StoryMemoryError::Invalid("stored kind"))?,
        visibility: Visibility::parse(visibility)
            .ok_or(StoryMemoryError::Invalid("stored visibility"))?,
        private_to: row.try_get("private_to").map_err(invalid_stored_row)?,
        text: row.try_get("body").map_err(invalid_stored_row)?,
        scene: row.try_get("scene").map_err(invalid_stored_row)?,
        entities: Entities {
            npc: row.try_get("npc_ids").map_err(invalid_stored_row)?,
            hero: row.try_get("hero_ids").map_err(invalid_stored_row)?,
            place: row.try_get("place_ids").map_err(invalid_stored_row)?,
            item: row.try_get("item_ids").map_err(invalid_stored_row)?,
        },
        rebuildable: row.try_get("rebuildable").map_err(invalid_stored_row)?,
        status: if status == "active" {
            Status::Active
        } else {
            Status::Superseded
        },
        supersedes_id: row.try_get("supersedes_id").map_err(invalid_stored_row)?,
        superseded_by: row.try_get("superseded_by").map_err(invalid_stored_row)?,
        retired_reason: row.try_get("retired_reason").map_err(invalid_stored_row)?,
        embedding_model: row.try_get("embedding_model").map_err(invalid_stored_row)?,
        embedded: row.try_get("embedded").map_err(invalid_stored_row)?,
    })
}

/// The WHERE clause every audience-bound read shares: the run, the audience, the status, the kinds.
fn scope_clause(scope: &Scope, params: &mut Params) -> String {
    let (party, member) = scope.audience.sql_parts();
    let run_id_parameter = params.add(scope.run_id.clone());
    let party_visible_parameter = params.add(party);
    let member_id_parameter = params.add(member);
    let include_superseded_parameter = params.add(scope.include_superseded);
    let mut clause = format!(
        "run_id = {run_id_parameter} AND (visibility = 'public' \
         OR (visibility = 'party' AND {party_visible_parameter}::boolean) \
         OR (visibility = 'private' AND private_to = {member_id_parameter}::text)) \
         AND ({include_superseded_parameter}::boolean OR status = 'active')"
    );
    if !scope.kinds.is_empty() {
        let kinds: Vec<&'static str> = scope.kinds.iter().map(|kind| kind.label()).collect();
        let _ = write!(clause, " AND kind = ANY({}::text[])", params.add(kinds));
    }
    clause
}

fn relevance_clause(relevance: &Relevance, params: &mut Params) -> Option<String> {
    let mut parts = Vec::new();
    if !relevance.entities.is_empty() {
        parts.push(format!(
            "entity_ids && {}::text[]",
            params.add(relevance.entities.clone())
        ));
    }
    if let Some(scene) = &relevance.scene {
        parts.push(format!("scene = {}::text", params.add(scene.clone())));
    }
    if relevance.unattached {
        parts.push("cardinality(entity_ids) = 0".to_owned());
    }
    (!parts.is_empty()).then(|| format!("({})", parts.join(" OR ")))
}

fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit.clamp(1, MAXIMUM_QUERY_EVENTS)).unwrap_or(64)
}

/// The words of a query as an OR search (`websearch_to_tsquery` syntax). Only letters and digits
/// survive, so a quote, a dash or an operator in player text cannot change the query's shape.
fn or_query(text: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if words.len() >= 48 {
            break;
        }
        if word.is_empty() {
            continue;
        }
        let word = word.to_lowercase();
        if word.chars().count() >= 2 && !words.contains(&word) {
            words.push(word);
        }
    }
    words.join(" or ")
}

impl StoryMemoryDb {
    /// Connects, applies the migrations and reports whether the semantic half is available.
    pub async fn connect(config: &Config) -> Result<Self, StoryMemoryError> {
        let mut slot = Self::open(config).await?;
        let state = ensure_story_memory(
            slot.client
                .as_mut()
                .ok_or(StoryMemoryError::Connect("no client".to_owned()))?,
        )
        .await?;
        let (vector, vector_reason) = match state {
            VectorState::Ready => (true, None),
            VectorState::Unavailable(reason) => (false, Some(reason)),
        };
        Ok(Self {
            config: config.clone(),
            slot: Mutex::new(slot),
            vector,
            vector_reason,
        })
    }

    /// Re-applies the idempotent core (`0003`), bi-temporal (`0084`), and optional pgvector
    /// (`0004`) story-memory migrations on the current connection.
    pub async fn migrate(&self) -> Result<VectorState, StoryMemoryError> {
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            ensure_story_memory(client).await
        })
        .await
    }

    async fn open(config: &Config) -> Result<Slot, StoryMemoryError> {
        let (client, connection) = timeout(CONNECT_DEADLINE, config.connect(NoTls))
            .await
            .map_err(|_| StoryMemoryError::Timeout)?
            .map_err(|error| StoryMemoryError::Connect(error.to_string()))?;
        let driver = tokio::spawn(async move {
            let _ended = connection.await;
        });
        client
            .batch_execute("SET statement_timeout = '6s'")
            .await
            .map_err(database)?;
        Ok(Slot {
            client: Some(client),
            driver: Some(driver),
        })
    }

    pub fn vector_enabled(&self) -> bool {
        self.vector
    }

    /// Why the semantic half is off, when it is.
    pub fn vector_reason(&self) -> Option<&str> {
        self.vector_reason.as_deref()
    }

    async fn bounded<T>(
        &self,
        work: impl std::future::Future<Output = Result<T, StoryMemoryError>>,
    ) -> Result<T, StoryMemoryError> {
        timeout(OPERATION_DEADLINE, work)
            .await
            .unwrap_or(Err(StoryMemoryError::Timeout))
    }

    async fn lock(&self) -> Result<tokio::sync::MutexGuard<'_, Slot>, StoryMemoryError> {
        let mut slot = self.slot.lock().await;
        if slot.client.as_ref().is_none_or(Client::is_closed) {
            *slot = Self::open(&self.config).await?;
        }
        Ok(slot)
    }

    /// Appends events in one transaction. A natural key already stored adds nothing and reports
    /// the stored event's id.
    pub async fn insert_events(
        &self,
        events: &[NewEvent],
    ) -> Result<Vec<Inserted>, StoryMemoryError> {
        for event in events {
            let is_private = event.visibility == Visibility::Private;
            if event.text.trim().is_empty()
                || event.text.chars().count() > MAXIMUM_BODY_CHARACTERS
                || event.run_id.is_empty()
                || event.natural_key.is_empty()
                || is_private != event.private_to.is_some()
            {
                return Err(StoryMemoryError::Invalid("event fields"));
            }
        }
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let transaction = client.transaction().await.map_err(database)?;
            let insert = transaction
                .prepare(
                    "INSERT INTO df_story.story_memory \
                     (run_id, natural_key, source, source_epoch, source_seq, game_revision, kind, \
                      visibility, private_to, body, body_digest, scene, npc_ids, hero_ids, \
                      place_ids, item_ids, rebuildable, supersedes_id) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                             sha256(convert_to($10, 'UTF8')), $11, $12, $13, $14, $15, $16, $17) \
                     ON CONFLICT (run_id, natural_key) DO NOTHING RETURNING event_id",
                )
                .await
                .map_err(database)?;
            let existing = transaction
                .prepare(
                    "SELECT event_id FROM df_story.story_memory \
                     WHERE run_id = $1 AND natural_key = $2",
                )
                .await
                .map_err(database)?;
            let mut out = Vec::with_capacity(events.len());
            for event in events {
                let entities = normalised_entities(&event.entities);
                let row = transaction
                    .query_opt(
                        &insert,
                        &[
                            &event.run_id,
                            &event.natural_key,
                            &event.source,
                            &event.source_epoch,
                            &event.source_seq,
                            &event.game_revision,
                            &event.kind.label(),
                            &event.visibility.label(),
                            &event.private_to,
                            &event.text,
                            &event.scene,
                            &entities.npc,
                            &entities.hero,
                            &entities.place,
                            &entities.item,
                            &event.rebuildable,
                            &event.supersedes,
                        ],
                    )
                    .await
                    .map_err(database)?;
                match row {
                    Some(row) => {
                        let event_id: i64 = row.try_get(0).map_err(database)?;
                        if let Some(old) = event.supersedes {
                            transaction
                                .execute(
                                    "UPDATE df_story.story_memory SET status = 'superseded', \
                                     superseded_by = $3 WHERE run_id = $1 AND event_id = $2 \
                                     AND status = 'active'",
                                    &[&event.run_id, &old, &event_id],
                                )
                                .await
                                .map_err(database)?;
                        }
                        out.push(Inserted {
                            event_id,
                            created: true,
                        });
                    }
                    None => {
                        let row = transaction
                            .query_one(&existing, &[&event.run_id, &event.natural_key])
                            .await
                            .map_err(database)?;
                        out.push(Inserted {
                            event_id: row.try_get(0).map_err(database)?,
                            created: false,
                        });
                    }
                }
            }
            transaction.commit().await.map_err(database)?;
            Ok(out)
        })
        .await
    }

    /// The oldest events with no vector for `model` (none yet, or one from another model).
    pub async fn pending_embeddings(
        &self,
        run_id: &str,
        model: &str,
        limit: usize,
    ) -> Result<Vec<PendingEmbedding>, StoryMemoryError> {
        if !self.vector {
            return Ok(Vec::new());
        }
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let rows = client
                .query(
                    "SELECT event_id, body FROM df_story.story_memory \
                     WHERE run_id = $1 AND retired_reason IS DISTINCT FROM 'erased' \
                     AND (embedding IS NULL OR embedding_model IS DISTINCT FROM $2) \
                     ORDER BY event_id LIMIT $3",
                    &[
                        &run_id,
                        &model,
                        &i64::try_from(limit.clamp(1, 256)).unwrap_or(64),
                    ],
                )
                .await
                .map_err(database)?;
            rows.iter()
                .map(|row| {
                    Ok(PendingEmbedding {
                        event_id: row.try_get(0).map_err(database)?,
                        text: row.try_get(1).map_err(database)?,
                    })
                })
                .collect()
        })
        .await
    }

    /// Stores vectors made by `model`. Returns how many rows took one (an erased row does not).
    pub async fn store_embeddings(
        &self,
        run_id: &str,
        model: &str,
        items: &[(i64, Vec<f32>)],
    ) -> Result<u64, StoryMemoryError> {
        if !self.vector {
            return Err(StoryMemoryError::Invalid("vector extension unavailable"));
        }
        let mut literals = Vec::with_capacity(items.len());
        for (id, vector) in items {
            literals.push((*id, vector_literal(vector)?));
        }
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let transaction = client.transaction().await.map_err(database)?;
            let update = transaction
                .prepare(
                    "UPDATE df_story.story_memory SET embedding = $3::text::vector, \
                     embedding_model = $4, embedded_at = clock_timestamp() \
                     WHERE run_id = $1 AND event_id = $2 \
                     AND retired_reason IS DISTINCT FROM 'erased'",
                )
                .await
                .map_err(database)?;
            let mut stored_rows = 0;
            for (id, literal) in &literals {
                stored_rows += transaction
                    .execute(&update, &[&run_id, id, literal, &model])
                    .await
                    .map_err(database)?;
            }
            transaction.commit().await.map_err(database)?;
            Ok(stored_rows)
        })
        .await
    }

    /// The events nearest `query` by cosine similarity among those embedded by `model`, inside
    /// the scope. The audience filter is part of the SQL; `hnsw.iterative_scan` keeps a filtered
    /// search from running dry when the index is on.
    pub async fn vector_search(
        &self,
        scope: &Scope,
        model: &str,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<Scored>, StoryMemoryError> {
        if !self.vector {
            return Ok(Vec::new());
        }
        let literal = vector_literal(query)?;
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let transaction = client.transaction().await.map_err(database)?;
            transaction
                .batch_execute("SET LOCAL hnsw.ef_search = 100")
                .await
                .map_err(database)?;
            // Newer pgvector only; an older one refuses the setting and the search goes on without.
            let iterative = async {
                transaction.batch_execute("SAVEPOINT iterative").await?;
                if transaction
                    .batch_execute("SET LOCAL hnsw.iterative_scan = 'relaxed_order'")
                    .await
                    .is_err()
                {
                    transaction
                        .batch_execute("ROLLBACK TO SAVEPOINT iterative")
                        .await?;
                }
                Ok::<(), tokio_postgres::Error>(())
            }
            .await;
            iterative.map_err(database)?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let vector = params.add(literal);
            let model = params.add(model.to_owned());
            let sql = format!(
                "SELECT event_id, score FROM (\
                    SELECT event_id, (1 - (embedding <=> {vector}::text::vector))::float8 AS score \
                    FROM df_story.story_memory \
                    WHERE {clause} AND embedding IS NOT NULL AND embedding_model = {model}::text \
                    ORDER BY embedding <=> {vector}::text::vector LIMIT {limit}\
                 ) nearest ORDER BY score DESC, event_id DESC",
                limit = limit_of(limit)
            );
            let rows = transaction
                .query(&sql, &params.refs())
                .await
                .map_err(database)?;
            transaction.commit().await.map_err(database)?;
            scored(&rows)
        })
        .await
    }

    /// Candidate generation by full text: the events sharing words with `query`, best first. It
    /// proposes candidates for the engine to fuse with the vector ranking; it never decides what
    /// a candidate means.
    pub async fn text_search(
        &self,
        scope: &Scope,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Scored>, StoryMemoryError> {
        let words = or_query(query);
        if words.is_empty() {
            return Ok(Vec::new());
        }
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let words = params.add(words);
            let sql = format!(
                "SELECT event_id, ts_rank_cd(body_tsv, q.query)::float8 AS score \
                 FROM df_story.story_memory, \
                 (SELECT websearch_to_tsquery('english', {words}::text) AS query) q \
                 WHERE {clause} AND body_tsv @@ q.query \
                 ORDER BY score DESC, event_id DESC LIMIT {limit}",
                limit = limit_of(limit)
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            scored(&rows)
        })
        .await
    }

    /// Events inside the scope that bear on `relevance`, newest first.
    pub async fn select_events(
        &self,
        scope: &Scope,
        relevance: &Relevance,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let mut params = Params::default();
            let mut clause = scope_clause(scope, &mut params);
            if let Some(extra) = relevance_clause(relevance, &mut params) {
                let _ = write!(clause, " AND {extra}");
            }
            let sql = format!(
                "SELECT {} FROM df_story.story_memory WHERE {clause} \
                 ORDER BY event_id DESC LIMIT {}",
                event_columns(self.vector),
                limit_of(limit)
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            rows.iter().map(event_from_row).collect()
        })
        .await
    }

    /// The listed events that the scope may see, in the order asked.
    pub async fn events_by_ids(
        &self,
        scope: &Scope,
        ids: &[i64],
    ) -> Result<Vec<StoredEvent>, StoryMemoryError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<i64> = ids.iter().copied().take(MAXIMUM_QUERY_EVENTS).collect();
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let wanted = params.add(ids.clone());
            let sql = format!(
                "SELECT {} FROM df_story.story_memory \
                 WHERE {clause} AND event_id = ANY({wanted}::bigint[])",
                event_columns(self.vector)
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            let mut found: Vec<StoredEvent> =
                rows.iter().map(event_from_row).collect::<Result<_, _>>()?;
            found.sort_by_key(|event| ids.iter().position(|id| *id == event.event_id));
            Ok(found)
        })
        .await
    }

    /// One event of the run whatever its audience: the operator's view (the dev surface only).
    pub async fn operator_event(
        &self,
        run_id: &str,
        event_id: i64,
    ) -> Result<Option<StoredEvent>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let sql = format!(
                "SELECT {} FROM df_story.story_memory WHERE run_id = $1 AND event_id = $2",
                event_columns(self.vector)
            );
            let row = client
                .query_opt(&sql, &[&run_id, &event_id])
                .await
                .map_err(database)?;
            row.as_ref().map(event_from_row).transpose()
        })
        .await
    }

    /// The id and status of every event that names `entity` inside the scope, oldest first (the
    /// input of an event-set hash). Bounded; a set larger than the bound reports `None`.
    pub async fn entity_event_ids(
        &self,
        scope: &Scope,
        entity: &str,
    ) -> Result<Option<Vec<(i64, Status)>>, StoryMemoryError> {
        const BOUND: i64 = 5000;
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let entity = params.add(entity.to_owned());
            let sql = format!(
                "SELECT event_id, status FROM df_story.story_memory \
                 WHERE {clause} AND {entity}::text = ANY(entity_ids) ORDER BY event_id LIMIT {}",
                BOUND + 1
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            if rows.len() as i64 > BOUND {
                return Ok(None);
            }
            rows.iter()
                .map(|row| {
                    let status: &str = row.try_get(1).map_err(database)?;
                    Ok((
                        row.try_get(0).map_err(database)?,
                        if status == "active" {
                            Status::Active
                        } else {
                            Status::Superseded
                        },
                    ))
                })
                .collect::<Result<Vec<_>, StoryMemoryError>>()
                .map(Some)
        })
        .await
    }

    /// A page of the events that name `entity`, oldest first, after `after_id`.
    pub async fn entity_events(
        &self,
        scope: &Scope,
        entity: &str,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let entity = params.add(entity.to_owned());
            let after = params.add(after_id);
            let sql = format!(
                "SELECT {} FROM df_story.story_memory \
                 WHERE {clause} AND {entity}::text = ANY(entity_ids) \
                 AND event_id > {after}::bigint \
                 ORDER BY event_id LIMIT {}",
                event_columns(self.vector),
                limit_of(limit)
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            rows.iter().map(event_from_row).collect()
        })
        .await
    }

    /// Marks `old` superseded by `new` and links them. Returns whether the old event changed.
    pub async fn supersede(
        &self,
        run_id: &str,
        old: i64,
        new: i64,
    ) -> Result<bool, StoryMemoryError> {
        if old == new {
            return Err(StoryMemoryError::Invalid(
                "an event cannot supersede itself",
            ));
        }
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let transaction = client.transaction().await.map_err(database)?;
            let both: i64 = transaction
                .query_one(
                    "SELECT count(*) FROM df_story.story_memory \
                     WHERE run_id = $1 AND event_id IN ($2, $3)",
                    &[&run_id, &old, &new],
                )
                .await
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            if both != 2 {
                return Err(StoryMemoryError::Invalid("unknown event"));
            }
            let changed = transaction
                .execute(
                    "UPDATE df_story.story_memory SET status = 'superseded', superseded_by = $3 \
                     WHERE run_id = $1 AND event_id = $2 AND status = 'active'",
                    &[&run_id, &old, &new],
                )
                .await
                .map_err(database)?;
            transaction
                .execute(
                    "UPDATE df_story.story_memory SET supersedes_id = $2 \
                     WHERE run_id = $1 AND event_id = $3 AND supersedes_id IS NULL",
                    &[&run_id, &old, &new],
                )
                .await
                .map_err(database)?;
            transaction.commit().await.map_err(database)?;
            Ok(changed == 1)
        })
        .await
    }

    /// Retires the events a source recorded in one lifetime from sequence `from_seq` on (a
    /// development rewind abandons that future). They stay stored, no longer active.
    pub async fn retire_source_since(
        &self,
        run_id: &str,
        source: &str,
        epoch: &str,
        from_seq: i64,
        reason: &str,
    ) -> Result<u64, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            client
                .execute(
                    "UPDATE df_story.story_memory SET status = 'superseded', retired_reason = $5 \
                     WHERE run_id = $1 AND source = $2 AND source_epoch = $3 AND source_seq >= $4 \
                     AND status = 'active'",
                    &[&run_id, &source, &epoch, &from_seq, &reason],
                )
                .await
                .map_err(database)
        })
        .await
    }

    /// Retires the events committed after `revision` (a development rewind).
    pub async fn retire_revisions_after(
        &self,
        run_id: &str,
        revision: i64,
        reason: &str,
    ) -> Result<u64, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            client
                .execute(
                    "UPDATE df_story.story_memory SET status = 'superseded', retired_reason = $3 \
                     WHERE run_id = $1 AND game_revision > $2 AND status = 'active'",
                    &[&run_id, &revision, &reason],
                )
                .await
                .map_err(database)
        })
        .await
    }

    /// The counts the status view and the start-up line report.
    pub async fn counts(&self, run_id: &str, model: &str) -> Result<Counts, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let mut counts = Counts::default();
            let rows = client
                .query(
                    "SELECT kind, count(*) FILTER (WHERE status = 'active'), \
                            count(*) FILTER (WHERE status = 'superseded') \
                     FROM df_story.story_memory WHERE run_id = $1 GROUP BY kind ORDER BY kind",
                    &[&run_id],
                )
                .await
                .map_err(database)?;
            for row in &rows {
                let (active, superseded): (i64, i64) = (
                    row.try_get(1).map_err(database)?,
                    row.try_get(2).map_err(database)?,
                );
                counts.total += active + superseded;
                counts
                    .by_kind
                    .push((row.try_get(0).map_err(database)?, active, superseded));
            }
            counts.rebuildable = client
                .query_one(
                    "SELECT count(*) FROM df_story.story_memory WHERE run_id = $1 AND rebuildable",
                    &[&run_id],
                )
                .await
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            if self.vector {
                let row = client
                    .query_one(
                        "SELECT count(*) FILTER (WHERE embedding IS NOT NULL), \
                                count(*) FILTER (WHERE retired_reason IS DISTINCT FROM 'erased' \
                                    AND (embedding IS NULL \
                                    OR embedding_model IS DISTINCT FROM $2)) \
                         FROM df_story.story_memory WHERE run_id = $1",
                        &[&run_id, &model],
                    )
                    .await
                    .map_err(database)?;
                counts.embedded = row.try_get(0).map_err(database)?;
                counts.backlog = row.try_get(1).map_err(database)?;
                let rows = client
                    .query(
                        "SELECT embedding_model, count(*) FROM df_story.story_memory \
                         WHERE run_id = $1 AND embedding IS NOT NULL GROUP BY 1 ORDER BY 1",
                        &[&run_id],
                    )
                    .await
                    .map_err(database)?;
                for row in &rows {
                    counts.models.push((
                        row.try_get(0).map_err(database)?,
                        row.try_get(1).map_err(database)?,
                    ));
                }
            }
            counts.recalls = client
                .query_one(
                    "SELECT count(*) FROM df_story.memory_recalls WHERE run_id = $1",
                    &[&run_id],
                )
                .await
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            counts.dossiers = client
                .query_one(
                    "SELECT count(*) FROM df_story.entity_dossiers WHERE run_id = $1",
                    &[&run_id],
                )
                .await
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            Ok(counts)
        })
        .await
    }

    /// Drops the run's index: the events a canonical source can write again, or all of them, and
    /// with them every dossier built from them (and, for all of them, the recall records). The
    /// only deletion the table allows, done inside one maintenance transaction.
    pub async fn delete_run(
        &self,
        run_id: &str,
        rebuildable_only: bool,
    ) -> Result<Removed, StoryMemoryError> {
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let transaction = client.transaction().await.map_err(database)?;
            transaction
                .batch_execute("SELECT set_config('df_story.maintenance', 'on', true)")
                .await
                .map_err(database)?;
            let dossiers = transaction
                .execute(
                    "DELETE FROM df_story.entity_dossiers WHERE run_id = $1",
                    &[&run_id],
                )
                .await
                .map_err(database)?;
            let recalls = if !rebuildable_only {
                transaction
                    .execute(
                        "DELETE FROM df_story.memory_recalls WHERE run_id = $1",
                        &[&run_id],
                    )
                    .await
                    .map_err(database)?
            } else {
                0
            };
            let events = transaction
                .execute(
                    "DELETE FROM df_story.story_memory \
                     WHERE run_id = $1 AND (NOT $2 OR rebuildable)",
                    &[&run_id, &rebuildable_only],
                )
                .await
                .map_err(database)?;
            transaction.commit().await.map_err(database)?;
            Ok(Removed {
                events,
                recalls,
                dossiers,
            })
        })
        .await
    }

    /// Erases one hero's own words: their speech, their private clues and the grievances recorded
    /// from what they said. The rows stay as redacted places in the record; the text, the vector
    /// and the full-text entry go, and so do every dossier and recall record derived from them.
    pub async fn erase_hero(&self, run_id: &str, hero: &str) -> Result<Removed, StoryMemoryError> {
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let transaction = client.transaction().await.map_err(database)?;
            transaction
                .batch_execute("SELECT set_config('df_story.maintenance', 'on', true)")
                .await
                .map_err(database)?;
            let clear_vector = if self.vector {
                ", embedding = NULL, embedding_model = NULL, embedded_at = NULL"
            } else {
                ""
            };
            let sql = format!(
                "UPDATE df_story.story_memory SET body = '{ERASED_TEXT}', \
                 body_digest = sha256(convert_to('{ERASED_TEXT}', 'UTF8')), status = 'superseded', \
                 retired_reason = 'erased'{clear_vector} \
                 WHERE run_id = $1 AND retired_reason IS DISTINCT FROM 'erased' \
                 AND ((kind IN ('hero_speech', 'grievance_attitude') AND $2::text = ANY(hero_ids)) \
                      OR private_to = $2::text) RETURNING event_id"
            );
            let rows = transaction
                .query(&sql, &[&run_id, &hero])
                .await
                .map_err(database)?;
            let ids: Vec<i64> = rows
                .iter()
                .map(|row| row.try_get(0).map_err(database))
                .collect::<Result<_, _>>()?;
            let mut removed = Removed {
                events: ids.len() as u64,
                ..Removed::default()
            };
            removed.dossiers = transaction
                .execute(
                    "DELETE FROM df_story.entity_dossiers \
                     WHERE run_id = $1 AND covered_ids && $2::bigint[]",
                    &[&run_id, &ids],
                )
                .await
                .map_err(database)?;
            removed.recalls = transaction
                .execute(
                    "DELETE FROM df_story.memory_recalls WHERE run_id = $1 AND \
                     (pinned_ids && $2::bigint[] OR related_ids && $2::bigint[] \
                      OR speaker = $3::text OR addressee = $3::text \
                      OR audience = 'member:' || $3::text)",
                    &[&run_id, &ids, &hero],
                )
                .await
                .map_err(database)?;
            transaction.commit().await.map_err(database)?;
            Ok(removed)
        })
        .await
    }

    /// Records one recall; returns its id.
    pub async fn log_recall(&self, record: &RecallRecord) -> Result<i64, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let query = match record.query_text.char_indices().nth(600) {
                Some((byte_index, _)) => &record.query_text[..byte_index],
                None => record.query_text.as_str(),
            };
            let row = client
                .query_one(
                    "INSERT INTO df_story.memory_recalls \
                     (run_id, purpose, scene, speaker, addressee, audience, query_text, mode, \
                      embedding_model, query_vector_digest, pinned_ids, related_ids, scores, \
                      pack_text) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
                     RETURNING recall_id",
                    &[
                        &record.run_id,
                        &record.purpose,
                        &record.scene,
                        &record.speaker,
                        &record.addressee,
                        &record.audience,
                        &query,
                        &record.mode,
                        &record.embedding_model,
                        &record.query_vector_digest,
                        &record.pinned_ids,
                        &record.related_ids,
                        &record.scores,
                        &record.pack_text,
                    ],
                )
                .await
                .map_err(database)?;
            row.try_get(0).map_err(database)
        })
        .await
    }

    /// A recorded recall, for a replay that makes no provider call.
    pub async fn recall(
        &self,
        run_id: &str,
        recall_id: i64,
    ) -> Result<Option<RecallRecord>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let row = client
                .query_opt(
                    "SELECT purpose, scene, speaker, addressee, audience, query_text, mode, \
                            embedding_model, query_vector_digest, pinned_ids, related_ids, scores, \
                            pack_text \
                     FROM df_story.memory_recalls WHERE run_id = $1 AND recall_id = $2",
                    &[&run_id, &recall_id],
                )
                .await
                .map_err(database)?;
            row.map(|row| {
                Ok(RecallRecord {
                    run_id: run_id.to_owned(),
                    purpose: row.try_get(0).map_err(database)?,
                    scene: row.try_get(1).map_err(database)?,
                    speaker: row.try_get(2).map_err(database)?,
                    addressee: row.try_get(3).map_err(database)?,
                    audience: row.try_get(4).map_err(database)?,
                    query_text: row.try_get(5).map_err(database)?,
                    mode: row.try_get(6).map_err(database)?,
                    embedding_model: row.try_get(7).map_err(database)?,
                    query_vector_digest: row.try_get(8).map_err(database)?,
                    pinned_ids: row.try_get(9).map_err(database)?,
                    related_ids: row.try_get(10).map_err(database)?,
                    scores: row.try_get(11).map_err(database)?,
                    pack_text: row.try_get(12).map_err(database)?,
                })
            })
            .transpose()
        })
        .await
    }

    pub async fn dossier(
        &self,
        run_id: &str,
        entity: &str,
        audience: &str,
    ) -> Result<Option<DossierRow>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let row = client
                .query_opt(
                    "SELECT event_set_hash, covered_ids, summary, writer \
                     FROM df_story.entity_dossiers \
                     WHERE run_id = $1 AND entity_id = $2 AND audience = $3",
                    &[&run_id, &entity, &audience],
                )
                .await
                .map_err(database)?;
            row.map(|row| {
                Ok(DossierRow {
                    entity_id: entity.to_owned(),
                    audience: audience.to_owned(),
                    event_set_hash: row.try_get(0).map_err(database)?,
                    covered_ids: row.try_get(1).map_err(database)?,
                    summary: row.try_get(2).map_err(database)?,
                    writer: row.try_get(3).map_err(database)?,
                })
            })
            .transpose()
        })
        .await
    }

    pub async fn put_dossier(
        &self,
        run_id: &str,
        dossier: &DossierRow,
    ) -> Result<(), StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            client
                .execute(
                    "INSERT INTO df_story.entity_dossiers \
                     (run_id, entity_id, audience, event_set_hash, covered_ids, summary, writer) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7) \
                     ON CONFLICT (run_id, entity_id, audience) DO UPDATE SET \
                     event_set_hash = EXCLUDED.event_set_hash, covered_ids = EXCLUDED.covered_ids, \
                     summary = EXCLUDED.summary, writer = EXCLUDED.writer, \
                     created_at = clock_timestamp()",
                    &[
                        &run_id,
                        &dossier.entity_id,
                        &dossier.audience,
                        &dossier.event_set_hash,
                        &dossier.covered_ids,
                        &dossier.summary,
                        &dossier.writer,
                    ],
                )
                .await
                .map_err(database)?;
            Ok(())
        })
        .await
    }
}

fn scored(rows: &[Row]) -> Result<Vec<Scored>, StoryMemoryError> {
    rows.iter()
        .map(|row| {
            Ok(Scored {
                event_id: row.try_get(0).map_err(database)?,
                score: row.try_get(1).map_err(database)?,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BitemporalRowMeta {
    source_seq: Option<i64>,
    witness_entity_ids: Vec<String>,
    valid_from_world_min: i64,
    valid_until_world_min: Option<i64>,
    salience: i16,
    fact_kind: Option<String>,
    reveal_conditions: Option<String>,
    superseded_by_key: Option<String>,
}

fn fact_kind_to_event_kind(kind: FactKind) -> EventKind {
    match kind {
        FactKind::Event => EventKind::Narration,
        FactKind::History | FactKind::Lore | FactKind::Secret => EventKind::CanonFact,
        FactKind::Relationship => EventKind::GrievanceAttitude,
        FactKind::Promise | FactKind::Lead => EventKind::PromiseThread,
        FactKind::RoomFeature => EventKind::SceneChange,
        FactKind::TradeOrPrice => EventKind::Transaction,
        FactKind::Condition | FactKind::Ruling => EventKind::ActionRuling,
    }
}

fn event_kind_to_fact_kind(fact_kind: Option<&str>, kind: EventKind) -> FactKind {
    if let Some(parsed) = fact_kind.and_then(FactKind::from_key) {
        return parsed;
    }
    match kind {
        EventKind::HeroSpeech
        | EventKind::NpcSpeech
        | EventKind::Narration
        | EventKind::CombatOutcome => FactKind::Event,
        EventKind::ActionRuling | EventKind::CheckRoll => FactKind::Ruling,
        EventKind::SceneChange => FactKind::RoomFeature,
        EventKind::CanonFact => FactKind::Lore,
        EventKind::GrievanceAttitude => FactKind::Relationship,
        EventKind::PromiseThread => FactKind::Promise,
        EventKind::Transaction => FactKind::TradeOrPrice,
    }
}

fn clean_witness_ids(ids: &[EntityId]) -> Vec<String> {
    let mut out = Vec::with_capacity(ids.len().min(MAXIMUM_WITNESS_ENTITY_IDS));
    for id in ids {
        if out.len() >= MAXIMUM_WITNESS_ENTITY_IDS {
            break;
        }
        let normalized: String = normalize_entity_id(id).chars().take(128).collect();
        if !normalized.is_empty() && !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    out
}

fn fact_visibility_to_columns(
    visibility: &FactVisibility,
    witness_ids: &[EntityId],
) -> (Visibility, Option<String>, Vec<String>) {
    match visibility {
        FactVisibility::Public => (Visibility::Public, None, clean_witness_ids(witness_ids)),
        FactVisibility::Party => (Visibility::Party, None, clean_witness_ids(witness_ids)),
        FactVisibility::WitnessedOnly => (
            Visibility::Private,
            Some(PRIVATE_TO_WITNESSED.to_owned()),
            clean_witness_ids(witness_ids),
        ),
        FactVisibility::PrivateTo(recipients) => {
            let cleaned = clean_witness_ids(recipients);
            let private_to = if cleaned.len() == 1 {
                cleaned[0].clone()
            } else {
                PRIVATE_TO_MULTI.to_owned()
            };
            (Visibility::Private, Some(private_to), cleaned)
        }
        FactVisibility::DmOnly => (
            Visibility::Private,
            Some(PRIVATE_TO_DM_ONLY.to_owned()),
            Vec::new(),
        ),
    }
}

fn columns_to_fact_visibility(
    visibility: Visibility,
    private_to: Option<&str>,
    witness_entity_ids: &[String],
) -> FactVisibility {
    match visibility {
        Visibility::Public => FactVisibility::Public,
        Visibility::Party => FactVisibility::Party,
        Visibility::Private => match private_to {
            Some(PRIVATE_TO_DM_ONLY) | None => FactVisibility::DmOnly,
            Some(PRIVATE_TO_WITNESSED) => FactVisibility::WitnessedOnly,
            Some(PRIVATE_TO_MULTI) => FactVisibility::PrivateTo(witness_entity_ids.to_vec()),
            Some(recipient) => {
                let mut recipients = witness_entity_ids.to_vec();
                let normalized = normalize_entity_id(recipient);
                if !normalized.is_empty() && !recipients.contains(&normalized) {
                    recipients.insert(0, normalized);
                }
                FactVisibility::PrivateTo(recipients)
            }
        },
    }
}

fn push_entity_by_prefix(entities: &mut Entities, raw_id: &str) {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return;
    }
    let lowered = trimmed.to_lowercase();
    if lowered.starts_with("hero:") {
        entities.hero.push(lowered);
    } else if lowered.starts_with("place:") {
        entities.place.push(lowered);
    } else if lowered.starts_with("item:") {
        entities.item.push(lowered);
    } else {
        entities.npc.push(lowered);
    }
}

fn entities_from_fact(fact: &CanonicalFact) -> Entities {
    let mut entities = Entities::default();
    push_entity_by_prefix(&mut entities, &fact.subject_id);
    for related in &fact.related_ids {
        push_entity_by_prefix(&mut entities, related);
    }
    if let Some(place_id) = &fact.place_id {
        let normalized = normalize_entity_id(place_id);
        if !normalized.is_empty() {
            entities.place.push(normalized);
        }
    }
    entities.normalised()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.trim().chars().take(max_chars).collect()
}

fn canonical_fact_to_new_event(run_id: &str, fact: &CanonicalFact) -> NewEvent {
    let (visibility, private_to, _) =
        fact_visibility_to_columns(&fact.visibility, &fact.witness_ids);
    NewEvent {
        run_id: run_id.to_owned(),
        natural_key: truncate_chars(&fact.id, 256),
        source: FACT_SOURCE.to_owned(),
        source_epoch: None,
        source_seq: i64::try_from(fact.source_turn_seq).ok(),
        game_revision: Some(i64::from(fact.created_turn)),
        kind: fact_kind_to_event_kind(fact.kind),
        visibility,
        private_to,
        text: truncate_chars(&fact.text, MAXIMUM_BODY_CHARACTERS),
        scene: fact
            .place_id
            .as_deref()
            .map(|place| truncate_chars(&normalize_entity_id(place), 128))
            .filter(|place| !place.is_empty()),
        entities: entities_from_fact(fact),
        rebuildable: false,
        supersedes: None,
    }
}

fn stored_event_to_canonical_fact(event: &StoredEvent, meta: &BitemporalRowMeta) -> CanonicalFact {
    let kind = event_kind_to_fact_kind(meta.fact_kind.as_deref(), event.kind);
    let status = match (event.status, event.retired_reason.as_deref()) {
        (Status::Active, _) => FactStatus::Active,
        (Status::Superseded, Some("resolved")) => FactStatus::Resolved,
        (Status::Superseded, _) => FactStatus::Superseded,
    };
    let all_entities: Vec<String> = event
        .entities
        .all()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let place_id = event
        .scene
        .clone()
        .or_else(|| event.entities.place.first().cloned());
    let subject_id = all_entities
        .first()
        .cloned()
        .or_else(|| place_id.clone())
        .unwrap_or_else(|| "world".to_owned());
    let related_ids: Vec<String> = all_entities
        .into_iter()
        .skip(1)
        .filter(|entity| {
            entity != &subject_id && place_id.as_deref().is_none_or(|place| entity != place)
        })
        .collect();
    let visibility = columns_to_fact_visibility(
        event.visibility,
        event.private_to.as_deref(),
        &meta.witness_entity_ids,
    );
    let body_digest = compute_fact_digest(kind, &subject_id, &event.text, place_id.as_deref());
    CanonicalFact {
        id: event.natural_key.clone(),
        kind,
        status,
        text: event.text.clone(),
        subject_id,
        related_ids,
        place_id,
        witness_ids: meta.witness_entity_ids.clone(),
        visibility,
        salience: u8::try_from(meta.salience).unwrap_or(3).clamp(1, 5),
        valid_from_world_min: u64::try_from(meta.valid_from_world_min).unwrap_or(0),
        valid_until_world_min: meta
            .valid_until_world_min
            .and_then(|value| u64::try_from(value).ok()),
        created_turn: event
            .game_revision
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0),
        superseded_by: meta
            .superseded_by_key
            .clone()
            .or_else(|| event.superseded_by.map(|id| id.to_string())),
        source_turn_seq: meta
            .source_seq
            .and_then(|value| u64::try_from(value).ok())
            .unwrap_or(0),
        reveal_conditions: meta.reveal_conditions.clone(),
        body_digest,
        embedding: None,
    }
}

fn sha256_hex_64(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn dossier_to_row(dossier: &EntityDossier) -> Option<DossierRow> {
    if !matches!(dossier.audience_tier.as_str(), "public" | "party") {
        return None;
    }
    let entity_id = truncate_chars(&normalize_entity_id(&dossier.entity_id), 128);
    let summary = truncate_chars(&dossier.summary, 4000);
    if entity_id.is_empty() || summary.is_empty() {
        return None;
    }
    let event_set_hash = if dossier.event_set_hash.chars().count() == 64 {
        dossier.event_set_hash.clone()
    } else {
        sha256_hex_64(&dossier.event_set_hash)
    };
    Some(DossierRow {
        entity_id,
        audience: dossier.audience_tier.clone(),
        event_set_hash,
        covered_ids: Vec::new(),
        summary,
        writer: "narrative_v2".to_owned(),
    })
}

fn row_to_dossier(row: DossierRow) -> EntityDossier {
    EntityDossier {
        entity_id: row.entity_id,
        audience_tier: row.audience,
        event_set_hash: row.event_set_hash,
        covered_fact_count: u32::try_from(row.covered_ids.len()).unwrap_or(u32::MAX),
        summary: row.summary,
        updated_turn: 0,
    }
}

/// Builds the SQL audience-isolation predicate applied strictly before vector/FTS ranking.
fn memory_audience_sql_clause(audience: &MemoryAudience, params: &mut Params) -> String {
    match audience {
        MemoryAudience::Dm => "TRUE".to_owned(),
        MemoryAudience::Public => "m.visibility = 'public'".to_owned(),
        MemoryAudience::Party => "m.visibility IN ('public', 'party')".to_owned(),
        MemoryAudience::Member(member_id) => {
            let member = params.add(normalize_entity_id(member_id));
            format!(
                "(m.visibility IN ('public', 'party') \
                 OR (m.visibility = 'private' \
                     AND m.private_to IS DISTINCT FROM '{PRIVATE_TO_DM_ONLY}' \
                     AND ({member}::text = ANY(m.witness_entity_ids) \
                          OR (m.private_to NOT IN ('{PRIVATE_TO_WITNESSED}', '{PRIVATE_TO_MULTI}') \
                              AND m.private_to = {member}::text))))"
            )
        }
        MemoryAudience::Npc(npc_id) => {
            let npc = params.add(normalize_entity_id(npc_id));
            format!(
                "(m.visibility = 'public' \
                 OR (m.visibility = 'private' \
                     AND m.private_to IS DISTINCT FROM '{PRIVATE_TO_DM_ONLY}' \
                     AND ({npc}::text = ANY(m.witness_entity_ids) \
                          OR (m.private_to NOT IN ('{PRIVATE_TO_WITNESSED}', '{PRIVATE_TO_MULTI}') \
                              AND m.private_to = {npc}::text))))"
            )
        }
    }
}

/// Combines run isolation, strict audience pre-filtering, and bi-temporal validity bounds.
fn bitemporal_scope_clause(
    run_id: &str,
    audience: &MemoryAudience,
    world_min: Option<u64>,
    params: &mut Params,
) -> String {
    let run_param = params.add(run_id.to_owned());
    let audience_clause = memory_audience_sql_clause(audience, params);
    let temporal_clause = match world_min {
        Some(minute) => {
            let minute_i64 = i64::try_from(minute).unwrap_or(i64::MAX);
            let wm = params.add(minute_i64);
            format!(
                "m.retired_reason IS DISTINCT FROM 'rewound' \
                 AND m.valid_from_world_min <= {wm}::bigint \
                 AND (m.valid_until_world_min IS NULL OR m.valid_until_world_min > {wm}::bigint)"
            )
        }
        None => "m.status = 'active' AND m.valid_until_world_min IS NULL".to_owned(),
    };
    format!("m.run_id = {run_param} AND {audience_clause} AND {temporal_clause}")
}

fn bitemporal_event_columns(vector: bool) -> &'static str {
    if vector {
        "m.event_id, m.run_id, m.natural_key, m.source, m.game_revision, \
         (extract(epoch FROM m.created_at) * 1000)::bigint AS created_ms, m.kind, m.visibility, \
         m.private_to, m.body, m.scene, m.npc_ids, m.hero_ids, m.place_ids, m.item_ids, \
         m.rebuildable, m.status, m.supersedes_id, m.superseded_by, m.retired_reason, \
         m.embedding_model, (m.embedding IS NOT NULL) AS embedded, \
         m.source_seq, m.witness_entity_ids, m.valid_from_world_min, m.valid_until_world_min, \
         m.salience, m.fact_kind, m.reveal_conditions, \
         (SELECT s.natural_key FROM df_story.story_memory s WHERE s.event_id = m.superseded_by) \
         AS superseded_by_key"
    } else {
        "m.event_id, m.run_id, m.natural_key, m.source, m.game_revision, \
         (extract(epoch FROM m.created_at) * 1000)::bigint AS created_ms, m.kind, m.visibility, \
         m.private_to, m.body, m.scene, m.npc_ids, m.hero_ids, m.place_ids, m.item_ids, \
         m.rebuildable, m.status, m.supersedes_id, m.superseded_by, m.retired_reason, \
         NULL::text AS embedding_model, false AS embedded, \
         m.source_seq, m.witness_entity_ids, m.valid_from_world_min, m.valid_until_world_min, \
         m.salience, m.fact_kind, m.reveal_conditions, \
         (SELECT s.natural_key FROM df_story.story_memory s WHERE s.event_id = m.superseded_by) \
         AS superseded_by_key"
    }
}

fn bitemporal_fact_from_row(row: &Row) -> Result<CanonicalFact, StoryMemoryError> {
    let invalid = |_| StoryMemoryError::Invalid("stored bitemporal fact shape");
    let event = event_from_row(row)?;
    let meta = BitemporalRowMeta {
        source_seq: row.try_get("source_seq").map_err(invalid)?,
        witness_entity_ids: row.try_get("witness_entity_ids").map_err(invalid)?,
        valid_from_world_min: row.try_get("valid_from_world_min").map_err(invalid)?,
        valid_until_world_min: row.try_get("valid_until_world_min").map_err(invalid)?,
        salience: row.try_get("salience").map_err(invalid)?,
        fact_kind: row.try_get("fact_kind").map_err(invalid)?,
        reveal_conditions: row.try_get("reveal_conditions").map_err(invalid)?,
        superseded_by_key: row.try_get("superseded_by_key").map_err(invalid)?,
    };
    Ok(stored_event_to_canonical_fact(&event, &meta))
}

fn bitemporal_fts_sql(
    run_id: &str,
    audience: &MemoryAudience,
    world_min: Option<u64>,
    query_words: String,
    limit: usize,
    vector: bool,
    params: &mut Params,
) -> String {
    let scope = bitemporal_scope_clause(run_id, audience, world_min, params);
    let words = params.add(query_words);
    format!(
        "SELECT {} FROM df_story.story_memory m, \
         (SELECT websearch_to_tsquery('english', {words}::text) AS query) q \
         WHERE {scope} AND m.body_tsv @@ q.query \
         ORDER BY ts_rank_cd(m.body_tsv, q.query) DESC, m.salience DESC, m.event_id DESC \
         LIMIT {}",
        bitemporal_event_columns(vector),
        limit_of(limit),
    )
}

fn bitemporal_vector_sql(
    run_id: &str,
    audience: &MemoryAudience,
    world_min: Option<u64>,
    model: &str,
    literal: String,
    limit: usize,
    params: &mut Params,
) -> String {
    let scope = bitemporal_scope_clause(run_id, audience, world_min, params);
    let vec_param = params.add(literal);
    let model_param = params.add(model.to_owned());
    format!(
        "SELECT {} FROM (\
            SELECT m.event_id, (1 - (m.embedding <=> {vec_param}::text::vector))::float8 AS score \
            FROM df_story.story_memory m \
            WHERE {scope} AND m.embedding IS NOT NULL AND m.embedding_model = {model_param}::text \
            ORDER BY m.embedding <=> {vec_param}::text::vector LIMIT {}\
         ) nearest \
         JOIN df_story.story_memory m ON m.event_id = nearest.event_id \
         ORDER BY nearest.score DESC, m.event_id DESC",
        bitemporal_event_columns(true),
        limit_of(limit),
    )
}

fn map_story_memory_error(error: StoryMemoryError) -> MemoryError {
    let cause = match &error {
        StoryMemoryError::Connect(_) | StoryMemoryError::Timeout => {
            StorageCause::BackendUnavailable
        }
        StoryMemoryError::Invalid(_) => StorageCause::Serialization,
        StoryMemoryError::Database(_) => StorageCause::WriteFailed,
    };
    MemoryError::Storage {
        cause,
        detail: error.to_string(),
    }
}

impl StoryMemoryDb {
    async fn insert_bitemporal_fact(
        &self,
        run_id: &str,
        fact: &CanonicalFact,
        embedding_model: &str,
    ) -> Result<Inserted, StoryMemoryError> {
        let new_event = canonical_fact_to_new_event(run_id, fact);
        let (_, _, witness_entity_ids) =
            fact_visibility_to_columns(&fact.visibility, &fact.witness_ids);
        let is_private = new_event.visibility == Visibility::Private;
        if new_event.text.trim().is_empty()
            || new_event.run_id.is_empty()
            || new_event.natural_key.is_empty()
            || is_private != new_event.private_to.is_some()
        {
            return Err(StoryMemoryError::Invalid("bitemporal fact fields"));
        }
        let valid_from = i64::try_from(fact.valid_from_world_min).unwrap_or(i64::MAX);
        let valid_until = fact
            .valid_until_world_min
            .map(|value| i64::try_from(value).unwrap_or(i64::MAX));
        let salience = i16::from(fact.salience.clamp(1, 5));
        let fact_kind = fact.kind.key();
        let embedding_literal = if self.vector {
            match fact.embedding.as_deref() {
                Some(vec) if vec.len() == EMBEDDING_DIMENSIONS => Some(vector_literal(vec)?),
                _ => None,
            }
        } else {
            None
        };

        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let transaction = client.transaction().await.map_err(database)?;
            let entities = normalised_entities(&new_event.entities);
            let row = transaction
                .query_opt(
                    "INSERT INTO df_story.story_memory \
                     (run_id, natural_key, source, source_epoch, source_seq, game_revision, kind, \
                      visibility, private_to, body, body_digest, scene, npc_ids, hero_ids, \
                      place_ids, item_ids, rebuildable, supersedes_id, \
                      witness_entity_ids, valid_from_world_min, valid_until_world_min, salience, \
                      fact_kind, reveal_conditions) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                             sha256(convert_to($10, 'UTF8')), $11, $12, $13, $14, $15, $16, $17, \
                             $18, $19, $20, $21, $22, $23) \
                     ON CONFLICT (run_id, natural_key) DO NOTHING RETURNING event_id",
                    &[
                        &new_event.run_id,
                        &new_event.natural_key,
                        &new_event.source,
                        &new_event.source_epoch,
                        &new_event.source_seq,
                        &new_event.game_revision,
                        &new_event.kind.label(),
                        &new_event.visibility.label(),
                        &new_event.private_to,
                        &new_event.text,
                        &new_event.scene,
                        &entities.npc,
                        &entities.hero,
                        &entities.place,
                        &entities.item,
                        &new_event.rebuildable,
                        &new_event.supersedes,
                        &witness_entity_ids,
                        &valid_from,
                        &valid_until,
                        &salience,
                        &fact_kind,
                        &fact.reveal_conditions,
                    ],
                )
                .await
                .map_err(database)?;

            let inserted = match row {
                Some(row) => Inserted {
                    event_id: row.try_get(0).map_err(database)?,
                    created: true,
                },
                None => {
                    let existing = transaction
                        .query_one(
                            "SELECT event_id FROM df_story.story_memory \
                             WHERE run_id = $1 AND natural_key = $2",
                            &[&new_event.run_id, &new_event.natural_key],
                        )
                        .await
                        .map_err(database)?;
                    Inserted {
                        event_id: existing.try_get(0).map_err(database)?,
                        created: false,
                    }
                }
            };

            if let Some(literal) = &embedding_literal {
                transaction
                    .execute(
                        "UPDATE df_story.story_memory SET embedding = $3::text::vector, \
                         embedding_model = $4, embedded_at = clock_timestamp() \
                         WHERE run_id = $1 AND event_id = $2 \
                         AND retired_reason IS DISTINCT FROM 'erased'",
                        &[&run_id, &inserted.event_id, literal, &embedding_model],
                    )
                    .await
                    .map_err(database)?;
            }

            transaction.commit().await.map_err(database)?;
            Ok(inserted)
        })
        .await
    }

    async fn supersede_bitemporal_fact(
        &self,
        run_id: &str,
        old_fact_id: &str,
        new_fact: &CanonicalFact,
        world_min: u64,
        embedding_model: &str,
    ) -> Result<Inserted, StoryMemoryError> {
        let inserted = self
            .insert_bitemporal_fact(run_id, new_fact, embedding_model)
            .await?;
        let until_i64 = i64::try_from(world_min).unwrap_or(i64::MAX);
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let transaction = client.transaction().await.map_err(database)?;
            let old_row = transaction
                .query_opt(
                    "SELECT event_id FROM df_story.story_memory \
                     WHERE run_id = $1 AND natural_key = $2",
                    &[&run_id, &old_fact_id],
                )
                .await
                .map_err(database)?;
            if let Some(row) = old_row {
                let old_id: i64 = row.try_get(0).map_err(database)?;
                if old_id != inserted.event_id {
                    transaction
                        .execute(
                            "UPDATE df_story.story_memory \
                             SET status = 'superseded', superseded_by = $3, \
                                 valid_until_world_min = $4 \
                             WHERE run_id = $1 AND event_id = $2 AND status = 'active'",
                            &[&run_id, &old_id, &inserted.event_id, &until_i64],
                        )
                        .await
                        .map_err(database)?;
                    transaction
                        .execute(
                            "UPDATE df_story.story_memory SET supersedes_id = $2 \
                             WHERE run_id = $1 AND event_id = $3 AND supersedes_id IS NULL",
                            &[&run_id, &old_id, &inserted.event_id],
                        )
                        .await
                        .map_err(database)?;
                }
            }
            transaction.commit().await.map_err(database)?;
            Ok(inserted)
        })
        .await
    }

    async fn resolve_bitemporal_fact(
        &self,
        run_id: &str,
        fact_id: &str,
        world_min: u64,
    ) -> Result<bool, StoryMemoryError> {
        let until_i64 = i64::try_from(world_min).unwrap_or(i64::MAX);
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let updated = client
                .execute(
                    "UPDATE df_story.story_memory \
                     SET status = 'superseded', retired_reason = 'resolved', \
                         valid_until_world_min = $3 \
                     WHERE run_id = $1 AND natural_key = $2 AND status = 'active'",
                    &[&run_id, &fact_id, &until_i64],
                )
                .await
                .map_err(database)?;
            Ok(updated == 1)
        })
        .await
    }

    async fn reveal_bitemporal_secret(
        &self,
        run_id: &str,
        old_fact_id: &str,
        updated_fact: &CanonicalFact,
        turn: u32,
        embedding_model: &str,
    ) -> Result<(), StoryMemoryError> {
        let mut revealed = updated_fact.clone();
        revealed.id = format!("{old_fact_id}::revealed::{turn}");
        let _ = self
            .supersede_bitemporal_fact(
                run_id,
                old_fact_id,
                &revealed,
                updated_fact.valid_from_world_min,
                embedding_model,
            )
            .await?;
        Ok(())
    }

    async fn rewind_facts_to_turn_seq(
        &self,
        run_id: &str,
        max_seq: u64,
    ) -> Result<u64, StoryMemoryError> {
        let seq_i64 = i64::try_from(max_seq).unwrap_or(i64::MAX);
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            client
                .execute(
                    "UPDATE df_story.story_memory \
                     SET status = 'superseded', retired_reason = 'rewound' \
                     WHERE run_id = $1 AND source = $2 AND source_seq > $3 \
                       AND status = 'active'",
                    &[&run_id, &FACT_SOURCE, &seq_i64],
                )
                .await
                .map_err(database)
        })
        .await
    }

    async fn query_active_facts_at(
        &self,
        run_id: &str,
        audience: &MemoryAudience,
        world_min: u64,
    ) -> Result<Vec<CanonicalFact>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot
                .client
                .as_ref()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let mut params = Params::default();
            let scope = bitemporal_scope_clause(run_id, audience, Some(world_min), &mut params);
            let sql = format!(
                "SELECT {} FROM df_story.story_memory m WHERE {scope} \
                 ORDER BY m.valid_from_world_min ASC, m.event_id ASC",
                bitemporal_event_columns(self.vector),
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            rows.iter().map(bitemporal_fact_from_row).collect()
        })
        .await
    }

    async fn search_bitemporal_facts(
        &self,
        run_id: &str,
        query: &RetrievalQuery,
        embedding_model: &str,
        limit: usize,
    ) -> Result<Vec<CanonicalFact>, StoryMemoryError> {
        let words = or_query(&query.query_text);
        let query_vector = if self.vector {
            match query.query_embedding.as_deref() {
                Some(vec) if vec.len() == EMBEDDING_DIMENSIONS => Some(vector_literal(vec)?),
                _ => None,
            }
        } else {
            None
        };

        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot
                .client
                .as_mut()
                .ok_or(StoryMemoryError::Invalid("no client"))?;
            let mut seen = HashSet::new();
            let mut collected = Vec::new();

            if let Some(literal) = query_vector {
                let transaction = client.transaction().await.map_err(database)?;
                transaction
                    .batch_execute("SET LOCAL hnsw.ef_search = 100")
                    .await
                    .map_err(database)?;
                let iterative = async {
                    transaction.batch_execute("SAVEPOINT iterative").await?;
                    if transaction
                        .batch_execute("SET LOCAL hnsw.iterative_scan = 'relaxed_order'")
                        .await
                        .is_err()
                    {
                        transaction
                            .batch_execute("ROLLBACK TO SAVEPOINT iterative")
                            .await?;
                    }
                    Ok::<(), tokio_postgres::Error>(())
                }
                .await;
                iterative.map_err(database)?;

                let mut params = Params::default();
                let sql = bitemporal_vector_sql(
                    run_id,
                    &query.audience,
                    query.current_world_min,
                    embedding_model,
                    literal,
                    limit,
                    &mut params,
                );
                let rows = transaction
                    .query(&sql, &params.refs())
                    .await
                    .map_err(database)?;
                transaction.commit().await.map_err(database)?;
                for row in &rows {
                    let fact = bitemporal_fact_from_row(row)?;
                    if seen.insert(fact.id.clone()) {
                        collected.push(fact);
                    }
                }
            }

            if !words.is_empty() {
                let mut params = Params::default();
                let sql = bitemporal_fts_sql(
                    run_id,
                    &query.audience,
                    query.current_world_min,
                    words,
                    limit,
                    self.vector,
                    &mut params,
                );
                let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
                for row in &rows {
                    let fact = bitemporal_fact_from_row(row)?;
                    if seen.insert(fact.id.clone()) {
                        collected.push(fact);
                    }
                }
            }

            let mut anchor_params = Params::default();
            let scope = bitemporal_scope_clause(
                run_id,
                &query.audience,
                query.current_world_min,
                &mut anchor_params,
            );
            let anchor_sql = format!(
                "SELECT {} FROM df_story.story_memory m WHERE {scope} \
                 ORDER BY m.salience DESC, m.valid_from_world_min DESC, m.event_id DESC \
                 LIMIT {}",
                bitemporal_event_columns(self.vector),
                limit_of(limit),
            );
            let rows = client
                .query(&anchor_sql, &anchor_params.refs())
                .await
                .map_err(database)?;
            for row in &rows {
                let fact = bitemporal_fact_from_row(row)?;
                if seen.insert(fact.id.clone()) {
                    collected.push(fact);
                }
            }

            Ok(collected)
        })
        .await
    }
}

/// Swappable PostgreSQL adapter implementing [`AsyncStoryMemoryStore`] over `df_story`.
///
/// Wraps an [`Arc<StoryMemoryDb>`] scoped to a single `run_id` and enforces audience and witness
/// pre-filtering in SQL before any pgvector or full-text ranking runs.
pub struct PostgresStoryMemoryAdapter {
    db: Arc<StoryMemoryDb>,
    run_id: String,
    embedding_model: String,
    graph: RwLock<InMemoryFactGraph>,
}

impl fmt::Debug for PostgresStoryMemoryAdapter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PostgresStoryMemoryAdapter")
            .field("run_id", &self.run_id)
            .field("embedding_model", &self.embedding_model)
            .finish_non_exhaustive()
    }
}

impl PostgresStoryMemoryAdapter {
    /// Creates an adapter bound to `run_id` using the default embedding model.
    #[must_use]
    pub fn new(db: Arc<StoryMemoryDb>, run_id: impl Into<String>) -> Self {
        Self::with_embedding_model(db, run_id, DEFAULT_EMBEDDING_MODEL)
    }

    /// Creates an adapter bound to `run_id` with an explicit embedding model identifier.
    #[must_use]
    pub fn with_embedding_model(
        db: Arc<StoryMemoryDb>,
        run_id: impl Into<String>,
        embedding_model: impl Into<String>,
    ) -> Self {
        Self {
            db,
            run_id: run_id.into(),
            embedding_model: embedding_model.into(),
            graph: RwLock::new(InMemoryFactGraph::new()),
        }
    }

    #[must_use]
    pub fn db(&self) -> &Arc<StoryMemoryDb> {
        &self.db
    }

    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    #[must_use]
    pub fn embedding_model(&self) -> &str {
        &self.embedding_model
    }

    async fn apply_one_delta(&self, delta: FactDelta) -> Result<Option<FactId>, MemoryError> {
        enum PersistOp {
            None,
            Insert(Box<CanonicalFact>),
            Supersede {
                old_id: FactId,
                new_fact: Box<CanonicalFact>,
                world_min: u64,
            },
            Resolve {
                fact_id: FactId,
                world_min: u64,
                note: Option<Box<CanonicalFact>>,
            },
            Reveal {
                fact_id: FactId,
                updated: Box<CanonicalFact>,
                turn: u32,
            },
        }

        let (created_id, persist_op) = {
            let mut graph = self.graph.write().await;
            match delta {
                FactDelta::AssertFact(new_fact) => {
                    let id = graph.apply_delta(FactDelta::AssertFact(new_fact))?;
                    let op = id
                        .as_deref()
                        .and_then(|fact_id| graph.fact(fact_id).cloned())
                        .map_or(PersistOp::None, |fact| PersistOp::Insert(Box::new(fact)));
                    (id, op)
                }
                FactDelta::SupersedeFact {
                    old_fact_id,
                    new_fact,
                    world_min,
                } => {
                    let id = graph.apply_delta(FactDelta::SupersedeFact {
                        old_fact_id: old_fact_id.clone(),
                        new_fact,
                        world_min,
                    })?;
                    let op = id
                        .as_deref()
                        .and_then(|fact_id| graph.fact(fact_id).cloned())
                        .map_or(PersistOp::None, |fact| PersistOp::Supersede {
                            old_id: old_fact_id,
                            new_fact: Box::new(fact),
                            world_min,
                        });
                    (id, op)
                }
                FactDelta::ResolveFact {
                    fact_id,
                    world_min,
                    resolution_note,
                } => {
                    let note_id = graph.apply_delta(FactDelta::ResolveFact {
                        fact_id: fact_id.clone(),
                        world_min,
                        resolution_note,
                    })?;
                    let note = note_id
                        .as_deref()
                        .and_then(|id| graph.fact(id).cloned())
                        .map(Box::new);
                    (
                        note_id,
                        PersistOp::Resolve {
                            fact_id,
                            world_min,
                            note,
                        },
                    )
                }
                FactDelta::SetEntityStatus {
                    entity_id,
                    status,
                    reason,
                    turn,
                    world_min,
                } => {
                    let id = graph.apply_delta(FactDelta::SetEntityStatus {
                        entity_id,
                        status,
                        reason,
                        turn,
                        world_min,
                    })?;
                    let op = id
                        .as_deref()
                        .and_then(|fact_id| graph.fact(fact_id).cloned())
                        .map_or(PersistOp::None, |fact| PersistOp::Insert(Box::new(fact)));
                    (id, op)
                }
                FactDelta::RevealSecret {
                    fact_id,
                    to_entity_ids,
                    turn,
                } => {
                    let id = graph.apply_delta(FactDelta::RevealSecret {
                        fact_id: fact_id.clone(),
                        to_entity_ids,
                        turn,
                    })?;
                    let op = graph
                        .fact(&fact_id)
                        .cloned()
                        .map_or(PersistOp::None, |updated| PersistOp::Reveal {
                            fact_id,
                            updated: Box::new(updated),
                            turn,
                        });
                    (id, op)
                }
                other => {
                    let id = graph.apply_delta(other)?;
                    (id, PersistOp::None)
                }
            }
        };

        match persist_op {
            PersistOp::None => {}
            PersistOp::Insert(fact) => {
                self.db
                    .insert_bitemporal_fact(&self.run_id, &fact, &self.embedding_model)
                    .await
                    .map_err(map_story_memory_error)?;
            }
            PersistOp::Supersede {
                old_id,
                new_fact,
                world_min,
            } => {
                self.db
                    .supersede_bitemporal_fact(
                        &self.run_id,
                        &old_id,
                        &new_fact,
                        world_min,
                        &self.embedding_model,
                    )
                    .await
                    .map_err(map_story_memory_error)?;
            }
            PersistOp::Resolve {
                fact_id,
                world_min,
                note,
            } => {
                self.db
                    .resolve_bitemporal_fact(&self.run_id, &fact_id, world_min)
                    .await
                    .map_err(map_story_memory_error)?;
                if let Some(note_fact) = note {
                    self.db
                        .insert_bitemporal_fact(&self.run_id, &note_fact, &self.embedding_model)
                        .await
                        .map_err(map_story_memory_error)?;
                }
            }
            PersistOp::Reveal {
                fact_id,
                updated,
                turn,
            } => {
                self.db
                    .reveal_bitemporal_secret(
                        &self.run_id,
                        &fact_id,
                        &updated,
                        turn,
                        &self.embedding_model,
                    )
                    .await
                    .map_err(map_story_memory_error)?;
            }
        }

        Ok(created_id)
    }

    async fn hydrate_dossiers_into(
        &self,
        graph: &mut InMemoryFactGraph,
        query: &RetrievalQuery,
    ) -> Result<(), MemoryError> {
        let tiers: &[&str] = match query.audience {
            MemoryAudience::Dm | MemoryAudience::Party | MemoryAudience::Member(_) => {
                &["party", "public"]
            }
            MemoryAudience::Public | MemoryAudience::Npc(_) => &["public"],
        };
        let mut entity_ids: Vec<String> = query
            .present_entity_ids
            .iter()
            .chain(&query.focus_entity_ids)
            .map(|id| normalize_entity_id(id))
            .filter(|id| !id.is_empty())
            .collect();
        entity_ids.sort();
        entity_ids.dedup();
        for entity_id in entity_ids {
            for tier in tiers {
                if graph.dossier(&entity_id, tier).is_some() {
                    continue;
                }
                if let Some(row) = self
                    .db
                    .dossier(&self.run_id, &entity_id, tier)
                    .await
                    .map_err(map_story_memory_error)?
                {
                    graph.upsert_dossier(row_to_dossier(row));
                }
            }
        }
        Ok(())
    }
}

impl AsyncStoryMemoryStore for PostgresStoryMemoryAdapter {
    fn apply_delta_async(&self, delta: FactDelta) -> MemoryFuture<'_, Option<FactId>> {
        Box::pin(async move { self.apply_one_delta(delta).await })
    }

    fn apply_deltas_async(&self, deltas: Vec<FactDelta>) -> MemoryFuture<'_, Vec<FactId>> {
        Box::pin(async move {
            let mut created = Vec::new();
            for delta in deltas {
                if let Some(fact_id) = self.apply_one_delta(delta).await? {
                    created.push(fact_id);
                }
            }
            Ok(created)
        })
    }

    fn retrieve_context_async<'a>(
        &'a self,
        query: &'a RetrievalQuery,
        config: &'a MemoryEngineConfig,
    ) -> MemoryFuture<'a, ContextPack> {
        Box::pin(async move {
            let cfg = config.clone().sanitized();
            let pg_limit = cfg.max_prompt_facts.clamp(1, MAXIMUM_QUERY_EVENTS);
            let pg_facts = self
                .db
                .search_bitemporal_facts(&self.run_id, query, &self.embedding_model, pg_limit)
                .await
                .map_err(map_story_memory_error)?;

            let mut working_graph = self.graph.read().await.clone();
            for fact in pg_facts {
                if working_graph.fact(&fact.id).is_some() {
                    continue;
                }
                // Best-effort hydration of remote rows; invalid or duplicate rows stay skipped.
                let _ = working_graph.assert_fact(NewFact {
                    id: Some(fact.id),
                    kind: fact.kind,
                    text: fact.text,
                    subject_id: fact.subject_id,
                    related_ids: fact.related_ids,
                    place_id: fact.place_id,
                    witness_ids: fact.witness_ids,
                    visibility: fact.visibility,
                    salience: fact.salience,
                    valid_from_world_min: fact.valid_from_world_min,
                    created_turn: fact.created_turn,
                    source_turn_seq: fact.source_turn_seq,
                    reveal_conditions: fact.reveal_conditions,
                    embedding: fact.embedding,
                });
            }
            self.hydrate_dossiers_into(&mut working_graph, query)
                .await?;
            Ok(retrieve_context(&working_graph, query, &cfg))
        })
    }

    fn active_facts_at_async(&self, world_min: u64) -> MemoryFuture<'_, Vec<CanonicalFact>> {
        Box::pin(async move {
            self.db
                .query_active_facts_at(&self.run_id, &MemoryAudience::Dm, world_min)
                .await
                .map_err(map_story_memory_error)
        })
    }

    fn entity_async<'a>(&'a self, id: &'a str) -> MemoryFuture<'a, Option<EntityCard>> {
        Box::pin(async move {
            let graph = self.graph.read().await;
            Ok(graph.entity(id).cloned())
        })
    }

    fn resolve_entity_id_async<'a>(
        &'a self,
        name_or_id: &'a str,
    ) -> MemoryFuture<'a, Option<EntityId>> {
        Box::pin(async move {
            let graph = self.graph.read().await;
            Ok(graph.resolve_entity_id(name_or_id).map(str::to_owned))
        })
    }

    fn entities_needing_dossier_async(&self, threshold: u32) -> MemoryFuture<'_, Vec<EntityId>> {
        Box::pin(async move {
            let graph = self.graph.read().await;
            Ok(graph.entities_needing_dossier(threshold))
        })
    }

    fn upsert_dossier_async(&self, dossier: EntityDossier) -> MemoryFuture<'_, ()> {
        Box::pin(async move {
            if let Some(row) = dossier_to_row(&dossier) {
                self.db
                    .put_dossier(&self.run_id, &row)
                    .await
                    .map_err(map_story_memory_error)?;
            }
            let mut graph = self.graph.write().await;
            graph.upsert_dossier(dossier);
            Ok(())
        })
    }

    fn rewind_to_turn_seq_async(&self, max_seq: u64) -> MemoryFuture<'_, ()> {
        Box::pin(async move {
            self.db
                .rewind_facts_to_turn_seq(&self.run_id, max_seq)
                .await
                .map_err(map_story_memory_error)?;
            let mut graph = self.graph.write().await;
            graph.rewind_to_turn_seq(max_seq);
            Ok(())
        })
    }

    fn snapshot_json_async(&self) -> MemoryFuture<'_, String> {
        Box::pin(async move {
            let graph = self.graph.read().await;
            graph.snapshot_json()
        })
    }

    fn restore_snapshot_json_async<'a>(&'a self, json: &'a str) -> MemoryFuture<'a, ()> {
        Box::pin(async move {
            let restored = InMemoryFactGraph::from_snapshot_json(json)?;
            let facts: Vec<CanonicalFact> = restored.facts().cloned().collect();
            for fact in &facts {
                self.db
                    .insert_bitemporal_fact(&self.run_id, fact, &self.embedding_model)
                    .await
                    .map_err(map_story_memory_error)?;
            }
            let mut graph = self.graph.write().await;
            *graph = restored;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_keeps_only_words_so_player_text_cannot_shape_the_search() {
        assert_eq!(
            or_query("Marek's toll -- \"harbour\" OR drop;table"),
            "marek or toll or harbour or or or drop or table"
        );
        assert_eq!(or_query("  !! ?? "), "");
        assert_eq!(or_query("a b"), "");
    }

    #[test]
    fn audiences_allow_exactly_what_they_should() {
        use Visibility::*;
        let hero = Audience::Member("brynn".to_owned());
        assert!(Audience::Public.allows(Public, None));
        assert!(!Audience::Public.allows(Party, None));
        assert!(!Audience::Public.allows(Private, Some("brynn")));
        assert!(Audience::Party.allows(Party, None));
        assert!(!Audience::Party.allows(Private, Some("brynn")));
        assert!(hero.allows(Private, Some("brynn")));
        assert!(!hero.allows(Private, Some("tobin")));
        assert!(hero.allows(Party, None));
        assert_eq!(Audience::parse("member:brynn"), Some(hero));
        assert_eq!(Audience::parse("member:"), None);
    }

    #[test]
    fn entities_are_trimmed_lowercased_deduplicated_and_bounded() {
        let entities = Entities {
            npc: vec![" Marek ".to_owned(), "marek".to_owned(), String::new()],
            hero: (0..40).map(|n| format!("h{n}")).collect(),
            ..Entities::default()
        }
        .normalised();
        assert_eq!(entities.npc, vec!["marek".to_owned()]);
        assert_eq!(entities.hero.len(), MAXIMUM_ENTITIES_PER_KIND);
    }

    #[test]
    fn a_vector_literal_needs_the_exact_width_and_finite_values() {
        assert!(vector_literal(&[0.0; 3]).is_err());
        let mut vector = vec![0.5_f32; EMBEDDING_DIMENSIONS];
        assert!(vector_literal(&vector).unwrap().starts_with("[0.5,0.5"));
        vector[3] = f32::NAN;
        assert!(vector_literal(&vector).is_err());
    }

    #[test]
    fn bitemporal_migration_sql_is_included_and_idempotent() {
        for required in [
            "ALTER TABLE df_story.story_memory",
            "ADD COLUMN IF NOT EXISTS witness_entity_ids TEXT[] NOT NULL DEFAULT '{}'",
            "ADD COLUMN IF NOT EXISTS valid_from_world_min BIGINT NOT NULL DEFAULT 0",
            "ADD COLUMN IF NOT EXISTS valid_until_world_min BIGINT",
            "ADD COLUMN IF NOT EXISTS salience SMALLINT NOT NULL DEFAULT 3",
            "CHECK (salience BETWEEN 1 AND 5)",
            "ADD COLUMN IF NOT EXISTS fact_kind TEXT",
            "ADD COLUMN IF NOT EXISTS reveal_conditions TEXT",
            "CREATE INDEX IF NOT EXISTS story_memory_witness_idx",
            "USING gin (witness_entity_ids)",
            "CREATE INDEX IF NOT EXISTS story_memory_active_world_idx",
            "(run_id, valid_from_world_min DESC)",
            "WHERE status = 'active' AND valid_until_world_min IS NULL",
        ] {
            assert!(
                BITEMPORAL_MIGRATION.contains(required),
                "missing expected SQL fragment: {required}"
            );
        }
    }

    #[test]
    fn canonical_fact_roundtrips_through_new_event_and_stored_event() {
        for kind in FactKind::ALL {
            let fact = CanonicalFact {
                id: format!("fact:{}", kind.key()),
                kind,
                status: FactStatus::Active,
                text: format!("Canonical {} truth at Salt Pier.", kind.key()),
                subject_id: "npc:orrin_pike".to_owned(),
                related_ids: vec!["hero:brynn".to_owned(), "item:brass_key".to_owned()],
                place_id: Some("place:salt_pier".to_owned()),
                witness_ids: vec!["npc:orrin_pike".to_owned(), "hero:brynn".to_owned()],
                visibility: FactVisibility::WitnessedOnly,
                salience: 4,
                valid_from_world_min: 120,
                valid_until_world_min: None,
                created_turn: 7,
                superseded_by: None,
                source_turn_seq: 19,
                reveal_conditions: (kind == FactKind::Secret)
                    .then(|| "Inspect the harbor ledger".to_owned()),
                body_digest: compute_fact_digest(
                    kind,
                    "npc:orrin_pike",
                    &format!("Canonical {} truth at Salt Pier.", kind.key()),
                    Some("place:salt_pier"),
                ),
                embedding: None,
            };

            let new_event = canonical_fact_to_new_event("run-1", &fact);
            assert_eq!(new_event.visibility, Visibility::Private);
            assert_eq!(new_event.private_to.as_deref(), Some(PRIVATE_TO_WITNESSED));
            assert_eq!(new_event.scene.as_deref(), Some("place:salt_pier"));
            assert_eq!(new_event.source_seq, Some(19));
            assert_eq!(new_event.game_revision, Some(7));

            let (_, _, witness_entity_ids) =
                fact_visibility_to_columns(&fact.visibility, &fact.witness_ids);
            let stored = StoredEvent {
                event_id: 42,
                run_id: new_event.run_id.clone(),
                natural_key: new_event.natural_key.clone(),
                source: new_event.source.clone(),
                game_revision: new_event.game_revision,
                created_ms: 1_000,
                kind: new_event.kind,
                visibility: new_event.visibility,
                private_to: new_event.private_to.clone(),
                text: new_event.text.clone(),
                scene: new_event.scene.clone(),
                entities: new_event.entities.clone(),
                rebuildable: new_event.rebuildable,
                status: Status::Active,
                supersedes_id: None,
                superseded_by: None,
                retired_reason: None,
                embedding_model: None,
                embedded: false,
            };
            let meta = BitemporalRowMeta {
                source_seq: new_event.source_seq,
                witness_entity_ids,
                valid_from_world_min: 120,
                valid_until_world_min: None,
                salience: 4,
                fact_kind: Some(kind.key().to_owned()),
                reveal_conditions: fact.reveal_conditions.clone(),
                superseded_by_key: None,
            };

            let restored = stored_event_to_canonical_fact(&stored, &meta);
            assert_eq!(restored.id, fact.id);
            assert_eq!(restored.kind, fact.kind);
            assert_eq!(restored.status, FactStatus::Active);
            assert_eq!(restored.subject_id, "npc:orrin_pike");
            assert_eq!(restored.place_id.as_deref(), Some("place:salt_pier"));
            assert_eq!(restored.visibility, FactVisibility::WitnessedOnly);
            assert_eq!(restored.witness_ids, fact.witness_ids);
            assert_eq!(restored.salience, 4);
            assert_eq!(restored.valid_from_world_min, 120);
            assert_eq!(restored.created_turn, 7);
            assert_eq!(restored.source_turn_seq, 19);
            assert_eq!(restored.reveal_conditions, fact.reveal_conditions);
        }
    }

    #[test]
    fn visibility_column_mapping_preserves_dm_only_isolation_and_0003_constraints() {
        let cases = [
            (
                FactVisibility::Public,
                vec!["npc:mira".to_owned()],
                Visibility::Public,
                None,
                vec!["npc:mira".to_owned()],
            ),
            (
                FactVisibility::Party,
                vec!["hero:brynn".to_owned()],
                Visibility::Party,
                None,
                vec!["hero:brynn".to_owned()],
            ),
            (
                FactVisibility::WitnessedOnly,
                vec![" NPC:Mira ".to_owned(), "npc:mira".to_owned()],
                Visibility::Private,
                Some(PRIVATE_TO_WITNESSED.to_owned()),
                vec!["npc:mira".to_owned()],
            ),
            (
                FactVisibility::PrivateTo(vec!["Hero:Brynn".to_owned()]),
                vec![],
                Visibility::Private,
                Some("hero:brynn".to_owned()),
                vec!["hero:brynn".to_owned()],
            ),
            (
                FactVisibility::PrivateTo(vec!["hero:brynn".to_owned(), "npc:orrin".to_owned()]),
                vec![],
                Visibility::Private,
                Some(PRIVATE_TO_MULTI.to_owned()),
                vec!["hero:brynn".to_owned(), "npc:orrin".to_owned()],
            ),
            (
                FactVisibility::DmOnly,
                vec!["npc:mira".to_owned()],
                Visibility::Private,
                Some(PRIVATE_TO_DM_ONLY.to_owned()),
                Vec::new(),
            ),
        ];

        for (input_vis, witnesses, exp_vis, exp_private_to, exp_witnesses) in cases {
            let (vis, private_to, stored_witnesses) =
                fact_visibility_to_columns(&input_vis, &witnesses);
            assert_eq!(vis, exp_vis);
            assert_eq!(private_to, exp_private_to);
            assert_eq!(stored_witnesses, exp_witnesses);
            // Matches 0003_story_memory.sql CHECK ((visibility = 'private') = (private_to IS NOT NULL)).
            assert_eq!(vis == Visibility::Private, private_to.is_some());

            let roundtrip =
                columns_to_fact_visibility(vis, private_to.as_deref(), &stored_witnesses);
            let expected_roundtrip = match input_vis {
                FactVisibility::PrivateTo(list) => {
                    FactVisibility::PrivateTo(clean_witness_ids(&list))
                }
                other => other,
            };
            assert_eq!(roundtrip, expected_roundtrip);
        }
    }

    #[test]
    fn sql_audience_and_npc_witness_clauses_enforce_pre_ranking_non_leak() {
        let mut dm_params = Params::default();
        assert_eq!(
            memory_audience_sql_clause(&MemoryAudience::Dm, &mut dm_params),
            "TRUE"
        );

        let mut pub_params = Params::default();
        let pub_clause = memory_audience_sql_clause(&MemoryAudience::Public, &mut pub_params);
        assert_eq!(pub_clause, "m.visibility = 'public'");

        let mut party_params = Params::default();
        let party_clause = memory_audience_sql_clause(&MemoryAudience::Party, &mut party_params);
        assert_eq!(party_clause, "m.visibility IN ('public', 'party')");

        let mut npc_params = Params::default();
        let npc_clause = memory_audience_sql_clause(
            &MemoryAudience::Npc("NPC:Orrin_Pike".to_owned()),
            &mut npc_params,
        );
        assert!(npc_clause.contains("m.visibility = 'public'"));
        assert!(npc_clause.contains("$1::text = ANY(m.witness_entity_ids)"));
        assert!(npc_clause.contains("m.private_to IS DISTINCT FROM '__dm_only__'"));
        assert!(
            !npc_clause.contains("'party'"),
            "NPC SQL filter must never admit party-only facts"
        );
        assert_eq!(npc_params.values.len(), 1);

        let mut fts_params = Params::default();
        let fts_sql = bitemporal_fts_sql(
            "run-9",
            &MemoryAudience::Npc("npc:orrin".to_owned()),
            None,
            "harbor or toll".to_owned(),
            16,
            false,
            &mut fts_params,
        );
        let where_pos = fts_sql.find("WHERE ").expect("WHERE clause");
        let witness_pos = fts_sql
            .find("ANY(m.witness_entity_ids)")
            .expect("witness pre-filter");
        let rank_pos = fts_sql
            .find("ORDER BY ts_rank_cd")
            .expect("FTS ranking clause");
        assert!(where_pos < witness_pos && witness_pos < rank_pos);

        let mut vec_params = Params::default();
        let vec_sql = bitemporal_vector_sql(
            "run-9",
            &MemoryAudience::Npc("npc:orrin".to_owned()),
            Some(240),
            DEFAULT_EMBEDDING_MODEL,
            "[0.1]".to_owned(),
            16,
            &mut vec_params,
        );
        let inner_where = vec_sql.find("WHERE ").expect("inner WHERE");
        let inner_witness = vec_sql
            .find("ANY(m.witness_entity_ids)")
            .expect("inner witness pre-filter");
        let inner_world_bound = vec_sql
            .find("m.valid_from_world_min <=")
            .expect("bitemporal time-travel filter");
        let inner_order = vec_sql
            .find("ORDER BY m.embedding <=>")
            .expect("pgvector nearest-neighbor sort");
        assert!(inner_where < inner_witness);
        assert!(inner_witness < inner_world_bound);
        assert!(inner_world_bound < inner_order);
    }

    #[test]
    fn dossier_mapping_and_async_store_trait_bound_hold() {
        fn assert_async_store<T: AsyncStoryMemoryStore>() {}
        assert_async_store::<PostgresStoryMemoryAdapter>();

        let public_dossier = EntityDossier {
            entity_id: " NPC:Orrin ".to_owned(),
            audience_tier: "public".to_owned(),
            event_set_hash: "short-hash".to_owned(),
            covered_fact_count: 3,
            summary: "Harbor master of Salt Pier.".to_owned(),
            updated_turn: 4,
        };
        let row = dossier_to_row(&public_dossier).expect("public dossier maps to row");
        assert_eq!(row.entity_id, "npc:orrin");
        assert_eq!(row.audience, "public");
        assert_eq!(row.event_set_hash.len(), 64);
        assert_eq!(row.summary, "Harbor master of Salt Pier.");
        let restored = row_to_dossier(row);
        assert_eq!(restored.entity_id, "npc:orrin");
        assert_eq!(restored.audience_tier, "public");

        let dm_dossier = EntityDossier {
            audience_tier: "dm".to_owned(),
            ..public_dossier
        };
        assert!(
            dossier_to_row(&dm_dossier).is_none(),
            "dm-only dossiers stay out of 0003 public/party entity_dossiers table"
        );
    }
}

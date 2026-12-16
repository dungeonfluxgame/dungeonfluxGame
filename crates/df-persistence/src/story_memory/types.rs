use std::fmt::{self, Write as _};

/// The width of every stored embedding (OpenAI `text-embedding-3-small`).
pub const EMBEDDING_DIMENSIONS: usize = 1536;
/// The longest stored event text, in characters.
pub const MAXIMUM_BODY_CHARACTERS: usize = 2000;
/// The most rows any one read returns (the policy's per-query event bound).
pub const MAXIMUM_QUERY_EVENTS: usize = 64;
/// The most entity ids of one kind an event carries.
pub const MAXIMUM_ENTITIES_PER_KIND: usize = 16;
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

    pub(super) fn from_stored(status: &str) -> Self {
        if status == "active" {
            Self::Active
        } else {
            Self::Superseded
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

    pub(super) fn sql_parts(&self) -> (bool, Option<String>) {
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

pub(super) fn normalised_entities(entities: &Entities) -> Entities {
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

pub(super) fn database(error: tokio_postgres::Error) -> StoryMemoryError {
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

//! The world document: the host truth of one campaign that the commit protocol checkpoints (F2,
//! `planning/in-host-runner.md` A1).
//!
//! It holds, as the typed documents the old files held, the active place and what the party did
//! to it (`WorldState`: the designed place, the town, the places visited and kept, the quests, the
//! region, the notes on things), the inventories (one per owner), the memory books (one per owner)
//! and the gallery sidecars, the live state of each persona, and the names given. The typed
//! modules (`inventory`, `memory`, `store`, `persona::state`) keep their rules; they plan a change
//! as a [`WorldDelta`] over a snapshot and the owner applies it to the document and commits it,
//! so a change of one or two owners is whole or absent for every reader.
//!
//! A delta carries what its plan read (`expect`): the owner applies it only to a document that
//! still holds exactly that, so a plan made from a snapshot that another change has since
//! replaced is refused as a [`WorldRefusal::Conflict`] and never half-applied. `apply` checks
//! every expectation before it changes anything, and a delta of several writes (a quest completed
//! and every hero paid, a gallery's counter and its sidecar) applies as one or not at all.
//!
//! The document is copy-on-write: each of its six parts is an `Arc`, so a staged copy costs six
//! reference counts, a write clones only the part it changes, and a no-op clones nothing. Each of
//! the five segments keeps its encoded bytes until a write changes its part, so a commit encodes
//! only what changed. The names and the gallery sheets are bounded (`MAXIMUM_NAMES`,
//! `MAXIMUM_GALLERIES`), and the owner refuses a change to a world whose segments already fill the
//! checkpoint's share (`MAXIMUM_WORLD_BYTES`) before it does any work.
//!
//! On disk the document is five segments of the campaign's store, written with every checkpoint
//! and content-addressed, so a commit that changed one of them writes only that one. Every segment
//! is `{schema, ...}`; the inventory and memory segments carry the index of owners the old files
//! kept (`index`, worked out from the owners and checked when read). A store written before F2
//! holds none of them, which reads as an empty world; a store that holds some but not all, or any
//! that fails the checks the old file readers made (owner ids, each inventory and book, the owner
//! a document names, the persona a state names), is refused.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

use df_content::persona::{PersonaId, PersonaState};
use df_content::world_bible::{Place, is_valid_id};

use super::inventory::request::OwnerSummary as InventorySummary;
use super::inventory::{self, Inventory};
use super::memory::request::OwnerSummary as MemorySummary;
use super::memory::{self, MemoryBook};
use super::quest::QuestRecord;
use super::region::Region;
use super::town::Town;
use super::visited::Visited;
use crate::engine::commit::Segments;
use crate::engine::limits::MAXIMUM_CHECKPOINT_BYTES;

/// The segment that holds the place and what the party did to it.
pub(crate) const SEGMENT_PLACE: &str = "world_place";
/// The segment that holds the inventories.
pub(crate) const SEGMENT_INVENTORY: &str = "world_inventory";
/// The segment that holds the memory books and the gallery sidecars.
pub(crate) const SEGMENT_MEMORY: &str = "world_memory";
/// The segment that holds the live state of each persona.
pub(crate) const SEGMENT_PERSONA: &str = "world_persona";
/// The segment that holds the names given.
pub(crate) const SEGMENT_NAMES: &str = "world_names";

/// The segments in the order the document keeps their encoded bytes.
const SEGMENTS: [&str; 5] = [
    SEGMENT_INVENTORY,
    SEGMENT_MEMORY,
    SEGMENT_NAMES,
    SEGMENT_PERSONA,
    SEGMENT_PLACE,
];
const INVENTORY: usize = 0;
const MEMORY: usize = 1;
const NAMES: usize = 2;
const PERSONA: usize = 3;
const PLACE: usize = 4;

/// The version of the stored shape of every world segment.
pub(crate) const DOCUMENT_SCHEMA: u32 = 1;

/// The most names a campaign keeps given.
pub(crate) const MAXIMUM_NAMES: usize = 10_000;
/// The most gallery sheets a campaign keeps the members of.
pub(crate) const MAXIMUM_GALLERIES: usize = 10_000;
/// How many applied operations the world remembers: a repeat of one of the newest this many is
/// answered with its first result and never applied again; an older one is forgotten (the window).
pub(crate) const MAXIMUM_OPERATIONS: usize = 4_096;
/// How many ids of receipts the window has forgotten the world remembers (as short digests): a
/// repeat of one is refused `operation_expired`, never applied again.
pub(crate) const MAXIMUM_FORGOTTEN: usize = 65_536;
/// The longest operation id.
pub(crate) const MAXIMUM_OPERATION_ID_CHARS: usize = 128;

/// How much of the checkpoint the world segments may take: the rest is the engine's and the
/// headroom of a change. A world at this size refuses changes (`WorldRefusal::TooLarge`).
pub(crate) const MAXIMUM_WORLD_BYTES: u64 = MAXIMUM_CHECKPOINT_BYTES / 2;

/// The stored state of the world: the place and what the party did to it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorldState {
    #[serde(default)]
    pub(crate) place: Option<String>,
    /// The active place when it was designed in play rather than written in the bible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) designed: Option<Place>,
    /// The town the party is in, kept while places designed in play follow one another in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) town: Option<Town>,
    /// The places designed in play that the party has been to, oldest first, until a place of the
    /// bible is made the active one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) visited: Vec<Visited>,
    /// Every place designed in play the party has been to, by id, as it stood when it was left
    /// (things added, close-ups kept), so the party can go back to it; until a place of the bible
    /// is made the active one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) kept: Vec<Place>,
    /// The quests offered and taken (`quest`), oldest first; they stay across places and regions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) quests: Vec<QuestRecord>,
    /// The region the party is in (`region`); none before any crossing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) region: Option<Region>,
    /// What play has noted on things of the places designed in play (a door's state now, what a
    /// sign reads, what is inside), by thing id and kind of note: a note of a kind replaces the one
    /// before it, and each is told after the thing's own look (`read_active_place`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) notes: BTreeMap<String, BTreeMap<String, String>>,
}

/// The members of one gallery sheet, kept beside the memories (the sheet itself is a picture of
/// the media library).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GallerySidecar {
    pub(crate) schema: u32,
    pub(crate) owner: String,
    pub(crate) picture: String,
    pub(crate) members: Vec<String>,
    pub(crate) pictures: Vec<String>,
    pub(crate) columns: u32,
    pub(crate) rows: u32,
}

/// Whether the place in the order of each operation is below the counter's end and none is twice:
/// a decoded head with `u64::MAX` (which the next write could not follow) or a repeated place is
/// corrupt.
fn operation_orders_are_whole(
    operations: &BTreeMap<String, AppliedOperation>,
    forgotten: &BTreeMap<String, u64>,
) -> bool {
    let mut seen = BTreeSet::new();
    operations
        .values()
        .map(|applied| applied.seq)
        .chain(forgotten.values().copied())
        .all(|seq| seq < u64::MAX && seen.insert(seq))
}

/// The short digest the world keeps of an operation id it has forgotten.
fn forgotten_digest(id: &str) -> String {
    let mut digest = crate::engine::commit::Digest::of(id.as_bytes()).to_string();
    digest.truncate(16);
    digest
}

/// A segment's name and its encoded bytes.
pub(crate) type EncodedSegment = (&'static str, Arc<Vec<u8>>);

/// The encoded bytes of one segment, kept until a write changes its part. A clone shares them; a
/// write replaces them with an empty cell, so it never disturbs a snapshot a reader holds. Two
/// documents are equal whatever they have encoded.
#[derive(Debug, Clone, Default)]
struct Encoded(Arc<OnceLock<Option<Arc<Vec<u8>>>>>);

impl PartialEq for Encoded {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Encoded {}

/// A world-changing operation that was applied, and what it answered the first time: a repeat
/// after a restart is answered from this and never applied again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AppliedOperation {
    /// Its place in the order applied; the window forgets the lowest first.
    pub(crate) seq: u64,
    /// The identity of the request it answered (kind, holder and body, hashed): the same id with
    /// another request is a different request, never the old answer.
    #[serde(default)]
    pub(crate) request: String,
    /// The order its key embeds (`OperationKey::ordered`), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) order: Option<u64>,
    pub(crate) result: serde_json::Value,
}

/// What names a world-changing request to the world: the id the caller keeps across its retries,
/// and the identity of the request itself (its kind, who holds it and its body, hashed). The same
/// id with another request is a different request, and is refused, never answered with the first
/// request's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OperationKey {
    id: String,
    request: String,
    /// Where the id stands in the order its caller issues them (a time), when the caller says: a
    /// key at or below the order of every receipt the world has dropped is expired for good.
    order: Option<u64>,
}

/// An operation id that is empty or longer than the world keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InvalidOperationId;

impl OperationKey {
    /// The key of the request `kind` of `holder` with `body`, named `id`.
    pub(crate) fn new(
        id: &str,
        kind: &str,
        holder: &impl Serialize,
        body: &impl Serialize,
    ) -> Result<Self, InvalidOperationId> {
        if id.is_empty() || id.chars().count() > MAXIMUM_OPERATION_ID_CHARS {
            return Err(InvalidOperationId);
        }
        let identity = serde_json::to_vec(&(kind, holder, body)).map_err(|_| InvalidOperationId)?;
        Ok(Self {
            id: id.to_owned(),
            request: crate::engine::commit::Digest::of(&identity).to_string(),
            order: None,
        })
    }

    /// The key, issued at `order` (above zero): a time-ordered id the world can tell is older than
    /// everything it has forgotten.
    pub(crate) fn ordered(mut self, order: u64) -> Self {
        self.order = Some(order.max(1));
        self
    }

    pub(crate) fn order(&self) -> Option<u64> {
        self.order
    }

    /// The key of a phone's action, issued at the time its `said` carries
    /// (`df_playground::seat::wire::SAID_TIME_SHIFT`). A `said` whose time is zero or lies more
    /// than a day ahead of the host's clock carries no order (a clock far ahead must not raise the
    /// low-water mark over every later action).
    pub(crate) fn ordered_by_said(self, said: u64) -> Self {
        const DAY_MS: u64 = 86_400_000;
        let issued = said >> df_playground::seat::wire::SAID_TIME_SHIFT;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0));
        if issued == 0 || issued > now.saturating_add(DAY_MS) {
            return self;
        }
        self.ordered(issued)
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn request(&self) -> &str {
        &self.request
    }
}

/// What the world knows of an operation key.
pub(crate) enum Replay<'a> {
    /// Never applied (or forgotten by the window): it is new.
    New,
    /// Applied, for this request: what it answered.
    Done(&'a serde_json::Value),
    /// Applied once, and since forgotten by the window: it is never applied again.
    Expired,
    /// The id was applied for another request.
    Reused,
}

impl WorldDocument {
    /// Whether `key` was applied, and what it answered.
    pub(crate) fn replay(&self, key: &OperationKey) -> Replay<'_> {
        match self.operations.get(key.id()) {
            None if self.forgotten.contains_key(&forgotten_digest(key.id()))
                || key
                    .order()
                    .is_some_and(|order| order <= self.evicted_through) =>
            {
                Replay::Expired
            }
            None => Replay::New,
            Some(applied) if applied.request == key.request() => Replay::Done(&applied.result),
            Some(_) => Replay::Reused,
        }
    }
}

/// The host truth of one campaign that a checkpoint carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct WorldDocument {
    pub(crate) operations: Arc<BTreeMap<String, AppliedOperation>>,
    /// The ids the window forgot (digest, and the place in the order the receipt had).
    pub(crate) forgotten: Arc<BTreeMap<String, u64>>,
    /// What scopes the names of this campaign's gallery pictures in the media library (made when
    /// its first sheet is kept), so two campaigns that share a media root never share a picture
    /// file, and one never removes the other's.
    pub(crate) gallery_scope: String,
    /// The highest order of the keys whose receipts were dropped: a key issued at or below it is
    /// older than something the world forgot, so it is never applied (the low-water mark).
    pub(crate) evicted_through: u64,
    pub(crate) place: Arc<WorldState>,
    pub(crate) inventories: Arc<BTreeMap<String, Inventory>>,
    pub(crate) memory: Arc<BTreeMap<String, MemoryBook>>,
    pub(crate) galleries: Arc<BTreeMap<String, GallerySidecar>>,
    pub(crate) personas: Arc<BTreeMap<String, PersonaState>>,
    pub(crate) names: Arc<BTreeSet<String>>,
    encoded: [Encoded; 5],
}

/// The part of the document a refusal is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldPart {
    Inventory,
    Memory,
    Galleries,
    Names,
    Place,
    Persona,
    Operations,
}

impl WorldPart {
    /// The closed key of the part, as the log lines write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Inventory => "inventory",
            Self::Memory => "memory",
            Self::Galleries => "galleries",
            Self::Names => "names",
            Self::Place => "place",
            Self::Persona => "persona",
            Self::Operations => "operations",
        }
    }
}

/// Why a change was not applied to the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorldRefusal {
    /// The part is not what the plan read: plan again from a new snapshot.
    Conflict { part: WorldPart },
    /// The part is at its bound (`MAXIMUM_NAMES`, `MAXIMUM_GALLERIES`).
    Full { part: WorldPart },
}

impl fmt::Display for WorldRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { part } => {
                write!(
                    formatter,
                    "the {} changed since the plan read it",
                    part.key()
                )
            }
            Self::Full { part } => write!(formatter, "the {} are full", part.key()),
        }
    }
}

impl std::error::Error for WorldRefusal {}

/// A portable snapshot of the campaign's world state, saved beside a paused adventure and restored
/// atomically when that adventure is continued.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedWorld {
    #[serde(default)]
    pub(crate) place: WorldState,
    #[serde(default)]
    pub(crate) inventories: BTreeMap<String, Inventory>,
    #[serde(default)]
    pub(crate) memory: BTreeMap<String, MemoryBook>,
    #[serde(default)]
    pub(crate) galleries: BTreeMap<String, GallerySidecar>,
    #[serde(default)]
    pub(crate) personas: BTreeMap<String, PersonaState>,
    #[serde(default)]
    pub(crate) names: BTreeSet<String>,
}

impl WorldDocument {
    /// Captures the world's durable gameplay parts for a saved adventure.
    pub(crate) fn to_saved(&self) -> SavedWorld {
        SavedWorld {
            place: (*self.place).clone(),
            inventories: (*self.inventories).clone(),
            memory: (*self.memory).clone(),
            galleries: (*self.galleries).clone(),
            personas: (*self.personas).clone(),
            names: (*self.names).clone(),
        }
    }

    /// Validates a persisted [`SavedWorld`] snapshot using the same checks as
    /// [`Self::from_segments`] and reconstructs a [`WorldDocument`].
    pub(crate) fn from_saved(saved: SavedWorld) -> Result<Self, WorldDecodeError> {
        if !inventories_are_whole(&saved.inventories) {
            return Err(WorldDecodeError::Invalid {
                segment: SEGMENT_INVENTORY,
            });
        }
        if !memory_is_whole(&saved.memory, &saved.galleries) {
            return Err(WorldDecodeError::Invalid {
                segment: SEGMENT_MEMORY,
            });
        }
        if !names_are_whole(&saved.names) {
            return Err(WorldDecodeError::Invalid {
                segment: SEGMENT_NAMES,
            });
        }
        if !personas_are_whole(&saved.personas) {
            return Err(WorldDecodeError::Invalid {
                segment: SEGMENT_PERSONA,
            });
        }
        Ok(Self {
            place: Arc::new(saved.place),
            inventories: Arc::new(saved.inventories),
            memory: Arc::new(saved.memory),
            galleries: Arc::new(saved.galleries),
            personas: Arc::new(saved.personas),
            names: Arc::new(saved.names),
            ..Self::default()
        })
    }
}

fn inventories_are_whole(owners: &BTreeMap<String, Inventory>) -> bool {
    owners.iter().all(|(key, held)| {
        inventory::check_owner(key).is_ok() && held.check().is_ok() && held.owner == *key
    })
}

fn memory_is_whole(
    books: &BTreeMap<String, MemoryBook>,
    galleries: &BTreeMap<String, GallerySidecar>,
) -> bool {
    let books_are_whole = books.iter().all(|(key, book)| {
        memory::check_owner(key).is_ok() && book.check().is_ok() && book.owner == *key
    });
    let sheets_are_ids = galleries.keys().all(|name| is_valid_id(name));
    books_are_whole && sheets_are_ids && galleries.len() <= MAXIMUM_GALLERIES
}

fn names_are_whole(names: &BTreeSet<String>) -> bool {
    names.len() <= MAXIMUM_NAMES && names.iter().all(|name| !name.trim().is_empty())
}

fn personas_are_whole(states: &BTreeMap<String, PersonaState>) -> bool {
    states
        .iter()
        .all(|(key, state)| PersonaId::new(key).is_ok() && state.id == *key)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Write {
    Inventories {
        expect: Vec<(String, Option<Inventory>)>,
        put: Vec<Inventory>,
    },
    Memory {
        owner: String,
        expect: Option<Box<MemoryBook>>,
        put: Box<MemoryBook>,
    },
    Sidecar {
        name: String,
        expect: Option<Box<GallerySidecar>>,
        put: Box<GallerySidecar>,
    },
    Place {
        expect: Box<WorldState>,
        put: Box<WorldState>,
    },
    Persona {
        id: String,
        expect: Option<Box<PersonaState>>,
        put: Option<Box<PersonaState>>,
    },
    Name {
        name: String,
    },
    GalleryScope {
        put: String,
    },
    Operation {
        id: String,
        request: String,
        order: Option<u64>,
        result: serde_json::Value,
    },
    RestoreWorld {
        put: Box<SavedWorld>,
    },
}

/// One change of the world document: writes that apply together or not at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorldDelta {
    writes: Vec<Write>,
}

impl WorldDelta {
    /// Puts `put` as the inventories of their owners, provided each owner of `expect` still holds
    /// the inventory given (none: no inventory).
    pub(crate) fn inventories(
        expect: Vec<(String, Option<Inventory>)>,
        put: Vec<Inventory>,
    ) -> Self {
        Self::of(Write::Inventories { expect, put })
    }

    /// Puts `put` as the book of `owner`, provided it still holds `expect`.
    pub(crate) fn memory(owner: &str, expect: Option<MemoryBook>, put: MemoryBook) -> Self {
        Self::of(Write::Memory {
            owner: owner.to_owned(),
            expect: expect.map(Box::new),
            put: Box::new(put),
        })
    }

    /// Puts `put` as the sidecar of the gallery sheet `name`, provided it still holds `expect`.
    pub(crate) fn sidecar(name: &str, expect: Option<GallerySidecar>, put: GallerySidecar) -> Self {
        Self::of(Write::Sidecar {
            name: name.to_owned(),
            expect: expect.map(Box::new),
            put: Box::new(put),
        })
    }

    /// Names the campaign's gallery pictures (`WorldDocument::gallery_scope`): set once, a repeat
    /// of the same scope is nothing and another is a conflict.
    pub(crate) fn gallery_scope(scope: &str) -> Self {
        Self::of(Write::GalleryScope {
            put: scope.to_owned(),
        })
    }

    /// Puts `put` as the state of the place, provided it still holds `expect`.
    pub(crate) fn place(expect: WorldState, put: WorldState) -> Self {
        Self::of(Write::Place {
            expect: Box::new(expect),
            put: Box::new(put),
        })
    }

    /// Puts `put` as the state of the persona `id` (none: its state ends and the persona is at
    /// rest again), provided it still holds `expect`.
    pub(crate) fn persona(
        id: &str,
        expect: Option<PersonaState>,
        put: Option<PersonaState>,
    ) -> Self {
        Self::of(Write::Persona {
            id: id.to_owned(),
            expect: expect.map(Box::new),
            put: put.map(Box::new),
        })
    }

    /// Adds `name` to the names given; a name already given is given.
    pub(crate) fn name(name: &str) -> Self {
        Self::of(Write::Name {
            name: name.to_owned(),
        })
    }

    /// Replaces the world's durable gameplay parts with `saved` when continuing a saved adventure.
    pub(crate) fn restore_world(saved: SavedWorld) -> Self {
        Self::of(Write::RestoreWorld {
            put: Box::new(saved),
        })
    }

    /// Records the operation `id` as applied, with what it answered (`result`): in the same change
    /// as what it did, so the two are committed together or not at all. An id already recorded is a
    /// conflict.
    pub(crate) fn operation(key: &OperationKey, result: serde_json::Value) -> Self {
        Self::of(Write::Operation {
            id: key.id().to_owned(),
            request: key.request().to_owned(),
            order: key.order(),
            result,
        })
    }

    fn of(write: Write) -> Self {
        Self {
            writes: vec![write],
        }
    }

    /// This change and then `other`, applied together: a conflict in either leaves the world as
    /// it was.
    pub(crate) fn then(mut self, other: Self) -> Self {
        self.writes.extend(other.writes);
        self
    }
}

impl WorldDocument {
    /// Applies `delta`: its expectations are checked first, and the document is changed only when
    /// they hold, so a refusal leaves it as it was. A write that changes nothing clones nothing.
    pub(crate) fn apply(&mut self, delta: &WorldDelta) -> Result<(), WorldRefusal> {
        // One write checks before it changes anything, so it needs no copy.
        if let [write] = delta.writes.as_slice() {
            return self.apply_write(write);
        }
        // The writes of one delta may read what an earlier one of it wrote, so they are applied in
        // order to a copy (six reference counts) that replaces the document when every one held.
        let mut working = self.clone();
        for write in &delta.writes {
            working.apply_write(write)?;
        }
        *self = working;
        Ok(())
    }

    fn changed(&mut self, segment: usize) {
        self.encoded[segment] = Encoded::default();
    }

    fn apply_write(&mut self, write: &Write) -> Result<(), WorldRefusal> {
        let conflict = |part| Err(WorldRefusal::Conflict { part });
        match write {
            Write::Inventories { expect, put } => {
                for (owner, expected) in expect {
                    if self.inventories.get(owner) != expected.as_ref() {
                        return conflict(WorldPart::Inventory);
                    }
                }
                if put
                    .iter()
                    .all(|inventory| self.inventories.get(&inventory.owner) == Some(inventory))
                {
                    return Ok(());
                }
                let held = Arc::make_mut(&mut self.inventories);
                for inventory in put {
                    held.insert(inventory.owner.clone(), inventory.clone());
                }
                self.changed(INVENTORY);
            }
            Write::Memory { owner, expect, put } => {
                if self.memory.get(owner) != expect.as_deref() {
                    return conflict(WorldPart::Memory);
                }
                if self.memory.get(owner) == Some(&**put) {
                    return Ok(());
                }
                Arc::make_mut(&mut self.memory).insert(owner.clone(), (**put).clone());
                self.changed(MEMORY);
            }
            Write::GalleryScope { put } => {
                if self.gallery_scope == *put {
                    return Ok(());
                }
                if !self.gallery_scope.is_empty() || put.is_empty() {
                    return conflict(WorldPart::Galleries);
                }
                self.gallery_scope.clone_from(put);
                self.changed(MEMORY);
            }
            Write::Sidecar { name, expect, put } => {
                if self.galleries.get(name) != expect.as_deref() {
                    return conflict(WorldPart::Galleries);
                }
                if self.galleries.get(name) == Some(&**put) {
                    return Ok(());
                }
                if expect.is_none() && self.galleries.len() >= MAXIMUM_GALLERIES {
                    return Err(WorldRefusal::Full {
                        part: WorldPart::Galleries,
                    });
                }
                Arc::make_mut(&mut self.galleries).insert(name.clone(), (**put).clone());
                self.changed(MEMORY);
            }
            Write::Place { expect, put } => {
                if *self.place != **expect {
                    return conflict(WorldPart::Place);
                }
                if *self.place == **put {
                    return Ok(());
                }
                self.place = Arc::new((**put).clone());
                self.changed(PLACE);
            }
            Write::Persona { id, expect, put } => {
                if self.personas.get(id) != expect.as_deref() {
                    return conflict(WorldPart::Persona);
                }
                if self.personas.get(id) == put.as_deref() {
                    return Ok(());
                }
                let held = Arc::make_mut(&mut self.personas);
                match put {
                    Some(state) => {
                        held.insert(id.clone(), (**state).clone());
                    }
                    None => {
                        held.remove(id);
                    }
                }
                self.changed(PERSONA);
            }
            Write::Operation {
                id,
                request,
                order,
                result,
            } => {
                if self.operations.contains_key(id)
                    || self.forgotten.contains_key(&forgotten_digest(id))
                    || order.is_some_and(|order| order <= self.evicted_through)
                {
                    return conflict(WorldPart::Operations);
                }
                // The next place in the order: a counter that has run out is a full part, never a
                // wrapped one.
                let Some(next) = self
                    .operations
                    .values()
                    .map(|applied| applied.seq)
                    .max()
                    .map_or(Some(0), |seq| seq.checked_add(1))
                    // The place `u64::MAX` is refused by the decoder, so the writer never emits it.
                    .filter(|next| *next < u64::MAX)
                else {
                    return Err(WorldRefusal::Full {
                        part: WorldPart::Operations,
                    });
                };
                let held = Arc::make_mut(&mut self.operations);
                if held.len() >= MAXIMUM_OPERATIONS
                    && let Some(oldest) = held
                        .iter()
                        .min_by_key(|(_, applied)| applied.seq)
                        .map(|(id, _)| id.clone())
                    && let Some(gone) = held.remove(&oldest)
                {
                    if let Some(order) = gone.order {
                        self.evicted_through = self.evicted_through.max(order);
                    }
                    let forgotten = Arc::make_mut(&mut self.forgotten);
                    forgotten.insert(forgotten_digest(&oldest), gone.seq);
                    if forgotten.len() > MAXIMUM_FORGOTTEN
                        && let Some(first) = forgotten
                            .iter()
                            .min_by_key(|(_, seq)| **seq)
                            .map(|(digest, _)| digest.clone())
                    {
                        forgotten.remove(&first);
                    }
                }
                held.insert(
                    id.clone(),
                    AppliedOperation {
                        seq: next,
                        request: request.clone(),
                        order: *order,
                        result: result.clone(),
                    },
                );
                self.changed(INVENTORY);
            }
            Write::Name { name } => {
                if self.names.contains(name) {
                    return Ok(());
                }
                if self.names.len() >= MAXIMUM_NAMES {
                    return Err(WorldRefusal::Full {
                        part: WorldPart::Names,
                    });
                }
                Arc::make_mut(&mut self.names).insert(name.clone());
                self.changed(NAMES);
            }
            Write::RestoreWorld { put } => {
                if !inventories_are_whole(&put.inventories) {
                    return conflict(WorldPart::Inventory);
                }
                if put.galleries.len() > MAXIMUM_GALLERIES {
                    return Err(WorldRefusal::Full {
                        part: WorldPart::Galleries,
                    });
                }
                if !memory_is_whole(&put.memory, &put.galleries) {
                    return conflict(WorldPart::Memory);
                }
                if put.names.len() > MAXIMUM_NAMES {
                    return Err(WorldRefusal::Full {
                        part: WorldPart::Names,
                    });
                }
                if !names_are_whole(&put.names) {
                    return conflict(WorldPart::Names);
                }
                if !personas_are_whole(&put.personas) {
                    return conflict(WorldPart::Persona);
                }
                self.operations = Arc::default();
                self.forgotten = Arc::default();
                self.evicted_through = 0;
                self.gallery_scope.clear();
                self.place = Arc::new(put.place.clone());
                self.inventories = Arc::new(put.inventories.clone());
                self.memory = Arc::new(put.memory.clone());
                self.galleries = Arc::new(put.galleries.clone());
                self.personas = Arc::new(put.personas.clone());
                self.names = Arc::new(put.names.clone());
                for segment in [INVENTORY, MEMORY, NAMES, PERSONA, PLACE] {
                    self.changed(segment);
                }
            }
        }
        Ok(())
    }
}

/// Why the document could not be written as segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorldEncodeError;

impl fmt::Display for WorldEncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the world document cannot be written as segments")
    }
}

impl std::error::Error for WorldEncodeError {}

/// Why a store's world segments are not a world document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorldDecodeError {
    /// A segment is not the shape this build writes (unknown field, wrong type, not JSON).
    Malformed { segment: &'static str },
    /// A segment is of a schema this build does not read.
    Unsupported { segment: &'static str, schema: u32 },
    /// Some of the world's segments are there and this one is not: a checkpoint is all five or
    /// none, and a partial set is never filled with empty parts.
    Missing { segment: &'static str },
    /// A segment holds a document the old file readers refused (an owner id that is not an id, an
    /// inventory or a book that fails its checks, a document that names another owner than its
    /// key, a persona state of another persona, an index that is not the owners') or is past a
    /// bound.
    Invalid { segment: &'static str },
}

impl fmt::Display for WorldDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { segment } => write!(formatter, "the segment {segment} is malformed"),
            Self::Unsupported { segment, schema } => write!(
                formatter,
                "the segment {segment} is of schema {schema}, which this build does not read"
            ),
            Self::Missing { segment } => {
                write!(formatter, "the segment {segment} is missing from the world")
            }
            Self::Invalid { segment } => {
                write!(formatter, "the segment {segment} holds an invalid document")
            }
        }
    }
}

impl std::error::Error for WorldDecodeError {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InventoryWire {
    schema: u32,
    owners: BTreeMap<String, Inventory>,
    index: Vec<InventorySummary>,
    /// The operations applied, newest window (a store from before they were kept has none).
    #[serde(default)]
    operations: BTreeMap<String, AppliedOperation>,
    /// The ids of the receipts the window has dropped (digest and place in the order).
    #[serde(default)]
    forgotten: BTreeMap<String, u64>,
    /// The low-water mark of the keys that carry an order (`WorldDocument::evicted_through`).
    #[serde(default)]
    evicted_through: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MemoryWire {
    schema: u32,
    books: BTreeMap<String, MemoryBook>,
    index: Vec<MemorySummary>,
    galleries: BTreeMap<String, GallerySidecar>,
    #[serde(default)]
    gallery_scope: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonaWire {
    schema: u32,
    states: BTreeMap<String, PersonaState>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NamesWire {
    schema: u32,
    names: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceWire {
    schema: u32,
    state: WorldState,
}

fn encoded<T: Serialize>(value: &T) -> Result<Arc<Vec<u8>>, WorldEncodeError> {
    serde_json::to_vec(value)
        .map(Arc::new)
        .map_err(|_| WorldEncodeError)
}

fn decoded<T: serde::de::DeserializeOwned>(
    segments: &Segments,
    segment: &'static str,
    schema_of: impl Fn(&T) -> u32,
) -> Result<T, WorldDecodeError> {
    let bytes = segments
        .get(segment)
        .ok_or(WorldDecodeError::Missing { segment })?;
    let value: T =
        serde_json::from_slice(bytes).map_err(|_| WorldDecodeError::Malformed { segment })?;
    let schema = schema_of(&value);
    if schema != DOCUMENT_SCHEMA {
        return Err(WorldDecodeError::Unsupported { segment, schema });
    }
    Ok(value)
}

impl WorldDocument {
    fn encode_segment(&self, segment: usize) -> Result<Arc<Vec<u8>>, WorldEncodeError> {
        match segment {
            INVENTORY => encoded(&InventoryWire {
                schema: DOCUMENT_SCHEMA,
                owners: (*self.inventories).clone(),
                index: self.inventories.values().map(Inventory::summary).collect(),
                operations: (*self.operations).clone(),
                forgotten: (*self.forgotten).clone(),
                evicted_through: self.evicted_through,
            }),
            MEMORY => encoded(&MemoryWire {
                schema: DOCUMENT_SCHEMA,
                books: (*self.memory).clone(),
                index: self.memory.values().map(MemoryBook::summary).collect(),
                galleries: (*self.galleries).clone(),
                gallery_scope: self.gallery_scope.clone(),
            }),
            NAMES => encoded(&NamesWire {
                schema: DOCUMENT_SCHEMA,
                names: (*self.names).clone(),
            }),
            PERSONA => encoded(&PersonaWire {
                schema: DOCUMENT_SCHEMA,
                states: (*self.personas).clone(),
            }),
            _ => encoded(&PlaceWire {
                schema: DOCUMENT_SCHEMA,
                state: (*self.place).clone(),
            }),
        }
    }

    /// The segments of the document, every one, as bytes. Equal documents give equal bytes, so a
    /// segment a commit did not change is the same file; a segment is encoded once, until a write
    /// changes its part.
    pub(crate) fn segments(&self) -> Result<Vec<EncodedSegment>, WorldEncodeError> {
        SEGMENTS
            .iter()
            .enumerate()
            .map(|(index, name)| {
                self.encoded[index]
                    .0
                    .get_or_init(|| self.encode_segment(index).ok())
                    .clone()
                    .map(|bytes| (*name, bytes))
                    .ok_or(WorldEncodeError)
            })
            .collect()
    }

    /// How many bytes the segments take, encoding the ones not yet encoded.
    pub(crate) fn encoded_size(&self) -> Result<u64, WorldEncodeError> {
        Ok(self
            .segments()?
            .iter()
            .map(|(_, bytes)| bytes.len() as u64)
            .sum())
    }

    /// The document a store's segments hold: all five, or none (a checkpoint from before the world
    /// was part of it, an empty world). A partial set, or a segment that fails the checks the old
    /// file readers made, is refused.
    pub(crate) fn from_segments(segments: &Segments) -> Result<Self, WorldDecodeError> {
        let present = SEGMENTS
            .iter()
            .filter(|name| segments.get(name).is_some())
            .count();
        if present == 0 {
            return Ok(Self::default());
        }
        let invalid = |segment| WorldDecodeError::Invalid { segment };
        let inventories =
            decoded::<InventoryWire>(segments, SEGMENT_INVENTORY, |wire| wire.schema)?;
        let memory = decoded::<MemoryWire>(segments, SEGMENT_MEMORY, |wire| wire.schema)?;
        let names = decoded::<NamesWire>(segments, SEGMENT_NAMES, |wire| wire.schema)?;
        let personas = decoded::<PersonaWire>(segments, SEGMENT_PERSONA, |wire| wire.schema)?;
        let place = decoded::<PlaceWire>(segments, SEGMENT_PLACE, |wire| wire.schema)?;

        let inventory_index: Vec<_> = inventories
            .owners
            .values()
            .map(Inventory::summary)
            .collect();
        if !inventories_are_whole(&inventories.owners)
            || inventories.index != inventory_index
            || inventories.operations.len() > MAXIMUM_OPERATIONS
            || inventories
                .operations
                .keys()
                .any(|id| id.is_empty() || id.chars().count() > MAXIMUM_OPERATION_ID_CHARS)
            || inventories.forgotten.len() > MAXIMUM_FORGOTTEN
            || inventories.forgotten.keys().any(|digest| {
                digest.len() != 16 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            || !operation_orders_are_whole(&inventories.operations, &inventories.forgotten)
        {
            return Err(invalid(SEGMENT_INVENTORY));
        }
        let memory_index: Vec<_> = memory.books.values().map(MemoryBook::summary).collect();
        if !memory_is_whole(&memory.books, &memory.galleries) || memory.index != memory_index {
            return Err(invalid(SEGMENT_MEMORY));
        }
        if !names_are_whole(&names.names) {
            return Err(invalid(SEGMENT_NAMES));
        }
        if !personas_are_whole(&personas.states) {
            return Err(invalid(SEGMENT_PERSONA));
        }
        Ok(Self {
            place: Arc::new(place.state),
            inventories: Arc::new(inventories.owners),
            memory: Arc::new(memory.books),
            galleries: Arc::new(memory.galleries),
            gallery_scope: memory.gallery_scope,
            operations: Arc::new(inventories.operations),
            forgotten: Arc::new(inventories.forgotten),
            evicted_through: inventories.evicted_through,
            personas: Arc::new(personas.states),
            names: Arc::new(names.names),
            encoded: Default::default(),
        })
    }
}

/// Seeds the document a file of the old layout held, for the tests whose setup is the JSON of
/// those files (`world/state.json`, `world/inventory/<owner>.json`, `persona-state/<id>.json`,
/// `world/memory/owners/<owner>.json`). Answers whether `relative` was one of them. The document
/// the old layout kept is the document the typed modules keep now, so a test seeds it unchanged.
#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) fn seed_from_file(book: &super::book::WorldBook, relative: &str, text: &str) -> bool {
    let current = book.snapshot();
    let delta = if relative == "world/state.json" {
        let state: WorldState = serde_json::from_str(text).expect("a world state");
        WorldDelta::place((*current.place).clone(), state)
    } else if let Some(owner) = file_stem(relative, "world/inventory/") {
        let inventory: Inventory = serde_json::from_str(text).expect("an inventory");
        WorldDelta::inventories(
            vec![(owner.to_owned(), current.inventories.get(owner).cloned())],
            vec![inventory],
        )
    } else if let Some(id) = file_stem(relative, "persona-state/") {
        let state: PersonaState = serde_json::from_str(text).expect("a persona state");
        WorldDelta::persona(id, current.personas.get(id).cloned(), Some(state))
    } else if let Some(owner) = file_stem(relative, "world/memory/owners/") {
        let memory: MemoryBook = serde_json::from_str(text).expect("a memory book");
        WorldDelta::memory(owner, current.memory.get(owner).cloned(), memory)
    } else {
        return false;
    };
    book.commit(delta)
        .expect("the seeded document is committed");
    true
}

#[cfg(all(test, feature = "dev-surfaces"))]
fn file_stem<'a>(relative: &'a str, folder: &str) -> Option<&'a str> {
    relative
        .strip_prefix(folder)?
        .strip_suffix(".json")
        .filter(|stem| *stem != "index" && !stem.contains('/'))
}

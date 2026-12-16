//! The seat's live pages in play (`planning/phone-and-creation.md`, "The painter's day from the
//! phone"): what the Bag, Talk, the Notebook, the Map and Look closer show, and the Notebook's
//! notes and Bag actions. The read is the phone's `df_playground::path::PLAY_SEAT_PAGES`; the
//! notebook and bag actions come through the one seat action route (`SeatAction::Note`, `Bag`).
//!
//! Each route takes the seat from its key and the character from the seat, never from a body, and
//! reads only that character's own: a thin call into each owner, with no store of its own. The Bag
//! is the inventory API (`world::inventory_of`, owner the character) with each item's reference
//! sheet (`world::sheet_name`) when the library has it; the people are the shown scene's cast with
//! a stored persona (`shown_scene::shown_cast`, `persona::summaries_of`), each by the name the
//! character has learned (its state's `known_names`) or else by what they do; the keepers are the
//! stalls' at the active place (`world::place_items`); the Notebook and the Map are the memory API
//! (`world::memory::recent`, kinds `wire::KeptKind`) with the place the shared screen shows; the
//! things in sight are the active place's (`world::place_items`); the insert and the show are what
//! the shared screen's backdrop is (`fixture::PlateKind`).
//!
//! A note is a memory of the character (`world::memory::keep_next`, numbered by the memory API): a
//! line the player wrote, a line of the story the host heard (named by the id the host gave it,
//! never sent back as text), or a snap the host makes from the backdrop it sent the shared screen.
//! Each is one `SEAT note_kept seat=.. kind=.. id=..` line; no text reaches a log line.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use serde::{Deserialize, Serialize};

use df_playground::fixture::{ImageRef, PlateKind};
use df_playground::overlay::Edit;
use df_playground::pages::wire::{
    BagAct, BagDone, BagItem, BagLoad, ContainerShown, Kept, KeptKind, MapEdge, MapPlace, NoteAsk,
    NoteKept, PagesErrorKind, Person, SeatPages, ShopShown, Shown, StockShown, Thing, Ware,
};
use df_playground::path::PLAY_SEAT_PAGES;
use df_playground::seat::wire::SeatAsk;
use df_rules::coins::{Denomination, Price};

use crate::blocking::run_blocking;
use crate::dev_http::{RouteError, reply};
use crate::media_library::media_directory;
use crate::seat::key::SeatCaller;
use crate::seat::request::SeatError;
use crate::state::AppState;
use crate::world::InventoryItem;
use crate::world::document::WorldDocument;
use crate::world::inventory::{
    BagView, InventoryError, ShopView, coins_in, counting_coin, exact_coins, purse_of,
};
use crate::world::memory::{MemoryDraft, MemoryError, keep_next, recent};

/// Why a place the party has been to cannot be gone to by a tap: no card of what the table asks
/// now goes back there.
const NO_WAY_BACK: &str =
    "There is no road back there now: new places are found as you go. Say where you go next.";
/// Who made a note, as the memory records it.
const MADE_BY_PHONE: &str = "phone";

/// Why a seat pages route refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum PagesError {
    Memory {
        cause: MemoryError,
    },
    /// The story has no line of this number.
    UnknownLine {
        line: u64,
    },
    /// The shared screen shows no picture to snap.
    NothingShown,
    /// The bag holds none of `item`.
    NotCarried {
        item: String,
    },
    /// `item` has no price to sell it for.
    NoPrice {
        item: String,
    },
    /// `to` carries no coin to pay with.
    NoCoin {
        to: String,
    },
    /// `to`'s coins cannot make the price exactly (no change is given).
    NoExactCoin {
        to: String,
    },
    /// Terms with `to` are open already: they answer those first.
    OfferOpen {
        to: String,
    },
    /// The terms cannot be offered; `detail` says why (`world::deal_miss`).
    OfferRefused {
        detail: String,
    },
    /// The inventory did not take the change.
    Inventory {
        cause: crate::world::InventoryError,
    },
    /// The seat, its key or its hero refused, in the seat routes' own shape (`{"error":
    /// "unknown_key"}`), so a phone reads a lost key alike on every route.
    #[serde(untagged)]
    Seat(SeatError),
}

impl std::fmt::Display for PagesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Seat(cause) => cause.fmt(formatter),
            Self::Memory { cause } => cause.fmt(formatter),
            Self::UnknownLine { line } => write!(formatter, "the story has no line {line}"),
            Self::NothingShown => formatter.write_str("the main screen shows no picture to snap"),
            Self::NotCarried { item } => write!(formatter, "the bag holds no {item}"),
            Self::NoPrice { item } => write!(formatter, "{item} has no price to sell it for"),
            Self::NoCoin { to } => write!(formatter, "{to} carries no coin to pay with"),
            Self::NoExactCoin { to } => {
                write!(formatter, "{to}'s coins cannot make the price exactly")
            }
            Self::OfferOpen { to } => write!(formatter, "terms with {to} are open already"),
            Self::OfferRefused { detail } => {
                write!(formatter, "the terms cannot be offered: {detail}")
            }
            Self::Inventory { cause } => cause.fmt(formatter),
        }
    }
}

impl PagesError {
    /// The refusal as the phone reads it: one of the shared `PagesErrorKind`s.
    pub fn kind(&self) -> PagesErrorKind {
        match self {
            Self::Memory { .. } => PagesErrorKind::Memory,
            Self::UnknownLine { .. } => PagesErrorKind::UnknownLine,
            Self::NothingShown => PagesErrorKind::NothingShown,
            Self::NotCarried { .. } => PagesErrorKind::NotCarried,
            Self::NoPrice { .. } => PagesErrorKind::NoPrice,
            Self::NoCoin { .. } => PagesErrorKind::NoCoin,
            Self::NoExactCoin { .. } => PagesErrorKind::NoExactCoin,
            Self::OfferOpen { .. } => PagesErrorKind::OfferOpen,
            Self::OfferRefused { .. } => PagesErrorKind::OfferRefused,
            Self::Inventory { cause } => cause.pages_kind(),
            Self::Seat(cause) => PagesErrorKind::Seat(cause.kind()),
        }
    }
}

impl std::error::Error for PagesError {}

impl RouteError for PagesError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Seat(cause) => cause.status(),
            Self::Memory { cause } => cause.status(),
            Self::UnknownLine { .. } | Self::NotCarried { .. } => StatusCode::NOT_FOUND,
            Self::NothingShown
            | Self::NoPrice { .. }
            | Self::NoCoin { .. }
            | Self::NoExactCoin { .. }
            | Self::OfferOpen { .. }
            | Self::OfferRefused { .. } => StatusCode::CONFLICT,
            Self::Inventory { cause } => cause.status(),
        }
    }
}

impl From<SeatError> for PagesError {
    fn from(cause: SeatError) -> Self {
        Self::Seat(cause)
    }
}

impl From<MemoryError> for PagesError {
    fn from(cause: MemoryError) -> Self {
        Self::Memory { cause }
    }
}

/// The seat the key holds and the character it plays, gated by the engine's seat custody fence.
async fn seat_character(state: &AppState, headers: &HeaderMap) -> Result<(u64, String), SeatError> {
    let caller = SeatCaller::of(state, headers).await?;
    let seat = caller.seat();
    if let Ok(engine) = state.engine() {
        crate::seat::table::withheld_gate(engine, seat, false).await?;
    }
    Ok((seat, caller.character()?.to_owned()))
}

/// The backdrop the shared screen shows now, when it shows one.
fn backdrop(state: &AppState) -> Option<ImageRef> {
    match state.playground().scene_backdrop() {
        Edit::Set(image) => Some(image),
        Edit::Keep | Edit::Clear => None,
    }
}

/// `name` when the media library holds it.
fn in_library(state: &AppState, name: String) -> Option<String> {
    media_directory(state.playground().files())
        .join(&name)
        .is_file()
        .then_some(name)
}

/// A live talkable character discovered from runtime state (Living Atlas room occupants,
/// SAM3-identified TV backdrop regions, or seated party heroes) when no static on-disk persona
/// file exists for them.
#[derive(Debug, Clone)]
struct LivePerson {
    id: String,
    name: String,
    about: Option<String>,
    portrait: Option<String>,
    slug: String,
}

/// Normalizes a display name or identifier into a canonical slug for deduplication and matching.
fn canonical_slug(text: &str) -> String {
    let trimmed = text.trim();
    crate::speech::Speech::npc_voice_slug(trimmed).unwrap_or_else(|| trimmed.to_ascii_lowercase())
}

/// Formats a seated hero's `species · class` subtitle for the Talk picker.
fn hero_subtitle(species: &str, class: &str) -> Option<String> {
    let species = crate::seat::routes::title_slug(species);
    let class = crate::seat::routes::title_slug(class);
    match (species.is_empty(), class.is_empty()) {
        (false, false) => Some(format!("{species} \u{00b7} {class}")),
        (false, true) => Some(species),
        (true, false) => Some(class),
        (true, true) => None,
    }
}

/// Whether `backdrop_media` belongs to the active Living Atlas room (or no atlas is active).
/// Prevents stale SAM3 detections from a previous room's plate from leaking into `"Talk to"`
/// immediately after the party moves to a new room while the new plate is still rendering.
fn backdrop_matches_atlas(
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    backdrop_media: &str,
) -> bool {
    let Some(atlas) = atlas else {
        return true;
    };
    if let Some(plate) = atlas
        .current_node()
        .and_then(|node| node.cached_plate.as_ref())
    {
        return plate.media == backdrop_media;
    }
    let owned_by_other_room = atlas.active_region().is_some_and(|region| {
        region.nodes.iter().any(|(place_id, node)| {
            place_id != &atlas.party_location
                && node
                    .cached_plate
                    .as_ref()
                    .is_some_and(|plate| plate.media == backdrop_media)
        })
    });
    !owned_by_other_room
}

/// Whether a SAM3 region label or atlas occupant name refers to a seated player hero.
fn is_seated_hero(heroes: &[LivePerson], label: &str, display_name: Option<&str>) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    if is_internal_hero_slug(&lower)
        || display_name
            .map(|name| name.trim().to_ascii_lowercase())
            .is_some_and(|name| is_internal_hero_slug(&name))
    {
        return true;
    }
    let label_slug = canonical_slug(label);
    let display_slug = display_name.map(canonical_slug);
    heroes.iter().any(|hero| {
        hero.id.eq_ignore_ascii_case(label)
            || hero.name.eq_ignore_ascii_case(label)
            || (!label_slug.is_empty() && hero.slug == label_slug)
            || display_name.is_some_and(|name| hero.name.eq_ignore_ascii_case(name))
            || display_slug
                .as_deref()
                .is_some_and(|slug| !slug.is_empty() && hero.slug == slug)
    })
}

fn is_internal_hero_slug(lower: &str) -> bool {
    lower.starts_with("hero-")
        || lower.starts_with("seat-")
        || lower.starts_with("hero_")
        || lower.starts_with("seat_")
        || lower
            .strip_prefix("hero ")
            .or_else(|| lower.strip_prefix("seat "))
            .is_some_and(|rest| {
                let trimmed = rest.trim();
                !trimmed.is_empty() && trimmed.chars().all(|ch| ch.is_ascii_digit())
            })
}

/// Active seated party heroes from the seat & hero books, in seat order.
async fn seated_heroes(state: &AppState) -> Vec<LivePerson> {
    let Ok(mut open) = state.seats().open().await else {
        return Vec::new();
    };
    let books = open.books();
    let mut records = books.records().to_vec();
    records.sort_by_key(|record| record.seat);
    let mut heroes = Vec::new();
    for record in records {
        if state.seats().presence().has_left(record.seat) {
            continue;
        }
        let Some(hero_id) = record.hero else {
            continue;
        };
        let Some(hero) = books.hero(hero_id) else {
            continue;
        };
        let name = hero.name.trim();
        if name.is_empty() {
            continue;
        }
        let id = record
            .persona
            .clone()
            .filter(|persona| !persona.trim().is_empty())
            .unwrap_or_else(|| crate::creation::rules::sheet_id(hero_id));
        let portrait = hero
            .pack
            .ready
            .picture()
            .or_else(|| hero.pack.portrait.picture())
            .or(hero.portrait.as_deref())
            .or_else(|| hero.pack.headshot.picture())
            .map(str::to_owned);
        heroes.push(LivePerson {
            slug: canonical_slug(name),
            id,
            name: name.to_owned(),
            about: hero_subtitle(&hero.species, &hero.class),
            portrait,
        });
    }
    heroes
}

/// All live talkable characters in the current scene, deduplicated by id and canonical slug:
/// 1. Current-room DM-defined NPCs from the Living Atlas (`room_state.occupants`, or `node.npcs`).
/// 2. Live SAM3-identified non-player regions on the current TV backdrop.
/// 3. Seated party heroes.
async fn live_scene_people(state: &AppState) -> Vec<LivePerson> {
    let heroes = seated_heroes(state).await;
    let atlas = state.narrative().atlas_snapshot();
    let mut people: Vec<LivePerson> = Vec::new();

    let push_unique = |list: &mut Vec<LivePerson>, candidate: LivePerson| {
        if list.iter().any(|existing| {
            existing.id.eq_ignore_ascii_case(&candidate.id)
                || (!candidate.slug.is_empty() && existing.slug == candidate.slug)
        }) {
            return;
        }
        list.push(candidate);
    };

    // 1. Current-room DM-defined NPCs from Living Atlas.
    if let Some(node) = atlas.as_ref().and_then(|atlas| atlas.current_node()) {
        if let Some(room_state) = node.room_state.as_ref() {
            for occupant in &room_state.occupants {
                let name = occupant.name.trim();
                if name.is_empty() {
                    continue;
                }
                let id =
                    crate::speech::Speech::npc_voice_slug(name).unwrap_or_else(|| name.to_owned());
                if is_seated_hero(&heroes, &id, Some(name)) {
                    continue;
                }
                let activity = occupant.activity.trim();
                let portrait = occupant
                    .portrait_media
                    .as_deref()
                    .or_else(|| atlas.as_ref().and_then(|world| world.npc_portrait(name)))
                    .map(str::trim)
                    .filter(|media| !media.is_empty())
                    .map(str::to_owned);
                push_unique(
                    &mut people,
                    LivePerson {
                        slug: canonical_slug(name),
                        id,
                        name: name.to_owned(),
                        about: (!activity.is_empty()).then(|| activity.to_owned()),
                        portrait,
                    },
                );
            }
        } else {
            for npc in &node.npcs {
                let name = npc.name.trim();
                if name.is_empty() {
                    continue;
                }
                let id =
                    crate::speech::Speech::npc_voice_slug(name).unwrap_or_else(|| name.to_owned());
                if is_seated_hero(&heroes, &id, Some(name)) {
                    continue;
                }
                let portrait = npc
                    .portrait_media
                    .as_deref()
                    .or_else(|| atlas.as_ref().and_then(|world| world.npc_portrait(name)))
                    .map(str::trim)
                    .filter(|media| !media.is_empty())
                    .map(str::to_owned);
                push_unique(
                    &mut people,
                    LivePerson {
                        slug: canonical_slug(name),
                        id,
                        name: name.to_owned(),
                        about: None,
                        portrait,
                    },
                );
            }
        }
    }

    // 2. Live SAM3-identified non-player regions on the active TV backdrop.
    if let Edit::Set(image) = state.playground().snapshot().scene.backdrop
        && backdrop_matches_atlas(atlas.as_ref(), &image.media)
        && let Some(layout) = image.layout
    {
        for region in layout.regions() {
            let Some(label) = region
                .label()
                .map(str::trim)
                .filter(|label| !label.is_empty())
            else {
                continue;
            };
            let display_name = region
                .display_name()
                .map(str::trim)
                .filter(|name| !name.is_empty());
            if is_seated_hero(&heroes, label, display_name) {
                continue;
            }
            let name = display_name
                .map(str::to_owned)
                .unwrap_or_else(|| crate::seat::routes::title_slug(label));
            let slug = canonical_slug(&name);
            let label_slug = canonical_slug(label);
            if people.iter().any(|existing| {
                existing.id.eq_ignore_ascii_case(label)
                    || (!slug.is_empty() && existing.slug == slug)
                    || (!label_slug.is_empty() && existing.slug == label_slug)
            }) {
                continue;
            }
            let portrait = atlas
                .as_ref()
                .and_then(|world| {
                    world
                        .npc_portrait(&name)
                        .or_else(|| world.npc_portrait(label))
                })
                .map(str::to_owned);
            push_unique(
                &mut people,
                LivePerson {
                    id: label.to_owned(),
                    name,
                    about: None,
                    portrait,
                    slug,
                },
            );
        }
    }

    // 3. Seated party heroes.
    for hero in heroes {
        push_unique(&mut people, hero);
    }

    people
}

/// Canonical display-name slug of the caller's own hero, used so self-exclusion works even if
/// the caller's hero appears under a different alias.
fn caller_identity_slug(live: &[LivePerson], hero: &str) -> Option<String> {
    live.iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(hero))
        .map(|entry| entry.slug.clone())
        .filter(|slug| !slug.is_empty())
}

/// Whether a candidate person entry represents the caller's own hero.
fn is_caller(
    candidate_id: &str,
    candidate_name: Option<&str>,
    hero_id: &str,
    caller_slug: Option<&str>,
) -> bool {
    if candidate_id.eq_ignore_ascii_case(hero_id) {
        return true;
    }
    let Some(caller_slug) = caller_slug else {
        return false;
    };
    if canonical_slug(candidate_id) == caller_slug {
        return true;
    }
    candidate_name.is_some_and(|name| canonical_slug(name) == caller_slug)
}

/// What the character `hero` knows `ids` by: stored static personas use their learned name with
/// what they do under it (or what they do when unnamed), while live scene characters without a
/// stored persona (Living Atlas room occupants, SAM3-identified backdrop NPCs, and other seated
/// party heroes) use their canonical live display name and subtitle. The caller's own hero is
/// excluded and duplicates by id or slug are removed.
pub(crate) async fn people_of(state: &Arc<AppState>, hero: &str, ids: Vec<String>) -> Vec<Person> {
    let summaries = crate::persona::summaries_of(state, ids.clone()).await;
    let known = crate::seat::routes::known_to(state, hero).await;
    let live = live_scene_people(state).await;
    let caller_slug = caller_identity_slug(&live, hero);
    let (reader, hero_id) = (Arc::clone(state), hero.to_owned());
    run_blocking(
        move || {
            let mut people: Vec<Person> = Vec::new();
            let mut seen_ids: Vec<String> = Vec::new();
            let mut seen_slugs: Vec<String> = Vec::new();
            let mut push_unique = |person: Person, slug: String| {
                if seen_ids
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&person.id))
                {
                    return;
                }
                if !slug.is_empty() && seen_slugs.iter().any(|existing| existing == &slug) {
                    return;
                }
                seen_ids.push(person.id.clone());
                if !slug.is_empty() {
                    seen_slugs.push(slug);
                }
                people.push(person);
            };

            // 1. Static stored personas (preserving learned-name privacy rules).
            for summary in summaries {
                if is_caller(
                    &summary.id,
                    Some(&summary.display_name),
                    &hero_id,
                    caller_slug.as_deref(),
                ) {
                    continue;
                }
                let slug = canonical_slug(&summary.display_name);
                let person = Person {
                    portrait: in_library(
                        &reader,
                        crate::persona::reference_sheet_name(&summary.id),
                    ),
                    name: crate::seat::routes::label_for(&summary, &known),
                    about: known.contains(&summary.id).then(|| summary.job.clone()),
                    id: summary.id,
                };
                push_unique(person, slug);
            }

            // 2. Live scene characters requested in `ids` without a stored persona file.
            for id in ids {
                let id_slug = canonical_slug(&id);
                let Some(entry) = live.iter().find(|entry| {
                    entry.id.eq_ignore_ascii_case(&id)
                        || entry.name.eq_ignore_ascii_case(&id)
                        || (!id_slug.is_empty() && entry.slug == id_slug)
                }) else {
                    continue;
                };
                if is_caller(
                    &entry.id,
                    Some(&entry.name),
                    &hero_id,
                    caller_slug.as_deref(),
                ) {
                    continue;
                }
                let portrait = entry.portrait.clone().or_else(|| {
                    in_library(&reader, crate::persona::reference_sheet_name(&entry.id))
                });
                let person = Person {
                    id: entry.id.clone(),
                    name: entry.name.clone(),
                    about: entry.about.clone(),
                    portrait,
                };
                push_unique(person, entry.slug.clone());
            }

            Ok::<_, ()>(people)
        },
        (),
    )
    .await
    .unwrap_or_default()
}

/// The keepers of the active place's stalls, by id, each once.
fn keeper_ids(offered: &[crate::world::PlaceItem]) -> Vec<String> {
    let mut keepers: Vec<String> = Vec::new();
    for keeper in offered.iter().filter_map(|item| item.keeper.as_ref()) {
        if !keepers.contains(keeper) {
            keepers.push(keeper.clone());
        }
    }
    keepers
}

/// Static scene character ids: those the shown backdrop's on-disk scan names (when the backdrop
/// belongs to the active atlas room) plus story companions / off-plate cast while a story runs.
async fn static_scene_ids(state: &AppState) -> Vec<String> {
    let atlas = state.narrative().atlas_snapshot();
    let mut ids: Vec<String> = match crate::shown_scene::shown_cast(state).await {
        Ok(shown) if backdrop_matches_atlas(atlas.as_ref(), &shown.picture) => shown
            .layout
            .names()
            .into_iter()
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    if crate::seat::adventure::is_story(state) {
        for id in crate::persona::story::present_beyond_picture(state).await {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

/// Static listener ids: [`static_scene_ids`] plus the active place's stall keepers.
async fn static_listener_ids(state: &Arc<AppState>) -> Vec<String> {
    let reader = Arc::clone(state);
    let offered = run_blocking(move || Ok::<_, ()>(crate::world::place_items(&reader)), ())
        .await
        .unwrap_or_default();
    let mut ids = static_scene_ids(state).await;
    for keeper in keeper_ids(&offered) {
        if !ids.contains(&keeper) {
            ids.push(keeper);
        }
    }
    ids
}

/// Everyone a seat's character may speak to now: the people of the shown scene (static scenario
/// personas, active Living Atlas room occupants, live SAM3-identified backdrop NPCs, and seated
/// party heroes) and the keepers of the place's stalls, by id.
pub(crate) async fn listener_ids(state: &Arc<AppState>) -> Vec<String> {
    let reader = Arc::clone(state);
    let offered = run_blocking(move || Ok::<_, ()>(crate::world::place_items(&reader)), ())
        .await
        .unwrap_or_default();
    let mut ids = scene_ids(state).await;
    for keeper in keeper_ids(&offered) {
        if !ids
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&keeper))
        {
            ids.push(keeper);
        }
    }
    ids
}

/// Resolves a player's `to` listener target (canonical id, slug, or display name) against
/// everyone currently present in the scene. Static stored personas keep their canonical persona
/// id; live dynamic characters (Living Atlas occupants, SAM3 NPCs, and seated heroes without a
/// stored persona) resolve to their clean display name for the autonomous DM and SAM3 matcher.
pub(crate) async fn resolve_listener(state: &Arc<AppState>, target: &str) -> Option<String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    let static_ids = static_listener_ids(state).await;
    let stored = crate::persona::summaries_of(state, static_ids.clone()).await;
    if let Some(summary) = stored.iter().find(|summary| summary.id == trimmed) {
        return Some(summary.id.clone());
    }
    let target_slug = canonical_slug(trimmed);
    let live = live_scene_people(state).await;
    if let Some(person) = live.iter().find(|person| {
        person.id.eq_ignore_ascii_case(trimmed)
            || person.name.eq_ignore_ascii_case(trimmed)
            || (!target_slug.is_empty() && person.slug == target_slug)
    }) {
        return Some(person.name.clone());
    }
    static_ids.into_iter().find(|id| id == trimmed)
}

/// The people of the current scene, by id: static shown-scene/story ids merged with live
/// Living Atlas room occupants, live SAM3-identified TV backdrop NPCs, and seated party heroes.
async fn scene_ids(state: &AppState) -> Vec<String> {
    let mut ids = static_scene_ids(state).await;
    for person in live_scene_people(state).await {
        if !ids
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&person.id))
        {
            ids.push(person.id);
        }
    }
    ids
}

/// Everything `hero` keeps of the Notebook's kinds, newest first; and, when the party is in the
/// region `region` (its id), the ids of the places kept there: a scene memory kept in a region
/// carries the region's id as a tag (`world::region`).
async fn kept_of(
    state: &AppState,
    hero: &str,
    region: Option<&str>,
) -> Result<(Vec<Kept>, Option<Vec<String>>), MemoryError> {
    let mut kept = Vec::new();
    let mut in_region = region.map(|_| Vec::new());
    for kind in KeptKind::ALL {
        for memory in recent(state, hero, kind.key(), usize::MAX).await? {
            if kind == KeptKind::Place
                && let (Some(region), Some(ids)) = (region, in_region.as_mut())
                && memory.tags.iter().any(|tag| tag == region)
            {
                ids.push(memory.id.clone());
            }
            kept.push(Kept {
                picture: memory.primary().map(str::to_owned),
                id: memory.id,
                kind,
                seq: memory.seq,
                title: memory.title,
                text: memory.description,
            });
        }
    }
    kept.sort_by_key(|kept| std::cmp::Reverse(kept.seq));
    Ok((kept, in_region))
}

/// The places of `kept`, oldest first, each once with its newest plate; only those of
/// `in_region` (the ids of the places kept in the region the party is in) when it is in one, so
/// the map starts again after a crossing. The party is at the one the shared screen shows, or else
/// at the newest. A place a card of `ask` goes back to (its `thing` is the place's id) can be gone
/// to: its tap sends that card.
pub(crate) fn places_of(
    kept: &[Kept],
    in_region: Option<&[String]>,
    shown: Option<&str>,
    ask: Option<&SeatAsk>,
) -> Vec<MapPlace> {
    let mut places: Vec<MapPlace> = Vec::new();
    for memory in kept.iter().rev().filter(|kept| {
        kept.kind == KeptKind::Place && in_region.is_none_or(|ids| ids.contains(&kept.id))
    }) {
        match places.iter_mut().find(|place| place.id == memory.id) {
            Some(place) => place.plate.clone_from(&memory.picture),
            None => places.push(MapPlace {
                id: memory.id.clone(),
                name: memory.title.clone(),
                plate: memory.picture.clone(),
                here: false,
                refused: Some(NO_WAY_BACK.to_owned()),
                card: None,
                ..MapPlace::default()
            }),
        }
    }
    for place in &mut places {
        place.card = ask.and_then(|ask| {
            ask.cards
                .iter()
                .position(|card| card.thing.as_deref() == Some(place.id.as_str()))
        });
        if place.card.is_some() {
            place.refused = None;
        }
    }
    let here = places
        .iter()
        .position(|place| shown.is_some() && place.plate.as_deref() == shown)
        .or_else(|| places.len().checked_sub(1));
    if let Some(place) = here.and_then(|index| places.get_mut(index)) {
        place.here = true;
        place.refused = None;
    }
    places
}

/// `total_cp` copper pieces in `coin`'s terms: "32 sp", with the copper left over when it does
/// not divide ("32 sp 4 cp").
fn in_coin(total_cp: u64, coin: Denomination) -> String {
    let each = coin.copper().max(1);
    let (whole, rest) = (total_cp / each, total_cp % each);
    match (whole, rest) {
        (_, 0) => format!("{whole} {}", coin.key()),
        (0, _) => format!("{rest} cp"),
        _ => format!("{whole} {} {rest} cp", coin.key()),
    }
}

/// What the coins of `owner`'s `inventory` come to, in its counting coin; none when it holds no
/// coin.
fn purse_words(owner: &str, inventory: &[InventoryItem]) -> Option<String> {
    let coin = counting_coin(inventory)?;
    let total_cp = purse_of(owner, coins_in(inventory)).ok()?.total_copper()?;
    Some(in_coin(total_cp, coin))
}

/// What a carried item is worth in words: a coin by its own denomination, a priced ware by its
/// price in the owner's coin.
fn worth_of(item: &InventoryItem, coin: Option<Denomination>) -> Option<String> {
    match (item.coin, item.price_cp) {
        (Some(held), _) => Some(format!("{} {}", item.count, held.key())),
        (None, Some(price)) => Some(format!(
            "{} each",
            in_coin(price, coin.unwrap_or(Denomination::Cp))
        )),
        (None, None) => None,
    }
}

/// What the character carries, from the inventory API, and what their coins come to.
fn items_of(state: &AppState, world: &WorldDocument, hero: &str) -> (Vec<BagItem>, Option<String>) {
    let inventory = crate::world::inventory::inventory_in(world, hero);
    let coin = counting_coin(&inventory);
    let purse = purse_words(hero, &inventory);
    let items = inventory
        .into_iter()
        .filter(|item| item.count > 0)
        .map(|item| BagItem {
            picture: in_library(state, crate::world::sheet_name(hero, &item.id)),
            kept: item.usage == crate::world::ItemUse::Kept,
            worth: worth_of(&item, coin),
            weight: None,
            stowed: None,
            id: item.id,
            name: item.name,
            look: item.look,
            count: item.count,
        })
        .collect();
    (items, purse)
}

/// The words of a price: in the largest of gold, silver and copper that makes it exactly ("1 gp",
/// "5 sp", "4 cp"; SRD p.89). The Shop page and a purchase's answer both word prices so.
pub(crate) fn price_words(copper: u64) -> String {
    [Denomination::Gp, Denomination::Sp]
        .into_iter()
        .find(|coin| copper >= coin.copper() && copper.is_multiple_of(coin.copper()))
        .map_or_else(|| format!("{copper} cp"), |coin| in_coin(copper, coin))
}

/// What each carried thing of `items` weighs and where it is packed, from the bag `bag`.
pub(crate) fn weigh_items(items: &mut [BagItem], bag: &BagView) {
    for item in items {
        let lines: Vec<_> = bag
            .lines
            .iter()
            .filter(|line| line.item == item.id)
            .collect();
        let unit = lines.iter().find_map(|line| line.unit_weight);
        let total = lines.iter().filter_map(|line| line.weight).try_fold(
            df_rules::srd_equipment_prices::Weight::ZERO,
            |sum, weight| sum.checked_add(weight),
        );
        item.weight = match (unit, total) {
            (Some(unit), Some(total)) if item.count > 1 => Some(format!("{unit} each, {total}")),
            (Some(unit), _) => Some(unit.to_string()),
            _ => None,
        };
        let packed: Vec<&str> = lines
            .iter()
            .filter_map(|line| line.container.as_deref())
            .filter_map(|container| {
                bag.containers
                    .iter()
                    .find(|known| known.container == container)
                    .map(|known| known.name.as_str())
            })
            .collect();
        item.stowed = (!packed.is_empty()).then(|| format!("In the {}", packed.join(" and the ")));
    }
}

/// The load of the bag `bag`: the total against the capacity and each container against its room.
pub(crate) fn load_of(bag: &BagView) -> BagLoad {
    BagLoad {
        weight: bag.weight.to_string(),
        capacity: bag.capacity.map(|capacity| capacity.to_string()),
        over: bag.capacity.is_some_and(|capacity| bag.weight > capacity),
        containers: bag
            .containers
            .iter()
            .map(|container| ContainerShown {
                id: container.container.clone(),
                name: container.name.clone(),
                count: container.count,
                load: container.load.to_string(),
                capacity: container
                    .weight_capacity
                    .map(|capacity| capacity.to_string()),
                full: container
                    .weight_capacity
                    .is_some_and(|capacity| container.load >= capacity)
                    || container
                        .shares
                        .as_ref()
                        .is_some_and(|shares| shares.used >= shares.most),
                shares: container
                    .shares
                    .as_ref()
                    .map(|shares| format!("{} of {}", shares.used, shares.most)),
            })
            .collect(),
        unweighed: bag
            .unweighed
            .iter()
            .map(|id| {
                bag.lines
                    .iter()
                    .find(|line| line.item == *id)
                    .map_or_else(|| id.clone(), |line| line.name.clone())
            })
            .collect(),
    }
}

/// The hero's bag (`world::inventory::bag_view`), or none before they have an inventory. Another
/// refusal is one `SEAT pages_bag_refused` line and no load.
async fn bag_of(state: &AppState, world: &WorldDocument, seat: u64, hero: &str) -> Option<BagView> {
    match crate::world::inventory::bag_view_in(state, world, hero).await {
        Ok(bag) => Some(bag),
        Err(InventoryError::UnknownOwner { .. }) => None,
        Err(error) => {
            state.record_line(format!(
                "SEAT pages_bag_refused seat={seat} reason={}",
                error.key()
            ));
            None
        }
    }
}

/// The shop `view` as the phone shows it, its keeper named as the hero knows them.
pub(crate) fn shop_shown(view: ShopView, keeper: String) -> ShopShown {
    ShopShown {
        id: view.keeper,
        keeper,
        lines: view
            .lines
            .into_iter()
            .map(|line| StockShown {
                price: if line.per > 1 {
                    format!("{} for {}", price_words(line.price.copper()), line.per)
                } else {
                    price_words(line.price.copper())
                },
                weight: line.unit_weight.map(|weight| weight.to_string()),
                item: line.item,
                name: line.name,
                in_stock: line.in_stock,
                per: line.per,
                buyable: line.buyable,
            })
            .collect(),
    }
}

/// The shops among the people `here` (`world::inventory::shop_view`: a keeper whose inventory is
/// a shop), each named as the hero knows its keeper.
async fn shops_of(
    state: &Arc<AppState>,
    world: &WorldDocument,
    hero: &str,
    here: Vec<String>,
) -> Vec<ShopShown> {
    let mut views = Vec::new();
    for id in here {
        if let Ok(view) = crate::world::inventory::shop_view_in(world, &id) {
            views.push(view);
        }
    }
    let ids = views.iter().map(|view| view.keeper.clone()).collect();
    let named = people_of(state, hero, ids).await;
    views
        .into_iter()
        .map(|view| {
            let keeper = named
                .iter()
                .find(|person| person.id == view.keeper)
                .map_or_else(|| view.keeper.clone(), |person| person.name.clone());
            shop_shown(view, keeper)
        })
        .collect()
}

/// The wares the keepers `keepers` sell, each with its price in the keeper's coin.
fn wares_of(world: &WorldDocument, keepers: &[String]) -> Vec<Ware> {
    keepers
        .iter()
        .flat_map(|keeper| {
            let stock = crate::world::inventory::inventory_in(world, keeper);
            let coin = counting_coin(&stock).unwrap_or(Denomination::Cp);
            stock
                .into_iter()
                .filter(|item| item.count > 0 && item.coin.is_none())
                .filter_map(move |item| {
                    let price = item.price_cp?;
                    Some(Ware {
                        keeper: keeper.clone(),
                        id: item.id,
                        name: item.name,
                        price: format!("{} each", in_coin(price, coin)),
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Returns the ordered display names of intermediate stops along the shortest open route from
/// `view.party_location` to `target_id` when the destination is two or more hops away (`V31`).
/// Returns an empty list for the current location, direct one-hop neighbors, or unreachable nodes.
pub(crate) fn multi_hop_via_names(
    view: &crate::world::atlas::AtlasPlayerView,
    target_id: &str,
) -> Vec<String> {
    let start = view.party_location.as_str();
    if start.is_empty() || target_id.is_empty() || start == target_id {
        return Vec::new();
    }
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);

    let mut found = false;
    while let Some(current) = queue.pop_front() {
        for edge in &view.edges {
            if !edge.state.is_traversable() {
                continue;
            }
            let next = if edge.from == current {
                Some(edge.to.as_str())
            } else if edge.bidirectional && edge.to == current {
                Some(edge.from.as_str())
            } else {
                None
            };
            let Some(next) = next else {
                continue;
            };
            if visited.insert(next) {
                parent.insert(next, current);
                if next == target_id {
                    found = true;
                    break;
                }
                queue.push_back(next);
            }
        }
        if found {
            break;
        }
    }
    if !found {
        return Vec::new();
    }

    let mut reverse_hops: Vec<&str> = Vec::new();
    let mut cursor = target_id;
    while let Some(&prev) = parent.get(cursor) {
        if prev == start {
            break;
        }
        reverse_hops.push(prev);
        cursor = prev;
    }
    reverse_hops.reverse();
    reverse_hops
        .into_iter()
        .filter_map(|id| {
            view.places
                .iter()
                .find(|place| place.id == id)
                .map(|place| place.name.clone())
        })
        .collect()
}

/// Test-only default-prefix convenience wrapper over [`atlas_places_and_edges_with_prefix`]
/// used by `seat_pages_tests.rs`.
#[cfg(test)]
pub(crate) fn atlas_places_and_edges(
    atlas: &crate::world::atlas::WorldAtlas,
    shown_backdrop: Option<&str>,
) -> (Vec<MapPlace>, Vec<MapEdge>, Option<String>) {
    atlas_places_and_edges_with_prefix(atlas, shown_backdrop, "Via ")
}

/// Projects the active [`crate::world::atlas::WorldAtlas`] through strict server-side fog-of-war
/// (`WorldAtlas::project_for_player`) into phone map nodes and canonical edges, using the
/// hot-reloaded `multi_hop_via_prefix` from `journal_policy.lua` (default `"Via "`).
pub(crate) fn atlas_places_and_edges_with_prefix(
    atlas: &crate::world::atlas::WorldAtlas,
    shown_backdrop: Option<&str>,
    multi_hop_via_prefix: &str,
) -> (Vec<MapPlace>, Vec<MapEdge>, Option<String>) {
    let via_prefix = if multi_hop_via_prefix.is_empty() {
        "Via "
    } else {
        multi_hop_via_prefix
    };
    let view = atlas.project_for_player();
    let edges: Vec<MapEdge> = view
        .edges
        .iter()
        .map(|edge| MapEdge {
            id: edge.id.clone(),
            from: edge.from.clone(),
            to: edge.to.clone(),
            label: edge.label.clone(),
            state: edge.state.key().to_owned(),
            lock_reason: edge.lock_reason.clone(),
        })
        .collect();
    let via_by_place: BTreeMap<String, Vec<String>> = view
        .places
        .iter()
        .filter(|place| place.reachable && !place.here)
        .filter_map(|place| {
            let via = multi_hop_via_names(&view, &place.id);
            (!via.is_empty()).then(|| (place.id.clone(), via))
        })
        .collect();
    let mut here_name = None;
    let places: Vec<MapPlace> = view
        .places
        .into_iter()
        .map(|place| {
            if place.here {
                here_name = Some(place.name.clone());
            }
            let refused = if place.here || place.reachable {
                None
            } else {
                edges
                    .iter()
                    .find(|edge| {
                        (edge.from == place.id || edge.to == place.id)
                            && edge.state != "open"
                            && edge.lock_reason.is_some()
                    })
                    .and_then(|edge| edge.lock_reason.clone())
                    .or_else(|| Some("No open route leads there right now.".to_owned()))
            };
            let plate = place.plate.or_else(|| {
                place
                    .here
                    .then(|| shown_backdrop.map(str::to_owned))
                    .flatten()
            });
            let rumor_note = match (place.rumor_note, via_by_place.get(&place.id)) {
                (note, None) => note,
                (None, Some(via)) => Some(format!("{via_prefix}{}", via.join(" → "))),
                (Some(existing), Some(via)) => {
                    let preview = format!("{via_prefix}{}", via.join(" → "));
                    if existing.contains(&preview) {
                        Some(existing)
                    } else {
                        Some(format!("{existing} · {preview}"))
                    }
                }
            };
            MapPlace {
                id: place.id,
                name: place.name,
                plate,
                here: place.here,
                refused,
                card: None,
                x: Some(place.x),
                y: Some(place.y),
                visibility: Some(place.visibility.key().to_owned()),
                summary: (!place.summary.is_empty()).then_some(place.summary),
                rumor_note,
                npcs: place.npcs,
                open_hooks: place.open_hooks,
                parent_id: place.parent_id,
                reachable: place.reachable,
            }
        })
        .collect();
    (places, edges, here_name)
}

/// Bridges active unresolved clues (`!worked_out`) into `places`'s `open_hooks` when no place has
/// dedicated spine/atlas leads yet (`V-UX02`), so `Story → Leads` surfaces active referrals
/// instead of showing `"No open leads logged yet"`.
fn bridge_open_clues_into_leads(
    places: &mut [MapPlace],
    live_clues: &[df_playground::clues::ClueNote],
) {
    if places.iter().any(|place| !place.open_hooks.is_empty()) {
        return;
    }
    let target_idx = places.iter().position(|place| place.here).unwrap_or(0);
    let Some(target_place) = places.get_mut(target_idx) else {
        return;
    };
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for clue in live_clues {
        if clue.worked_out {
            continue;
        }
        let name = clue.name.trim();
        let detail = clue.detail.trim();
        if name.is_empty() && detail.is_empty() {
            continue;
        }
        let entry = if name.is_empty() {
            detail.to_owned()
        } else if detail.is_empty() {
            name.to_owned()
        } else if detail
            .to_ascii_lowercase()
            .starts_with(&name.to_ascii_lowercase())
        {
            detail.to_owned()
        } else {
            format!("{name}: {detail}")
        };
        let norm = crate::seat::live_state::normalize_clue_key(&entry);
        if !norm.is_empty() && seen.insert(norm) {
            target_place.open_hooks.push(entry);
        }
    }
}

/// Populates `things` for the phone's "Look closer" tab from the active Living Atlas location's
/// architectural zones/landmarks, discovered features, open investigation hooks, and live clues
/// (`#28`), deduplicated by id and normalized display name.
fn extend_inspectable_things_from_atlas(
    things: &mut Vec<Thing>,
    atlas: &crate::world::atlas::WorldAtlas,
    live_clues: &[df_playground::clues::ClueNote],
) {
    let mut push_unique = |id: String, name: String, look: String, picture: Option<String>| {
        let name_trimmed = name.trim();
        let id_trimmed = id.trim();
        if name_trimmed.is_empty() || id_trimmed.is_empty() {
            return;
        }
        let norm_name = crate::seat::live_state::normalize_clue_key(name_trimmed);
        if things.iter().any(|existing| {
            existing.id.eq_ignore_ascii_case(id_trimmed)
                || (!norm_name.is_empty()
                    && crate::seat::live_state::normalize_clue_key(&existing.name) == norm_name)
        }) {
            return;
        }
        things.push(Thing {
            id: id_trimmed.to_owned(),
            name: name_trimmed.to_owned(),
            look: Some(if look.trim().is_empty() {
                name_trimmed.to_owned()
            } else {
                look.trim().to_owned()
            }),
            picture,
        });
    };

    if let Some(node) = atlas.current_node() {
        if let Some(blueprint) = node.room_blueprint.as_ref() {
            for zone in &blueprint.zones {
                push_unique(
                    format!("zone:{}", zone.id),
                    zone.name.clone(),
                    zone.description.clone(),
                    None,
                );
            }
            for (idx, feature) in blueprint.discovered_features.iter().enumerate() {
                let (head, detail) = split_inspectable_label(feature);
                push_unique(format!("feature:{idx}"), head, detail, None);
            }
        }
        for (idx, hook) in node.open_hooks.iter().enumerate() {
            let (head, detail) = split_inspectable_label(hook);
            push_unique(format!("hook:{idx}"), head, detail, None);
        }
    }

    for clue in live_clues {
        push_unique(
            format!("clue:{}", clue.id),
            clue.name.clone(),
            clue.detail.clone(),
            clue.picture.clone(),
        );
    }
}

fn strip_room_intro_prefix(text: &str) -> (&str, bool) {
    let lower = text.to_ascii_lowercase();
    for prefix in ["there is ", "there are ", "here is ", "here are ", "it has "] {
        if lower.starts_with(prefix) {
            return (text[prefix.len()..].trim_start(), true);
        }
    }
    if lower.starts_with("the ") {
        let mut cursor = "the ".len();
        let bytes = lower.as_bytes();
        let mut subject_words = 0usize;
        while cursor < bytes.len() && subject_words < 4 {
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            let word_start = cursor;
            while cursor < bytes.len() && !bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if word_start == cursor {
                break;
            }
            let word = &lower[word_start..cursor];
            if subject_words >= 1
                && matches!(
                    word,
                    "has" | "have" | "holds" | "contains" | "features" | "boasts" | "shows"
                )
            {
                let rest = text[cursor..].trim_start();
                if !rest.is_empty() {
                    return (rest, true);
                }
            }
            subject_words += 1;
        }
    }
    (text, false)
}

fn split_inspectable_label(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    for sep in [": ", " — ", " - "] {
        if let Some((head, rest)) = trimmed.split_once(sep) {
            let head = head.trim();
            let rest = rest.trim();
            if !head.is_empty() && !rest.is_empty() && head.chars().count() <= 48 {
                return (head.to_owned(), rest.to_owned());
            }
        }
    }

    let (candidate, stripped_intro) = strip_room_intro_prefix(trimmed);
    let first_clause = candidate
        .split([',', ';', '.', '—', '–', '('])
        .next()
        .map(str::trim)
        .filter(|clause| !clause.is_empty())
        .unwrap_or(candidate);

    let mut words: Vec<&str> = first_clause.split_whitespace().collect();
    if (stripped_intro || words.len() > 5)
        && words.len() > 2
        && (words[0].eq_ignore_ascii_case("a")
            || words[0].eq_ignore_ascii_case("an")
            || words[0].eq_ignore_ascii_case("the"))
    {
        words.remove(0);
    }
    if words.len() > 5 {
        words.truncate(5);
        while words.len() > 2
            && words.last().is_some_and(|w| {
                matches!(
                    w.trim_end_matches(|c: char| !c.is_alphanumeric())
                        .to_ascii_lowercase()
                        .as_str(),
                    "a" | "an"
                        | "the"
                        | "of"
                        | "in"
                        | "on"
                        | "at"
                        | "to"
                        | "for"
                        | "with"
                        | "by"
                        | "from"
                        | "and"
                        | "or"
                        | "but"
                        | "that"
                        | "which"
                        | "into"
                        | "near"
                        | "under"
                        | "over"
                        | "has"
                        | "have"
                        | "is"
                        | "are"
                        | "was"
                        | "were"
                )
            })
        {
            words.pop();
        }
    }

    let joined = words
        .join(" ")
        .trim_end_matches(['.', ',', ';', ':'])
        .trim()
        .to_owned();
    let mut chars = joined.chars();
    let name = match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => trimmed.to_owned(),
    };
    (name, trimmed.to_owned())
}

/// Reconciles the live shared clue board against `<players_dir>/clues-state.json` so persisted
/// evidence pictures, combined clues, and dismissed tombstones survive Storyteller lead syncs
/// (`ALPHA-125` / `ALPHA-126` / `ALPHA-135`). No-op when nothing changed.
pub(crate) async fn reconcile_live_clues(state: &Arc<AppState>) {
    let reader = Arc::clone(state);
    let saved = run_blocking(
        move || {
            let mut clues = crate::seat::live_state::load_clues_state(&reader);
            clues.prune_missing_media(&media_directory(reader.playground().files()));
            Ok::<_, ()>(clues)
        },
        (),
    )
    .await
    .unwrap_or_default();
    if saved.notes.is_empty() && saved.dismissed_clues.is_empty() && saved.absorbed_ids.is_empty() {
        return;
    }
    let current = match state.playground().snapshot().scene.clues {
        Edit::Set(board) => board.notes,
        Edit::Keep | Edit::Clear => Vec::new(),
    };
    let journal_policy = state
        .narrative()
        .lua_runtime()
        .eval_journal_policy(Some(state.as_ref()))
        .unwrap_or_default();
    let (reconciled, changed) = saved.reconcile_board_notes_with_policy(&current, &journal_policy);
    if !changed {
        return;
    }
    let change = if reconciled.is_empty() {
        df_playground::scene::SceneChange::ClearClues {}
    } else {
        df_playground::scene::SceneChange::Clues { notes: reconciled }
    };
    let _ = crate::playground::apply_scene_changes(state, vec![change]).await;
}

/// `GET PLAY_SEAT_PAGES`.
pub(crate) async fn pages(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let (seat, hero) = seat_character(&state, &headers).await?;
        reconcile_live_clues(&state).await;
        let ask = state.seats().talk().ask_of(seat).cloned();
        // Everything the page says about what the hero and the shops hold is read from this one
        // snapshot: a purchase that commits while the page is built cannot show the old bag
        // beside the depleted shop. If a seated hero's inventory is missing from the live world
        // (e.g. a legacy session resumed before `world-state.json` existed), self-heal it once
        // before capturing the page snapshot (`ALPHA-108`).
        let mut world = state.world_book().snapshot();
        if !world.inventories.contains_key(&hero)
            && crate::creation::hydrate_missing_hero_inventory(&state, &hero).await
        {
            world = state.world_book().snapshot();
        }
        let (reader, owner, held) = (Arc::clone(&state), hero.clone(), Arc::clone(&world));
        let (place, (items, purse), offered, wares) = run_blocking(
            move || {
                let offered = crate::world::place_items(&reader);
                let wares = wares_of(&held, &keeper_ids(&offered));
                Ok::<_, ()>((
                    crate::world::active_place_name(&reader),
                    items_of(&reader, &held, &owner),
                    offered,
                    wares,
                ))
            },
            (),
        )
        .await
        .unwrap_or_default();
        let mut items = items;
        let bag = bag_of(&state, &world, seat, &hero).await;
        if let Some(bag) = &bag {
            weigh_items(&mut items, bag);
        }
        let scene = scene_ids(&state).await;
        let mut here = keeper_ids(&offered);
        for id in &scene {
            if !here
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(id))
            {
                here.push(id.clone());
            }
        }
        let shops = shops_of(&state, &world, &hero, here).await;
        let keepers = people_of(&state, &hero, keeper_ids(&offered)).await;
        let people = people_of(&state, &hero, scene).await;
        // After a crossing the map shows only the places of the region the party is in.
        let reader = Arc::clone(&state);
        let region = run_blocking(move || Ok::<_, ()>(crate::world::region_of(&reader)), ())
            .await
            .unwrap_or_default();
        let (kept, in_region) = kept_of(
            &state,
            &hero,
            region.as_ref().map(|region| region.id.as_str()),
        )
        .await?;
        // The Hero and Roll pages: the hero's sheet when it was built in creation. A record that
        // could not be read leaves the pages without it, and says so in the log.
        let sheet = match crate::creation::hero_sheet(&state, seat).await {
            Ok(sheet) => sheet,
            Err(error) => {
                state.record_line(format!(
                    "CREATION refused route=pages error={}",
                    error.key()
                ));
                None
            }
        };
        let shown = backdrop(&state);
        let shown_scene_media = shown
            .as_ref()
            .filter(|image| image.plate != PlateKind::CloseUp)
            .map(|image| image.media.as_str());
        let journal_policy = state
            .narrative()
            .lua_runtime()
            .eval_journal_policy(Some(state.as_ref()))
            .unwrap_or_default();
        let atlas_snapshot = state.narrative().atlas_snapshot();
        let (place, mut places, edges) = if let Some(atlas) = atlas_snapshot.as_ref() {
            let (places, edges, atlas_place) = atlas_places_and_edges_with_prefix(
                atlas,
                shown_scene_media,
                &journal_policy.multi_hop_via_prefix,
            );
            (atlas_place.or(place), places, edges)
        } else {
            let mut places =
                places_of(&kept, in_region.as_deref(), shown_scene_media, ask.as_ref());
            if places.is_empty()
                && let Some(backdrop) = shown
                    .as_ref()
                    .filter(|image| image.plate != PlateKind::CloseUp)
            {
                let name = place
                    .clone()
                    .or_else(|| backdrop.caption.clone())
                    .unwrap_or_else(|| "Current scene".to_owned());
                places.push(MapPlace {
                    id: "current".to_owned(),
                    name,
                    plate: Some(backdrop.media.clone()),
                    here: true,
                    refused: None,
                    card: None,
                    ..MapPlace::default()
                });
            }
            (place, places, Vec::new())
        };
        let live_clues = match state.playground().snapshot().scene.clues {
            Edit::Set(board) => board.notes,
            Edit::Keep | Edit::Clear => Vec::new(),
        };
        if journal_policy.bridge_open_clues_to_leads {
            bridge_open_clues_into_leads(&mut places, &live_clues);
        }
        let mut things: Vec<Thing> = offered
            .into_iter()
            .map(|item| Thing {
                id: item.id,
                name: item.name,
                look: item.look,
                picture: item.picture,
            })
            .collect();
        if let Some(atlas) = atlas_snapshot.as_ref() {
            extend_inspectable_things_from_atlas(&mut things, atlas, &live_clues);
        }
        if let Ok(engine) = state.engine() {
            crate::seat::table::withheld_gate(engine, seat, false).await?;
        }
        Ok::<_, PagesError>(SeatPages {
            place,
            items,
            purse,
            wares,
            keepers,
            people,
            kept,
            places,
            edges,
            things,
            insert: shown
                .as_ref()
                .filter(|image| image.plate == PlateKind::CloseUp)
                .map(|image| Shown {
                    picture: image.media.clone(),
                    caption: image.caption.clone(),
                }),
            show: shown.is_some_and(|image| image.plate == PlateKind::Show),
            sheet,
            load: bag.as_ref().map(load_of),
            shops,
        })
    }
    .await;
    reply(result)
}

/// What a note keeps: its kind, title, words and pictures.
type NoteParts = (KeptKind, String, String, Vec<String>);

/// What the note `ask` keeps, as `hero` knows it.
async fn parts_of(
    state: &Arc<AppState>,
    hero: &str,
    ask: NoteAsk,
) -> Result<NoteParts, PagesError> {
    Ok(match ask {
        NoteAsk::Write { text } => {
            let text = text.trim().to_owned();
            if text.is_empty() {
                return Err(SeatError::EmptyLine.into());
            }
            (KeptKind::Note, "My note".to_owned(), text, Vec::new())
        }
        NoteAsk::Keep { line } => {
            let heard = state.seats().talk().story_lines(hero);
            let said = heard
                .into_iter()
                .find(|said| said.id == line)
                .ok_or(PagesError::UnknownLine { line })?;
            let title = crate::seat::routes::speaker_name(state, hero, &said).await;
            (KeptKind::Note, title, said.text, Vec::new())
        }
        NoteAsk::Snap => {
            let image = backdrop(state).ok_or(PagesError::NothingShown)?;
            let reader = Arc::clone(state);
            let place = run_blocking(
                move || Ok::<_, ()>(crate::world::active_place_name(&reader)),
                (),
            )
            .await
            .ok()
            .flatten();
            let present = people_of(state, hero, scene_ids(state).await).await;
            let mut description = image
                .caption
                .clone()
                .unwrap_or_else(|| "What the main screen showed.".to_owned());
            if !present.is_empty() {
                let names: Vec<String> = present.into_iter().map(|person| person.name).collect();
                description.push_str(&format!(" With: {}.", names.join(", ")));
            }
            let title = place.unwrap_or_else(|| "The main screen".to_owned());
            (KeptKind::Snap, title, description, vec![image.media])
        }
    })
}

/// Keeps a note in the seat's notebook (`SeatAction::Note`): the memory API's own id. One `SEAT
/// note_kept seat= kind= id=` line, or `SEAT note_refused error=`.
pub(crate) async fn keep_note(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    ask: NoteAsk,
) -> Result<NoteKept, PagesError> {
    let result = async {
        let (seat, hero) = (caller.seat(), caller.character()?.to_owned());
        let note = ask.key();
        let (kind, title, description, pictures) = parts_of(state, &hero, ask).await?;
        let owner = hero.clone();
        // The id is the memory API's own: the kind and the next `seq`, given in its store.
        let put = keep_next(state, &hero, kind.key(), move |id| MemoryDraft {
            id,
            owner,
            kind: kind.key().to_owned(),
            title,
            description,
            place: None,
            pictures,
            links: Vec::new(),
            tags: Vec::new(),
            created_by: Some(MADE_BY_PHONE.to_owned()),
        })
        .await?;
        state.record_line(format!(
            "SEAT note_kept seat={seat} kind={note} id={}",
            put.memory.id
        ));
        Ok::<_, PagesError>(NoteKept { id: put.memory.id })
    }
    .await;
    if let Err(error) = &result {
        state.record_line(format!("SEAT note_refused error={}", error_key(error)));
    }
    result
}

fn error_key(error: &PagesError) -> &'static str {
    match error {
        PagesError::Memory { cause } => cause.key(),
        other => other.kind().key(),
    }
}

/// What a seat's hands did with a thing, as its audit word.
fn bag_word(act: &BagAct) -> &'static str {
    match act {
        BagAct::Use { .. } => "use",
        BagAct::Drop { .. } => "drop",
        BagAct::Give { .. } => "give",
        BagAct::Sell { .. } => "sell",
    }
}

/// The terms `hero` offers `to` for one of `item`: nothing back for a gift; for a sale, the
/// buyer's coins that make its price exactly (`world::inventory::exact_coins`: no change is given
/// in a deal).
fn offer_terms(
    state: &AppState,
    (item, to): (&InventoryItem, &str),
    sell: bool,
) -> Result<Vec<crate::world::ItemCount>, PagesError> {
    if !sell {
        return Ok(Vec::new());
    }
    let price = item.price_cp.ok_or_else(|| PagesError::NoPrice {
        item: item.id.clone(),
    })?;
    let purse = crate::world::inventory_of(state, to);
    if counting_coin(&purse).is_none() {
        return Err(PagesError::NoCoin { to: to.to_owned() });
    }
    exact_coins(to, &purse, Price::from_copper(price))
        .map_err(|cause| PagesError::Inventory { cause })?
        .ok_or_else(|| PagesError::NoExactCoin { to: to.to_owned() })
}

/// What the seat's hands do (`SeatAction::Bag`) with a thing its character carries. Using one
/// (used up unless it is kept) or dropping one changes the bag at once, with a line in the story.
/// Giving or selling one opens terms with someone present (`world::settle_deal`, the deal's one
/// transfer once they take it in their own line) and puts the offer in the seat's inbox as its
/// talk to them, so the table hands them the turn. One `SEAT bag seat= act= item=` line.
pub(crate) async fn bag_act(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    said: u64,
    act: BagAct,
) -> Result<BagDone, PagesError> {
    let result = async {
        let (seat, hero) = (caller.seat(), caller.character()?.to_owned());
        // The seat's `said` names a use or a drop to the world, with who holds it and what it
        // asks: a repeat (after a lost answer or a restart) is answered from the first and moves
        // nothing, even when the thing is no longer carried.
        let operation = match &act {
            BagAct::Use { item } | BagAct::Drop { item } => Some(
                crate::world::document::OperationKey::new(
                    &format!("seat-{seat}-said-{said}"),
                    "bag",
                    &caller.record.key,
                    &(bag_word(&act), item),
                )
                .map_err(|_| InventoryError::InvalidOperation)
                .map_err(|cause| PagesError::Inventory { cause })?
                .ordered_by_said(said),
            ),
            BagAct::Give { .. } | BagAct::Sell { .. } => None,
        };
        if let Some(operation) = &operation
            && let Some(applied) = crate::world::recorded_change(state, operation)
                .map_err(|cause| PagesError::Inventory { cause })?
        {
            return Ok(BagDone {
                count: applied.first().map_or(0, |applied| applied.after),
                offered: false,
            });
        }
        if !state
            .world_book()
            .snapshot()
            .inventories
            .contains_key(&hero)
        {
            let _ = crate::creation::hydrate_missing_hero_inventory(state, &hero).await;
        }
        let (reader, owner) = (Arc::clone(state), hero.clone());
        let held = run_blocking(
            move || Ok::<_, ()>(crate::world::inventory_of(&reader, &owner)),
            (),
        )
        .await
        .unwrap_or_default();
        let wanted = match &act {
            BagAct::Use { item }
            | BagAct::Drop { item }
            | BagAct::Give { item, .. }
            | BagAct::Sell { item, .. } => item.clone(),
        };
        let item = held
            .into_iter()
            .find(|held| held.id == wanted && held.count > 0)
            .ok_or_else(|| PagesError::NotCarried {
                item: wanted.clone(),
            })?;
        let name = crate::seat::routes::hero_name(state, &hero).await;
        state.record_line(format!(
            "SEAT bag seat={seat} act={} item={}",
            bag_word(&act),
            item.id
        ));
        let done = match act {
            BagAct::Use { .. } | BagAct::Drop { .. } => {
                let using = matches!(act, BagAct::Use { .. });
                // A dropped thing goes onto the ground of the place, where it can be picked back
                // up; a used one is used up, unless it is kept (a tool).
                // The seat's claim is made before the work and checked again where the change is
                // committed; the commit waits on the owner, so it runs off the async workers.
                let claim = match state.engine() {
                    Ok(engine) => Some(engine.seat_claim(seat).await.map_err(SeatError::from)?),
                    Err(_) => None,
                };
                let operation = operation.ok_or(PagesError::NothingShown)?;
                let (writer, owner, item_id) = (Arc::clone(state), hero.clone(), item.id.clone());
                let applied = match (using, item.usage == crate::world::ItemUse::Kept) {
                    (true, true) => None,
                    (true, false) => Some(
                        run_blocking(
                            move || {
                                crate::world::change_own(
                                    &writer,
                                    &owner,
                                    crate::world::InventoryChange::Consume {
                                        item: item_id,
                                        count: 1,
                                        why: "used".to_owned(),
                                    },
                                    (claim, Some(operation)),
                                )
                            },
                            crate::world::InventoryError::Stopped,
                        )
                        .await,
                    ),
                    (false, _) => Some(
                        run_blocking(
                            move || {
                                crate::world::drop_own(
                                    &writer,
                                    &owner,
                                    &item_id,
                                    1,
                                    (claim, Some(operation)),
                                )
                            },
                            crate::world::InventoryError::Stopped,
                        )
                        .await,
                    ),
                };
                let count = match applied {
                    Some(applied) => applied
                        .map_err(|cause| PagesError::Inventory { cause })?
                        .first()
                        .map_or(item.count, |applied| applied.after),
                    None => item.count,
                };
                let verb = if using { "uses" } else { "drops" };
                state
                    .seats()
                    .hear(None, &format!("{name} {verb} the {}.", item.name));
                BagDone {
                    count,
                    offered: false,
                }
            }
            BagAct::Give { ref to, .. } | BagAct::Sell { ref to, .. } => {
                let present = listener_ids(state).await;
                if !present.contains(to) {
                    return Err(SeatError::UnknownListener { to: to.clone() }.into());
                }
                // Terms already open with them are answered first (or countered in a line).
                if state.deals().between(&hero, to).is_some() {
                    return Err(PagesError::OfferOpen { to: to.clone() });
                }
                let selling = matches!(act, BagAct::Sell { .. });
                let deal = crate::world::DealRecord {
                    with: to.clone(),
                    state: crate::world::DealState::Offer,
                    gives: vec![crate::world::ItemCount {
                        item: item.id.clone(),
                        count: 1,
                    }],
                    gets: offer_terms(state, (&item, to), selling)?,
                };
                if let Some(detail) = crate::world::deal_miss(state, &hero, &deal, &present) {
                    return Err(PagesError::OfferRefused { detail });
                }
                // The terms are opened here, in code, exactly as the Bag gave them; the story says
                // so, and no line goes to a judge that could read other terms into it. They take
                // or turn down the open terms in their own next line.
                crate::world::settle_deal(state, &hero, &deal, &present);
                let other = crate::seat::routes::hero_name(state, to).await;
                let words = if selling {
                    format!("{name} offers {other} the {} for its price.", item.name)
                } else {
                    format!("{name} offers {other} the {}.", item.name)
                };
                state.seats().hear(None, &words);
                BagDone {
                    count: item.count,
                    offered: true,
                }
            }
        };
        Ok::<_, PagesError>(done)
    }
    .await;
    if let Err(error) = &result {
        state.record_line(format!("SEAT bag_refused error={}", error_key(error)));
    }
    result
}

/// The seat pages routes, for the player listener and the loopback listener.
pub(crate) fn player_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(PLAY_SEAT_PAGES, get(pages))
        .with_state(state)
}

#[cfg(all(test, feature = "dev-surfaces"))]
mod snapshot_tests;

#[cfg(all(test, feature = "dev-surfaces"))]
mod custody_tests {
    use std::sync::Arc;

    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use serde_json::Value;

    use df_playground::path::SEAT_KEY_HEADER;
    use df_playground::seat::wire::hex_digits;
    use df_table::identity::SeatId;

    use super::pages;
    use crate::engine::fence::{FenceUpdate, HoldKey};
    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};

    #[tokio::test]
    async fn withheld_seat_is_rejected_on_seat_pages() {
        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        let phone = hex_digits(&[41; 32]);
        let key_hash = KeyHash::of(&phone);
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(&key_hash, 1, Holder::Guest, "Ada", 1);
            open.books()
                .bind_persona(1, Some("hero-1"))
                .expect("binds persona");
            open.save(Book::Seats).await.expect("saves seats");
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            SEAT_KEY_HEADER,
            HeaderValue::from_str(&phone).expect("header"),
        );

        let engine = {
            let mut found = None;
            for _ in 0..1_000 {
                if let Ok(engine) = state.engine() {
                    found = Some(engine);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            found.expect("dev engine runs")
        };
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds seat 1");

        let response = pages(State(Arc::clone(state)), headers.clone()).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("reads body");
        let json: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(json["error"]["cause"]["error"], "withheld", "{json}");

        engine
            .fence(FenceUpdate::Clear { hold })
            .await
            .expect("clears hold");
        let after = pages(State(Arc::clone(state)), headers).await;
        assert_eq!(after.status(), StatusCode::OK);
    }
}

#[cfg(test)]
mod hero_slug_tests {
    use super::is_seated_hero;

    #[test]
    fn is_seated_hero_catches_hyphen_underscore_and_space_internal_slugs() {
        for slug in [
            "hero-3", "seat-3", "hero_3", "seat_3", "Hero 3", "Seat 2", "HERO_12",
        ] {
            assert!(
                is_seated_hero(&[], slug, None),
                "expected internal hero slug {slug:?} to be recognized"
            );
            assert!(
                is_seated_hero(&[], "unknown", Some(slug)),
                "expected display_name internal slug {slug:?} to be recognized"
            );
        }
        assert!(
            !is_seated_hero(&[], "sela_rook", Some("Sela Rook")),
            "regular NPC must not match"
        );
        assert!(
            !is_seated_hero(&[], "cinder_bard", Some("Hero of Oakhaven")),
            "space-separated non-numeric Hero title must not be misclassified"
        );
    }

    #[test]
    fn split_inspectable_label_extracts_concise_noun_phrase_from_room_sentences() {
        use super::split_inspectable_label;

        let (title, detail) = split_inspectable_label(
            "The registry has tall leaded windows, a worn oak counter, and a thick register.",
        );
        assert_eq!(title, "Tall leaded windows");
        assert_eq!(
            detail,
            "The registry has tall leaded windows, a worn oak counter, and a thick register."
        );

        let (title, detail) =
            split_inspectable_label("Worn oak counter: scarred with ink stains");
        assert_eq!(title, "Worn oak counter");
        assert_eq!(detail, "scarred with ink stains");

        let (title, _) = split_inspectable_label(
            "There is a rusted iron grate bolted to the mossy flagstones.",
        );
        assert_eq!(title, "Rusted iron grate bolted");
    }
}

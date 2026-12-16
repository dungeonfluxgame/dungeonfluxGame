//! Scene cast discovery, Talk-picker people projection, and listener target resolution.

use std::sync::Arc;

use df_playground::overlay::Edit;
use df_playground::pages::wire::Person;

use super::in_library;
use crate::blocking::run_blocking;
use crate::state::AppState;

/// A live talkable character discovered from runtime state (Living Atlas room occupants,
/// SAM3-identified TV backdrop regions, or seated party heroes) when no static on-disk persona
/// file exists for them.
#[derive(Debug, Clone)]
pub(crate) struct LivePerson {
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
pub(crate) fn is_seated_hero(
    heroes: &[LivePerson],
    label: &str,
    display_name: Option<&str>,
) -> bool {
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
pub(crate) fn keeper_ids(offered: &[crate::world::PlaceItem]) -> Vec<String> {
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
pub(crate) async fn scene_ids(state: &AppState) -> Vec<String> {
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

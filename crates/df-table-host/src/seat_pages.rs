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

mod atlas;
mod bag;
mod error;
mod journal;
mod people;
#[cfg(all(test, feature = "dev-surfaces"))]
mod snapshot_tests;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;

use df_playground::fixture::{ImageRef, PlateKind};
use df_playground::overlay::Edit;
use df_playground::pages::wire::{MapPlace, SeatPages, Shown, Thing};
use df_playground::path::PLAY_SEAT_PAGES;

pub use self::error::PagesError;

pub(crate) use self::atlas::multi_hop_via_names;
pub(crate) use self::bag::{bag_act, price_words};
pub(crate) use self::journal::keep_note;
pub(crate) use self::people::{listener_ids, people_of, resolve_listener};

#[cfg(test)]
pub(crate) use self::atlas::{atlas_places_and_edges, places_of};
#[cfg(test)]
pub(crate) use self::bag::{load_of, shop_shown, weigh_items};
#[cfg(test)]
pub(crate) use self::journal::reconcile_live_clues;

use self::bag::{bag_of, items_of, shops_of, wares_of};
use crate::blocking::run_blocking;
use crate::dev_http::reply;
use crate::media_library::media_directory;
use crate::seat::key::SeatCaller;
use crate::seat::request::SeatError;
use crate::state::AppState;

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
pub(crate) fn backdrop(state: &AppState) -> Option<ImageRef> {
    match state.playground().scene_backdrop() {
        Edit::Set(image) => Some(image),
        Edit::Keep | Edit::Clear => None,
    }
}

/// `name` when the media library holds it.
pub(crate) fn in_library(state: &AppState, name: String) -> Option<String> {
    media_directory(state.playground().files())
        .join(&name)
        .is_file()
        .then_some(name)
}

/// `GET PLAY_SEAT_PAGES`.
pub(crate) async fn pages(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let (seat, hero) = seat_character(&state, &headers).await?;
        journal::reconcile_live_clues(&state).await;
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
                let wares = wares_of(&held, &people::keeper_ids(&offered));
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
            bag::weigh_items(&mut items, bag);
        }
        let scene = people::scene_ids(&state).await;
        let mut here = people::keeper_ids(&offered);
        for id in &scene {
            if !here
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(id))
            {
                here.push(id.clone());
            }
        }
        let shops = shops_of(&state, &world, &hero, here).await;
        let keepers = people_of(&state, &hero, people::keeper_ids(&offered)).await;
        let people = people_of(&state, &hero, scene).await;
        // After a crossing the map shows only the places of the region the party is in.
        let reader = Arc::clone(&state);
        let region = run_blocking(move || Ok::<_, ()>(crate::world::region_of(&reader)), ())
            .await
            .unwrap_or_default();
        let (kept, in_region) = journal::kept_of(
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
            let (places, edges, atlas_place) = atlas::atlas_places_and_edges_with_prefix(
                atlas,
                shown_scene_media,
                &journal_policy.multi_hop_via_prefix,
            );
            (atlas_place.or(place), places, edges)
        } else {
            let mut places =
                atlas::places_of(&kept, in_region.as_deref(), shown_scene_media, ask.as_ref());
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
            atlas::bridge_open_clues_into_leads(&mut places, &live_clues);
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
            atlas::extend_inspectable_things_from_atlas(&mut things, atlas, &live_clues);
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
            load: bag.as_ref().map(bag::load_of),
            shops,
        })
    }
    .await;
    reply(result)
}

/// The seat pages routes, for the player listener and the loopback listener.
pub(crate) fn player_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(PLAY_SEAT_PAGES, get(pages))
        .with_state(state)
}

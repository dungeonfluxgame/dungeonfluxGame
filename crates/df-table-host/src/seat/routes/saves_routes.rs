//! Adventure save-checkpoint helpers and standalone Pause & Save flow.

use std::sync::Arc;

use df_playground::scene::SceneChange;
use df_playground::seat::wire::SavedAdventureSummary;

use super::helpers::now_ms;
use crate::blocking::run_blocking;
use crate::seat::book::{Book, Books};
use crate::seat::live_state::{clear_checkpoint, load_checkpoint};
use crate::seat::request::SeatError;
use crate::seat::{saves, scenario};
use crate::state::AppState;

/// Lists all saved adventure summaries from disk on a blocking worker thread.
pub(super) async fn list_save_summaries(state: &AppState) -> Vec<SavedAdventureSummary> {
    let dir = saves::saves_directory(state);
    run_blocking(move || Ok::<_, ()>(saves::list_summaries(&dir)), ())
        .await
        .unwrap_or_default()
}

/// Snapshots the currently seated party heroes into [`saves::SavedHero`] records for durable save
/// capture (`PauseSave` and Continue recovery).
fn current_saved_heroes(books: &Books) -> Vec<saves::SavedHero> {
    let mut records = books.records().to_vec();
    records.sort_by_key(|record| record.seat);
    records
        .iter()
        .filter_map(|record| {
            let hero = books.hero(record.hero?)?;
            Some(saves::SavedHero {
                hero_id: hero.id,
                persona: record
                    .persona
                    .clone()
                    .unwrap_or_else(|| scenario::persona_of(hero.id)),
                name: hero.name.clone(),
                species: hero.species.clone(),
                class: hero.class.clone(),
                look_key: String::new(),
                portrait: hero.portrait.clone(),
                reference_sheet: hero.pack.sheet.picture().map(str::to_owned),
                vitals: None,
                backstory: hero.backstory.clone(),
                base_backstory: hero.base_backstory.clone(),
                base_picks: hero.base_picks.clone(),
                hero_revision: hero.revision,
            })
        })
        .collect()
}

/// Ensures an active or recovered `live-state.json` checkpoint is materialized in `saves/` so
/// `Continue` reliably lists the adventure even after a disconnect without an explicit Pause &
/// Save. Returns `true` when a save was newly materialized.
pub(super) async fn ensure_checkpoint_saved_for_continue(state: &Arc<AppState>) -> bool {
    let Some(checkpoint) = load_checkpoint(state) else {
        return false;
    };
    let has_progress = checkpoint.in_play
        || checkpoint.turn_number > 0
        || !checkpoint.heard.is_empty()
        || !checkpoint.story_leads.is_empty();
    if !has_progress {
        return false;
    }
    let existing = list_save_summaries(state).await;
    if !existing.is_empty() && state.seats().active_save_id().is_none() {
        return false;
    }
    let heroes = match state.seats().open().await {
        Ok(mut open) => current_saved_heroes(open.books()),
        Err(_) => Vec::new(),
    };
    let save_id = state
        .seats()
        .active_save_id()
        .unwrap_or_else(|| saves::new_save_id(now_ms()));
    let runner_state = state.seats().runner_state().unwrap_or_default();
    match saves::capture_live(state, save_id, heroes, runner_state, false).await {
        Ok(save) => {
            state.seats().set_active_save_id(Some(save.id));
            true
        }
        Err(_) => false,
    }
}

/// Pauses and saves an active standalone session (without a dev bash `Scenario`): persists the
/// story checkpoint when a story file exists (and flushes table seat state in Free Roam or the
/// lobby), stops the autonomous DM loop, clears live play chrome, posts a clear Storyteller
/// notice, and returns an in-play table cleanly to the gathering lobby.
pub(super) async fn pause_save_standalone(
    state: &Arc<AppState>,
    host_seat: u64,
    gathering: bool,
) -> Result<(), SeatError> {
    let (party_seats, heroes) = {
        let mut open = state.seats().open().await?;
        let books = open.books();
        let mut records = books.records().to_vec();
        records.sort_by_key(|record| record.seat);
        let party_seats: Vec<(u64, Option<String>)> = records
            .iter()
            .map(|record| (record.seat, record.persona.clone()))
            .collect();
        let heroes = current_saved_heroes(books);
        if gathering {
            open.save(Book::Seats).await?;
        }
        (party_seats, heroes)
    };
    let active_id = state
        .seats()
        .active_save_id()
        .unwrap_or_else(|| saves::new_save_id(now_ms()));
    let runner_state = state.seats().runner_state().unwrap_or_default();
    let saved_id = match saves::capture_live(state, active_id, heroes, runner_state, true).await {
        Ok(save) => Some(save.id),
        Err(SeatError::NothingToContinue) => None,
        Err(error) => return Err(error),
    };
    if !gathering {
        state.narrative().stop_dm_session();
        // Never wipe live checkpoints unless `capture_live` persisted a durable save (`Ok`).
        if saved_id.is_some() {
            clear_checkpoint(state);
        }
        state.seats().set_active_save_id(None);
        state.seats().set_runner_state(None);
        {
            let mut open = state.seats().open().await?;
            let mut changed = false;
            for (seat_id, persona) in &party_seats {
                if persona.is_some() {
                    let _ = open.books().bind_persona(*seat_id, None);
                    changed = true;
                }
            }
            if changed {
                open.save(Book::Seats).await?;
            }
        }
        let notice = if saved_id.is_some() {
            "Adventure paused and saved. Choose Continue from the host menu to resume."
        } else {
            "Session paused and saved. Returned to the table lobby."
        };
        {
            let mut talk = state.seats().talk();
            for (seat_id, _) in &party_seats {
                let _ = talk.drop_talk(*seat_id);
                talk.note(*seat_id, notice);
            }
        }
        let _ = crate::playground::apply_scene_changes(
            state,
            vec![
                SceneChange::ClearStory {},
                SceneChange::ClearClues {},
                SceneChange::ClearInventory {},
            ],
        )
        .await;
        let _ = crate::playground::apply_scene_changes(
            state,
            vec![SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::RoleplaySet {
                    roleplay: df_playground::lobby::change::RoleplayEdit {
                        title_remove: true,
                        ..df_playground::lobby::change::RoleplayEdit::default()
                    },
                },
            }],
        )
        .await;
        let _ =
            crate::playground::apply_scene_changes(state, vec![SceneChange::PartyClear {}]).await;
        if let Ok(engine) = state.engine() {
            let forced = engine
                .force(crate::engine::request::ForceRequest {
                    machine: df_table::lobby::MACHINE_ID.to_owned(),
                    state: "gathering".to_owned(),
                    payload: None,
                    clear_scene: true,
                })
                .await;
            if forced.is_ok() {
                let _ = crate::creation::release_start(state).await;
                state.seats().renew_code();
                crate::seat::room::open_lobby(state).await;
            }
        }
    } else {
        let notice = if saved_id.is_some() {
            "Adventure saved. Choose Continue from the host menu to resume."
        } else {
            "Table state saved. Ready whenever you want to start or continue."
        };
        state.seats().talk().note(host_seat, notice);
    }
    state.record_line_and_echo(format!(
        "SEAT standalone_paused seat={host_seat} gathering={gathering} save={}",
        saved_id.as_deref().unwrap_or("-")
    ));
    state.announce_change();
    Ok(())
}

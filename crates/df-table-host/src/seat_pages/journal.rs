//! Seat notebook memories (`kept_of`, `keep_note`) and live clue-board reconciliation.

use std::sync::Arc;

use df_playground::overlay::Edit;
use df_playground::pages::wire::{Kept, KeptKind, NoteAsk, NoteKept};

use super::backdrop;
use super::error::PagesError;
use super::people::{people_of, scene_ids};
use crate::blocking::run_blocking;
use crate::media_library::media_directory;
use crate::seat::key::SeatCaller;
use crate::seat::request::SeatError;
use crate::state::AppState;
use crate::world::memory::{MemoryDraft, MemoryError, keep_next, recent};

/// Who made a note, as the memory records it.
const MADE_BY_PHONE: &str = "phone";

/// Everything `hero` keeps of the Notebook's kinds, newest first; and, when the party is in the
/// region `region` (its id), the ids of the places kept there: a scene memory kept in a region
/// carries the region's id as a tag (`world::region`).
pub(crate) async fn kept_of(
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
        state.record_line(format!("SEAT note_refused error={}", error.error_key()));
    }
    result
}

//! Standalone live-session restoration and narrative-loop resume (`ALPHA-058`).

use std::sync::Arc;

use df_playground::clues::ClueNote;
use df_playground::fixture::PlateKind;
use df_playground::home::change::HomeEdit;
use df_playground::limits::MAXIMUM_CLUE_NOTES;
use df_playground::lobby::change::ScreenEdit;
use df_playground::overlay::{Progress, StoryMark};
use df_playground::scene::{ImageSlot, SceneChange, StoryboardInset};
use df_playground::seat::wire::AskKind;
use df_table::lobby::LobbyAction;

use super::checkpoint::{
    LiveSessionCheckpoint, load_checkpoint_wire_from_dir, load_plate_layout,
};
use super::clues::{
    MAXIMUM_CLUE_DETAIL_CHARS, MAXIMUM_CLUE_TITLE_CHARS, lead_fallback_id, lead_headline,
    load_clues_state_from_dir, normalize_clue_key, truncate_clue_text,
};
use crate::locate::{LAYOUT_DIRECTORY, check_picture_name};
use crate::media_library::media_directory;
use crate::seat::book::Book;
use crate::seat::talk::{Asking, SavedLine};
use crate::state::AppState;

/// Default prompt re-posted on resume when the checkpoint did not record a specific prompt.
const DEFAULT_RESTORED_PROMPT: &str = "What do you do next?";

/// Restores a standalone session into active play from `checkpoint`:
/// 1. Loads `seat-book.json` (restoring persisted `host_seat`) and ensures every seated player has
///    a bound persona.
/// 2. Transitions the standalone engine from `lobby` into active play with all seated players
///    joined and ready.
/// 3. Restores the Story transcript (`SeatTalk::restore_heard`) and re-posts the active `Ask` for
///    all seated players.
/// 4. Restores the TV scene backdrop (`active_plate_media`, attaching its stored SAM3
///    `<media>.layout.json` when present) and story progress badge.
///
/// Returns `true` when the checkpoint was `in_play` and restored.
pub(crate) async fn restore_live_session(
    state: &Arc<AppState>,
    checkpoint: &LiveSessionCheckpoint,
) -> bool {
    if !checkpoint.in_play {
        return false;
    }
    let _ = crate::seat::lobby::engine_started(state).await;

    // 1. Open seat book (restoring persisted host_seat) and ensure seated personas are bound.
    let (seat_ids, hero_ids) = match state.seats().open().await {
        Ok(mut open) => {
            let mut records = open.books().records().to_vec();
            records.sort_by_key(|record| record.seat);
            let mut changed = false;
            let mut seat_ids = Vec::with_capacity(records.len());
            let mut hero_ids = Vec::new();
            for record in &records {
                seat_ids.push(record.seat);
                if let Some(hero_id) = record.hero {
                    hero_ids.push(hero_id);
                }
                if record.persona.is_none() {
                    let persona = record.hero.map_or_else(
                        || format!("seat-{}", record.seat),
                        |hero_id| format!("hero-{hero_id}"),
                    );
                    if open
                        .books()
                        .bind_persona(record.seat, Some(&persona))
                        .is_ok()
                    {
                        changed = true;
                    }
                }
            }
            if changed {
                let _ = open.save(Book::Seats).await;
            }
            (seat_ids, hero_ids)
        }
        Err(_) => (Vec::new(), Vec::new()),
    };

    // 2. Seat and ready every player in the standalone engine, then transition lobby -> play.
    if let Ok(engine) = state.engine()
        && !seat_ids.is_empty()
    {
        for &seat in &seat_ids {
            let _ = crate::seat::table::sit_down(engine, seat).await;
            let _ = crate::seat::table::act(engine, seat, LobbyAction::Ready).await;
        }
        let starter = state
            .seats()
            .host_seat()
            .filter(|host| seat_ids.contains(host))
            .or_else(|| seat_ids.first().copied());
        if let Some(seat) = starter {
            let _ = crate::seat::table::act(engine, seat, LobbyAction::Start).await;
        }
    }

    // 2b. Self-heal any seated hero whose inventory is missing from `WorldBook` (`ALPHA-108`).
    for hero_id in hero_ids {
        let owner = crate::creation::rules::sheet_id(hero_id);
        if !state
            .world_book()
            .snapshot()
            .inventories
            .contains_key(&owner)
        {
            let _ = crate::creation::hydrate_missing_hero_inventory(state, &owner).await;
        }
    }

    // 3. Restore transcript lines, voice toggle, and active prompt for all seated players.
    let saved_lines: Vec<SavedLine> = checkpoint
        .heard
        .iter()
        .map(|line| SavedLine {
            speaker: line.speaker.clone(),
            text: line.text.clone(),
        })
        .collect();
    let stt_on = state.playground().snapshot().controls.stt_on;
    let wire_dir = state.seats().directory().to_path_buf();
    let (active_seat_asks, saved_visual_mode, saved_insets) =
        tokio::task::spawn_blocking(move || {
            load_checkpoint_wire_from_dir(&wire_dir)
                .map(|wire| {
                    (
                        wire.active_seat_asks,
                        wire.visual_mode,
                        wire.storyboard_insets,
                    )
                })
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default();
    {
        let mut talk = state.seats().talk();
        talk.restore_heard(&seat_ids, &saved_lines);
        if stt_on {
            for &seat in &seat_ids {
                talk.set_stt(seat, true);
            }
        }
        if !seat_ids.is_empty() {
            let shared_prompt = checkpoint
                .active_ask_prompt
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .unwrap_or(DEFAULT_RESTORED_PROMPT)
                .to_owned();
            let shared_note = checkpoint
                .active_ask_note
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            let has_distinct_seat_asks = !active_seat_asks.is_empty()
                && seat_ids
                    .iter()
                    .any(|seat| active_seat_asks.contains_key(seat));
            if has_distinct_seat_asks {
                for &seat in &seat_ids {
                    let asking = match active_seat_asks.get(&seat) {
                        Some(saved) => {
                            let prompt = {
                                let trimmed = saved.prompt.trim();
                                if trimmed.is_empty() {
                                    shared_prompt.clone()
                                } else {
                                    trimmed.to_owned()
                                }
                            };
                            let note = saved
                                .note
                                .as_deref()
                                .map(str::trim)
                                .filter(|text| !text.is_empty())
                                .map(str::to_owned)
                                .or_else(|| shared_note.clone());
                            let cards = if saved.cards.is_empty() {
                                checkpoint.active_cards.clone()
                            } else {
                                saved.cards.clone()
                            };
                            Asking {
                                kind: AskKind::Line,
                                prompt,
                                cards,
                                note,
                            }
                        }
                        None => Asking {
                            kind: AskKind::Line,
                            prompt: shared_prompt.clone(),
                            cards: checkpoint.active_cards.clone(),
                            note: shared_note.clone(),
                        },
                    };
                    talk.ask(&[seat], asking);
                }
            } else {
                talk.ask(
                    &seat_ids,
                    Asking {
                        kind: AskKind::Line,
                        prompt: shared_prompt,
                        cards: checkpoint.active_cards.clone(),
                        note: shared_note,
                    },
                );
            }
        }
    }

    // 4. Restore the TV scene fixture, backdrop plate (+ stored SAM3 layout), and story badge.
    state.seats().lobby().forget();
    let _ = crate::playground::go_fixture(state, &state.playground().files().lobby_fixture()).await;

    let files = state.playground().files();
    let media_dir = media_directory(files);
    let clues_media_dir = media_dir.clone();
    let inset_media_dir = media_dir.clone();
    let clues_dir = state.seats().directory().to_path_buf();
    let surviving_insets: Vec<StoryboardInset> = saved_insets
        .into_iter()
        .filter(|inset| {
            check_picture_name(&inset.media).is_ok() && inset_media_dir.join(&inset.media).is_file()
        })
        .collect();
    let restored_board = state
        .narrative()
        .restore_storyboard(saved_visual_mode, surviving_insets);
    let layouts_dir = files.assets().join(LAYOUT_DIRECTORY);
    let plate_candidate = checkpoint
        .active_plate_media
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && check_picture_name(name).is_ok())
        .map(str::to_owned);

    let (backdrop_media, backdrop_layout, plate_kind) = match plate_candidate {
        Some(media) if media_dir.join(&media).is_file() => {
            let media_for_task = media.clone();
            let layout = tokio::task::spawn_blocking(move || {
                load_plate_layout(&media_dir, &layouts_dir, &media_for_task)
            })
            .await
            .ok()
            .flatten();
            (media, layout, PlateKind::Room)
        }
        _ => (
            crate::narrative::OPENING_BACKDROP.to_owned(),
            None,
            PlateKind::default(),
        ),
    };
    let has_layout = backdrop_layout.is_some();

    let restored_leads = checkpoint.story_leads.clone();
    let restored_clues = tokio::task::spawn_blocking(move || {
        let mut clues = load_clues_state_from_dir(&clues_dir);
        clues.prune_missing_media(&clues_media_dir);
        let mut notes = clues.notes.clone();
        for lead in &restored_leads {
            if clues.is_lead_dismissed(lead) {
                continue;
            }
            let trimmed = lead.trim();
            if trimmed.is_empty() {
                continue;
            }
            let headline = lead_headline(trimmed);
            let norm_head = normalize_clue_key(headline);
            let already_present = notes.iter().any(|existing| {
                let norm_name = normalize_clue_key(&existing.name);
                !norm_head.is_empty() && norm_name == norm_head
            });
            if already_present {
                continue;
            }
            let base_id = lead_fallback_id(trimmed);
            let mut id = base_id.clone();
            let mut suffix = 2_u32;
            while notes.iter().any(|existing| existing.id == id) {
                id = format!("{base_id}-{suffix}");
                suffix = suffix.saturating_add(1);
            }
            notes.push(ClueNote {
                id,
                name: truncate_clue_text(headline, MAXIMUM_CLUE_TITLE_CHARS),
                detail: truncate_clue_text(trimmed, MAXIMUM_CLUE_DETAIL_CHARS),
                worked_out: false,
                picture: None,
                pictures: Vec::new(),
            });
        }
        notes.truncate(MAXIMUM_CLUE_NOTES);
        notes
    })
    .await
    .unwrap_or_default();

    let mut changes = vec![
        SceneChange::Home {
            edit: HomeEdit::Clear {},
        },
        SceneChange::Screen {
            edit: ScreenEdit::LobbyClear {},
        },
        SceneChange::Screen {
            edit: ScreenEdit::LoadingClear {},
        },
        SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: backdrop_media.clone(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: backdrop_layout,
            plate: plate_kind,
        },
    ];
    let title = checkpoint.adventure_title.trim();
    let location = checkpoint.current_location.trim();
    if !title.is_empty() || !location.is_empty() {
        changes.push(SceneChange::Story {
            mark: StoryMark {
                title: if title.is_empty() {
                    "Adventure".to_owned()
                } else {
                    title.to_owned()
                },
                progress: Some(Progress {
                    index: 1,
                    total: 1,
                    title: (!location.is_empty()).then(|| location.to_owned()),
                }),
            },
        });
    }
    let _ = crate::playground::apply_scene_changes(state, changes).await;
    if restored_board.mode.is_collage() {
        let _ = crate::playground::apply_scene_changes(
            state,
            vec![SceneChange::Storyboard {
                board: restored_board,
            }],
        )
        .await;
    }
    if !restored_clues.is_empty() {
        let _ = crate::playground::apply_scene_changes(
            state,
            vec![SceneChange::Clues {
                notes: restored_clues,
            }],
        )
        .await;
    }
    state.announce_change();
    state.record_line_and_echo(format!(
        "SEAT live_session_restored turn={} location={:?} plate={} layout={} heard={} seats={}",
        checkpoint.turn_number,
        checkpoint.current_location,
        backdrop_media,
        has_layout,
        saved_lines.len(),
        seat_ids.len()
    ));
    true
}

/// Single shared entry point for resuming a saved live session (used by both boot auto-resume in
/// `sessions.rs` and lobby Continue in `seat/routes.rs`) so the seat state, DM loop, world clock,
/// and storybook figures are ALWAYS restored together.
pub(crate) async fn restore_and_resume_live_session(
    state: &Arc<AppState>,
    checkpoint: &LiveSessionCheckpoint,
) -> bool {
    if !restore_live_session(state, checkpoint).await {
        return false;
    }
    state
        .narrative()
        .resume_from_checkpoint(state, checkpoint)
        .await;
    true
}

//! Witnessed beat log, persistent story leads, and TV/phone clue-board synchronization.

use crate::seat::live_state::{
    WitnessedBeat, load_clues_state, normalize_clue_key, save_clues_state,
};
use crate::state::AppState;
use crate::world::atlas::RoomStateDelta;
use df_playground::scene::SceneChange;
use std::sync::Arc;

use super::DmLoopState;
use super::lua_policy::eval_journal_policy;
use super::schema::{LeadAction, LeadScope, StoryLeadUpdate};

/// Maximum per-location witnessed beats retained on live session state (`ALPHA-069`).
const MAXIMUM_WITNESSED_BEATS: usize = 24;
/// Maximum same-room witnessed beats forwarded to the epistemic NPC dialogue pass (`ALPHA-069`).
pub(super) const MAXIMUM_NPC_WITNESSED_BEATS: usize = 8;
/// Maximum legitimate knowledge bullets forwarded per speaking NPC (`ALPHA-096`).
pub(super) const MAXIMUM_NPC_KNOWS: usize = 8;
/// Maximum persistent active story leads retained across turns and restarts (`ALPHA-096`,
/// `ALPHA-135`).
pub(in crate::narrative) const MAXIMUM_STORY_LEADS: usize = 64;
/// Maximum unresolved macro-plot leads forwarded to the Storyteller prompt window (`ALPHA-156`).
pub(in crate::narrative) const MAXIMUM_PROMPT_ACTIVE_LEADS: usize = 12;

pub(super) fn record_witnessed_beat(
    beats: &mut Vec<WitnessedBeat>,
    place_id: &str,
    turn: u64,
    speaker: Option<String>,
    text: &str,
    present_npcs: &[String],
) {
    let place = place_id.trim();
    let line = text.trim();
    if place.is_empty() || line.is_empty() {
        return;
    }
    beats.push(WitnessedBeat {
        place_id: place.to_owned(),
        turn,
        speaker,
        text: line.to_owned(),
        present_npcs: present_npcs.to_vec(),
    });
    if beats.len() > MAXIMUM_WITNESSED_BEATS {
        let excess = beats.len() - MAXIMUM_WITNESSED_BEATS;
        beats.drain(..excess);
    }
}

pub(in crate::narrative) fn record_story_lead(
    leads: &mut Vec<String>,
    update: Option<&str>,
) -> bool {
    let Some(trimmed) = update.map(str::trim).filter(|lead| !lead.is_empty()) else {
        return false;
    };
    let (new_head, _) = lead_headline_and_detail(trimmed);
    let new_norm_head = normalize_clue_key(&new_head);
    if leads.iter().any(|existing| {
        if existing.eq_ignore_ascii_case(trimmed) {
            return true;
        }
        if !new_norm_head.is_empty() {
            let (existing_head, _) = lead_headline_and_detail(existing);
            if normalize_clue_key(&existing_head) == new_norm_head {
                return true;
            }
        }
        false
    }) {
        return false;
    }
    leads.push(trimmed.to_owned());
    if leads.len() > MAXIMUM_STORY_LEADS {
        let excess = leads.len() - MAXIMUM_STORY_LEADS;
        leads.drain(..excess);
    }
    true
}

pub(super) fn lead_stable_id(text: &str) -> String {
    let mut hash = 0x811c_9dc5_u32;
    for byte in text.bytes().map(|b| b.to_ascii_lowercase()) {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    format!("lead-{hash:08x}")
}

fn lead_headline_and_detail(lead: &str) -> (String, String) {
    let trimmed = lead.trim();
    for sep in [": ", " — ", " - "] {
        if let Some((head, rest)) = trimmed.split_once(sep) {
            let head = head.trim();
            let rest = rest.trim();
            if !head.is_empty() && !rest.is_empty() && head.chars().count() <= 48 {
                return (head.to_owned(), rest.to_owned());
            }
        }
    }
    let headline: String = trimmed
        .split_whitespace()
        .take(5)
        .collect::<Vec<_>>()
        .join(" ");
    let headline = if headline.chars().count() > 48 {
        headline
            .chars()
            .take(48)
            .collect::<String>()
            .trim_end()
            .to_owned()
    } else if headline.is_empty() {
        "Clue".to_owned()
    } else {
        headline
    };
    (headline, trimmed.to_owned())
}

/// Maps persisted `story_leads` into validated `ClueNote` entries for the TV Clue Board and
/// per-phone Clues tab (`ALPHA-097`, `ALPHA-135`). Respects
/// `df_playground::limits::MAXIMUM_CLUE_NOTES` dynamically so `ClueBoard::check()` always passes.
pub(in crate::narrative) fn clue_notes_from_leads(
    leads: &[String],
) -> Vec<df_playground::clues::ClueNote> {
    let limit = MAXIMUM_STORY_LEADS.min(df_playground::limits::MAXIMUM_CLUE_NOTES);
    let mut notes: Vec<df_playground::clues::ClueNote> = Vec::new();
    for lead in leads.iter().take(limit) {
        let trimmed = lead.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (name, detail) = lead_headline_and_detail(trimmed);
        let norm_name = normalize_clue_key(&name);
        if !norm_name.is_empty()
            && notes
                .iter()
                .any(|existing| normalize_clue_key(&existing.name) == norm_name)
        {
            continue;
        }
        let mut id = lead_stable_id(trimmed);
        let mut suffix = 2_u32;
        while notes.iter().any(|existing| existing.id == id) {
            id = format!("{}-{suffix}", lead_stable_id(trimmed));
            suffix = suffix.saturating_add(1);
        }
        notes.push(df_playground::clues::ClueNote {
            id,
            name,
            detail,
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        });
    }
    notes
}

/// Pushes `leads` to the shared TV Clue Board (`SceneChange::Clues`) so both the TV Clue widget
/// and player phones' Clues tab track newly discovered Free Roam clues (`ALPHA-097`). Skips
/// redundant pushes when the live TV clue board already shows the exact same notes (`ALPHA-138`).
pub(in crate::narrative) async fn sync_clue_board(app: &Arc<AppState>, leads: &[String]) {
    let notes = clue_notes_from_leads(leads);
    if notes.is_empty() {
        return;
    }
    if matches!(
        app.playground().snapshot().scene.clues,
        df_playground::overlay::Edit::Set(ref existing) if existing.notes == notes
    ) {
        return;
    }
    let count = notes.len();
    let change = SceneChange::Clues { notes };
    if crate::playground::apply_scene_changes(app, vec![change])
        .await
        .is_ok()
    {
        app.record_line(format!("NARRATIVE clues_board_updated notes={count}"));
    }
}

/// Routes a closed-schema [`StoryLeadUpdate`] through the Macro vs. Tactical Clue Gate
/// (`ALPHA-156`):
/// - `LeadScope::TacticalDetail`: appended strictly to `current_room.state_changes` and NEVER
///   added to `state.story_leads` or the TV/Phone Clue Board.
/// - `LeadScope::MacroPlot`: respects `PersistedCluesState::is_dismissed`, upserts in place by
///   `lead_key` / normalized headline (`Add` / `Update`), or marks `worked_out = true` (`Resolve`).
///
/// Falls back to legacy `story_lead_update` only when `lead_update` is `None`.
pub(in crate::narrative) async fn apply_lead_update(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    active_place_id: &str,
    lead_update: Option<&StoryLeadUpdate>,
    legacy_lead: Option<&str>,
) -> bool {
    let Some(update) = lead_update else {
        if record_story_lead(&mut state.story_leads, legacy_lead) {
            sync_clue_board(app, &state.story_leads).await;
            if let Some(latest_note) = clue_notes_from_leads(&state.story_leads).pop() {
                crate::seat::routes::auto_illustrate_clue(app, latest_note).await;
            }
            return true;
        }
        return false;
    };

    let title = update.title.trim();
    let summary = update.summary.trim();
    let formatted = match (title.is_empty(), summary.is_empty()) {
        (false, false) => format!("{title}: {summary}"),
        (false, true) => title.to_owned(),
        (true, false) => summary.to_owned(),
        (true, true) => return false,
    };

    if update.scope == LeadScope::TacticalDetail {
        if !active_place_id.is_empty() {
            let detail = formatted;
            let _ = app.narrative().with_atlas_mut(|atlas| {
                atlas.apply_room_state_delta(
                    active_place_id,
                    &RoomStateDelta {
                        state_changes_added: vec![detail],
                        ..RoomStateDelta::default()
                    },
                )
            });
        }
        app.record_line(format!(
            "NARRATIVE lead_filtered_tactical key={} title={title:?}",
            update.lead_key
        ));
        return false;
    }

    let mut clues_state = load_clues_state(app);
    if clues_state.is_dismissed(&update.lead_key, title) {
        return false;
    }
    let norm_title = normalize_clue_key(title);
    let existing_idx = state.story_leads.iter().position(|existing| {
        let (head, _) = lead_headline_and_detail(existing);
        (!norm_title.is_empty() && normalize_clue_key(&head) == norm_title)
            || existing.eq_ignore_ascii_case(&formatted)
    });

    let journal_policy = eval_journal_policy(app.as_ref());
    let mut newly_discovered_note: Option<df_playground::clues::ClueNote> = None;
    match update.action {
        LeadAction::Add | LeadAction::Update => {
            if let Some(idx) = existing_idx {
                state.story_leads[idx] = formatted.clone();
            } else {
                state.story_leads.push(formatted.clone());
                if state.story_leads.len() > MAXIMUM_STORY_LEADS {
                    let excess = state.story_leads.len() - MAXIMUM_STORY_LEADS;
                    state.story_leads.drain(..excess);
                }
            }
            if let Some(note) = clues_state.notes.iter_mut().find(|note| {
                note.id == update.lead_key
                    || (!norm_title.is_empty() && normalize_clue_key(&note.name) == norm_title)
            }) {
                note.name = if title.is_empty() {
                    note.name.clone()
                } else {
                    title.to_owned()
                };
                note.detail = if summary.is_empty() {
                    crate::seat::live_state::merge_clue_detail(&note.detail, &formatted)
                } else {
                    crate::seat::live_state::merge_clue_detail(&note.detail, summary)
                };
                note.worked_out = false;
            } else {
                let fresh = df_playground::clues::ClueNote {
                    id: update.lead_key.clone(),
                    name: if title.is_empty() {
                        lead_headline_and_detail(&formatted).0
                    } else {
                        title.to_owned()
                    },
                    detail: if summary.is_empty() {
                        formatted.clone()
                    } else {
                        summary.to_owned()
                    },
                    worked_out: false,
                    picture: None,
                    pictures: Vec::new(),
                };
                if clues_state.upsert_note_with_policy(fresh.clone(), &journal_policy) {
                    newly_discovered_note = Some(fresh);
                }
            }
        }
        LeadAction::Resolve => {
            if let Some(idx) = existing_idx {
                state.story_leads.remove(idx);
            }
            if let Some(note) = clues_state.notes.iter_mut().find(|note| {
                note.id == update.lead_key
                    || (!norm_title.is_empty() && normalize_clue_key(&note.name) == norm_title)
            }) {
                note.worked_out = true;
                if !summary.is_empty() {
                    note.detail = crate::seat::live_state::merge_clue_detail_with_policy(
                        &note.detail,
                        summary,
                        &journal_policy,
                    );
                }
            } else {
                let resolved = df_playground::clues::ClueNote {
                    id: update.lead_key.clone(),
                    name: if title.is_empty() {
                        lead_headline_and_detail(&formatted).0
                    } else {
                        title.to_owned()
                    },
                    detail: if summary.is_empty() {
                        formatted.clone()
                    } else {
                        summary.to_owned()
                    },
                    worked_out: true,
                    picture: None,
                    pictures: Vec::new(),
                };
                clues_state.upsert_note_with_policy(resolved, &journal_policy);
            }
        }
    }

    save_clues_state(app, &clues_state);
    let board_notes = clue_notes_from_leads(&state.story_leads);
    let (reconciled, _) =
        clues_state.reconcile_board_notes_with_policy(&board_notes, &journal_policy);
    let count = reconciled.len();
    if !reconciled.is_empty() {
        let _ = crate::playground::apply_scene_changes(
            app,
            vec![SceneChange::Clues { notes: reconciled }],
        )
        .await;
    }
    if let Some(fresh_note) = newly_discovered_note {
        crate::seat::routes::auto_illustrate_clue(app, fresh_note).await;
    }
    app.record_line(format!(
        "NARRATIVE lead_upserted action={} key={} active_count={}",
        update.action.key(),
        update.lead_key,
        state.story_leads.len()
    ));
    if count > 0 {
        app.record_line(format!("NARRATIVE clues_board_updated notes={count}"));
    }
    true
}

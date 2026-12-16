//! Clue-board deduplication, dismissal/absorption tombstones, policy-driven upsert, and live
//! board reconciliation (`PersistedCluesState` methods and matching helpers).

use std::path::Path;

use df_playground::clues::ClueNote;
use df_playground::limits::MAXIMUM_CLUE_NOTES;

use super::clues::{
    DismissedClueRecord, MAXIMUM_ABSORBED_CLUES, MAXIMUM_CLUE_DETAIL_CHARS,
    MAXIMUM_CLUE_TITLE_CHARS, MAXIMUM_DISMISSED_CLUES, PersistedCluesState, attach_media_to_note,
    lead_fallback_id, lead_headline, merge_clue_detail_with_policy, normalize_clue_key,
    normalized_contains_tokens, prune_note_media, truncate_clue_text,
};
use crate::locate::check_picture_name;

impl PersistedCluesState {
    /// Whether a clue identified by `id` or `title` was dismissed or absorbed into a combined clue.
    pub(crate) fn is_dismissed(&self, id: &str, title: &str) -> bool {
        let trimmed_id = id.trim();
        let norm_id = normalize_clue_key(trimmed_id);
        let norm_title = normalize_clue_key(title);
        if !trimmed_id.is_empty()
            && self
                .absorbed_ids
                .iter()
                .any(|absorbed| absorbed == trimmed_id || normalize_clue_key(absorbed) == norm_id)
        {
            return true;
        }
        self.dismissed_clues.iter().any(|entry| {
            (!trimmed_id.is_empty() && entry.id == trimmed_id)
                || (!norm_id.is_empty() && entry.normalized_title == norm_id)
                || (!norm_title.is_empty()
                    && !entry.normalized_title.is_empty()
                    && entry.normalized_title == norm_title)
        })
    }

    /// Whether a flat `story_leads` line matches any dismissed or absorbed clue.
    pub(crate) fn is_lead_dismissed(&self, lead: &str) -> bool {
        let trimmed = lead.trim();
        if trimmed.is_empty() {
            return false;
        }
        let headline = lead_headline(trimmed);
        let fallback_id = lead_fallback_id(trimmed);
        self.is_dismissed(&fallback_id, headline) || self.is_dismissed("", trimmed)
    }

    /// Records a dismissed clue tombstone (preserving its snapshot for `$0` Undo), capped FIFO.
    pub(crate) fn record_dismissed(&mut self, note: ClueNote, seat: u64) {
        let normalized_title = normalize_clue_key(&note.name);
        self.dismissed_clues
            .retain(|existing| existing.id != note.id);
        self.dismissed_clues.push(DismissedClueRecord {
            id: note.id.clone(),
            normalized_title,
            snapshot: Some(note),
            dismissed_by_seat: seat,
        });
        while self.dismissed_clues.len() > MAXIMUM_DISMISSED_CLUES {
            self.dismissed_clues.remove(0);
        }
    }

    /// Pops and returns a dismissed clue tombstone by exact `clue_id` for Undo/Restore.
    pub(crate) fn take_dismissed(&mut self, clue_id: &str) -> Option<DismissedClueRecord> {
        let pos = self
            .dismissed_clues
            .iter()
            .position(|entry| entry.id == clue_id)?;
        Some(self.dismissed_clues.remove(pos))
    }

    /// Records source clue ids absorbed into a consolidated clue so restarts do not resurrect them.
    pub(crate) fn record_absorbed(&mut self, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            let trimmed = id.trim();
            if !trimmed.is_empty() && !self.absorbed_ids.iter().any(|existing| existing == trimmed)
            {
                self.absorbed_ids.push(trimmed.to_owned());
            }
        }
        while self.absorbed_ids.len() > MAXIMUM_ABSORBED_CLUES {
            self.absorbed_ids.remove(0);
        }
    }

    /// Attaches `media` to `clue_id` (or its dismissed snapshot if deleted in flight),
    /// deduplicating against existing pictures. Returns `true` if the active board changed.
    pub(crate) fn attach_media(&mut self, clue_id: &str, media: &str) -> bool {
        if let Some(note) = self.notes.iter_mut().find(|note| note.id == clue_id) {
            attach_media_to_note(note, media);
            return true;
        }
        if let Some(record) = self
            .dismissed_clues
            .iter_mut()
            .find(|entry| entry.id == clue_id)
            && let Some(snapshot) = record.snapshot.as_mut()
        {
            attach_media_to_note(snapshot, media);
        }
        false
    }

    /// Drops references to missing media files on disk so restarted sessions never request 404s.
    pub(crate) fn prune_missing_media(&mut self, media_dir: &Path) {
        let exists =
            |name: &str| check_picture_name(name).is_ok() && media_dir.join(name).is_file();
        for note in &mut self.notes {
            prune_note_media(note, &exists);
        }
        for record in &mut self.dismissed_clues {
            if let Some(snapshot) = record.snapshot.as_mut() {
                prune_note_media(snapshot, &exists);
            }
        }
    }

    /// Inserts `incoming` into `self.notes` only if no existing note matches it via
    /// [`clue_notes_match_with_policy`] under hot-reloadable `journal_policy.lua`. When a matching
    /// note already exists, merges any new distinct evidence sentences and pictures in place
    /// without wiping prior evidence or creating a second copy. Distinct physical
    /// documents/certificates with their own `lead_key` or distinct title are kept as separate
    /// selectable clue rows with unique ids (`V73–74`). Returns `true` only when a brand-new clue
    /// was inserted.
    pub(crate) fn upsert_note_with_policy(
        &mut self,
        mut incoming: ClueNote,
        policy: &df_roleplay_script::JournalPolicyOutput,
    ) -> bool {
        if self.is_dismissed(&incoming.id, &incoming.name) {
            return false;
        }
        let max_clue_chars = if policy.max_clue_chars == 0 {
            MAXIMUM_CLUE_DETAIL_CHARS
        } else {
            policy.max_clue_chars
        };
        incoming.name = truncate_clue_text(&incoming.name, MAXIMUM_CLUE_TITLE_CHARS);
        incoming.detail = truncate_clue_text(&incoming.detail, max_clue_chars);
        if let Some(existing) = self.notes.iter_mut().find(|existing| {
            clue_notes_match_with_policy(
                existing,
                &incoming,
                policy.keep_distinct_documents_separate,
            )
        }) {
            existing.detail =
                merge_clue_detail_with_policy(&existing.detail, &incoming.detail, policy);
            for pic in incoming.all_pictures() {
                attach_media_to_note(existing, pic);
            }
            existing.worked_out |= incoming.worked_out;
            return false;
        }
        ensure_unique_clue_id(&self.notes, &mut incoming);
        self.notes.push(incoming);
        if self.notes.len() > MAXIMUM_CLUE_NOTES {
            let excess = self.notes.len() - MAXIMUM_CLUE_NOTES;
            self.notes.drain(..excess);
        }
        true
    }

    /// Reconciles live board notes against persisted evidence pictures, combined clues, and
    /// dismissed tombstones under hot-reloadable `journal_policy.lua`, deduplicating via
    /// [`clue_notes_match_with_policy`] so identical clues never appear twice while distinct
    /// documents/certificates stay separate selectable clue rows (`V73–74`). Returns
    /// `(reconciled_notes, changed)`.
    pub(crate) fn reconcile_board_notes_with_policy(
        &self,
        board_notes: &[ClueNote],
        policy: &df_roleplay_script::JournalPolicyOutput,
    ) -> (Vec<ClueNote>, bool) {
        let max_clue_chars = if policy.max_clue_chars == 0 {
            MAXIMUM_CLUE_DETAIL_CHARS
        } else {
            policy.max_clue_chars
        };
        let keep_distinct = policy.keep_distinct_documents_separate;
        let mut out: Vec<ClueNote> = Vec::with_capacity(board_notes.len().max(self.notes.len()));
        for note in board_notes {
            if self.is_dismissed(&note.id, &note.name) {
                continue;
            }
            let mut merged = note.clone();
            if let Some(saved) = self
                .notes
                .iter()
                .find(|saved| clue_notes_match_with_policy(saved, note, keep_distinct))
            {
                if merged.id.starts_with("lead-") && !saved.id.starts_with("lead-") {
                    merged.id = saved.id.clone();
                }
                merged.worked_out |= saved.worked_out;
                merged.detail =
                    merge_clue_detail_with_policy(&saved.detail, &merged.detail, policy);
                for pic in saved.all_pictures() {
                    attach_media_to_note(&mut merged, pic);
                }
            }
            if let Some(existing) = out
                .iter_mut()
                .find(|existing| clue_notes_match_with_policy(existing, &merged, keep_distinct))
            {
                existing.worked_out |= merged.worked_out;
                existing.detail =
                    merge_clue_detail_with_policy(&existing.detail, &merged.detail, policy);
                for pic in merged.all_pictures() {
                    attach_media_to_note(existing, pic);
                }
            } else {
                merged.detail = truncate_clue_text(&merged.detail, max_clue_chars);
                ensure_unique_clue_id(&out, &mut merged);
                out.push(merged);
            }
        }
        for saved in &self.notes {
            if self.is_dismissed(&saved.id, &saved.name) {
                continue;
            }
            if let Some(existing) = out
                .iter_mut()
                .find(|existing| clue_notes_match_with_policy(existing, saved, keep_distinct))
            {
                existing.worked_out |= saved.worked_out;
                existing.detail =
                    merge_clue_detail_with_policy(&saved.detail, &existing.detail, policy);
                for pic in saved.all_pictures() {
                    attach_media_to_note(existing, pic);
                }
            } else {
                let mut saved_clean = saved.clone();
                saved_clean.detail = truncate_clue_text(&saved_clean.detail, max_clue_chars);
                ensure_unique_clue_id(&out, &mut saved_clean);
                out.push(saved_clean);
            }
        }
        if out.len() > MAXIMUM_CLUE_NOTES {
            out.truncate(MAXIMUM_CLUE_NOTES);
        }
        let changed = out.as_slice() != board_notes;
        (out, changed)
    }
}

/// Returns `true` when `id` is empty or a hash-derived fallback id from flat `story_leads`.
fn is_fallback_lead_id(id: &str) -> bool {
    let trimmed = id.trim();
    trimmed.is_empty() || trimmed.starts_with("lead-")
}

/// Returns `true` when two normalized clue titles refer to the same document/subject (empty,
/// exact match, or contiguous token containment), and `false` when both are non-empty distinct
/// titles (e.g. a warrant vs. a separate signed certificate or receipt, `V73–74`).
fn clue_titles_compatible(a_title: &str, b_title: &str) -> bool {
    a_title.is_empty()
        || b_title.is_empty()
        || a_title == b_title
        || normalized_contains_tokens(a_title, b_title)
        || normalized_contains_tokens(b_title, a_title)
}

/// Ensures `incoming.id` does not collide with any existing note in `notes` when two distinct
/// clues share a reused `lead_key` (`V73–74`), assigning a deterministic unique id from the title.
fn ensure_unique_clue_id(notes: &[ClueNote], incoming: &mut ClueNote) {
    let trimmed = incoming.id.trim();
    let collides = |candidate: &str| {
        notes
            .iter()
            .any(|existing| existing.id.trim().eq_ignore_ascii_case(candidate))
    };
    if !trimmed.is_empty() && !collides(trimmed) {
        return;
    }
    let title_slug = normalize_clue_key(&incoming.name).replace(' ', "_");
    let base = if !title_slug.is_empty() {
        if trimmed.is_empty() || is_fallback_lead_id(trimmed) {
            title_slug
        } else {
            format!("{trimmed}__{title_slug}")
        }
    } else if !trimmed.is_empty() {
        trimmed.to_owned()
    } else {
        lead_fallback_id(&incoming.detail)
    };
    let mut candidate = base.clone();
    let mut suffix = 2_u32;
    while collides(&candidate) {
        candidate = format!("{base}_{suffix}");
        suffix = suffix.saturating_add(1);
    }
    incoming.id = candidate;
}

/// Returns `true` when `a` and `b` represent the same clue:
/// - Matching `id` merges unconditionally when `keep_distinct_documents_separate` is `false`, or
///   only when the titles are compatible when `true` (default; `V73–74`: a separate document or
///   certificate with a distinct title is never collapsed into an unrelated warrant/mystery row
///   even if the same `lead_key` was reused).
/// - Distinct explicit `lead_key`s (non-fallback ids) stay separate selectable clue rows.
/// - When either side uses an empty or `lead-` fallback id, exact normalized title match
///   deduplicates flat `story_leads` copies against persisted notes.
pub(crate) fn clue_notes_match_with_policy(
    a: &ClueNote,
    b: &ClueNote,
    keep_distinct_documents_separate: bool,
) -> bool {
    let a_id = a.id.trim();
    let b_id = b.id.trim();
    let a_title = normalize_clue_key(&a.name);
    let b_title = normalize_clue_key(&b.name);
    if !a_id.is_empty() && a_id.eq_ignore_ascii_case(b_id) {
        return !keep_distinct_documents_separate || clue_titles_compatible(&a_title, &b_title);
    }
    if !is_fallback_lead_id(a_id) && !is_fallback_lead_id(b_id) {
        return false;
    }
    !a_title.is_empty() && a_title == b_title
}

//! Atomic live-session checkpointing and restart recovery (`ALPHA-058`).
//!
//! Persists an active standalone session's live play snapshot to `<players_dir>/live-state.json`
//! so a container restart restores the host seat, seated players, TV scene plate (with its stored
//! SAM3 layout if present), Story tab transcript, active player prompt, and engine play stage
//! without dropping the table back to an empty lobby.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use df_playground::clues::ClueNote;
use df_playground::fixture::PlateKind;
use df_playground::home::change::HomeEdit;
use df_playground::limits::MAXIMUM_CLUE_NOTES;
use df_playground::lobby::change::ScreenEdit;
use df_playground::overlay::{Progress, StoryMark};
use df_playground::scene::{ImageSlot, SceneChange, StoryboardInset, VisualDisplayMode};
use df_playground::seat::wire::{AskKind, SuggestedLine};
use df_scene_layout::SceneLayout;
use df_table::lobby::LobbyAction;

use super::book::Book;
use super::talk::{Asking, SavedLine};
use crate::locate::{LAYOUT_DIRECTORY, check_picture_name, current_layout, read_layout};
use crate::media_library::media_directory;
use crate::state::AppState;

/// Checkpoint filename inside `<players_dir>/`.
pub(crate) const LIVE_STATE_FILE: &str = "live-state.json";
/// Atomic sidecar filename inside `<players_dir>/` holding clue notes, evidence images, combined
/// clues, and dismissed-clue tombstones (`ALPHA-125` / `ALPHA-126` / `ALPHA-135`).
pub(crate) const CLUES_STATE_FILE: &str = "clues-state.json";
/// Maximum dismissed-clue tombstones retained for anti-respam and Undo (`ALPHA-126`).
pub(crate) const MAXIMUM_DISMISSED_CLUES: usize = 32;
/// Maximum absorbed source clue ids tracked from combine operations (`ALPHA-135`).
pub(crate) const MAXIMUM_ABSORBED_CLUES: usize = 128;
/// Generous character cap for clue evidence descriptions (`V-UI03`).
pub(crate) const MAXIMUM_CLUE_DETAIL_CHARS: usize = 480;
/// Generous character cap for clue titles (`V-UI03`).
pub(crate) const MAXIMUM_CLUE_TITLE_CHARS: usize = 96;

/// Default prompt re-posted on resume when the checkpoint did not record a specific prompt.
const DEFAULT_RESTORED_PROMPT: &str = "What do you do next?";

/// Persisted dismissed-clue tombstone preventing immediate re-spam on restart and enabling
/// instant zero-cost Undo (`ALPHA-126`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DismissedClueRecord {
    pub(crate) id: String,
    pub(crate) normalized_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) snapshot: Option<ClueNote>,
    pub(crate) dismissed_by_seat: u64,
}

/// Atomic sidecar state for live clue management: multi-image evidence attachments, consolidated
/// clues, and dismissed-clue tombstones (`<players_dir>/clues-state.json`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedCluesState {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) notes: Vec<ClueNote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) dismissed_clues: Vec<DismissedClueRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) absorbed_ids: Vec<String>,
    #[serde(default)]
    pub(crate) images_generated: u32,
}

/// Normalizes a clue id or title into lowercase ASCII tokens for deterministic deduplication and
/// anti-respam matching across checkpoints and restarts.
pub(crate) fn normalize_clue_key(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_space = true;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_owned()
}

/// Truncates clue text to at most `max_chars` characters on a clean sentence or word boundary
/// with `"…"`, never mid-word (`V-UI03`).
pub(crate) fn truncate_clue_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if max_chars == 0 || trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    if keep == 0 {
        return "…".to_owned();
    }
    let cut_byte = trimmed
        .char_indices()
        .nth(keep)
        .map_or(trimmed.len(), |(idx, _)| idx);
    let prefix = &trimmed[..cut_byte];

    // Prefer a complete sentence boundary in the latter half of the budget.
    let mut sentence_end: Option<usize> = None;
    let mut iter = prefix.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if matches!(ch, '.' | '!' | '?') {
            let next_byte = idx + ch.len_utf8();
            let followed_by_space = iter
                .peek()
                .is_none_or(|(_, next_ch)| next_ch.is_whitespace());
            if followed_by_space && next_byte >= prefix.len() / 2 {
                sentence_end = Some(next_byte);
            }
        }
    }
    if let Some(end) = sentence_end {
        let sentence = prefix[..end].trim_end();
        if !sentence.is_empty() && sentence.chars().count() + 2 <= max_chars {
            return format!("{sentence} …");
        }
    }

    // Otherwise cut cleanly at the last word boundary.
    if let Some(last_space) = prefix.rfind(char::is_whitespace) {
        let word_cut = prefix[..last_space].trim_end_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, ',' | ';' | ':' | '-' | '—' | '–' | '(')
        });
        if !word_cut.is_empty() {
            return format!("{word_cut}…");
        }
    }

    // Fallback only when the entire prefix is a single unbroken token with no whitespace.
    format!("{prefix}…")
}

/// Splits a clue description into trimmed non-empty evidence sentences/clauses.
fn split_evidence_sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for pipe_part in text.split(" | ") {
        for line in pipe_part.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut start = 0;
            let mut iter = trimmed.char_indices().peekable();
            while let Some((idx, ch)) = iter.next() {
                if matches!(ch, '.' | '!' | '?') {
                    let end = idx + ch.len_utf8();
                    let next_is_space = iter
                        .peek()
                        .is_some_and(|(_, next_ch)| next_ch.is_whitespace());
                    if next_is_space {
                        let seg = trimmed[start..end].trim();
                        if !seg.is_empty() {
                            out.push(seg);
                        }
                        start = end;
                    }
                }
            }
            let tail = trimmed[start..].trim();
            if !tail.is_empty() {
                out.push(tail);
            }
        }
    }
    out
}

fn normalized_contains_tokens(haystack: &str, needle: &str) -> bool {
    if haystack == needle {
        return true;
    }
    if needle.is_empty() || needle.len() >= haystack.len() {
        return false;
    }
    let padded_haystack = format!(" {haystack} ");
    let padded_needle = format!(" {needle} ");
    padded_haystack.contains(&padded_needle)
}

fn clue_content_tokens(norm: &str) -> Vec<&str> {
    const STOPWORDS: &[&str] = &[
        "the", "and", "for", "that", "with", "from", "this", "into", "onto", "was", "were",
        "are", "has", "had", "have", "his", "her", "its", "she", "you", "not", "but", "all",
        "can", "will", "just", "now", "out", "off", "one", "two", "they", "them", "their",
        "there", "about", "after", "before", "under", "over", "near", "still",
    ];
    let mut tokens: Vec<&str> = norm
        .split_whitespace()
        .filter(|tok| tok.len() >= 3 && !STOPWORDS.contains(tok))
        .collect();
    tokens.sort_unstable();
    tokens.dedup();
    tokens
}

/// Returns `true` when two normalized clue sentences express the same proposition, either via
/// contiguous token containment or `>= overlap_ratio` (default `0.75`) overlap of meaningful
/// content tokens.
fn sentences_substantially_overlap_with_ratio(
    a_norm: &str,
    b_norm: &str,
    overlap_ratio: f64,
) -> bool {
    if normalized_contains_tokens(a_norm, b_norm) || normalized_contains_tokens(b_norm, a_norm) {
        return true;
    }
    let a_tokens = clue_content_tokens(a_norm);
    let b_tokens = clue_content_tokens(b_norm);
    let min_len = a_tokens.len().min(b_tokens.len());
    if min_len < 3 {
        return false;
    }
    let shared = a_tokens
        .iter()
        .filter(|tok| b_tokens.binary_search(tok).is_ok())
        .count();
    let ratio = if overlap_ratio.is_finite() && overlap_ratio > 0.0 && overlap_ratio <= 1.0 {
        overlap_ratio
    } else {
        0.75
    };
    (shared as f64) >= (min_len as f64) * ratio
}

/// Merges `incoming` evidence onto `existing` clue text without losing previously confirmed
/// evidence sentences, deduplicating normalized sentences and capping at `max_chars` on a clean
/// sentence/word boundary (`V-UI03`).
pub(crate) fn merge_clue_detail_with_limit(
    existing: &str,
    incoming: &str,
    max_chars: usize,
) -> String {
    merge_clue_detail_with_limit_and_ratio(existing, incoming, max_chars, 0.75)
}

fn merge_clue_detail_with_limit_and_ratio(
    existing: &str,
    incoming: &str,
    max_chars: usize,
    overlap_ratio: f64,
) -> String {
    let existing_trimmed = existing.trim();
    let incoming_trimmed = incoming.trim();
    if existing_trimmed.is_empty() {
        return truncate_clue_text(incoming_trimmed, max_chars);
    }
    if incoming_trimmed.is_empty() {
        return truncate_clue_text(existing_trimmed, max_chars);
    }

    let mut kept: Vec<(String, String)> = Vec::new();
    for seg in split_evidence_sentences(existing_trimmed) {
        let norm = normalize_clue_key(seg);
        if norm.is_empty() {
            continue;
        }
        if let Some(pos) = kept.iter().position(|(_, kept_norm)| {
            sentences_substantially_overlap_with_ratio(kept_norm, &norm, overlap_ratio)
        }) {
            if norm.len() > kept[pos].1.len() {
                kept[pos] = (seg.to_owned(), norm);
            }
        } else {
            kept.push((seg.to_owned(), norm));
        }
    }

    for seg in split_evidence_sentences(incoming_trimmed) {
        let norm = normalize_clue_key(seg);
        if norm.is_empty() {
            continue;
        }
        if let Some(pos) = kept.iter().position(|(_, kept_norm)| {
            sentences_substantially_overlap_with_ratio(kept_norm, &norm, overlap_ratio)
        }) {
            if norm.len() > kept[pos].1.len() {
                kept[pos] = (seg.to_owned(), norm);
            }
        } else {
            kept.push((seg.to_owned(), norm));
        }
    }

    if kept.is_empty() {
        return truncate_clue_text(existing_trimmed, max_chars);
    }

    let mut joined = String::new();
    for (idx, (seg, _)) in kept.iter().enumerate() {
        if idx > 0 {
            joined.push(' ');
        }
        joined.push_str(seg);
        if idx + 1 < kept.len() && !seg.ends_with(['.', '!', '?', '…']) {
            joined.push('.');
        }
    }
    truncate_clue_text(&joined, max_chars)
}

/// Merges `incoming` evidence onto `existing` clue text using a hot-reloaded
/// [`df_roleplay_script::JournalPolicyOutput`].
pub(crate) fn merge_clue_detail_with_policy(
    existing: &str,
    incoming: &str,
    policy: &df_roleplay_script::JournalPolicyOutput,
) -> String {
    let max_chars = if policy.max_clue_chars == 0 {
        MAXIMUM_CLUE_DETAIL_CHARS
    } else {
        policy.max_clue_chars
    };
    merge_clue_detail_with_limit_and_ratio(
        existing,
        incoming,
        max_chars,
        policy.dedup_token_overlap_ratio,
    )
}

/// Merges `incoming` evidence onto `existing` clue text using [`MAXIMUM_CLUE_DETAIL_CHARS`].
pub(crate) fn merge_clue_detail(existing: &str, incoming: &str) -> String {
    merge_clue_detail_with_limit(existing, incoming, MAXIMUM_CLUE_DETAIL_CHARS)
}

/// Extracts the short headline portion of a flat `story_leads` string (`"Title: detail"`).
pub(crate) fn lead_headline(lead: &str) -> &str {
    let trimmed = lead.trim();
    for sep in [": ", " — ", " - "] {
        if let Some((head, _)) = trimmed.split_once(sep) {
            let head = head.trim();
            if !head.is_empty() {
                return head;
            }
        }
    }
    trimmed
}

/// Stable ASCII clue id derived from a flat `story_leads` entry (matching `turn_loop`'s scheme).
pub(crate) fn lead_fallback_id(lead: &str) -> String {
    let mut hash = 0x811c_9dc5_u32;
    for byte in lead.trim().to_ascii_lowercase().as_bytes() {
        hash = (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193);
    }
    format!("lead-{hash:08x}")
}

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

    /// Inserts `incoming` into `self.notes` only if an existing note matches it via
    /// [`clue_notes_match`]. When a matching note already exists, merges any new distinct evidence
    /// sentences and pictures in place without wiping prior evidence or creating a second copy.
    /// Distinct physical documents/certificates with their own `lead_key` or distinct title are
    /// kept as separate selectable clue rows with unique ids (`V73–74`). Returns `true` only when
    /// a brand-new clue was inserted.
    pub(crate) fn upsert_note(&mut self, incoming: ClueNote) -> bool {
        self.upsert_note_with_policy(incoming, &df_roleplay_script::JournalPolicyOutput::default())
    }

    /// Policy-driven variant of [`Self::upsert_note`] governed by hot-reloadable
    /// `journal_policy.lua`.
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
            clue_notes_match_with_policy(existing, &incoming, policy.keep_distinct_documents_separate)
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
    /// dismissed tombstones, deduplicating via [`clue_notes_match`] so identical clues never
    /// appear twice while distinct documents/certificates stay separate selectable clue rows
    /// (`V73–74`). Returns `(reconciled_notes, changed)`.
    pub(crate) fn reconcile_board_notes(&self, board_notes: &[ClueNote]) -> (Vec<ClueNote>, bool) {
        self.reconcile_board_notes_with_policy(
            board_notes,
            &df_roleplay_script::JournalPolicyOutput::default(),
        )
    }

    /// Policy-driven variant of [`Self::reconcile_board_notes`] governed by hot-reloadable
    /// `journal_policy.lua`.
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
/// - Matching `id` merges only when the titles are compatible (`V73–74`: a separate document or
///   certificate with a distinct title is never collapsed into an unrelated warrant/mystery row
///   even if the same `lead_key` was reused).
/// - Distinct explicit `lead_key`s (non-fallback ids) stay separate selectable clue rows.
/// - When either side uses an empty or `lead-` fallback id, exact normalized title match
///   deduplicates flat `story_leads` copies against persisted notes.
pub(crate) fn clue_notes_match(a: &ClueNote, b: &ClueNote) -> bool {
    clue_notes_match_with_policy(a, b, true)
}

/// Policy-driven variant of [`clue_notes_match`]: when `keep_distinct_documents_separate` is
/// `true` (default), matching `id`s only merge if their titles are compatible (`V73–74`).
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

/// Appends `media` onto `note` (`picture` when empty, else `pictures`) without duplicates.
pub(crate) fn attach_media_to_note(note: &mut ClueNote, media: &str) {
    let trimmed = media.trim();
    if trimmed.is_empty() {
        return;
    }
    if note.all_pictures().contains(&trimmed) {
        return;
    }
    if note
        .picture
        .as_deref()
        .is_none_or(|pic| pic.trim().is_empty())
    {
        note.picture = Some(trimmed.to_owned());
    } else if note.pictures.len() < df_playground::limits::MAXIMUM_CLUE_PICTURES {
        note.pictures.push(trimmed.to_owned());
    }
}

fn prune_note_media(note: &mut ClueNote, exists: &impl Fn(&str) -> bool) {
    if let Some(pic) = &note.picture
        && !exists(pic)
    {
        note.picture = None;
    }
    note.pictures.retain(|pic| exists(pic));
    if note.picture.is_none() && !note.pictures.is_empty() {
        note.picture = Some(note.pictures.remove(0));
    }
}

fn default_voice_age() -> String {
    "adult".to_owned()
}

/// Persisted NPC summary from the active scene, kept across container restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedSceneNpc {
    pub(crate) name: String,
    pub(crate) look: String,
    pub(crate) voice_gender: String,
    #[serde(default = "default_voice_age")]
    pub(crate) voice_age: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) portrait_media: Option<String>,
}

impl Default for PersistedSceneNpc {
    fn default() -> Self {
        Self {
            name: String::new(),
            look: String::new(),
            voice_gender: String::new(),
            voice_age: default_voice_age(),
            portrait_media: None,
        }
    }
}

/// Persisted line of the table's heard Story transcript.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedHeardLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) speaker: Option<String>,
    pub(crate) text: String,
}

/// Observable public speech or action recorded at a specific place id so NPC dialogue generation
/// stays strictly isolated to beats witnessed in the current room (`ALPHA-069`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WitnessedBeat {
    pub(crate) place_id: String,
    pub(crate) turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) speaker: Option<String>,
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) present_npcs: Vec<String>,
}

/// Per-seat active `Act` prompt and suggested action cards persisted across restarts (`ALPHA-111`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedSeatAsk {
    pub(crate) prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) cards: Vec<SuggestedLine>,
}

fn deserialize_u64_string_map<'de, D>(deserializer: D) -> Result<BTreeMap<u64, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = BTreeMap::<String, String>::deserialize(deserializer)?;
    let mut out = BTreeMap::new();
    for (key, value) in raw {
        let parsed = key.parse::<u64>().map_err(serde::de::Error::custom)?;
        out.insert(parsed, value);
    }
    Ok(out)
}

/// Atomic JSON checkpoint of a live standalone play session (`<players_dir>/live-state.json`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LiveSessionCheckpoint {
    pub(crate) in_play: bool,
    pub(crate) adventure_title: String,
    pub(crate) adventure_mode: String,
    pub(crate) current_location: String,
    pub(crate) turn_number: u64,
    pub(crate) turns_since_last_plate: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_plate_media: Option<String>,
    pub(crate) scene_npcs: Vec<PersistedSceneNpc>,
    pub(crate) recent_rolls: Vec<String>,
    pub(crate) heard: Vec<PersistedHeardLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_ask_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_ask_note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) active_cards: Vec<SuggestedLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) world_atlas: Option<crate::world::atlas::WorldAtlas>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) witnessed_beats: Vec<WitnessedBeat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) story_leads: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_camera_shot: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_u64_string_map"
    )]
    pub(crate) hero_visual_conditions: BTreeMap<u64, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) npc_voice_aliases: BTreeMap<String, String>,
}

/// Wire envelope serialized to `<players_dir>/live-state.json`, combining the canonical
/// [`LiveSessionCheckpoint`] fields with optional per-seat active `Act` asks (`ALPHA-111`)
/// and optional living storyboard visual mode + room beat insets while remaining 100%
/// backward-compatible with legacy `live-state.json` files and existing `LiveSessionCheckpoint`
/// struct initializers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
struct LiveSessionCheckpointWire {
    #[serde(flatten)]
    checkpoint: LiveSessionCheckpoint,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    active_seat_asks: BTreeMap<u64, PersistedSeatAsk>,
    #[serde(default)]
    visual_mode: VisualDisplayMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    storyboard_insets: Vec<StoryboardInset>,
}

/// Captures per-seat active `Act` prompts and cards currently open in `state.seats().talk()`.
fn capture_seat_asks(state: &AppState) -> BTreeMap<u64, PersistedSeatAsk> {
    let talk = state.seats().talk();
    let mut seat_asks = BTreeMap::new();
    for seat in 1..=crate::engine::limits::DEV_SEAT_COUNT {
        if let Some(ask) = talk.ask_of(seat) {
            seat_asks.insert(
                seat,
                PersistedSeatAsk {
                    prompt: ask.prompt.clone(),
                    note: ask.note.clone(),
                    cards: ask.cards.clone(),
                },
            );
        }
    }
    seat_asks
}

/// Path to `<players_dir>/live-state.json` for `state`.
pub(crate) fn checkpoint_path(state: &AppState) -> PathBuf {
    state.seats().directory().join(LIVE_STATE_FILE)
}

/// Captures a baseline [`LiveSessionCheckpoint`] from the current live `AppState` (heard
/// transcript, open player ask, TV backdrop media, and story title/location).
pub(crate) fn snapshot_from_state(state: &AppState, adventure_mode: &str) -> LiveSessionCheckpoint {
    let snapshot = state.playground().snapshot();
    let (adventure_title, current_location) = match snapshot.scene.story {
        df_playground::overlay::Edit::Set(mark) => (
            mark.title,
            mark.progress
                .and_then(|progress| progress.title)
                .unwrap_or_default(),
        ),
        df_playground::overlay::Edit::Keep | df_playground::overlay::Edit::Clear => {
            (String::new(), String::new())
        }
    };
    let active_plate_media = match state.playground().scene_backdrop() {
        df_playground::overlay::Edit::Set(image) if !image.media.trim().is_empty() => {
            Some(image.media)
        }
        _ => None,
    };
    let (heard, active_ask_prompt, active_ask_note, active_cards) = {
        let talk = state.seats().talk();
        let heard = talk
            .snapshot_heard()
            .into_iter()
            .map(|line| PersistedHeardLine {
                speaker: line.speaker,
                text: line.text,
            })
            .collect();
        let mut first_ask = None;
        for seat in 1..=crate::engine::limits::DEV_SEAT_COUNT {
            if let Some(ask) = talk.ask_of(seat) {
                first_ask = Some(ask.clone());
                break;
            }
        }
        let prompt = first_ask.as_ref().map(|ask| ask.prompt.clone());
        let note = first_ask.as_ref().and_then(|ask| ask.note.clone());
        let cards = first_ask.map(|ask| ask.cards).unwrap_or_default();
        (heard, prompt, note, cards)
    };
    LiveSessionCheckpoint {
        in_play: true,
        adventure_title,
        adventure_mode: adventure_mode.to_owned(),
        current_location,
        turn_number: 0,
        turns_since_last_plate: 0,
        active_plate_media,
        scene_npcs: Vec::new(),
        recent_rolls: Vec::new(),
        heard,
        active_ask_prompt,
        active_ask_note,
        active_cards,
        world_atlas: state.narrative().atlas_snapshot(),
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        hero_visual_conditions: BTreeMap::new(),
        npc_voice_aliases: BTreeMap::new(),
    }
}

/// Path to `<players_dir>/clues-state.json` for `state`.
pub(crate) fn clues_state_path(state: &AppState) -> PathBuf {
    state.seats().directory().join(CLUES_STATE_FILE)
}

/// Loads `<players_dir>/clues-state.json` when present and valid; defaults to empty otherwise.
pub(crate) fn load_clues_state(state: &AppState) -> PersistedCluesState {
    load_clues_state_from_dir(state.seats().directory())
}

fn load_clues_state_from_dir(directory: &Path) -> PersistedCluesState {
    let path = directory.join(CLUES_STATE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(_) => return PersistedCluesState::default(),
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Atomically saves `clues` to `<players_dir>/clues-state.json` (best-effort; never panics).
pub(crate) fn save_clues_state(state: &AppState, clues: &PersistedCluesState) {
    let dir = state.seats().directory();
    if let Err(reason) = save_clues_state_to_dir(dir, clues) {
        state.record_line(format!("SEAT clues_state_save_failed reason={reason}"));
    }
}

fn save_clues_state_to_dir(
    directory: &Path,
    clues: &PersistedCluesState,
) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec_pretty(clues).map_err(|_| "serialize")?;
    crate::atomic_file::write_atomically(directory, CLUES_STATE_FILE, &bytes).map_err(|_| "io")
}

/// Deletes `<players_dir>/clues-state.json`.
pub(crate) fn clear_clues_state(state: &AppState) {
    let path = clues_state_path(state);
    if let Err(error) = std::fs::remove_file(&path)
        && error.kind() != ErrorKind::NotFound
    {
        state.record_line(format!(
            "SEAT clues_state_clear_failed cause={}",
            error.kind()
        ));
    }
}

/// Atomically saves `checkpoint` (together with any per-seat active `Act` asks currently open on
/// `state.seats().talk()` and the active storyboard visual mode + room insets) to
/// `<players_dir>/live-state.json` (best-effort; never panics), pruning any `story_leads` that
/// match dismissed or absorbed clues in `clues-state.json`.
pub(crate) fn save_checkpoint(state: &AppState, checkpoint: &LiveSessionCheckpoint) {
    let dir = state.seats().directory();
    let clues = load_clues_state_from_dir(dir);
    let active_seat_asks = capture_seat_asks(state);
    let visual_mode = state.narrative().visual_mode();
    let storyboard_insets = state.narrative().storyboard_insets_snapshot();
    if !clues.dismissed_clues.is_empty() || !clues.absorbed_ids.is_empty() {
        let mut pruned = checkpoint.clone();
        pruned
            .story_leads
            .retain(|lead| !clues.is_lead_dismissed(lead));
        if let Err(reason) = save_checkpoint_wire_to_dir(
            dir,
            &pruned,
            active_seat_asks,
            visual_mode,
            storyboard_insets,
        ) {
            state.record_line(format!("SEAT live_state_save_failed reason={reason}"));
        }
        return;
    }
    if let Err(reason) = save_checkpoint_wire_to_dir(
        dir,
        checkpoint,
        active_seat_asks,
        visual_mode,
        storyboard_insets,
    ) {
        state.record_line(format!("SEAT live_state_save_failed reason={reason}"));
    }
}

fn save_checkpoint_wire_to_dir(
    directory: &Path,
    checkpoint: &LiveSessionCheckpoint,
    active_seat_asks: BTreeMap<u64, PersistedSeatAsk>,
    visual_mode: VisualDisplayMode,
    storyboard_insets: Vec<StoryboardInset>,
) -> Result<(), &'static str> {
    let wire = LiveSessionCheckpointWire {
        checkpoint: checkpoint.clone(),
        active_seat_asks,
        visual_mode,
        storyboard_insets,
    };
    let bytes = serde_json::to_vec_pretty(&wire).map_err(|_| "serialize")?;
    crate::atomic_file::write_atomically(directory, LIVE_STATE_FILE, &bytes).map_err(|_| "io")
}

/// Loads persisted `(visual_mode, storyboard_insets)` from `<players_dir>/live-state.json`.
fn load_storyboard_from_dir(directory: &Path) -> (VisualDisplayMode, Vec<StoryboardInset>) {
    load_checkpoint_wire_from_dir(directory)
        .map(|wire| (wire.visual_mode, wire.storyboard_insets))
        .unwrap_or_default()
}

/// Loads `<players_dir>/live-state.json` when present and valid; returns `None` if absent or
/// unreadable.
pub(crate) fn load_checkpoint(state: &AppState) -> Option<LiveSessionCheckpoint> {
    load_checkpoint_from_dir(state.seats().directory())
}

fn load_checkpoint_wire_from_dir(directory: &Path) -> Option<LiveSessionCheckpointWire> {
    let path = directory.join(LIVE_STATE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(_) => return None,
    };
    serde_json::from_slice(&bytes).ok()
}

fn load_checkpoint_from_dir(directory: &Path) -> Option<LiveSessionCheckpoint> {
    load_checkpoint_wire_from_dir(directory).map(|wire| wire.checkpoint)
}

fn load_seat_asks_from_dir(directory: &Path) -> BTreeMap<u64, PersistedSeatAsk> {
    load_checkpoint_wire_from_dir(directory)
        .map(|wire| wire.active_seat_asks)
        .unwrap_or_default()
}

/// Deletes `<players_dir>/live-state.json`, `<players_dir>/clues-state.json`, and
/// `<players_dir>/story-spine.json` (called on `PauseSave` back to lobby or `EndSession`).
pub(crate) fn clear_checkpoint(state: &AppState) {
    let path = checkpoint_path(state);
    if let Err(error) = std::fs::remove_file(&path)
        && error.kind() != ErrorKind::NotFound
    {
        state.record_line(format!(
            "SEAT live_state_clear_failed cause={}",
            error.kind()
        ));
    }
    clear_clues_state(state);
    crate::narrative::clear_story_spine(state);
}

/// Loads an existing SAM3 `<media>.layout.json` from `assets/layouts/` (digest-verified) or
/// `assets/media/` when available. Blocking.
pub(crate) fn load_plate_layout(
    media_dir: &Path,
    layouts_dir: &Path,
    media: &str,
) -> Option<SceneLayout> {
    if check_picture_name(media).is_err() {
        return None;
    }
    if let Ok(Some(layout)) = current_layout(media_dir, layouts_dir, media) {
        return Some(layout);
    }
    read_layout(media_dir, media).ok().flatten()
}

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
    let _ = super::lobby::engine_started(state).await;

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
            let _ = super::table::sit_down(engine, seat).await;
            let _ = super::table::act(engine, seat, LobbyAction::Ready).await;
        }
        let starter = state
            .seats()
            .host_seat()
            .filter(|host| seat_ids.contains(host))
            .or_else(|| seat_ids.first().copied());
        if let Some(seat) = starter {
            let _ = super::table::act(engine, seat, LobbyAction::Start).await;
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
    let active_seat_asks = load_seat_asks_from_dir(state.seats().directory());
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
    let (saved_visual_mode, saved_insets) = load_storyboard_from_dir(state.seats().directory());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observe::{HostEventSink, WallClock};
    use crate::playground::PlaygroundFiles;
    use crate::seat::book::Holder;
    use crate::seat::key::KeyHash;
    use df_playground::overlay::Edit;
    use df_playground::seat::wire::hex_digits;
    use df_scene_layout::{PictureBinding, RegionGeometry, SceneRegion};

    fn test_state() -> (tempfile::TempDir, Arc<AppState>) {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let fixtures = assets.join("fixtures");
        let media = assets.join("media");
        let layouts = assets.join(LAYOUT_DIRECTORY);
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&fixtures).unwrap();
        std::fs::create_dir_all(&media).unwrap();
        std::fs::create_dir_all(&layouts).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            fixtures.join("painters_day.json"),
            r#"{
                "name": "Lobby",
                "description": "Test fixture",
                "tv": {
                    "place": "",
                    "status": {"kind": "ok"},
                    "caption": null,
                    "backdrop": null,
                    "card": null,
                    "pills": {"logo": "inline"},
                    "party": [],
                    "seats": null,
                    "roleplay": {"title": null, "bubbles": [], "caption": null},
                    "elements": []
                },
                "phone": {
                    "hero": "The painter",
                    "goal": null,
                    "status": {"kind": "ok"},
                    "narration": [],
                    "suggested": [],
                    "groups": [],
                    "unavailable": [],
                    "note": null,
                    "image": null
                }
            }"#,
        )
        .unwrap();
        let files = PlaygroundFiles::new(assets, pkg);
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            HostEventSink::new(log, Arc::new(WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::engine::routes::start_standalone_engine(&state).expect("starts standalone engine");
        (dir, state)
    }

    #[test]
    fn live_state_checkpoint_saves_loads_and_clears_atomically() {
        let (_dir, state) = test_state();
        assert_eq!(load_checkpoint(&state), None);

        let checkpoint = LiveSessionCheckpoint {
            in_play: true,
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: "free_roam".to_owned(),
            current_location: "Wayfarer's Rest".to_owned(),
            turn_number: 4,
            turns_since_last_plate: 1,
            active_plate_media: Some("scene-4.png".to_owned()),
            scene_npcs: vec![PersistedSceneNpc {
                name: "Bram".to_owned(),
                look: "weathered innkeeper".to_owned(),
                voice_gender: "male".to_owned(),
                voice_age: "adult".to_owned(),
                portrait_media: Some("npc-portrait-demo-bram.png".to_owned()),
            }],
            recent_rolls: vec!["Perception 16 vs DC 12 (success)".to_owned()],
            heard: vec![
                PersistedHeardLine {
                    speaker: None,
                    text: "The hearth crackles warmly.".to_owned(),
                },
                PersistedHeardLine {
                    speaker: Some("hero-1".to_owned()),
                    text: "I ask Bram about the missing bell.".to_owned(),
                },
            ],
            active_ask_prompt: Some("Bram leans across the counter. What do you say?".to_owned()),
            active_ask_note: Some("He glances toward the cellar door.".to_owned()),
            active_cards: vec![SuggestedLine {
                label: "Ask about the cellar".to_owned(),
                line: "I ask Bram why he keeps eyeing the cellar door.".to_owned(),
                thing: None,
            }],
            world_atlas: Some(crate::world::atlas::WorldAtlas::seed_free_roam()),
            witnessed_beats: vec![WitnessedBeat {
                place_id: "wayfarers_rest".to_owned(),
                turn: 4,
                speaker: Some("hero-1".to_owned()),
                text: "I ask Bram about the missing bell.".to_owned(),
                present_npcs: vec!["Bram".to_owned()],
            }],
            story_leads: vec![
                "12 gp Carters' Guild bounty to trace the mud-crusted wagon".to_owned(),
            ],
            last_camera_shot: Some("two_shot".to_owned()),
            hero_visual_conditions: BTreeMap::from([(1, "rain-soaked cloak".to_owned())]),
            npc_voice_aliases: BTreeMap::from([(
                "nell_bracken".to_owned(),
                "woman_beneath_the_stall".to_owned(),
            )]),
        };

        save_checkpoint(&state, &checkpoint);
        let loaded = load_checkpoint(&state).expect("loads saved checkpoint");
        assert_eq!(loaded, checkpoint);

        clear_checkpoint(&state);
        assert_eq!(load_checkpoint(&state), None);

        // Legacy live-state.json entries without `voice_age` or `portrait_media` deserialize.
        let legacy: PersistedSceneNpc = serde_json::from_str(
            r#"{"name":"Bram","look":"weathered innkeeper","voice_gender":"male"}"#,
        )
        .expect("legacy PersistedSceneNpc deserializes");
        assert_eq!(legacy.voice_age, "adult");
        assert_eq!(legacy.portrait_media, None);
    }

    #[tokio::test]
    async fn live_state_restore_transitions_engine_and_restores_transcript_ask_and_plate_layout() {
        let (dir, state) = test_state();
        let plate_bytes = b"\x89PNG\r\n\x1a\nrestored-plate";
        let media_dir = dir.path().join("assets").join("media");
        let layouts_dir = dir.path().join("assets").join(LAYOUT_DIRECTORY);
        std::fs::write(media_dir.join("scene-4.png"), plate_bytes).unwrap();
        let digest = df_imagery::oneshot_segment::picture_sha256(plate_bytes);
        let region = SceneRegion::new(
            df_scene_layout::region_id(b"bram"),
            RegionGeometry {
                left_permille: 100,
                top_permille: 150,
                right_permille: 300,
                bottom_permille: 900,
                head_x_permille: 200,
                head_y_permille: 200,
            },
            950,
        )
        .unwrap()
        .with_label(Some("bram".to_owned()));
        let layout = SceneLayout::new(
            PictureBinding {
                name: "scene-4.png".to_owned(),
                sha256: digest,
                width_px: 1536,
                height_px: 1024,
            },
            "sam-3.1",
            "person",
            vec![region],
        );
        crate::locate::write_layout(&layouts_dir, "scene-4.png", &layout).unwrap();

        let key_hash = KeyHash::of(&hex_digits(&[0x77; 32]));
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(&key_hash, 1, Holder::Guest, "Alice", 10);
            let hero = open.books().add_hero(1, "Lyra", "Elf", "Wizard").unwrap();
            open.books().choose_hero(&key_hash, hero.id).unwrap();
            open.books().set_host_seat(Some(1));
            open.save(Book::Seats).await.unwrap();
            open.save(Book::Heroes).await.unwrap();
        }

        // Simulate a fresh restart by constructing a new AppState over the same directory.
        let files = PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
        let log = Arc::new(crate::event_log::EventLog::default());
        let restarted = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            HostEventSink::new(log, Arc::new(WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::engine::routes::start_standalone_engine(&restarted).unwrap();

        let checkpoint = LiveSessionCheckpoint {
            in_play: true,
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: "free_roam".to_owned(),
            current_location: "Wayfarer's Rest".to_owned(),
            turn_number: 3,
            turns_since_last_plate: 0,
            active_plate_media: Some("scene-4.png".to_owned()),
            scene_npcs: Vec::new(),
            recent_rolls: Vec::new(),
            heard: vec![PersistedHeardLine {
                speaker: None,
                text: "Lanternlight glows over the tavern counter.".to_owned(),
            }],
            active_ask_prompt: Some("What do you do next?".to_owned()),
            active_ask_note: Some("Bram awaits your reply.".to_owned()),
            active_cards: vec![
                SuggestedLine {
                    label: "Question Bram".to_owned(),
                    line: "I lean over the oak bar and ask Bram about the missing bell.".to_owned(),
                    thing: None,
                },
                SuggestedLine {
                    label: "Check the cellar door".to_owned(),
                    line: "I step toward the iron-banded cellar door and listen closely."
                        .to_owned(),
                    thing: None,
                },
            ],
            world_atlas: None,
            witnessed_beats: Vec::new(),
            story_leads: Vec::new(),
            last_camera_shot: None,
            hero_visual_conditions: BTreeMap::new(),
            npc_voice_aliases: BTreeMap::new(),
        };

        assert!(restore_live_session(&restarted, &checkpoint).await);
        assert_eq!(restarted.seats().host_seat(), Some(1));
        assert!(!crate::seat::lobby::gathering(&restarted).await);

        let ask = restarted
            .seats()
            .talk()
            .ask_of(1)
            .cloned()
            .expect("active ask restored for seat 1");
        assert_eq!(ask.prompt, "What do you do next?");
        assert_eq!(ask.note.as_deref(), Some("Bram awaits your reply."));
        assert_eq!(
            ask.cards.len(),
            2,
            "restored Ask must preserve active_cards"
        );
        assert_eq!(ask.cards[0].label, "Question Bram");
        assert_eq!(ask.cards[1].label, "Check the cellar door");

        let lines = restarted.seats().talk().story_lines("hero-1");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Lanternlight glows over the tavern counter.");

        let Edit::Set(backdrop) = restarted.playground().scene_backdrop() else {
            panic!("restored TV scene backdrop must be set");
        };
        assert_eq!(backdrop.media, "scene-4.png");
        assert!(
            backdrop.layout.is_some(),
            "restored backdrop must attach stored SAM3 layout"
        );
    }

    #[tokio::test]
    async fn clues_sidecar_persists_images_prunes_dismissed_leads_and_restores_across_restarts() {
        let (dir, state) = test_state();
        let media_dir = dir.path().join("assets").join("media");
        std::fs::write(media_dir.join("clue-a-1.png"), b"\x89PNG\r\n\x1a\na").unwrap();
        std::fs::write(media_dir.join("clue-a-2.png"), b"\x89PNG\r\n\x1a\nb").unwrap();

        let mut clues = PersistedCluesState::default();
        clues.notes.push(ClueNote {
            id: "clue_a".to_owned(),
            name: "Wax Seal".to_owned(),
            detail: "Found in the cellar.".to_owned(),
            worked_out: false,
            picture: Some("clue-a-1.png".to_owned()),
            pictures: vec!["clue-a-2.png".to_owned(), "missing-file.png".to_owned()],
        });
        clues.record_dismissed(
            ClueNote {
                id: "clue_b".to_owned(),
                name: "Old Rumour".to_owned(),
                detail: "A stale tavern whisper.".to_owned(),
                worked_out: false,
                picture: None,
                pictures: Vec::new(),
            },
            1,
        );
        save_clues_state(&state, &clues);

        // Saving a checkpoint must prune story_leads matching dismissed_clues.
        let checkpoint = LiveSessionCheckpoint {
            in_play: true,
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: "free_roam".to_owned(),
            current_location: "Wayfarer's Rest".to_owned(),
            turn_number: 2,
            turns_since_last_plate: 0,
            active_plate_media: None,
            scene_npcs: Vec::new(),
            recent_rolls: Vec::new(),
            heard: Vec::new(),
            active_ask_prompt: None,
            active_ask_note: None,
            active_cards: Vec::new(),
            world_atlas: None,
            witnessed_beats: Vec::new(),
            story_leads: vec![
                "Old Rumour: A stale tavern whisper.".to_owned(),
                "Fresh Lead: Muddy boots behind the mill.".to_owned(),
            ],
            last_camera_shot: None,
            hero_visual_conditions: BTreeMap::new(),
            npc_voice_aliases: BTreeMap::new(),
        };
        save_checkpoint(&state, &checkpoint);
        let saved_cp = load_checkpoint(&state).expect("checkpoint loads");
        assert_eq!(
            saved_cp.story_leads,
            vec!["Fresh Lead: Muddy boots behind the mill.".to_owned()],
            "dismissed clue must be pruned from story_leads on checkpoint"
        );

        // Restoring the session keeps existing media files, drops missing files, restores fresh
        // leads, and suppresses dismissed clues.
        assert!(restore_live_session(&state, &saved_cp).await);
        let Edit::Set(board) = state.playground().snapshot().scene.clues else {
            panic!("restored session must populate the clue board");
        };
        assert_eq!(board.notes.len(), 2);
        let restored_a = board.note("clue_a").expect("clue_a restored");
        assert_eq!(
            restored_a.all_pictures(),
            vec!["clue-a-1.png", "clue-a-2.png"],
            "valid multi-image evidence must survive restart and missing files must be pruned"
        );
        assert!(
            board.notes.iter().all(|note| note.name != "Old Rumour"),
            "dismissed clue must not reappear on restart"
        );
    }

    #[test]
    fn duplicate_clue_insertion_and_reconciliation_are_clean_noops() {
        let mut clues = PersistedCluesState::default();
        let primary = ClueNote {
            id: "road_declared_closed".to_owned(),
            name: "A Road Declared Closed".to_owned(),
            detail: "The charter seals the northern road until further notice.".to_owned(),
            worked_out: false,
            picture: Some("clue-road-1.png".to_owned()),
            pictures: Vec::new(),
        };
        assert!(clues.upsert_note(primary.clone()));

        // Re-inserting with different casing, extra whitespace, and a different fallback id
        // must be a clean no-op without duplicating the clue.
        let duplicate_by_title = ClueNote {
            id: "lead-deadbeef".to_owned(),
            name: "  a road declared closed  ".to_owned(),
            detail: "Duplicate copy from flat story_leads.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        };
        assert!(!clues.upsert_note(duplicate_by_title.clone()));
        assert_eq!(clues.notes.len(), 1);
        assert_eq!(clues.notes[0].id, "road_declared_closed");

        // Reconciling board_notes that carry both a lead-hashed copy and an identical title
        // copy must collapse into a single canonical clue preserving its evidence picture.
        let board_notes = vec![
            duplicate_by_title,
            ClueNote {
                id: "lead-cafebabe".to_owned(),
                name: "A Road Declared Closed!".to_owned(),
                detail: "Second duplicate copy.".to_owned(),
                worked_out: false,
                picture: None,
                pictures: Vec::new(),
            },
        ];
        let (reconciled, changed) = clues.reconcile_board_notes(&board_notes);
        assert!(changed);
        assert_eq!(reconciled.len(), 1);
        assert_eq!(reconciled[0].id, "road_declared_closed");
        assert_eq!(reconciled[0].all_pictures(), vec!["clue-road-1.png"]);
    }

    #[test]
    fn truncate_clue_text_never_cuts_mid_word_and_prefers_sentence_boundaries() {
        let short = "The ledger bears a cracked-tower wax stamp.";
        assert_eq!(truncate_clue_text(short, MAXIMUM_CLUE_DETAIL_CHARS), short);

        let mid_word_case = "Saw a woman wearing a red wrist cord coming out of the cellar";
        let cut = truncate_clue_text(mid_word_case, 40);
        assert_eq!(cut, "Saw a woman wearing a red wrist cord…");
        assert!(cut.chars().count() <= 40);
        assert!(!cut.ends_with("co…"));

        let two_sentences =
            "The courier carried a cracked-tower wax stamp. A blue-coated man handed over a sack.";
        let sentence_cut = truncate_clue_text(two_sentences, 65);
        assert_eq!(
            sentence_cut,
            "The courier carried a cracked-tower wax stamp. …"
        );
        assert!(sentence_cut.chars().count() <= 65);
    }

    #[test]
    fn clue_updates_preserve_prior_evidence_and_deduplicate_sentences() {
        let mut clues = PersistedCluesState::default();
        let initial = ClueNote {
            id: "courier_ledger".to_owned(),
            name: "Courier Ledger".to_owned(),
            detail: "The ledger bears a cracked-tower wax stamp.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        };
        assert!(clues.upsert_note(initial));

        let updated = ClueNote {
            id: "courier_ledger".to_owned(),
            name: "Courier Ledger".to_owned(),
            detail: "A woman wearing a red wrist cord met the courier behind the tavern."
                .to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        };
        assert!(!clues.upsert_note(updated));
        assert_eq!(
            clues.notes[0].detail,
            "The ledger bears a cracked-tower wax stamp. A woman wearing a red wrist cord met the courier behind the tavern."
        );

        // Re-applying an identical sentence with different casing/punctuation does not duplicate.
        let duplicate = ClueNote {
            id: "courier_ledger".to_owned(),
            name: "Courier Ledger".to_owned(),
            detail: "the ledger bears a cracked tower wax stamp!".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        };
        assert!(!clues.upsert_note(duplicate));
        assert_eq!(
            clues.notes[0].detail,
            "The ledger bears a cracked-tower wax stamp. A woman wearing a red wrist cord met the courier behind the tavern."
        );

        // Reconciling a board note with a newer fact preserves all prior saved evidence too.
        let (reconciled, _) = clues.reconcile_board_notes(&[ClueNote {
            id: "courier_ledger".to_owned(),
            name: "Courier Ledger".to_owned(),
            detail: "The dockmaster signed page four.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        }]);
        assert_eq!(reconciled.len(), 1);
        assert!(
            reconciled[0]
                .detail
                .contains("The ledger bears a cracked-tower wax stamp.")
        );
        assert!(
            reconciled[0]
                .detail
                .contains("A woman wearing a red wrist cord met the courier behind the tavern.")
        );
        assert!(
            reconciled[0]
                .detail
                .contains("The dockmaster signed page four.")
        );
    }

    #[test]
    fn distinct_physical_documents_stay_separate_selectable_clue_rows() {
        let mut clues = PersistedCluesState::default();
        let warrant = ClueNote {
            id: "road_warrant".to_owned(),
            name: "Road Closure Warrant".to_owned(),
            detail: "Signed by Magistrate Vane sealing the east road.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        };
        assert!(clues.upsert_note(warrant));

        // A separate physical certificate reusing the same lead_key but carrying a distinct title
        // must remain its own selectable clue row with a unique id instead of collapsing into the
        // warrant row (`V73–74`).
        let certificate = ClueNote {
            id: "road_warrant".to_owned(),
            name: "Signed Burial Certificate".to_owned(),
            detail: "Issued by the sexton for an unnamed courier.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        };
        assert!(clues.upsert_note(certificate));

        // A receipt with its own distinct lead_key also stays separate.
        let receipt = ClueNote {
            id: "foundry_assay_receipt".to_owned(),
            name: "Foundry Assay Receipt".to_owned(),
            detail: "Stamped for four ingots of bell bronze.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        };
        assert!(clues.upsert_note(receipt));

        assert_eq!(clues.notes.len(), 3);
        assert_ne!(clues.notes[0].id, clues.notes[1].id);
        assert_ne!(clues.notes[1].id, clues.notes[2].id);
        assert_eq!(clues.notes[0].name, "Road Closure Warrant");
        assert_eq!(clues.notes[1].name, "Signed Burial Certificate");
        assert_eq!(clues.notes[2].name, "Foundry Assay Receipt");
    }

    #[tokio::test]
    async fn live_state_persists_and_restores_per_seat_asks_with_legacy_compatibility() {
        let (_dir, state) = test_state();
        let key_one = KeyHash::of(&hex_digits(&[0x11; 32]));
        let key_two = KeyHash::of(&hex_digits(&[0x22; 32]));
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(&key_one, 1, Holder::Guest, "Alice", 10);
            let h1 = open
                .books()
                .add_hero(1, "Kaelen", "Human", "Fighter")
                .unwrap();
            open.books().choose_hero(&key_one, h1.id).unwrap();
            open.books().seat(&key_two, 2, Holder::Guest, "Bob", 11);
            let h2 = open.books().add_hero(2, "Lyra", "Elf", "Wizard").unwrap();
            open.books().choose_hero(&key_two, h2.id).unwrap();
            open.books().set_host_seat(Some(1));
            open.save(Book::Seats).await.unwrap();
            open.save(Book::Heroes).await.unwrap();
        }

        // Legacy JSON lacking `active_seat_asks` still deserializes cleanly.
        let legacy: LiveSessionCheckpointWire = serde_json::from_str(concat!(
            r#"{"in_play":true,"adventure_title":"Legacy","adventure_mode":"free_roam","#,
            r#""current_location":"Crossroads","turn_number":2,"turns_since_last_plate":0,"#,
            r#""scene_npcs":[],"recent_rolls":[],"heard":[],"active_ask_prompt":"What next?"}"#,
        ))
        .expect("legacy live-state.json deserializes");
        assert!(legacy.active_seat_asks.is_empty());

        // Post distinct per-seat asks on the live table, then save live-state.json.
        {
            let mut talk = state.seats().talk();
            talk.ask(
                &[1],
                Asking {
                    kind: AskKind::Line,
                    prompt: "Kaelen holds the doorway. How do you brace?".to_owned(),
                    note: None,
                    cards: vec![SuggestedLine {
                        label: "Bar the door".to_owned(),
                        line: "I wedge my shield across the oak door.".to_owned(),
                        thing: None,
                    }],
                },
            );
            talk.ask(
                &[2],
                Asking {
                    kind: AskKind::Line,
                    prompt: "Lyra senses arcane static behind the ledger.".to_owned(),
                    note: Some("Arcane resonance".to_owned()),
                    cards: vec![SuggestedLine {
                        label: "Detect Magic".to_owned(),
                        line: "I weave Detect Magic over the ledger seal.".to_owned(),
                        thing: None,
                    }],
                },
            );
        }
        let checkpoint = LiveSessionCheckpoint {
            in_play: true,
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: "free_roam".to_owned(),
            current_location: "Wayfarer's Rest".to_owned(),
            turn_number: 5,
            active_ask_prompt: Some("What does the party do?".to_owned()),
            ..LiveSessionCheckpoint::default()
        };
        save_checkpoint(&state, &checkpoint);
        let raw_json =
            std::fs::read_to_string(checkpoint_path(&state)).expect("reads live-state.json");
        assert!(
            raw_json.contains("\"active_seat_asks\""),
            "live-state.json must persist per-seat active_seat_asks"
        );
        let loaded_wire =
            load_checkpoint_wire_from_dir(state.seats().directory()).expect("loads wire");
        assert_eq!(loaded_wire.active_seat_asks.len(), 2);

        // Clear live asks before restoring to prove restore rebuilds them from live-state.json.
        {
            let mut talk = state.seats().talk();
            talk.clear_ask(1);
            talk.clear_ask(2);
        }
        let loaded = load_checkpoint(&state).expect("loads per-seat checkpoint");
        assert!(restore_live_session(&state, &loaded).await);
        let talk = state.seats().talk();
        let ask1 = talk.ask_of(1).expect("seat 1 restored");
        let ask2 = talk.ask_of(2).expect("seat 2 restored");
        assert_eq!(ask1.prompt, "Kaelen holds the doorway. How do you brace?");
        assert_eq!(ask1.cards[0].label, "Bar the door");
        assert_eq!(ask2.prompt, "Lyra senses arcane static behind the ledger.");
        assert_eq!(ask2.cards[0].label, "Detect Magic");
        assert_eq!(ask2.note.as_deref(), Some("Arcane resonance"));
    }

    #[tokio::test]
    async fn live_state_persists_and_restores_visual_mode_and_surviving_storyboard_insets() {
        let (dir, state) = test_state();
        let media_dir = dir.path().join("assets").join("media");
        std::fs::write(media_dir.join("room-anchor.png"), b"\x89PNG\r\n\x1a\nroom").unwrap();
        std::fs::write(media_dir.join("inset-keep.png"), b"\x89PNG\r\n\x1a\nkeep").unwrap();

        // Legacy live-state.json without visual_mode defaults cleanly to FullFrame.
        let legacy: LiveSessionCheckpointWire = serde_json::from_str(
            r#"{"in_play":true,"adventure_title":"Old","adventure_mode":"free_roam"}"#,
        )
        .expect("legacy live-state.json deserializes");
        assert_eq!(legacy.visual_mode, VisualDisplayMode::FullFrame);
        assert!(legacy.storyboard_insets.is_empty());

        let key_hash = KeyHash::of(&hex_digits(&[0x55; 32]));
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(&key_hash, 1, Holder::Guest, "Host", 10);
            let hero = open.books().add_hero(1, "Lyra", "Elf", "Wizard").unwrap();
            open.books().choose_hero(&key_hash, hero.id).unwrap();
            open.books().set_host_seat(Some(1));
            open.save(Book::Seats).await.unwrap();
            open.save(Book::Heroes).await.unwrap();
        }

        state
            .narrative()
            .set_visual_mode(VisualDisplayMode::CollagePip);
        state.narrative().push_storyboard_inset(StoryboardInset {
            id: 1,
            media: "inset-keep.png".to_owned(),
            caption: Some("A glint on the latch".to_owned()),
            speaker: Some("Bram".to_owned()),
            shot: Some("detail_insert".to_owned()),
        });
        state.narrative().push_storyboard_inset(StoryboardInset {
            id: 2,
            media: "inset-missing.png".to_owned(),
            caption: Some("Gone on disk".to_owned()),
            speaker: None,
            shot: Some("tight_dramatic".to_owned()),
        });

        let checkpoint = LiveSessionCheckpoint {
            in_play: true,
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: "free_roam".to_owned(),
            current_location: "Wayfarer's Rest".to_owned(),
            turn_number: 4,
            active_plate_media: Some("room-anchor.png".to_owned()),
            ..LiveSessionCheckpoint::default()
        };
        save_checkpoint(&state, &checkpoint);

        // Fresh AppState over same directory restores visual_mode and prunes missing inset files.
        let files = PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
        let log = Arc::new(crate::event_log::EventLog::default());
        let restarted = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            HostEventSink::new(log, Arc::new(WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::engine::routes::start_standalone_engine(&restarted).unwrap();

        let loaded = load_checkpoint(&restarted).expect("loads checkpoint");
        assert!(restore_live_session(&restarted, &loaded).await);
        assert_eq!(
            restarted.narrative().visual_mode(),
            VisualDisplayMode::CollagePip
        );
        let Edit::Set(board) = restarted.playground().snapshot().scene.storyboard else {
            panic!("restored TV scene must carry storyboard board in collage mode");
        };
        assert_eq!(board.mode, VisualDisplayMode::CollagePip);
        assert_eq!(board.insets.len(), 1);
        assert_eq!(board.insets[0].media, "inset-keep.png");
    }
}

//! Clue text normalization, sentence-boundary truncation, evidence sentence deduplication/merging,
//! media attachment helpers, and `<players_dir>/clues-state.json` sidecar persistence.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use df_playground::clues::ClueNote;

use crate::state::AppState;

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

pub(crate) fn normalized_contains_tokens(haystack: &str, needle: &str) -> bool {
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
        "the", "and", "for", "that", "with", "from", "this", "into", "onto", "was", "were", "are",
        "has", "had", "have", "his", "her", "its", "she", "you", "not", "but", "all", "can",
        "will", "just", "now", "out", "off", "one", "two", "they", "them", "their", "there",
        "about", "after", "before", "under", "over", "near", "still",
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
/// evidence sentences, deduplicating normalized sentences and capping at the policy's character
/// budget on a clean sentence/word boundary (`V-UI03`) using a hot-reloaded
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
    let overlap_ratio = policy.dedup_token_overlap_ratio;
    let existing_trimmed = existing.trim();
    let incoming_trimmed = incoming.trim();
    if existing_trimmed.is_empty() {
        return truncate_clue_text(incoming_trimmed, max_chars);
    }
    if incoming_trimmed.is_empty() {
        return truncate_clue_text(existing_trimmed, max_chars);
    }

    let mut kept: Vec<(String, String)> = Vec::new();
    for text in [existing_trimmed, incoming_trimmed] {
        for seg in split_evidence_sentences(text) {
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

/// Merges `incoming` evidence onto `existing` clue text using the default
/// [`df_roleplay_script::JournalPolicyOutput`].
pub(crate) fn merge_clue_detail(existing: &str, incoming: &str) -> String {
    merge_clue_detail_with_policy(
        existing,
        incoming,
        &df_roleplay_script::JournalPolicyOutput::default(),
    )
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

pub(crate) fn prune_note_media(note: &mut ClueNote, exists: &impl Fn(&str) -> bool) {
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

/// Path to `<players_dir>/clues-state.json` for `state`.
pub(crate) fn clues_state_path(state: &AppState) -> PathBuf {
    state.seats().directory().join(CLUES_STATE_FILE)
}

/// Loads `<players_dir>/clues-state.json` when present and valid; defaults to empty otherwise.
pub(crate) fn load_clues_state(state: &AppState) -> PersistedCluesState {
    load_clues_state_from_dir(state.seats().directory())
}

pub(crate) fn load_clues_state_from_dir(directory: &Path) -> PersistedCluesState {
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

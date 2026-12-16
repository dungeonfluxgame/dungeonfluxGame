//! Pure text normalization, truncation, and actor-name matching helpers for `story_spine`.

use crate::speech::Speech;

/// Returns `Some(trimmed)` when `raw` contains non-whitespace characters.
#[must_use]
pub(in crate::narrative) fn trimmed_non_empty(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|text| !text.is_empty())
}

/// Returns `primary.trim()` when non-empty, otherwise `fallback`.
#[must_use]
pub(in crate::narrative) fn non_empty_or(primary: &str, fallback: &str) -> String {
    let trimmed = primary.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Trims an optional string and clamps it via [`truncate_chars`], returning `None` when blank.
#[must_use]
pub(super) fn truncate_opt(raw: Option<&str>, max_chars: usize) -> Option<String> {
    trimmed_non_empty(raw).map(|text| truncate_chars(text, max_chars))
}

/// Returns `true` when `lhs` matches `rhs_trimmed` case-insensitively or shares `rhs_slug`.
#[must_use]
pub(super) fn actor_names_match(lhs: &str, rhs_trimmed: &str, rhs_slug: Option<&str>) -> bool {
    lhs.eq_ignore_ascii_case(rhs_trimmed)
        || rhs_slug.is_some_and(|slug| {
            Speech::npc_voice_slug(lhs)
                .as_deref()
                .is_some_and(|lhs_slug| lhs_slug.eq_ignore_ascii_case(slug))
        })
}

/// Normalizes a snake_case obstacle/milestone key cleanly for deterministic equality comparison.
pub(crate) fn normalize_obstacle_key(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if out.len() >= 64 {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let cleaned = out.trim_matches('_').to_owned();
    (!cleaned.is_empty()).then_some(cleaned)
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if max_chars == 0 {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let budget = max_chars.saturating_sub(1);
    if budget == 0 {
        return "…".to_owned();
    }
    let byte_limit = trimmed
        .char_indices()
        .nth(budget)
        .map_or(trimmed.len(), |(idx, _)| idx);
    let prefix = &trimmed[..byte_limit];

    // Prefer a complete sentence boundary in the latter half of the budget.
    let mut sentence_end = None;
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
        if !sentence.is_empty() {
            return sentence.to_owned();
        }
    }

    // Otherwise cut cleanly at the last word boundary (never mid-word).
    if let Some(last_space) = prefix.rfind(char::is_whitespace) {
        let word_cut = prefix[..last_space].trim_end_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, ',' | ';' | ':' | '-' | '—' | '–' | '(')
        });
        if !word_cut.is_empty() {
            return format!("{word_cut}…");
        }
    }

    format!("{prefix}…")
}

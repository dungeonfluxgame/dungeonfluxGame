//! Rolling suggested-card anti-repetition history, granted NPC knowledge cache, and admin
//! directive parsing for the Storyteller turn loop.

use crate::state::AppState;
use df_knowledge::memory::normalize_entity_id;
use df_playground::limits::MAXIMUM_SUGGESTED_CHOICES;
use df_playground::seat::wire::SuggestedLine;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use super::clues::MAXIMUM_NPC_KNOWS;

/// Bounded cache of previously granted `npc_knows` facts per `(adventure_title, npc_key)` so
/// speculative Pass-2 turns retain prior legitimate knowledge without repeating old lines.
const MAXIMUM_CACHED_NPC_KNOWS_ENTRIES: usize = 64;
static GRANTED_NPC_KNOWS_CACHE: LazyLock<Mutex<BTreeMap<String, Vec<String>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// Bounded cache of the last 5 turns' suggested card labels, leading verbs, and opening 4-word
/// line stems (up to 15 items each) per `(adventure_title, location_id)` so Pass 2 avoids
/// recycling card labels, leading verbs (e.g. `"Press ..."`), or opening stems across recent turns.
const MAXIMUM_CACHED_SUGGESTED_LABEL_ENTRIES: usize = 32;
pub(super) const MAXIMUM_ROLLING_SUGGESTED_LABELS: usize = 15;

#[derive(Default, Clone)]
struct SuggestedCardHistory {
    labels: Vec<String>,
    leading_verbs: Vec<String>,
    opening_line_stems: Vec<String>,
}

static PREVIOUS_SUGGESTED_LABELS_CACHE: LazyLock<Mutex<BTreeMap<String, SuggestedCardHistory>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

fn suggested_labels_cache_key(adventure_title: &str, location_id: &str) -> String {
    let title = adventure_title.trim().to_ascii_lowercase();
    if title.is_empty() {
        return String::new();
    }
    let place = location_id.trim().to_ascii_lowercase();
    format!("{title}::{place}")
}

fn push_rolling_unique(window: &mut Vec<String>, item: String, max_len: usize) {
    if item.is_empty() {
        return;
    }
    let cap = if max_len == 0 {
        MAXIMUM_ROLLING_SUGGESTED_LABELS
    } else {
        max_len
    };
    window.retain(|existing| !existing.eq_ignore_ascii_case(&item));
    window.push(item);
    if window.len() > cap {
        let excess = window.len() - cap;
        window.drain(..excess);
    }
}

fn extract_leading_verb(label: &str) -> Option<String> {
    let first = label.split_whitespace().next()?;
    let trimmed = first.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '-' && ch != '\'');
    (!trimmed.is_empty()).then(|| trimmed.to_ascii_lowercase())
}

fn extract_opening_line_stem(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().take(4).collect();
    if words.len() < 2 {
        return None;
    }
    Some(words.join(" "))
}

pub(super) fn record_previous_suggested_cards(
    adventure_title: &str,
    location_id: &str,
    cards: &[SuggestedLine],
    window_size: usize,
) {
    let key = suggested_labels_cache_key(adventure_title, location_id);
    if key.is_empty() {
        return;
    }
    let clean: Vec<(&str, &str)> = cards
        .iter()
        .map(|card| (card.label.trim(), card.line.trim()))
        .filter(|(label, _)| !label.is_empty())
        .take(MAXIMUM_SUGGESTED_CHOICES)
        .collect();
    if clean.is_empty() {
        return;
    }
    if let Ok(mut guard) = PREVIOUS_SUGGESTED_LABELS_CACHE.lock() {
        if guard.len() >= MAXIMUM_CACHED_SUGGESTED_LABEL_ENTRIES && !guard.contains_key(&key) {
            if let Some(oldest) = guard.keys().next().cloned() {
                guard.remove(&oldest);
            }
        }
        let history = guard.entry(key).or_default();
        for (label, line) in clean {
            push_rolling_unique(&mut history.labels, label.to_owned(), window_size);
            if let Some(verb) = extract_leading_verb(label) {
                push_rolling_unique(&mut history.leading_verbs, verb, window_size);
            }
            if let Some(stem) = extract_opening_line_stem(line) {
                push_rolling_unique(&mut history.opening_line_stems, stem, window_size);
            }
        }
    }
}

pub(super) fn attach_previous_suggested_labels(
    npc_facts: &mut Value,
    adventure_title: &str,
    location_id: &str,
) {
    let key = suggested_labels_cache_key(adventure_title, location_id);
    let history = if key.is_empty() {
        SuggestedCardHistory::default()
    } else {
        PREVIOUS_SUGGESTED_LABELS_CACHE
            .lock()
            .ok()
            .and_then(|guard| guard.get(&key).cloned())
            .unwrap_or_default()
    };
    if let Some(obj) = npc_facts.as_object_mut() {
        obj.insert(
            "previous_suggested_labels".to_owned(),
            json!(history.labels),
        );
        obj.insert(
            "recent_card_leading_verbs".to_owned(),
            json!(history.leading_verbs),
        );
        obj.insert(
            "recent_card_opening_stems".to_owned(),
            json!(history.opening_line_stems),
        );
    }
}

pub(super) fn parse_admin_directive(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    trimmed
        .strip_prefix("/admin")
        .or_else(|| trimmed.strip_prefix("/ADMIN"))
        .or_else(|| trimmed.strip_prefix("/Admin"))
        .and_then(|rest| {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                Some(rest.trim())
            } else {
                None
            }
        })
        .filter(|directive| !directive.is_empty())
}

fn npc_knows_cache_key(adventure_title: &str, speaker: &str) -> String {
    format!(
        "{}::{}",
        adventure_title.trim().to_ascii_lowercase(),
        normalize_entity_id(speaker)
    )
}

pub(super) fn record_granted_npc_knows(adventure_title: &str, speaker: &str, knows: &[String]) {
    if speaker.trim().is_empty() || knows.is_empty() {
        return;
    }
    let key = npc_knows_cache_key(adventure_title, speaker);
    let mut guard = GRANTED_NPC_KNOWS_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !guard.contains_key(&key) && guard.len() >= MAXIMUM_CACHED_NPC_KNOWS_ENTRIES {
        if let Some(oldest) = guard.keys().next().cloned() {
            guard.remove(&oldest);
        }
    }
    let entry = guard.entry(key).or_default();
    for fact in knows {
        let trimmed = fact.trim();
        if trimmed.is_empty()
            || entry
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            continue;
        }
        entry.push(trimmed.to_owned());
        if entry.len() > MAXIMUM_NPC_KNOWS {
            let excess = entry.len() - MAXIMUM_NPC_KNOWS;
            entry.drain(..excess);
        }
    }
}

pub(super) fn collect_prior_npc_knows(
    app: &AppState,
    adventure_title: &str,
    speaker: &str,
) -> Vec<String> {
    let mut items = Vec::new();
    let key = npc_knows_cache_key(adventure_title, speaker);
    {
        let guard = GRANTED_NPC_KNOWS_CACHE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = guard.get(&key) {
            items.extend(cached.iter().cloned());
        }
    }
    let from_v2: Vec<String> = app.narrative().with_v2_ref(app, |v2| {
        let mut v2_items = Vec::new();
        if let Some(card) = v2.graph().entity(speaker) {
            if !card.summary.trim().is_empty() {
                v2_items.push(format!("Role: {}", card.summary.trim()));
            }
            for m in card.motivations.iter().take(2) {
                if !m.trim().is_empty() {
                    v2_items.push(format!("Motivation: {}", m.trim()));
                }
            }
        }
        for belief in v2.graph().beliefs_for(speaker).into_iter().take(4) {
            if !belief.claim.trim().is_empty() {
                v2_items.push(belief.claim.trim().to_owned());
            }
        }
        v2_items
    });
    for fact in from_v2 {
        if items.len() >= MAXIMUM_NPC_KNOWS {
            break;
        }
        if !items
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&fact))
        {
            items.push(fact);
        }
    }
    items.truncate(MAXIMUM_NPC_KNOWS);
    items
}

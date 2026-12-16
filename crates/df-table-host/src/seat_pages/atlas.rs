//! Map projection, multi-hop route previews, open-lead bridging, and Look-closer inspectables
//! from memory places and the Living Atlas.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use df_playground::pages::wire::{Kept, KeptKind, MapEdge, MapPlace, Thing};
use df_playground::seat::wire::SeatAsk;

/// Why a place the party has been to cannot be gone to by a tap: no card of what the table asks
/// now goes back there.
const NO_WAY_BACK: &str =
    "There is no road back there now: new places are found as you go. Say where you go next.";

/// The places of `kept`, oldest first, each once with its newest plate; only those of
/// `in_region` (the ids of the places kept in the region the party is in) when it is in one, so
/// the map starts again after a crossing. The party is at the one the shared screen shows, or else
/// at the newest. A place a card of `ask` goes back to (its `thing` is the place's id) can be gone
/// to: its tap sends that card.
pub(crate) fn places_of(
    kept: &[Kept],
    in_region: Option<&[String]>,
    shown: Option<&str>,
    ask: Option<&SeatAsk>,
) -> Vec<MapPlace> {
    let mut places: Vec<MapPlace> = Vec::new();
    for memory in kept.iter().rev().filter(|kept| {
        kept.kind == KeptKind::Place && in_region.is_none_or(|ids| ids.contains(&kept.id))
    }) {
        match places.iter_mut().find(|place| place.id == memory.id) {
            Some(place) => place.plate.clone_from(&memory.picture),
            None => places.push(MapPlace {
                id: memory.id.clone(),
                name: memory.title.clone(),
                plate: memory.picture.clone(),
                here: false,
                refused: Some(NO_WAY_BACK.to_owned()),
                card: None,
                ..MapPlace::default()
            }),
        }
    }
    for place in &mut places {
        place.card = ask.and_then(|ask| {
            ask.cards
                .iter()
                .position(|card| card.thing.as_deref() == Some(place.id.as_str()))
        });
        if place.card.is_some() {
            place.refused = None;
        }
    }
    let here = places
        .iter()
        .position(|place| shown.is_some() && place.plate.as_deref() == shown)
        .or_else(|| places.len().checked_sub(1));
    if let Some(place) = here.and_then(|index| places.get_mut(index)) {
        place.here = true;
        place.refused = None;
    }
    places
}

/// Returns the ordered display names of intermediate stops along the shortest open route from
/// `view.party_location` to `target_id` when the destination is two or more hops away (`V31`).
/// Returns an empty list for the current location, direct one-hop neighbors, or unreachable nodes.
pub(crate) fn multi_hop_via_names(
    view: &crate::world::atlas::AtlasPlayerView,
    target_id: &str,
) -> Vec<String> {
    let start = view.party_location.as_str();
    if start.is_empty() || target_id.is_empty() || start == target_id {
        return Vec::new();
    }
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);

    let mut found = false;
    while let Some(current) = queue.pop_front() {
        for edge in &view.edges {
            if !edge.state.is_traversable() {
                continue;
            }
            let next = if edge.from == current {
                Some(edge.to.as_str())
            } else if edge.bidirectional && edge.to == current {
                Some(edge.from.as_str())
            } else {
                None
            };
            let Some(next) = next else {
                continue;
            };
            if visited.insert(next) {
                parent.insert(next, current);
                if next == target_id {
                    found = true;
                    break;
                }
                queue.push_back(next);
            }
        }
        if found {
            break;
        }
    }
    if !found {
        return Vec::new();
    }

    let mut reverse_hops: Vec<&str> = Vec::new();
    let mut cursor = target_id;
    while let Some(&prev) = parent.get(cursor) {
        if prev == start {
            break;
        }
        reverse_hops.push(prev);
        cursor = prev;
    }
    reverse_hops.reverse();
    reverse_hops
        .into_iter()
        .filter_map(|id| {
            view.places
                .iter()
                .find(|place| place.id == id)
                .map(|place| place.name.clone())
        })
        .collect()
}

/// Test-only default-prefix convenience wrapper over [`atlas_places_and_edges_with_prefix`]
/// used by `seat_pages_tests.rs`.
#[cfg(test)]
pub(crate) fn atlas_places_and_edges(
    atlas: &crate::world::atlas::WorldAtlas,
    shown_backdrop: Option<&str>,
) -> (Vec<MapPlace>, Vec<MapEdge>, Option<String>) {
    atlas_places_and_edges_with_prefix(atlas, shown_backdrop, "Via ")
}

/// Projects the active [`crate::world::atlas::WorldAtlas`] through strict server-side fog-of-war
/// (`WorldAtlas::project_for_player`) into phone map nodes and canonical edges, using the
/// hot-reloaded `multi_hop_via_prefix` from `journal_policy.lua` (default `"Via "`).
pub(crate) fn atlas_places_and_edges_with_prefix(
    atlas: &crate::world::atlas::WorldAtlas,
    shown_backdrop: Option<&str>,
    multi_hop_via_prefix: &str,
) -> (Vec<MapPlace>, Vec<MapEdge>, Option<String>) {
    let via_prefix = if multi_hop_via_prefix.is_empty() {
        "Via "
    } else {
        multi_hop_via_prefix
    };
    let view = atlas.project_for_player();
    let edges: Vec<MapEdge> = view
        .edges
        .iter()
        .map(|edge| MapEdge {
            id: edge.id.clone(),
            from: edge.from.clone(),
            to: edge.to.clone(),
            label: edge.label.clone(),
            state: edge.state.key().to_owned(),
            lock_reason: edge.lock_reason.clone(),
        })
        .collect();
    let via_by_place: BTreeMap<String, Vec<String>> = view
        .places
        .iter()
        .filter(|place| place.reachable && !place.here)
        .filter_map(|place| {
            let via = multi_hop_via_names(&view, &place.id);
            (!via.is_empty()).then(|| (place.id.clone(), via))
        })
        .collect();
    let mut here_name = None;
    let places: Vec<MapPlace> = view
        .places
        .into_iter()
        .map(|place| {
            if place.here {
                here_name = Some(place.name.clone());
            }
            let refused = if place.here || place.reachable {
                None
            } else {
                edges
                    .iter()
                    .find(|edge| {
                        (edge.from == place.id || edge.to == place.id)
                            && edge.state != "open"
                            && edge.lock_reason.is_some()
                    })
                    .and_then(|edge| edge.lock_reason.clone())
                    .or_else(|| Some("No open route leads there right now.".to_owned()))
            };
            let plate = place.plate.or_else(|| {
                place
                    .here
                    .then(|| shown_backdrop.map(str::to_owned))
                    .flatten()
            });
            let rumor_note = match (place.rumor_note, via_by_place.get(&place.id)) {
                (note, None) => note,
                (None, Some(via)) => Some(format!("{via_prefix}{}", via.join(" → "))),
                (Some(existing), Some(via)) => {
                    let preview = format!("{via_prefix}{}", via.join(" → "));
                    if existing.contains(&preview) {
                        Some(existing)
                    } else {
                        Some(format!("{existing} · {preview}"))
                    }
                }
            };
            MapPlace {
                id: place.id,
                name: place.name,
                plate,
                here: place.here,
                refused,
                card: None,
                x: Some(place.x),
                y: Some(place.y),
                visibility: Some(place.visibility.key().to_owned()),
                summary: (!place.summary.is_empty()).then_some(place.summary),
                rumor_note,
                npcs: place.npcs,
                open_hooks: place.open_hooks,
                parent_id: place.parent_id,
                reachable: place.reachable,
            }
        })
        .collect();
    (places, edges, here_name)
}

/// Bridges active unresolved clues (`!worked_out`) into `places`'s `open_hooks` when no place has
/// dedicated spine/atlas leads yet (`V-UX02`), so `Story → Leads` surfaces active referrals
/// instead of showing `"No open leads logged yet"`.
pub(crate) fn bridge_open_clues_into_leads(
    places: &mut [MapPlace],
    live_clues: &[df_playground::clues::ClueNote],
) {
    if places.iter().any(|place| !place.open_hooks.is_empty()) {
        return;
    }
    let target_idx = places.iter().position(|place| place.here).unwrap_or(0);
    let Some(target_place) = places.get_mut(target_idx) else {
        return;
    };
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for clue in live_clues {
        if clue.worked_out {
            continue;
        }
        let name = clue.name.trim();
        let detail = clue.detail.trim();
        if name.is_empty() && detail.is_empty() {
            continue;
        }
        let entry = if name.is_empty() {
            detail.to_owned()
        } else if detail.is_empty() {
            name.to_owned()
        } else if detail
            .to_ascii_lowercase()
            .starts_with(&name.to_ascii_lowercase())
        {
            detail.to_owned()
        } else {
            format!("{name}: {detail}")
        };
        let norm = crate::seat::live_state::normalize_clue_key(&entry);
        if !norm.is_empty() && seen.insert(norm) {
            target_place.open_hooks.push(entry);
        }
    }
}

/// Populates `things` for the phone's "Look closer" tab from the active Living Atlas location's
/// architectural zones/landmarks, discovered features, open investigation hooks, and live clues
/// (`#28`), deduplicated by id and normalized display name.
pub(crate) fn extend_inspectable_things_from_atlas(
    things: &mut Vec<Thing>,
    atlas: &crate::world::atlas::WorldAtlas,
    live_clues: &[df_playground::clues::ClueNote],
) {
    let mut push_unique = |id: String, name: String, look: String, picture: Option<String>| {
        let name_trimmed = name.trim();
        let id_trimmed = id.trim();
        if name_trimmed.is_empty() || id_trimmed.is_empty() {
            return;
        }
        let norm_name = crate::seat::live_state::normalize_clue_key(name_trimmed);
        if things.iter().any(|existing| {
            existing.id.eq_ignore_ascii_case(id_trimmed)
                || (!norm_name.is_empty()
                    && crate::seat::live_state::normalize_clue_key(&existing.name) == norm_name)
        }) {
            return;
        }
        things.push(Thing {
            id: id_trimmed.to_owned(),
            name: name_trimmed.to_owned(),
            look: Some(if look.trim().is_empty() {
                name_trimmed.to_owned()
            } else {
                look.trim().to_owned()
            }),
            picture,
        });
    };

    if let Some(node) = atlas.current_node() {
        if let Some(blueprint) = node.room_blueprint.as_ref() {
            for zone in &blueprint.zones {
                push_unique(
                    format!("zone:{}", zone.id),
                    zone.name.clone(),
                    zone.description.clone(),
                    None,
                );
            }
            for (idx, feature) in blueprint.discovered_features.iter().enumerate() {
                let (head, detail) = split_inspectable_label(feature);
                push_unique(format!("feature:{idx}"), head, detail, None);
            }
        }
        for (idx, hook) in node.open_hooks.iter().enumerate() {
            let (head, detail) = split_inspectable_label(hook);
            push_unique(format!("hook:{idx}"), head, detail, None);
        }
    }

    for clue in live_clues {
        push_unique(
            format!("clue:{}", clue.id),
            clue.name.clone(),
            clue.detail.clone(),
            clue.picture.clone(),
        );
    }
}

fn strip_room_intro_prefix(text: &str) -> (&str, bool) {
    let lower = text.to_ascii_lowercase();
    for prefix in [
        "there is ",
        "there are ",
        "here is ",
        "here are ",
        "it has ",
    ] {
        if lower.starts_with(prefix) {
            return (text[prefix.len()..].trim_start(), true);
        }
    }
    if lower.starts_with("the ") {
        let mut cursor = "the ".len();
        let bytes = lower.as_bytes();
        let mut subject_words = 0usize;
        while cursor < bytes.len() && subject_words < 4 {
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            let word_start = cursor;
            while cursor < bytes.len() && !bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if word_start == cursor {
                break;
            }
            let word = &lower[word_start..cursor];
            if subject_words >= 1
                && matches!(
                    word,
                    "has" | "have" | "holds" | "contains" | "features" | "boasts" | "shows"
                )
            {
                let rest = text[cursor..].trim_start();
                if !rest.is_empty() {
                    return (rest, true);
                }
            }
            subject_words += 1;
        }
    }
    (text, false)
}

pub(crate) fn split_inspectable_label(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    for sep in [": ", " — ", " - "] {
        if let Some((head, rest)) = trimmed.split_once(sep) {
            let head = head.trim();
            let rest = rest.trim();
            if !head.is_empty() && !rest.is_empty() && head.chars().count() <= 48 {
                return (head.to_owned(), rest.to_owned());
            }
        }
    }

    let (candidate, stripped_intro) = strip_room_intro_prefix(trimmed);
    let first_clause = candidate
        .split([',', ';', '.', '—', '–', '('])
        .next()
        .map(str::trim)
        .filter(|clause| !clause.is_empty())
        .unwrap_or(candidate);

    let mut words: Vec<&str> = first_clause.split_whitespace().collect();
    if (stripped_intro || words.len() > 5)
        && words.len() > 2
        && (words[0].eq_ignore_ascii_case("a")
            || words[0].eq_ignore_ascii_case("an")
            || words[0].eq_ignore_ascii_case("the"))
    {
        words.remove(0);
    }
    if words.len() > 5 {
        words.truncate(5);
        while words.len() > 2
            && words.last().is_some_and(|w| {
                matches!(
                    w.trim_end_matches(|c: char| !c.is_alphanumeric())
                        .to_ascii_lowercase()
                        .as_str(),
                    "a" | "an"
                        | "the"
                        | "of"
                        | "in"
                        | "on"
                        | "at"
                        | "to"
                        | "for"
                        | "with"
                        | "by"
                        | "from"
                        | "and"
                        | "or"
                        | "but"
                        | "that"
                        | "which"
                        | "into"
                        | "near"
                        | "under"
                        | "over"
                        | "has"
                        | "have"
                        | "is"
                        | "are"
                        | "was"
                        | "were"
                )
            })
        {
            words.pop();
        }
    }

    let joined = words
        .join(" ")
        .trim_end_matches(['.', ',', ';', ':'])
        .trim()
        .to_owned();
    let mut chars = joined.chars();
    let name = match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => trimmed.to_owned(),
    };
    (name, trimmed.to_owned())
}

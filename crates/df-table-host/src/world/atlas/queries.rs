//! Read-only reachability queries, Storyteller context summaries, and fog-of-war player projection.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

use super::types::{
    AtlasPlayerEdge, AtlasPlayerPlace, AtlasPlayerView, CompassDir, DiscoveryState, EdgeState,
    PlaceEdge, PlaceNode, RegionAtlas, WorldAtlas,
};

/// Maximum visible exits included in one Storyteller atlas context summary.
const MAXIMUM_CONTEXT_EXITS: usize = 12;
/// Maximum known places included in one Storyteller atlas context summary.
const MAXIMUM_CONTEXT_PLACES: usize = 16;
/// Maximum characters of a known place's summary included in Storyteller atlas context.
const MAXIMUM_CONTEXT_PLACE_SUMMARY_CHARS: usize = 120;
/// Maximum open hooks per known nearby place included in Storyteller atlas context.
const MAXIMUM_CONTEXT_PLACE_HOOKS: usize = 2;

impl WorldAtlas {
    /// Returns all non-`Hidden` place ids reachable from `party_location` by traversing only
    /// [`EdgeState::Open`] edges.
    #[must_use]
    pub fn reachable_place_ids(&self) -> BTreeSet<String> {
        let Some(region) = self.active_region() else {
            return BTreeSet::new();
        };
        reachable_in_region(region, &self.party_location)
    }

    /// Renders a compact, bounded factual summary of the region look, party's current place,
    /// visible exits (with travel time), and known visited/seen/rumored places (with concise
    /// summaries and open hooks) for Storyteller turn-fact injection.
    #[must_use]
    pub fn render_storyteller_context(&self) -> String {
        let Some(region) = self.active_region() else {
            return String::new();
        };
        let mut out = String::new();
        let _ = writeln!(out, "Region: {} ({})", region.title, region.id);
        let region_look = region.look.trim();
        if !region_look.is_empty() {
            let _ = writeln!(out, "Region look: {region_look}");
        }

        if let Some(current) = region.nodes.get(&self.party_location) {
            let _ = writeln!(
                out,
                "Current place: {} [id={}; kind={}; scale={}; state={}]",
                current.name,
                current.id,
                current.kind.key(),
                current.scale.key(),
                current.visibility.key()
            );
            if !current.summary.is_empty() {
                let _ = writeln!(out, "Summary: {}", current.summary);
            }
            if !current.open_hooks.is_empty() {
                let _ = writeln!(out, "Open hooks: {}", current.open_hooks.join("; "));
            }
        }

        append_visible_exits(&mut out, region, &self.party_location);
        append_known_places(&mut out, region, &self.party_location);
        out
    }

    /// Builds a strict fog-of-war-safe projection for player clients.
    ///
    /// Every `Hidden` node and `Hidden` edge (plus any edge touching a `Hidden` node) is omitted.
    /// On `Rumored` and `Seen` nodes, interior data (`cached_plate`, `npcs`, `clue_ids`,
    /// `open_hooks`, `thing_notes`) is redacted; `Rumored` nodes also redact `summary`.
    #[must_use]
    pub fn project_for_player(&self) -> AtlasPlayerView {
        let Some(region) = self.active_region() else {
            return AtlasPlayerView::default();
        };
        let reachable = reachable_in_region(region, &self.party_location);
        let visible_ids: BTreeSet<&str> = region
            .nodes
            .values()
            .filter(|node| node.visibility.is_visible_to_player())
            .map(|node| node.id.as_str())
            .collect();

        let places = region
            .nodes
            .values()
            .filter(|node| node.visibility.is_visible_to_player())
            .map(|node| project_place(node, &self.party_location, &reachable, &visible_ids))
            .collect();

        let edges = region
            .edges
            .iter()
            .filter(|edge| {
                edge.state != EdgeState::Hidden
                    && visible_ids.contains(edge.from.as_str())
                    && visible_ids.contains(edge.to.as_str())
            })
            .map(|edge| AtlasPlayerEdge {
                id: edge.id.clone(),
                from: edge.from.clone(),
                to: edge.to.clone(),
                bidirectional: edge.bidirectional,
                label: edge.label.clone(),
                kind: edge.kind,
                compass: edge.compass,
                travel_minutes: edge.travel_minutes,
                state: edge.state,
                lock_reason: edge.lock_reason.clone(),
            })
            .collect();

        AtlasPlayerView {
            region_id: region.id.clone(),
            region_title: region.title.clone(),
            backdrop_media: region.backdrop_media.clone(),
            party_location: self.party_location.clone(),
            places,
            edges,
        }
    }
}

pub(super) fn reachable_in_region(region: &RegionAtlas, start_id: &str) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let Some(start) = region.nodes.get(start_id) else {
        return visited;
    };
    if start.visibility.is_hidden() {
        return visited;
    }

    let mut queue = VecDeque::new();
    visited.insert(start_id.to_owned());
    queue.push_back(start_id.to_owned());

    while let Some(current) = queue.pop_front() {
        for edge in &region.edges {
            if !edge.state.is_traversable() {
                continue;
            }
            let Some(next_id) = edge.target_from(&current) else {
                continue;
            };
            let Some(next_node) = region.nodes.get(next_id) else {
                continue;
            };
            if next_node.visibility.is_hidden() {
                continue;
            }
            if visited.insert(next_id.to_owned()) {
                queue.push_back(next_id.to_owned());
            }
        }
    }

    visited
}

fn append_visible_exits(out: &mut String, region: &RegionAtlas, party_location: &str) {
    let exits: Vec<(&PlaceEdge, &PlaceNode)> = region
        .edges
        .iter()
        .filter(|edge| edge.state != EdgeState::Hidden)
        .filter_map(|edge| {
            let target_id = edge.target_from(party_location)?;
            let target = region.nodes.get(target_id)?;
            target
                .visibility
                .is_visible_to_player()
                .then_some((edge, target))
        })
        .take(MAXIMUM_CONTEXT_EXITS)
        .collect();

    if exits.is_empty() {
        out.push_str("Visible exits: none\n");
        return;
    }
    out.push_str("Visible exits:\n");
    for (edge, target) in exits {
        let compass = edge.compass.map_or("none", CompassDir::key);
        let travel_minutes = edge.kind.effective_travel_minutes(edge.travel_minutes);
        let _ = write!(
            out,
            "- {} (id={}, via={}, kind={}, dir={}, travel={}m, state={}",
            target.name,
            target.id,
            edge.id,
            edge.kind.key(),
            compass,
            travel_minutes,
            edge.state.key()
        );
        if let Some(reason) = &edge.lock_reason {
            let _ = write!(out, ", reason={reason}");
        }
        let _ = writeln!(out, "): {}", edge.label);
    }
}

fn truncate_context_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let keep = max_chars.saturating_sub(3);
    let mut clipped: String = trimmed.chars().take(keep).collect();
    if let Some(last_space) = clipped.rfind(' ')
        && last_space > keep / 2
    {
        clipped.truncate(last_space);
    }
    clipped.push_str("...");
    clipped
}

fn append_known_places(out: &mut String, region: &RegionAtlas, party_location: &str) {
    let mut known: Vec<&PlaceNode> = region
        .nodes
        .values()
        .filter(|node| node.visibility.is_visible_to_player() && node.id != party_location)
        .collect();
    known.sort_by(|left, right| {
        right
            .visibility
            .rank()
            .cmp(&left.visibility.rank())
            .then_with(|| left.id.cmp(&right.id))
    });
    known.truncate(MAXIMUM_CONTEXT_PLACES);

    if known.is_empty() {
        return;
    }
    out.push_str("Known places:\n");
    for place in known {
        let _ = write!(
            out,
            "- {} (id={}, {})",
            place.name,
            place.id,
            place.visibility.key()
        );
        if place.visibility == DiscoveryState::Rumored {
            if let Some(rumor) = &place.rumor_note {
                let _ = write!(
                    out,
                    ": {}",
                    truncate_context_text(rumor, MAXIMUM_CONTEXT_PLACE_SUMMARY_CHARS)
                );
            }
        } else if !place.summary.trim().is_empty() {
            let _ = write!(
                out,
                ": {}",
                truncate_context_text(&place.summary, MAXIMUM_CONTEXT_PLACE_SUMMARY_CHARS)
            );
        }
        if !place.open_hooks.is_empty() {
            let hooks: Vec<String> = place
                .open_hooks
                .iter()
                .take(MAXIMUM_CONTEXT_PLACE_HOOKS)
                .map(|hook| truncate_context_text(hook, 80))
                .collect();
            let _ = write!(out, " [hooks: {}]", hooks.join("; "));
        }
        out.push('\n');
    }
}

fn project_place(
    node: &PlaceNode,
    party_location: &str,
    reachable: &BTreeSet<String>,
    visible_ids: &BTreeSet<&str>,
) -> AtlasPlayerPlace {
    let visited = node.visibility.is_visited();
    let parent_id = node
        .parent_id
        .as_ref()
        .filter(|pid| visible_ids.contains(pid.as_str()))
        .cloned();
    AtlasPlayerPlace {
        id: node.id.clone(),
        name: node.name.clone(),
        parent_id,
        scale: node.scale,
        kind: node.kind,
        visibility: node.visibility,
        x: node.pos[0],
        y: node.pos[1],
        here: node.id == party_location,
        reachable: reachable.contains(&node.id),
        plate: visited
            .then(|| node.cached_plate.as_ref().map(|plate| plate.media.clone()))
            .flatten(),
        summary: if node.visibility == DiscoveryState::Rumored {
            String::new()
        } else {
            node.summary.clone()
        },
        rumor_note: node.rumor_note.clone(),
        npcs: if visited {
            node.npcs.iter().map(|npc| npc.name.clone()).collect()
        } else {
            Vec::new()
        },
        clue_ids: if visited {
            node.clue_ids.clone()
        } else {
            Vec::new()
        },
        open_hooks: if visited {
            node.open_hooks.clone()
        } else {
            Vec::new()
        },
        thing_notes: if visited {
            node.thing_notes.clone()
        } else {
            BTreeMap::new()
        },
    }
}

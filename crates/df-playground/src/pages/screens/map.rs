//! Map screen: Living Atlas graph with place detail cards and linear-path fallback.

use super::shared::{blocks, button, empty, heading, mark, notice, problem, simple_row};
use super::tap::PageTap;
use super::{PagesInput, WayCard};
use crate::pages::wire::{MapEdge, MapPlace};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::page::{Block, MapNode, MapWay, NodeState, Row};
use crate::phone_kit::shell::{ButtonKind, PillTone};

/// Where the map's `index`th place of `count` sits: a path winding up from the bottom.
fn place_point(index: usize, count: usize) -> (u8, u8) {
    const COLUMNS: [u8; 4] = [22, 50, 78, 50];
    let span = count.saturating_sub(1).max(1);
    let rise = u8::try_from((index * 52 / span).min(52)).unwrap_or(52);
    (COLUMNS[index % COLUMNS.len()], 88 - rise)
}

/// A name that no node before it has, so a way finds its two ends.
fn unique_name(nodes: &[MapNode], name: &str) -> String {
    let taken = |candidate: &str| nodes.iter().any(|node| node.name == candidate);
    if !taken(name) {
        return name.to_owned();
    }
    (2..)
        .map(|number| format!("{name} ({number})"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| name.to_owned())
}

fn visibility_badge(place: &MapPlace) -> (&'static str, PillTone) {
    if place.here {
        return ("Here", PillTone::Accent);
    }
    match place.visibility.as_deref() {
        Some("cleared") => ("Cleared", PillTone::Good),
        Some("visited") => ("Visited", PillTone::Good),
        Some("seen") => ("Seen", PillTone::Neutral),
        Some("rumored") => ("Rumored", PillTone::Warn),
        _ => ("Visited", PillTone::Neutral),
    }
}

fn atlas_detail_card(place: &MapPlace, edges: &[MapEdge]) -> Vec<Block> {
    let (badge_text, badge_tone) = visibility_badge(place);
    let primary_text = place.summary.clone().or_else(|| place.rumor_note.clone());
    let secondary_note = place
        .summary
        .as_ref()
        .and(place.rumor_note.as_ref())
        .cloned();
    let mut rows = vec![Row {
        label: place.name.clone(),
        value: primary_text,
        because: secondary_note,
        change: None,
        mark: Some(mark(badge_text, badge_tone)),
        picture: place.plate.clone(),
        action: None,
    }];
    if !place.npcs.is_empty() {
        rows.push(simple_row(
            "People last seen here",
            Some(place.npcs.join(", ")),
        ));
    }
    if !place.open_hooks.is_empty() {
        rows.push(simple_row("Open leads", Some(place.open_hooks.join("\n"))));
    }
    let mut card = vec![Block::Rows { rows }];
    if place.reachable && !place.here {
        card.push(Block::Buttons {
            buttons: vec![button(
                "Go here",
                ButtonKind::Primary,
                PageTap::Travel(place.id.clone()).action(),
            )],
        });
    } else if !place.here {
        let blocked_reason = edges
            .iter()
            .find(|edge| {
                (edge.from == place.id || edge.to == place.id)
                    && (edge.state == "locked" || edge.state == "blocked")
                    && edge.lock_reason.is_some()
            })
            .and_then(|edge| edge.lock_reason.as_deref())
            .or(place.refused.as_deref());
        if let Some(reason) = blocked_reason {
            card.push(notice(PillTone::Warn, reason));
        }
    }
    card
}

fn atlas_map(input: &PagesInput<'_>) -> PhonePanels {
    let pages = input.pages;
    let selected = input
        .ui
        .selected_place
        .as_deref()
        .and_then(|id| pages.places.iter().find(|place| place.id == id))
        .or_else(|| pages.places.iter().find(|place| place.here))
        .or_else(|| pages.places.first());
    let nodes: Vec<MapNode> = pages
        .places
        .iter()
        .map(|place| {
            let state = if place.here {
                NodeState::Here
            } else if matches!(place.visibility.as_deref(), Some("visited" | "cleared")) {
                NodeState::Visited
            } else {
                NodeState::Unvisited
            };
            let note = if place.here {
                Some("Here".to_owned())
            } else {
                match place.visibility.as_deref() {
                    Some("cleared") => Some("Cleared".to_owned()),
                    Some("seen") => Some("Seen".to_owned()),
                    Some("rumored") => Some("Rumored".to_owned()),
                    _ => None,
                }
            };
            MapNode {
                id: Some(place.id.clone()),
                name: place.name.clone(),
                x: place.x.unwrap_or(50),
                y: place.y.unwrap_or(50),
                plate: place.plate.clone(),
                state,
                note,
                selected: selected.is_some_and(|sel| sel.id == place.id),
                action: Some(PageTap::SelectPlace(place.id.clone()).action()),
            }
        })
        .collect();
    let is_rumored = |id: &str| {
        pages
            .places
            .iter()
            .find(|place| place.id == id)
            .is_some_and(|place| place.visibility.as_deref() == Some("rumored"))
    };
    let ways: Vec<MapWay> = pages
        .edges
        .iter()
        .map(|edge| {
            let blocked = edge.state == "locked" || edge.state == "blocked";
            let dashed = !blocked && (is_rumored(&edge.from) || is_rumored(&edge.to));
            MapWay {
                from: edge.from.clone(),
                to: edge.to.clone(),
                blocked,
                dashed,
            }
        })
        .collect();
    let here_name = pages.place.as_deref().or_else(|| {
        pages
            .places
            .iter()
            .find(|place| place.here)
            .map(|place| place.name.as_str())
    });
    let mut page = vec![
        heading(
            "Map",
            here_name.map(|place| format!("You are here: {place}")),
        ),
        Block::Map { nodes, ways },
    ];
    if let Some(place) = selected {
        page.extend(atlas_detail_card(place, &pages.edges));
    }
    page.extend(problem(input));
    blocks(page)
}

pub(super) fn map(input: &PagesInput<'_>) -> PhonePanels {
    let pages = input.pages;
    let use_atlas_graph = !pages.places.is_empty()
        && pages
            .places
            .iter()
            .all(|place| place.x.is_some() && place.y.is_some())
        && (!pages.edges.is_empty() || pages.places.iter().any(|place| place.visibility.is_some()));
    if use_atlas_graph {
        return atlas_map(input);
    }
    let mut nodes: Vec<MapNode> = Vec::new();
    let mut ways: Vec<MapWay> = Vec::new();
    let mut here: Option<String> = None;
    for (index, place) in pages.places.iter().enumerate() {
        let (x, y) = place_point(index, pages.places.len());
        let name = unique_name(&nodes, &place.name);
        if let Some(before) = nodes.last() {
            ways.push(MapWay {
                from: before.name.clone(),
                to: name.clone(),
                blocked: false,
                dashed: false,
            });
        }
        if place.here {
            here = Some(name.clone());
        }
        nodes.push(MapNode {
            id: None,
            name,
            x,
            y,
            plate: place.plate.clone(),
            state: if place.here {
                NodeState::Here
            } else {
                NodeState::Visited
            },
            note: None,
            selected: false,
            // A place a card goes back to sends that card; any other is told why it cannot.
            action: (!place.here).then(|| match place.card {
                Some(card) => PageTap::Say(card).action(),
                None => PageTap::Refused(place.id.clone()).action(),
            }),
        });
    }
    // A way that goes back to a place on the map is that place's tap, not a new place.
    let back: Vec<usize> = pages.places.iter().filter_map(|place| place.card).collect();
    let onward: Vec<&WayCard> = input
        .ways
        .iter()
        .filter(|way| !back.contains(&way.index))
        .collect();
    let count = onward.len();
    for (index, way) in onward.into_iter().enumerate() {
        let name = unique_name(&nodes, &way.label);
        if let Some(from) = &here {
            ways.push(MapWay {
                from: from.clone(),
                to: name.clone(),
                blocked: false,
                dashed: false,
            });
        }
        let x = u8::try_from((index + 1) * 100 / (count + 1)).unwrap_or(50);
        nodes.push(MapNode {
            id: None,
            name,
            x,
            y: 12,
            plate: None,
            state: NodeState::Unvisited,
            note: None,
            selected: false,
            action: Some(PageTap::Say(way.index).action()),
        });
    }
    let caption = pages
        .place
        .as_ref()
        .map(|place| format!("You are here: {place}"));
    let mut page = vec![heading("Where you have been", caption)];
    if nodes.is_empty() {
        let mut panels = blocks(page);
        panels.empty = Some(empty(
            "No places yet",
            "The places you reach show up here, with the ways on from where you are.",
        ));
        return panels;
    }
    page.push(Block::Map { nodes, ways });
    if let Some(reason) = &input.ui.refused {
        page.push(notice(PillTone::Warn, reason));
    }
    page.push(if input.ways.is_empty() {
        Block::Paragraph {
            text: "When the table asks where you go next, the ways from here show on the map."
                .to_owned(),
        }
    } else {
        heading(
            "Tap a way to go",
            Some("Or say where you want to go on the Act page.".to_owned()),
        )
    });
    page.extend(problem(input));
    blocks(page)
}

//! Free Roam and authored-place seeding for [`super::WorldAtlas`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::error::AtlasError;
use super::layout::{DEFAULT_START_POS, make_unique_edge_id, solve_node_position};
use super::room::{PartyStaging, RoomBlueprint, RoomState, RoomZone, ScreenPosition};
use super::types::{
    CompassDir, DiscoveryState, EdgeKind, EdgeState, FREE_ROAM_REGION_ID, FREE_ROAM_START_ID,
    MAXIMUM_EDGES_PER_REGION, MAXIMUM_PLACES_PER_REGION, PlaceEdge, PlaceKind, PlaceNode,
    PlaceScale, RegionAtlas, SeedPlace, WorldAtlas, normalize_optional_text, validate_id,
};

impl WorldAtlas {
    /// Seeds the default Free Roam starting hub (`Lantern Crossroads`) with three visible adjacent
    /// landmarks connected by open bidirectional streets and a canonical starting room blueprint.
    #[must_use]
    pub fn seed_free_roam() -> Self {
        let mut start = PlaceNode::empty(
            FREE_ROAM_START_ID.to_owned(),
            "Lantern Crossroads".to_owned(),
            PlaceScale::Site,
            PlaceKind::Landmark,
            DiscoveryState::Visited,
            DEFAULT_START_POS,
            "A cobbled town square lit by iron pole lanterns where three lively lanes meet."
                .to_owned(),
        );
        let entrance =
            "South cobblestone approach entering Lantern Crossroads facing the open square."
                .to_owned();
        start.room_blueprint = Some(RoomBlueprint {
            architecture: "Open cobbled town square framed by weathered timber-and-stone eaves, \
                a stone tavern facade to the northwest, an arched market entrance to the north, \
                and iron street-lantern posts along the perimeter."
                .to_owned(),
            lighting: "Cool misty dawn daylight warmed by glowing amber iron street lanterns and \
                golden light spilling from the tavern windows."
                .to_owned(),
            palette: "Wet slate-grey cobblestones, warm honey timber, tarnished iron, soft dawn \
                mist, and amber lantern glow."
                .to_owned(),
            entry_threshold: entrance.clone(),
            zones: vec![
                RoomZone {
                    id: "tavern_front".to_owned(),
                    name: "Wayfarer's Rest Doorway".to_owned(),
                    screen_position: ScreenPosition::Left,
                    description: "Heavy oak tavern door beneath a hanging iron lantern and \
                        glowing leaded amber windows."
                        .to_owned(),
                },
                RoomZone {
                    id: "central_cobbles".to_owned(),
                    name: "Central Crossroads".to_owned(),
                    screen_position: ScreenPosition::Center,
                    description: "Wet cobbled square around a tall wrought-iron lantern post \
                        where three lively lanes converge."
                        .to_owned(),
                },
                RoomZone {
                    id: "charter_post".to_owned(),
                    name: "Charter Board Shelter".to_owned(),
                    screen_position: ScreenPosition::Right,
                    description: "Timber-roofed oak notice board pinned with wax-sealed bounties, \
                        road warnings, and courier postings."
                        .to_owned(),
                },
                RoomZone {
                    id: "market_arch".to_owned(),
                    name: "Market Lane Archway".to_owned(),
                    screen_position: ScreenPosition::Background,
                    description: "Weathered stone archway opening north into canvas-canopied \
                        merchant stalls strung with copper lamps."
                        .to_owned(),
                },
            ],
            discovered_features: Vec::new(),
        });
        start.room_state = Some(RoomState {
            party_staging: PartyStaging::Threshold { entrance },
            occupants: Vec::new(),
            state_changes: Vec::new(),
        });

        let mut nodes = BTreeMap::new();
        for node in [
            start,
            PlaceNode::empty(
                "wayfarers_rest".to_owned(),
                "The Wayfarer's Rest".to_owned(),
                PlaceScale::Site,
                PlaceKind::Tavern,
                DiscoveryState::Seen,
                [28, 38],
                "A warm timber-and-stone tavern with glowing leaded windows northwest of the \
                 square."
                    .to_owned(),
            ),
            PlaceNode::empty(
                "charter_board".to_owned(),
                "The Charter Board".to_owned(),
                PlaceScale::Site,
                PlaceKind::Landmark,
                DiscoveryState::Seen,
                [72, 40],
                "A sheltered oak notice board pinned with local bounties, road warnings, and \
                 courier postings."
                    .to_owned(),
            ),
            PlaceNode::empty(
                "market_lane".to_owned(),
                "Market Lane".to_owned(),
                PlaceScale::Site,
                PlaceKind::Market,
                DiscoveryState::Seen,
                [50, 24],
                "A canvas-canopied merchant lane stretching north beneath strings of copper lamps."
                    .to_owned(),
            ),
        ] {
            nodes.insert(node.id.clone(), node);
        }

        let edges = vec![
            PlaceEdge::open_bidirectional(
                "edge_lantern_crossroads_wayfarers_rest".to_owned(),
                FREE_ROAM_START_ID.to_owned(),
                "wayfarers_rest".to_owned(),
                "Cobblestone walk to The Wayfarer's Rest".to_owned(),
                EdgeKind::Street,
                Some(CompassDir::Nw),
                2,
            ),
            PlaceEdge::open_bidirectional(
                "edge_lantern_crossroads_charter_board".to_owned(),
                FREE_ROAM_START_ID.to_owned(),
                "charter_board".to_owned(),
                "Lantern-lit path to The Charter Board".to_owned(),
                EdgeKind::Street,
                Some(CompassDir::Ne),
                1,
            ),
            PlaceEdge::open_bidirectional(
                "edge_lantern_crossroads_market_lane".to_owned(),
                FREE_ROAM_START_ID.to_owned(),
                "market_lane".to_owned(),
                "North archway into Market Lane".to_owned(),
                EdgeKind::Street,
                Some(CompassDir::N),
                3,
            ),
        ];

        let mut regions = BTreeMap::new();
        regions.insert(
            FREE_ROAM_REGION_ID.to_owned(),
            RegionAtlas {
                id: FREE_ROAM_REGION_ID.to_owned(),
                title: "Lantern Crossroads".to_owned(),
                look: "Warm cobblestone lanes, weathered stone arches, timber eaves, and hanging \
                       iron lanterns at dusk."
                    .to_owned(),
                backdrop_media: None,
                nodes,
                edges,
            },
        );

        Self {
            active_region_id: FREE_ROAM_REGION_ID.to_owned(),
            regions,
            party_location: FREE_ROAM_START_ID.to_owned(),
            npc_portraits: BTreeMap::new(),
            npc_visual_conditions: BTreeMap::new(),
        }
    }

    /// Seeds a region atlas from authored places and links without exposing unvisited areas.
    ///
    /// The starting place begins as [`DiscoveryState::Visited`] at `[50, 56]`. Places directly
    /// adjacent to the starting place through a non-`Hidden` edge start as [`DiscoveryState::Seen`]
    /// unless overridden on [`SeedPlace::visibility`]; all deeper places start as
    /// [`DiscoveryState::Hidden`].
    pub fn seed_from_named_places(
        region_id: impl Into<String>,
        region_title: impl Into<String>,
        starting_id: impl Into<String>,
        starting_name: impl Into<String>,
        places: &[SeedPlace],
    ) -> Result<Self, AtlasError> {
        let region_id = region_id.into();
        let region_title = region_title.into();
        let starting_id = starting_id.into();
        let starting_name = starting_name.into();

        validate_id(&region_id)?;
        validate_id(&starting_id)?;
        if region_title.trim().is_empty() || starting_name.trim().is_empty() {
            return Err(AtlasError::EmptyName);
        }

        let seed_by_id = index_seed_places(places)?;
        let total = seed_by_id.len() + usize::from(!seed_by_id.contains_key(starting_id.as_str()));
        if total > MAXIMUM_PLACES_PER_REGION {
            return Err(AtlasError::RegionFull {
                maximum_places: MAXIMUM_PLACES_PER_REGION,
            });
        }

        let edges = collect_seed_edges(places, &starting_id, &seed_by_id)?;
        let nodes = place_seeded_nodes(&starting_id, &starting_name, &seed_by_id, &edges);

        let mut regions = BTreeMap::new();
        regions.insert(
            region_id.clone(),
            RegionAtlas {
                id: region_id.clone(),
                title: region_title.trim().to_owned(),
                look: String::new(),
                backdrop_media: None,
                nodes,
                edges,
            },
        );

        Ok(Self {
            active_region_id: region_id,
            regions,
            party_location: starting_id,
            npc_portraits: BTreeMap::new(),
            npc_visual_conditions: BTreeMap::new(),
        })
    }
}

fn index_seed_places(places: &[SeedPlace]) -> Result<BTreeMap<&str, &SeedPlace>, AtlasError> {
    let mut seed_by_id = BTreeMap::new();
    for place in places {
        validate_id(&place.id)?;
        if place.name.trim().is_empty() {
            return Err(AtlasError::EmptyName);
        }
        if let Some(parent_id) = &place.parent_id {
            validate_id(parent_id)?;
        }
        seed_by_id.insert(place.id.as_str(), place);
    }
    Ok(seed_by_id)
}

fn collect_seed_edges(
    places: &[SeedPlace],
    starting_id: &str,
    seed_by_id: &BTreeMap<&str, &SeedPlace>,
) -> Result<Vec<PlaceEdge>, AtlasError> {
    let mut edges = Vec::new();
    for place in places {
        for link in &place.links {
            validate_id(&link.to)?;
            if link.to == place.id {
                return Err(AtlasError::SelfLoopEdge {
                    place_id: place.id.clone(),
                });
            }
            if link.to != starting_id && !seed_by_id.contains_key(link.to.as_str()) {
                return Err(AtlasError::UnknownPlace {
                    place_id: link.to.clone(),
                });
            }
            if link.label.trim().is_empty() {
                return Err(AtlasError::EmptyEdgeLabel);
            }
            let duplicate = edges.iter().any(|existing: &PlaceEdge| {
                existing.connects(&place.id, &link.to)
                    || (link.bidirectional && existing.connects(&link.to, &place.id))
            });
            if duplicate {
                continue;
            }
            if edges.len() >= MAXIMUM_EDGES_PER_REGION {
                return Err(AtlasError::EdgesFull {
                    maximum_edges: MAXIMUM_EDGES_PER_REGION,
                });
            }
            let edge_id = make_unique_edge_id(&edges, &place.id, &link.to);
            edges.push(PlaceEdge {
                id: edge_id,
                from: place.id.clone(),
                to: link.to.clone(),
                bidirectional: link.bidirectional,
                label: link.label.trim().to_owned(),
                kind: link.kind,
                compass: link.compass,
                travel_minutes: link.kind.effective_travel_minutes(link.travel_minutes),
                state: link.state,
                lock_reason: normalize_optional_text(link.lock_reason.as_deref()),
            });
        }
    }
    Ok(edges)
}

fn place_seeded_nodes(
    starting_id: &str,
    starting_name: &str,
    seed_by_id: &BTreeMap<&str, &SeedPlace>,
    edges: &[PlaceEdge],
) -> BTreeMap<String, PlaceNode> {
    let adjacent_to_start: BTreeSet<&str> = edges
        .iter()
        .filter(|edge| edge.state != EdgeState::Hidden)
        .filter_map(|edge| edge.target_from(starting_id))
        .collect();

    let mut nodes = BTreeMap::new();
    let start_node = match seed_by_id.get(starting_id).copied() {
        Some(seed) => build_seeded_node(seed, DiscoveryState::Visited, DEFAULT_START_POS),
        None => PlaceNode::empty(
            starting_id.to_owned(),
            starting_name.trim().to_owned(),
            PlaceScale::Site,
            PlaceKind::Landmark,
            DiscoveryState::Visited,
            DEFAULT_START_POS,
            String::new(),
        ),
    };
    nodes.insert(starting_id.to_owned(), start_node);

    let mut queue = VecDeque::from([starting_id.to_owned()]);
    while let Some(anchor_id) = queue.pop_front() {
        let Some(anchor_pos) = nodes.get(&anchor_id).map(|node| node.pos) else {
            continue;
        };
        for edge in edges {
            let Some(next_id) = edge.target_from(&anchor_id) else {
                continue;
            };
            if nodes.contains_key(next_id) {
                continue;
            }
            let Some(seed) = seed_by_id.get(next_id).copied() else {
                continue;
            };
            let visibility = seed.visibility.unwrap_or_else(|| {
                if adjacent_to_start.contains(next_id) {
                    DiscoveryState::Seen
                } else {
                    DiscoveryState::Hidden
                }
            });
            let occupied: Vec<[u8; 2]> = nodes.values().map(|node| node.pos).collect();
            let pos = solve_node_position(anchor_pos, edge.compass, next_id, &occupied);
            nodes.insert(next_id.to_owned(), build_seeded_node(seed, visibility, pos));
            queue.push_back(next_id.to_owned());
        }
    }

    for (&place_id, &seed) in seed_by_id {
        if nodes.contains_key(place_id) {
            continue;
        }
        let visibility = seed.visibility.unwrap_or(DiscoveryState::Hidden);
        let occupied: Vec<[u8; 2]> = nodes.values().map(|node| node.pos).collect();
        let pos = solve_node_position(DEFAULT_START_POS, None, place_id, &occupied);
        nodes.insert(
            place_id.to_owned(),
            build_seeded_node(seed, visibility, pos),
        );
    }

    nodes
}

fn build_seeded_node(seed: &SeedPlace, visibility: DiscoveryState, pos: [u8; 2]) -> PlaceNode {
    let mut node = PlaceNode::empty(
        seed.id.clone(),
        seed.name.trim().to_owned(),
        seed.scale,
        seed.kind,
        visibility,
        pos,
        seed.summary.trim().to_owned(),
    );
    node.parent_id.clone_from(&seed.parent_id);
    node.battle_level.clone_from(&seed.battle_level);
    node
}

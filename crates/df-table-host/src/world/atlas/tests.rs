//! Unit tests for the server-authoritative Living Atlas graph.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use super::layout::{MINIMUM_NODE_SEPARATION_SQ, dist_sq};
use super::*;

fn assert_enum_keys_match_serde<T>(variants: &[T], key_of: fn(T) -> &'static str)
where
    T: Copy + Eq + fmt::Debug + Serialize + for<'de> Deserialize<'de>,
{
    for &variant in variants {
        let key = key_of(variant);
        let encoded = serde_json::to_string(&variant).unwrap();
        assert_eq!(encoded, format!("\"{key}\""));
        let decoded: T = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, variant);
    }
}

#[test]
fn closed_enums_serialize_as_lowercase_snake_case_matching_keys() {
    assert_enum_keys_match_serde(&PlaceScale::ALL, PlaceScale::key);
    assert_enum_keys_match_serde(&PlaceKind::ALL, PlaceKind::key);
    assert_enum_keys_match_serde(&DiscoveryState::ALL, DiscoveryState::key);
    assert_enum_keys_match_serde(&EdgeKind::ALL, EdgeKind::key);
    assert_enum_keys_match_serde(&EdgeState::ALL, EdgeState::key);
    assert_enum_keys_match_serde(&CompassDir::ALL, CompassDir::key);

    for variant in CompassDir::ALL {
        assert_eq!(CompassDir::from_key(variant.key()), Some(variant));
    }
    assert_eq!(CompassDir::from_key("ne"), Some(CompassDir::Ne));
    assert_eq!(CompassDir::from_key("unknown"), None);
}

#[test]
fn valid_atlas_id_accepts_canonical_slugs_and_rejects_invalid_strings() {
    assert!(is_valid_atlas_id("lantern_crossroads"));
    assert!(is_valid_atlas_id("room-01_a"));
    assert!(is_valid_atlas_id(&"a".repeat(MAXIMUM_ATLAS_ID_LEN)));

    assert!(!is_valid_atlas_id(""));
    assert!(!is_valid_atlas_id(&"a".repeat(MAXIMUM_ATLAS_ID_LEN + 1)));
    assert!(!is_valid_atlas_id("LanternCrossroads"));
    assert!(!is_valid_atlas_id("lantern crossroads"));
    assert!(!is_valid_atlas_id("lantern/crossroads"));
}

#[test]
fn seed_free_roam_creates_expected_hub_coordinates_and_open_bidirectional_edges() {
    let atlas = WorldAtlas::seed_free_roam();
    assert_eq!(atlas.active_region_id, "lantern_crossroads_region");
    assert_eq!(atlas.party_location, "lantern_crossroads");

    let region = atlas.active_region().unwrap();
    assert_eq!(region.nodes.len(), 4);
    assert_eq!(region.edges.len(), 3);

    let start = atlas.current_node().unwrap();
    assert_eq!(start.visibility, DiscoveryState::Visited);
    assert_eq!(start.pos, [50, 56]);

    assert_eq!(
        region.nodes["wayfarers_rest"].visibility,
        DiscoveryState::Seen
    );
    assert_eq!(region.nodes["wayfarers_rest"].pos, [28, 38]);
    assert_eq!(
        region.nodes["charter_board"].visibility,
        DiscoveryState::Seen
    );
    assert_eq!(region.nodes["charter_board"].pos, [72, 40]);
    assert_eq!(region.nodes["market_lane"].visibility, DiscoveryState::Seen);
    assert_eq!(region.nodes["market_lane"].pos, [50, 24]);

    for edge in &region.edges {
        assert!(edge.bidirectional);
        assert_eq!(edge.state, EdgeState::Open);
        assert!(is_valid_atlas_id(&edge.id));
    }

    let reachable = atlas.reachable_place_ids();
    assert_eq!(
        reachable,
        BTreeSet::from([
            "lantern_crossroads".to_owned(),
            "wayfarers_rest".to_owned(),
            "charter_board".to_owned(),
            "market_lane".to_owned(),
        ])
    );
}

#[test]
fn compass_layout_solver_places_all_twelve_directions_deterministically_without_overlap() {
    let mut atlas_a =
        WorldAtlas::seed_from_named_places("test_region", "Test Region", "hub", "Central Hub", &[])
            .unwrap();
    let mut atlas_b = atlas_a.clone();

    let discoveries: Vec<PlaceDiscovery> = CompassDir::ALL
        .iter()
        .enumerate()
        .map(|(index, &dir)| PlaceDiscovery {
            id: format!("spoke_{index}_{}", dir.key()),
            name: format!("Spoke {}", dir.key()),
            kind: PlaceKind::Landmark,
            scale: PlaceScale::Site,
            parent_id: None,
            from_place_id: "hub".to_owned(),
            edge_label: format!("Path {}", dir.key()),
            edge_kind: EdgeKind::Road,
            compass: Some(dir),
            visibility: DiscoveryState::Seen,
            rumor_note: None,
        })
        .collect();

    atlas_a
        .apply_spatial_update(SpatialUpdate::Stay, &discoveries, &[])
        .unwrap();
    atlas_b
        .apply_spatial_update(SpatialUpdate::Stay, &discoveries, &[])
        .unwrap();

    assert_eq!(atlas_a, atlas_b);

    let coords: Vec<(&String, [u8; 2])> = atlas_a
        .active_region()
        .unwrap()
        .nodes
        .iter()
        .map(|(id, node)| (id, node.pos))
        .collect();
    assert_eq!(coords.len(), 13);

    for (id, pos) in &coords {
        assert!(
            (MINIMUM_MAP_COORD..=MAXIMUM_MAP_COORD).contains(&pos[0])
                && (MINIMUM_MAP_COORD..=MAXIMUM_MAP_COORD).contains(&pos[1]),
            "node {id} placed out of bounds at {pos:?}"
        );
    }
    for i in 0..coords.len() {
        for j in (i + 1)..coords.len() {
            assert!(
                dist_sq(coords[i].1, coords[j].1) >= MINIMUM_NODE_SEPARATION_SQ,
                "nodes {} {:?} and {} {:?} overlap",
                coords[i].0,
                coords[i].1,
                coords[j].0,
                coords[j].1
            );
        }
    }
}

#[test]
fn repeated_discoveries_in_same_direction_collide_cleanly_without_jumping_existing_nodes() {
    let mut atlas =
        WorldAtlas::seed_from_named_places("crowd_region", "Crowd Region", "hub", "Hub", &[])
            .unwrap();

    let mut recorded_positions: BTreeMap<String, [u8; 2]> = BTreeMap::new();
    recorded_positions.insert("hub".to_owned(), [50, 56]);

    for index in 0..8 {
        let id = format!("north_spot_{index}");
        let discovery = PlaceDiscovery {
            id: id.clone(),
            name: format!("North Spot {index}"),
            kind: PlaceKind::Street,
            scale: PlaceScale::Site,
            parent_id: None,
            from_place_id: "hub".to_owned(),
            edge_label: "North lane".to_owned(),
            edge_kind: EdgeKind::Street,
            compass: Some(CompassDir::N),
            visibility: DiscoveryState::Seen,
            rumor_note: None,
        };
        atlas
            .apply_spatial_update(SpatialUpdate::Stay, &[discovery], &[])
            .unwrap();

        for (prev_id, prev_pos) in &recorded_positions {
            assert_eq!(atlas.node(prev_id).unwrap().pos, *prev_pos);
        }
        let new_pos = atlas.node(&id).unwrap().pos;
        assert!((MINIMUM_MAP_COORD..=MAXIMUM_MAP_COORD).contains(&new_pos[0]));
        assert!((MINIMUM_MAP_COORD..=MAXIMUM_MAP_COORD).contains(&new_pos[1]));
        for prev_pos in recorded_positions.values() {
            assert!(dist_sq(new_pos, *prev_pos) >= MINIMUM_NODE_SEPARATION_SQ);
        }
        recorded_positions.insert(id, new_pos);
    }
}

#[test]
fn discover_and_move_deduplicates_existing_place_and_treats_it_as_move_to_known() {
    let mut atlas = WorldAtlas::seed_free_roam();
    let original_pos = atlas.node("wayfarers_rest").unwrap().pos;
    let original_name = atlas.node("wayfarers_rest").unwrap().name.clone();

    let outcome = atlas
        .apply_spatial_update(
            SpatialUpdate::DiscoverAndMove {
                id: "wayfarers_rest".to_owned(),
                name: "Duplicate Tavern Name".to_owned(),
                kind: PlaceKind::Tavern,
                scale: PlaceScale::Site,
                parent_id: None,
                edge_label: "Side door".to_owned(),
                edge_kind: EdgeKind::Door,
                compass: Some(CompassDir::S),
                summary: "Should not overwrite existing place".to_owned(),
            },
            &[],
            &[],
        )
        .unwrap();

    assert!(outcome.moved);
    assert_eq!(outcome.from_place_id, "lantern_crossroads");
    assert_eq!(outcome.to_place_id, "wayfarers_rest");
    assert!(outcome.discovered_ids.is_empty());
    assert_eq!(atlas.active_region().unwrap().nodes.len(), 4);
    assert_eq!(atlas.active_region().unwrap().edges.len(), 3);

    let tavern = atlas.node("wayfarers_rest").unwrap();
    assert_eq!(tavern.pos, original_pos);
    assert_eq!(tavern.name, original_name);
    assert_eq!(tavern.visibility, DiscoveryState::Visited);
}

#[test]
fn move_rejects_locked_blocked_and_hidden_destinations_atomically() {
    let mut atlas = WorldAtlas::seed_from_named_places(
        "crypt_region",
        "Sunken Crypt",
        "entry_hall",
        "Entry Hall",
        &[
            SeedPlace {
                id: "entry_hall".to_owned(),
                name: "Entry Hall".to_owned(),
                kind: PlaceKind::Dungeon,
                scale: PlaceScale::Room,
                summary: "Damp stone steps.".to_owned(),
                parent_id: None,
                visibility: None,
                links: vec![
                    SeedLink {
                        to: "iron_vault".to_owned(),
                        label: "Iron Vault Door".to_owned(),
                        kind: EdgeKind::Door,
                        compass: Some(CompassDir::E),
                        bidirectional: true,
                        state: EdgeState::Locked,
                        lock_reason: Some("Requires the brass seal".to_owned()),
                        travel_minutes: 1,
                    },
                    SeedLink {
                        to: "collapsed_gallery".to_owned(),
                        label: "Rubble-choked arch".to_owned(),
                        kind: EdgeKind::Door,
                        compass: Some(CompassDir::W),
                        bidirectional: true,
                        state: EdgeState::Blocked,
                        lock_reason: Some("Fallen masonry blocks the arch".to_owned()),
                        travel_minutes: 1,
                    },
                    SeedLink {
                        to: "secret_sanctum".to_owned(),
                        label: "Sliding flagstones".to_owned(),
                        kind: EdgeKind::Secret,
                        compass: Some(CompassDir::N),
                        bidirectional: true,
                        state: EdgeState::Hidden,
                        lock_reason: None,
                        travel_minutes: 1,
                    },
                ],
                battle_level: None,
            },
            SeedPlace {
                id: "iron_vault".to_owned(),
                name: "Iron Vault".to_owned(),
                kind: PlaceKind::Room,
                scale: PlaceScale::Room,
                summary: "Treasury behind iron bars.".to_owned(),
                parent_id: None,
                visibility: None,
                links: vec![],
                battle_level: None,
            },
            SeedPlace {
                id: "collapsed_gallery".to_owned(),
                name: "Collapsed Gallery".to_owned(),
                kind: PlaceKind::Room,
                scale: PlaceScale::Room,
                summary: "Dusty statue gallery.".to_owned(),
                parent_id: None,
                visibility: None,
                links: vec![],
                battle_level: None,
            },
            SeedPlace {
                id: "secret_sanctum".to_owned(),
                name: "Secret Sanctum".to_owned(),
                kind: PlaceKind::Room,
                scale: PlaceScale::Room,
                summary: "Hidden shrine beneath the crypt.".to_owned(),
                parent_id: None,
                visibility: None,
                links: vec![],
                battle_level: None,
            },
        ],
    )
    .unwrap();

    let locked_err = atlas
        .apply_spatial_update(
            SpatialUpdate::MoveToKnown {
                place_id: "iron_vault".to_owned(),
                edge_id: None,
            },
            &[],
            &[],
        )
        .unwrap_err();
    assert!(matches!(
        locked_err,
        AtlasError::EdgeBlocked {
            state: EdgeState::Locked,
            ..
        }
    ));

    let blocked_err = atlas
        .apply_spatial_update(
            SpatialUpdate::MoveToKnown {
                place_id: "collapsed_gallery".to_owned(),
                edge_id: None,
            },
            &[],
            &[],
        )
        .unwrap_err();
    assert!(matches!(
        blocked_err,
        AtlasError::EdgeBlocked {
            state: EdgeState::Blocked,
            ..
        }
    ));

    let hidden_err = atlas
        .apply_spatial_update(
            SpatialUpdate::MoveToKnown {
                place_id: "secret_sanctum".to_owned(),
                edge_id: None,
            },
            &[],
            &[],
        )
        .unwrap_err();
    assert!(matches!(hidden_err, AtlasError::HiddenPlace { .. }));
    assert_eq!(atlas.party_location, "entry_hall");

    let vault_edge_id = atlas
        .active_region()
        .unwrap()
        .edges
        .iter()
        .find(|edge| edge.connects("entry_hall", "iron_vault"))
        .unwrap()
        .id
        .clone();
    let outcome = atlas
        .apply_spatial_update(
            SpatialUpdate::MoveToKnown {
                place_id: "iron_vault".to_owned(),
                edge_id: Some(vault_edge_id.clone()),
            },
            &[],
            &[PlaceMutation {
                place_id: "entry_hall".to_owned(),
                unlock_edge_id: Some(vault_edge_id),
                ..PlaceMutation::default()
            }],
        )
        .unwrap();
    assert!(outcome.moved);
    assert_eq!(atlas.party_location, "iron_vault");
}

#[test]
fn player_projection_strips_hidden_nodes_and_edges_and_redacts_unvisited_secrets() {
    let mut atlas = WorldAtlas::seed_from_named_places(
        "harbor_region",
        "Saltwind Harbor",
        "pier_gate",
        "Pier Gate",
        &[
            SeedPlace {
                id: "pier_gate".to_owned(),
                name: "Pier Gate".to_owned(),
                kind: PlaceKind::Landmark,
                scale: PlaceScale::Site,
                summary: "Weathered timber pier overlooking the bay.".to_owned(),
                parent_id: None,
                visibility: None,
                links: vec![
                    SeedLink {
                        to: "customs_house".to_owned(),
                        label: "Boardwalk to Customs House".to_owned(),
                        kind: EdgeKind::Street,
                        compass: Some(CompassDir::E),
                        bidirectional: true,
                        state: EdgeState::Open,
                        lock_reason: None,
                        travel_minutes: 2,
                    },
                    SeedLink {
                        to: "smuggler_cove".to_owned(),
                        label: "Hidden sea tunnel".to_owned(),
                        kind: EdgeKind::Secret,
                        compass: Some(CompassDir::S),
                        bidirectional: true,
                        state: EdgeState::Hidden,
                        lock_reason: None,
                        travel_minutes: 5,
                    },
                ],
                battle_level: None,
            },
            SeedPlace {
                id: "customs_house".to_owned(),
                name: "Customs House".to_owned(),
                kind: PlaceKind::Landmark,
                scale: PlaceScale::Site,
                summary: "Brick harbor office with brass scales.".to_owned(),
                parent_id: None,
                visibility: None,
                links: vec![SeedLink {
                    to: "smuggler_cove".to_owned(),
                    label: "Cellar trapdoor".to_owned(),
                    kind: EdgeKind::Secret,
                    compass: Some(CompassDir::Down),
                    bidirectional: true,
                    state: EdgeState::Open,
                    lock_reason: None,
                    travel_minutes: 3,
                }],
                battle_level: None,
            },
            SeedPlace {
                id: "smuggler_cove".to_owned(),
                name: "Smuggler's Cove".to_owned(),
                kind: PlaceKind::Dungeon,
                scale: PlaceScale::Site,
                summary: "Secret sea cave hiding contraband crates.".to_owned(),
                parent_id: None,
                visibility: None,
                links: vec![],
                battle_level: None,
            },
        ],
    )
    .unwrap();

    atlas
        .record_plate("pier_gate", "plate-pier.png", true, 1)
        .unwrap();
    atlas
        .set_place_npcs(
            "pier_gate",
            vec![AtlasNpc {
                name: "Harbormaster Fenn".to_owned(),
                look: "Oilskin coat".to_owned(),
                voice_gender: Some("male".to_owned()),
                voice_age: None,
                portrait_media: None,
                visual_condition: None,
            }],
        )
        .unwrap();

    atlas
        .record_plate("customs_house", "secret-customs-plate.png", true, 2)
        .unwrap();
    atlas
        .set_place_npcs(
            "customs_house",
            vec![AtlasNpc {
                name: "Hidden Informant".to_owned(),
                look: "Hooded cloak".to_owned(),
                voice_gender: Some("female".to_owned()),
                voice_age: None,
                portrait_media: None,
                visual_condition: None,
            }],
        )
        .unwrap();
    atlas
        .node_mut("customs_house")
        .unwrap()
        .thing_notes
        .insert("ledger".to_owned(), "Lists the smuggler bribes".to_owned());

    atlas
        .apply_spatial_update(
            SpatialUpdate::Stay,
            &[PlaceDiscovery {
                id: "old_lighthouse".to_owned(),
                name: "Old Lighthouse".to_owned(),
                kind: PlaceKind::Landmark,
                scale: PlaceScale::Site,
                parent_id: None,
                from_place_id: "pier_gate".to_owned(),
                edge_label: "Cliffside trail".to_owned(),
                edge_kind: EdgeKind::Trail,
                compass: Some(CompassDir::N),
                visibility: DiscoveryState::Rumored,
                rumor_note: Some("Sailors say a green flame burns atop it.".to_owned()),
            }],
            &[],
        )
        .unwrap();
    {
        let lighthouse = atlas.node_mut("old_lighthouse").unwrap();
        lighthouse.summary = "Interior secret summary that must not leak".to_owned();
        lighthouse.cached_plate = Some(CachedPlate {
            media: "secret-lighthouse.png".to_owned(),
            anchor_media: Some("secret-lighthouse.png".to_owned()),
            has_layout: false,
            captured_turn: 3,
            dirty: false,
        });
        lighthouse.npcs.push(AtlasNpc {
            name: "Keeper Vane".to_owned(),
            look: "Salt-crusted coat".to_owned(),
            voice_gender: None,
            voice_age: None,
            portrait_media: None,
            visual_condition: None,
        });
        lighthouse
            .thing_notes
            .insert("lens".to_owned(), "Cracked emerald lens".to_owned());
    }

    let view = atlas.project_for_player();
    let json = serde_json::to_string(&view).unwrap();

    assert!(!json.contains("smuggler_cove"));
    assert!(!json.contains("Smuggler's Cove"));
    assert!(!json.contains("Hidden sea tunnel"));
    assert!(!json.contains("Cellar trapdoor"));
    assert!(!json.contains("secret-customs-plate.png"));
    assert!(!json.contains("Hidden Informant"));
    assert!(!json.contains("smuggler bribes"));
    assert!(!json.contains("secret-lighthouse.png"));
    assert!(!json.contains("Keeper Vane"));
    assert!(!json.contains("Cracked emerald lens"));
    assert!(!json.contains("Interior secret summary"));

    let pier = view.places.iter().find(|p| p.id == "pier_gate").unwrap();
    assert!(pier.here);
    assert_eq!(pier.plate.as_deref(), Some("plate-pier.png"));
    assert_eq!(pier.npcs, vec!["Harbormaster Fenn".to_owned()]);

    let lighthouse = view
        .places
        .iter()
        .find(|p| p.id == "old_lighthouse")
        .unwrap();
    assert_eq!(lighthouse.visibility, DiscoveryState::Rumored);
    assert_eq!(
        lighthouse.rumor_note.as_deref(),
        Some("Sailors say a green flame burns atop it.")
    );
    assert!(lighthouse.plate.is_none());
    assert!(lighthouse.npcs.is_empty());
    assert!(lighthouse.thing_notes.is_empty());
    assert!(lighthouse.summary.is_empty());
}

#[test]
fn cached_plate_lifecycle_records_dirties_and_refreshes_cleanly() {
    let mut atlas = WorldAtlas::seed_free_roam();
    assert!(atlas.current_node().unwrap().cached_plate.is_none());

    atlas
        .record_plate("lantern_crossroads", "scene-turn-1.png", true, 1)
        .unwrap();
    let plate = atlas.current_node().unwrap().cached_plate.as_ref().unwrap();
    assert_eq!(plate.media, "scene-turn-1.png");
    assert_eq!(plate.anchor_media.as_deref(), Some("scene-turn-1.png"));
    assert!(plate.has_layout);
    assert_eq!(plate.captured_turn, 1);
    assert!(!plate.dirty);

    atlas.mark_plate_dirty("lantern_crossroads").unwrap();
    assert!(
        atlas
            .current_node()
            .unwrap()
            .cached_plate
            .as_ref()
            .unwrap()
            .dirty
    );

    atlas
        .record_plate("lantern_crossroads", "scene-turn-5.png", false, 5)
        .unwrap();
    let refreshed = atlas.current_node().unwrap().cached_plate.as_ref().unwrap();
    assert_eq!(refreshed.media, "scene-turn-5.png");
    assert_eq!(
        refreshed.anchor_media.as_deref(),
        Some("scene-turn-1.png"),
        "anchor_media must stay locked to the room's first clean plate across refreshes"
    );
    assert!(!refreshed.has_layout);
    assert_eq!(refreshed.captured_turn, 5);
    assert!(!refreshed.dirty);

    atlas
        .record_plate("lantern_crossroads", "scene-clock-6.png", true, 5)
        .unwrap();
    let after_clock = atlas.current_node().unwrap().cached_plate.as_ref().unwrap();
    assert_eq!(after_clock.media, "scene-clock-6.png");
    assert_eq!(
        after_clock.anchor_media.as_deref(),
        Some("scene-turn-1.png"),
        "clock refreshes must not overwrite the room's clean anchor_media"
    );
}

#[test]
fn world_atlas_round_trips_through_json_without_loss() {
    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .record_plate("lantern_crossroads", "crossroads-01.png", true, 4)
        .unwrap();
    atlas
        .set_place_npcs(
            "lantern_crossroads",
            vec![AtlasNpc {
                name: "Lamplighter Mira".to_owned(),
                look: "Brass pole and hooded wool cloak".to_owned(),
                voice_gender: Some("female".to_owned()),
                voice_age: None,
                portrait_media: None,
                visual_condition: None,
            }],
        )
        .unwrap();
    atlas
        .apply_spatial_update(
            SpatialUpdate::DiscoverAndMove {
                id: "old_foundry".to_owned(),
                name: "The Old Foundry".to_owned(),
                kind: PlaceKind::Dungeon,
                scale: PlaceScale::Site,
                parent_id: None,
                edge_label: "Sooty brick alley".to_owned(),
                edge_kind: EdgeKind::Alley,
                compass: Some(CompassDir::Se),
                summary: "Silent brick furnace hall smelling of cold ash.".to_owned(),
            },
            &[],
            &[PlaceMutation {
                place_id: "old_foundry".to_owned(),
                mark_cleared: true,
                plate_dirty: false,
                add_hook: Some("Inspect the cracked bellows".to_owned()),
                remove_hook: None,
                unlock_edge_id: None,
                lock_edge_id: None,
                lock_reason: None,
            }],
        )
        .unwrap();

    let encoded = serde_json::to_string_pretty(&atlas).unwrap();
    let decoded: WorldAtlas = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, atlas);

    let context = decoded.render_storyteller_context();
    assert!(context.contains("The Old Foundry"));
    assert!(context.contains("id=old_foundry"));
    assert!(context.contains("Inspect the cracked bellows"));
    assert!(context.contains("lantern_crossroads"));
}

#[test]
fn discovery_rejects_visited_or_hidden_visibility_without_mutating_atlas() {
    let mut atlas = WorldAtlas::seed_free_roam();
    let before = atlas.clone();

    let err = atlas
        .apply_spatial_update(
            SpatialUpdate::Stay,
            &[PlaceDiscovery {
                id: "south_gate".to_owned(),
                name: "South Gate".to_owned(),
                kind: PlaceKind::Landmark,
                scale: PlaceScale::Site,
                parent_id: None,
                from_place_id: "lantern_crossroads".to_owned(),
                edge_label: "South road".to_owned(),
                edge_kind: EdgeKind::Road,
                compass: Some(CompassDir::S),
                visibility: DiscoveryState::Visited,
                rumor_note: None,
            }],
            &[],
        )
        .unwrap_err();
    assert!(matches!(
        err,
        AtlasError::InvalidDiscoveryVisibility {
            visibility: DiscoveryState::Visited,
            ..
        }
    ));
    assert_eq!(atlas, before);
}

#[test]
fn travel_blocked_and_multi_hop_backtracking_and_mutations_work_as_contracted() {
    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .record_plate("lantern_crossroads", "plate-start.png", true, 1)
        .unwrap();

    atlas
        .apply_spatial_update(
            SpatialUpdate::MoveToKnown {
                place_id: "market_lane".to_owned(),
                edge_id: None,
            },
            &[],
            &[],
        )
        .unwrap();
    atlas
        .apply_spatial_update(
            SpatialUpdate::DiscoverAndMove {
                id: "brass_apothecary".to_owned(),
                name: "Brass Apothecary".to_owned(),
                kind: PlaceKind::Room,
                scale: PlaceScale::Room,
                parent_id: Some("market_lane".to_owned()),
                edge_label: "Green glass shop door".to_owned(),
                edge_kind: EdgeKind::Door,
                compass: Some(CompassDir::Inside),
                summary: "Shelves of labelled tinctures and dried herbs.".to_owned(),
            },
            &[],
            &[PlaceMutation {
                place_id: "lantern_crossroads".to_owned(),
                plate_dirty: true,
                add_hook: Some("Ask about the missing courier".to_owned()),
                ..PlaceMutation::default()
            }],
        )
        .unwrap();
    assert_eq!(atlas.party_location, "brass_apothecary");
    assert!(
        atlas
            .node("lantern_crossroads")
            .unwrap()
            .cached_plate
            .as_ref()
            .unwrap()
            .dirty
    );

    let outcome = atlas
        .apply_spatial_update(
            SpatialUpdate::MoveToKnown {
                place_id: "wayfarers_rest".to_owned(),
                edge_id: None,
            },
            &[],
            &[PlaceMutation {
                place_id: "lantern_crossroads".to_owned(),
                remove_hook: Some("Ask about the missing courier".to_owned()),
                ..PlaceMutation::default()
            }],
        )
        .unwrap();
    assert!(outcome.moved);
    assert_eq!(outcome.from_place_id, "brass_apothecary");
    assert_eq!(outcome.to_place_id, "wayfarers_rest");
    assert!(
        atlas
            .node("lantern_crossroads")
            .unwrap()
            .open_hooks
            .is_empty()
    );

    let blocked = atlas
        .apply_spatial_update(
            SpatialUpdate::TravelBlocked {
                target_place_id: "market_lane".to_owned(),
                edge_id: None,
                reason: "A festival wagon blocks the archway".to_owned(),
            },
            &[],
            &[],
        )
        .unwrap();
    assert!(!blocked.moved);
    assert_eq!(blocked.from_place_id, "wayfarers_rest");
    assert_eq!(blocked.to_place_id, "wayfarers_rest");
    assert_eq!(
        blocked.blocked_reason.as_deref(),
        Some("A festival wagon blocks the archway")
    );
}

#[test]
fn spatial_update_variants_round_trip_with_action_tag_and_reject_unknown_fields() {
    let updates = [
        SpatialUpdate::Stay,
        SpatialUpdate::MoveToKnown {
            place_id: "market_lane".to_owned(),
            edge_id: Some("edge_lantern_crossroads_market_lane".to_owned()),
        },
        SpatialUpdate::DiscoverAndMove {
            id: "tea_house".to_owned(),
            name: "Lantern Tea House".to_owned(),
            kind: PlaceKind::Tavern,
            scale: PlaceScale::Site,
            parent_id: None,
            edge_label: "Painted wooden door".to_owned(),
            edge_kind: EdgeKind::Door,
            compass: Some(CompassDir::E),
            summary: "Steaming copper kettles along a quiet counter.".to_owned(),
        },
        SpatialUpdate::TravelBlocked {
            target_place_id: "iron_vault".to_owned(),
            edge_id: None,
            reason: "Heavy iron bars seal the entrance".to_owned(),
        },
    ];

    for update in updates {
        let encoded = serde_json::to_string(&update).unwrap();
        let decoded: SpatialUpdate = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, update);
    }

    let unknown = r#"{"action":"move_to_known","place_id":"market_lane","bogus":true}"#;
    assert!(serde_json::from_str::<SpatialUpdate>(unknown).is_err());
}

fn sample_tavern_blueprint() -> RoomBlueprint {
    RoomBlueprint {
        architecture: "Low timber ceiling with stone hearth on the left and oak bar ahead."
            .to_owned(),
        lighting: "Warm hearth embers and tallow candles in iron sconces.".to_owned(),
        palette: "Smoked oak, brick red, brass, and amber firelight.".to_owned(),
        entry_threshold: "Heavy plank front door opening off Lantern Crossroads.".to_owned(),
        zones: vec![
            RoomZone {
                id: "oak_bar".to_owned(),
                name: "Oak Counter".to_owned(),
                screen_position: ScreenPosition::Right,
                description: "Polished oak bar stocked with pewter tankards and casks.".to_owned(),
            },
            RoomZone {
                id: "stone_hearth".to_owned(),
                name: "Stone Hearth".to_owned(),
                screen_position: ScreenPosition::Left,
                description: "Crackling stone fireplace flanked by wooden benches.".to_owned(),
            },
        ],
        discovered_features: Vec::new(),
    }
}

#[test]
fn screen_position_keys_and_seeded_lantern_crossroads_blueprint_work() {
    assert_enum_keys_match_serde(&ScreenPosition::ALL, ScreenPosition::key);

    let atlas = WorldAtlas::seed_free_roam();
    assert!(!atlas.needs_room_blueprint(FREE_ROAM_START_ID));
    assert!(atlas.needs_room_blueprint("wayfarers_rest"));

    let start = atlas.current_node().unwrap();
    let bp = start.room_blueprint.as_ref().expect("seeded blueprint");
    assert_eq!(bp.zones.len(), 4);
    let state = start.room_state.as_ref().expect("seeded room state");
    assert!(matches!(
        state.party_staging,
        PartyStaging::Threshold { .. }
    ));

    let room_ctx = atlas.render_room_context_json();
    assert_eq!(room_ctx["place_id"], "lantern_crossroads");
    assert_eq!(room_ctx["needs_blueprint"], false);
    assert!(room_ctx["room_blueprint"].is_object());
    assert_eq!(room_ctx["room_state"]["party_staging"]["kind"], "threshold");
}

#[test]
fn room_blueprint_is_write_once_and_mirrors_initial_occupants() {
    let mut atlas = WorldAtlas::seed_free_roam();
    assert!(atlas.needs_room_blueprint("wayfarers_rest"));

    let initial_state = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Heavy plank front door.".to_owned(),
        },
        occupants: vec![RoomOccupant {
            name: "Bram".to_owned(),
            look: "weathered innkeeper in a wool apron".to_owned(),
            voice_gender: Some("male".to_owned()),
            voice_age: None,
            portrait_media: None,
            zone_id: "oak_bar".to_owned(),
            activity: "wiping tankards behind the counter".to_owned(),
        }],
        state_changes: Vec::new(),
    };
    let installed = atlas
        .install_room_blueprint("wayfarers_rest", sample_tavern_blueprint(), initial_state)
        .expect("installs blueprint once");
    assert!(installed);
    assert!(!atlas.needs_room_blueprint("wayfarers_rest"));

    let tavern = atlas.node("wayfarers_rest").unwrap();
    assert_eq!(tavern.npcs.len(), 1);
    assert_eq!(tavern.npcs[0].name, "Bram");

    // Second attempt must return Ok(false) and preserve the original locked blueprint.
    let replacement = RoomBlueprint {
        architecture: "Completely different marble palace.".to_owned(),
        lighting: "Bright noon sun.".to_owned(),
        palette: "White marble.".to_owned(),
        entry_threshold: "Golden gates.".to_owned(),
        zones: vec![RoomZone {
            id: "throne".to_owned(),
            name: "Throne".to_owned(),
            screen_position: ScreenPosition::Center,
            description: "A golden throne.".to_owned(),
        }],
        discovered_features: Vec::new(),
    };
    let second = atlas
        .install_room_blueprint(
            "wayfarers_rest",
            replacement,
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "Golden gates.".to_owned(),
                },
                occupants: Vec::new(),
                state_changes: Vec::new(),
            },
        )
        .expect("write-once lock returns Ok(false)");
    assert!(!second);
    assert!(
        atlas
            .node("wayfarers_rest")
            .unwrap()
            .room_blueprint
            .as_ref()
            .unwrap()
            .architecture
            .contains("Low timber ceiling")
    );
}

#[test]
fn room_state_delta_validates_zones_updates_occupants_and_marks_plate_dirty() {
    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .install_room_blueprint(
            "wayfarers_rest",
            sample_tavern_blueprint(),
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "Front door.".to_owned(),
                },
                occupants: Vec::new(),
                state_changes: Vec::new(),
            },
        )
        .unwrap();
    atlas
        .record_plate("wayfarers_rest", "plate-tavern-1.png", false, 2)
        .unwrap();
    atlas.set_plate_has_layout("wayfarers_rest", true).unwrap();
    assert!(
        atlas
            .node("wayfarers_rest")
            .unwrap()
            .cached_plate
            .as_ref()
            .unwrap()
            .has_layout
    );

    // Invalid zone_id must be refused without mutating room state or plate dirty flag.
    let bad = atlas
        .apply_room_state_delta(
            "wayfarers_rest",
            &RoomStateDelta {
                party_staging: Some(PartyStaging::InZone {
                    zone_id: "nonexistent_balcony".to_owned(),
                    posture: "leaning over railing".to_owned(),
                }),
                occupant_updates: Vec::new(),
                state_changes_added: vec!["Chandelier shattered".to_owned()],
                plate_dirty: true,
            },
        )
        .unwrap_err();
    assert!(matches!(bad, AtlasError::UnknownZone { .. }));
    assert!(
        !atlas
            .node("wayfarers_rest")
            .unwrap()
            .cached_plate
            .as_ref()
            .unwrap()
            .dirty
    );

    // Valid delta updates staging, upserts occupant (mirroring into node.npcs), adds state
    // change, and marks cached_plate.dirty = true.
    atlas
        .apply_room_state_delta(
            "wayfarers_rest",
            &RoomStateDelta {
                party_staging: Some(PartyStaging::InZone {
                    zone_id: "oak_bar".to_owned(),
                    posture: "standing beside the counter".to_owned(),
                }),
                occupant_updates: vec![OccupantDelta::Upsert {
                    name: "Nella".to_owned(),
                    look: "warm tavern keeper in a linen apron".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: Some("adult".to_owned()),
                    zone_id: "oak_bar".to_owned(),
                    activity: "pouring spiced cider".to_owned(),
                }],
                state_changes_added: vec!["Lantern hung above the oak bar".to_owned()],
                plate_dirty: false,
            },
        )
        .unwrap();

    let tavern = atlas.node("wayfarers_rest").unwrap();
    assert!(tavern.cached_plate.as_ref().unwrap().dirty);
    assert_eq!(tavern.npcs.len(), 1);
    assert_eq!(tavern.npcs[0].name, "Nella");
    let room_state = tavern.room_state.as_ref().unwrap();
    assert_eq!(room_state.occupants.len(), 1);
    assert_eq!(room_state.state_changes.len(), 1);

    // Removing the occupant clears both room_state.occupants and node.npcs.
    atlas
        .apply_room_state_delta(
            "wayfarers_rest",
            &RoomStateDelta {
                party_staging: None,
                occupant_updates: vec![OccupantDelta::Remove {
                    name: "nella".to_owned(),
                }],
                state_changes_added: Vec::new(),
                plate_dirty: false,
            },
        )
        .unwrap();
    let tavern = atlas.node("wayfarers_rest").unwrap();
    assert!(tavern.room_state.as_ref().unwrap().occupants.is_empty());
    assert!(tavern.npcs.is_empty());
}

#[test]
fn region_id_passed_as_parent_id_normalizes_to_none_on_move_and_discovery() {
    let mut atlas = WorldAtlas::seed_free_roam();
    let region_id = atlas.active_region_id.clone();

    // LLM mistakenly passing `region_id` as `parent_id` on DiscoverAndMove must NOT refuse
    // the location move (`ALPHA-107`).
    let outcome = atlas
        .apply_spatial_update(
            SpatialUpdate::DiscoverAndMove {
                id: "old_tollhouse".to_owned(),
                name: "The Old Tollhouse".to_owned(),
                kind: PlaceKind::Landmark,
                scale: PlaceScale::Site,
                parent_id: Some(region_id.clone()),
                edge_label: "Northwest Road".to_owned(),
                edge_kind: EdgeKind::Road,
                compass: Some(CompassDir::Nw),
                summary: "A leaning stone tollhouse beyond a mossy bridge.".to_owned(),
            },
            &[PlaceDiscovery {
                id: "stone_bridge".to_owned(),
                name: "Mossy Stone Bridge".to_owned(),
                kind: PlaceKind::Landmark,
                scale: PlaceScale::Site,
                parent_id: Some(region_id.clone()),
                from_place_id: region_id,
                edge_label: "River Crossing".to_owned(),
                edge_kind: EdgeKind::Road,
                compass: Some(CompassDir::W),
                visibility: DiscoveryState::Rumored,
                rumor_note: Some("Crosses the stream toward the tollhouse.".to_owned()),
            }],
            &[],
        )
        .expect("region_id as parent_id/from_place_id must normalize cleanly");

    assert!(outcome.moved);
    assert_eq!(atlas.party_location, "old_tollhouse");
    let tollhouse = atlas.node("old_tollhouse").expect("tollhouse created");
    assert_eq!(tollhouse.parent_id, None);
    let bridge = atlas.node("stone_bridge").expect("bridge discovered");
    assert_eq!(bridge.parent_id, None);
    assert_eq!(bridge.visibility, DiscoveryState::Rumored);
}

#[test]
fn atlas_caches_npc_portraits_and_deserializes_legacy_occupants() {
    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .install_room_blueprint(
            "wayfarers_rest",
            sample_tavern_blueprint(),
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "Oak door.".to_owned(),
                },
                occupants: vec![RoomOccupant {
                    name: "Pip Tanner".to_owned(),
                    look: "freckled errand boy in a wool cap".to_owned(),
                    voice_gender: Some("male".to_owned()),
                    voice_age: Some("child".to_owned()),
                    portrait_media: None,
                    zone_id: "oak_bar".to_owned(),
                    activity: "carrying brass lanterns".to_owned(),
                }],
                state_changes: Vec::new(),
            },
        )
        .expect("install blueprint");

    assert_eq!(atlas.npc_portrait("Pip Tanner"), None);
    assert!(atlas.set_npc_portrait("Pip Tanner", "npc-portrait-demo-pip-tanner.png".to_owned(),));
    assert_eq!(
        atlas.npc_portrait("Pip Tanner"),
        Some("npc-portrait-demo-pip-tanner.png")
    );
    assert_eq!(
        atlas.npc_portrait("pip_tanner"),
        Some("npc-portrait-demo-pip-tanner.png")
    );
    let occ = &atlas
        .node("wayfarers_rest")
        .unwrap()
        .room_state
        .as_ref()
        .unwrap()
        .occupants[0];
    assert_eq!(
        occ.portrait_media.as_deref(),
        Some("npc-portrait-demo-pip-tanner.png")
    );
    assert_eq!(occ.voice_age.as_deref(), Some("child"));

    // Legacy RoomOccupant JSON lacking `voice_age` and `portrait_media` must deserialize.
    let legacy: RoomOccupant = serde_json::from_str(
        r#"{
            "name": "Bram",
            "look": "innkeeper",
            "voice_gender": "male",
            "zone_id": "oak_bar",
            "activity": "wiping mugs"
        }"#,
    )
    .expect("legacy RoomOccupant deserializes");
    assert_eq!(legacy.voice_age, None);
    assert_eq!(legacy.portrait_media, None);
}

#[test]
fn alpha_144_and_141_atlas_rename_npc_migrates_portrait_condition_and_deduplicates() {
    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .install_room_blueprint(
            "wayfarers_rest",
            sample_tavern_blueprint(),
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "Oak door.".to_owned(),
                },
                occupants: vec![RoomOccupant {
                    name: "Woman Beneath the Stall".to_owned(),
                    look: "shaking woman in a torn wool shawl".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: Some("adult".to_owned()),
                    portrait_media: None,
                    zone_id: "oak_bar".to_owned(),
                    activity: "huddling behind crates".to_owned(),
                }],
                state_changes: Vec::new(),
            },
        )
        .expect("install blueprint");
    atlas.set_npc_portrait(
        "Woman Beneath the Stall",
        "npc-portrait-demo-woman-beneath-the-stall.png".to_owned(),
    );
    assert!(atlas.set_npc_visual_condition(
        "Woman Beneath the Stall",
        Some("drenched in sewer muck and grime")
    ));
    assert_eq!(
        atlas.npc_visual_condition("Woman Beneath the Stall"),
        Some("drenched in sewer muck and grime")
    );

    assert!(atlas.rename_npc(
        "Woman Beneath the Stall",
        "Nell Bracken",
        Some("wiry courier in a torn wool shawl")
    ));
    assert_eq!(
        atlas.npc_portrait("Nell Bracken"),
        Some("npc-portrait-demo-woman-beneath-the-stall.png")
    );
    assert_eq!(atlas.npc_portrait("Woman Beneath the Stall"), None);
    assert_eq!(
        atlas.npc_visual_condition("Nell Bracken"),
        Some("drenched in sewer muck and grime")
    );
    assert_eq!(atlas.npc_visual_condition("Woman Beneath the Stall"), None);

    let room = atlas
        .node("wayfarers_rest")
        .unwrap()
        .room_state
        .as_ref()
        .unwrap();
    assert_eq!(room.occupants.len(), 1);
    assert_eq!(room.occupants[0].name, "Nell Bracken");
    assert_eq!(
        room.occupants[0].portrait_media.as_deref(),
        Some("npc-portrait-demo-woman-beneath-the-stall.png")
    );
    let mirrored = &atlas.node("wayfarers_rest").unwrap().npcs;
    assert_eq!(mirrored.len(), 1);
    assert_eq!(mirrored[0].name, "Nell Bracken");
    assert_eq!(
        mirrored[0].visual_condition.as_deref(),
        Some("drenched in sewer muck and grime")
    );

    // Clearing condition removes it cleanly.
    assert!(atlas.set_npc_visual_condition("Nell Bracken", None));
    assert_eq!(atlas.npc_visual_condition("Nell Bracken"), None);
}

#[test]
fn room_blueprint_append_feature_and_append_zone_enforce_dedup_and_caps() {
    let mut blueprint = sample_tavern_blueprint();
    let locked_arch = blueprint.architecture.clone();
    let locked_lighting = blueprint.lighting.clone();
    let locked_palette = blueprint.palette.clone();

    assert!(blueprint.append_feature("  Secret brass trapdoor behind the hearth  ".to_owned()));
    assert!(!blueprint.append_feature("secret brass trapdoor behind the hearth".to_owned()));
    assert!(!blueprint.append_feature("   ".to_owned()));
    assert_eq!(
        blueprint.discovered_features,
        vec!["Secret brass trapdoor behind the hearth".to_owned()]
    );

    for i in 1..MAXIMUM_BLUEPRINT_FEATURES {
        assert!(blueprint.append_feature(format!("Carved rune niche {i}")));
    }
    assert_eq!(
        blueprint.discovered_features.len(),
        MAXIMUM_BLUEPRINT_FEATURES
    );
    assert!(
        !blueprint.append_feature("Overflow feature past cap".to_owned()),
        "append_feature must enforce MAXIMUM_BLUEPRINT_FEATURES"
    );

    // Locked base architecture, lighting, and palette stay immutable.
    assert_eq!(blueprint.architecture, locked_arch);
    assert_eq!(blueprint.lighting, locked_lighting);
    assert_eq!(blueprint.palette, locked_palette);

    // append_zone validates id/name, deduplicates by id and case-insensitive name, and caps.
    assert!(blueprint.append_zone(RoomZone {
        id: "cellar_hatch".to_owned(),
        name: "Cellar Hatch".to_owned(),
        screen_position: ScreenPosition::Background,
        description: "Iron-ringed trapdoor set flush in the flagstones.".to_owned(),
    }));
    assert!(!blueprint.append_zone(RoomZone {
        id: "cellar_hatch".to_owned(),
        name: "Duplicate Id".to_owned(),
        screen_position: ScreenPosition::Left,
        description: "Rejected.".to_owned(),
    }));
    assert!(!blueprint.append_zone(RoomZone {
        id: "cellar_hatch_two".to_owned(),
        name: "cellar hatch".to_owned(),
        screen_position: ScreenPosition::Left,
        description: "Rejected case-insensitive name duplicate.".to_owned(),
    }));
    assert!(!blueprint.append_zone(RoomZone {
        id: "Invalid Zone!".to_owned(),
        name: "Bad Id".to_owned(),
        screen_position: ScreenPosition::Left,
        description: "Rejected invalid atlas id.".to_owned(),
    }));
    for idx in blueprint.zones.len()..MAXIMUM_ZONES_PER_ROOM {
        assert!(blueprint.append_zone(RoomZone {
            id: format!("zone_extra_{idx}"),
            name: format!("Extra Zone {idx}"),
            screen_position: ScreenPosition::Midground,
            description: "Extra zone.".to_owned(),
        }));
    }
    assert_eq!(blueprint.zones.len(), MAXIMUM_ZONES_PER_ROOM);
    assert!(!blueprint.append_zone(RoomZone {
        id: "zone_overflow".to_owned(),
        name: "Overflow Zone".to_owned(),
        screen_position: ScreenPosition::Foreground,
        description: "Rejected over cap.".to_owned(),
    }));

    // WorldAtlas::append_room_feature persists feature and dirties cached plate.
    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .record_plate(FREE_ROAM_START_ID, "plate-crossroads-01.png", false, 1)
        .unwrap();
    assert!(
        !atlas
            .current_node()
            .unwrap()
            .cached_plate
            .as_ref()
            .unwrap()
            .dirty
    );
    assert!(atlas.append_room_feature(
        FREE_ROAM_START_ID,
        "Cracked sewer grate beneath the central lantern post".to_owned()
    ));
    assert!(!atlas.append_room_feature(
        FREE_ROAM_START_ID,
        "CRACKED SEWER GRATE BENEATH THE CENTRAL LANTERN POST".to_owned()
    ));
    assert!(!atlas.append_room_feature("unknown_place", "Feature".to_owned()));
    let current = atlas.current_node().unwrap();
    assert_eq!(
        current.room_blueprint.as_ref().unwrap().discovered_features,
        vec!["Cracked sewer grate beneath the central lantern post".to_owned()]
    );
    assert!(current.cached_plate.as_ref().unwrap().dirty);
}

#[test]
fn render_storyteller_context_includes_region_look_travel_minutes_and_nearby_details() {
    let mut atlas = WorldAtlas::seed_free_roam();
    atlas.active_region_mut().unwrap().look =
        "Misty river-valley trading crossroads beneath slate roofs.".to_owned();
    atlas
        .apply_spatial_update(
            SpatialUpdate::Stay,
            &[],
            &[
                PlaceMutation {
                    place_id: "wayfarers_rest".to_owned(),
                    add_hook: Some("Ask the innkeeper about the missing courier".to_owned()),
                    ..Default::default()
                },
                PlaceMutation {
                    place_id: "wayfarers_rest".to_owned(),
                    add_hook: Some("Inspect the scorched cellar stairs".to_owned()),
                    ..Default::default()
                },
                PlaceMutation {
                    place_id: "wayfarers_rest".to_owned(),
                    add_hook: Some("Third hook bounded out for token efficiency".to_owned()),
                    ..Default::default()
                },
            ],
        )
        .unwrap();

    let context = atlas.render_storyteller_context();
    assert!(
        context.contains("Region look: Misty river-valley trading crossroads beneath slate roofs."),
        "expected region look in context:\n{context}"
    );
    assert!(
        context.contains("travel=1m") || context.contains("travel=2m"),
        "expected exit travel_minutes in context:\n{context}"
    );
    assert!(
        context.contains("A warm timber-and-stone tavern with glowing leaded windows"),
        "expected nearby place summary in context:\n{context}"
    );
    assert!(
        context.contains("Ask the innkeeper about the missing courier")
            && context.contains("Inspect the scorched cellar stairs"),
        "expected nearby open hooks in context:\n{context}"
    );
    assert!(
        !context.contains("Third hook bounded out for token efficiency"),
        "nearby open hooks must remain bounded for token cost:\n{context}"
    );
}

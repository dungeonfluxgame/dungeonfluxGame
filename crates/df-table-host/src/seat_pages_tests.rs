//! The seat pages' own wording of what the inventory and the memory hold: prices, weights, the
//! load against its room, a shop's stock and the map after a crossing.

use df_playground::pages::wire::{BagItem, Kept, KeptKind};
use df_rules::coins::{Denomination, Price};
use df_rules::srd_equipment_prices::Weight;

use crate::seat_pages::{
    atlas_places_and_edges, load_of, places_of, price_words, shop_shown, weigh_items,
};
use crate::world::inventory::{BagLine, BagView, ContainerLoad, ShareLoad, ShopView, StockLine};

fn pounds(pounds: u64) -> Weight {
    Weight::pounds(pounds)
}

fn bag() -> BagView {
    BagView {
        owner: "hero-1".to_owned(),
        lines: vec![
            BagLine {
                item: "torch".to_owned(),
                name: "Torch".to_owned(),
                count: 3,
                unit_weight: Some(pounds(1)),
                weight: Some(pounds(3)),
                container: Some("backpack".to_owned()),
            },
            BagLine {
                item: "torch".to_owned(),
                name: "Torch".to_owned(),
                count: 2,
                unit_weight: Some(pounds(1)),
                weight: Some(pounds(2)),
                container: None,
            },
            BagLine {
                item: "charm".to_owned(),
                name: "Lucky charm".to_owned(),
                count: 1,
                unit_weight: None,
                weight: None,
                container: None,
            },
        ],
        containers: vec![
            ContainerLoad {
                container: "backpack".to_owned(),
                name: "Backpack".to_owned(),
                count: 1,
                load: pounds(30),
                weight_capacity: Some(pounds(30)),
                shares: None,
            },
            ContainerLoad {
                container: "quiver".to_owned(),
                name: "Quiver".to_owned(),
                count: 1,
                load: Weight::from_milli_pounds(600),
                weight_capacity: None,
                shares: Some(ShareLoad { used: 12, most: 20 }),
            },
        ],
        coins: Vec::new(),
        coins_cp: 0,
        weight: Weight::from_milli_pounds(162_500),
        unweighed: vec!["charm".to_owned()],
        capacity: Some(pounds(150)),
    }
}

fn carried(id: &str, count: u64) -> BagItem {
    BagItem {
        id: id.to_owned(),
        name: id.to_owned(),
        look: String::new(),
        count,
        kept: true,
        picture: None,
        worth: None,
        weight: None,
        stowed: None,
    }
}

#[test]
fn a_price_reads_in_the_largest_coin_that_makes_it_exactly() {
    assert_eq!(price_words(100), "1 gp");
    assert_eq!(price_words(250), "25 sp");
    assert_eq!(price_words(50), "5 sp");
    assert_eq!(price_words(4), "4 cp");
    assert_eq!(price_words(0), "0 cp");
}

#[test]
fn each_carried_thing_says_what_it_weighs_and_where_it_is_packed() {
    let mut items = vec![carried("torch", 5), carried("charm", 1)];
    weigh_items(&mut items, &bag());
    assert_eq!(items[0].weight.as_deref(), Some("1 lb each, 5 lb"));
    assert_eq!(items[0].stowed.as_deref(), Some("In the Backpack"));
    assert_eq!(items[1].weight, None);
    assert_eq!(items[1].stowed, None);
}

#[test]
fn the_load_is_the_total_against_the_capacity_and_each_container_against_its_room() {
    let load = load_of(&bag());
    assert_eq!(load.weight, "162.5 lb");
    assert_eq!(load.capacity.as_deref(), Some("150 lb"));
    assert!(load.over);
    let backpack = &load.containers[0];
    assert_eq!(
        (backpack.load.as_str(), backpack.capacity.as_deref()),
        ("30 lb", Some("30 lb"))
    );
    assert!(backpack.full);
    let quiver = &load.containers[1];
    assert_eq!(quiver.shares.as_deref(), Some("12 of 20"));
    assert!(!quiver.full);
    assert_eq!(load.unweighed, vec!["Lucky charm".to_owned()]);
}

#[test]
fn a_shop_prices_a_bundle_by_the_bundle_and_keeps_its_keepers_name() {
    let view = ShopView {
        keeper: "garrick".to_owned(),
        coin: Some(Denomination::Gp),
        lines: vec![
            StockLine {
                item: "arrow".to_owned(),
                name: "Arrows".to_owned(),
                in_stock: 40,
                price: Price::from_copper(100),
                per: 20,
                unit_weight: Some(Weight::from_milli_pounds(50)),
                buyable: true,
            },
            StockLine {
                item: "charm".to_owned(),
                name: "Lucky charm".to_owned(),
                in_stock: 1,
                price: Price::from_copper(20),
                per: 1,
                unit_weight: None,
                buyable: false,
            },
        ],
    };
    let shop = shop_shown(view, "Garrick".to_owned());
    assert_eq!(
        (shop.id.as_str(), shop.keeper.as_str()),
        ("garrick", "Garrick")
    );
    assert_eq!(shop.lines[0].price, "1 gp for 20");
    assert_eq!(shop.lines[0].weight.as_deref(), Some("0.05 lb"));
    assert_eq!(shop.lines[1].price, "2 sp");
    assert!(!shop.lines[1].buyable);
}

#[test]
fn after_a_crossing_the_map_shows_only_the_places_of_the_new_region() {
    let place = |id: &str, seq: u64| Kept {
        id: id.to_owned(),
        kind: KeptKind::Place,
        seq,
        title: id.to_owned(),
        text: String::new(),
        picture: Some(format!("{id}.png")),
    };
    // Newest first, as the notebook keeps them.
    let kept = vec![place("far-shore", 3), place("tomb", 2), place("town", 1)];
    let everywhere = places_of(&kept, None, None, None);
    assert_eq!(everywhere.len(), 3);
    let region = vec!["far-shore".to_owned()];
    let after = places_of(&kept, Some(&region), None, None);
    assert_eq!(
        after
            .iter()
            .map(|place| place.id.as_str())
            .collect::<Vec<_>>(),
        vec!["far-shore"]
    );
    assert!(after[0].here);
    // A region with nothing kept in it yet shows an empty map.
    assert!(places_of(&kept, Some(&[]), None, None).is_empty());
}

#[test]
fn atlas_projection_strips_hidden_nodes_and_edges_and_maps_visible_metadata() {
    use crate::world::atlas::{
        CompassDir, DiscoveryState, EdgeKind, EdgeState, FREE_ROAM_START_ID, PlaceDiscovery,
        PlaceKind, PlaceMutation, PlaceScale, SeedLink, SeedPlace, SpatialUpdate, WorldAtlas,
    };

    let mut atlas = WorldAtlas::seed_from_named_places(
        "test_region",
        "Test Region",
        FREE_ROAM_START_ID,
        "Lantern Crossroads",
        &[
            SeedPlace {
                id: FREE_ROAM_START_ID.to_owned(),
                name: "Lantern Crossroads".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Street,
                visibility: Some(DiscoveryState::Visited),
                summary: "Cobbled square beneath brass lamps.".to_owned(),
                links: vec![
                    SeedLink {
                        to: "wayfarers_rest".to_owned(),
                        label: "Tavern door".to_owned(),
                        kind: EdgeKind::Door,
                        compass: Some(CompassDir::W),
                        state: EdgeState::Open,
                        lock_reason: None,
                        travel_minutes: 1,
                        bidirectional: true,
                    },
                    SeedLink {
                        to: "secret_vault".to_owned(),
                        label: "Hidden trapdoor".to_owned(),
                        kind: EdgeKind::Secret,
                        compass: Some(CompassDir::Down),
                        state: EdgeState::Hidden,
                        lock_reason: None,
                        travel_minutes: 1,
                        bidirectional: true,
                    },
                ],
                battle_level: None,
            },
            SeedPlace {
                id: "wayfarers_rest".to_owned(),
                name: "Wayfarer's Rest".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Tavern,
                visibility: Some(DiscoveryState::Seen),
                summary: "Warm tavern.".to_owned(),
                links: Vec::new(),
                battle_level: None,
            },
            SeedPlace {
                id: "secret_vault".to_owned(),
                name: "Secret Vault".to_owned(),
                parent_id: None,
                scale: PlaceScale::Room,
                kind: PlaceKind::Dungeon,
                visibility: Some(DiscoveryState::Hidden),
                summary: "Spoiler room.".to_owned(),
                links: Vec::new(),
                battle_level: None,
            },
        ],
    )
    .expect("seed atlas");

    atlas
        .record_plate(FREE_ROAM_START_ID, "plate-crossroads.png", false, 1)
        .expect("record plate");
    atlas
        .apply_spatial_update(
            SpatialUpdate::Stay,
            &[PlaceDiscovery {
                id: "old_mill".to_owned(),
                name: "Old Mill".to_owned(),
                kind: PlaceKind::Landmark,
                scale: PlaceScale::Site,
                parent_id: None,
                visibility: DiscoveryState::Rumored,
                from_place_id: FREE_ROAM_START_ID.to_owned(),
                edge_label: "Mill road".to_owned(),
                edge_kind: EdgeKind::Road,
                compass: Some(CompassDir::N),
                rumor_note: Some("Rumored to shelter smugglers.".to_owned()),
            }],
            &[PlaceMutation {
                place_id: FREE_ROAM_START_ID.to_owned(),
                add_hook: Some("Ask about the broken lantern".to_owned()),
                ..PlaceMutation::default()
            }],
        )
        .expect("apply rumor and hook");

    let (places, edges, here_name) = atlas_places_and_edges(&atlas, Some("fallback.png"));
    assert_eq!(here_name.as_deref(), Some("Lantern Crossroads"));
    assert!(
        places.iter().all(|place| place.id != "secret_vault"),
        "hidden place must never leak: {places:?}"
    );
    assert!(
        edges
            .iter()
            .all(|edge| edge.from != "secret_vault" && edge.to != "secret_vault"),
        "hidden edge must never leak: {edges:?}"
    );

    let crossroads = places
        .iter()
        .find(|place| place.id == FREE_ROAM_START_ID)
        .expect("crossroads visible");
    assert!(crossroads.here);
    assert_eq!(crossroads.plate.as_deref(), Some("plate-crossroads.png"));
    assert_eq!(crossroads.visibility.as_deref(), Some("visited"));
    assert!(crossroads.x.is_some() && crossroads.y.is_some());
    assert_eq!(
        crossroads.open_hooks,
        vec!["Ask about the broken lantern".to_owned()]
    );

    let rumored = places
        .iter()
        .find(|place| place.id == "old_mill")
        .expect("rumored mill visible");
    assert_eq!(rumored.visibility.as_deref(), Some("rumored"));
    assert_eq!(rumored.plate, None);
    assert_eq!(rumored.summary, None);
    assert_eq!(
        rumored.rumor_note.as_deref(),
        Some("Rumored to shelter smugglers.")
    );
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn free_roam_seat_pages_populates_talk_to_from_atlas_sam3_and_party_and_updates_on_move() {
    use std::sync::Arc;

    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use df_playground::fixture::PlateKind;
    use df_playground::pages::wire::SeatPages;
    use df_playground::path::SEAT_KEY_HEADER;
    use df_playground::scene::{ImageSlot, SceneChange};
    use df_playground::seat::wire::hex_digits;
    use df_scene_layout::{PictureBinding, RegionGeometry, RegionId, SceneLayout, SceneRegion};
    use serde_json::Value;

    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};
    use crate::world::atlas::{
        CompassDir, DiscoveryState, EdgeKind, EdgeState, FREE_ROAM_START_ID, PartyStaging,
        PlaceKind, PlaceScale, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
        SeedLink, SeedPlace, SpatialUpdate, WorldAtlas,
    };

    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);

    let phone_one = hex_digits(&[0x51; 32]);
    let phone_two = hex_digits(&[0x52; 32]);
    let key_one = KeyHash::of(&phone_one);
    let key_two = KeyHash::of(&phone_two);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_millis() as u64;
    let (kaelen_persona, bob_persona) = {
        let mut open = state.seats().open().await.expect("open books");
        open.books()
            .seat(&key_one, 1, Holder::Guest, "Player 1", now_ms);
        let kaelen = open
            .books()
            .add_hero(1, "Kaelen", "human", "fighter")
            .expect("add kaelen");
        open.books()
            .choose_hero(&key_one, kaelen.id)
            .expect("choose kaelen");
        let kaelen_persona = format!("hero-{}", kaelen.id);
        open.books()
            .bind_persona(1, Some(&kaelen_persona))
            .expect("bind seat 1 persona");

        open.books()
            .seat(&key_two, 2, Holder::Guest, "Player 2", now_ms);
        let bob = open
            .books()
            .add_hero(2, "Bob Marley", "human", "bard")
            .expect("add bob");
        open.books()
            .choose_hero(&key_two, bob.id)
            .expect("choose bob");
        let bob_persona = format!("hero-{}", bob.id);
        open.books()
            .bind_persona(2, Some(&bob_persona))
            .expect("bind seat 2 persona");

        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
        (kaelen_persona, bob_persona)
    };

    let mut atlas = WorldAtlas::seed_from_named_places(
        "free_roam_region",
        "Lantern Crossroads",
        FREE_ROAM_START_ID,
        "Lantern Crossroads",
        &[
            SeedPlace {
                id: FREE_ROAM_START_ID.to_owned(),
                name: "Lantern Crossroads".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Street,
                visibility: Some(DiscoveryState::Visited),
                summary: "Cobbled square beneath brass lamps.".to_owned(),
                links: vec![SeedLink {
                    to: "wayfarers_rest".to_owned(),
                    label: "Tavern door".to_owned(),
                    kind: EdgeKind::Door,
                    compass: Some(CompassDir::W),
                    state: EdgeState::Open,
                    lock_reason: None,
                    travel_minutes: 1,
                    bidirectional: true,
                }],
                battle_level: None,
            },
            SeedPlace {
                id: "wayfarers_rest".to_owned(),
                name: "Wayfarer's Rest".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Tavern,
                visibility: Some(DiscoveryState::Seen),
                summary: "Warm timber tavern.".to_owned(),
                links: Vec::new(),
                battle_level: None,
            },
        ],
    )
    .expect("seed atlas");
    atlas
        .install_room_blueprint(
            FREE_ROAM_START_ID,
            RoomBlueprint {
                architecture: "Cobbled square framed by timber guildhalls.".to_owned(),
                lighting: "Amber brass lanterns.".to_owned(),
                palette: "Warm ochre and slate.".to_owned(),
                entry_threshold: "South archway.".to_owned(),
                zones: vec![RoomZone {
                    id: "guild_desk".to_owned(),
                    name: "Guild Posting Desk".to_owned(),
                    screen_position: ScreenPosition::Left,
                    description: "Brass-rimmed notice desk.".to_owned(),
                }],
                discovered_features: Vec::new(),
            },
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "South archway.".to_owned(),
                },
                occupants: vec![
                    RoomOccupant {
                        name: "Guild Clerk".to_owned(),
                        look: "Ink-stained half-elf in a brass-buttoned vest.".to_owned(),
                        voice_gender: Some("female".to_owned()),
                        voice_age: None,
                        portrait_media: None,
                        zone_id: "guild_desk".to_owned(),
                        activity: "sorting guild charters".to_owned(),
                    },
                    RoomOccupant {
                        name: "Sela Rook".to_owned(),
                        look: "Weathered scout leaning on a spear.".to_owned(),
                        voice_gender: Some("female".to_owned()),
                        voice_age: None,
                        portrait_media: None,
                        zone_id: "guild_desk".to_owned(),
                        activity: "watching the square".to_owned(),
                    },
                ],
                state_changes: Vec::new(),
            },
        )
        .expect("install room 1 blueprint");
    atlas
        .record_plate(FREE_ROAM_START_ID, "plate-crossroads.png", true, 1)
        .expect("record room 1 plate");
    atlas
        .install_room_blueprint(
            "wayfarers_rest",
            RoomBlueprint {
                architecture: "Low-beamed common room with a stone hearth.".to_owned(),
                lighting: "Crackling hearthfire.".to_owned(),
                palette: "Amber and pine.".to_owned(),
                entry_threshold: "Oak tavern door.".to_owned(),
                zones: vec![RoomZone {
                    id: "bar_counter".to_owned(),
                    name: "Oak Bar".to_owned(),
                    screen_position: ScreenPosition::Center,
                    description: "Polished oak bar.".to_owned(),
                }],
                discovered_features: Vec::new(),
            },
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "Oak tavern door.".to_owned(),
                },
                occupants: vec![RoomOccupant {
                    name: "Mera Flint".to_owned(),
                    look: "Broad-shouldered innkeeper with rolled sleeves.".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: None,
                    portrait_media: None,
                    zone_id: "bar_counter".to_owned(),
                    activity: "polishing pewter tankards".to_owned(),
                }],
                state_changes: Vec::new(),
            },
        )
        .expect("install room 2 blueprint");
    state.narrative().set_atlas(atlas);

    // Attach a SAM3 backdrop for Room 1 containing a duplicate ("Guild Clerk"), a SAM3-only NPC
    // ("Orin Vale"), and Seat 1's own hero ("hero-1" / "Kaelen").
    let region = |id: &str, left: u16, label: &str, display: &str| {
        SceneRegion::new(
            RegionId::new(id).unwrap(),
            RegionGeometry {
                left_permille: left,
                top_permille: 120,
                right_permille: left + 160,
                bottom_permille: 620,
                head_x_permille: left + 80,
                head_y_permille: 170,
            },
            960,
        )
        .unwrap()
        .with_label(Some(label.to_owned()))
        .with_display_name(Some(display.to_owned()))
    };
    let layout = SceneLayout::new(
        PictureBinding {
            name: "plate-crossroads.png".to_owned(),
            sha256: "cd".repeat(32),
            width_px: 1280,
            height_px: 720,
        },
        "sam-3.1",
        "person",
        vec![
            region("r00000001", 100, "guild_clerk", "Guild Clerk"),
            region("r00000002", 320, "orin_vale", "Orin Vale"),
            region("r00000003", 540, &kaelen_persona, "Kaelen"),
        ],
    );
    let fixtures_dir = state.playground().files().assets().join("fixtures");
    std::fs::create_dir_all(&fixtures_dir).expect("create fixtures dir");
    std::fs::write(
        fixtures_dir.join("painters_day.json"),
        r#"{
            "name": "Test",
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
                "hero": "Kaelen",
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
    .expect("write test fixture");
    crate::playground::go_fixture(&state, "painters_day.json")
        .await
        .expect("load fixture before backdrop");
    let media_dir = crate::media_library::media_directory(state.playground().files());
    std::fs::create_dir_all(&media_dir).expect("create media dir");
    std::fs::write(media_dir.join("plate-crossroads.png"), b"\x89PNG\r\n\x1a\n")
        .expect("write test plate");
    crate::playground::apply_scene_changes(
        &state,
        vec![SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: "plate-crossroads.png".to_owned(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: Some(layout),
            plate: PlateKind::Room,
        }],
    )
    .await
    .expect("apply backdrop with sam3 layout");

    let mut headers_one = HeaderMap::new();
    headers_one.insert(
        SEAT_KEY_HEADER,
        HeaderValue::from_str(&phone_one).expect("valid header"),
    );

    let fetch_pages = |headers: HeaderMap| {
        let state = Arc::clone(&state);
        async move {
            let response = crate::seat_pages::pages(State(state), headers).await;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("reads body");
            let json: Value = serde_json::from_slice(&bytes).expect("json");
            serde_json::from_value::<SeatPages>(json["value"].clone()).expect("seat pages")
        }
    };

    let room1_pages = fetch_pages(headers_one.clone()).await;
    let names: Vec<&str> = room1_pages.people.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["Guild Clerk", "Orin Vale", "Sela Rook", "Bob Marley"],
        "Seat 1 Talk-to must include Atlas NPCs, SAM3 NPCs, and other party heroes without self"
    );
    assert!(
        room1_pages
            .people
            .iter()
            .all(|p| p.name != "Kaelen" && p.id != kaelen_persona),
        "caller's own hero must be excluded: {:?}",
        room1_pages.people
    );
    assert_eq!(room1_pages.people[0].id, "guild_clerk");
    assert_eq!(
        room1_pages.people[0].about.as_deref(),
        Some("sorting guild charters")
    );
    assert_eq!(room1_pages.people[3].id, bob_persona);
    assert_eq!(
        room1_pages.people[3].about.as_deref(),
        Some("Human \u{00b7} Bard")
    );

    // Move to Wayfarer's Rest while the TV still shows Room 1's old plate: Talk-to must switch
    // immediately to Room 2's occupants + party heroes, dropping Room 1's NPCs.
    let outcome = state.narrative().with_atlas_mut(|atlas| {
        atlas
            .apply_spatial_update(
                SpatialUpdate::MoveToKnown {
                    place_id: "wayfarers_rest".to_owned(),
                    edge_id: None,
                },
                &[],
                &[],
            )
            .expect("moved to wayfarers_rest")
    });
    assert!(outcome.moved, "expected atlas move: {outcome:?}");

    let room2_pages = fetch_pages(headers_one).await;
    let room2_names: Vec<&str> = room2_pages.people.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        room2_names,
        vec!["Mera Flint", "Bob Marley"],
        "moving rooms must immediately drop prior room's occupants and stale SAM3 NPCs"
    );
    assert_eq!(room2_pages.people[0].id, "mera_flint");
    assert_eq!(
        room2_pages.people[0].about.as_deref(),
        Some("polishing pewter tankards")
    );
}

#[tokio::test]
async fn seat_pages_surfaces_cached_npc_portrait_for_who_is_here_and_media_links() {
    use std::sync::Arc;

    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use df_playground::pages::wire::SeatPages;
    use df_playground::path::SEAT_KEY_HEADER;
    use df_playground::seat::wire::hex_digits;
    use serde_json::Value;

    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};
    use crate::world::atlas::{FREE_ROAM_START_ID, OccupantDelta, RoomStateDelta, WorldAtlas};

    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);

    let phone = hex_digits(&[0x61; 32]);
    let key = KeyHash::of(&phone);
    {
        let mut open = state.seats().open().await.expect("open books");
        open.books().seat(&key, 1, Holder::Guest, "Player 1", 1);
        let hero = open
            .books()
            .add_hero(1, "Elara", "elf", "ranger")
            .expect("add hero");
        open.books().choose_hero(&key, hero.id).expect("choose");
        let persona = format!("hero-{}", hero.id);
        open.books().bind_persona(1, Some(&persona)).expect("bind");
        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
    }

    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .apply_room_state_delta(
            FREE_ROAM_START_ID,
            &RoomStateDelta {
                party_staging: None,
                occupant_updates: vec![OccupantDelta::Upsert {
                    name: "Bram Thorn".to_owned(),
                    look: "weathered lantern-keeper in an oilskin coat".to_owned(),
                    voice_gender: Some("male".to_owned()),
                    voice_age: Some("adult".to_owned()),
                    zone_id: "central_cobbles".to_owned(),
                    activity: "trimming a brass wick".to_owned(),
                }],
                state_changes_added: Vec::new(),
                plate_dirty: false,
            },
        )
        .expect("add Bram Thorn to Lantern Crossroads");
    state.narrative().set_atlas(atlas);

    let mut headers = HeaderMap::new();
    headers.insert(SEAT_KEY_HEADER, HeaderValue::from_str(&phone).unwrap());

    // Before portrait completes, NPC has `portrait: None`.
    let before_resp = crate::seat_pages::pages(State(Arc::clone(&state)), headers.clone()).await;
    assert_eq!(before_resp.status(), StatusCode::OK);
    let before_bytes = axum::body::to_bytes(before_resp.into_body(), usize::MAX)
        .await
        .expect("body");
    let before_json: Value = serde_json::from_slice(&before_bytes).expect("json");
    let before_pages: SeatPages =
        serde_json::from_value(before_json["value"].clone()).expect("pages");
    assert_eq!(before_pages.people.len(), 1);
    assert_eq!(before_pages.people[0].name, "Bram Thorn");
    assert_eq!(before_pages.people[0].portrait, None);

    // Once WorldAtlas caches the portrait, Talk "Who is here" surfaces it and `media_links`
    // discovers it automatically for `?ml=` HMAC signing (`ALPHA-113`).
    let portrait_file = "npc-portrait-demo-bram-thorn.png";
    assert!(
        state
            .narrative()
            .with_atlas_mut(|world| world.set_npc_portrait("Bram Thorn", portrait_file.to_owned()))
    );

    let after_resp = crate::seat_pages::pages(State(Arc::clone(&state)), headers).await;
    assert_eq!(after_resp.status(), StatusCode::OK);
    let after_bytes = axum::body::to_bytes(after_resp.into_body(), usize::MAX)
        .await
        .expect("body");
    let after_json: Value = serde_json::from_slice(&after_bytes).expect("json");
    let after_pages: SeatPages =
        serde_json::from_value(after_json["value"].clone()).expect("pages");
    assert_eq!(
        after_pages.people[0].portrait.as_deref(),
        Some(portrait_file),
        "cached NPC portrait must surface on Talk 'Who is here'"
    );
    let signed_media = crate::media_links::extract_media_names(&after_bytes);
    assert!(
        signed_media.iter().any(|name| name == portrait_file),
        "NPC portrait field must be picked up by media_links for ?ml= signing: {signed_media:?}"
    );
}

#[tokio::test]
async fn media_links_signs_all_clue_pictures_and_reconcile_restores_persisted_evidence() {
    use df_playground::clues::ClueNote;
    use df_playground::overlay::Edit;
    use df_playground::scene::SceneChange;

    let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
    let state = &running.state;
    let fixtures = state.playground().files().assets().join("fixtures");
    std::fs::create_dir_all(&fixtures).expect("create fixtures dir");
    let fixture_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/playground/fixtures/painters_day.json");
    std::fs::copy(&fixture_src, fixtures.join("painters_day.json"))
        .expect("copy painters_day.json");
    crate::playground::reconcile_fixtures(state).expect("reconcile fixtures");
    let _ = crate::playground::go_fixture(state, "painters_day.json").await;
    let media_dir = crate::media_library::media_directory(state.playground().files());
    std::fs::create_dir_all(&media_dir).expect("create media dir");
    std::fs::write(media_dir.join("clue-ev-1.png"), b"\x89PNG\r\n\x1a\n1").unwrap();
    std::fs::write(media_dir.join("clue-ev-2.png"), b"\x89PNG\r\n\x1a\n2").unwrap();

    // 1. Verify media_links extracts BOTH `picture` and every filename in `pictures: Vec<String>`.
    let note = ClueNote {
        id: "harbour_ledger".to_owned(),
        name: "Harbour Ledger".to_owned(),
        detail: "Scraped ink on page 14.".to_owned(),
        worked_out: false,
        picture: Some("clue-ev-1.png".to_owned()),
        pictures: vec!["clue-ev-2.png".to_owned()],
    };
    let payload = serde_json::to_vec(&note).expect("serialize clue note");
    let extracted = crate::media_links::extract_media_names(&payload);
    assert_eq!(extracted, vec!["clue-ev-1.png", "clue-ev-2.png"]);

    // 2. Persist evidence pictures + a dismissed clue in clues-state.json, then overwrite live
    //    TV board with plain picture-less notes (simulating a Storyteller lead sync) and verify
    //    `reconcile_live_clues` restores both evidence photos and filters out the dismissed clue.
    let mut saved = crate::seat::live_state::PersistedCluesState::default();
    saved.notes.push(note.clone());
    saved.record_dismissed(
        ClueNote {
            id: "stale_rumor".to_owned(),
            name: "Stale Rumor".to_owned(),
            detail: "Already dismissed.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        },
        1,
    );
    crate::seat::live_state::save_clues_state(state, &saved);

    crate::playground::apply_scene_changes(
        state,
        vec![SceneChange::Clues {
            notes: vec![
                ClueNote {
                    id: "harbour_ledger".to_owned(),
                    name: "Harbour Ledger".to_owned(),
                    detail: "Scraped ink on page 14.".to_owned(),
                    worked_out: false,
                    picture: None,
                    pictures: Vec::new(),
                },
                ClueNote {
                    id: "stale_rumor".to_owned(),
                    name: "Stale Rumor".to_owned(),
                    detail: "Already dismissed.".to_owned(),
                    worked_out: false,
                    picture: None,
                    pictures: Vec::new(),
                },
            ],
        }],
    )
    .await
    .expect("apply initial clues");

    crate::seat_pages::reconcile_live_clues(state).await;
    let Edit::Set(board) = state.playground().snapshot().scene.clues else {
        panic!("clue board must stay populated");
    };
    assert_eq!(board.notes.len(), 1);
    assert_eq!(board.notes[0].id, "harbour_ledger");
    assert_eq!(
        board.notes[0].all_pictures(),
        vec!["clue-ev-1.png", "clue-ev-2.png"]
    );
}

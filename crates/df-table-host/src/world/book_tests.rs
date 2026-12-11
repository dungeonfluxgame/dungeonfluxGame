//! A host with no world owner (the production host until the runner composes one) refuses every
//! change of the world and keeps nothing in memory. Standalone sessions persist and restore
//! `<players_dir>/world-state.json` and self-heal missing hero inventories from `hero-states.json`
//! (`ALPHA-108`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use df_playground::pages::wire::SeatPages;
use df_playground::path::SEAT_KEY_HEADER;
use df_playground::seat::wire::hex_digits;
use df_rules::coins::Denomination;
use serde_json::json;

use super::{WORLD_STATE_FILE, WorldBook, WorldCommitError, load_world_state};
use crate::control::Readiness;
use crate::engine::routes::start_standalone_engine;
use crate::event_log::EventLog;
use crate::observe::{HostEventSink, WallClock};
use crate::playground::PlaygroundFiles;
use crate::seat::book::{Book, Holder};
use crate::seat::key::KeyHash;
use crate::state::AppState;
use crate::world::document::{
    SEGMENT_INVENTORY, SavedWorld, WorldDecodeError, WorldDelta, WorldDocument,
};
use crate::world::inventory::{OwnerKind, bag_view};
use crate::world::{
    Inventory, InventoryChange, InventoryError, InventoryItem, ItemUse, change_own, inventory_of,
};

fn standalone_app(root: &Path) -> Arc<AppState> {
    let files = PlaygroundFiles::new(root.join("assets"), root.join("pkg"));
    let log = Arc::new(EventLog::default());
    Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
        HostEventSink::new(log, Arc::new(WallClock)),
        None,
        root.to_path_buf(),
        files,
    ))
}

fn sample_kit_items() -> Vec<InventoryItem> {
    vec![
        InventoryItem {
            id: "chain-mail".to_owned(),
            name: "Chain Mail".to_owned(),
            look: "Interlocking iron rings, from the hero's starting equipment.".to_owned(),
            usage: ItemUse::Kept,
            count: 1,
            price_cp: Some(7_500),
            coin: None,
        },
        InventoryItem {
            id: "longsword".to_owned(),
            name: "Longsword".to_owned(),
            look: "A balanced steel blade, from the hero's starting equipment.".to_owned(),
            usage: ItemUse::Kept,
            count: 1,
            price_cp: Some(1_500),
            coin: None,
        },
        InventoryItem {
            id: "backpack".to_owned(),
            name: "Backpack".to_owned(),
            look: "A sturdy leather pack, from the hero's starting equipment.".to_owned(),
            usage: ItemUse::Kept,
            count: 1,
            price_cp: Some(200),
            coin: None,
        },
        InventoryItem {
            id: "rations".to_owned(),
            name: "Rations".to_owned(),
            look: "Dry travel food, from the hero's starting equipment.".to_owned(),
            usage: ItemUse::Consumed,
            count: 5,
            price_cp: Some(50),
            coin: None,
        },
        InventoryItem {
            id: "gold-piece".to_owned(),
            name: "Gold Piece".to_owned(),
            look: "Stamped gold coins, from the hero's starting equipment.".to_owned(),
            usage: ItemUse::Consumed,
            count: 24,
            price_cp: None,
            coin: Some(Denomination::Gp),
        },
    ]
}

fn write_legacy_hero_states(players_dir: &Path, hero_id: u64, items: &[InventoryItem]) {
    let payload = json!({
        hero_id.to_string(): {
            "vitals": {
                "max_hp": 12,
                "current_hp": 12,
                "temp_hp": 0,
                "hit_die": "d10",
                "hit_dice_max": 1,
                "hit_dice_left": 1,
                "constitution": 2,
                "features": [],
                "spell_slots": []
            },
            "kit_given": true,
            "kit_key": "chain-mailx1,longswordx1,backpackx1,rationsx5|24",
            "kit_bag": items
        }
    });
    let bytes = serde_json::to_vec_pretty(&payload).expect("serializes hero-states");
    crate::atomic_file::write_atomically(players_dir, "hero-states.json", &bytes)
        .expect("writes hero-states.json");
}

#[test]
fn a_host_with_no_world_owner_is_not_ready_and_refuses_a_write_without_keeping_it() {
    assert!(
        !Readiness::AwaitingRunner.engine(),
        "no engine, so no play is admitted"
    );
    let book = WorldBook::new();
    let before = book.snapshot();

    let refused = book.commit(WorldDelta::name("Mara"));

    assert_eq!(refused, Err(WorldCommitError::Unavailable));
    assert_eq!(
        refused.expect_err("refused").status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        book.snapshot().names,
        before.names,
        "nothing is acknowledged from memory"
    );
    assert!(book.snapshot().names.is_empty());
}

#[test]
fn from_saved_rejects_mismatched_inventory_owner() {
    let mut inventories = BTreeMap::new();
    let inv = Inventory::new("hero-2", OwnerKind::Character, Vec::new()).expect("valid inventory");
    inventories.insert("hero-1".to_owned(), inv);
    let saved = SavedWorld {
        inventories,
        ..SavedWorld::default()
    };
    assert_eq!(
        WorldDocument::from_saved(saved),
        Err(WorldDecodeError::Invalid {
            segment: SEGMENT_INVENTORY,
        })
    );
}

#[tokio::test]
async fn standalone_bag_mutations_persist_and_restore_across_restarts() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let state = standalone_app(dir.path());
    start_standalone_engine(&state).expect("starts standalone engine");

    let initial = Inventory::new("hero-11", OwnerKind::Character, sample_kit_items())
        .expect("valid starting inventory");
    let book = state.world_book().clone();
    tokio::task::spawn_blocking(move || {
        book.commit(WorldDelta::inventories(
            vec![("hero-11".to_owned(), None)],
            vec![initial],
        ))
    })
    .await
    .expect("joins")
    .expect("commits starting kit");

    // Mutate bag: consume 2 rations, add a healing potion, and spend 5 gold pieces.
    let writer = Arc::clone(&state);
    tokio::task::spawn_blocking(move || {
        change_own(
            &writer,
            "hero-11",
            InventoryChange::Consume {
                item: "rations".to_owned(),
                count: 2,
                why: "ate on the road".to_owned(),
            },
            (None, None),
        )
        .expect("consumes rations");
        change_own(
            &writer,
            "hero-11",
            InventoryChange::Add {
                item: "healing-potion".to_owned(),
                count: 1,
                name: Some("Potion of Healing".to_owned()),
                look: Some("A ruby-red vial of restorative draught.".to_owned()),
                usage: Some(ItemUse::Consumed),
                price_cp: Some(5_000),
                why: "looted from chest".to_owned(),
            },
            (None, None),
        )
        .expect("adds potion");
        change_own(
            &writer,
            "hero-11",
            InventoryChange::Remove {
                item: "gold-piece".to_owned(),
                count: 5,
                why: "paid innkeeper".to_owned(),
            },
            (None, None),
        )
        .expect("spends gold");
    })
    .await
    .expect("joins mutations");

    let state_path = state.seats().directory().join(WORLD_STATE_FILE);
    assert!(
        state_path.is_file(),
        "world-state.json should be persisted on disk"
    );
    let expected_items = inventory_of(&state, "hero-11");
    let expected_bag = bag_view(&state, "hero-11")
        .await
        .expect("bag before restart");
    assert_eq!(expected_bag.coins_cp, 1_900);

    // Simulate a fresh container restart over the same workspace directory.
    let restarted = standalone_app(dir.path());
    start_standalone_engine(&restarted).expect("restarts standalone engine");

    let restored_items = inventory_of(&restarted, "hero-11");
    let restored_bag = bag_view(&restarted, "hero-11")
        .await
        .expect("bag restored after restart");
    assert_eq!(restored_items, expected_items);
    assert_eq!(restored_bag.coins_cp, 1_900);
    assert_eq!(
        restored_items
            .iter()
            .find(|item| item.id == "rations")
            .map(|item| item.count),
        Some(3)
    );
    assert_eq!(
        restored_items
            .iter()
            .find(|item| item.id == "healing-potion")
            .map(|item| item.count),
        Some(1)
    );
}

#[tokio::test]
async fn legacy_hero_states_kit_bag_self_heals_on_standalone_boot_without_duplication() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let players_dir = dir.path().join("assets").join("players");
    let kit_items = sample_kit_items();
    write_legacy_hero_states(&players_dir, 41, &kit_items);
    assert!(
        !players_dir.join(WORLD_STATE_FILE).exists(),
        "legacy session starts without world-state.json"
    );

    let state = standalone_app(dir.path());
    start_standalone_engine(&state).expect("starts standalone engine");

    let bag = bag_view(&state, "hero-41")
        .await
        .expect("hero-41 bag self-healed on boot");
    assert_eq!(bag.coins_cp, 2_400);
    assert_eq!(inventory_of(&state, "hero-41"), kit_items);
    assert!(
        players_dir.join(WORLD_STATE_FILE).is_file(),
        "healed world-state.json should be persisted immediately"
    );
    let loaded = load_world_state(&players_dir)
        .expect("valid world-state.json")
        .expect("present on disk");
    assert!(loaded.inventories.contains_key("hero-41"));

    // A second restart must restore the exact same items and coins without doubling anything.
    let restarted = standalone_app(dir.path());
    start_standalone_engine(&restarted).expect("restarts standalone engine");
    let bag_again = bag_view(&restarted, "hero-41")
        .await
        .expect("hero-41 bag survives second restart");
    assert_eq!(bag_again.coins_cp, 2_400);
    assert_eq!(inventory_of(&restarted, "hero-41"), kit_items);
}

#[tokio::test]
async fn lazy_seat_pages_read_self_heals_missing_owner_idempotently() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let state = standalone_app(dir.path());
    start_standalone_engine(&state).expect("starts standalone engine");

    // Seat a player bound to hero-77 and write hero-states.json AFTER boot so WorldBook still
    // reports UnknownOwner until the seat reads its Bag page.
    let phone = hex_digits(&[77; 32]);
    let key_hash = KeyHash::of(&phone);
    {
        let mut open = state.seats().open().await.expect("opens seat books");
        open.books().seat(&key_hash, 1, Holder::Guest, "Bryn", 1);
        open.books()
            .bind_persona(1, Some("hero-77"))
            .expect("binds hero-77");
        open.save(Book::Seats).await.expect("saves seats");
    }
    let kit_items = sample_kit_items();
    write_legacy_hero_states(state.seats().directory(), 77, &kit_items);
    assert!(matches!(
        bag_view(&state, "hero-77").await,
        Err(InventoryError::UnknownOwner { .. })
    ));

    let mut headers = HeaderMap::new();
    headers.insert(
        SEAT_KEY_HEADER,
        HeaderValue::from_str(&phone).expect("valid seat key header"),
    );

    let first_resp = crate::seat_pages::pages(State(Arc::clone(&state)), headers.clone()).await;
    assert_eq!(first_resp.status(), StatusCode::OK);
    let first_bytes = axum::body::to_bytes(first_resp.into_body(), usize::MAX)
        .await
        .expect("reads first response");
    let first_json: serde_json::Value =
        serde_json::from_slice(&first_bytes).expect("decodes first envelope");
    let first_pages: SeatPages =
        serde_json::from_value(first_json["value"].clone()).expect("decodes SeatPages");
    assert_eq!(first_pages.purse.as_deref(), Some("24 gp"));
    assert_eq!(first_pages.items.len(), kit_items.len());
    assert!(first_pages.load.is_some());

    // Repeated Bag reads must be strictly idempotent (zero item/coin duplication).
    let second_resp = crate::seat_pages::pages(State(Arc::clone(&state)), headers).await;
    assert_eq!(second_resp.status(), StatusCode::OK);
    let second_bytes = axum::body::to_bytes(second_resp.into_body(), usize::MAX)
        .await
        .expect("reads second response");
    let second_json: serde_json::Value =
        serde_json::from_slice(&second_bytes).expect("decodes second envelope");
    let second_pages: SeatPages =
        serde_json::from_value(second_json["value"].clone()).expect("decodes SeatPages");
    assert_eq!(second_pages.purse.as_deref(), Some("24 gp"));
    assert_eq!(second_pages.items, first_pages.items);
    assert_eq!(inventory_of(&state, "hero-77"), kit_items);
    assert!(
        state.seats().directory().join(WORLD_STATE_FILE).is_file(),
        "lazy self-heal should persist world-state.json"
    );

    // Post-heal mutations must NOT be overwritten by hero-states.json on a subsequent restart.
    let writer = Arc::clone(&state);
    tokio::task::spawn_blocking(move || {
        change_own(
            &writer,
            "hero-77",
            InventoryChange::Consume {
                item: "rations".to_owned(),
                count: 1,
                why: "camp supper".to_owned(),
            },
            (None, None),
        )
        .expect("consumes one ration");
    })
    .await
    .expect("joins mutation");

    let restarted = standalone_app(dir.path());
    start_standalone_engine(&restarted).expect("restarts standalone engine");
    assert_eq!(
        inventory_of(&restarted, "hero-77")
            .iter()
            .find(|item| item.id == "rations")
            .map(|item| item.count),
        Some(4)
    );
}

#[tokio::test]
async fn corrupt_world_state_file_logs_and_recovers_from_hero_states() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let players_dir = dir.path().join("assets").join("players");
    let kit_items = sample_kit_items();
    write_legacy_hero_states(&players_dir, 99, &kit_items);
    crate::atomic_file::write_atomically(&players_dir, WORLD_STATE_FILE, b"{not valid json")
        .expect("writes corrupt world-state.json");

    let state = standalone_app(dir.path());
    start_standalone_engine(&state).expect("starts despite corrupt world-state.json");

    let bag = bag_view(&state, "hero-99")
        .await
        .expect("recovers hero-99 from hero-states.json");
    assert_eq!(bag.coins_cp, 2_400);
    assert_eq!(inventory_of(&state, "hero-99"), kit_items);

    let lines: Vec<String> = state
        .log()
        .newest(128)
        .into_iter()
        .map(|line| line.text)
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("WORLD state_load_failed reason=malformed")),
        "expected malformed world-state audit line in {lines:?}"
    );
}

//! The phone's pages read what the hero and the shops hold from one snapshot of the world (F2): a
//! purchase that commits while the page is built cannot show the old bag beside the depleted shop.

use serde_json::json;

use super::{bag_of, items_of, shops_of, wares_of};
use crate::test_support::{STARTER_FILES, start};
use crate::world::document::WorldDelta;

fn hero_with(coins: u64, daggers: u64) -> String {
    json!({"schema": 1, "owner": "hero-1", "kind": "character", "items": [
        {"id": "gold", "name": "gold pieces", "look": "worn coins", "use": "consumed",
         "count": coins, "coin": "gp"},
        {"id": "dagger", "name": "dagger", "look": "a dagger", "use": "kept", "count": daggers}
    ]})
    .to_string()
}

fn shop_with(daggers: u64) -> String {
    json!({"schema": 1, "owner": "outfitter", "kind": "shop", "items": [
        {"id": "gold", "name": "gold pieces", "look": "worn coins", "use": "consumed",
         "count": 50, "coin": "gp"},
        {"id": "dagger", "name": "dagger", "look": "a dagger on the shelf", "use": "kept",
         "count": daggers, "price_cp": 200}
    ]})
    .to_string()
}

#[tokio::test]
async fn the_bag_the_wares_and_the_shops_of_a_page_come_from_the_snapshot_they_are_given() {
    let running = start(&STARTER_FILES).await;
    running.write_asset("world/inventory/hero-1.json", &hero_with(5, 0));
    running.write_asset("world/inventory/outfitter.json", &shop_with(2));
    let book = running.state.world_book().clone();
    let world = book.snapshot();

    // The purchase commits after the page took its snapshot: one dagger for two gold pieces.
    let after = |owner: &str| {
        serde_json::from_str(&if owner == "hero-1" {
            hero_with(3, 1)
        } else {
            shop_with(1)
        })
        .expect("an inventory")
    };
    let delta = WorldDelta::inventories(
        ["hero-1", "outfitter"]
            .iter()
            .map(|owner| ((*owner).to_owned(), world.inventories.get(*owner).cloned()))
            .collect(),
        vec![after("hero-1"), after("outfitter")],
    );
    tokio::task::spawn_blocking(move || book.commit(delta))
        .await
        .expect("ran")
        .expect("the purchase commits");

    let (items, _) = items_of(&running.state, &world, "hero-1");
    let bag = bag_of(&running.state, &world, 1, "hero-1")
        .await
        .expect("a bag");
    let wares = wares_of(&world, &["outfitter".to_owned()]);
    let shops = shops_of(
        &running.state,
        &world,
        "hero-1",
        vec!["outfitter".to_owned()],
    )
    .await;
    let held = |id: &str| {
        items
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.count)
    };
    assert_eq!(held("gold"), Some(5), "the purse before the purchase");
    assert_eq!(held("dagger"), None, "no dagger yet");
    assert_eq!(bag.coins_cp, 500, "the bag the page shows is the old one");
    assert_eq!(wares.len(), 1, "the shop still shows its dagger");
    assert_eq!(
        shops[0].lines[0].in_stock, 2,
        "the shop as the page's bag saw it"
    );

    // A page built from a snapshot taken now shows the purchase on both sides.
    let now = running.state.world_book().snapshot();
    let (items, _) = items_of(&running.state, &now, "hero-1");
    let shops = shops_of(&running.state, &now, "hero-1", vec!["outfitter".to_owned()]).await;
    assert_eq!(
        items
            .iter()
            .find(|item| item.id == "dagger")
            .map(|item| item.count),
        Some(1)
    );
    assert_eq!(shops[0].lines[0].in_stock, 1);
}

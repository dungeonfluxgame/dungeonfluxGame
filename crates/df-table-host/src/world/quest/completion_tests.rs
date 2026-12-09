//! Completing a quest pays the heroes who hold it when the plan is made, all in the one commit
//! (F2): a hero added after their capacity was asked is asked for, never skipped.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use df_rules::srd_equipment_prices::Weight;

use super::{Quest, QuestStanding, Staged, commit_completion, heroes_holding};
use crate::dev_client::post_json;
use crate::test_support::{STARTER_FILES, start};
use crate::world::request::WorldReply;
use crate::world::routes::path;

#[tokio::test]
async fn a_hero_who_joined_after_their_capacity_was_asked_is_asked_for_and_then_paid() {
    let host = start(&STARTER_FILES).await;
    for hero in ["hero-a", "hero-b"] {
        host.write_asset(
            &format!("world/inventory/{hero}.json"),
            &json!({"schema": 1, "owner": hero, "kind": "character", "items": []}).to_string(),
        );
    }
    let quest = Quest {
        id: "tomb".to_owned(),
        title: "The tomb".to_owned(),
        giver: "the guild master".to_owned(),
        reward_gp: 10,
        advance_gp: 0,
        site: "the tomb".to_owned(),
        clues: Vec::new(),
    };
    let _: WorldReply<Value> = post_json(
        host.port,
        path::WORLD_QUEST_OFFER,
        &json!({"quests": [quest]}),
    )
    .await
    .unwrap();
    let _: WorldReply<Value> = post_json(
        host.port,
        path::WORLD_QUEST_ACCEPT,
        &json!({"quest": "tomb", "heroes": ["hero-a", "hero-b"]}),
    )
    .await
    .unwrap();
    let roomy = Weight::pounds(1_000);
    // The capacity of only one of the two heroes was asked before the plan.
    let mut known = BTreeMap::from([("hero-a".to_owned(), roomy)]);
    let before = host.state.world_book().snapshot();

    let staged = commit_completion(&host.state, "tomb", &known).expect("a plan");

    let Staged::NeedCapacity(heroes) = staged else {
        panic!("the unasked hero is not skipped");
    };
    assert_eq!(heroes, ["hero-a", "hero-b"]);
    assert_eq!(
        host.state.world_book().snapshot(),
        before,
        "nothing was committed"
    );
    assert_eq!(heroes_holding(&host.state, "tomb").unwrap(), heroes);

    known.insert("hero-b".to_owned(), roomy);
    let Staged::Done(done) = commit_completion(&host.state, "tomb", &known).expect("a plan") else {
        panic!("both are known now");
    };
    let (_, heroes, shares, items, _) = *done;
    assert_eq!((heroes.len(), shares), (2, vec![5, 5]));
    assert_eq!(items.len(), 2, "every hero of the split is paid: {items:?}");
    let world = host.state.world_book().snapshot();
    for hero in ["hero-a", "hero-b"] {
        let gold = world.inventories[hero]
            .items
            .iter()
            .find(|item| item.id == "gold-piece");
        assert_eq!(gold.map(|item| item.count), Some(5), "{hero}");
    }
    assert_eq!(
        world.place.quests[0].standing,
        QuestStanding::Completed,
        "the quest is completed in the same commit"
    );
}

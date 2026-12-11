//! A Rogue's and a Wizard's starting equipment and gold put into their bags over a running host:
//! packs as their contents, the quiver holding the arrows, the gold as gold pieces.
use serde_json::json;

use df_table::creation::{CreationTable, HeroStart};
use df_table::identity::SeatId;
use df_table::machine::{CarryItem, Entry};

use super::rules::HeroRules;
use super::store;
use super::vitals::{KitOutcome, give_kit, give_kit_again};
use crate::dev_client::post_json;
use crate::test_support::{Running, STARTER_FILES, start};
use crate::world::inventory::request::{Changed, InventoryReply};
use crate::world::inventory::routes::path;
use crate::world::inventory_of;

const ROGUE: u64 = 31;
const WIZARD: u64 = 32;

/// The picks that finish a Tiefling Rogue Criminal begun from the look studio.
const ROGUE_PICKS: [(&str, &str); 28] = [
    ("fiendish-legacy", "infernal"),
    ("species-size", "medium"),
    ("species-spellcasting", "charisma"),
    ("background", "criminal"),
    ("ability-method", "standard-array"),
    ("strength", "12"),
    ("dexterity", "15"),
    ("constitution", "13"),
    ("intelligence", "14"),
    ("wisdom", "10"),
    ("charisma", "8"),
    ("ability-increase", "two-and-one"),
    ("increase-two", "dexterity"),
    ("increase-one", "constitution"),
    ("class-skill-1", "acrobatics"),
    ("class-skill-2", "deception"),
    ("class-skill-3", "perception"),
    ("class-skill-4", "investigation"),
    ("expertise-1", "stealth"),
    ("expertise-2", "perception"),
    ("mastery-1", "dagger"),
    ("mastery-2", "shortbow"),
    ("rogue-language", "infernal"),
    ("language-1", "elvish"),
    ("language-2", "dwarvish"),
    ("alignment", "chaotic-good"),
    ("class-equipment", "a"),
    ("background-equipment", "a"),
];

/// The picks that finish a Dwarf Wizard Sage, taking the Sage's 50 GP for its kit.
const WIZARD_PICKS: [(&str, &str); 33] = [
    ("background", "sage"),
    ("background-cantrip-1", "light"),
    ("background-cantrip-2", "mage-hand"),
    ("background-spell", "detect-magic"),
    ("background-casting-ability", "intelligence"),
    ("ability-method", "point-buy"),
    ("strength", "8"),
    ("dexterity", "14"),
    ("constitution", "15"),
    ("intelligence", "15"),
    ("wisdom", "10"),
    ("charisma", "8"),
    ("ability-increase", "one-each"),
    ("class-skill-1", "investigation"),
    ("class-skill-2", "medicine"),
    ("language-1", "dwarvish"),
    ("language-2", "elvish"),
    ("alignment", "neutral-good"),
    ("class-equipment", "a"),
    ("background-equipment", "b"),
    ("cantrip-1", "light"),
    ("cantrip-2", "mage-hand"),
    ("cantrip-3", "prestidigitation"),
    ("spellbook-1", "detect-magic"),
    ("spellbook-2", "comprehend-languages"),
    ("spellbook-3", "identify"),
    ("spellbook-4", "magic-missile"),
    ("spellbook-5", "shield"),
    ("spellbook-6", "sleep"),
    ("prepared-1", "magic-missile"),
    ("prepared-2", "shield"),
    ("prepared-3", "sleep"),
    ("prepared-4", "detect-magic"),
];

fn hero(id: u64, species: &str, class: &str) -> HeroStart {
    HeroStart {
        hero: id,
        name: "Sable Wren".to_owned(),
        species: species.to_owned(),
        class: class.to_owned(),
        portrait: None,
        public_story: Vec::new(),
    }
}

fn built_pair() -> CreationTable {
    let (one, two) = (SeatId::new(1), SeatId::new(2));
    let mut table = CreationTable::enter(&Entry::carrying(vec![
        CarryItem::Seat(one),
        CarryItem::Seat(two),
    ]))
    .expect("enters");
    for (seat, start, picks) in [
        (one, hero(ROGUE, "tiefling", "rogue"), &ROGUE_PICKS[..]),
        (two, hero(WIZARD, "dwarf", "wizard"), &WIZARD_PICKS[..]),
    ] {
        table.begin(seat, start, &HeroRules).expect("begins");
        for (slot, option) in picks {
            table
                .choose(seat, slot, option, &HeroRules)
                .expect("chooses");
        }
    }
    table
}

async fn host_with_two_heroes() -> Running {
    let running = start(&STARTER_FILES).await;
    std::fs::create_dir_all(store::directory(&running.state)).expect("makes the players folder");
    store::change(&running.state, |_| Ok((built_pair(), ())))
        .await
        .expect("keeps the record");
    for owner in ["hero-31", "hero-32"] {
        let made: InventoryReply<Changed> = post_json(
            running.port,
            path::INVENTORY_SET,
            &json!({"owner": owner, "kind": "character", "items": [],
                "operation": format!("seed-{owner}")}),
        )
        .await
        .expect("answers");
        assert!(matches!(made, crate::dev_http::DevReply::Done { .. }));
    }
    running
}

fn held(running: &Running, owner: &str, item: &str) -> u64 {
    inventory_of(&running.state, owner)
        .iter()
        .find(|held| held.id == item)
        .map_or(0, |held| held.count)
}

#[tokio::test]
async fn a_new_rogue_and_wizard_get_their_kit_and_gold_in_the_bag() {
    let running = host_with_two_heroes().await;
    for hero in [ROGUE, WIZARD] {
        give_kit(&running.state, hero).await.expect("gives");
    }
    // Rogue A: 8 GP; Criminal A: 16 GP (SRD pp. 61, 83).
    assert_eq!(held(&running, "hero-31", "gold-piece"), 24);
    // Wizard A: 5 GP; the Sage's B: 50 GP (SRD pp. 77, 83).
    assert_eq!(held(&running, "hero-32", "gold-piece"), 55);
    // The Burglar's Pack arrives as its contents, its own backpack among them.
    assert_eq!(held(&running, "hero-31", "burglars-pack"), 0);
    assert_eq!(held(&running, "hero-31", "backpack"), 1);
    assert_eq!(held(&running, "hero-31", "arrows"), 20);
    // The Criminal's and the Rogue's Thieves' Tools are two tools.
    assert_eq!(held(&running, "hero-31", "thieves-tools"), 2);
    assert_eq!(held(&running, "hero-32", "spellbook"), 1);
    assert_eq!(held(&running, "hero-32", "scholars-pack"), 0);
    // Given once: a second hand-out adds nothing.
    give_kit(&running.state, ROGUE).await.expect("gives");
    assert_eq!(held(&running, "hero-31", "gold-piece"), 24);
    let lines: Vec<String> = running
        .state
        .log()
        .newest(256)
        .into_iter()
        .map(|line| line.text)
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("CREATION kit_given hero=31 ")
                && line.ends_with("gold_gp=24")),
        "{lines:?}"
    );
}

#[tokio::test]
async fn every_start_gives_the_same_bag_its_kit_and_coins_alone_and_no_pack_line() {
    // The creation record only: no inventory was made for either hero.
    let running = start(&STARTER_FILES).await;
    std::fs::create_dir_all(store::directory(&running.state)).expect("makes the players folder");
    store::change(&running.state, |_| Ok((built_pair(), ())))
        .await
        .expect("keeps the record");
    crate::seat::scenario::kit_for_day(&running.state, WIZARD)
        .await
        .expect("a bag");
    let first = inventory_of(&running.state, "hero-32");
    // Wizard A: 5 GP; the Sage's B: 50 GP (SRD pp. 77, 83); the Scholar's Pack as its contents,
    // with no line of the pack left behind.
    assert_eq!(held(&running, "hero-32", "gold-piece"), 55);
    assert!(
        first.iter().all(|item| item.id != "scholars-pack"),
        "{first:?}"
    );
    assert!(first.iter().all(|item| item.count > 0), "{first:?}");
    // The kit given again on top of the last one (run 9) starts from an empty bag, so nothing is
    // ever repeated; a second Start gives the bag and coins again, the same as the first.
    give_kit_again(&running.state, WIZARD).await.expect("gives");
    assert_eq!(held(&running, "hero-32", "gold-piece"), 55);
    assert_eq!(inventory_of(&running.state, "hero-32"), first);
    crate::seat::scenario::kit_for_day(&running.state, WIZARD)
        .await
        .expect("a bag");
    assert_eq!(inventory_of(&running.state, "hero-32"), first);
    let lines: Vec<String> = running
        .state
        .log()
        .newest(512)
        .into_iter()
        .map(|line| line.text)
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line == "INVENTORY reset owner=hero-32 kind=character items_before=0"),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| {
            line.starts_with("INVENTORY reset owner=hero-32 kind=character items_before=")
                && !line.ends_with("items_before=0")
        }),
        "{lines:?}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| *line == "SCENARIO kit hero=32 given")
            .count(),
        2,
        "{lines:?}"
    );
    // A hero with no build in creation has no bag: waiting is not success, the day does not start
    // on it.
    assert_eq!(
        crate::seat::scenario::kit_for_day(&running.state, 99).await,
        Err("no_bag")
    );
    assert!(
        running
            .state
            .log()
            .newest(16)
            .iter()
            .any(|line| line.text == "SCENARIO kit hero=99 waits reason=no_build")
    );
}

#[tokio::test]
async fn a_legal_strength_eight_fighter_is_given_its_kit_and_gold_though_it_outweighs_its_capacity()
{
    // Fighter A (chain mail, greatsword, flail, javelins, pack) is about 134 lb; Strength 8 carries
    // 120 lb. The SRD has a hero carry its gear without worrying about weight unless the dungeon
    // master asks for the carrying capacity rules (p. 15), so creation never refuses it.
    let running = start(&STARTER_FILES).await;
    std::fs::create_dir_all(store::directory(&running.state)).expect("makes the players folder");
    let seat = SeatId::new(1);
    let mut table =
        CreationTable::enter(&Entry::carrying(vec![CarryItem::Seat(seat)])).expect("enters");
    table
        .begin(seat, hero(41, "human", "fighter"), &HeroRules)
        .expect("begins");
    for (slot, option) in [
        ("background", "soldier"),
        ("ability-method", "standard-array"),
        ("strength", "8"),
        ("class-equipment", "a"),
        ("background-equipment", "b"),
    ] {
        table
            .choose(seat, slot, option, &HeroRules)
            .expect("chooses");
    }
    table
        .fill(seat, &HeroRules, &mut |count| count / 2)
        .expect("fills");
    store::change(&running.state, move |_| Ok((table, ())))
        .await
        .expect("keeps the record");
    let given = crate::creation::give_kit_again(&running.state, 41)
        .await
        .expect("answers");
    assert_eq!(given, crate::creation::KitOutcome::Given);
    assert!(held(&running, "hero-41", "gold-piece") > 0);
}

/// The build's background equipment changed after its kit was given.
async fn change_wizard_background_kit(running: &Running, option: &'static str) {
    store::change(&running.state, move |table| {
        let mut table = table.expect("a record");
        table
            .choose(SeatId::new(2), "background-equipment", option, &HeroRules)
            .expect("chooses");
        Ok((table, ()))
    })
    .await
    .expect("keeps the record");
}

/// The hero gained something of its own after its kit (found, bought or given in play).
fn gain_a_ruby(running: &Running, owner: &str) {
    crate::world::change_own(
        &running.state,
        owner,
        crate::world::InventoryChange::Add {
            item: "ruby".to_owned(),
            count: 1,
            name: Some("Ruby".to_owned()),
            look: Some("A red gem.".to_owned()),
            usage: Some(crate::world::ItemUse::Kept),
            price_cp: Some(5_000),
            why: "found".to_owned(),
        },
        (None, None),
    )
    .expect("gains a ruby");
}

#[tokio::test]
async fn a_changed_kit_never_takes_the_heros_own_gear_or_gold() {
    let running = host_with_two_heroes().await;
    give_kit(&running.state, WIZARD).await.expect("gives");
    gain_a_ruby(&running, "hero-32");
    let before = inventory_of(&running.state, "hero-32");
    change_wizard_background_kit(&running, "a").await;
    // The bag holds the hero's own ruby beside its kit: the changed kit waits, nothing is taken.
    let given = give_kit(&running.state, WIZARD).await;
    assert_eq!(
        given,
        Err(super::request::CreationRouteError::GearKept { hero: WIZARD })
    );
    assert_eq!(inventory_of(&running.state, "hero-32"), before);
    assert_eq!(held(&running, "hero-32", "ruby"), 1);
    assert_eq!(held(&running, "hero-32", "gold-piece"), 55);
    // Going back to the kit it was given: that kit stands, still given, the bag untouched.
    change_wizard_background_kit(&running, "b").await;
    let given = give_kit(&running.state, WIZARD).await.expect("answers");
    assert_eq!(given, KitOutcome::AlreadyGiven);
    assert_eq!(inventory_of(&running.state, "hero-32"), before);
}

#[tokio::test]
async fn a_kit_nobody_touched_is_replaced_by_the_changed_kit() {
    let running = host_with_two_heroes().await;
    give_kit(&running.state, WIZARD).await.expect("gives");
    change_wizard_background_kit(&running, "a").await;
    let given = give_kit(&running.state, WIZARD).await.expect("answers");
    assert_eq!(given, KitOutcome::Given);
    // Wizard A: 5 GP, and the Sage's A kit's own 8 GP, not the 50 GP it gave up (SRD p. 83).
    assert_eq!(held(&running, "hero-32", "gold-piece"), 13);
}

#[tokio::test]
async fn a_hand_out_stopped_after_the_bag_was_emptied_is_given_whole_on_the_retry() {
    let running = host_with_two_heroes().await;
    give_kit(&running.state, WIZARD).await.expect("gives");
    let whole = inventory_of(&running.state, "hero-32");
    // A stop after the marker and part of the kit: the record says begun, the bag holds a part.
    store::change_heroes(&running.state, |heroes, _| {
        let state = heroes.get_mut(&WIZARD).expect("a state");
        state.kit_given = false;
        state.kit_key = None;
        state.kit_bag = None;
        state.kit_pending = true;
        Ok(())
    })
    .await
    .expect("keeps the record");
    let given = give_kit(&running.state, WIZARD).await.expect("answers");
    assert_eq!(given, KitOutcome::Given);
    assert_eq!(inventory_of(&running.state, "hero-32"), whole);
}

#[tokio::test]
async fn a_kit_recorded_before_its_key_keeps_the_bag_and_is_recorded_as_given() {
    let running = host_with_two_heroes().await;
    give_kit(&running.state, WIZARD).await.expect("gives");
    gain_a_ruby(&running, "hero-32");
    let before = inventory_of(&running.state, "hero-32");
    // A record from before the kit's key and bag were kept: given, nothing more known.
    store::change_heroes(&running.state, |heroes, _| {
        let state = heroes.get_mut(&WIZARD).expect("a state");
        state.kit_key = None;
        state.kit_bag = None;
        Ok(())
    })
    .await
    .expect("keeps the record");
    let given = give_kit(&running.state, WIZARD).await.expect("answers");
    assert_eq!(given, KitOutcome::AlreadyGiven);
    assert_eq!(inventory_of(&running.state, "hero-32"), before);
    assert!(
        super::vitals::kit_matches(&running.state, WIZARD)
            .await
            .expect("reads"),
        "Ready can follow: the kit is recorded as given"
    );
}

#[tokio::test]
async fn give_kit_persists_through_standalone_restart_and_heals_when_world_state_missing() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let make_app = || {
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = std::sync::Arc::new(crate::event_log::EventLog::default());
        std::sync::Arc::new(crate::state::AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, std::sync::Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ))
    };

    let state = make_app();
    crate::engine::routes::start_standalone_engine(&state).expect("starts standalone engine");
    std::fs::create_dir_all(store::directory(&state)).expect("creates players dir");
    store::change(&state, |_| Ok((built_pair(), ())))
        .await
        .expect("writes creation table");

    assert_eq!(
        give_kit(&state, ROGUE).await.expect("gives rogue kit"),
        KitOutcome::Given
    );
    let rogue_before = inventory_of(&state, "hero-31");
    assert!(
        rogue_before
            .iter()
            .any(|item| item.id == "arrows" && item.count == 20)
    );
    assert!(
        rogue_before
            .iter()
            .any(|item| item.id == "gold-piece" && item.count == 24)
    );

    // 1. Restart with world-state.json intact: exact bag & stowed containers restored.
    let restarted = make_app();
    crate::engine::routes::start_standalone_engine(&restarted).expect("restarts engine");
    assert_eq!(inventory_of(&restarted, "hero-31"), rogue_before);
    assert_eq!(
        give_kit(&restarted, ROGUE).await.expect("idempotent"),
        KitOutcome::AlreadyGiven
    );

    // 2. Delete world-state.json to simulate a legacy session that only has hero-states.json:
    //    boot must self-heal hero-31 from kit_bag without duplication.
    std::fs::remove_file(store::directory(&restarted).join(crate::world::book::WORLD_STATE_FILE))
        .expect("removes world-state.json");
    let healed = make_app();
    crate::engine::routes::start_standalone_engine(&healed).expect("restarts legacy session");
    assert_eq!(inventory_of(&healed, "hero-31"), rogue_before);

    // 3. Lazy fallback from creation.json when a seated hero has neither world-state.json nor
    //    kit_bag (e.g. WIZARD never had kit_bag written yet).
    assert!(inventory_of(&healed, "hero-32").is_empty());
    assert!(super::vitals::hydrate_missing_hero_inventory(&healed, "hero-32").await);
    let wizard_bag = inventory_of(&healed, "hero-32");
    assert!(
        wizard_bag
            .iter()
            .any(|item| item.id == "spellbook" && item.count == 1)
    );
    assert!(
        wizard_bag
            .iter()
            .any(|item| item.id == "gold-piece" && item.count == 55)
    );
    // Second call is a no-op and never duplicates items or coins.
    assert!(!super::vitals::hydrate_missing_hero_inventory(&healed, "hero-32").await);
    assert_eq!(inventory_of(&healed, "hero-32"), wizard_bag);
}

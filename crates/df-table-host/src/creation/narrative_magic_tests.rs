//! End-to-end tests for narrative spellcasting, class healing features, potions, damage, rests,
//! and live hero magic snapshots (`ALPHA-158`).

use std::sync::Arc;

use serde_json::json;

use df_rules::hero::{SECOND_WIND, VitalsChange};
use df_table::creation::{CreationTable, HeroStart};
use df_table::identity::SeatId;
use df_table::machine::{CarryItem, Entry};

use super::narrative_magic::{
    LAY_ON_HANDS, NarrativeMagicAction, collect_hero_magic_facts, collect_hero_magic_snapshot,
    execute_narrative_magic_action, narrative_magic_action_schema, resolve_phone_cast_healing,
};
use super::rules::{HeroRules, sheet_id};
use super::store;
use super::vitals::{apply_vitals, hero_vitals};
use crate::state::AppState;
use crate::world::document::WorldDelta;
use crate::world::inventory::{Inventory, InventoryItem, ItemUse, OwnerKind, inventory_of};

const CLERIC_HERO: u64 = 101;
const PALADIN_HERO: u64 = 102;
const BARD_HERO: u64 = 103;
const FIGHTER_HERO: u64 = 104;

fn build_picks(class: &str) -> Vec<(&'static str, &'static str)> {
    let mut base = vec![
        ("background", "criminal"),
        ("ability-method", "standard-array"),
        ("ability-increase", "one-each"),
        ("language-1", "dwarvish"),
        ("language-2", "giant"),
        ("alignment", "neutral"),
        ("class-equipment", "a"),
        ("background-equipment", "a"),
    ];
    let (abilities, extra): ([&str; 6], Vec<(&str, &str)>) = match class {
        "cleric" => (
            ["14", "8", "13", "10", "15", "12"],
            vec![
                ("class-skill-1", "insight"),
                ("class-skill-2", "medicine"),
                ("divine-order", "protector"),
                ("cantrip-1", "guidance"),
                ("cantrip-2", "sacred-flame"),
                ("cantrip-3", "thaumaturgy"),
                ("prepared-1", "bless"),
                ("prepared-2", "cure-wounds"),
                ("prepared-3", "healing-word"),
                ("prepared-4", "shield-of-faith"),
            ],
        ),
        "paladin" => (
            // CON 12 + 1 (Criminal one-each) = 13 (+1) => 10 + 1 = 11 max HP.
            ["15", "10", "12", "8", "13", "14"],
            vec![
                ("class-skill-1", "athletics"),
                ("class-skill-2", "religion"),
                ("mastery-1", "longsword"),
                ("mastery-2", "javelin"),
                ("prepared-1", "cure-wounds"),
                ("prepared-2", "heroism"),
            ],
        ),
        "bard" => (
            ["8", "14", "12", "13", "10", "15"],
            vec![
                ("class-skill-1", "arcana"),
                ("class-skill-2", "performance"),
                ("class-skill-3", "persuasion"),
                ("instrument-1", "lute"),
                ("instrument-2", "flute"),
                ("instrument-3", "drum"),
                ("cantrip-1", "vicious-mockery"),
                ("cantrip-2", "dancing-lights"),
                ("prepared-1", "charm-person"),
                ("prepared-2", "color-spray"),
                ("prepared-3", "dissonant-whispers"),
                ("prepared-4", "healing-word"),
            ],
        ),
        _ => (
            ["15", "14", "13", "8", "10", "12"],
            vec![
                ("class-skill-1", "athletics"),
                ("class-skill-2", "perception"),
                ("fighting-style", "defense"),
                ("mastery-1", "greatsword"),
                ("mastery-2", "flail"),
                ("mastery-3", "longsword"),
            ],
        ),
    };
    base.extend([
        ("strength", abilities[0]),
        ("dexterity", abilities[1]),
        ("constitution", abilities[2]),
        ("intelligence", abilities[3]),
        ("wisdom", abilities[4]),
        ("charisma", abilities[5]),
    ]);
    base.extend(extra);
    base
}

fn add_built_hero(table: &mut CreationTable, seat_num: u64, hero_id: u64, name: &str, class: &str) {
    let seat = SeatId::new(seat_num);
    table
        .begin(
            seat,
            HeroStart {
                hero: hero_id,
                name: name.to_owned(),
                species: "orc".to_owned(),
                class: class.to_owned(),
                portrait: None,
                public_story: Vec::new(),
            },
            &HeroRules,
        )
        .expect("begins hero build");
    for (slot, option) in build_picks(class) {
        table
            .choose(seat, slot, option, &HeroRules)
            .unwrap_or_else(|err| panic!("choose {class} {slot}={option}: {err:?}"));
    }
}

async fn app_with_party() -> (tempfile::TempDir, Arc<AppState>) {
    use df_table::testkit::{MARKER_KIND, registry_from};
    let directory = tempfile::TempDir::new().expect("temp dir");
    let log = Arc::new(crate::event_log::EventLog::default());
    let app = Arc::new(AppState::new(
        df_table::canvas::Canvas::new(registry_from(&[MARKER_KIND])),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        directory.path().to_path_buf(),
        crate::playground::PlaygroundFiles::new(
            directory.path().join("assets"),
            directory.path().join("pkg"),
        ),
    ));
    std::fs::create_dir_all(store::directory(&app)).expect("players dir");
    let carry = vec![
        CarryItem::Seat(SeatId::new(1)),
        CarryItem::Seat(SeatId::new(2)),
        CarryItem::Seat(SeatId::new(3)),
        CarryItem::Seat(SeatId::new(4)),
    ];
    let mut table = CreationTable::enter(&Entry::carrying(carry)).expect("enter creation");
    add_built_hero(&mut table, 1, CLERIC_HERO, "Adolferu", "cleric");
    add_built_hero(&mut table, 2, PALADIN_HERO, "Bram", "paladin");
    add_built_hero(&mut table, 3, BARD_HERO, "Silvain", "bard");
    add_built_hero(&mut table, 4, FIGHTER_HERO, "Toren", "fighter");
    store::change(&app, |_| Ok((table, ())))
        .await
        .expect("stores creation table");
    (directory, app)
}

fn audit_lines(app: &AppState) -> Vec<String> {
    app.log()
        .newest(128)
        .into_iter()
        .map(|line| line.text)
        .collect()
}

#[tokio::test]
async fn collect_hero_magic_snapshot_reports_live_vitals_slots_features_and_spells() {
    let (_dir, app) = app_with_party().await;

    let paladin = collect_hero_magic_snapshot(&app, PALADIN_HERO)
        .await
        .expect("paladin snapshot");
    assert_eq!((paladin.current_hp, paladin.max_hp), (11, 11));
    assert_eq!((paladin.hit_dice_left, paladin.hit_dice_max), (1, 1));
    assert_eq!(paladin.spell_slots.len(), 1);
    assert_eq!(
        (
            paladin.spell_slots[0].level,
            paladin.spell_slots[0].left,
            paladin.spell_slots[0].maximum
        ),
        (1, 2, 2)
    );
    assert!(
        paladin
            .features
            .iter()
            .any(|entry| entry.feature == LAY_ON_HANDS && entry.left == 5 && entry.maximum == 5)
    );
    assert_eq!(paladin.spellcasting_ability.as_deref(), Some("charisma"));
    assert_eq!(paladin.spellcasting_mod, Some(2));
    assert_eq!(paladin.spell_save_dc, Some(12));
    assert_eq!(paladin.spell_attack_bonus, Some(4));
    assert!(paladin.cantrips.is_empty());
    assert!(
        paladin
            .prepared_spells
            .iter()
            .any(|spell| spell.id == "cure-wounds" && spell.name == "Cure Wounds")
    );

    let cleric = collect_hero_magic_snapshot(&app, CLERIC_HERO)
        .await
        .expect("cleric snapshot");
    assert_eq!((cleric.current_hp, cleric.max_hp), (10, 10));
    assert_eq!(cleric.spellcasting_ability.as_deref(), Some("wisdom"));
    assert_eq!(cleric.spellcasting_mod, Some(2));
    assert_eq!(cleric.cantrips.len(), 3);
    assert!(cleric.cantrips.iter().any(|c| c.contains("guidance")));
    assert!(
        cleric
            .prepared_spells
            .iter()
            .any(|spell| spell.id == "cure-wounds")
    );
    assert!(
        cleric
            .prepared_spells
            .iter()
            .any(|spell| spell.id == "healing-word")
    );

    let batched =
        collect_hero_magic_facts(&app, &[CLERIC_HERO, PALADIN_HERO, BARD_HERO, 999]).await;
    assert_eq!(batched.len(), 3);
    assert!(batched.contains_key(&BARD_HERO));
    assert!(
        batched[&BARD_HERO]
            .prepared_spells
            .iter()
            .any(|spell| spell.id == "healing-word")
    );
    assert!(!batched.contains_key(&999));
}

#[tokio::test]
async fn cast_cure_wounds_spends_slot_rolls_srd_healing_and_persists_updated_hp() {
    let (_dir, app) = app_with_party().await;

    // Put seat 1 (Cleric, max HP 10) at 8/10 HP via damage, matching the live session report.
    apply_vitals(&app, CLERIC_HERO, VitalsChange::Damage { amount: 2 })
        .await
        .expect("damage cleric to 8/10");
    let before_change_count = app.change_count();

    let outcome = execute_narrative_magic_action(
        &app,
        &NarrativeMagicAction::CastSpell {
            caster_seat: 1,
            target_seat: Some(1),
            spell_id: "cure-wounds".to_owned(),
            slot_level: 1,
            as_ritual: false,
            healing_dice: None,
        },
    )
    .await;

    assert!(outcome.applied, "expected cast to apply: {outcome:?}");
    assert_eq!(outcome.slot_spent, Some(1));
    assert_eq!(outcome.hp_before, Some(8));
    assert_eq!(outcome.hp_after, Some(10));
    assert_eq!(outcome.max_hp, Some(10));
    assert_eq!(outcome.healed_amount, Some(2));
    // SRD 5.2.1 Cure Wounds at level 1: 2d8 + WIS(+2) => minimum 4, maximum 18.
    let roll_total = outcome.roll_total.expect("healing roll total");
    assert!(
        (4..=18).contains(&roll_total),
        "2d8+2 must be within 4..=18, got {roll_total}"
    );
    assert_eq!(outcome.refused_reason, None);

    // Verify persisted hero-states.json reflects updated HP and remaining Level-1 slot.
    let persisted = hero_vitals(&app, CLERIC_HERO)
        .await
        .expect("reads vitals")
        .expect("cleric vitals");
    assert_eq!(persisted.current_hp, 10);
    assert_eq!(persisted.slots_left(1), 1);

    let on_disk = std::fs::read_to_string(store::directory(&app).join("hero-states.json"))
        .expect("hero-states.json written");
    assert!(on_disk.contains("\"current_hp\": 10"));
    assert!(app.change_count() > before_change_count);
    assert!(
        audit_lines(&app)
            .iter()
            .any(|line| line.starts_with("NARRATIVE magic_applied kind=cast_spell "))
    );
}

#[tokio::test]
async fn cast_spell_with_zero_slots_left_is_cleanly_refused_with_zero_hp_change() {
    let (_dir, app) = app_with_party().await;

    // Drain both Level-1 spell slots on seat 1 (Cleric) and injure seat 3 (Bard) by 4 HP.
    for _ in 0..2 {
        apply_vitals(&app, CLERIC_HERO, VitalsChange::SpendSpellSlot { level: 1 })
            .await
            .expect("spend slot");
    }
    apply_vitals(&app, BARD_HERO, VitalsChange::Damage { amount: 4 })
        .await
        .expect("injure bard");
    let hp_before = hero_vitals(&app, BARD_HERO)
        .await
        .unwrap()
        .unwrap()
        .current_hp;

    let outcome = execute_narrative_magic_action(
        &app,
        &NarrativeMagicAction::CastSpell {
            caster_seat: 1,
            target_seat: Some(3),
            spell_id: "cure-wounds".to_owned(),
            slot_level: 1,
            as_ritual: false,
            healing_dice: None,
        },
    )
    .await;

    assert!(!outcome.applied);
    assert_eq!(outcome.refused_reason.as_deref(), Some("no_slot"));
    assert_eq!(outcome.slot_spent, None);
    assert_eq!(outcome.healed_amount, None);
    let hp_after = hero_vitals(&app, BARD_HERO)
        .await
        .unwrap()
        .unwrap()
        .current_hp;
    assert_eq!(
        hp_after, hp_before,
        "refused cast must not change target HP"
    );
    assert!(audit_lines(&app).iter().any(|line| {
        line.starts_with("NARRATIVE magic_refused kind=cast_spell ")
            && line.contains("reason=no_slot")
    }));
}

#[tokio::test]
async fn lay_on_hands_spends_exact_pool_points_and_restores_zero_hp_hero() {
    let (_dir, app) = app_with_party().await;

    // Drop seat 2 (Paladin, 11 HP) to 0/11 HP, and let a healthy caster? Wait: a 0 HP hero is
    // incapacitated and cannot act; test seat 2 (Paladin) healing seat 3 (Bard at 0/9), and also
    // verify seat 2 healing self from 1/11 -> 6/11 and healing an ally from 0 -> 5!
    // First test Cleric cannot use Lay on Hands.
    let no_feature = execute_narrative_magic_action(
        &app,
        &NarrativeMagicAction::UseLayOnHands {
            caster_seat: 1,
            target_seat: 2,
            amount: 3,
        },
    )
    .await;
    assert!(!no_feature.applied);
    assert_eq!(
        no_feature.refused_reason.as_deref(),
        Some("unknown_feature")
    );

    // Over-budget request is refused atomically without spending a single pool point.
    let too_much = execute_narrative_magic_action(
        &app,
        &NarrativeMagicAction::UseLayOnHands {
            caster_seat: 2,
            target_seat: 3,
            amount: 6,
        },
    )
    .await;
    assert!(!too_much.applied);
    assert_eq!(
        too_much.refused_reason.as_deref(),
        Some("insufficient_lay_on_hands")
    );
    let pool_after_refusal = collect_hero_magic_snapshot(&app, PALADIN_HERO)
        .await
        .unwrap()
        .features
        .into_iter()
        .find(|f| f.feature == LAY_ON_HANDS)
        .unwrap()
        .left;
    assert_eq!(pool_after_refusal, 5);

    // Drop seat 4 (Fighter, 12 HP) to 0/12 HP; seat 2 (Paladin) spends all 5 Lay on Hands points.
    apply_vitals(&app, FIGHTER_HERO, VitalsChange::Damage { amount: 12 })
        .await
        .expect("drop fighter to 0");
    let healed = execute_narrative_magic_action(
        &app,
        &NarrativeMagicAction::UseLayOnHands {
            caster_seat: 2,
            target_seat: 4,
            amount: 5,
        },
    )
    .await;
    assert!(healed.applied, "lay on hands should apply: {healed:?}");
    assert_eq!(healed.hp_before, Some(0));
    assert_eq!(healed.hp_after, Some(5));
    assert_eq!(healed.max_hp, Some(12));
    assert_eq!(healed.healed_amount, Some(5));
    assert_eq!(healed.roll_total, None);

    let paladin_snap = collect_hero_magic_snapshot(&app, PALADIN_HERO)
        .await
        .unwrap();
    let pool_left = paladin_snap
        .features
        .iter()
        .find(|f| f.feature == LAY_ON_HANDS)
        .unwrap()
        .left;
    assert_eq!(pool_left, 0);
    assert_eq!(
        hero_vitals(&app, FIGHTER_HERO)
            .await
            .unwrap()
            .unwrap()
            .current_hp,
        5
    );
}

#[tokio::test]
async fn resolve_phone_cast_healing_rolls_and_heals_without_double_spending_a_slot() {
    let (_dir, app) = app_with_party().await;

    // Simulate seat::routes having already spent 1 Level-1 slot on seat 1 (Cleric).
    apply_vitals(&app, CLERIC_HERO, VitalsChange::SpendSpellSlot { level: 1 })
        .await
        .expect("phone cast spent slot");
    apply_vitals(&app, PALADIN_HERO, VitalsChange::Damage { amount: 11 })
        .await
        .expect("drop paladin to 0/11");

    // Non-healing spell returns None without touching vitals or slots.
    let non_healing =
        resolve_phone_cast_healing(&app, 1, CLERIC_HERO, PALADIN_HERO, "bless", 1).await;
    assert!(non_healing.is_none());

    // Healing spell rolls 2d8 + WIS(+2) and heals without spending another slot.
    let outcome = resolve_phone_cast_healing(&app, 1, CLERIC_HERO, PALADIN_HERO, "cure-wounds", 1)
        .await
        .expect("cure-wounds resolves healing");
    assert!(outcome.applied, "{outcome:?}");
    assert_eq!(outcome.slot_spent, None, "must not spend a second slot");
    assert_eq!(outcome.hp_before, Some(0));
    assert_eq!(outcome.max_hp, Some(11));
    let roll_total = outcome.roll_total.expect("roll total");
    assert!((4..=18).contains(&roll_total));
    let expected_hp = u16::try_from(roll_total.min(11)).unwrap();
    assert_eq!(outcome.hp_after, Some(expected_hp));
    assert_eq!(outcome.healed_amount, Some(expected_hp));

    // Confirm slot count is STILL 1/2 (not 0/2).
    assert_eq!(
        hero_vitals(&app, CLERIC_HERO)
            .await
            .unwrap()
            .unwrap()
            .slots_left(1),
        1
    );
}

#[tokio::test]
async fn short_rest_and_long_rest_restore_features_hp_and_spell_slots() {
    let (_dir, app) = app_with_party().await;

    // Fighter uses Second Wind, then takes a Short Rest to recover 1 use (SRD 5.2.1 p. 47).
    apply_vitals(&app, FIGHTER_HERO, VitalsChange::Damage { amount: 6 })
        .await
        .expect("injure fighter");
    let wind =
        execute_narrative_magic_action(&app, &NarrativeMagicAction::UseSecondWind { seat: 4 })
            .await;
    assert!(wind.applied, "{wind:?}");
    let wind_roll = wind.roll_total.expect("second wind roll");
    assert!((2..=11).contains(&wind_roll), "1d10+1 must be 2..=11");
    let uses_after_wind = collect_hero_magic_snapshot(&app, FIGHTER_HERO)
        .await
        .unwrap()
        .features
        .into_iter()
        .find(|f| f.feature == SECOND_WIND)
        .unwrap()
        .left;
    assert_eq!(uses_after_wind, 1);

    let short =
        execute_narrative_magic_action(&app, &NarrativeMagicAction::ShortRest { seats: vec![4] })
            .await;
    assert!(short.applied);
    let uses_after_short = collect_hero_magic_snapshot(&app, FIGHTER_HERO)
        .await
        .unwrap()
        .features
        .into_iter()
        .find(|f| f.feature == SECOND_WIND)
        .unwrap()
        .left;
    assert_eq!(uses_after_short, 2);

    // Spend slots & HP on Cleric and Lay on Hands on Paladin, then Long Rest both seats.
    apply_vitals(&app, CLERIC_HERO, VitalsChange::Damage { amount: 5 })
        .await
        .expect("injure cleric");
    apply_vitals(&app, CLERIC_HERO, VitalsChange::SpendSpellSlot { level: 1 })
        .await
        .expect("spend cleric slot");
    apply_vitals(
        &app,
        PALADIN_HERO,
        VitalsChange::UseFeature {
            feature: LAY_ON_HANDS.to_owned(),
        },
    )
    .await
    .expect("spend 1 lay on hands");

    let long =
        execute_narrative_magic_action(&app, &NarrativeMagicAction::LongRest { seats: vec![1, 2] })
            .await;
    assert!(long.applied, "{long:?}");

    let cleric = collect_hero_magic_snapshot(&app, CLERIC_HERO)
        .await
        .unwrap();
    assert_eq!((cleric.current_hp, cleric.max_hp), (10, 10));
    assert_eq!(cleric.spell_slots[0].left, 2);
    let paladin = collect_hero_magic_snapshot(&app, PALADIN_HERO)
        .await
        .unwrap();
    assert_eq!(
        paladin
            .features
            .iter()
            .find(|f| f.feature == LAY_ON_HANDS)
            .unwrap()
            .left,
        5
    );
}

#[tokio::test]
async fn healing_potion_and_damage_enforce_inventory_and_vitals_rules() {
    let (_dir, app) = app_with_party().await;

    // Apply damage cleanly.
    let dmg = execute_narrative_magic_action(
        &app,
        &NarrativeMagicAction::ApplyDamage {
            target_seat: 3,
            amount: 5,
            reason: "goblin arrow".to_owned(),
        },
    )
    .await;
    assert!(dmg.applied);
    assert_eq!(
        (dmg.hp_before, dmg.hp_after, dmg.max_hp),
        (Some(9), Some(4), Some(9))
    );

    // Register seat 1's bag with 1 healing-potion; drinking consumes it and heals 2d4+2.
    let owner = sheet_id(CLERIC_HERO);
    let potion = InventoryItem {
        id: "healing-potion".to_owned(),
        name: "Potion of Healing".to_owned(),
        look: "a stoppered vial of ruby liquid".to_owned(),
        usage: ItemUse::Consumed,
        count: 1,
        price_cp: Some(5_000),
        coin: None,
    };
    let inv = Inventory::new(&owner, OwnerKind::Character, vec![potion]).expect("valid bag");
    app.world_book()
        .commit(WorldDelta::inventories(
            vec![(owner.clone(), None)],
            vec![inv],
        ))
        .expect("commit bag");

    let drank = execute_narrative_magic_action(
        &app,
        &NarrativeMagicAction::UseHealingPotion {
            actor_seat: 1,
            target_seat: 3,
        },
    )
    .await;
    assert!(drank.applied, "{drank:?}");
    let roll = drank.roll_total.expect("potion roll");
    assert!((4..=10).contains(&roll), "2d4+2 must be 4..=10, got {roll}");
    assert!(
        inventory_of(&app, &owner)
            .iter()
            .all(|item| item.id != "healing-potion" || item.count == 0)
    );

    // Attempting a second potion from the now-empty bag is cleanly refused.
    let empty_bag = execute_narrative_magic_action(
        &app,
        &NarrativeMagicAction::UseHealingPotion {
            actor_seat: 1,
            target_seat: 3,
        },
    )
    .await;
    assert!(!empty_bag.applied);
    assert_eq!(
        empty_bag.refused_reason.as_deref(),
        Some("no_healing_potion")
    );
}

#[test]
fn narrative_magic_action_schema_and_closed_enum_reject_unknown_fields() {
    let schema = narrative_magic_action_schema();
    let branches = schema["anyOf"].as_array().expect("anyOf array");
    assert_eq!(branches.len(), 7);
    for branch in branches {
        assert_eq!(branch["additionalProperties"], json!(false));
    }

    let valid: NarrativeMagicAction = serde_json::from_value(json!({
        "kind": "cast_spell",
        "caster_seat": 1,
        "target_seat": 3,
        "spell_id": "cure-wounds",
        "slot_level": 1,
        "as_ritual": false,
        "healing_dice": null
    }))
    .expect("parses valid CastSpell");
    assert_eq!(valid.kind_key(), "cast_spell");

    let unknown_field = serde_json::from_value::<NarrativeMagicAction>(json!({
        "kind": "use_second_wind",
        "seat": 4,
        "bonus": 99
    }));
    assert!(
        unknown_field.is_err(),
        "deny_unknown_fields must reject extras"
    );
}

//! Integration and unit tests for the tabletop-to-battle bridge, bidirectional hero sync,
//! bag/vitals delta conversion, and the 5-wave Ashen Crown gauntlet.

use std::collections::BTreeMap;
use std::path::PathBuf;

use df_battle_script::HeroBattleState;
use df_narrative::{GauntletWave, StoryGenre};
use df_rules::hero::{HeroVitals, SpellSlots};
use df_rules::roll::DieSize;

use crate::persona::story::check_story_coherence;
use crate::world::inventory::{BagLine, BagView, InventoryItem, ItemUse};

use super::{
    TabletopHeroSync, apply_battle_state_to_tabletop, ashen_crown_gauntlet, extract_bag_resources,
    hero_state_from_tabletop, inventory_consumptions_from_battle, run_ashen_crown_gauntlet,
    run_gauntlet_wave, run_gauntlet_wave_synced, vitals_changes_from_battle,
};

fn battle_assets_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
        .join("battle")
}

#[test]
fn ashen_crown_gauntlet_story_passes_v2_coherence() {
    let (story, waves) = ashen_crown_gauntlet();
    assert_eq!(waves.len(), 5);
    assert_eq!(story.genre, StoryGenre::Quest);
    assert_eq!(story.encounters.len(), 5);
    assert_eq!(story.surprises.len(), 3);
    assert_eq!(story.bonds.len(), 4);
    check_story_coherence(&story).expect("gauntlet story must pass v2 coherence");
}

#[test]
fn runs_full_brutal_5_wave_level_20_gauntlet_with_narrative_integration() {
    let report = run_ashen_crown_gauntlet(&battle_assets_root(), 20261208)
        .expect("gauntlet run completes without Lua or coherence errors");

    assert!(
        report.summary.waves_attempted >= 1,
        "at least wave 1 must run"
    );
    assert!(
        report.summary.total_rounds >= 3,
        "gauntlet should span multiple tactical rounds, got {}",
        report.summary.total_rounds
    );
    assert!(
        report.summary.kills > 0,
        "combatants should fall in a brutal gauntlet"
    );
    assert!(
        report.story.steering.tension > 0,
        "narrative steering tension must rise during combat"
    );
    assert!(
        !report.story.steering.triggered_encounters.is_empty(),
        "gauntlet waves must mark encounters triggered in Story::steering"
    );
    assert!(
        !report.chronicle.is_empty(),
        "gauntlet must record a narrative chronicle"
    );
}

#[test]
fn bell_before_dusk_climax_battle_runs_cleanly_as_tech_demo() {
    let mut story = crate::persona::story::shipped_sampler();
    let enc = story
        .encounters
        .iter()
        .find(|e| e.id == "enc_gate_dusk_tide")
        .expect("climax encounter enc_gate_dusk_tide must exist");
    assert_eq!(enc.where_id, "gate");
    let preset = enc
        .battle_preset
        .clone()
        .expect("climax encounter must declare battle_preset");
    assert_eq!(preset, "bell_before_dusk_gate");

    let wave = GauntletWave {
        wave_index: 0,
        scene_id: "gate".to_owned(),
        preset_id: preset.clone(),
        title: "The Dusk Tide at the River Gate".to_owned(),
        opening_beat: "The river turns early as the moon-bell stays silent.".to_owned(),
        boss_name: "River-Tide Warden".to_owned(),
        boss_taunt: "The dusk tide claims the river gate!".to_owned(),
        mid_fight_twist_round: Some(2),
        mid_fight_surprise_id: Some("surp_dusk_surge".to_owned()),
        victory_beat: "The river gate holds and the moon-bell answers.".to_owned(),
        defeat_beat: "The dusk tide breaches the river gate.".to_owned(),
        short_rest_after: false,
    };
    let result = run_gauntlet_wave(&battle_assets_root(), 20261208, &wave, &mut story)
        .expect("bell_before_dusk_gate battle runs cleanly");
    assert!(result.rounds >= 1, "battle should last at least 1 round");
    assert!(
        story.steering.triggered_encounters.contains(&preset),
        "battle must mark bell_before_dusk_gate triggered in Story::steering"
    );
}

#[test]
fn bidirectional_tabletop_battle_hero_sync_preserves_all_srd_resources() {
    let mut ammo = BTreeMap::new();
    ammo.insert("arrow".to_owned(), 18);
    let mut materials = BTreeMap::new();
    materials.insert("diamonds".to_owned(), 300);

    let before = TabletopHeroSync {
        hero_id: "hero-1".to_owned(),
        vitals: HeroVitals {
            max_hp: 45,
            current_hp: 32,
            temp_hp: 6,
            hit_die: DieSize::D8,
            hit_dice_max: 5,
            hit_dice_left: 5,
            constitution: 2,
            features: Vec::new(),
            spell_slots: vec![
                SpellSlots {
                    level: 1,
                    left: 3,
                    maximum: 4,
                },
                SpellSlots {
                    level: 2,
                    left: 2,
                    maximum: 3,
                },
            ],
            recovery_levels: 0,
            pact_magic: false,
            concentrating_on: Some("bless".to_owned()),
            exhaustion: 1,
            conditions: Vec::new(),
            last_long_rest_game_secs: None,
        },
        ammunition: ammo,
        material_components: Some(materials),
    };

    let into_battle = hero_state_from_tabletop(&before);
    assert_eq!(into_battle.hp, 32);
    assert_eq!(into_battle.max_hp, 45);
    assert_eq!(into_battle.temp_hp, 6);
    assert_eq!(into_battle.spell_slots.get(&1), Some(&3));
    assert_eq!(into_battle.spell_slots.get(&2), Some(&2));
    assert_eq!(into_battle.ammunition.get("arrow"), Some(&18));
    assert_eq!(into_battle.exhaustion, 1);
    assert_eq!(into_battle.concentration.as_deref(), Some("bless"));

    // Simulate combat expenditure: took damage, spent a level-1 slot, fired 5 arrows, gained
    // 1 Exhaustion level, broke Concentration, and consumed Revivify's 300gp diamonds.
    let mut post_battle = into_battle;
    post_battle.hp = 19;
    post_battle.temp_hp = 0;
    post_battle.spell_slots.insert(1, 2);
    post_battle.ammunition.insert("arrow".to_owned(), 13);
    post_battle.exhaustion = 2;
    post_battle.concentration = None;
    post_battle.material_components = Some(BTreeMap::new());

    let after = apply_battle_state_to_tabletop(&before, &post_battle);
    assert_eq!(after.vitals.current_hp, 19);
    assert_eq!(after.vitals.temp_hp, 0);
    assert_eq!(after.vitals.spell_slots[0].left, 2);
    assert_eq!(after.vitals.spell_slots[1].left, 2);
    assert_eq!(after.ammunition.get("arrow"), Some(&13));
    assert_eq!(after.vitals.exhaustion, 2);
    assert_eq!(after.vitals.concentrating_on, None);
    assert_eq!(after.material_components, Some(BTreeMap::new()));
}

#[test]
fn synced_wave_runner_extracts_live_post_battle_hero_states() {
    let (mut story, waves) = ashen_crown_gauntlet();
    let synced =
        run_gauntlet_wave_synced(&battle_assets_root(), 20261208, &waves[0], &mut story, &[])
            .expect("synced wave runs cleanly");
    assert!(
        !synced.hero_states_after.is_empty(),
        "synced wave must extract post-battle hero states"
    );
    assert!(
        synced.hero_states_after.iter().all(|h| h.max_hp > 0),
        "every extracted hero must report max_hp > 0"
    );
}

#[test]
fn vitals_changes_and_bag_deltas_round_trip_hp_slots_ammo_exhaustion_and_materials() {
    let before = HeroVitals {
        max_hp: 40,
        current_hp: 30,
        temp_hp: 5,
        hit_die: DieSize::D8,
        hit_dice_max: 5,
        hit_dice_left: 5,
        constitution: 2,
        features: Vec::new(),
        spell_slots: vec![
            SpellSlots {
                level: 1,
                left: 3,
                maximum: 4,
            },
            SpellSlots {
                level: 2,
                left: 2,
                maximum: 2,
            },
        ],
        recovery_levels: 0,
        pact_magic: false,
        concentrating_on: Some("bless".to_owned()),
        exhaustion: 1,
        conditions: Vec::new(),
        last_long_rest_game_secs: None,
    };

    let mut after_slots = BTreeMap::new();
    after_slots.insert(1, 1);
    after_slots.insert(2, 1);
    let mut after_ammo = BTreeMap::new();
    after_ammo.insert("arrow".to_owned(), 14);
    let after_state = HeroBattleState {
        hero_id: "hero-3".to_owned(),
        hp: 18,
        max_hp: 40,
        temp_hp: 4,
        spell_slots: after_slots,
        pact_slots_left: None,
        ammunition: after_ammo,
        exhaustion: 2,
        concentration: None,
        material_components: Some(BTreeMap::new()),
    };

    let changes = vitals_changes_from_battle(&before, &after_state);
    let applied = changes
        .iter()
        .try_fold(before.clone(), |v, c| v.apply(c))
        .expect("all vitals changes apply cleanly");
    assert_eq!(applied.current_hp, 18);
    assert_eq!(applied.temp_hp, 4);
    assert_eq!(applied.spell_slots[0].left, 1);
    assert_eq!(applied.spell_slots[1].left, 1);
    assert_eq!(applied.exhaustion, 2);
    assert_eq!(applied.concentrating_on, None);

    // Bag extraction combines stowed + loose arrows and extracts priced diamonds (300 gp).
    let bag = BagView {
        owner: "hero-3".to_owned(),
        lines: vec![
            BagLine {
                item: "arrows".to_owned(),
                name: "Arrows".to_owned(),
                count: 15,
                unit_weight: None,
                weight: None,
                container: Some("quiver".to_owned()),
            },
            BagLine {
                item: "arrows".to_owned(),
                name: "Arrows".to_owned(),
                count: 5,
                unit_weight: None,
                weight: None,
                container: None,
            },
            BagLine {
                item: "diamonds-300gp".to_owned(),
                name: "Diamonds (300 gp)".to_owned(),
                count: 1,
                unit_weight: None,
                weight: None,
                container: None,
            },
        ],
        containers: Vec::new(),
        coins: Vec::new(),
        coins_cp: 0,
        weight: df_rules::srd_equipment_prices::Weight::ZERO,
        unweighed: Vec::new(),
        capacity: None,
    };
    let inv_items = vec![InventoryItem {
        id: "diamonds-300gp".to_owned(),
        name: "Diamonds (300 gp)".to_owned(),
        look: "300 gp diamonds".to_owned(),
        usage: ItemUse::Consumed,
        count: 1,
        price_cp: Some(30_000),
        coin: None,
    }];
    let bag_res = extract_bag_resources(&bag, &inv_items);
    assert_eq!(bag_res.ammunition.get("arrow"), Some(&20));
    assert_eq!(bag_res.material_components.get("diamonds"), Some(&300));

    let consumptions = inventory_consumptions_from_battle(&bag_res, &after_state);
    assert!(
        consumptions.contains(&("arrows".to_owned(), 6)),
        "expected 6 arrows consumed, got {consumptions:?}"
    );
    assert!(
        consumptions.contains(&("diamonds-300gp".to_owned(), 1)),
        "expected 1x 300gp diamond pack consumed, got {consumptions:?}"
    );
}

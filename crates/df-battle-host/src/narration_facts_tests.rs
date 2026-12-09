//! The DM's richer facts: the place by level, numbered names, looks from the rules data, attack
//! detail with height, a hero's notable turn, and the pace and memory of the lines said.
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use df_battle_script::{BattleSnapshot, FeedEvent};

use crate::narration_facts::{
    FactsContext, Heights, INSTRUCTIONS, LINE_GAP, LineMemory, RECENT_LINES, TurnKind, enrich,
    event_detail, look_of, named_creatures, notable_turn, read_scenes,
};

fn hero_stats() -> Value {
    json!({
        "source": "hero", "class": "ranger", "subclass": "hunter", "level": 3,
        "species": "elf", "name": "Wren", "size": "medium", "armor": "light", "shield": false,
        "attacks": [
            { "id": "longbow", "name": "Longbow", "weapon": "longbow" },
            { "id": "unarmed_strike", "name": "Unarmed Strike" },
        ],
    })
}

fn goblin_stats() -> Value {
    json!({
        "source": "monster", "ref": "goblin", "name": "Goblin", "size": "small",
        "creature_type": "fey", "cr": 0.25, "armor": "light",
        "attacks": [{ "id": "scimitar", "name": "Scimitar", "weapon": "scimitar" }],
    })
}

fn snapshot(feed: Value) -> BattleSnapshot {
    let creature = |id: &str, name: &str, side: &str, max: i64, stats: Value| {
        json!({
            "entity": format!("{id}v1"),
            "components": {
                "Combatant": { "id": id, "name": name, "side": side, "kind": "x", "level": 1,
                    "size": "medium" },
                "Position": { "col": 1, "row": 1 },
                "Health": { "hp": max, "max": max, "temp": 0 },
                "Stats": stats,
            }
        })
    };
    serde_json::from_value(json!({
        "grid": { "cols": 4, "rows": 4, "blocked": [] },
        "combatants": [
            creature("hero-1", "Wren", "heroes", 12, hero_stats()),
            creature("goblin-1", "Goblin", "enemies", 7, goblin_stats()),
            creature("goblin-2", "Goblin", "enemies", 7, goblin_stats()),
            creature("ogre-1", "Ogre", "enemies", 59, goblin_stats()),
        ],
        "turn": { "round": 1 },
        "state": null,
        "feed": feed,
        "reload": { "count": 0, "error": null },
        "script_error": null,
    }))
    .expect("a snapshot")
}

fn event(seq: u64, name: &str, payload: Value) -> FeedEvent {
    FeedEvent {
        seq,
        name: name.to_owned(),
        payload,
    }
}

fn moved(seq: u64, who: &str, height: f64, climb_ft: Option<f64>) -> FeedEvent {
    let mut step = json!({ "col": 2, "row": 2, "height": height });
    if let Some(climb_ft) = climb_ft {
        step["climb_ft"] = json!(climb_ft);
    }
    event(
        seq,
        "move",
        json!({ "who": who, "from": { "col": 1, "row": 1 }, "path": [step] }),
    )
}

fn shot(seq: u64, attacker: &str, target: &str, hit: bool) -> FeedEvent {
    event(
        seq,
        "attack_roll",
        json!({ "attacker": attacker, "target": target, "name": "Longbow", "mode": "ranged",
            "cover": "half", "distance": 30, "hit": hit }),
    )
}

#[test]
fn every_level_in_the_battle_assets_has_a_place_to_narrate() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle");
    let scenes = read_scenes(&assets).expect("the scene descriptions read");
    for level in ["34eb266d", "58d333ae", "942c5f7e", "fb3b5ed5", "b0ff3cb9"] {
        let scene = scenes.scene_facts(level).expect("each level has its place");
        let description = scene["description"].as_str().expect("a description");
        assert!(
            !description.is_empty() && description.split_whitespace().count() <= 30,
            "{level}: a short description"
        );
    }
    assert!(scenes.scene_facts("no-such-level").is_none());
}

#[test]
fn shared_names_are_numbered_and_looks_come_from_the_rules_data() {
    let snapshot = snapshot(json!([]));
    let names: Vec<String> = named_creatures(&snapshot)
        .into_iter()
        .map(|creature| creature.name)
        .collect();
    assert_eq!(names, ["Wren", "Goblin 1", "Goblin 2", "Ogre"]);
    let hero = look_of(&snapshot.combatants[0]).expect("a hero's look");
    assert_eq!(
        hero,
        json!({ "species": "elf", "class": "ranger", "subclass": "hunter", "level": 3,
            "armor": "light", "shield": false, "weapons": ["Longbow"] })
    );
    let goblin = look_of(&snapshot.combatants[1]).expect("a monster's look");
    assert_eq!(goblin["kind"], "Goblin");
    assert_eq!(goblin["size"], "small");
    assert_eq!(goblin["creature_type"], "fey");
    assert_eq!(goblin["weapons"], json!(["Scimitar"]));
}

#[test]
fn an_attack_s_detail_names_its_weapon_cover_and_height() {
    let mut heights = Heights::default();
    let climbed = moved(1, "hero-1", 3.0, Some(10.0));
    let below = moved(2, "goblin-1", 0.2, None);
    heights.note(&[&climbed, &below]);
    let detail = event_detail(&shot(3, "hero-1", "goblin-1", true), &heights).expect("detail");
    assert_eq!(detail["weapon_or_spell"], "Longbow");
    assert_eq!(detail["mode"], "ranged");
    assert_eq!(detail["cover"], "half");
    assert_eq!(detail["elevation"], "from_above");
    let level = event_detail(&shot(4, "goblin-1", "goblin-2", true), &heights).expect("detail");
    assert_eq!(
        level["elevation"],
        Value::Null,
        "an unknown height says nothing"
    );
    assert!(event_detail(&event(5, "turn_start", json!({})), &heights).is_none());
}

#[test]
fn a_hero_s_most_telling_turn_is_found_and_ordinary_misses_are_not() {
    let snapshot = snapshot(json!([]));
    let creatures = named_creatures(&snapshot);
    let grazed = shot(1, "hero-1", "goblin-1", false);
    assert!(
        notable_turn(&[&grazed], &creatures).is_none(),
        "missing a weaker foe is not notable"
    );
    let against_ogre = shot(2, "hero-1", "ogre-1", false);
    let miss = notable_turn(&[&grazed, &against_ogre], &creatures).expect("a dangerous miss");
    assert_eq!(miss.kind, TurnKind::Miss);
    assert_eq!(miss.target.as_deref(), Some("ogre-1"));
    let climb = moved(3, "hero-1", 3.0, Some(10.0));
    let cast = event(
        4,
        "spell_cast",
        json!({ "caster": "hero-1", "spell": "hunters_mark", "name": "Hunter's Mark" }),
    );
    let turn = notable_turn(&[&against_ogre, &climb, &cast], &creatures).expect("a spell");
    assert_eq!(turn.kind, TurnKind::Spell);
    assert_eq!(turn.with.as_deref(), Some("Hunter's Mark"));
    let goblin_cast = event(
        5,
        "spell_cast",
        json!({ "caster": "goblin-1", "spell": "x", "name": "X" }),
    );
    assert!(
        notable_turn(&[&goblin_cast], &creatures).is_none(),
        "only heroes' turns"
    );
}

#[test]
fn lines_keep_a_gap_remember_the_last_three_and_turns_wait_for_quiet() {
    let start = Instant::now();
    let mut memory = LineMemory::default();
    assert!(memory.ready(start));
    memory.said("one", start);
    assert!(!memory.ready(start + LINE_GAP - Duration::from_millis(1)));
    assert!(memory.ready(start + LINE_GAP));
    for line in ["two", "three", "four"] {
        memory.said(line, start);
    }
    assert_eq!(memory.recent().len(), RECENT_LINES);
    assert_eq!(memory.recent(), ["two", "three", "four"]);
    memory.tick(true);
    assert!(!memory.turn_allowed());
    memory.tick(false);
    assert!(!memory.turn_allowed());
    memory.tick(false);
    assert!(memory.turn_allowed(), "two quiet ticks");
    memory.clear();
    assert!(memory.recent().is_empty());
}

#[test]
fn the_facts_gain_the_place_looks_detail_turn_and_recent_lines() {
    let snapshot = snapshot(json!([]));
    let creatures = named_creatures(&snapshot);
    let against_ogre = shot(1, "hero-1", "ogre-1", false);
    let turn = notable_turn(&[&against_ogre], &creatures).expect("a dangerous miss");
    let mut memory = LineMemory::default();
    memory.said("Dust rises from the broken stones.", Instant::now());
    let heights = Heights::default();
    let mut facts = json!({
        "moment": "turn",
        "events": [{ "kind": "attack_roll", "says": "Wren misses Ogre" }],
        "creatures": [{ "id": "hero-1", "name": "Wren" }, { "id": "ogre-1", "name": "Ogre" }],
    });
    let context = FactsContext {
        scene: Some(json!({ "title": "The Barn", "description": "Straw and beams." })),
        memory: &memory,
        heights: &heights,
        turn: Some(&turn),
    };
    enrich(&mut facts, &snapshot, &[&against_ogre], &context);
    assert_eq!(facts["scene"]["title"], "The Barn");
    assert_eq!(facts["creatures"][0]["look"]["class"], "ranger");
    assert_eq!(facts["creatures"][1]["look"]["kind"], "Goblin");
    assert_eq!(facts["events"][0]["detail"]["weapon_or_spell"], "Longbow");
    assert_eq!(facts["turn"]["action"], "miss_against_a_dangerous_foe");
    assert_eq!(
        facts["recent_lines"],
        json!(["Dust rises from the broken stones."])
    );
    for asked in [
        "battle_start",
        "turn",
        "recent_lines",
        "Goblin 2",
        "twenty words",
    ] {
        assert!(
            INSTRUCTIONS.contains(asked),
            "the instructions ask for {asked}"
        );
    }
}

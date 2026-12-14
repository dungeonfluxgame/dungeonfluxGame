use serde_json::json;

use df_battle_script::BattleSnapshot;
use df_battlefield::wire::{CoverView, CueKind, CueView, GridSource, GridView, ShotView, Side};

use crate::sight_tests::voxel_floor;
use crate::view::{ViewContext, battle_view, inspect_view};

fn grid() -> GridView {
    GridView {
        cols: 6,
        rows: 4,
        square_m: 1.524,
        origin_m: [0.0, 0.0, 0.0],
        heights: vec![Some(0.0); 24],
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm: Vec::new(),
    }
}

fn context() -> ViewContext<'static> {
    ViewContext {
        level: "aaaaaaaa",
        grid: grid(),
        floor: None,
        paused: false,
        tick_ms: 1200,
        scene: None,
        scene_problems: Vec::new(),
        data_failures: Vec::new(),
    }
}

fn combatant(
    entity: &str,
    id: &str,
    name: &str,
    side: &str,
    square: (u16, u16),
    hp: i64,
) -> serde_json::Value {
    json!({
        "entity": entity,
        "components": {
            "Combatant": { "id": id, "name": name, "side": side, "kind": "x", "level": 1,
                "size": "medium" },
            "Position": { "col": square.0, "row": square.1 },
            "Health": { "hp": hp, "max": 10, "temp": 0 },
            "Conditions": {},
            "DeathSaves": { "successes": 1, "failures": 2, "stable": false },
        }
    })
}

fn snapshot(feed: serde_json::Value) -> BattleSnapshot {
    serde_json::from_value(json!({
        "grid": { "cols": 6, "rows": 4, "blocked": [] },
        "combatants": [
            combatant("1v1", "hero", "Brannoch", "heroes", (0, 1), 0),
            combatant("2v1", "goblin_1", "Goblin", "enemies", (5, 1), 7),
            combatant("3v1", "goblin_2", "Goblin", "enemies", (5, 2), 10),
            { "entity": "4v1", "components": {
                "Combatant": { "id": "ghost", "name": "Ghost", "side": "enemies" } } },
        ],
        "turn": { "round": 2, "order": ["hero", "goblin_1", "goblin_2"], "index": 2,
            "active": "goblin_1" },
        "state": { "phase": "running" },
        "feed": feed,
        "reload": { "count": 3, "error": "rules/attack.lua:12: oops" },
        "script_error": null,
    }))
    .expect("a snapshot")
}

#[test]
fn combatants_turn_and_state_come_from_the_ecs_components() {
    let view = battle_view(&snapshot(json!([])), context());
    assert_eq!(view.round, 2);
    assert_eq!(view.active.as_deref(), Some("goblin_1"));
    assert_eq!(view.initiative, ["hero", "goblin_1", "goblin_2"]);
    assert_eq!(view.phase, "running");
    let names: Vec<&str> = view.combatants.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Brannoch", "Goblin 1", "Goblin 2"]);
    let hero = &view.combatants[0];
    assert_eq!(
        (hero.side, hero.col, hero.row, hero.hit_points),
        (Side::Heroes, 0, 1, 0)
    );
    assert_eq!(
        hero.death_saves,
        Some((1, 2)),
        "a hero at 0 HP shows its death saves"
    );
    assert_eq!(view.combatants[1].death_saves, None);
    assert_eq!(view.unreadable, ["4v1: no Position"]);
    assert_eq!(view.reload.count, 3);
    assert_eq!(
        view.reload.error.as_deref(),
        Some("rules/attack.lua:12: oops")
    );
    assert_eq!(view.tick_ms, 1200);
}

#[test]
fn a_combatant_the_rules_publish_as_bloodied_is_listed_bloodied_and_no_other() {
    // The rules decide Bloodied (`rules/state.lua` `bloodied`, tested there) and publish it in
    // `Derived`; the host only copies it.
    let published = |entity: &str, id: &str, hp: i64, bloodied: Option<bool>| {
        let mut combatant = combatant(entity, id, id, "enemies", (5, 1), hp);
        if let Some(bloodied) = bloodied {
            combatant["components"]["Derived"] = json!({ "ac": 12, "bloodied": bloodied });
        }
        combatant
    };
    let snapshot: BattleSnapshot = serde_json::from_value(json!({
        "grid": { "cols": 6, "rows": 4, "blocked": [] },
        "combatants": [
            published("1v1", "down", 0, Some(false)),
            published("2v1", "hurt", 5, Some(true)),
            published("3v1", "fine", 6, Some(false)),
            published("4v1", "unpublished", 5, None),
        ],
        "state": { "phase": "running" },
        "feed": [],
        "reload": { "count": 0, "error": null },
        "script_error": null,
    }))
    .expect("a snapshot");
    let view = battle_view(&snapshot, context());
    let listed: Vec<bool> = view
        .combatants
        .iter()
        .map(|c| c.conditions.iter().any(|key| key == "bloodied"))
        .collect();
    assert_eq!(listed, [false, true, false, false]);
}

#[test]
fn feed_events_read_as_lines_with_names() {
    let feed = json!([
        { "seq": 1, "name": "attack_roll", "payload": {
            "attacker": "hero", "target": "goblin_1", "name": "Greatsword", "faces": [7, 15],
            "kept": 15, "roll_mode": "advantage", "bonus": 5, "total": 20, "ac": 15,
            "hit": true, "critical": false } },
        { "seq": 2, "name": "damage", "payload": {
            "target": "goblin_1", "source": "hero", "critical": false, "total": 3, "hp_before": 10,
            "hp_after": 7, "parts": [ { "type": "slashing", "dice": "2d6", "faces": [4, 2],
            "bonus": 0, "total": 6,
            "taken": 3, "defense": "resistance" } ] } },
        { "seq": 3, "name": "move", "payload": {
            "who": "goblin_2", "from": { "col": 5, "row": 2 }, "to": { "col": 4, "row": 2 },
            "cost_ft": 5,
            "path": [ { "col": 4, "row": 2, "cost": 5 } ] } },
        { "seq": 4, "name": "death_save", "payload": {
            "who": "hero", "kept": 4, "result": "failure", "successes": 1, "failures": 2 } },
        { "seq": 5, "name": "lucky_reroll", "payload": { "who": "hero", "total": 17 } },
    ]);
    let view = battle_view(&snapshot(feed), context());
    let lines: Vec<&str> = view.feed.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        lines,
        [
            "Brannoch attacks Goblin 1 with Greatsword: d20 [7, 15] (advantage) kept 15 +5 = 20 \
             vs AC 15 - hit",
            "Goblin 1 takes 3: 2d6 [4, 2] = 6 slashing -> 3 (resistance) - HP 10 -> 7",
            "Goblin 2 moves 5 ft",
            "Brannoch death save: d20 4 - failure (1 successes, 2 failures)",
            "Brannoch: Lucky Reroll",
        ]
    );
    assert_eq!(view.feed[0].kind, "attack_roll");
    assert_eq!(
        (
            view.feed[0].actor.as_deref(),
            view.feed[0].target.as_deref()
        ),
        (Some("hero"), Some("goblin_1"))
    );
    assert_eq!(
        view.feed[1].actor.as_deref(),
        Some("hero"),
        "damage is by its source"
    );
    assert_eq!(view.feed[2].actor.as_deref(), Some("goblin_2"));
    assert_eq!(view.feed[2].path, [[4, 2]]);
    assert!(view.feed[0].path.is_empty());
}

#[test]
fn spells_heals_reactions_and_turns_read_as_words() {
    let feed = json!([
        { "seq": 1, "name": "round_start", "payload": { "round": 2 } },
        { "seq": 2, "name": "turn_start", "payload": {
            "who": "hero", "round": 2, "turn_count": 1 } },
        { "seq": 3, "name": "spell_cast", "payload": {
            "caster": "hero", "spell": "cure_wounds", "name": "Cure Wounds", "level": 1,
            "cast": "action",
            "targets": ["hero"], "slots_left": 0 } },
        { "seq": 4, "name": "healed", "payload": {
            "who": "hero", "source": "hero", "amount": 7, "spell": "Cure Wounds", "faces": [4, 2],
            "modifier": 1, "disciple_of_life": 0, "hp_before": 2, "hp_after": 9 } },
        { "seq": 5, "name": "reaction_offer", "payload": {
            "reactor": "goblin_2", "reaction": "opportunity", "mover": "hero" } },
        { "seq": 6, "name": "opportunity_attack", "payload": {
            "reactor": "goblin_2", "target": "hero", "attack": "scimitar" } },
        { "seq": 7, "name": "savage_attacker", "payload": {
            "who": "hero", "first": [6], "second": [3], "kept": "first" } },
        { "seq": 8, "name": "turn_end", "payload": { "who": "hero", "turn_count": 1 } },
        { "seq": 9, "name": "spell_cast", "payload": {
            "caster": "goblin_1", "name": "Sacred Flame", "level": 0, "targets": ["hero"] } },
    ]);
    let view = battle_view(&snapshot(feed), context());
    let lines: Vec<&str> = view.feed.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        lines,
        [
            "\u{2014} Round 2 \u{2014}",
            "Brannoch's turn",
            "Brannoch casts Cure Wounds (level 1 slot, 0 left) on Brannoch",
            "Brannoch regains 7 HP (Cure Wounds): [4, 2] +1 - HP 2 -> 9",
            "Goblin 2 can make an opportunity attack on Brannoch",
            "Goblin 2 makes an opportunity attack on Brannoch",
            "Brannoch Savage Attacker: rolled [6] and [3], kept 6",
            "Goblin 1 casts Sacred Flame (cantrip) on Brannoch",
        ],
        "turn ends are left out"
    );
}

#[test]
fn a_large_cast_keeps_its_origin_and_targets_when_the_next_turn_starts() {
    let mut feed = vec![
        json!({"seq":1, "name":"turn_start", "payload":{"who":"hero"}}),
        json!({"seq":2, "name":"spell_cast", "payload":{
            "caster":"hero", "spell":"fireball", "name":"Fireball",
            "targets":["goblin_1", "goblin_2"], "covers":{"goblin_2":"half"}
        }}),
    ];
    for seq in 3..22 {
        feed.push(json!({"seq":seq, "name":"saving_throw", "payload":{"who":"goblin_1"}}));
    }
    feed.push(json!({"seq":22, "name":"turn_start", "payload":{"who":"goblin_1"}}));
    let view = battle_view(&snapshot(json!(feed)), context());
    assert_eq!(view.feed[1].kind, "spell_cast");
    assert_eq!(view.feed[1].shots.len(), 2);
    assert_eq!(
        view.feed[1].shots[1].cover,
        df_battlefield::wire::CoverView::Half
    );
    assert_eq!(view.feed.last().unwrap().seq, 22);
}

#[test]
fn only_the_newest_feed_lines_are_sent() {
    let feed: Vec<serde_json::Value> = (1..=30)
        .map(|seq| json!({ "seq": seq, "name": "tick", "payload": {} }))
        .collect();
    let view = battle_view(&snapshot(json!(feed)), context());
    assert_eq!(view.feed.len(), crate::limits::FEED_LINES);
    assert_eq!(view.feed.last().map(|line| line.seq), Some(30));
}

#[test]
fn a_battle_before_its_rules_start_has_no_turn_and_shows_the_script_error() {
    let snapshot: BattleSnapshot = serde_json::from_value(json!({
        "grid": { "cols": 6, "rows": 4, "blocked": [] },
        "combatants": [],
        "turn": null,
        "state": null,
        "feed": [],
        "reload": { "count": 0, "error": null },
        "script_error": "module 'rules' not found",
    }))
    .expect("a snapshot");
    let view = battle_view(&snapshot, context());
    assert_eq!(
        (view.phase.as_str(), view.round, view.active),
        ("starting", 0, None)
    );
    assert_eq!(
        view.script_error.as_deref(),
        Some("module 'rules' not found")
    );
}

#[test]
fn attacks_and_spells_carry_their_lines_of_fire_and_areas() {
    let feed = json!([
        { "seq": 1, "name": "attack_roll", "payload": {
            "attacker": "hero", "target": "goblin_1", "name": "Longbow", "cover": "half",
            "hit": true, "critical": true } },
        { "seq": 2, "name": "spell_cast", "payload": {
            "caster": "hero", "name": "Bless", "level": 1, "targets": ["hero", "goblin_1"],
            "covers": { "goblin_1": "total" } } },
        { "seq": 4, "name": "spell_cast", "payload": {
            "caster": "hero", "name": "Guiding Bolt", "level": 1, "targets": ["goblin_1"] } },
        { "seq": 5, "name": "attack_roll", "payload": {
            "attacker": "hero", "target": "goblin_1", "name": "Guiding Bolt", "cover": "none" } },
        { "seq": 6, "name": "spell_cast", "payload": {
            "caster": "hero", "name": "Burning Hands", "level": 1, "targets": [],
            "damage_type": "fire", "area": { "shape": "cone", "size_ft": 15,
            "origin": { "col": 0, "row": 1, "h": 1.2 },
            "squares": [ { "col": 1, "row": 1 }, { "col": 2, "row": 0 },
                { "col": -1, "row": 0 } ] } } },
    ]);
    let view = battle_view(&snapshot(feed), context());
    let shot = |target: &str, cover, hit, critical| ShotView {
        target: target.to_owned(),
        cover,
        hit,
        critical,
    };
    assert_eq!(
        view.feed[0].shots,
        [shot("goblin_1", CoverView::Half, Some(true), true)],
        "an attack's cover and hit are the rules'"
    );
    assert_eq!(
        view.feed[1].shots,
        [shot("goblin_1", CoverView::Total, None, false)],
        "a spell's cover is the rules', and its caster is no target of a line"
    );
    assert!(
        view.feed[2].shots.is_empty(),
        "a spell attack's line is its attack roll's"
    );
    assert_eq!(
        view.feed[3].shots,
        [shot("goblin_1", CoverView::None, Some(false), false)],
        "an attack roll without a hit missed"
    );
    let area = view.feed[4].area.as_ref().expect("an area");
    assert_eq!(
        (area.shape.as_str(), area.origin, area.size_ft),
        ("cone", [0, 1], 15)
    );
    assert_eq!(area.origin_h_m, 1.2);
    assert_eq!(
        area.squares,
        [[1, 1], [2, 0]],
        "a square off the grid is left out"
    );
    assert_eq!(area.damage_type.as_deref(), Some("fire"));
    assert!(view.feed[4].shots.is_empty());
    assert!(view.feed[0].area.is_none());
}

#[test]
fn an_inspected_square_reads_its_height_cover_and_distance_from_the_active_combatant() {
    let floor = voxel_floor(6, |_| false);
    let seen = inspect_view(&snapshot(json!([])), &floor, 2, 0);
    assert_eq!((seen.col, seen.row, seen.open), (2, 0, true));
    assert_eq!(seen.height_m, Some(0.0));
    assert_eq!(seen.from.as_deref(), Some("goblin_1"));
    assert_eq!(seen.cover, Some(CoverView::None));
    assert_eq!(seen.distance_ft, Some(15), "goblin_1 stands on (5, 1)");
    let off = inspect_view(&snapshot(json!([])), &floor, 30, 30);
    assert_eq!((off.open, off.height_m, off.cover), (false, None, None));
}

#[test]
fn a_data_file_that_failed_reads_as_a_line_and_stands_until_a_clean_reload_or_restart() {
    use crate::feed::SliceFailures;
    let failed = json!({ "seq": 1, "name": "data_slice_failed", "payload": {
        "kind": "data_slice_failed", "file": "data/monsters/cr_1_2.lua",
        "error": "cr_1_2.lua:27: unexpected symbol" } });
    let with = |feed: serde_json::Value, reloads: u64, error: Option<&str>| {
        let mut snapshot = snapshot(feed);
        snapshot.reload.count = reloads;
        snapshot.reload.error = error.map(str::to_owned);
        snapshot
    };
    let view = battle_view(&with(json!([failed]), 3, None), context());
    assert_eq!(
        view.feed[0].text,
        "Data file data/monsters/cr_1_2.lua failed to load: cr_1_2.lua:27: unexpected symbol"
    );
    let mut failures = SliceFailures::default();
    let first = failures.update(&with(json!([failed]), 3, None));
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].file, "data/monsters/cr_1_2.lua");
    let later = json!([failed, { "seq": 2, "name": "turn_start", "payload": {} }]);
    assert_eq!(
        failures
            .update(&with(later.clone(), 4, Some("still broken")))
            .len(),
        1,
        "a reload with an error leaves it standing"
    );
    assert!(
        failures.update(&with(later, 5, None)).is_empty(),
        "a clean reload clears it"
    );
    let mut failures = SliceFailures::default();
    failures.update(&with(
        json!([failed, { "seq": 9, "name": "tick", "payload": {} }]),
        0,
        None,
    ));
    assert!(
        failures.update(&with(json!([]), 0, None)).is_empty(),
        "a restarted battle starts clean"
    );
}

#[test]
fn each_line_carries_the_cue_the_page_draws_its_effect_from() {
    let feed = json!([
        { "seq": 1, "name": "attack_roll", "payload": {
            "attacker": "hero", "target": "goblin_1", "attack": "longbow", "mode": "ranged",
            "hit": false } },
        { "seq": 2, "name": "spell_cast", "payload": {
            "caster": "hero", "spell": "fire_bolt", "targets": ["goblin_1"] } },
        { "seq": 3, "name": "attack_roll", "payload": {
            "attacker": "hero", "target": "goblin_1", "attack": "fire_bolt", "mode": "ranged",
            "spell": "fire_bolt", "hit": true } },
        { "seq": 4, "name": "damage", "payload": {
            "target": "goblin_1", "parts": [ { "type": "fire", "amount": 7 } ] } },
        { "seq": 5, "name": "spell_cast", "payload": {
            "caster": "hero", "spell": "sacred_flame", "targets": ["goblin_1"] } },
        { "seq": 6, "name": "damage", "payload": {
            "target": "goblin_1", "parts": [ { "type": "radiant", "amount": 4 } ] } },
        { "seq": 7, "name": "condition_added", "payload": {
            "target": "goblin_1", "condition": "frightened" } },
        { "seq": 8, "name": "teleport", "payload": {
            "who": "hero", "from": { "col": 1, "row": 1 }, "to": { "col": 3, "row": 2 },
            "source": "misty_step" } },
        { "seq": 9, "name": "monster_action", "payload": {
            "who": "goblin_1", "action": "poisonous_spittle", "targets": ["hero"] } },
        { "seq": 10, "name": "damage", "payload": {
            "target": "hero", "parts": [ { "type": "poison", "amount": 9 } ] } },
    ]);
    let view = battle_view(&snapshot(feed), context());
    let cues: Vec<Option<CueView>> = view.feed.iter().map(|line| line.cue.clone()).collect();
    let cue =
        |kind, spell: Option<&str>, attack: Option<&str>, damage_type: Option<&str>| CueView {
            kind,
            spell: spell.map(str::to_owned),
            attack: attack.map(str::to_owned),
            damage_type: damage_type.map(str::to_owned),
            condition: None,
            from: None,
            to: None,
            thrown: false,
            heavy: false,
            feature: None,
        };
    assert_eq!(
        cues[0],
        Some(cue(CueKind::Ranged, None, Some("longbow"), None)),
        "a miss deals no damage"
    );
    assert_eq!(
        cues[1],
        Some(cue(CueKind::Caster, Some("fire_bolt"), None, Some("fire"))),
        "a spell whose attack roll follows only glows round its caster"
    );
    assert_eq!(
        cues[2],
        Some(cue(
            CueKind::Ranged,
            Some("fire_bolt"),
            Some("fire_bolt"),
            Some("fire")
        )),
        "an attack takes its damage type from the damage that follows it"
    );
    assert_eq!(view.feed[2].shots[0].hit, Some(true));
    assert_eq!(cues[3], None, "damage draws nothing of its own");
    assert_eq!(
        cues[4],
        Some(cue(
            CueKind::Target,
            Some("sacred_flame"),
            None,
            Some("radiant")
        ))
    );
    assert_eq!(
        cues[6],
        Some(CueView {
            condition: Some("frightened".to_owned()),
            ..cue(CueKind::Condition, None, None, None)
        })
    );
    assert_eq!(
        cues[7],
        Some(CueView {
            from: Some([1, 1]),
            to: Some([3, 2]),
            ..cue(CueKind::Teleport, None, None, None)
        })
    );
    assert_eq!(
        cues[8],
        Some(cue(
            CueKind::Target,
            None,
            Some("poisonous_spittle"),
            Some("poison")
        ))
    );
}

#[test]
fn saves_initiative_and_class_actions_read_as_words() {
    let feed = json!([
        { "seq": 1, "name": "battle_start", "payload": {
            "heroes": 1, "monsters": 2, "lighting": "bright", "level_id": "aaaaaaaa", "seed": 1 } },
        { "seq": 2, "name": "initiative", "payload": {
            "who": "hero", "faces": [14], "kept": 14, "bonus": 2, "total": 16, "mode": "normal",
            "advantage": {}, "disadvantage": {}, "surprised": false, "position": 1 } },
        { "seq": 3, "name": "saving_throw", "payload": {
            "who": "goblin_1", "source": "hero", "ability": "dex", "reason": "sacred_flame",
            "faces": [16], "kept": 16, "bonus": 2, "cover_bonus": 0, "exhaustion_penalty": 0,
            "total": 18, "dc": 13, "success": true, "mode": "normal",
            "advantage": {}, "disadvantage": {} } },
        { "seq": 4, "name": "saving_throw", "payload": {
            "who": "goblin_2", "ability": "con", "reason": "poison",
            "faces": [3, 11], "kept": 3, "bonus": 1, "cover_bonus": 2, "exhaustion_penalty": 0,
            "total": 6, "dc": 12, "success": false, "mode": "disadvantage",
            "advantage": {}, "disadvantage": ["poisoned"] } },
        { "seq": 5, "name": "dash", "payload": {
            "who": "hero", "cost": "bonus_action", "remaining_ft": 30 } },
        { "seq": 6, "name": "disengage", "payload": { "who": "hero", "cost": "action" } },
        { "seq": 7, "name": "stand", "payload": {
            "who": "hero", "cost_ft": 15, "remaining_ft": 15 } },
        { "seq": 8, "name": "action_surge", "payload": { "who": "hero", "uses_left": 0 } },
        { "seq": 9, "name": "bardic_inspiration", "payload": {
            "who": "hero", "target": "hero", "sides": 6, "uses_left": 1 } },
        { "seq": 10, "name": "mastery", "payload": {
            "who": "hero", "mastery": "slow", "target": "goblin_1" } },
    ]);
    let view = battle_view(&snapshot(feed), context());
    let lines: Vec<&str> = view.feed.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        lines,
        [
            "The battle begins - heroes: 1, foes: 2, bright light",
            "Brannoch rolls initiative: d20 [14] +2 = 16",
            "Goblin 1 makes a DEX save against Sacred Flame: d20 [16] +2 = 18 vs DC 13 - success",
            "Goblin 2 makes a CON save against Poison: d20 [3, 11] (disadvantage) kept 3 +1 +2 \
             cover = 6 vs DC 12 - failure",
            "Brannoch dashes (bonus action): 30 ft of movement left",
            "Brannoch disengages (action)",
            "Brannoch stands up (15 ft): 15 ft of movement left",
            "Brannoch uses Action Surge (0 left)",
            "Brannoch gives Brannoch Bardic Inspiration (d6, 1 left)",
            "Brannoch uses the Slow mastery on Goblin 1",
        ]
    );
}

#[test]
fn a_climbing_move_a_fall_and_a_cancelled_move_have_words() {
    let name_of = |id: &str| id.to_uppercase();
    let words =
        |name: &str, payload: serde_json::Value| crate::feed::describe(name, &payload, &name_of);
    assert_eq!(
        words(
            "move",
            json!({ "who": "maren", "cost_ft": 25, "path": [
                { "col": 1, "row": 1, "cost": 5 },
                { "col": 2, "row": 1, "cost": 10, "climb_ft": 3 } ] })
        ),
        "MAREN moves 25 ft, climbing 3 ft"
    );
    assert_eq!(
        words(
            "move",
            json!({ "who": "maren", "cost_ft": 5, "path": [ { "col": 1, "row": 1 } ] })
        ),
        "MAREN moves 5 ft"
    );
    assert_eq!(
        words(
            "fell",
            json!({ "who": "vex", "feet": 12, "dice": 1, "soft_landing": false })
        ),
        "VEX falls 12 ft"
    );
    assert_eq!(
        words(
            "fell",
            json!({ "who": "vex", "feet": 12, "dice": 0, "soft_landing": true })
        ),
        "VEX falls 12 ft and lands softly"
    );
    assert_eq!(
        words("move_cancelled", json!({ "who": "vex" })),
        "VEX stops moving"
    );
}

#[test]
fn a_square_the_rules_answer_reads_their_distance_and_cover_with_the_floors_height() {
    let floor = voxel_floor(6, |_| false);
    let answer = json!({ "from": "goblin_1", "distance_ft": 15, "cover": "half" });
    let seen = crate::view::inspected(&answer, &floor, 2, 0);
    assert_eq!((seen.col, seen.row, seen.open), (2, 0, true));
    assert_eq!(seen.height_m, Some(0.0));
    assert_eq!(seen.from.as_deref(), Some("goblin_1"));
    assert_eq!(seen.cover, Some(CoverView::Half));
    assert_eq!(seen.distance_ft, Some(15));
    let off = crate::view::inspected(
        &json!({ "from": "goblin_1", "distance_ft": 140 }),
        &floor,
        30,
        30,
    );
    assert_eq!((off.open, off.height_m, off.cover), (false, None, None));
}

#[test]
fn fog_of_war_hides_unseen_enemies_behind_3d_walls_and_remembers_explored_squares() {
    use df_battlefield::wire::{VIS_EXPLORED, VIS_UNEXPLORED, VIS_VISIBLE};

    let wall_x = 2.5 * crate::limits::SQUARE_M;
    let floor = voxel_floor(6, move |[x, y, _]| (x - wall_x).abs() < 0.06 && y < 3.0);
    let snap: BattleSnapshot = serde_json::from_value(json!({
        "grid": { "cols": 6, "rows": 1, "blocked": [] },
        "combatants": [
            combatant("1v1", "hero", "Brannoch", "heroes", (0, 0), 10),
            combatant("2v1", "near_foe", "Goblin Scout", "enemies", (1, 0), 8),
            combatant("3v1", "hidden_foe", "Goblin Stalker", "enemies", (5, 0), 9),
        ],
        "turn": { "round": 1, "order": ["hero", "near_foe", "hidden_foe"], "index": 2,
            "active": "hidden_foe" },
        "state": { "phase": "running" },
        "feed": [
            { "seq": 1, "name": "move", "payload": { "who": "hidden_foe", "cost_ft": 5 } },
            { "seq": 2, "name": "move", "payload": { "who": "near_foe", "cost_ft": 5 } }
        ],
        "reload": { "count": 0, "error": null },
        "script_error": null,
    }))
    .expect("snapshot");

    let mut explored = Vec::new();
    let mut view = battle_view(&snap, context());
    crate::view::apply_party_visibility(&floor, &mut explored, &mut view);

    // Hidden enemy behind the 3D wall is completely stripped from the client view.
    let ids: Vec<&str> = view.combatants.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["hero", "near_foe"]);
    assert_eq!(view.initiative, ["hero", "near_foe"]);
    assert_eq!(
        view.active, None,
        "active turn of a hidden enemy is redacted"
    );
    assert_eq!(view.feed.len(), 1, "hidden enemy movement is filtered out");
    assert_eq!(view.feed[0].actor.as_deref(), Some("near_foe"));

    let vis = view.visibility.as_ref().expect("visibility grid");
    assert_eq!(vis.cells[0], VIS_VISIBLE);
    assert_eq!(vis.cells[1], VIS_VISIBLE);
    assert_eq!(vis.cells[5], VIS_UNEXPLORED);

    // Once the hero steps past the wall, the hidden enemy is revealed and the left room becomes
    // remembered explored terrain (`VIS_EXPLORED`), no longer live visible.
    let snap_crossed: BattleSnapshot = serde_json::from_value(json!({
        "grid": { "cols": 6, "rows": 1, "blocked": [] },
        "combatants": [
            combatant("1v1", "hero", "Brannoch", "heroes", (3, 0), 10),
            combatant("2v1", "near_foe", "Goblin Scout", "enemies", (1, 0), 8),
            combatant("3v1", "hidden_foe", "Goblin Stalker", "enemies", (5, 0), 9),
        ],
        "turn": { "round": 2, "order": ["hero", "near_foe", "hidden_foe"], "index": 0,
            "active": "hero" },
        "state": { "phase": "running" },
        "feed": [],
        "reload": { "count": 0, "error": null },
        "script_error": null,
    }))
    .expect("snapshot");

    let mut view2 = battle_view(&snap_crossed, context());
    crate::view::apply_party_visibility(&floor, &mut explored, &mut view2);
    let ids2: Vec<&str> = view2.combatants.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids2, ["hero", "hidden_foe"]);
    let vis2 = view2.visibility.as_ref().expect("visibility grid 2");
    assert_eq!(vis2.cells[0], VIS_EXPLORED);
    assert_eq!(vis2.cells[3], VIS_VISIBLE);
    assert_eq!(vis2.cells[5], VIS_VISIBLE);
}

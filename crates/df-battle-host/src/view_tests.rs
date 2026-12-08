use df_battle_script::BattleSnapshot;
use df_battlefield::wire::{GridSource, GridView, Side};
use serde_json::json;

use crate::view::{ViewContext, battle_view};

fn grid() -> GridView {
    GridView {
        cols: 6,
        rows: 4,
        square_m: 1.524,
        origin_m: [0.0, 0.0, 0.0],
        heights: vec![Some(0.0); 24],
        walls: Vec::new(),
        source: GridSource::Flat,
    }
}

fn context() -> ViewContext<'static> {
    ViewContext {
        level: "aaaaaaaa",
        grid: grid(),
        paused: false,
        tick_ms: 1200,
        scene: None,
        scene_problems: Vec::new(),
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
            { "entity": "4v1", "components": { "Combatant": { "id": "ghost", "name": "Ghost", "side": "enemies" } } },
        ],
        "turn": { "round": 2, "order": ["hero", "goblin_1", "goblin_2"], "index": 2, "active": "goblin_1" },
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
fn feed_events_read_as_lines_with_names() {
    let feed = json!([
        { "seq": 1, "name": "attack_roll", "payload": {
            "attacker": "hero", "target": "goblin_1", "name": "Greatsword", "faces": [7, 15],
            "kept": 15, "roll_mode": "advantage", "bonus": 5, "total": 20, "ac": 15,
            "hit": true, "critical": false } },
        { "seq": 2, "name": "damage", "payload": {
            "target": "goblin_1", "source": "hero", "critical": false, "total": 3, "hp_before": 10,
            "hp_after": 7, "parts": [ { "type": "slashing", "rolled": 6, "taken": 3, "defense": "resistance" } ] } },
        { "seq": 3, "name": "move", "payload": {
            "who": "goblin_2", "from": { "col": 5, "row": 2 }, "to": { "col": 4, "row": 2 }, "cost_ft": 5,
            "path": [ { "col": 4, "row": 2, "cost": 5 } ] } },
        { "seq": 4, "name": "death_save", "payload": {
            "who": "hero", "kept": 4, "result": "failure", "successes": 1, "failures": 2 } },
        { "seq": 5, "name": "initiative", "payload": { "who": "hero", "total": 17 } },
    ]);
    let view = battle_view(&snapshot(feed), context());
    let lines: Vec<&str> = view.feed.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        lines,
        [
            "Brannoch attacks Goblin 1 with Greatsword: d20 [7, 15] (advantage) kept 15 +5 = 20 vs AC 15 - hit",
            "Goblin 1 takes 3: 6 slashing -> 3 (resistance) - HP 10 -> 7",
            "Goblin 2 moves (5, 2) -> (4, 2) (5 ft)",
            "Brannoch death save: d20 4 - failure (1 successes, 2 failures)",
            "initiative: total=17 who=Brannoch",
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

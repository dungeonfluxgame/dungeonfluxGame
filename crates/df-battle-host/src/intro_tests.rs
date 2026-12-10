use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use df_battle_script::BattleSnapshot;
use df_battlefield::intro::{
    HOLD_MARGIN_MS, INTRO_END_PART, INTRO_SKIP_PART, INTRO_START_PART, THROW_MS, hold_ms,
};
use df_battlefield::wire::Side;

use crate::arena::Arena;
use crate::catalog::LevelCatalog;
use crate::hand::HandInput;
use crate::hand::seats::OpenSeats;
use crate::intro::{OpeningClock, opening_of, turn_order};
use crate::routes::{BattleHost, BattleSettings};

fn combatant(id: &str, name: &str, side: &str, kind: &str, stats: Value) -> Value {
    json!({
        "entity": id,
        "components": {
            "Combatant": { "id": id, "name": name, "side": side, "kind": kind, "size": "small" },
            "Position": { "col": 0, "row": 0 },
            "Health": { "hp": 10, "max": 10, "temp": 0 },
            "Conditions": {},
            "Stats": stats,
            "Resources": { "reaction": if id == "goblin_2" { 0 } else { 1 } },
        }
    })
}

fn initiative(who: &str, kept: u8, bonus: i64, shared: bool) -> Value {
    json!({ "seq": 2, "name": "initiative", "payload": {
        "who": who, "faces": [kept], "kept": kept, "bonus": bonus, "total": i64::from(kept) + bonus,
        "mode": "normal", "shared_roll": shared, "surprised": false, "position": 1 } })
}

/// Brannoch the fighter, two goblins sharing a roll and a wolf, at the start of the battle.
fn opening_snapshot(round: u64) -> BattleSnapshot {
    let goblin = json!({ "source": "monster", "name": "Goblin Warrior", "cr": "1/4",
        "creature_type": "fey", "ac": 15, "speed": 30 });
    serde_json::from_value(json!({
        "grid": { "cols": 6, "rows": 4, "blocked": [] },
        "combatants": [
            combatant("hero_fighter", "Brannoch", "heroes", "fighter", json!({ "source": "hero",
                "class": "fighter", "level": 3, "species": "human", "subclass": "champion",
                "ac": 16, "speed": 30 })),
            combatant("goblin_1", "Goblin", "enemies", "goblin", goblin.clone()),
            combatant("goblin_2", "Goblin", "enemies", "goblin", goblin),
            combatant("wolf_1", "Wolf", "enemies", "wolf", json!({ "source": "monster",
                "name": "Wolf", "cr": "1/4", "creature_type": "beast", "ac": 12, "speed": 40 })),
        ],
        "turn": { "round": round, "active": "goblin_1",
            "order": ["goblin_1", "goblin_2", "hero_fighter", "wolf_1"],
            "initiative": { "goblin_1": { "total": 18 }, "goblin_2": { "total": 18 },
                "hero_fighter": { "total": 12 }, "wolf_1": { "total": 5 } } },
        "state": { "phase": "running" },
        "feed": [
            { "seq": 1, "name": "battle_start", "payload": { "heroes": 1, "monsters": 3 } },
            initiative("hero_fighter", 10, 2, false),
            initiative("goblin_1", 16, 2, false),
            initiative("goblin_2", 16, 2, true),
            initiative("wolf_1", 3, 2, false),
        ],
        "reload": { "count": 0, "error": null },
        "script_error": null,
    }))
    .expect("a snapshot")
}

#[test]
fn a_battle_at_its_start_has_an_opening_with_a_card_per_hero_and_per_group_of_alike_foes() {
    let opening = opening_of(&opening_snapshot(1)).expect("an opening");
    let titles: Vec<(&str, usize)> = opening
        .cards
        .iter()
        .map(|card| (card.title.as_str(), card.members.len()))
        .collect();
    assert_eq!(titles, [("Brannoch", 1), ("Goblin", 2), ("Wolf", 1)]);
    let hero = &opening.cards[0];
    assert_eq!(hero.side, Side::Heroes);
    assert_eq!(hero.line, "Level 3 Fighter");
    assert_eq!(hero.flavour.as_deref(), Some("Human, Champion"));
    assert_eq!((hero.armour_class, hero.speed_ft), (Some(16), Some(30)));
    let goblins = &opening.cards[1];
    assert_eq!(goblins.line, "Goblin Warrior, CR 1/4");
    assert_eq!(goblins.flavour.as_deref(), Some("Small fey"));
    assert_eq!(opening.cards[2].line, "CR 1/4");
    assert_eq!(opening.first.as_deref(), Some("goblin_1"));
    assert_eq!(opening.hold_ms, hold_ms(&opening.cards, THROW_MS));
}

#[test]
fn the_opening_rolls_follow_the_turn_order() {
    let opening = opening_of(&opening_snapshot(1)).expect("an opening");
    let rolls: Vec<(&str, u32, i64, bool)> = opening
        .rolls
        .iter()
        .map(|roll| (roll.id.as_str(), roll.position, roll.total, roll.shared))
        .collect();
    assert_eq!(
        rolls,
        [
            ("goblin_1", 1, 18, false),
            ("goblin_2", 2, 18, true),
            ("hero_fighter", 3, 12, false),
            ("wolf_1", 4, 5, false)
        ]
    );
}

#[test]
fn a_battle_past_its_first_round_has_no_opening() {
    assert_eq!(opening_of(&opening_snapshot(2)), None);
}

#[test]
fn the_turn_order_carries_initiative_totals_and_used_reactions() {
    let slots = turn_order(&opening_snapshot(1));
    let read: Vec<(&str, Option<i64>, bool)> = slots
        .iter()
        .map(|slot| (slot.id.as_str(), slot.initiative, slot.reaction_used))
        .collect();
    assert_eq!(
        read,
        [
            ("goblin_1", Some(18), false),
            ("goblin_2", Some(18), true),
            ("hero_fighter", Some(12), false),
            ("wolf_1", Some(5), false)
        ]
    );
}

fn shown_clock(now: Instant) -> (OpeningClock, u64, u32) {
    let mut clock = OpeningClock::default();
    clock.show("level", opening_of(&opening_snapshot(1)), now);
    let view = clock.view("level", now).expect("held");
    (clock, view.number, view.hold_ms)
}

fn after(now: Instant, milliseconds: u32) -> Instant {
    now + Duration::from_millis(u64::from(milliseconds))
}

#[test]
fn the_hold_ends_on_its_own_after_the_opening_and_its_margin() {
    let now = Instant::now();
    let (mut clock, _, hold) = shown_clock(now);
    assert!(clock.holds("level", after(now, hold + HOLD_MARGIN_MS - 1)));
    assert!(!clock.holds("level", after(now, hold + HOLD_MARGIN_MS)));
    assert_eq!(clock.view("level", after(now, hold + HOLD_MARGIN_MS)), None);
}

#[test]
fn a_page_starting_the_opening_holds_from_its_start_and_tells_later_pages_how_far_it_is() {
    let now = Instant::now();
    let (mut clock, number, hold) = shown_clock(now);
    clock.page_report("level", number, INTRO_START_PART, after(now, 4000));
    assert!(clock.holds("level", after(now, 4000 + hold + HOLD_MARGIN_MS - 1)));
    let view = clock.view("level", after(now, 5000)).expect("held");
    assert_eq!(view.played_ms, Some(1000));
}

#[test]
fn a_page_ending_or_skipping_the_opening_releases_the_hold() {
    for part in [INTRO_END_PART, INTRO_SKIP_PART] {
        let now = Instant::now();
        let (mut clock, number, _) = shown_clock(now);
        clock.page_report("level", number, part, after(now, 100));
        assert!(!clock.holds("level", after(now, 101)), "{part}");
    }
}

#[test]
fn a_report_about_another_opening_changes_nothing() {
    let now = Instant::now();
    let (mut clock, number, _) = shown_clock(now);
    clock.page_report("level", number + 1, INTRO_END_PART, after(now, 100));
    assert!(clock.holds("level", after(now, 101)));
}

#[test]
fn each_opening_shown_gets_a_new_number_and_none_ends_the_hold() {
    let now = Instant::now();
    let (mut clock, first, _) = shown_clock(now);
    clock.show("level", opening_of(&opening_snapshot(1)), now);
    let second = clock.view("level", now).expect("held").number;
    assert!(second > first);
    clock.show("level", None, now);
    assert!(!clock.holds("level", now));
}

#[test]
fn the_dice_moment_measures_the_throw_once_before_a_page_starts() {
    let now = Instant::now();
    let (mut clock, _, _) = shown_clock(now);
    let cards = opening_of(&opening_snapshot(1)).expect("an opening").cards;
    clock.measure_throw("level", 5000);
    assert_eq!(
        clock.view("level", now).expect("held").hold_ms,
        hold_ms(&cards, 5000)
    );
    clock.measure_throw("level", 2000);
    assert_eq!(
        clock.view("level", now).expect("held").hold_ms,
        hold_ms(&cards, 5000)
    );
    let (mut started, number_started, hold) = shown_clock(now);
    started.page_report("level", number_started, INTRO_START_PART, now);
    started.measure_throw("level", 5000);
    assert_eq!(started.view("level", now).expect("held").hold_ms, hold);
}

#[test]
fn a_pause_stops_the_hold_and_the_page_s_place_in_the_opening() {
    let now = Instant::now();
    let (mut clock, number, hold) = shown_clock(now);
    clock.page_report("level", number, INTRO_START_PART, now);
    clock.freeze("level", after(now, 1000));
    // Paused far past the opening's end, it still holds, and the page is where it stopped.
    let paused = after(now, hold + HOLD_MARGIN_MS + 20_000);
    assert!(clock.holds("level", paused));
    assert_eq!(
        clock.view("level", paused).expect("held").played_ms,
        Some(1000)
    );
    clock.thaw("level", after(now, 21_000));
    let resumed = clock.view("level", after(now, 22_000)).expect("held");
    assert_eq!(resumed.played_ms, Some(2000));
    // It ends what was left later: the 20 s paused, and the second before the pause given back
    // (the page may not have shown it).
    let end = hold + HOLD_MARGIN_MS + 21_000;
    assert!(clock.holds("level", after(now, end - 1)));
    assert!(!clock.holds("level", after(now, end)));
}

#[test]
fn the_opening_notes_advantage_shared_rolls_ties_and_a_changed_order_in_words() {
    let mut snapshot = opening_snapshot(1);
    for event in &mut snapshot.feed {
        let who = event.payload["who"].as_str().unwrap_or_default().to_owned();
        if who == "hero_fighter" {
            event.payload["kept"] = json!(16);
            event.payload["total"] = json!(18);
            event.payload["faces"] = json!([16, 4]);
            event.payload["mode"] = json!("advantage");
            event.payload["advantage"] = json!(["invisible"]);
        }
    }
    snapshot.feed.push(df_battle_script::FeedEvent {
        seq: 7,
        name: "initiative_order".to_owned(),
        payload: json!({ "order": ["hero_fighter", "goblin_1", "goblin_2", "wolf_1"],
            "notes": ["alert"], "text": "The order of turns is set" }),
    });
    let opening = opening_of(&snapshot).expect("an opening");
    let notes = |id: &str| {
        opening
            .rolls
            .iter()
            .find(|roll| roll.id == id)
            .map(|roll| roll.notes.clone())
            .expect("a roll")
    };
    assert_eq!(
        notes("hero_fighter"),
        vec![
            "Advantage: Invisible".to_owned(),
            "Tied at 18: the encounter's order breaks it".to_owned()
        ]
    );
    assert_eq!(
        notes("goblin_1"),
        vec!["Tied at 18: the encounter's order breaks it".to_owned()]
    );
    assert_eq!(notes("goblin_2"), vec!["One roll for the group".to_owned()]);
    assert!(notes("wolf_1").is_empty());
    assert_eq!(
        opening.order_note.as_deref(),
        Some("The order of turns is set (Alert)")
    );
    assert_eq!(
        opening_of(&opening_snapshot(1))
            .expect("an opening")
            .order_note,
        None
    );
}

/// A goblin who acts first and moves each turn, and a hero a phone may play; the battle begins
/// with both rolling initiative, so its opening is held.
const GOBLIN_FIRST: &str = r#"local turns = {}
function turns.start()
    local specs = { { "goblin", "Goblin", "enemies", 4 }, { "hero", "Hero", "heroes", 0 } }
    for _, spec in ipairs(specs) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec[1], name = spec[2], side = spec[3],
            kind = "fighter", level = 3, size = "medium", player = spec[3] == "heroes" })
        ecs.set(entity, "Position", { col = spec[4], row = 0 })
        ecs.set(entity, "Health", { hp = 9, max = 9, temp = 0 })
        ecs.set(entity, "Stats", { ac = 16, speed = 30 })
        ecs.set(entity, "Resources",
            { action = 1, bonus_action = 1, reaction = 1, movement_ft = 30 })
    end
    ecs.set_resource("battle.turn", { round = 1, order = { "goblin", "hero" }, index = 1,
        active = "goblin", initiative = { goblin = { total = 18 }, hero = { total = 5 } } })
    ecs.set_resource("battle.state", { phase = "running" })
    host.event("battle_start", { heroes = 1, foes = 1 })
    host.event("initiative", { who = "goblin", faces = { 16 }, kept = 16, bonus = 2, total = 18 })
    host.event("initiative", { who = "hero", faces = { 3 }, kept = 3, bonus = 2, total = 5 })
end
function turns.tick()
    local hand = require("hand")
    local turn = ecs.get_resource("battle.turn")
    if turn.active == "hero" then
        local legal = { { kind = "end_turn" } }
        if hand.hold("hero", legal) then return "waiting" end
        hand.take("hero", legal)
    else
        host.event("move", { who = "goblin", from = { col = 4, row = 0 },
            to = { col = 3, row = 0 }, cost_ft = 5 })
    end
    turn.active = turn.active == "hero" and "goblin" or "hero"
    ecs.set_resource("battle.turn", turn)
    return "running"
end
return turns"#;

#[tokio::test]
async fn a_restart_keeps_the_claims_without_playing_a_tick_before_the_opening() {
    let levels = crate::catalog_tests::catalog_directory();
    let assets = tempfile::tempdir().expect("temporary folder");
    let package = tempfile::tempdir().expect("temporary folder");
    for (file, text) in [
        ("scripts/encounter.lua", "return {}"),
        ("scripts/turns.lua", GOBLIN_FIRST),
        (
            "scripts/hand.lua",
            include_str!("../../../assets/battle/scripts/hand.lua"),
        ),
    ] {
        let path = assets.path().join(file);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, text).expect("written");
    }
    let host = BattleHost::new(
        LevelCatalog::load(levels.path()).expect("a catalog"),
        BattleSettings {
            assets_directory: assets.path().to_owned(),
            seed: 1,
            tick: Duration::from_secs(3600),
            preset: None,
            party: None,
            replays_directory: package.path().join("replays"),
        },
        package.path().to_owned(),
        Vec::new(),
        Arc::new(OpenSeats),
    );
    let arena = host.hand_arena("aaaaaaaa").await.expect("a battle");
    let release = |arena: &Arena| {
        let number = arena.opening(&[]).expect("an opening").number;
        arena.opening_report(number, INTRO_END_PART);
        assert!(!arena.holds_opening());
    };
    release(&arena);
    let claimed = arena
        .hand(Some("hero".to_owned()), Some(HandInput::Claim))
        .await
        .expect("an answer");
    assert_eq!(claimed.outcome, Ok(()));

    arena.reset().await.expect("restarted");
    assert!(arena.holds_opening());
    assert_eq!(arena.timeline().await.expect("a timeline").end, 0);
    let moved = |snapshot: &BattleSnapshot| snapshot.feed.iter().any(|line| line.name == "move");
    assert!(!moved(&arena.snapshot().await.expect("a snapshot")));
    let held = arena
        .hand(Some("hero".to_owned()), None)
        .await
        .expect("a view");
    assert!(held.view.sheet.expect("the hero").controlled);

    // After the opening the goblin acts, then the phone's hero is offered its turn.
    release(&arena);
    arena.step().await.expect("a turn");
    assert!(moved(&arena.snapshot().await.expect("a snapshot")));
}

#[test]
fn intro_log_line_sanitizes_part_and_level_tokens_and_caps_length() {
    let entry = df_battlefield::wire::VfxLogEntry {
        phase: df_battlefield::wire::VfxPhase::Start,
        seq: 7,
        recipe: df_battlefield::intro::INTRO_RECIPE.to_owned(),
        part: format!("end\r\nFAKE op=9 {}", "a".repeat(200)),
        at_ms: 120.0,
        duration_ms: 500.0,
        hit: None,
        play_ms: None,
    };
    let line = crate::intro::log_line("lvl\r\nINJECT seat=0", &entry);
    assert!(!line.contains('\r'));
    assert!(!line.contains('\n'));
    assert!(line.contains("level=lvl__INJECT_seat_0 "));
    let part_token = line
        .strip_prefix("BATTLE intro ")
        .and_then(|rest| rest.split(' ').next())
        .expect("part token");
    assert!(
        part_token.chars().count() <= 96,
        "part token must be capped at 96 chars, got {}",
        part_token.chars().count()
    );
    assert!(!part_token.contains('='));
}

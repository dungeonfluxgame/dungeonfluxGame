//! A phone rolls its hero's dice, on the real battle scripts (`assets/battle/`): while a phone
//! plays a hero, a tick that draws that hero's dice before its phone rolled is undone whole (world,
//! dice, draws and feed as before it; nothing traced) and the draw waits in
//! `battle.hand.draw_waiting`; once the phone has rolled, the tick plays and the wait is cleared.
use std::{path::PathBuf, sync::Arc};

use serde_json::{Value, json};

use crate::{BattleCheckpoint, BattleConfig, BattleRuntime, FlatGrid};

const SEED: u64 = 7;
const HAND: &str = "battle.hand";
const MOST_TICKS: usize = 400;

fn runtime() -> BattleRuntime {
    BattleRuntime::new(BattleConfig {
        assets_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle"),
        seed: SEED,
        grid: Arc::new(FlatGrid::new(20, 14)),
        level_id: "hand-draw-test".to_owned(),
        scene_id: "hand-draw-test".to_owned(),
        preset: None,
        party: Vec::new(),
    })
    .expect("the battle starts")
}

fn hand(runtime: &BattleRuntime) -> Value {
    runtime
        .resource(HAND)
        .expect("read")
        .unwrap_or_else(|| json!({}))
}

/// The checkpoint without the hand, which the wait itself writes, and with its entity ids
/// (`<world>:<slot>.<generation>`) read without their world: a restored world is a new one.
fn without_hand(checkpoint: &BattleCheckpoint) -> Value {
    let mut saved = serde_json::to_value(checkpoint).expect("json");
    if let Some(resources) = saved["resources"].as_object_mut() {
        resources.remove(HAND);
    }
    worldless(&mut saved);
    saved
}

fn worldless(value: &mut Value) {
    match value {
        Value::String(text) => {
            if let Some((world, slot)) = text.split_once(':')
                && !world.is_empty()
                && world.chars().all(|letter| letter.is_ascii_digit())
            {
                *text = format!("_:{slot}");
            }
        }
        Value::Array(list) => list.iter_mut().for_each(worldless),
        Value::Object(map) => map.values_mut().for_each(worldless),
        _ => {}
    }
}

/// Queues the waiting hero's first attack, else its first option.
fn choose(runtime: &BattleRuntime, waiting: &Value) {
    let offered = waiting["offered"].as_array().expect("an offer");
    let index = offered
        .iter()
        .position(|option| option["kind"] == "attack")
        .unwrap_or(0);
    let mut state = hand(runtime);
    let id = waiting["id"].as_str().expect("an id").to_owned();
    state["queued"] = json!({ id: { "option": index + 1, "stamp": waiting["stamp"] } });
    runtime.set_resource(HAND, state).expect("written");
}

#[test]
fn a_draw_for_a_phone_played_hero_undoes_its_tick_and_waits_for_the_roll() {
    let runtime = runtime();
    runtime
        .set_resource(
            HAND,
            json!({ "controlled": { "hero_fighter": true, "hero_archer": true } }),
        )
        .expect("written");
    let mut waits = 0;
    for _ in 0..MOST_TICKS {
        let state = hand(&runtime);
        if let Some(draw) = state.get("draw_waiting") {
            let id = draw["id"].as_str().expect("whose draw").to_owned();
            let mut rolled = state.clone();
            rolled["rolled"] = json!({ id: draw["stamp"] });
            runtime.set_resource(HAND, rolled).expect("written");
            let trace = runtime.traced_tick(Vec::new()).expect("a tick");
            assert!(trace.ran, "the roll lets the tick play");
            assert!(hand(&runtime).get("draw_waiting").is_none());
            assert!(hand(&runtime).get("rolled").is_none());
            if waits == 2 {
                return;
            }
            continue;
        }
        if let Some(waiting) = state.get("waiting").filter(|waiting| !waiting.is_null()) {
            choose(&runtime, waiting);
        }
        let before = runtime.checkpoint().expect("a checkpoint");
        let feed = runtime.snapshot().expect("a snapshot").feed;
        let trace = runtime.traced_tick(Vec::new()).expect("a tick");
        if hand(&runtime).get("draw_waiting").is_none() {
            continue;
        }
        waits += 1;
        assert!(!trace.ran, "the stopped tick did not run");
        let after = runtime.checkpoint().expect("a checkpoint");
        assert_eq!(without_hand(&after), without_hand(&before));
        assert_eq!(runtime.snapshot().expect("a snapshot").feed, feed);
        let again = runtime.traced_tick(Vec::new()).expect("a tick");
        assert!(!again.ran, "nothing plays until the phone rolls");
    }
    panic!("no hero drew dice in {MOST_TICKS} ticks ({waits} waits)");
}

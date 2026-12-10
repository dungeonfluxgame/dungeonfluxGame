//! Checkpoints and traced ticks on the real battle scripts (`assets/battle/`): a checkpoint
//! survives JSON and restores the same fight, in the same runtime or a new one, and a traced tick
//! hands out recorded dice.
use std::{path::PathBuf, sync::Arc};

use crate::{BattleCheckpoint, BattleConfig, BattleRuntime, FlatGrid, TickTrace};

const SEED: u64 = 7;
const TICKS: usize = 40;

fn runtime() -> BattleRuntime {
    BattleRuntime::new(BattleConfig {
        assets_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle"),
        seed: SEED,
        grid: Arc::new(FlatGrid::new(20, 14)),
        level_id: "checkpoint-test".to_owned(),
        scene_id: "checkpoint-test".to_owned(),
        preset: None,
        party: Vec::new(),
    })
    .expect("the battle starts")
}

fn live_ticks(runtime: &BattleRuntime, count: usize) -> Vec<TickTrace> {
    (0..count)
        .map(|_| runtime.traced_tick(Vec::new()).expect("a tick"))
        .collect()
}

fn replayed_ticks(runtime: &BattleRuntime, recorded: &[TickTrace]) -> Vec<TickTrace> {
    recorded
        .iter()
        .map(|trace| runtime.traced_tick(trace.rolls.clone()).expect("a tick"))
        .collect()
}

/// A trace without its `battle.turn`, which names entities by their world's ids.
fn comparable(traces: Vec<TickTrace>) -> Vec<TickTrace> {
    traces
        .into_iter()
        .map(|trace| TickTrace {
            turn: None,
            ..trace
        })
        .collect()
}

#[test]
fn traced_ticks_record_dice_decisions_and_events_of_the_fight() {
    let runtime = runtime();
    let traces = live_ticks(&runtime, TICKS);
    assert!(traces.iter().all(|trace| trace.error.is_none()));
    // Once the battle has ended a tick does nothing, and says so.
    for pair in traces.windows(2) {
        let ended = pair[0].phase.as_deref() == Some("ended");
        assert_eq!(pair[1].ran, !ended);
    }
    assert!(traces.iter().any(|trace| !trace.rolls.is_empty()));
    assert!(traces.iter().any(|trace| !trace.decisions.is_empty()));
    assert!(traces.iter().any(|trace| !trace.events.is_empty()));
    let feed = runtime.snapshot().expect("a snapshot").feed;
    let newest = traces
        .iter()
        .flat_map(|trace| &trace.events)
        .last()
        .expect("an event");
    assert_eq!(feed.last(), Some(newest));
}

#[test]
fn a_restored_checkpoint_replays_the_same_ticks_in_the_same_runtime() {
    let runtime = runtime();
    live_ticks(&runtime, 5);
    let saved = runtime.checkpoint().expect("a checkpoint");
    let before = runtime.snapshot().expect("a snapshot");
    let recorded = live_ticks(&runtime, TICKS);
    runtime.restore(&saved).expect("restored");
    let restored = runtime.snapshot().expect("a snapshot");
    assert_eq!(restored.feed, before.feed);
    assert_eq!(restored.state, before.state);
    assert_eq!(restored.combatants.len(), before.combatants.len());
    let replayed = replayed_ticks(&runtime, &recorded);
    assert_eq!(comparable(replayed), comparable(recorded));
}

#[test]
fn a_checkpoint_through_json_restores_the_fight_in_another_runtime() {
    let first = runtime();
    live_ticks(&first, 3);
    let text = serde_json::to_string(&first.checkpoint().expect("a checkpoint")).expect("json");
    let saved: BattleCheckpoint = serde_json::from_str(&text).expect("read back");
    let recorded = live_ticks(&first, TICKS);
    let second = runtime();
    second.restore(&saved).expect("restored");
    let replayed = replayed_ticks(&second, &recorded);
    assert_eq!(comparable(replayed), comparable(recorded));
    let (ended_first, ended_second) = (first.snapshot(), second.snapshot());
    let components = |snapshot: crate::BattleSnapshot| -> Vec<_> {
        snapshot
            .combatants
            .into_iter()
            .map(|combatant| combatant.components)
            .collect()
    };
    assert_eq!(
        components(ended_second.expect("a snapshot")),
        components(ended_first.expect("a snapshot"))
    );
}

#[test]
fn recorded_dice_are_handed_out_until_a_roll_asks_for_other_dice() {
    let runtime = runtime();
    let saved = runtime.checkpoint().expect("a checkpoint");
    let recorded = live_ticks(&runtime, TICKS);
    let (index, rolled) = recorded
        .iter()
        .enumerate()
        .find(|(_, trace)| !trace.rolls.is_empty())
        .expect("a tick that rolls");
    let mut given = rolled.rolls.clone();
    given[0].faces = given[0].faces.iter().map(|_| 1).collect();
    runtime.restore(&saved).expect("restored");
    replayed_ticks(&runtime, &recorded[..index]);
    let trace = runtime.traced_tick(given.clone()).expect("a tick");
    assert_eq!(trace.rolls[0], given[0]);

    runtime.restore(&saved).expect("restored");
    replayed_ticks(&runtime, &recorded[..index]);
    let mut other = rolled.rolls.clone();
    other[0].sides += 1;
    let trace = runtime.traced_tick(other).expect("a tick");
    assert_eq!(
        trace.rolls, rolled.rolls,
        "the seed answers once the dice differ"
    );
}

#[test]
fn a_checkpoint_that_does_not_hold_together_is_refused_and_changes_nothing() {
    let runtime = runtime();
    let mut saved =
        serde_json::to_value(runtime.checkpoint().expect("a checkpoint")).expect("json");
    let entities = saved["entities"].as_array_mut().expect("entities");
    let copy = entities[0].clone();
    entities.push(copy);
    let broken: BattleCheckpoint = serde_json::from_value(saved).expect("read back");
    let before = runtime.snapshot().expect("a snapshot");
    assert!(runtime.restore(&broken).is_err());
    assert_eq!(runtime.snapshot().expect("a snapshot"), before);
}

#[test]
fn a_resource_written_between_ticks_is_read_by_the_scripts_and_read_back() {
    let runtime = runtime();
    let claimed =
        serde_json::json!({ "controlled": { "hero_fighter": true, "hero_archer": true } });
    runtime
        .set_resource("battle.hand", claimed)
        .expect("written");
    live_ticks(&runtime, TICKS);
    let hand = runtime
        .resource("battle.hand")
        .expect("read")
        .expect("the hand resource");
    let waiting = hand["waiting"]["id"].as_str().expect("a hero waits");
    assert!(waiting == "hero_fighter" || waiting == "hero_archer");
    assert_eq!(runtime.resource("battle.unknown").expect("read"), None);
}

#[test]
fn checkpoint_with_extreme_entity_slot_is_rejected_without_allocating() {
    let runtime = runtime();
    let mut saved =
        serde_json::to_value(runtime.checkpoint().expect("a checkpoint")).expect("json");
    let entities = saved["entities"].as_array_mut().expect("entities");
    entities[0]["slot"] = serde_json::json!(u32::MAX);
    let crafted: BattleCheckpoint = serde_json::from_value(saved).expect("read back");
    let before = runtime.snapshot().expect("a snapshot");
    let error = runtime
        .restore(&crafted)
        .expect_err("extreme slot must be rejected");
    assert!(
        error.to_string().contains("exceeds maximum"),
        "unexpected error: {error}"
    );
    assert_eq!(runtime.snapshot().expect("a snapshot"), before);
}

#[test]
fn checkpoint_restore_rejects_excess_resources_draws_and_feed_and_rebuilds_order() {
    use countersplat_ecs::MAX_DYNAMIC_RESOURCES;

    use crate::{host_api::MAX_ANSWERED_DRAWS, limits::FEED_EVENTS};

    let runtime = runtime();
    let baseline = runtime.checkpoint().expect("a checkpoint");
    let before = runtime.snapshot().expect("a snapshot");

    // 1. Excess resources beyond MAX_DYNAMIC_RESOURCES are rejected.
    let mut excess_res = serde_json::to_value(&baseline).expect("json");
    let res_map = excess_res["resources"].as_object_mut().expect("resources");
    for i in 0..=MAX_DYNAMIC_RESOURCES {
        res_map.insert(format!("extra_{i}"), serde_json::json!(null));
    }
    let crafted: BattleCheckpoint = serde_json::from_value(excess_res).expect("read back");
    let err = runtime
        .restore(&crafted)
        .expect_err("excess resources must be rejected");
    assert!(err.to_string().contains("dynamic resource"), "got: {err}");
    assert_eq!(runtime.snapshot().expect("a snapshot"), before);

    // 2. Excess draws.answered beyond MAX_ANSWERED_DRAWS are rejected.
    let mut excess_draws = serde_json::to_value(&baseline).expect("json");
    let answered = excess_draws["draws"]["answered"]
        .as_object_mut()
        .expect("answered");
    for i in 0..=MAX_ANSWERED_DRAWS {
        answered.insert(format!("draw-{i}"), serde_json::json!([10]));
    }
    let crafted: BattleCheckpoint = serde_json::from_value(excess_draws).expect("read back");
    let err = runtime
        .restore(&crafted)
        .expect_err("excess answered draws must be rejected");
    assert!(err.to_string().contains("answered draw"), "got: {err}");
    assert_eq!(runtime.snapshot().expect("a snapshot"), before);

    // 3. Excess feed events beyond FEED_EVENTS are rejected.
    let mut excess_feed = serde_json::to_value(&baseline).expect("json");
    let events = excess_feed["feed"]["events"]
        .as_array_mut()
        .expect("feed events");
    for i in 0..=FEED_EVENTS {
        events.push(serde_json::json!({
            "seq": (i + 1) as u64,
            "name": "ping",
            "payload": {}
        }));
    }
    let crafted: BattleCheckpoint = serde_json::from_value(excess_feed).expect("read back");
    let err = runtime
        .restore(&crafted)
        .expect_err("excess feed events must be rejected");
    assert!(err.to_string().contains("feed event"), "got: {err}");
    assert_eq!(runtime.snapshot().expect("a snapshot"), before);

    // 4. Valid checkpoint with omitted draws.order restores and rebuilds order cleanly.
    let mut missing_order = serde_json::to_value(&baseline).expect("json");
    let answered = missing_order["draws"]["answered"]
        .as_object_mut()
        .expect("answered");
    answered.clear();
    answered.insert("draw-1".to_owned(), serde_json::json!([15]));
    missing_order["draws"]
        .as_object_mut()
        .expect("draws")
        .remove("order");
    let valid: BattleCheckpoint = serde_json::from_value(missing_order).expect("read back");
    runtime
        .restore(&valid)
        .expect("valid checkpoint with rebuilt order restores");
    let roundtrip = serde_json::to_value(runtime.checkpoint().expect("checkpoint")).expect("json");
    assert_eq!(
        roundtrip["draws"]["order"],
        serde_json::json!(["draw-1"]),
        "order must be rebuilt from answered draws"
    );
}

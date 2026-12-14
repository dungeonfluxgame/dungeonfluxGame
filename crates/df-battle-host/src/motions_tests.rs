use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use df_battle_script::{BattleConfig, BattleRuntime, FeedEvent, FlatGrid, WeaponClasses};
use df_battlefield::wire::MotionCueView;
use df_rig::WeaponClass;

use crate::models::read_manifest;
use crate::motions::{SrdWeaponClasses, battle_motions, cues_by_line, is_motion_clip};

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

/// A fighter and a wizard against the default monsters, with the shipped motion database, as an
/// arena starts it.
fn fight(seed: u64) -> BattleRuntime {
    let motions = battle_motions(&assets()).expect("the models manifest names a motion database");
    BattleRuntime::with_motions(
        BattleConfig {
            assets_root: assets(),
            seed,
            grid: Arc::new(FlatGrid::new(20, 20)),
            level_id: "motions".to_owned(),
            scene_id: "motions".to_owned(),
            preset: Some("default".to_owned()),
            party: vec![
                json!({ "id": "hero_fighter", "name": "Brannoch", "class": "fighter",
                    "build": "melee", "level": 3 }),
                json!({ "id": "hero_wizard", "name": "Orla", "class": "wizard",
                    "build": "evoker", "level": 3 }),
            ],
        },
        motions,
    )
    .expect("the battle starts")
}

/// Every event of the fight with the cues its line carries, by seq, and the final state.
fn played(seed: u64) -> (BTreeMap<u64, (FeedEvent, Vec<MotionCueView>)>, Value) {
    let runtime = fight(seed);
    let mut events = BTreeMap::new();
    for _ in 0..5000 {
        runtime.tick().expect("a tick");
        let snapshot = runtime.snapshot().expect("a snapshot");
        assert_eq!(snapshot.script_error, None, "a script failed");
        let mut cues = cues_by_line(&snapshot.feed);
        for event in &snapshot.feed {
            let shown = cues.remove(&event.seq).unwrap_or_default();
            events.insert(event.seq, (event.clone(), shown));
        }
        let state = snapshot.state.unwrap_or(Value::Null);
        if state["phase"] == json!("ended") {
            return (events, state);
        }
    }
    panic!("the fight did not end in 5000 ticks");
}

fn cue_of<'a>(cues: &'a [MotionCueView], actor: &Value) -> Option<&'a MotionCueView> {
    cues.iter()
        .find(|cue| Some(cue.actor.as_str()) == actor.as_str())
}

#[test]
fn a_fight_cues_motions_for_blows_answers_spells_falls_and_the_victory() {
    let (events, state) = played(19);
    let named = |name: &'static str| {
        events
            .values()
            .filter(move |(event, _)| event.name == name)
            .map(|(event, cues)| (&event.payload, cues.as_slice()))
    };
    // The default encounter's quadruped has its own controller. Even a
    // successful bite must leave the humanoid motion stream alone.
    let wolf = json!("wolf_3");
    assert!(named("attack_roll").any(|(payload, _)| payload["attacker"] == wolf));
    for (_, cues) in events.values() {
        assert!(cue_of(cues, &wolf).is_none());
        assert!(
            cues.iter()
                .all(|cue| cue.motion.as_deref() != Some("roll_dodge"))
        );
    }
    // A humanoid hit: the attacker strikes and the target does not answer.
    let (hit, cues) = named("attack_roll")
        .find(|(payload, _)| {
            payload["attacker"] != wolf
                && payload["hit"] == json!(true)
                && payload["spell"].is_null()
        })
        .expect("a weapon attack hits in the default fight");
    let blow = cue_of(cues, &hit["attacker"]).expect("the attacker of a hit has a cue");
    assert!(
        blow.release_ms
            .is_some_and(|release| release < blow.duration_ms)
    );
    assert_eq!(cue_of(cues, &hit["target"]), None, "a hit creature answers");
    // A miss on a standing creature: the blow, and the target's answer waiting for it.
    // Seed 19 only misses against the wolf. Exercise a humanoid pair too.
    let (duel, _) = played(1);
    let (blow, answer) = duel
        .values()
        .filter(|(e, _)| e.name == "attack_roll")
        .map(|(e, cues)| (&e.payload, cues.as_slice()))
        .filter(|(payload, _)| payload["hit"] == json!(false) && payload["spell"].is_null())
        .find_map(|(payload, cues)| {
            Some((
                cue_of(cues, &payload["attacker"])?,
                cue_of(cues, &payload["target"])?,
            ))
        })
        .expect("a missed weapon attack is answered in the default fight");
    let (release, peak) = (
        blow.release_ms.expect("a release"),
        answer.release_ms.unwrap_or(0),
    );
    assert!(
        answer.delay_ms == 0 || (answer.delay_ms + peak).abs_diff(release) <= 2,
        "the answer peaks at {} ms and the blow lands at {release} ms",
        answer.delay_ms + peak
    );
    assert_eq!(answer.target.as_deref(), Some(blow.actor.as_str()));
    // A spell: the caster casts.
    let cast = named("spell_cast")
        .find_map(|(payload, cues)| cue_of(cues, &payload["caster"]))
        .expect("a spell is cast and cued in the default fight");
    assert!(cast.motion.is_some() && cast.duration_ms > 0);
    // A drop to 0 hit points: the target falls.
    let fall = named("damage")
        .filter(|(payload, _)| {
            payload["hp_after"] == json!(0) && payload["hp_before"].as_u64() > Some(0)
        })
        .find_map(|(payload, cues)| cue_of(cues, &payload["target"]))
        .expect("a creature drops and its fall is cued");
    assert!(
        matches!(fall.motion.as_deref(), Some("knockdown" | "death_collapse")),
        "a fall plays {:?}",
        fall.motion
    );
    // The victory: on the last line shown, one cue for each winner still up.
    let winner = state["winner"].as_str().expect("a winner");
    let (_, last) = events.values().next_back().expect("the feed has events");
    let cheers: Vec<&MotionCueView> = last
        .iter()
        .filter(|cue| cue.motion.as_deref() == Some("victory"))
        .collect();
    assert!(!cheers.is_empty(), "no one of {winner} cheers: {last:?}");
    assert!(cheers.iter().all(|c| c.variation <= 1));
    assert!(cheers.windows(2).all(|p| p[0].variation != p[1].variation));
    // Every cue is numbered once, in order.
    let ids: Vec<u64> = events
        .values()
        .flat_map(|(_, cues)| cues.iter().map(|cue| cue.id))
        .collect();
    assert!(
        ids.windows(2).all(|pair| pair[0] < pair[1]),
        "cue ids repeat"
    );
}

#[test]
fn the_same_seed_cues_the_same_motions() {
    let cues = |events: BTreeMap<u64, (FeedEvent, Vec<MotionCueView>)>| -> Vec<MotionCueView> {
        events.into_values().flat_map(|(_, cues)| cues).collect()
    };
    let first = cues(played(19).0);
    assert!(!first.is_empty());
    assert_eq!(cues(played(19).0), first);
}

#[test]
fn a_combatant_fights_with_the_class_of_the_weapon_it_holds() {
    let weapons = SrdWeaponClasses;
    let armed = json!({ "attacks": [{ "id": "longsword", "weapon": "longsword" }] });
    assert_eq!(weapons.equipped(&armed), Some(WeaponClass::OneHandedBlade));
    let natural = json!({ "attacks": [{ "id": "bite", "natural": true }] });
    assert_eq!(weapons.equipped(&natural), None);
    assert_eq!(weapons.of_weapon("longbow"), Some(WeaponClass::Bow));
    assert_eq!(weapons.of_weapon("bite"), None);
}

#[test]
fn the_models_route_lists_the_database_clips_and_nothing_else() {
    let manifest = read_manifest(&assets()).expect("the models manifest is readable");
    let index = &manifest.motions.as_ref().expect("a motion database").index;
    assert!(crate::models::model_files(&manifest).contains(&index.as_str()));
    let listed: serde_json::Value = serde_json::from_slice(
        &std::fs::read(assets().join("models").join(index)).expect("the index is readable"),
    )
    .expect("the index is JSON");
    let file = listed["clips"][0]["file"].as_str().expect("a clip file");
    assert!(is_motion_clip(&assets(), &manifest, file));
    assert!(!is_motion_clip(
        &assets(),
        &manifest,
        "../scripts/turns.lua"
    ));
    assert!(!is_motion_clip(&assets(), &manifest, "models.json"));
}

#[test]
fn a_new_index_adds_takes_without_changing_an_existing_battle() {
    let tmp = tempfile::tempdir().unwrap();
    let models = assets().join("models");
    let manifest = read_manifest(&assets()).unwrap();
    let file = manifest.motions.as_ref().unwrap().index.as_str();
    let mut db: Value = serde_json::from_slice(&std::fs::read(models.join(file)).unwrap()).unwrap();
    let folder = tmp.path().join("models");
    std::fs::create_dir_all(folder.join("motions")).unwrap();
    let index = folder.join(file);
    let mut records: Vec<_> = db["clips"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["move"] == "dance_clap_sidestep")
        .take(2)
        .cloned()
        .collect();
    assert_eq!(records.len(), 2);
    for record in &records {
        let name = record["file"].as_str().unwrap();
        std::fs::copy(models.join(name), folder.join(name)).unwrap();
    }
    let second = records.pop().unwrap();
    let name = second["file"].as_str().unwrap();
    db["clips"] = json!(records);
    std::fs::write(&index, db.to_string()).unwrap();
    std::fs::copy(models.join("manifest.json"), folder.join("manifest.json")).unwrap();
    let running = battle_motions(tmp.path()).unwrap();
    assert!(!is_motion_clip(tmp.path(), &manifest, name));
    db["clips"].as_array_mut().unwrap().push(second.clone());
    std::fs::write(&index, db.to_string()).unwrap();
    assert!(is_motion_clip(tmp.path(), &manifest, name));
    assert_eq!(battle_motions(tmp.path()).unwrap().clip_files().count(), 2);
    assert_eq!(running.clip_files().count(), 1);
}

#[test]
fn a_hidden_events_cues_ride_the_line_before_it() {
    let cue = |id: u64| {
        json!({ "id": id, "actor": "hero", "move": "victory", "variation": 0, "loop": false,
            "stop": false, "delay_ms": 0, "duration_ms": 900 })
    };
    let event = |seq: u64, name: &str, cues: Vec<Value>| FeedEvent {
        seq,
        name: name.to_owned(),
        payload: json!({ "motions": cues }),
    };
    let feed = [
        event(1, "turn_end", vec![cue(1)]),
        event(2, "damage", vec![cue(2)]),
        event(3, "turn_end", vec![cue(3)]),
    ];
    let lines = cues_by_line(&feed);
    let ids = |seq: u64| -> Vec<u64> { lines[&seq].iter().map(|cue| cue.id).collect() };
    assert_eq!(lines.len(), 1, "a cue before any shown line has no line");
    assert_eq!(ids(2), [2, 3]);
}

// TODO(DEV-12): a cue whose actor the party cannot see is left out of the party's view.
// TODO(DEV-12): a battle restored from a checkpoint keeps its cues and goes on numbering them.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;

use df_battle_script::BattleSnapshot;
use df_battlefield::models::{AnimState, Motion, Procedural};
use df_battlefield::wire::{CombatantVisual, MODELS_MANIFEST_FILE, custom_model_address};

use crate::custom_model::{CustomModelError, CustomModelStore, validate_custom_glb};
use crate::dice::DicePoll;
use crate::models::{
    Acting, MODELS_DIRECTORY, ModelTiming, MoveHold, TimingContext, model_files, read_manifest,
};

/// The battle assets folder.
fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

#[test]
fn the_models_manifest_is_whole_and_every_file_it_lists_is_on_disk() {
    let manifest = read_manifest(&assets()).expect("the models manifest is readable and whole");
    let files = model_files(&manifest);
    assert_eq!(files[0], MODELS_MANIFEST_FILE);
    for file in files {
        let path = assets().join(MODELS_DIRECTORY).join(file);
        assert!(path.is_file(), "{} is listed but missing", path.display());
    }
}

#[test]
fn the_party_of_six_has_models_and_tamsin_keeps_her_sprite() {
    let manifest = read_manifest(&assets()).expect("the models manifest is readable");
    // Each stands as tall as its hero sheet's species at its size (data/heights.json).
    for (character, height_m) in [
        ("maren", 1.75),
        ("kaelen", 1.75),
        ("wren", 1.4),
        ("vex", 1.1),
        ("lyra", 1.75),
        ("bram", 1.95),
    ] {
        assert_eq!(manifest.character_for_art(character), Some(character));
        assert_eq!(manifest.characters[character].height_m(), Some(height_m));
    }
    assert_eq!(manifest.character_for_art("tamsin"), None);
}

#[test]
fn states_without_a_clip_fall_back_by_name() {
    let manifest = read_manifest(&assets()).expect("the models manifest is readable");
    let critical = manifest
        .resolve(AnimState::Critical)
        .expect("critical plays");
    assert_eq!(critical.motion, Motion::Clip("axe_chop".to_owned()));
    assert_eq!(critical.fallbacks, vec![AnimState::Critical]);
    let thrown = manifest.resolve(AnimState::Thrown).expect("thrown plays");
    assert_eq!(thrown.motion, Motion::Clip("throw_weapon".to_owned()));
    assert!(thrown.fallbacks.is_empty());
    let parry = manifest.resolve(AnimState::Parry).expect("parry plays");
    assert_eq!(parry.motion, Motion::Clip("sword_parry".to_owned()));
    assert!(parry.fallbacks.is_empty());
    let dodge = manifest.resolve(AnimState::Dodge).expect("dodge plays");
    assert_eq!(dodge.motion, Motion::Clip("stand_dodge".to_owned()));
    assert!(dodge.fallbacks.is_empty());
    let prone = manifest.resolve(AnimState::Prone).expect("prone plays");
    assert_eq!(prone.motion, Motion::Procedural(Procedural::Lie));
    let cast = manifest.resolve(AnimState::Cast).expect("cast plays");
    assert_eq!(cast.motion, Motion::Clip("cast".to_owned()));
    assert!(cast.fallbacks.is_empty());
}

#[test]
fn files_the_manifest_does_not_list_are_not_served() {
    let manifest = read_manifest(&assets()).expect("the models manifest is readable");
    let files = model_files(&manifest);
    for refused in [
        "models.json",
        "maren/maren.glb",
        "maren/maren-walking.glb",
        "../vfx/manifest.json",
    ] {
        assert!(!files.contains(&refused), "{refused} must not be served");
    }
}

/// A battle of Maren (`hero-6`, modelled) and Tamsin (`hero-5`, a sprite) whose feed is `feed`.
fn party_snapshot(feed: serde_json::Value) -> BattleSnapshot {
    opening_snapshot("hero-6", "x", feed)
}

fn opening_snapshot(id: &str, kind: &str, feed: serde_json::Value) -> BattleSnapshot {
    let hero = |id: &str, name: &str, col: u16| {
        json!({
            "entity": format!("{id}v1"),
            "components": {
                "Combatant": { "id": id, "name": name, "side": "heroes",
                    "kind": if id == "hero-5" { "x" } else { kind },
                    "level": 1, "size": "medium" },
                "Position": { "col": col, "row": 0 },
                "Health": { "hp": 10, "max": 10, "temp": 0 },
            }
        })
    };
    serde_json::from_value(json!({
        "grid": { "cols": 14, "rows": 4, "blocked": [] },
        "combatants": [hero(id, "Maren", 12), hero("hero-5", "Tamsin", 12)],
        "turn": null,
        "state": null,
        "feed": feed,
        "reload": { "count": 0, "error": null },
        "script_error": null,
    }))
    .expect("a snapshot")
}

/// A move by `who` along `squares` squares of row 0, as event `seq`.
fn walked(seq: u64, who: &str, squares: u16) -> serde_json::Value {
    let path: Vec<_> = (1..=squares)
        .map(|col| json!({ "col": col, "row": 0 }))
        .collect();
    json!({ "seq": seq, "name": "move", "payload": { "who": who, "path": path } })
}

fn cast(seq: u64, who: &str) -> serde_json::Value {
    json!({ "seq": seq, "name": "spell_cast",
        "payload": { "caster": who, "spell": "fire_bolt", "targets": [] } })
}

#[test]
fn opening_fighter_and_archer_hold_their_actual_rigged_walks() {
    let timing = ModelTiming::read(&assets()).unwrap();
    for id in ["hero_fighter", "hero_archer"] {
        let snapshot = opening_snapshot(id, "fighter", json!([walked(1, id, 4)]));
        let acting = timing.acting(&snapshot, 0).expect("opening walk held");
        assert_eq!(acting.squares, 4);
        assert!(acting.ms > 2000, "{id} {acting:?}");
    }
}

#[test]
fn a_diagonal_move_holds_until_the_last_braking_step() {
    let timing = ModelTiming::read(&assets()).unwrap();
    let mut event = walked(1, "hero-6", 4);
    event["payload"]["from"] = json!({"col":0,"row":0});
    let straight = timing
        .acting(&party_snapshot(json!([event.clone()])), 0)
        .unwrap();
    for cell in event["payload"]["path"].as_array_mut().unwrap() {
        cell["row"] = cell["col"].clone();
    }
    let diagonal = timing.acting(&party_snapshot(json!([event])), 0).unwrap();
    assert_eq!(straight.squares, diagonal.squares);
    assert!(diagonal.ms > straight.ms + 500);
}

#[test]
fn a_modelled_move_and_cast_hold_the_ticks_for_their_pace_and_a_sprite_does_not() {
    let timing = ModelTiming::read(&assets()).expect("the models read");
    let twelve = party_snapshot(json!([walked(1, "hero-6", 12)]));
    let moved = timing.acting(&twelve, 0).expect("Maren walks");
    let cast_snapshot = party_snapshot(json!([cast(1, "hero-6")]));
    let cast_ms = timing.acting(&cast_snapshot, 0).expect("Maren casts").ms;
    let both = party_snapshot(json!([walked(1, "hero-6", 12), cast(2, "hero-6")]));
    let walked_and_cast = timing.acting(&both, 0).expect("Maren walks, then casts");
    let three = party_snapshot(json!([walked(1, "hero-6", 3)]));
    let two = party_snapshot(json!([walked(1, "hero-6", 2)]));
    let three_ms = timing.acting(&three, 0).expect("Maren runs").ms;
    let two_ms = timing.acting(&two, 0).expect("Maren walks").ms;
    assert_eq!(moved.who, "hero-6");
    assert_eq!(moved.squares, 12);
    // 12 squares run at 360-1200 ms a square: past the 1.2 s tick that overran.
    assert!((12 * 360..=12 * 1200).contains(&moved.ms), "{moved:?}");
    assert!((1500..=1800).contains(&cast_ms), "cast {cast_ms} ms");
    assert!(walked_and_cast.ms.abs_diff(moved.ms + cast_ms) <= 1);
    assert!((2 * 360..=2 * 1200).contains(&two_ms));
    assert!((3 * 360..=3 * 1200).contains(&three_ms));
    // A swing holds for the bought clip's window at its speed, not the whole clip.
    let swung = party_snapshot(json!([{ "seq": 1, "name": "attack_roll",
        "payload": { "attacker": "hero-6", "target": "hero-5", "mode": "melee", "hit": true } }]));
    let swing_ms = timing.acting(&swung, 0).expect("Maren swings").ms;
    assert!((1200..=1600).contains(&swing_ms), "swing {swing_ms} ms");
    // Tamsin is drawn as her sprite and keeps the ticks' own pace; events counted before are not
    // counted again.
    let tamsin = party_snapshot(json!([walked(1, "hero-5", 12), cast(2, "hero-5")]));
    assert_eq!(timing.acting(&tamsin, 0), None);
    assert_eq!(timing.acting(&both, 2), None);
}

#[test]
fn a_move_hold_holds_once_for_new_events_and_ends_once() {
    let timing = ModelTiming::read(&assets()).expect("the models read");
    let snapshot = party_snapshot(json!([walked(1, "hero-6", 4)]));
    let start = Instant::now();
    let mut hold = MoveHold::default();
    assert_eq!(hold.poll(start), DicePoll::Free);
    let Some(Acting { ms, .. }) = hold.note(&timing, &snapshot, start) else {
        panic!("a modelled move holds");
    };
    assert_eq!(hold.note(&timing, &snapshot, start), None);
    assert_eq!(hold.poll(start), DicePoll::Held);
    let end = start + Duration::from_millis(u64::from(ms));
    assert_eq!(hold.poll(end - Duration::from_millis(1)), DicePoll::Held);
    assert_eq!(hold.poll(end), DicePoll::Resumed);
    assert_eq!(hold.poll(end), DicePoll::Free);
    // A battle begun again counts its events from 1 again.
    let mut longer = party_snapshot(json!([walked(1, "hero-6", 4), walked(2, "hero-6", 4)]));
    assert!(hold.note(&timing, &longer, end).is_some());
    longer.feed.truncate(1);
    assert!(hold.note(&timing, &longer, end).is_some());
    hold.clear();
    assert_eq!(hold.poll(end), DicePoll::Free);
}

#[test]
fn after_a_seek_the_move_hold_counts_only_the_step_played_from_there() {
    let timing = ModelTiming::read(&assets()).expect("the models read");
    let now = Instant::now();
    // The recording: Maren ran ten squares (event 1), then walks two (event 2).
    let moved_to = party_snapshot(json!([walked(1, "hero-6", 10)]));
    let played_on = party_snapshot(json!([walked(1, "hero-6", 10), walked(2, "hero-6", 2)]));
    // Forgetting everything counts the old run with the new walk: the wrong, long hold.
    let mut forgetful = MoveHold::default();
    forgetful.clear();
    let wrong = forgetful
        .note(&timing, &played_on, now)
        .expect("a modelled move holds");
    assert_eq!(wrong.squares, 12);
    // A seek counts what it moved to as seen, so the next step holds for its own walk.
    let mut hold = MoveHold::default();
    assert!(hold.note(&timing, &moved_to, now).is_some());
    hold.clear_to(1);
    assert_eq!(
        hold.poll(now),
        DicePoll::Free,
        "the seek drops the old hold"
    );
    let acting = hold
        .note(&timing, &played_on, now)
        .expect("the step's own move holds");
    assert_eq!((acting.who.as_str(), acting.squares), ("hero-6", 2));
}

#[test]
fn stationary_attack_with_dice_hold_suppresses_redundant_zero_square_move_hold() {
    let timing = ModelTiming::read(&assets()).expect("the models read");
    let now = Instant::now();
    let stationary_attack = party_snapshot(json!([{
        "seq": 1,
        "name": "attack_roll",
        "payload": { "attacker": "hero-6", "target": "hero-5", "mode": "melee", "hit": true }
    }]));
    let mut hold = MoveHold::default();
    assert_eq!(
        hold.note_with_dice_hold(&timing, &stationary_attack, 2_400, now),
        None,
        "dice hold already covers stationary attack animation"
    );
    assert_eq!(hold.poll(now), DicePoll::Free);

    // A walk + attack (`squares > 0`) still holds even when a dice hold also starts.
    let walk_and_attack = party_snapshot(json!([
        {
            "seq": 1,
            "name": "attack_roll",
            "payload": { "attacker": "hero-6", "target": "hero-5", "mode": "melee", "hit": true }
        },
        walked(2, "hero-6", 3),
        {
            "seq": 3,
            "name": "attack_roll",
            "payload": { "attacker": "hero-6", "target": "hero-5", "mode": "melee", "hit": true }
        }
    ]));
    let acting = hold
        .note_with_dice_hold(&timing, &walk_and_attack, 2_400, now)
        .expect("moving attack still holds for its walk");
    assert_eq!(acting.squares, 3);
    assert_eq!(hold.poll(now), DicePoll::Held);

    // A stationary cast without any dice roll (`dice_hold_ms == 0`) still holds normally.
    let mut cast_hold = MoveHold::default();
    let cast_only = party_snapshot(json!([cast(1, "hero-6")]));
    let cast_acting = cast_hold
        .note_with_dice_hold(&timing, &cast_only, 0, now)
        .expect("non-rolled cast keeps its animation hold");
    assert_eq!(cast_acting.squares, 0);
    assert!(cast_acting.ms > 0);
}

#[test]
fn custom_model_validation_store_and_profile_timing_work_end_to_end() {
    let assets_dir = assets();
    assert_eq!(
        validate_custom_glb(b"not-a-glb", &assets_dir).unwrap_err(),
        CustomModelError::InvalidGlbHeader
    );
    assert_eq!(
        validate_custom_glb(&[], &assets_dir).unwrap_err(),
        CustomModelError::EmptyInput
    );

    let maren_glb = std::fs::read(assets_dir.join("models/maren/maren-rigged.glb"))
        .expect("maren rigged glb on disk");
    let stored = validate_custom_glb(&maren_glb, &assets_dir).expect("valid Mixamo GLB");
    assert!(stored.matched_bones >= 15);
    assert!(stored.raw_height > 0.0);
    assert!(stored.raw_hip_height > 0.0);

    let store = CustomModelStore::new();
    store.insert("arena1", "hero-5", stored);
    assert!(store.has("arena1", "hero-5"));
    assert_eq!(
        store.get("arena1", "hero-5").map(|m| m.glb_bytes.len()),
        Some(maren_glb.len())
    );
    let hip_m = store
        .hip_height_m(
            "arena1",
            "hero-5",
            Some("elf"),
            df_battlefield::wire::CreatureSize::Medium,
        )
        .expect("hip height computed");
    assert!((0.7..=1.2).contains(&hip_m), "elf hip height {hip_m}");

    // Tamsin (`hero-5`) normally has no built-in 3D model, so without context `acting` returns
    // None; with a custom `.glb` and monk/elf profile, `acting_with_context` times her walk & blow.
    let timing = ModelTiming::read(&assets_dir).expect("timing reads");
    let tamsin_turn = party_snapshot(json!([
        walked(1, "hero-5", 2),
        {
            "seq": 2,
            "name": "attack_roll",
            "payload": { "attacker": "hero-5", "target": "hero-6", "mode": "melee", "hit": true }
        }
    ]));
    assert_eq!(timing.acting(&tamsin_turn, 0), None);

    let mut visuals = BTreeMap::new();
    visuals.insert(
        "hero-5".to_owned(),
        CombatantVisual {
            model_url: Some(custom_model_address("arena1", "hero-5")),
            class_id: Some("monk".to_owned()),
            species_id: Some("elf".to_owned()),
            anim_style: Some("monk".to_owned()),
            ..CombatantVisual::default()
        },
    );
    let context = TimingContext {
        level: "arena1",
        visuals: &visuals,
        custom_models: Some(&store),
    };
    let acting = timing
        .acting_with_context(&tamsin_turn, 0, Some(&context))
        .expect("custom 3D hero is timed");
    assert_eq!(acting.who, "hero-5");
    assert_eq!(acting.squares, 2);
    assert!(acting.ms >= 1500, "walk + monk strike ms={}", acting.ms);

    store.clear_level("arena1");
    assert!(!store.has("arena1", "hero-5"));
}

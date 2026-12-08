//! The public runtime: a saved rules module changes the next action, a broken save keeps the last
//! good code and reports its file and line, a reset replays the fight, and the game's heroes reach
//! the scripts as `battle.party`.
use df_battle_script::{BattleConfig, BattleRuntime, BattleSnapshot, FlatGrid};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// A copy of the fixture scripts the test may edit, removed when dropped.
struct ScratchAssets(PathBuf);

impl ScratchAssets {
    fn copy(name: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&root);
        copy_folder(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
            &root,
        );
        Self(root)
    }

    fn write(&self, file: &str, source: &str) {
        std::fs::write(self.0.join(file), source).unwrap();
    }
}

impl Drop for ScratchAssets {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn start(assets: &ScratchAssets) -> BattleRuntime {
    start_with_party(assets, Vec::new())
}

fn start_with_party(assets: &ScratchAssets, party: Vec<serde_json::Value>) -> BattleRuntime {
    BattleRuntime::new(BattleConfig {
        assets_root: assets.0.clone(),
        seed: 11,
        grid: Arc::new(FlatGrid::new(8, 8)),
        level_id: "test_level".to_owned(),
        scene_id: "test_scene".to_owned(),
        preset: None,
        party,
    })
    .unwrap()
}

fn hit_points(snapshot: &BattleSnapshot) -> Vec<i64> {
    snapshot
        .combatants
        .iter()
        .map(|combatant| combatant.components["Health"]["hp"].as_i64().unwrap())
        .collect()
}

#[test]
fn a_saved_rules_module_is_used_by_the_next_action_and_a_broken_save_keeps_the_old_code() {
    let assets = ScratchAssets::copy("reload_mid_battle");
    let battle = start(&assets);
    battle.tick().unwrap();
    assert_eq!(hit_points(&battle.snapshot().unwrap()), [30, 27]);

    assets.write(
        "rules/damage.lua",
        "return { amount = function() return 5 end } -- edited\n",
    );
    battle.tick().unwrap();
    let after_edit = battle.snapshot().unwrap();
    assert_eq!(hit_points(&after_edit), [25, 27]);
    assert_eq!(after_edit.reload.count, 1);
    assert_eq!(after_edit.reload.error, None);

    assets.write(
        "rules/damage.lua",
        "return { amount = function() return 9 end\n",
    );
    battle.tick().unwrap();
    let after_break = battle.snapshot().unwrap();
    assert_eq!(hit_points(&after_break), [25, 22]);
    assert_eq!(after_break.reload.count, 1);
    let error = after_break.reload.error.unwrap();
    assert!(error.starts_with("rules/damage.lua:2:"), "{error}");

    assets.write(
        "rules/damage.lua",
        "return { amount = function() return 1 end }\n",
    );
    battle.tick().unwrap();
    let after_fix = battle.snapshot().unwrap();
    assert_eq!(hit_points(&after_fix), [24, 22]);
    assert_eq!(
        after_fix.reload,
        df_battle_script::ReloadStatus {
            count: 2,
            error: None
        }
    );
    assert_eq!(after_fix.feed.len(), 4);
}

#[test]
fn a_reset_replays_the_same_fight_from_the_start() {
    let assets = ScratchAssets::copy("reset_replays");
    let battle = start(&assets);
    battle.step().unwrap();
    battle.step().unwrap();
    let first = battle.snapshot().unwrap();

    battle.reset().unwrap();
    battle.step().unwrap();
    battle.step().unwrap();
    let again = battle.snapshot().unwrap();

    assert_eq!(hit_points(&again), hit_points(&first));
    assert_eq!(again.turn, first.turn.map(|_| again.turn.clone().unwrap()));
    assert_eq!(again.feed.len(), 2);
    assert_eq!(again.feed[0].seq, 1);
}

#[test]
fn a_script_error_is_in_the_snapshot_and_the_next_tick_after_a_fix_recovers() {
    let assets = ScratchAssets::copy("script_error");
    let battle = start(&assets);
    assets.write(
        "scripts/turns.lua",
        &std::fs::read_to_string(assets.0.join("scripts/turns.lua"))
            .unwrap()
            .replace("rules.end_turn()", "rules.no_such_call()"),
    );

    let failed = battle.tick().unwrap_err();
    let snapshot = battle.snapshot().unwrap();

    assert!(failed.to_string().contains("no_such_call"), "{failed}");
    assert!(
        snapshot
            .script_error
            .unwrap()
            .starts_with("scripts/turns.lua:")
    );
}

#[test]
fn the_party_is_in_battle_party_unchanged_before_start_and_after_a_reset() {
    let assets = ScratchAssets::copy("party_resource");
    let turns = std::fs::read_to_string(assets.0.join("scripts/turns.lua"))
        .unwrap()
        .replace(
            "    rules.begin(encounter)",
            "    host.event(\"party\", { heroes = ecs.get_resource(\"battle.party\") })
             rules.begin(encounter)",
        );
    assets.write("scripts/turns.lua", &turns);
    let sheet = serde_json::json!({
        "name": "Brin",
        "class": "fighter",
        "level": 3,
        "hit_points": { "current": 28, "maximum": 28 },
        "attacks": [{ "name": "Longsword", "bonus": 5 }],
    });

    let battle = start_with_party(&assets, vec![sheet.clone()]);
    let first = battle.snapshot().unwrap();
    battle.reset().unwrap();
    let again = battle.snapshot().unwrap();

    for snapshot in [first, again] {
        assert_eq!(snapshot.feed[0].name, "party");
        assert_eq!(
            snapshot.feed[0].payload["heroes"],
            serde_json::json!([sheet])
        );
    }
}

#[test]
fn fixing_a_module_that_failed_under_pcall_reloads_its_dependents_and_clears_the_error() {
    let assets = ScratchAssets::copy("failed_dependency");
    std::fs::create_dir_all(assets.0.join("data")).unwrap();
    assets.write("data/slice.lua", "return { bonus = 2\n");
    assets.write(
        "rules/damage.lua",
        "local ok, slice = pcall(require, \"data.slice\")\n\
         return { amount = function() return 3 + (ok and slice.bonus or 0) end }\n",
    );
    let battle = start(&assets);
    battle.tick().unwrap();
    assert_eq!(hit_points(&battle.snapshot().unwrap()), [30, 27]);

    assets.write("data/slice.lua", "return { bonus = 2 -- still broken\n");
    battle.tick().unwrap();
    let still_broken = battle.snapshot().unwrap();
    assert_eq!(hit_points(&still_broken), [27, 27]);
    let error = still_broken.reload.error.unwrap();
    assert!(error.starts_with("data/slice.lua:"), "{error}");

    assets.write("data/slice.lua", "return { bonus = 2 }\n");
    battle.tick().unwrap();
    let fixed = battle.snapshot().unwrap();
    assert_eq!(hit_points(&fixed), [27, 22]);
    assert_eq!(fixed.reload.error, None);
}

#[test]
fn a_saved_module_reloads_once_from_a_fresh_chunk_and_forgets_its_old_locals() {
    let assets = ScratchAssets::copy("fresh_chunk");
    let counter = "local runs = 0\n\
                   host.event(\"damage_module_loaded\", {})\n\
                   return { amount = function() runs = runs + 1; return runs end }\n";
    assets.write("rules/damage.lua", counter);
    let battle = start(&assets);
    battle.tick().unwrap();
    battle.tick().unwrap();
    assert_eq!(hit_points(&battle.snapshot().unwrap()), [28, 29]);

    assets.write("rules/damage.lua", &format!("{counter}-- edited\n"));
    battle.tick().unwrap();

    let snapshot = battle.snapshot().unwrap();
    assert_eq!(hit_points(&snapshot), [28, 28]);
    let loads = snapshot
        .feed
        .iter()
        .filter(|event| event.name == "damage_module_loaded")
        .count();
    assert_eq!(loads, 2);
}

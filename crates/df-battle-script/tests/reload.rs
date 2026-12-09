//! The public runtime: a saved rules module changes the next action, a broken save keeps the last
//! good code and reports its file and line, a reset replays the fight, and the game's heroes reach
//! the scripts as `battle.party`.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use df_battle_script::{BattleConfig, BattleRuntime, BattleSnapshot, FlatGrid};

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

#[test]
fn a_file_no_module_came_from_is_no_reload_and_a_deleted_module_reloads_its_dependents() {
    let assets = ScratchAssets::copy("deleted_and_unused");
    std::fs::create_dir_all(assets.0.join("data")).unwrap();
    assets.write("data/bonus.lua", "return { amount = 2 }\n");
    assets.write(
        "rules/damage.lua",
        "local ok, bonus = pcall(require, \"data.bonus\")\n\
         return { amount = function() return 3 + (ok and bonus.amount or 0) end }\n",
    );
    let battle = start(&assets);
    battle.tick().unwrap();
    assert_eq!(hit_points(&battle.snapshot().unwrap()), [30, 25]);

    // Saved, never required: nothing that runs changed.
    assets.write("rules/tests/new_test.lua", "return {}\n");
    battle.tick().unwrap();
    let unused = battle.snapshot().unwrap();
    assert_eq!(unused.reload.count, 0);
    assert_eq!(hit_points(&unused), [25, 25]);

    // Deleted: the module is dropped and its dependent loads again without it.
    std::fs::remove_file(assets.0.join("data/bonus.lua")).unwrap();
    battle.tick().unwrap();
    let deleted = battle.snapshot().unwrap();
    assert_eq!(deleted.reload.count, 1);
    assert_eq!(deleted.reload.error, None);
    assert_eq!(hit_points(&deleted), [25, 22]);

    // A deleted module that is still required keeps the last good code and says why.
    std::fs::remove_file(assets.0.join("rules/damage.lua")).unwrap();
    battle.tick().unwrap();
    let refused = battle.snapshot().unwrap();
    assert_eq!(refused.reload.count, 1);
    let error = refused.reload.error.clone().unwrap();
    assert!(error.contains("rules.damage"), "{error}");
    assert_eq!(hit_points(&refused), [22, 22]);
}

/// A copy of the real battle scripts and data the test may edit, removed when dropped.
fn real_assets(name: &str) -> ScratchAssets {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    let battle = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle");
    for folder in ["rules", "data", "scripts", "scenes"] {
        copy_folder(&battle.join(folder), &root.join(folder));
    }
    ScratchAssets(root)
}

fn goblins(snapshot: &BattleSnapshot) -> Vec<&BTreeMap<String, serde_json::Value>> {
    snapshot
        .combatants
        .iter()
        .filter(|combatant| combatant.components["Combatant"]["kind"] == "goblin")
        .map(|combatant| &combatant.components)
        .collect()
}

#[test]
fn a_saved_stat_block_reaches_the_battle_in_progress_and_keeps_the_damage_taken() {
    let assets = real_assets("stat_refresh");
    let battle = BattleRuntime::new(BattleConfig {
        assets_root: assets.0.clone(),
        seed: 7,
        grid: Arc::new(FlatGrid::new(20, 20)),
        level_id: "test_level".to_owned(),
        scene_id: "test_scene".to_owned(),
        preset: Some("default".to_owned()),
        party: Vec::new(),
    })
    .unwrap();
    for _ in 0..4 {
        battle.step().unwrap();
    }
    let before = battle.snapshot().unwrap();
    assert_eq!(before.script_error, None);
    let hit_points_before: Vec<i64> = goblins(&before)
        .iter()
        .map(|goblin| goblin["Health"]["hp"].as_i64().unwrap())
        .collect();
    assert_eq!(hit_points_before.len(), 2);

    let file = "data/monsters/cr_1_4.lua";
    let source = std::fs::read_to_string(assets.0.join(file)).unwrap();
    let edited = source.replacen(
        "ac = 15, hp = 10, hit_dice = \"3d6\"",
        "ac = 17, hp = 14, hit_dice = \"3d6\"",
        1,
    );
    assert_ne!(edited, source, "the goblin's stat line is in the file");
    assets.write(file, &edited);
    // A query sees every save before it answers, as a tick does.
    battle
        .query("inspect", serde_json::json!({ "col": 0, "row": 0 }))
        .unwrap();
    let after = battle.snapshot().unwrap();
    assert_eq!(after.reload.error, None);
    assert_eq!(after.reload.count, before.reload.count + 1);
    for (goblin, hp_before) in goblins(&after).iter().zip(hit_points_before) {
        assert_eq!(goblin["Stats"]["ac"], 17);
        assert_eq!(goblin["Health"]["max"], 14);
        let expected = if hp_before > 0 { hp_before + 4 } else { 0 };
        assert_eq!(goblin["Health"]["hp"], expected, "the damage taken stays");
        assert_eq!(goblin["Derived"]["ac"], 17);
    }
}

#[test]
fn a_data_reload_mid_battle_with_downed_and_dead_combatants_refreshes_and_stands() {
    let assets = real_assets("refresh_mid_battle");
    let sheet = |name: &str| {
        // A level 1 Fighter sheet as the game writes it (rules/sheet.lua).
        serde_json::json!({
            "id": name.to_lowercase(), "name": name, "class": "Fighter", "level": 1,
            "size": "medium", "armor_class": { "value": 16 }, "hit_points": { "maximum": 12 },
            "speed_feet": 30, "proficiency_bonus": 2,
            "ability_scores": { "str": 16, "dex": 12, "con": 14, "int": 10, "wis": 10, "cha": 10 },
            "ability_modifiers": { "str": 3, "dex": 1, "con": 2, "int": 0, "wis": 0, "cha": 0 },
            "saving_throws": { "str": 5, "dex": 1, "con": 4, "int": 0, "wis": 0, "cha": 0 },
            "initiative_modifier": { "value": 1 }, "skills": { "athletics": 5 },
            "skill_proficiencies": { "athletics": "class" }, "expertise": {},
            "attacks": [{
                "id": "longsword", "name": "Longsword", "kind": "melee", "attack_bonus": 5,
                "damage": "1d8+3", "damage_type": "slashing", "ability": "str"
            }],
            "class_features": {}, "species_traits": {}, "limited_uses": {}, "weapon_masteries": {},
            "critical_range": [20],
        })
    };
    let battle = BattleRuntime::new(BattleConfig {
        assets_root: assets.0.clone(),
        seed: 19,
        grid: Arc::new(FlatGrid::new(20, 20)),
        level_id: "test_level".to_owned(),
        scene_id: "test_scene".to_owned(),
        preset: Some("heroes_fall".to_owned()),
        party: vec![sheet("Brin"), sheet("Tamsin")],
    })
    .unwrap();
    let down = |snapshot: &BattleSnapshot| {
        snapshot
            .combatants
            .iter()
            .filter(|combatant| combatant.components["Health"]["hp"] == 0)
            .count()
    };
    let mut before = battle.snapshot().unwrap();
    for _ in 0..400 {
        if down(&before) >= 2
            || before
                .state
                .as_ref()
                .is_some_and(|state| state["phase"] == "ended")
        {
            break;
        }
        battle.step().unwrap();
        before = battle.snapshot().unwrap();
    }
    assert_eq!(before.script_error, None);
    assert!(down(&before) >= 1, "someone is down before the reload");

    let file = "data/monsters/cr_2.lua";
    let source = std::fs::read_to_string(assets.0.join(file)).unwrap();
    let edited = source.replacen("ac = 13, hp = 67,", "ac = 14, hp = 71,", 1);
    assert_ne!(edited, source, "the berserker's stat line is in the file");
    assets.write(file, &edited);
    battle
        .query("inspect", serde_json::json!({ "col": 0, "row": 0 }))
        .unwrap();

    let after = battle.snapshot().unwrap();
    assert_eq!(after.reload.error, None, "the reload stands");
    let skipped: Vec<_> = after
        .feed
        .iter()
        .filter(|event| event.name == "stats_refresh_skipped")
        .map(|event| event.payload.to_string())
        .collect();
    assert!(
        skipped.is_empty(),
        "every combatant is rebuilt: {skipped:?}"
    );
    assert_eq!(after.reload.count, before.reload.count + 1);
    let pairs = before.combatants.iter().zip(&after.combatants);
    for (was, now) in pairs {
        let (was, now) = (&was.components, &now.components);
        if now["Combatant"]["kind"] == "berserker" {
            assert_eq!(now["Stats"]["ac"], 14);
            assert_eq!(now["Health"]["max"], 71);
            let hp_before = was["Health"]["hp"].as_i64().unwrap();
            let expected = if hp_before > 0 { hp_before + 4 } else { 0 };
            assert_eq!(now["Health"]["hp"], expected, "down stays down");
        } else {
            assert_eq!(
                now["Health"], was["Health"],
                "a hero's sheet did not change"
            );
            assert_eq!(now["Stats"], was["Stats"]);
        }
    }
}

#[test]
fn a_failed_reload_hook_clears_on_the_next_good_reload_but_a_file_that_did_not_load_stays() {
    let assets = ScratchAssets::copy("hook_failure_clears");
    std::fs::create_dir_all(assets.0.join("data")).unwrap();
    assets.write("data/a.lua", "return { n = 1 }\n");
    assets.write("data/b.lua", "return { n = 1 }\n");
    // The reload hook fails the first time it runs only.
    let turns = std::fs::read_to_string(assets.0.join("scripts/turns.lua"))
        .unwrap()
        .replace(
            "local turns = {}\n",
            "local turns = {}\nrequire(\"data.a\")\nrequire(\"data.b\")\n\
             function turns.reloaded()\n\
                 local runs = (ecs.get_resource(\"test.hook_runs\") or 0) + 1\n\
                 ecs.set_resource(\"test.hook_runs\", runs)\n\
                 if runs == 1 then error(\"hook broke once\") end\n\
             end\n",
        );
    assets.write("scripts/turns.lua", &turns);
    let battle = start(&assets);
    battle.tick().unwrap();

    assets.write("data/a.lua", "return { n = 2 }\n");
    battle.tick().unwrap();
    let hook_failed = battle.snapshot().unwrap().reload.error.unwrap();
    assert!(hook_failed.starts_with("data/a.lua:"), "{hook_failed}");
    assert!(hook_failed.contains("hook broke once"), "{hook_failed}");

    assets.write(
        "rules/damage.lua",
        "return { amount = function() return 3 end\n",
    );
    battle.tick().unwrap();
    let oldest = battle.snapshot().unwrap().reload.error.unwrap();
    assert_eq!(oldest, hook_failed, "the oldest unresolved error shows");

    assets.write("data/b.lua", "return { n = 2 }\n");
    battle.tick().unwrap();
    let left = battle.snapshot().unwrap().reload.error.unwrap();
    assert!(
        left.starts_with("rules/damage.lua:"),
        "the hook ran clean, so only the file that did not load is left: {left}"
    );

    assets.write(
        "rules/damage.lua",
        "return { amount = function() return 3 end }\n",
    );
    battle.tick().unwrap();
    assert_eq!(battle.snapshot().unwrap().reload.error, None);
}

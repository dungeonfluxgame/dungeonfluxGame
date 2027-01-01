//! Unit tests for the server-side roleplay Lua host runtime (`lua_runtime.rs`) and its
//! storybook stage integration (`storybook_stage.rs`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use df_roleplay_script::{
    DialogueRoutingInput, EncounterRouteInput, PacingInput, RoleplayActorView, RoleplayClockView,
    RoleplayCommand, RoleplayEvent, RoleplayHostSnapshot, RoleplayLocationView, RoleplayLuaError,
    SocialVoicePolicyInput, StageActorInput, StageComposeInput, UiBlockKind, UiContextInput,
    UiCustomBlock, UiMountSlot, UiSurface, VisualStrategyInput, WorldClockPolicyInput,
};
use tempfile::TempDir;

use super::lua_runtime::{RoleplayLuaRuntime, UiCrudRequest};
use super::storybook_stage::{
    SPEAKER_STAGE_SCALE, StagedActorInput, resolve_storybook_stage_with_lua,
};

fn repo_roleplay_scripts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/roleplay/scripts")
}

fn copy_lua_scripts(src_dir: &Path, dst_dir: &Path) {
    let entries = fs::read_dir(src_dir).expect("read repo roleplay scripts directory");
    for entry in entries {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("lua") {
            let target = dst_dir.join(entry.file_name());
            fs::copy(&path, &target).expect("copy lua script");
        }
    }
}

fn sample_stage_input() -> StageComposeInput {
    StageComposeInput {
        location_id: "tavern_common_room".to_owned(),
        pov_id: "establishing".to_owned(),
        actors: vec![
            StageActorInput {
                actor_key: "hero-1".to_owned(),
                display_name: "Aria".to_owned(),
                dominant_emotion: "trust".to_owned(),
                speaking: false,
                speech_beat: 0,
                is_party_hero: true,
                ready_emotions: vec!["joy".to_owned()],
                has_talking_frames: true,
                fallback_picture: Some("ready-1.png".to_owned()),
                layer: "foreground".to_owned(),
                damage_state: "none".to_owned(),
                ..Default::default()
            },
            StageActorInput {
                actor_key: "npc-barkeep".to_owned(),
                display_name: "Barkeep".to_owned(),
                dominant_emotion: "joy".to_owned(),
                speaking: true,
                speech_beat: 1,
                is_party_hero: false,
                ready_emotions: vec!["joy".to_owned()],
                has_talking_frames: true,
                fallback_picture: Some("npc-barkeep.png".to_owned()),
                layer: "foreground".to_owned(),
                damage_state: "none".to_owned(),
                ..Default::default()
            },
        ],
    }
}

#[test]
fn loads_real_roleplay_scripts_and_executes_director_calls() {
    let runtime = RoleplayLuaRuntime::load(repo_roleplay_scripts_dir());
    let status = runtime.status();
    assert!(status.enabled, "expected Lua runtime enabled: {status:?}");
    assert!(
        status.last_reload_ok,
        "expected clean initial load: {status:?}"
    );
    assert!(status.last_error.is_none());
    assert!(
        status
            .loaded_files
            .iter()
            .any(|file| file.ends_with("director.lua")),
        "expected director.lua in loaded_files: {:?}",
        status.loaded_files
    );

    let strategy = runtime
        .decide_visual_strategy(
            None,
            &VisualStrategyInput {
                location_id: "tavern".to_owned(),
                pov_id: Some("establishing".to_owned()),
                lighting_band: "day".to_owned(),
                room_changed: true,
                ..Default::default()
            },
        )
        .expect("visual strategy decision");
    assert_eq!(strategy.strategy, "composition");
    assert!(strategy.should_render_plate);

    let pacing = runtime
        .evaluate_pacing(
            None,
            &PacingInput {
                turns_in_room: 5,
                obstacle_checks: 2,
                obstacle_turns: 1,
                turns_since_world_move: 4,
                requested_time_advance_min: 900,
                turns_since_emotion_shift: 5,
            },
        )
        .expect("pacing decision");
    assert!(pacing.force_obstacle_resolution);
    assert!(pacing.inject_world_move);
    assert_eq!(pacing.clamped_time_advance_min, 480);
    assert!(pacing.settle_emotions);

    let stage = runtime
        .compose_storybook_stage(None, &sample_stage_input())
        .expect("stage composition output");
    assert_eq!(stage.figures.len(), 2);
    assert!((stage.figures[1].scale - 1.06).abs() < 1e-4);
}

#[test]
fn missing_scripts_directory_degrades_cleanly_without_panicking() {
    let temp = TempDir::new().expect("temp dir");
    let missing_dir = temp.path().join("does-not-exist");
    let runtime = RoleplayLuaRuntime::load(missing_dir);

    let status = runtime.status();
    assert!(!status.enabled);
    assert!(!status.last_reload_ok);
    assert!(status.last_error.is_some());
    assert!(
        runtime
            .compose_storybook_stage(None, &sample_stage_input())
            .is_none()
    );

    let actors = vec![StagedActorInput {
        actor_key: "npc-barkeep".to_owned(),
        display_name: "Barkeep".to_owned(),
        dominant_emotion: "joy".to_owned(),
        speaking: true,
        speech_beat: 0,
        fallback_picture: Some("npc-barkeep.png".to_owned()),
        is_party_hero: false,
        layer: "foreground".to_owned(),
        damage_state: "none".to_owned(),
        scale_pct: 100,
        player_label: None,
    }];
    let plan = resolve_storybook_stage_with_lua(
        temp.path(),
        "tavern",
        "establishing",
        &actors,
        &runtime,
        None,
    );
    assert_eq!(plan.figures.len(), 1);
    assert!((plan.figures[0].scale - SPEAKER_STAGE_SCALE).abs() < 1e-4);
    assert_eq!(plan.figures[0].picture.as_deref(), Some("npc-barkeep.png"));
}

#[test]
fn live_hot_reload_updates_speaker_scale_and_rolls_back_on_syntax_error() {
    let temp = TempDir::new().expect("temp dir");
    let scripts_dir = temp.path().join("scripts");
    fs::create_dir_all(&scripts_dir).expect("create scripts dir");
    copy_lua_scripts(&repo_roleplay_scripts_dir(), &scripts_dir);

    let runtime = RoleplayLuaRuntime::load(scripts_dir.clone());
    runtime.set_reload_throttle(std::time::Duration::ZERO);
    assert!(runtime.status().last_reload_ok);

    let before = runtime
        .compose_storybook_stage(None, &sample_stage_input())
        .expect("initial stage output");
    assert!((before.figures[1].scale - 1.06).abs() < 1e-4);

    // Edit config.lua on disk (changing both content and length for deterministic watch trigger).
    let config_path = scripts_dir.join("config.lua");
    let original_config = fs::read_to_string(&config_path).expect("read config.lua");
    let updated_config = original_config.replace(
        "M.speaker_scale = 1.06",
        "M.speaker_scale = 1.24 -- live hot-reload test",
    );
    assert_ne!(original_config, updated_config);
    fs::write(&config_path, updated_config).expect("write updated config.lua");

    let after = runtime
        .compose_storybook_stage(None, &sample_stage_input())
        .expect("reloaded stage output");
    assert!(
        (after.figures[1].scale - 1.24).abs() < 1e-4,
        "expected updated speaker_scale 1.24, got {}",
        after.figures[1].scale
    );
    let reloaded_status = runtime.status();
    assert!(reloaded_status.last_reload_ok);
    assert_eq!(reloaded_status.reload_count, 1);

    // Also verify resolve_storybook_stage_with_lua reflects the live Lua scale.
    let players_dir = temp.path().join("players");
    fs::create_dir_all(&players_dir).expect("create players dir");
    let staged_actors = vec![StagedActorInput {
        actor_key: "npc-barkeep".to_owned(),
        display_name: "Barkeep".to_owned(),
        dominant_emotion: "joy".to_owned(),
        speaking: true,
        speech_beat: 1,
        fallback_picture: Some("npc-barkeep.png".to_owned()),
        is_party_hero: false,
        layer: "foreground".to_owned(),
        damage_state: "none".to_owned(),
        scale_pct: 100,
        player_label: None,
    }];
    let live_plan = resolve_storybook_stage_with_lua(
        &players_dir,
        "tavern",
        "establishing",
        &staged_actors,
        &runtime,
        None,
    );
    assert!((live_plan.figures[0].scale - 1.24).abs() < 1e-4);

    // Introduce a syntax error in config.lua: hot-reload must fail closed and keep 1.24 alive.
    fs::write(&config_path, "local M = { broken = !!!").expect("write broken config.lua");
    let rolled_back = runtime
        .compose_storybook_stage(None, &sample_stage_input())
        .expect("last-good VM stays alive after syntax error");
    assert!(
        (rolled_back.figures[1].scale - 1.24).abs() < 1e-4,
        "expected last-good speaker_scale 1.24 after syntax error, got {}",
        rolled_back.figures[1].scale
    );
    let failed_status = runtime.status();
    assert!(!failed_status.last_reload_ok);
    assert!(failed_status.last_error.is_some());
    assert_eq!(failed_status.reload_count, 1);
}

#[test]
fn dispatch_event_drives_real_director_handle_event_and_emits_stage_commands() {
    let runtime = RoleplayLuaRuntime::load(repo_roleplay_scripts_dir());
    assert!(runtime.status().enabled);

    let tavern = RoleplayLocationView {
        location_id: "tavern_common_room".to_owned(),
        name: "Lantern Tavern".to_owned(),
        pov_id: "establishing".to_owned(),
        lighting_mode: "indoor_fixed".to_owned(),
        style_anchor: "warm oak beams".to_owned(),
        adjacent_locations: vec!["tavern_cellar".to_owned()],
        povs: vec!["establishing".to_owned(), "dramatic".to_owned()],
    };
    let cellar = RoleplayLocationView {
        location_id: "tavern_cellar".to_owned(),
        name: "Stone Cellar".to_owned(),
        pov_id: "establishing".to_owned(),
        lighting_mode: "indoor_fixed".to_owned(),
        style_anchor: "damp flagstone".to_owned(),
        adjacent_locations: vec!["tavern_common_room".to_owned()],
        povs: vec!["establishing".to_owned()],
    };

    let mut hero_poses = BTreeMap::new();
    hero_poses.insert("joy".to_owned(), vec!["hero-1-joy-0.png".to_owned()]);

    let mut npc_poses = BTreeMap::new();
    npc_poses.insert(
        "talking".to_owned(),
        vec![
            "npc-barkeep-talk-0.png".to_owned(),
            "npc-barkeep-talk-1.png".to_owned(),
            "npc-barkeep-talk-2.png".to_owned(),
        ],
    );

    let snapshot = RoleplayHostSnapshot {
        clock: RoleplayClockView {
            day: 1,
            hour: 9,
            minute: 0,
            total_minutes: 540,
            period: "morning".to_owned(),
        },
        current_location: tavern.clone(),
        locations: vec![tavern, cellar],
        party: vec![RoleplayActorView {
            actor_key: "hero-1".to_owned(),
            display_name: "Aria".to_owned(),
            is_party_hero: true,
            location_id: "tavern_common_room".to_owned(),
            role: "hero".to_owned(),
            dominant_emotion: "joy".to_owned(),
            speaking: false,
            speech_beat: 0,
            ready_emotions: vec!["joy".to_owned()],
            has_talking_frames: false,
            fallback_picture: Some("ready-1.png".to_owned()),
            pose_map: hero_poses,
            ..Default::default()
        }],
        npcs: vec![RoleplayActorView {
            actor_key: "npc-barkeep".to_owned(),
            display_name: "Barkeep".to_owned(),
            is_party_hero: false,
            location_id: "tavern_common_room".to_owned(),
            role: "merchant".to_owned(),
            dominant_emotion: "joy".to_owned(),
            speaking: true,
            speech_beat: 1,
            ready_emotions: vec!["joy".to_owned()],
            has_talking_frames: true,
            fallback_picture: Some("npc-barkeep.png".to_owned()),
            pose_map: npc_poses,
            ..Default::default()
        }],
        configured_strategy: Some("composition".to_owned()),
        ..Default::default()
    };

    let event = RoleplayEvent {
        kind: "scene_open".to_owned(),
        location_id: "tavern_common_room".to_owned(),
        pov_id: "establishing".to_owned(),
        room_changed: true,
        active_speaker: Some("npc-barkeep".to_owned()),
        ..Default::default()
    };

    let dispatch = runtime
        .dispatch_event(None, &event, snapshot)
        .expect("dispatch_event should succeed with real director.lua");

    let staged_figures: Vec<(&str, Option<&str>)> = dispatch
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            RoleplayCommand::StageFigure {
                actor_key, picture, ..
            } => Some((actor_key.as_str(), picture.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(staged_figures.len(), 2, "expected 2 StageFigure commands");
    assert!(staged_figures.contains(&("hero-1", Some("hero-1-joy-0.png"))));
    assert!(staged_figures.contains(&("npc-barkeep", Some("npc-barkeep-talk-1.png"))));

    let has_clear_stale = dispatch.commands.iter().any(|cmd| {
        matches!(
            cmd,
            RoleplayCommand::ClearStaleFigures { keep_actor_keys }
                if keep_actor_keys.iter().any(|k| k == "hero-1")
                    && keep_actor_keys.iter().any(|k| k == "npc-barkeep")
        )
    });
    assert!(has_clear_stale, "expected ClearStaleFigures command");

    let has_backdrop = dispatch.commands.iter().any(|cmd| {
        matches!(
            cmd,
            RoleplayCommand::SetBackdrop {
                location_id,
                lighting_band,
                ..
            } if location_id == "tavern_common_room" && lighting_band == "indoor_fixed"
        )
    });
    assert!(has_backdrop, "expected SetBackdrop command");

    let has_prewarm = dispatch.commands.iter().any(|cmd| {
        matches!(
            cmd,
            RoleplayCommand::Prewarm { locations, .. }
                if locations.iter().any(|loc| loc == "tavern_common_room")
                    && locations.iter().any(|loc| loc == "tavern_cellar")
        )
    });
    assert!(has_prewarm, "expected Prewarm command");

    let has_cue_tempo = dispatch
        .commands
        .iter()
        .any(|cmd| matches!(cmd, RoleplayCommand::CueTempo { .. }));
    assert!(has_cue_tempo, "expected CueTempo command");
}

#[test]
fn compose_ui_and_runtime_crud_overlay_work_end_to_end() {
    let runtime = RoleplayLuaRuntime::load(repo_roleplay_scripts_dir());
    assert!(runtime.status().enabled);

    let tv_doc = runtime.compose_ui(
        None,
        &UiContextInput {
            surface: UiSurface::Tv,
            screen: "stage".to_owned(),
            ..Default::default()
        },
    );
    assert!(tv_doc.revision >= 1);
    assert_eq!(
        tv_doc.css_vars.get("--df-ui-accent").map(String::as_str),
        Some("var(--df-brass)")
    );
    assert!(tv_doc.css_vars.contains_key("--df-tv-stage-vignette"));

    // Create a custom block and override a CSS var via runtime CRUD.
    let created = runtime.apply_ui_crud(UiCrudRequest::CreateBlock(UiCustomBlock {
        id: "live_hint".to_owned(),
        surface: UiSurface::Phone,
        slot: UiMountSlot::MainTop,
        kind: UiBlockKind::Card,
        title: Some("Live Hint".to_owned()),
        text: Some("Initial text".to_owned()),
        ..Default::default()
    }));
    assert!(created.revision > tv_doc.revision);
    assert_eq!(created.custom_blocks.len(), 1);
    assert_eq!(created.custom_blocks[0].id, "live_hint");
    assert_eq!(
        created.custom_blocks[0].text.as_deref(),
        Some("Initial text")
    );

    // Update the custom block in place.
    let updated = runtime.apply_ui_crud(UiCrudRequest::UpdateBlock {
        id: "live_hint".to_owned(),
        block: UiCustomBlock {
            id: "ignored_id".to_owned(),
            surface: UiSurface::Phone,
            slot: UiMountSlot::MainBottom,
            kind: UiBlockKind::Banner,
            title: Some("Updated Hint".to_owned()),
            text: Some("Updated text".to_owned()),
            ..Default::default()
        },
    });
    assert!(updated.revision > created.revision);
    assert_eq!(updated.custom_blocks.len(), 1);
    assert_eq!(updated.custom_blocks[0].id, "live_hint");
    assert_eq!(updated.custom_blocks[0].slot, UiMountSlot::MainBottom);
    assert_eq!(
        updated.custom_blocks[0].text.as_deref(),
        Some("Updated text")
    );

    // Set and then delete CSS vars (including overriding a Lua-emitted CSS var).
    let with_var = runtime.apply_ui_crud(UiCrudRequest::SetCssVar {
        name: "df-ui-accent".to_owned(),
        value: "#ff5500".to_owned(),
    });
    assert_eq!(
        with_var.css_vars.get("--df-ui-accent").map(String::as_str),
        Some("#ff5500")
    );

    let after_var_delete = runtime.apply_ui_crud(UiCrudRequest::DeleteCssVar {
        name: "--df-ui-accent".to_owned(),
    });
    assert!(!after_var_delete.css_vars.contains_key("--df-ui-accent"));

    // Delete the custom block and confirm compose_ui reflects the deletion.
    let after_block_delete = runtime.apply_ui_crud(UiCrudRequest::DeleteBlock {
        id: "live_hint".to_owned(),
    });
    assert!(after_block_delete.custom_blocks.is_empty());

    let recomposed = runtime.compose_ui(None, &UiContextInput::default());
    assert!(recomposed.custom_blocks.is_empty());
    assert!(!recomposed.css_vars.contains_key("--df-ui-accent"));

    // ClearAll restores the clean Lua-only defaults.
    let cleared = runtime.apply_ui_crud(UiCrudRequest::ClearAll);
    assert_eq!(
        cleared.css_vars.get("--df-ui-accent").map(String::as_str),
        Some("var(--df-brass)")
    );
}

#[test]
fn script_crud_list_read_write_rollback_and_delete_work_end_to_end() {
    let temp = TempDir::new().expect("temp dir");
    let scripts_dir = temp.path().join("scripts");
    fs::create_dir_all(&scripts_dir).expect("create scripts dir");
    copy_lua_scripts(&repo_roleplay_scripts_dir(), &scripts_dir);

    let runtime = RoleplayLuaRuntime::load(scripts_dir);
    assert!(runtime.status().last_reload_ok);

    let listed = runtime.list_scripts().expect("list scripts");
    assert!(listed.iter().any(|item| item.name == "director.lua"));
    assert!(listed.iter().any(|item| item.name == "config.lua"));

    let original_config = runtime.read_script("config.lua").expect("read config.lua");
    assert!(original_config.content.contains("M.speaker_scale = 1.06"));
    assert!(original_config.bytes > 0);

    // Create a brand-new script via write_script_and_reload.
    let created = runtime
        .write_script_and_reload("custom_note.lua", "return { value = 42 }\n", None)
        .expect("write custom_note.lua");
    assert_eq!(created.name, "custom_note.lua");
    assert_eq!(created.action, "write");
    assert!(created.status.last_reload_ok);

    let custom_doc = runtime
        .read_script("custom_note.lua")
        .expect("read custom_note.lua");
    assert_eq!(custom_doc.content, "return { value = 42 }\n");

    // Syntax error on config.lua must reject and atomically roll back to original bytes.
    let err = runtime
        .write_script_and_reload("config.lua", "local M = { broken = !!!", None)
        .expect_err("syntax error must be rejected");
    assert!(
        matches!(
            err,
            RoleplayLuaError::ScriptReloadRejected {
                ref name,
                rolled_back: true,
                ..
            } if name == "config.lua"
        ),
        "expected ScriptReloadRejected with rolled_back=true, got {err:?}"
    );
    let restored_config = runtime
        .read_script("config.lua")
        .expect("read rolled-back config.lua");
    assert_eq!(restored_config.content, original_config.content);
    assert!(runtime.status().last_reload_ok);

    // Delete custom_note.lua cleanly.
    let deleted = runtime
        .delete_script_and_reload("custom_note.lua", None)
        .expect("delete custom_note.lua");
    assert_eq!(deleted.name, "custom_note.lua");
    assert_eq!(deleted.action, "delete");
    assert!(matches!(
        runtime.read_script("custom_note.lua"),
        Err(RoleplayLuaError::ScriptNotFound(_))
    ));

    // Protected director.lua cannot be deleted.
    assert!(matches!(
        runtime.delete_script_and_reload("director.lua", None),
        Err(RoleplayLuaError::InvalidScript(_))
    ));
}

#[test]
fn batched_ui_crud_and_policy_methods_execute_cleanly() {
    let runtime = RoleplayLuaRuntime::load(repo_roleplay_scripts_dir());
    assert!(runtime.status().enabled);

    runtime.apply_ui_crud_batch(vec![
        UiCrudRequest::SetCssVar {
            name: "--batch-a".to_owned(),
            value: "1px".to_owned(),
        },
        UiCrudRequest::SetCssVar {
            name: "--batch-b".to_owned(),
            value: "2px".to_owned(),
        },
    ]);
    let doc = runtime.compose_ui(None, &UiContextInput::default());
    assert_eq!(
        doc.css_vars.get("--batch-a").map(String::as_str),
        Some("1px")
    );
    assert_eq!(
        doc.css_vars.get("--batch-b").map(String::as_str),
        Some("2px")
    );

    assert!(
        runtime
            .eval_world_clock_policy(&WorldClockPolicyInput {
                hour: 18,
                minute: 30,
                period: "dusk".to_owned(),
                weather: "rain".to_owned(),
                role: Some("guard".to_owned()),
                pace_mode: None,
            })
            .is_some()
    );
    assert!(
        runtime
            .decide_dialogue_routing(&DialogueRoutingInput {
                action_kind: "speak".to_owned(),
                target_npc: Some("Barkeep".to_owned()),
                target_is_present: true,
                present_npc_count: 1,
                ..Default::default()
            })
            .is_some()
    );
    assert!(
        runtime
            .eval_social_voice_policy(&SocialVoicePolicyInput {
                attitude: "friendly".to_owned(),
                rapport: 2,
                primary_emotion: "joy".to_owned(),
                intensity: 60,
                requested_delivery: "warm".to_owned(),
                music_mood: "tavern".to_owned(),
                expressive_tts: true,
                raw_rapport_delta: 1,
            })
            .is_some()
    );
    assert!(runtime.eval_presentation_timing().is_some());
    assert!(
        runtime
            .resolve_encounter_route(&EncounterRouteInput {
                scene_key: "tavern".to_owned(),
                preset_key: "bandit_captain".to_owned(),
                location_id: "tavern_common_room".to_owned(),
                music_mood: "combat".to_owned(),
            })
            .is_some()
    );
}

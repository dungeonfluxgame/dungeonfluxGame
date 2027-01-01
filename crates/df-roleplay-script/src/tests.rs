use std::{collections::BTreeMap, fs, path::Path, time::Duration};

use tempfile::TempDir;

use crate::{
    DialogueRoutingInput, DirectorHookInput, DirectorHookKind, EncounterRouteInput, PacingInput,
    PresentationTimingPolicy, RoleplayActorView, RoleplayClockView, RoleplayCommand, RoleplayEvent,
    RoleplayHostSnapshot, RoleplayLocationView, RoleplayLuaEngine, RoleplayLuaError,
    ScheduleActorInput, ScheduleInput, ScheduleLocationInput, SocialVoicePolicyInput,
    StageActorInput, StageComposeInput, UiBlockKind, UiContextInput, UiMountSlot, UiSurface,
    VisualStrategyInput, WorldClockPolicyInput,
};

fn write_script(dir: &TempDir, rel: &str, content: &str) {
    let path = dir.path().join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write lua script");
}

#[test]
fn sandbox_blocks_os_io_debug_and_path_escape() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r#"
local M = {}

function M.run_director_hook(kind, input)
    local notes = {}
    if os == nil then table.insert(notes, "os_blocked") end
    if io == nil then table.insert(notes, "io_blocked") end
    if debug == nil then table.insert(notes, "debug_blocked") end
    if package == nil then table.insert(notes, "package_blocked") end
    if dofile == nil then table.insert(notes, "dofile_blocked") end
    if loadfile == nil then table.insert(notes, "loadfile_blocked") end

    local ok_escape, err_escape = pcall(require, "../escape")
    if not ok_escape then
        table.insert(notes, "escape_blocked:" .. tostring(err_escape))
    end

    local ok_abs, _ = pcall(require, "/etc/passwd")
    if not ok_abs then
        table.insert(notes, "abs_blocked")
    end

    return {
        pov_override = input.pov_id,
        notes = notes,
    }
end

return M
"#,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load sandboxed engine");
    let out = engine
        .run_director_hook(
            DirectorHookKind::SceneOpen,
            &DirectorHookInput {
                location_id: "tavern".to_owned(),
                pov_id: "hero".to_owned(),
                turn_index: 1,
                world_minute: 480,
                payload: serde_json::json!({}),
            },
        )
        .expect("hook should succeed");

    assert!(out.notes.iter().any(|n| n == "os_blocked"));
    assert!(out.notes.iter().any(|n| n == "io_blocked"));
    assert!(out.notes.iter().any(|n| n == "debug_blocked"));
    assert!(out.notes.iter().any(|n| n == "package_blocked"));
    assert!(out.notes.iter().any(|n| n == "dofile_blocked"));
    assert!(out.notes.iter().any(|n| n == "loadfile_blocked"));
    assert!(out.notes.iter().any(|n| n.starts_with("escape_blocked:")));
    assert!(out.notes.iter().any(|n| n == "abs_blocked"));
}

#[test]
fn sandbox_rejects_path_escape_at_load_time() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r#"
require("../escape")
return {}
"#,
    );

    let err = match RoleplayLuaEngine::load(dir.path()) {
        Ok(_) => panic!("path escape require must fail"),
        Err(err) => err,
    };
    assert!(
        matches!(err, RoleplayLuaError::PathEscape(_)),
        "expected PathEscape, got {err:?}"
    );
}

#[test]
fn infinite_loop_is_aborted_by_instruction_limit() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r##"
local M = {}

function M.evaluate_pacing(_input)
    while true do
    end
end

return M
"##,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    let err = engine
        .evaluate_pacing(&PacingInput::default())
        .expect_err("infinite loop must be aborted");

    match err {
        RoleplayLuaError::Lua(msg) => {
            assert!(
                msg.contains("instruction limit"),
                "expected instruction limit error, got: {msg}"
            );
        }
        other => panic!("expected Lua error, got {other:?}"),
    }
}

#[test]
fn live_hot_reload_picks_up_disk_edits_on_next_call() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "helper.lua",
        r#"
return { strategy_name = "storybook_v1" }
"#,
    );
    write_script(
        &dir,
        "director.lua",
        r##"
local helper = require("helper")
local M = {}

function M.decide_visual_strategy(input)
    return {
        strategy = helper.strategy_name,
        should_render_plate = input.room_changed,
        selected_pov = input.pov_id or "default",
        lighting_band = input.lighting_band,
    }
end

return M
"##,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    engine.set_reload_throttle(Duration::ZERO);
    assert_eq!(engine.status().reload_count, 0);
    assert!(engine.status().last_reload_ok);
    assert!(
        engine
            .status()
            .loaded_files
            .iter()
            .any(|f| f == "director.lua")
    );
    assert!(
        engine
            .status()
            .loaded_files
            .iter()
            .any(|f| f == "helper.lua")
    );

    let input = VisualStrategyInput {
        configured_override: None,
        location_id: "hall".to_owned(),
        pov_id: None,
        lighting_band: "torchlight".to_owned(),
        room_changed: true,
        pov_changed: false,
        lighting_changed: false,
        room_dirty: false,
        turn_render_requested: false,
    };

    let first = engine.decide_visual_strategy(&input).expect("first call");
    assert_eq!(first.strategy, "storybook_v1");
    assert_eq!(first.selected_pov, "default");
    assert!(first.should_render_plate);

    // Modify the required submodule (with different length so mtime+size detects immediately).
    write_script(
        &dir,
        "helper.lua",
        r#"
-- updated strategy for hot reload verification
return { strategy_name = "storybook_v2_reloaded" }
"#,
    );

    let second = engine.decide_visual_strategy(&input).expect("second call");
    assert_eq!(second.strategy, "storybook_v2_reloaded");
    assert_eq!(engine.status().reload_count, 1);
    assert!(engine.status().last_reload_ok);
    assert_eq!(
        engine.status().last_changed_file.as_deref(),
        Some("helper.lua")
    );
}

#[test]
fn fail_closed_rollback_keeps_last_good_vm_and_recovers_after_fix() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r##"
local M = {}

function M.evaluate_pacing(input)
    return {
        force_obstacle_resolution = input.obstacle_checks >= 2,
        inject_world_move = false,
        clamped_time_advance_min = 10,
        settle_emotions = false,
    }
end

return M
"##,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    engine.set_reload_throttle(Duration::ZERO);
    let input = PacingInput {
        turns_in_room: 3,
        obstacle_checks: 2,
        obstacle_turns: 1,
        turns_since_world_move: 0,
        requested_time_advance_min: 30,
        turns_since_emotion_shift: 0,
    };

    let initial = engine.evaluate_pacing(&input).expect("initial call");
    assert_eq!(initial.clamped_time_advance_min, 10);
    assert!(initial.force_obstacle_resolution);

    // Introduce broken Lua syntax on disk.
    write_script(
        &dir,
        "director.lua",
        r#"
local M = {
function M.evaluate_pacing(input) THIS IS BROKEN SYNTAX !!!
"#,
    );

    let reload_outcome = engine.reload_if_changed();
    assert!(
        matches!(reload_outcome, Some(Err(_))),
        "broken syntax must report reload error"
    );
    assert!(!engine.status().last_reload_ok);
    assert!(engine.status().last_error.is_some());
    assert_eq!(engine.status().reload_count, 0);

    // Last-good VM must still serve valid decisions!
    let during_error = engine
        .evaluate_pacing(&input)
        .expect("last-good VM must stay alive");
    assert_eq!(during_error.clamped_time_advance_min, 10);
    assert!(during_error.force_obstacle_resolution);

    // Fix the syntax with updated logic and verify clean recovery.
    write_script(
        &dir,
        "director.lua",
        r#"
-- fixed syntax and updated pacing
local M = {}

function M.evaluate_pacing(input)
    return {
        force_obstacle_resolution = input.obstacle_checks >= 2,
        inject_world_move = true,
        clamped_time_advance_min = 25,
        settle_emotions = true,
    }
end

return M
"#,
    );

    let recovered = engine
        .evaluate_pacing(&input)
        .expect("recovered call should succeed");
    assert_eq!(recovered.clamped_time_advance_min, 25);
    assert!(recovered.inject_world_move);
    assert!(recovered.settle_emotions);
    assert!(engine.status().last_reload_ok);
    assert!(engine.status().last_error.is_none());
    assert_eq!(engine.status().reload_count, 1);
}

#[test]
fn stage_and_schedule_entrypoints_roundtrip_typed_contracts() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r##"
local M = {}

function M.compose_storybook_stage(input)
    local figures = {}
    for i, actor in ipairs(input.actors) do
        table.insert(figures, {
            actor_key = actor.actor_key,
            display_name = actor.display_name,
            mood_key = actor.dominant_emotion,
            use_talking = actor.speaking and actor.has_talking_frames,
            frame_index = actor.speech_beat,
            speaking = actor.speaking,
            facing = actor.is_party_hero and "right" or "left",
            x_percent = 25.0 * i,
            y_percent = 80.0,
            scale = 1.0,
            z_index = i,
        })
    end
    return {
        location_id = input.location_id,
        pov_id = input.pov_id,
        figures = figures,
    }
end

function M.evaluate_cast_schedule(input)
    local active = {}
    local departed = {}
    for _, actor in ipairs(input.cast) do
        if actor.location_id == input.current_location_id then
            if actor.until_minute and input.now_minute >= actor.until_minute then
                table.insert(departed, actor.actor_key)
            else
                table.insert(active, actor.actor_key)
            end
        end
    end
    return {
        active_actors = active,
        departed_actors = departed,
        prewarm_locations = {},
        prewarm_actors = {},
        upcoming_bosses = {},
    }
end

return M
"##,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");

    let stage = engine
        .compose_storybook_stage(&StageComposeInput {
            location_id: "courtyard".to_owned(),
            pov_id: "gate".to_owned(),
            actors: vec![StageActorInput {
                actor_key: "aria".to_owned(),
                display_name: "Aria".to_owned(),
                dominant_emotion: "calm".to_owned(),
                speaking: true,
                speech_beat: 2,
                is_party_hero: true,
                ready_emotions: vec!["calm".to_owned()],
                has_talking_frames: true,
                fallback_picture: None,
                layer: String::new(),
                damage_state: String::new(),
                ..StageActorInput::default()
            }],
        })
        .expect("compose stage");
    assert_eq!(stage.figures.len(), 1);
    assert_eq!(stage.figures[0].actor_key, "aria");
    assert!(stage.figures[0].use_talking);
    assert_eq!(stage.figures[0].facing, "right");

    let sched = engine
        .evaluate_cast_schedule(&ScheduleInput {
            current_location_id: "courtyard".to_owned(),
            now_minute: 600,
            locations: vec![ScheduleLocationInput {
                location_id: "courtyard".to_owned(),
                adjacent_locations: vec!["hall".to_owned()],
                lighting_mode: "day".to_owned(),
            }],
            cast: vec![
                ScheduleActorInput {
                    actor_key: "guard".to_owned(),
                    location_id: "courtyard".to_owned(),
                    role: "npc".to_owned(),
                    from_minute: Some(400),
                    until_minute: None,
                    next_location_id: None,
                },
                ScheduleActorInput {
                    actor_key: "courier".to_owned(),
                    location_id: "courtyard".to_owned(),
                    role: "npc".to_owned(),
                    from_minute: Some(400),
                    until_minute: Some(550),
                    next_location_id: Some("hall".to_owned()),
                },
            ],
        })
        .expect("evaluate schedule");
    assert_eq!(sched.active_actors, vec!["guard"]);
    assert_eq!(sched.departed_actors, vec!["courier"]);
}

fn sample_host_snapshot() -> RoleplayHostSnapshot {
    let mut aria_poses = BTreeMap::new();
    aria_poses.insert(
        "talking".to_owned(),
        vec![
            "/media/aria_talk_0.png".to_owned(),
            "/media/aria_talk_1.png".to_owned(),
        ],
    );
    aria_poses.insert(
        "joy".to_owned(),
        vec![
            "/media/aria_joy_0.png".to_owned(),
            "/media/aria_joy_1.png".to_owned(),
            "/media/aria_joy_2.png".to_owned(),
        ],
    );

    let current_location = RoleplayLocationView {
        location_id: "tavern".to_owned(),
        name: "Gilded Lantern".to_owned(),
        pov_id: "hearth".to_owned(),
        lighting_mode: "torchlight".to_owned(),
        style_anchor: "warm ink".to_owned(),
        adjacent_locations: vec!["alley".to_owned()],
        povs: vec!["hearth".to_owned(), "bar".to_owned()],
    };

    let alley = RoleplayLocationView {
        location_id: "alley".to_owned(),
        name: "Foggy Alley".to_owned(),
        pov_id: "mouth".to_owned(),
        lighting_mode: "night".to_owned(),
        style_anchor: "cool ink".to_owned(),
        adjacent_locations: vec!["tavern".to_owned()],
        povs: vec!["mouth".to_owned()],
    };

    RoleplayHostSnapshot {
        clock: RoleplayClockView {
            day: 2,
            hour: 19,
            minute: 30,
            total_minutes: 2_610,
            period: "evening".to_owned(),
        },
        current_location: current_location.clone(),
        locations: vec![current_location, alley],
        party: vec![RoleplayActorView {
            actor_key: "aria".to_owned(),
            display_name: "Aria".to_owned(),
            is_party_hero: true,
            location_id: "tavern".to_owned(),
            role: "hero".to_owned(),
            dominant_emotion: "joy".to_owned(),
            speaking: true,
            speech_beat: 1,
            from_minute: None,
            until_minute: None,
            next_location_id: None,
            ready_emotions: vec!["joy".to_owned()],
            has_talking_frames: true,
            fallback_picture: Some("/media/aria_fallback.png".to_owned()),
            pose_map: aria_poses,
            layer: String::new(),
            damage_state: String::new(),
        }],
        npcs: vec![RoleplayActorView {
            actor_key: "innkeeper".to_owned(),
            display_name: "Bram".to_owned(),
            is_party_hero: false,
            location_id: "tavern".to_owned(),
            role: "merchant".to_owned(),
            dominant_emotion: "calm".to_owned(),
            speaking: false,
            speech_beat: 0,
            from_minute: Some(480),
            until_minute: Some(3_000),
            next_location_id: Some("alley".to_owned()),
            ready_emotions: vec![],
            has_talking_frames: false,
            fallback_picture: Some("/media/bram.png".to_owned()),
            pose_map: BTreeMap::new(),
            layer: String::new(),
            damage_state: String::new(),
        }],
        cached_povs: vec!["tavern:hearth:torchlight".to_owned()],
        configured_strategy: Some("storybook_stage".to_owned()),
        turns_in_room: 4,
        obstacle_checks: 2,
        obstacle_turns: 3,
        turns_since_world_move: 5,
        turns_since_emotion_shift: 1,
    }
}

#[test]
fn dispatch_event_exposes_rp_queries_and_emits_all_commands() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r##"
local M = {}

function M.handle_event(event)
    local clk = rp.clock()
    local loc = rp.location()
    local all_locs = rp.locations()
    local party = rp.party()
    local npcs = rp.npcs()
    local aria = rp.actor("aria")
    local ghost = rp.actor("missing")
    local pacing = rp.pacing_state()
    local strategy = rp.strategy_override() or "fallback"

    assert(clk.day == 2 and clk.hour == 19 and clk.minute == 30 and clk.period == "evening")
    assert(loc.location_id == "tavern" and #all_locs == 2)
    assert(#party == 1 and #npcs == 1 and aria ~= nil and ghost == nil)
    assert(pacing.turns_in_room == 4 and pacing.obstacle_checks == 2)
    assert(rp.cached_pov("tavern", "hearth", "torchlight") == true)
    assert(rp.cached_pov("tavern", "bar", "torchlight") == false)

    local talk_pose = rp.pose("aria", "joy", true, 3)
    local joy_pose = rp.pose("aria", "joy", false, 5)
    local fallback_pose = rp.pose("aria", "angry", false, 0)
    local npc_pose = rp.pose("innkeeper", "calm", false, 0)
    assert(talk_pose == "/media/aria_talk_1.png")
    assert(joy_pose == "/media/aria_joy_2.png")
    assert(fallback_pose == "/media/aria_fallback.png")
    assert(npc_pose == "/media/bram.png")
    assert(rp.pose("missing", "joy", false, 0) == nil)

    rp.cmd.stage_figure({
        actor_key = aria.actor_key,
        display_name = aria.display_name,
        picture = talk_pose,
        mood = aria.dominant_emotion,
        speaking = true,
        facing = "right",
        x_percent = 125.0,
        y_percent = 82.0,
        scale = 1.15,
        z_index = 2,
    })
    rp.cmd.clear_stale_figures({ "aria", "innkeeper" })
    rp.cmd.set_backdrop({
        location_id = event.location_id,
        pov_id = event.pov_id,
        lighting_band = loc.lighting_mode,
        render_if_missing = not rp.cached_pov(event.location_id, event.pov_id, loc.lighting_mode),
        strategy = strategy,
    })
    rp.cmd.prewarm({
        locations = { "alley" },
        actors = { "innkeeper" },
        bosses = { "night_warden" },
    })
    rp.cmd.advance_clock(999)
    rp.cmd.set_emotion({
        actor_key = "innkeeper",
        emotion = "suspicious",
        reason = "late arrival",
    })
    rp.cmd.emit_pacing({
        force_obstacle_resolution = pacing.obstacle_checks >= 2,
        inject_world_move = pacing.turns_since_world_move >= 5,
        settle_emotions = false,
    })
    rp.cmd.cue_tempo({
        intensity_hint = "rising",
        lighting_hint = "amber",
        note = "hearth crackles",
    })
    rp.log("WARN", "event handled: " .. event.kind)
end

function M.run_director_hook(_kind, _input)
    return {
        notes = { rp == nil and "rp_cleared" or "rp_leaked" },
    }
end

return M
"##,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    let event = RoleplayEvent {
        kind: "post_turn".to_owned(),
        turn_index: 7,
        location_id: "tavern".to_owned(),
        pov_id: "hearth".to_owned(),
        room_changed: false,
        pov_changed: false,
        lighting_changed: false,
        room_dirty: false,
        turn_render_requested: false,
        requested_time_advance_min: 15,
        active_speaker: Some("aria".to_owned()),
        payload: serde_json::json!({ "beat": 1 }),
    };

    let result = engine
        .dispatch_event(&event, sample_host_snapshot())
        .expect("dispatch_event should succeed");

    assert_eq!(
        result.commands,
        vec![
            RoleplayCommand::StageFigure {
                actor_key: "aria".to_owned(),
                display_name: "Aria".to_owned(),
                picture: Some("/media/aria_talk_1.png".to_owned()),
                mood: "joy".to_owned(),
                speaking: true,
                facing: "right".to_owned(),
                x_percent: 100.0,
                y_percent: 82.0,
                scale: 1.15,
                z_index: 2,
                layer: "foreground".to_owned(),
            },
            RoleplayCommand::ClearStaleFigures {
                keep_actor_keys: vec!["aria".to_owned(), "innkeeper".to_owned()],
            },
            RoleplayCommand::SetBackdrop {
                location_id: "tavern".to_owned(),
                pov_id: "hearth".to_owned(),
                lighting_band: "torchlight".to_owned(),
                render_if_missing: false,
                strategy: "storybook_stage".to_owned(),
            },
            RoleplayCommand::Prewarm {
                locations: vec!["alley".to_owned()],
                actors: vec!["innkeeper".to_owned()],
                bosses: vec!["night_warden".to_owned()],
            },
            RoleplayCommand::AdvanceClock { minutes: 480 },
            RoleplayCommand::SetEmotion {
                actor_key: "innkeeper".to_owned(),
                emotion: "suspicious".to_owned(),
                reason: "late arrival".to_owned(),
            },
            RoleplayCommand::EmitPacing {
                force_obstacle_resolution: true,
                inject_world_move: true,
                settle_emotions: false,
            },
            RoleplayCommand::CueTempo {
                intensity_hint: Some("rising".to_owned()),
                lighting_hint: Some("amber".to_owned()),
                note: Some("hearth crackles".to_owned()),
            },
            RoleplayCommand::Log {
                level: "warn".to_owned(),
                message: "event handled: post_turn".to_owned(),
            },
        ]
    );
    assert_eq!(
        result.logs,
        vec![("warn".to_owned(), "event handled: post_turn".to_owned())]
    );

    // Verify transient `rp` global was removed after dispatch_event completed.
    let hook = engine
        .run_director_hook(DirectorHookKind::PostTurn, &DirectorHookInput::default())
        .expect("hook should succeed");
    assert_eq!(hook.notes, vec!["rp_cleared"]);
}

#[test]
fn dispatch_event_hot_reloads_and_updates_emitted_commands() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r##"
local M = {}

function M.handle_event(_event)
    rp.cmd.advance_clock(10)
    rp.log("info", "v1")
end

return M
"##,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    engine.set_reload_throttle(Duration::ZERO);
    let event = RoleplayEvent {
        kind: "clock_tick".to_owned(),
        ..RoleplayEvent::default()
    };

    let first = engine
        .dispatch_event(&event, sample_host_snapshot())
        .expect("first dispatch");
    assert_eq!(
        first.commands,
        vec![
            RoleplayCommand::AdvanceClock { minutes: 10 },
            RoleplayCommand::Log {
                level: "info".to_owned(),
                message: "v1".to_owned(),
            },
        ]
    );

    write_script(
        &dir,
        "director.lua",
        r#"
-- updated director behavior for live hot-reload verification
local M = {}

function M.handle_event(_event)
    rp.cmd.advance_clock(45)
    rp.cmd.cue_tempo({ intensity_hint = "calm", note = "reloaded" })
    rp.log("info", "v2_reloaded")
end

return M
"#,
    );

    let second = engine
        .dispatch_event(&event, sample_host_snapshot())
        .expect("second dispatch after edit");
    assert_eq!(engine.status().reload_count, 1);
    assert_eq!(
        second.commands,
        vec![
            RoleplayCommand::AdvanceClock { minutes: 45 },
            RoleplayCommand::CueTempo {
                intensity_hint: Some("calm".to_owned()),
                lighting_hint: None,
                note: Some("reloaded".to_owned()),
            },
            RoleplayCommand::Log {
                level: "info".to_owned(),
                message: "v2_reloaded".to_owned(),
            },
        ]
    );
    assert_eq!(
        second.logs,
        vec![("info".to_owned(), "v2_reloaded".to_owned())]
    );
}

#[test]
fn dispatch_event_enforces_command_buffer_limit() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r##"
local M = {}

function M.handle_event(_event)
    for _ = 1, 200 do
        rp.cmd.advance_clock(1)
    end
end

return M
"##,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    let err = engine
        .dispatch_event(&RoleplayEvent::default(), sample_host_snapshot())
        .expect_err("exceeding command cap must fail");
    match err {
        RoleplayLuaError::Lua(msg) => {
            assert!(
                msg.contains("command limit exceeded"),
                "expected command limit error, got: {msg}"
            );
        }
        other => panic!("expected Lua error, got {other:?}"),
    }
}

#[test]
fn compose_ui_supports_full_crud_lifecycle_and_cleans_up_global() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r##"
local M = {}

function M.compose_ui(ctx)
    -- Create CSS vars and read back
    rp_ui.set_css_var("--df-accent", "#d4a657")
    rp_ui.set_css_var("df-gap", "12px")
    assert(rp_ui.get_css_var("--df-accent") == "#d4a657")
    assert(rp_ui.get_css_var("df-accent") == "#d4a657")
    assert(rp_ui.get_css_var("--df-gap") == "12px")
    assert(rp_ui.get_css_var("--missing") == nil)

    -- Create blocks, read back, list, update, delete
    local b1 = rp_ui.create_block({
        id = "hero_card",
        surface = ctx.surface,
        slot = "main_top",
        kind = "card",
        title = "Initial Title",
        text = "Turn " .. tostring(ctx.turn_index),
        order = 1,
        styles = { color = "#fff" },
    })
    local b2 = rp_ui.create_block({
        id = "temp_banner",
        surface = "tv",
        slot = "tv_heading",
        kind = "banner",
        text = "Remove me",
    })
    assert(b1 == "hero_card" and b2 == "temp_banner")

    local fetched = rp_ui.get_block("hero_card")
    assert(fetched ~= nil and fetched.title == "Initial Title" and fetched.visible == true)
    assert(rp_ui.get_block("nope") == nil)
    assert(#rp_ui.list_blocks() == 2)

    local updated = rp_ui.update_block("hero_card", {
        title = "Updated Title",
        kind = "badge",
        order = 5,
        styles = { background = "#111" },
    })
    assert(updated == true)
    assert(rp_ui.update_block("missing_block", { title = "x" }) == false)

    local deleted = rp_ui.delete_block("temp_banner")
    assert(deleted == true)
    assert(rp_ui.delete_block("temp_banner") == false)
    assert(#rp_ui.list_blocks() == 1)

    -- Create, read, list, update, delete overrides + selector helpers
    local ov1 = rp_ui.create_override({
        id = "title_ov",
        selector = ".scene-title",
        surface = "tv",
        text = "Old",
        add_classes = { "glow" },
    })
    local ov2 = rp_ui.create_override({
        id = "drop_ov",
        selector = ".unused",
        visible = false,
    })
    assert(ov1 == "title_ov" and ov2 == "drop_ov")
    assert(rp_ui.get_override("title_ov").text == "Old")
    assert(#rp_ui.list_overrides() == 2)
    assert(rp_ui.update_override("title_ov", { text = "New", order = 3 }) == true)
    assert(rp_ui.delete_override("drop_ov") == true)

    rp_ui.hide(".debug-bar", "phone")
    rp_ui.show(".phone-cta", "phone")
    rp_ui.set_text(".phone-cta", "Speak Now", "phone")

    -- Create and delete style rules
    local s1 = rp_ui.create_style({
        id = "keep_style",
        surface = "both",
        selector = ".card",
        declarations = { padding = "8px" },
    })
    local s2 = rp_ui.create_style({
        id = "drop_style",
        selector = ".old",
        declarations = { opacity = "0" },
    })
    assert(s1 == "keep_style" and s2 == "drop_style")
    assert(rp_ui.delete_style("drop_style") == true)
    assert(rp_ui.delete_style("drop_style") == false)

    -- Delete selector (deduplicated)
    assert(rp_ui.delete_selector(".legacy-footer") == true)
    assert(rp_ui.delete_selector(".legacy-footer") == false)
end

function M.run_director_hook(_kind, _input)
    return {
        notes = { rp_ui == nil and "rp_ui_cleared" or "rp_ui_leaked" },
    }
end

return M
"##,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    let ctx = UiContextInput {
        surface: UiSurface::Phone,
        screen: "roleplay".to_owned(),
        location_id: Some("tavern".to_owned()),
        pov_id: Some("hearth".to_owned()),
        active_speaker: Some("Aria".to_owned()),
        hero_name: Some("Lyra".to_owned()),
        turn_index: 4,
        ..UiContextInput::default()
    };

    let patch = engine.compose_ui(&ctx).expect("compose_ui should succeed");
    assert_eq!(patch.revision, 1);
    assert_eq!(
        patch.css_vars.get("--df-accent").map(String::as_str),
        Some("#d4a657")
    );
    assert_eq!(
        patch.css_vars.get("--df-gap").map(String::as_str),
        Some("12px")
    );

    assert_eq!(patch.custom_blocks.len(), 1);
    let block = &patch.custom_blocks[0];
    assert_eq!(block.id, "hero_card");
    assert_eq!(block.surface, UiSurface::Phone);
    assert_eq!(block.slot, UiMountSlot::MainTop);
    assert_eq!(block.kind, UiBlockKind::Badge);
    assert_eq!(block.title.as_deref(), Some("Updated Title"));
    assert_eq!(block.text.as_deref(), Some("Turn 4"));
    assert_eq!(block.order, 5);
    assert!(block.visible);
    assert_eq!(block.styles.get("color").map(String::as_str), Some("#fff"));
    assert_eq!(
        block.styles.get("background").map(String::as_str),
        Some("#111")
    );

    assert_eq!(patch.overrides.len(), 3);
    assert_eq!(patch.overrides[0].id, "title_ov");
    assert_eq!(patch.overrides[0].text.as_deref(), Some("New"));
    assert_eq!(patch.overrides[0].order, Some(3));
    assert_eq!(patch.overrides[1].selector, ".debug-bar");
    assert_eq!(patch.overrides[1].visible, Some(false));
    assert_eq!(patch.overrides[2].selector, ".phone-cta");
    assert_eq!(patch.overrides[2].visible, Some(true));
    assert_eq!(patch.overrides[2].text.as_deref(), Some("Speak Now"));

    assert_eq!(patch.style_rules.len(), 1);
    assert_eq!(patch.style_rules[0].id, "keep_style");
    assert_eq!(
        patch.style_rules[0]
            .declarations
            .get("padding")
            .map(String::as_str),
        Some("8px")
    );
    assert_eq!(patch.deleted_selectors, vec![".legacy-footer".to_owned()]);

    // Verify transient `rp_ui` global was cleaned up.
    let hook = engine
        .run_director_hook(DirectorHookKind::SceneOpen, &DirectorHookInput::default())
        .expect("hook should succeed");
    assert_eq!(hook.notes, vec!["rp_ui_cleared"]);
}

#[test]
fn compose_ui_hot_reloads_live_edits_to_ui_lua() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "ui.lua",
        r##"
local M = {}

function M.compose_ui(_ctx)
    rp_ui.set_css_var("--df-accent", "#111111")
    rp_ui.create_block({
        id = "status",
        surface = "tv",
        slot = "tv_heading",
        kind = "badge",
        label = "v1",
    })
end

return M
"##,
    );
    write_script(
        &dir,
        "director.lua",
        r#"
local ui = require("ui")
return { compose_ui = ui.compose_ui }
"#,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    engine.set_reload_throttle(Duration::ZERO);
    let ctx = UiContextInput {
        surface: UiSurface::Tv,
        screen: "roleplay".to_owned(),
        ..UiContextInput::default()
    };

    let first = engine.compose_ui(&ctx).expect("first compose_ui");
    assert_eq!(first.revision, 1);
    assert_eq!(
        first.css_vars.get("--df-accent").map(String::as_str),
        Some("#111111")
    );
    assert_eq!(first.custom_blocks[0].label.as_deref(), Some("v1"));

    // Save a live edit to `ui.lua` (different byte length for immediate mtime+size detection).
    write_script(
        &dir,
        "ui.lua",
        r##"
-- hot-reloaded ui.lua
local M = {}

function M.compose_ui(_ctx)
    rp_ui.set_css_var("--df-accent", "#ffaa00")
    rp_ui.create_block({
        id = "status",
        surface = "tv",
        slot = "tv_heading",
        kind = "badge",
        label = "v2_live",
    })
    rp_ui.clear_all()
    rp_ui.set_css_var("--df-accent", "#22cc88")
    rp_ui.create_block({
        id = "status_final",
        surface = "tv",
        slot = "tv_heading",
        kind = "badge",
        label = "v2_reloaded",
    })
end

return M
"##,
    );

    let second = engine.compose_ui(&ctx).expect("second compose_ui");
    assert_eq!(engine.status().reload_count, 1);
    assert_eq!(second.revision, 2);
    assert_eq!(
        second.css_vars.get("--df-accent").map(String::as_str),
        Some("#22cc88")
    );
    assert_eq!(second.custom_blocks.len(), 1);
    assert_eq!(second.custom_blocks[0].id, "status_final");
    assert_eq!(
        second.custom_blocks[0].label.as_deref(),
        Some("v2_reloaded")
    );
}

#[test]
fn compose_ui_returns_empty_patch_when_entrypoint_is_absent_and_enforces_caps() {
    let dir = TempDir::new().expect("tempdir");
    write_script(&dir, "director.lua", "return {}");

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    engine.set_reload_throttle(Duration::ZERO);
    let empty = engine
        .compose_ui(&UiContextInput::default())
        .expect("missing compose_ui must return empty patch");
    assert_eq!(empty.revision, 1);
    assert!(empty.css_vars.is_empty());
    assert!(empty.custom_blocks.is_empty());
    assert!(empty.overrides.is_empty());
    assert!(empty.style_rules.is_empty());
    assert!(empty.deleted_selectors.is_empty());

    // Now write a script that exceeds MAX_CUSTOM_BLOCKS (128).
    write_script(
        &dir,
        "director.lua",
        r#"
local M = {}
function M.compose_ui(_ctx)
    for i = 1, 130 do
        rp_ui.create_block({ id = "b_" .. tostring(i), kind = "card" })
    end
end
return M
"#,
    );

    let err = engine
        .compose_ui(&UiContextInput::default())
        .expect_err("exceeding block cap must fail");
    match err {
        RoleplayLuaError::Lua(msg) => {
            assert!(
                msg.contains("block limit exceeded"),
                "expected block limit error, got: {msg}"
            );
        }
        other => panic!("expected Lua error, got {other:?}"),
    }
}

#[test]
fn reload_throttle_skips_rapid_polls_and_force_reload_is_immediate() {
    let dir = TempDir::new().expect("tempdir");
    write_script(
        &dir,
        "director.lua",
        r#"
local M = {}
function M.evaluate_pacing(_input)
    return {
        force_obstacle_resolution = false,
        inject_world_move = false,
        clamped_time_advance_min = 5,
        settle_emotions = false,
    }
end
return M
"#,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
    let before = engine
        .evaluate_pacing(&PacingInput::default())
        .expect("initial pacing");
    assert_eq!(before.clamped_time_advance_min, 5);

    // Edit immediately within the 250ms throttle window: reload_if_changed skips disk scan.
    write_script(
        &dir,
        "director.lua",
        r#"
-- updated pacing inside throttle window
local M = {}
function M.evaluate_pacing(_input)
    return {
        force_obstacle_resolution = false,
        inject_world_move = false,
        clamped_time_advance_min = 42,
        settle_emotions = false,
    }
end
return M
"#,
    );
    assert!(
        engine.reload_if_changed().is_none(),
        "reload_if_changed must skip filesystem scan within 250ms throttle"
    );
    assert_eq!(engine.status().reload_count, 0);

    // force_reload must always bypass the throttle immediately.
    engine.force_reload().expect("force_reload succeeds");
    assert_eq!(engine.status().reload_count, 1);
    let after = engine
        .evaluate_pacing(&PacingInput::default())
        .expect("reloaded pacing");
    assert_eq!(after.clamped_time_advance_min, 42);
}

#[test]
fn real_scripts_evaluate_new_gameplay_policies_and_live_ui_context() {
    let scripts_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/roleplay/scripts");
    let mut engine = RoleplayLuaEngine::load(&scripts_dir).expect("load repo roleplay scripts");

    assert!(
        !engine.show_stage_nameplates(),
        "show_stage_nameplates must stay false by default"
    );

    // 1. World clock policy (dawn/evening/guard/weather parity with story_spine::clock).
    let clock_guard = engine
        .eval_world_clock_policy(&WorldClockPolicyInput {
            hour: 22,
            minute: 15,
            period: String::new(),
            weather: "rain".to_owned(),
            role: Some("guard".to_owned()),
            pace_mode: None,
        })
        .expect("eval_world_clock_policy");
    assert!((clock_guard.game_minutes_per_real_minute - 6.0).abs() < 1e-6);
    assert_eq!(clock_guard.max_time_advance_min, 480);
    assert_eq!(clock_guard.period, "night");
    assert!(clock_guard.plate_lighting_cue.contains("moonlight"));
    assert!(
        clock_guard
            .weather_plate_cue
            .as_deref()
            .is_some_and(|cue| cue.contains("rainfall"))
    );
    assert_eq!(
        clock_guard.npc_role_feeling,
        "alert, guarded, operating quietly in the dark"
    );

    let clock_civilian = engine
        .eval_world_clock_policy(&WorldClockPolicyInput {
            hour: 22,
            minute: 0,
            period: "night".to_owned(),
            weather: "unknown_weather".to_owned(),
            role: Some("merchant".to_owned()),
            pace_mode: None,
        })
        .expect("eval_world_clock_policy civilian");
    assert_eq!(clock_civilian.weather_plate_cue, None);
    assert_eq!(
        clock_civilian.npc_role_feeling,
        "drowsy, hushed, irritable if kept awake"
    );

    // 2. Dialogue routing policy.
    let direct = engine
        .decide_dialogue_routing(&DialogueRoutingInput {
            is_admin_override: false,
            action_kind: "talk".to_owned(),
            target_npc: Some("Bram".to_owned()),
            target_is_present: true,
            present_npc_count: 2,
            pacing_directive: "normal".to_owned(),
            action_text: String::new(),
        })
        .expect("direct routing");
    assert_eq!(direct.mode, "direct_npc_fast_path");
    assert!(direct.use_direct_fast_path);
    assert!(!direct.is_ambiguous_group);
    assert!(direct.suppress_dm_narration);
    assert_eq!(direct.clock_advance_minutes, 1);

    let blocked_by_pacing = engine
        .decide_dialogue_routing(&DialogueRoutingInput {
            is_admin_override: false,
            action_kind: "talk".to_owned(),
            target_npc: Some("Bram".to_owned()),
            target_is_present: true,
            present_npc_count: 2,
            pacing_directive: "inject_world_move".to_owned(),
            action_text: String::new(),
        })
        .expect("pacing blocked routing");
    assert!(!blocked_by_pacing.use_direct_fast_path);
    assert_eq!(blocked_by_pacing.mode, "storyteller_turn");

    let group = engine
        .decide_dialogue_routing(&DialogueRoutingInput {
            is_admin_override: false,
            action_kind: "talk".to_owned(),
            target_npc: None,
            target_is_present: false,
            present_npc_count: 3,
            pacing_directive: "normal".to_owned(),
            action_text: String::new(),
        })
        .expect("group routing");
    assert_eq!(group.mode, "ambiguous_group_direction");
    assert!(group.is_ambiguous_group);
    assert_eq!(group.max_speculative_npcs, 1);
    assert_eq!(group.max_exchange_beats, 1);

    let admin = engine
        .decide_dialogue_routing(&DialogueRoutingInput {
            is_admin_override: true,
            action_kind: "admin".to_owned(),
            target_npc: Some("Bram".to_owned()),
            target_is_present: true,
            present_npc_count: 2,
            pacing_directive: "normal".to_owned(),
            action_text: String::new(),
        })
        .expect("admin routing");
    assert_eq!(admin.mode, "admin_storyteller");
    assert!(!admin.use_direct_fast_path);
    assert_eq!(admin.max_speculative_npcs, 0);

    // 3. Social voice policy.
    let expressive = engine
        .eval_social_voice_policy(&SocialVoicePolicyInput {
            attitude: "friendly".to_owned(),
            rapport: 50,
            primary_emotion: "angry".to_owned(),
            intensity: 40,
            requested_delivery: "neutral".to_owned(),
            music_mood: "danger".to_owned(),
            expressive_tts: true,
            raw_rapport_delta: 250,
        })
        .expect("social voice expressive");
    assert_eq!(expressive.disposition, "allied");
    assert_eq!(expressive.expression_key, "irritation");
    assert_eq!(expressive.effective_delivery, "angry");
    assert_eq!(expressive.intensity, Some(65));
    assert_eq!(expressive.narration_delivery, "urgent");
    assert_eq!(expressive.narration_intensity, Some(70));
    assert_eq!(expressive.clamped_rapport_delta, 100);
    assert_eq!(expressive.high_drama_intensity_floor, 65);

    let flat = engine
        .eval_social_voice_policy(&SocialVoicePolicyInput {
            attitude: "guarded".to_owned(),
            rapport: -20,
            primary_emotion: "weary".to_owned(),
            intensity: 50,
            requested_delivery: "weary".to_owned(),
            music_mood: "mystery".to_owned(),
            expressive_tts: false,
            raw_rapport_delta: -500,
        })
        .expect("social voice non-expressive");
    assert_eq!(flat.disposition, "wary");
    assert_eq!(flat.expression_key, "sadness");
    assert_eq!(flat.effective_delivery, "neutral");
    assert_eq!(flat.intensity, None);
    assert_eq!(flat.narration_delivery, "neutral");
    assert_eq!(flat.narration_intensity, None);
    assert_eq!(flat.clamped_rapport_delta, -100);

    // 4. Presentation timing policy parity with Rust defaults.
    let timing = engine
        .eval_presentation_timing()
        .expect("eval_presentation_timing");
    assert_eq!(timing, PresentationTimingPolicy::default());

    // 5. Encounter route resolution.
    let barn = engine
        .resolve_encounter_route(&EncounterRouteInput {
            scene_key: "barn".to_owned(),
            preset_key: String::new(),
            location_id: "crossroads".to_owned(),
            music_mood: "combat_start".to_owned(),
        })
        .expect("barn encounter route");
    assert_eq!(barn.level_id, "58d333ae");
    assert_eq!(barn.preset, "bandit_captain");
    assert_eq!(barn.fallback_brawl_ac, 10);

    let default_route = engine
        .resolve_encounter_route(&EncounterRouteInput::default())
        .expect("default encounter route");
    assert_eq!(default_route.level_id, "34eb266d");
    assert_eq!(default_route.preset, "bandit_captain");

    // 6. Live UI context drives lighting CSS vars + clock & updating badges cleanly.
    let tv_live = engine
        .compose_ui(&UiContextInput {
            surface: UiSurface::Tv,
            screen: "roleplay".to_owned(),
            clock_day: Some(2),
            clock_hour: Some(19),
            clock_minute: Some(45),
            clock_period: Some("dusk".to_owned()),
            lighting_band: Some("dusk".to_owned()),
            weather: Some("rain".to_owned()),
            world_updating: true,
            world_updating_detail: Some("Storyteller".to_owned()),
            ..UiContextInput::default()
        })
        .expect("compose_ui with live clock & updating");
    assert!(tv_live.css_vars.contains_key("--stage-light-filter"));
    assert!(tv_live.css_vars.contains_key("--stage-light-tint"));
    assert_eq!(
        tv_live
            .css_vars
            .get("--df-figure-filter")
            .map(String::as_str),
        Some("var(--stage-light-filter)")
    );
    let clock_block = tv_live
        .custom_blocks
        .iter()
        .find(|b| b.id == "world_clock_badge")
        .expect("world_clock_badge emitted");
    assert_eq!(clock_block.label.as_deref(), Some("19:45"));
    assert_eq!(clock_block.tone.as_deref(), Some("dusk"));
    assert!(
        clock_block
            .styles
            .get("--df-clock-hands")
            .is_some_and(|svg| svg.ends_with("%3C/svg%3E\")")),
        "SVG clock hands data URI must not be truncated"
    );
    let updating_block = tv_live
        .custom_blocks
        .iter()
        .find(|b| b.id == "world_updating_badge")
        .expect("world_updating_badge emitted");
    assert_eq!(
        updating_block.label.as_deref(),
        Some("Updating the world — Storyteller…")
    );

    // Fallback cleanly when live clock/updating are absent.
    let tv_idle = engine
        .compose_ui(&UiContextInput {
            surface: UiSurface::Tv,
            screen: "lobby".to_owned(),
            ..UiContextInput::default()
        })
        .expect("compose_ui fallback without clock");
    assert!(tv_idle.custom_blocks.is_empty());
}

#[test]
fn script_crud_supports_list_read_write_delete_and_rolls_back_on_error() {
    let dir = TempDir::new().expect("tempdir");
    let initial_helper =
        "return { level_id = \"34eb266d\", preset = \"bandit_captain\", fallback_brawl_ac = 10 }\n";
    write_script(&dir, "helper.lua", initial_helper);
    write_script(
        &dir,
        "director.lua",
        r#"
local helper = require("helper")
local M = {}
function M.resolve_encounter_route(_input)
    return {
        level_id = helper.level_id,
        preset = helper.preset,
        fallback_brawl_ac = helper.fallback_brawl_ac,
    }
end
return M
"#,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");

    // List & read scripts.
    let listed = engine.list_scripts().expect("list_scripts");
    let names: Vec<&str> = listed.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["director.lua", "helper.lua"]);

    let doc = engine.read_script("helper.lua").expect("read_script");
    assert_eq!(doc.content, initial_helper);

    // Security & validation guards.
    assert!(matches!(
        engine.read_script("../escape.lua"),
        Err(RoleplayLuaError::PathEscape(_))
    ));
    assert!(matches!(
        engine.write_script_and_reload("sub/bad.lua", "return {}"),
        Err(RoleplayLuaError::PathEscape(_))
    ));
    assert!(matches!(
        engine.write_script_and_reload("bad\0.lua", "return {}"),
        Err(RoleplayLuaError::PathEscape(_))
    ));
    assert!(matches!(
        engine.write_script_and_reload("notes.txt", "hello"),
        Err(RoleplayLuaError::InvalidScript(_))
    ));
    let oversized = "a".repeat(256 * 1024 + 1);
    assert!(matches!(
        engine.write_script_and_reload("huge.lua", &oversized),
        Err(RoleplayLuaError::InvalidScript(_))
    ));
    assert!(matches!(
        engine.delete_script_and_reload("director.lua"),
        Err(RoleplayLuaError::InvalidScript(_))
    ));

    // Valid write_script_and_reload updates live VM immediately.
    let updated_helper =
        "return { level_id = \"58d333ae\", preset = \"wolves\", fallback_brawl_ac = 12 }\n";
    let write_res = engine
        .write_script_and_reload("helper.lua", updated_helper)
        .expect("valid write succeeds");
    assert_eq!(write_res.name, "helper.lua");
    assert_eq!(write_res.action, "write");
    assert!(write_res.status.last_reload_ok);
    let route = engine
        .resolve_encounter_route(&EncounterRouteInput::default())
        .expect("route after valid write");
    assert_eq!(route.level_id, "58d333ae");
    assert_eq!(route.fallback_brawl_ac, 12);

    // Broken syntax on existing script must roll back file AND keep VM clean on updated_helper!
    let bad_err = engine
        .write_script_and_reload("helper.lua", "return { broken = !!!")
        .expect_err("syntax error must be rejected");
    match bad_err {
        RoleplayLuaError::ScriptReloadRejected {
            name,
            error,
            rolled_back,
        } => {
            assert_eq!(name, "helper.lua");
            assert!(rolled_back, "existing script must roll back cleanly");
            assert!(!error.is_empty(), "exact Lua error must be reported");
        }
        other => panic!("expected ScriptReloadRejected, got {other:?}"),
    }
    assert!(engine.status().last_reload_ok);
    assert_eq!(
        engine.read_script("helper.lua").expect("re-read").content,
        updated_helper
    );
    let after_rollback = engine
        .resolve_encounter_route(&EncounterRouteInput::default())
        .expect("VM stays alive after rollback");
    assert_eq!(after_rollback.level_id, "58d333ae");

    // Broken syntax on a brand-new script must remove the file on rollback.
    let new_bad = engine
        .write_script_and_reload("brand_new.lua", "local x = ???")
        .expect_err("broken new script must be rejected");
    assert!(matches!(
        new_bad,
        RoleplayLuaError::ScriptReloadRejected {
            rolled_back: true,
            ..
        }
    ));
    assert!(matches!(
        engine.read_script("brand_new.lua"),
        Err(RoleplayLuaError::ScriptNotFound(_))
    ));

    // Deleting a required script must fail reload and restore the file!
    let del_required = engine
        .delete_script_and_reload("helper.lua")
        .expect_err("deleting required helper must roll back");
    assert!(matches!(
        del_required,
        RoleplayLuaError::ScriptReloadRejected {
            rolled_back: true,
            ..
        }
    ));
    assert!(engine.status().last_reload_ok);
    assert_eq!(
        engine.read_script("helper.lua").expect("restored").content,
        updated_helper
    );

    // Creating and deleting an unrequired scratch script succeeds cleanly.
    engine
        .write_script_and_reload("scratch.lua", "return { ok = true }\n")
        .expect("create scratch.lua");
    let del_ok = engine
        .delete_script_and_reload("scratch.lua")
        .expect("delete scratch.lua");
    assert_eq!(del_ok.action, "delete");
    assert_eq!(del_ok.bytes, 0);
    assert!(matches!(
        engine.read_script("scratch.lua"),
        Err(RoleplayLuaError::ScriptNotFound(_))
    ));
}

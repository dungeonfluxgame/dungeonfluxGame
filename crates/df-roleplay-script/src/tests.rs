use std::{collections::BTreeMap, fs};

use tempfile::TempDir;

use crate::{
    DirectorHookInput, DirectorHookKind, PacingInput, RoleplayActorView, RoleplayClockView,
    RoleplayCommand, RoleplayEvent, RoleplayHostSnapshot, RoleplayLocationView, RoleplayLuaEngine,
    RoleplayLuaError, ScheduleActorInput, ScheduleInput, ScheduleLocationInput, StageActorInput,
    StageComposeInput, VisualStrategyInput,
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
        r#"
local M = {}

function M.evaluate_pacing(_input)
    while true do
    end
end

return M
"#,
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
        r#"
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
"#,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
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
        r#"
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
"#,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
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
        r#"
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
"#,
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
        r#"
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
"#,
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
        r#"
local M = {}

function M.handle_event(_event)
    rp.cmd.advance_clock(10)
    rp.log("info", "v1")
end

return M
"#,
    );

    let mut engine = RoleplayLuaEngine::load(dir.path()).expect("load engine");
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
        r#"
local M = {}

function M.handle_event(_event)
    for _ = 1, 200 do
        rp.cmd.advance_clock(1)
    end
end

return M
"#,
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

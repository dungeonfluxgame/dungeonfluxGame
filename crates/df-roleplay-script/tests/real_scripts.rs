use std::fs;
use std::path::{Path, PathBuf};

use df_roleplay_script::{
    DirectorHookInput, DirectorHookKind, PacingInput, PromptPolicyInput, RoleplayLuaEngine,
    ScheduleActorInput, ScheduleInput, ScheduleLocationInput, StageActorInput, StageComposeInput,
    TurnPolicyInput, VisualStrategyInput,
};
use tempfile::TempDir;

const REAL_SCRIPT_FILES: [&str; 14] = [
    "battle_view.lua",
    "clock_policy.lua",
    "config.lua",
    "director.lua",
    "expressions.lua",
    "journal_policy.lua",
    "pacing.lua",
    "prompts.lua",
    "schedule.lua",
    "social_voice.lua",
    "staging.lua",
    "turn_policy.lua",
    "ui.lua",
    "util.lua",
];

fn real_scripts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/roleplay/scripts")
}

fn sample_stage_input(hero_beat: usize) -> StageComposeInput {
    StageComposeInput {
        location_id: "tavern".to_owned(),
        pov_id: "hearth".to_owned(),
        actors: vec![
            StageActorInput {
                actor_key: "hero_aria".to_owned(),
                display_name: "Aria".to_owned(),
                dominant_emotion: "joy".to_owned(),
                speaking: true,
                speech_beat: hero_beat,
                is_party_hero: true,
                ready_emotions: vec!["joy".to_owned()],
                has_talking_frames: true,
                fallback_picture: None,
                layer: String::new(),
                damage_state: String::new(),
                ..Default::default()
            },
            StageActorInput {
                actor_key: "npc_brom".to_owned(),
                display_name: "Brom".to_owned(),
                dominant_emotion: "amusement".to_owned(),
                speaking: false,
                speech_beat: 0,
                is_party_hero: false,
                ready_emotions: vec!["joy".to_owned()],
                has_talking_frames: true,
                fallback_picture: None,
                layer: String::new(),
                damage_state: String::new(),
                ..Default::default()
            },
        ],
    }
}

#[test]
fn real_assets_roleplay_scripts_load_and_run_all_five_entrypoints() {
    let scripts_dir = real_scripts_dir();
    let mut engine = RoleplayLuaEngine::load(&scripts_dir).expect("load real roleplay scripts");

    let status = engine.status();
    assert!(status.enabled);
    assert!(status.last_reload_ok);
    assert!(status.last_error.is_none());
    assert_eq!(status.reload_count, 0);
    for expected in REAL_SCRIPT_FILES {
        assert!(
            status.loaded_files.iter().any(|file| file == expected),
            "expected {expected} in loaded_files: {:?}",
            status.loaded_files
        );
    }

    // 1. Visual strategy: composition dialogue skip vs room change vs full-screen override.
    let dialogue_skip = engine
        .decide_visual_strategy(&VisualStrategyInput {
            configured_override: None,
            location_id: "tavern".to_owned(),
            pov_id: None,
            lighting_band: String::new(),
            room_changed: false,
            pov_changed: false,
            lighting_changed: false,
            room_dirty: false,
            turn_render_requested: true,
        })
        .expect("decide_visual_strategy dialogue skip");
    assert_eq!(dialogue_skip.strategy, "composition");
    assert!(!dialogue_skip.should_render_plate);
    assert_eq!(dialogue_skip.selected_pov, "establishing");
    assert_eq!(dialogue_skip.lighting_band, "day");

    let room_change = engine
        .decide_visual_strategy(&VisualStrategyInput {
            configured_override: None,
            location_id: "market".to_owned(),
            pov_id: Some("alley".to_owned()),
            lighting_band: "dusk".to_owned(),
            room_changed: true,
            pov_changed: false,
            lighting_changed: false,
            room_dirty: false,
            turn_render_requested: false,
        })
        .expect("decide_visual_strategy room change");
    assert_eq!(room_change.strategy, "composition");
    assert!(room_change.should_render_plate);
    assert_eq!(room_change.selected_pov, "alley");
    assert_eq!(room_change.lighting_band, "dusk");

    let full_screen = engine
        .decide_visual_strategy(&VisualStrategyInput {
            configured_override: Some("full_screen_reference".to_owned()),
            location_id: "market".to_owned(),
            pov_id: Some("wide".to_owned()),
            lighting_band: "night".to_owned(),
            room_changed: false,
            pov_changed: false,
            lighting_changed: false,
            room_dirty: false,
            turn_render_requested: true,
        })
        .expect("decide_visual_strategy full_screen_reference");
    assert_eq!(full_screen.strategy, "full_screen_reference");
    assert!(full_screen.should_render_plate);
    assert_eq!(full_screen.selected_pov, "wide");
    assert_eq!(full_screen.lighting_band, "night");

    // 2. Storybook stage composition: sides, facing, active speaker scale/z, beats, Tier-2 mood.
    let stage = engine
        .compose_storybook_stage(&sample_stage_input(0))
        .expect("compose_storybook_stage");
    assert_eq!(stage.location_id, "tavern");
    assert_eq!(stage.pov_id, "hearth");
    assert_eq!(stage.figures.len(), 2);

    let hero = &stage.figures[0];
    assert_eq!(hero.actor_key, "hero_aria");
    assert_eq!(hero.facing, "right");
    assert!(hero.x_percent < 50.0, "hero should stand on left stage");
    assert!((hero.scale - 1.06).abs() < 1e-5);
    assert!(hero.z_index >= 50);
    assert!(hero.speaking);
    assert!(hero.use_talking);
    assert_eq!(hero.mood_key, "talking");
    assert_eq!(hero.frame_index, 0);

    let npc = &stage.figures[1];
    assert_eq!(npc.actor_key, "npc_brom");
    assert_eq!(npc.facing, "left");
    assert!(npc.x_percent > 50.0, "npc should stand on right stage");
    assert!((npc.scale - 0.96).abs() < 1e-5);
    assert!(npc.z_index < hero.z_index);
    assert!(!npc.speaking);
    assert!(!npc.use_talking);
    // Unready emotions settle to calm idle ("trust") rather than spurious celebratory "joy".
    assert_eq!(npc.mood_key, "trust");

    for beat in 0..=3 {
        let cycled = engine
            .compose_storybook_stage(&sample_stage_input(beat))
            .expect("compose_storybook_stage talking beat");
        assert!(cycled.figures[0].use_talking);
        assert_eq!(cycled.figures[0].frame_index, beat % 3);
    }

    // 3. Pacing guardrails: stall world move, obstacle cap, 480-min clamp, emotion settle.
    let pacing = engine
        .evaluate_pacing(&PacingInput {
            turns_in_room: 4,
            obstacle_checks: 2,
            obstacle_turns: 1,
            turns_since_world_move: 3,
            requested_time_advance_min: 720,
            turns_since_emotion_shift: 4,
        })
        .expect("evaluate_pacing triggered");
    assert!(pacing.force_obstacle_resolution);
    assert!(pacing.inject_world_move);
    assert_eq!(pacing.clamped_time_advance_min, 480);
    assert!(pacing.settle_emotions);

    let calm_pacing = engine
        .evaluate_pacing(&PacingInput {
            turns_in_room: 2,
            obstacle_checks: 1,
            obstacle_turns: 2,
            turns_since_world_move: 1,
            requested_time_advance_min: 45,
            turns_since_emotion_shift: 2,
        })
        .expect("evaluate_pacing calm");
    assert!(!calm_pacing.force_obstacle_resolution);
    assert!(!calm_pacing.inject_world_move);
    assert_eq!(calm_pacing.clamped_time_advance_min, 45);
    assert!(!calm_pacing.settle_emotions);

    // 4. Cast schedule: active/departed, 1-hop prewarm, 2-hour lookahead, 2-hop boss detection.
    let schedule = engine
        .evaluate_cast_schedule(&ScheduleInput {
            current_location_id: "tavern".to_owned(),
            now_minute: 600,
            locations: vec![
                ScheduleLocationInput {
                    location_id: "tavern".to_owned(),
                    adjacent_locations: vec!["market".to_owned()],
                    lighting_mode: "interior".to_owned(),
                },
                ScheduleLocationInput {
                    location_id: "market".to_owned(),
                    adjacent_locations: vec!["tavern".to_owned(), "citadel".to_owned()],
                    lighting_mode: "day".to_owned(),
                },
                ScheduleLocationInput {
                    location_id: "citadel".to_owned(),
                    adjacent_locations: vec!["market".to_owned(), "abyss".to_owned()],
                    lighting_mode: "night".to_owned(),
                },
                ScheduleLocationInput {
                    location_id: "abyss".to_owned(),
                    adjacent_locations: vec!["citadel".to_owned()],
                    lighting_mode: "night".to_owned(),
                },
            ],
            cast: vec![
                ScheduleActorInput {
                    actor_key: "barkeep".to_owned(),
                    location_id: "tavern".to_owned(),
                    role: "npc".to_owned(),
                    from_minute: Some(480),
                    until_minute: Some(1200),
                    next_location_id: None,
                },
                ScheduleActorInput {
                    actor_key: "courier".to_owned(),
                    location_id: "tavern".to_owned(),
                    role: "npc".to_owned(),
                    from_minute: Some(480),
                    until_minute: Some(580),
                    next_location_id: Some("market".to_owned()),
                },
                ScheduleActorInput {
                    actor_key: "merchant".to_owned(),
                    location_id: "market".to_owned(),
                    role: "npc".to_owned(),
                    from_minute: Some(700),
                    until_minute: None,
                    next_location_id: None,
                },
                ScheduleActorInput {
                    actor_key: "night_watch".to_owned(),
                    location_id: "market".to_owned(),
                    role: "npc".to_owned(),
                    from_minute: Some(900),
                    until_minute: None,
                    next_location_id: None,
                },
                ScheduleActorInput {
                    actor_key: "iron_warden".to_owned(),
                    location_id: "citadel".to_owned(),
                    role: "boss".to_owned(),
                    from_minute: None,
                    until_minute: None,
                    next_location_id: None,
                },
                ScheduleActorInput {
                    actor_key: "far_tyrant".to_owned(),
                    location_id: "abyss".to_owned(),
                    role: "antagonist".to_owned(),
                    from_minute: None,
                    until_minute: None,
                    next_location_id: None,
                },
            ],
        })
        .expect("evaluate_cast_schedule");
    assert_eq!(schedule.active_actors, vec!["barkeep"]);
    assert_eq!(schedule.departed_actors, vec!["courier"]);
    assert_eq!(schedule.prewarm_locations, vec!["tavern", "market"]);
    assert_eq!(schedule.prewarm_actors, vec!["barkeep", "merchant"]);
    assert_eq!(schedule.upcoming_bosses, vec!["iron_warden"]);

    // 5. Director lifecycle hooks for all five DirectorHookKind variants.
    let scene_open = engine
        .run_director_hook(
            DirectorHookKind::SceneOpen,
            &DirectorHookInput {
                location_id: "tavern".to_owned(),
                pov_id: String::new(),
                turn_index: 0,
                world_minute: 540,
                payload: serde_json::json!({}),
            },
        )
        .expect("SceneOpen hook");
    assert_eq!(scene_open.pov_override.as_deref(), Some("establishing"));
    assert_eq!(scene_open.lighting_hint.as_deref(), Some("day"));
    assert!(!scene_open.notes.is_empty());

    let pre_turn = engine
        .run_director_hook(
            DirectorHookKind::PreTurn,
            &DirectorHookInput {
                location_id: "tavern".to_owned(),
                pov_id: "hearth".to_owned(),
                turn_index: 1,
                world_minute: 545,
                payload: serde_json::json!({ "urgent": true }),
            },
        )
        .expect("PreTurn hook");
    assert_eq!(pre_turn.tempo_hint.as_deref(), Some("brisk"));
    assert!(!pre_turn.notes.is_empty());

    let post_turn = engine
        .run_director_hook(
            DirectorHookKind::PostTurn,
            &DirectorHookInput {
                location_id: "tavern".to_owned(),
                pov_id: "hearth".to_owned(),
                turn_index: 4,
                world_minute: 560,
                payload: serde_json::json!({ "room_stalled": true }),
            },
        )
        .expect("PostTurn hook");
    assert_eq!(post_turn.tempo_hint.as_deref(), Some("escalate"));
    assert!(!post_turn.notes.is_empty());

    let clock_tick = engine
        .run_director_hook(
            DirectorHookKind::ClockTick,
            &DirectorHookInput {
                location_id: "tavern".to_owned(),
                pov_id: "hearth".to_owned(),
                turn_index: 5,
                world_minute: 1320,
                payload: serde_json::json!({}),
            },
        )
        .expect("ClockTick hook");
    assert_eq!(clock_tick.lighting_hint.as_deref(), Some("night"));
    assert_eq!(clock_tick.tempo_hint.as_deref(), Some("tense"));
    assert!(!clock_tick.notes.is_empty());

    let cast_change = engine
        .run_director_hook(
            DirectorHookKind::CastChange,
            &DirectorHookInput {
                location_id: "citadel".to_owned(),
                pov_id: "hall".to_owned(),
                turn_index: 6,
                world_minute: 1330,
                payload: serde_json::json!({ "role": "boss" }),
            },
        )
        .expect("CastChange hook");
    assert_eq!(cast_change.pov_override.as_deref(), Some("dramatic"));
    assert_eq!(cast_change.tempo_hint.as_deref(), Some("tense"));
    assert!(!cast_change.notes.is_empty());

    // 6. Character expression & talking strip schedule (14 slots, 3 cues each, Tier 1 + Tier 2).
    let expressions = engine.plan_expressions().expect("plan_expressions");
    assert_eq!(expressions.slots.len(), 14);
    let tier1_count = expressions
        .slots
        .iter()
        .filter(|slot| slot.tier == 1)
        .count();
    let tier2_count = expressions
        .slots
        .iter()
        .filter(|slot| slot.tier == 2)
        .count();
    assert_eq!(tier1_count, 6);
    assert_eq!(tier2_count, 8);
    for slot in &expressions.slots {
        assert!(!slot.key.trim().is_empty(), "slot key must be non-empty");
        assert!(
            !slot.label.trim().is_empty(),
            "slot label must be non-empty"
        );
        assert!(
            !slot.fallback_key.trim().is_empty(),
            "slot fallback_key must be non-empty"
        );
        assert_eq!(slot.cues.len(), 3);
        for cue in &slot.cues {
            assert!(
                !cue.trim().is_empty(),
                "cue for {} must be non-empty",
                slot.key
            );
        }
    }
    let disgust = expressions
        .slots
        .iter()
        .find(|slot| slot.key == "disgust")
        .expect("disgust slot");
    assert_eq!(disgust.tier, 2);
    assert_eq!(disgust.fallback_key, "irritation");
    let embarrassment = expressions
        .slots
        .iter()
        .find(|slot| slot.key == "embarrassment")
        .expect("embarrassment slot");
    assert_eq!(embarrassment.tier, 2);
    assert_eq!(embarrassment.fallback_key, "fear");

    // 7. Hot-reloadable prompt, turn, journal, and nameplate policies.
    assert!(!engine.show_stage_nameplates());

    let prompt_policy = engine
        .eval_prompt_policy(&PromptPolicyInput {
            location_id: "tavern".to_owned(),
            location_name: "The Lantern Taproom".to_owned(),
            lighting_band: "dusk".to_owned(),
            weather: "rain".to_owned(),
            is_indoor: true,
            is_admin: false,
            music_mood: "danger".to_owned(),
            active_speaker: Some("Brom".to_owned()),
            departed_npcs: vec!["Courier".to_owned()],
            is_continuing_beat: true,
            is_storyteller_clarification: false,
        })
        .expect("eval_prompt_policy");
    assert!(prompt_policy.storyteller_addendum.contains("V-WRITE01"));
    assert!(prompt_policy.storyteller_addendum.contains("Courier"));
    assert!(
        prompt_policy
            .storyteller_addendum
            .contains("High-agency suggested action cards")
    );
    assert!(prompt_policy.npc_dialogue_addendum.contains("V-SCRIPT02"));
    assert!(prompt_policy.npc_dialogue_addendum.contains("V-DM03"));
    assert!(
        prompt_policy
            .npc_dialogue_addendum
            .contains("High-agency suggested replies")
    );
    assert!(!prompt_policy.scene_plate_direction.is_empty());
    assert!(
        prompt_policy
            .scene_plate_avoid_terms
            .iter()
            .any(|term| term == "giant countertop")
    );
    assert!(
        prompt_policy
            .exchange_escalation_directive
            .contains("DANGER")
    );

    let calm_turn = engine
        .eval_turn_policy(&TurnPolicyInput::default())
        .expect("eval_turn_policy default");
    assert_eq!(calm_turn.max_exchange_beats, 1);
    assert!(calm_turn.pre_unlock_exchange_beats);
    assert_eq!(calm_turn.post_roll_settle_delay_ms, 1200);
    assert!(calm_turn.allow_suppress_dm_narration);
    assert!(!calm_turn.preserve_travel_speech);
    assert_eq!(calm_turn.card_history_window, 15);
    assert_eq!(calm_turn.turn_watchdog_timeout_secs, 120);
    assert!(calm_turn.roll_needs_intent_template.contains("{check}"));

    // BL-27: Clarifying / world-knowledge questions route directly to Storyteller/DM.
    let skiff_route = engine
        .decide_dialogue_routing(&df_roleplay_script::DialogueRoutingInput {
            is_admin_override: false,
            action_kind: "answer".to_owned(),
            target_npc: Some("Orrin Pike".to_owned()),
            target_is_present: true,
            present_npc_count: 2,
            pacing_directive: "normal".to_owned(),
            action_text: "what is a skiff?".to_owned(),
        })
        .expect("decide_dialogue_routing skiff clarification");
    assert_eq!(skiff_route.mode, "storyteller_clarification");
    assert!(skiff_route.is_storyteller_clarification);
    assert!(!skiff_route.use_direct_fast_path);
    assert_eq!(skiff_route.max_exchange_beats, 0);

    let npc_direct_route = engine
        .decide_dialogue_routing(&df_roleplay_script::DialogueRoutingInput {
            is_admin_override: false,
            action_kind: "answer".to_owned(),
            target_npc: Some("Orrin Pike".to_owned()),
            target_is_present: true,
            present_npc_count: 2,
            pacing_directive: "normal".to_owned(),
            action_text: "what do you know about the skiff?".to_owned(),
        })
        .expect("decide_dialogue_routing direct npc");
    assert_eq!(npc_direct_route.mode, "direct_npc_fast_path");
    assert!(!npc_direct_route.is_storyteller_clarification);
    assert!(npc_direct_route.use_direct_fast_path);

    // BL-33: Dynamic world-clock time dilation (heavy interaction = 30m/hr, high pace = 15m/hr).
    let heavy_clock = engine
        .eval_world_clock_policy(&df_roleplay_script::WorldClockPolicyInput {
            hour: 9,
            minute: 0,
            period: "morning".to_owned(),
            weather: "clear".to_owned(),
            role: None,
            pace_mode: Some("heavy_interaction".to_owned()),
        })
        .expect("eval_world_clock_policy heavy_interaction");
    assert!((heavy_clock.game_minutes_per_real_minute - 2.0).abs() < 1e-6);

    let high_pace_clock = engine
        .eval_world_clock_policy(&df_roleplay_script::WorldClockPolicyInput {
            hour: 9,
            minute: 0,
            period: "morning".to_owned(),
            weather: "clear".to_owned(),
            role: None,
            pace_mode: Some("high_pace".to_owned()),
        })
        .expect("eval_world_clock_policy high_pace");
    assert!((high_pace_clock.game_minutes_per_real_minute - 4.0).abs() < 1e-6);

    let danger_turn = engine
        .eval_turn_policy(&TurnPolicyInput {
            has_roll: false,
            music_mood: "combat_start".to_owned(),
            speech_playing: true,
            is_escalated: true,
            is_composition: true,
            ..TurnPolicyInput::default()
        })
        .expect("eval_turn_policy combat");
    assert_eq!(danger_turn.max_exchange_beats, 1);
    assert!(danger_turn.pre_unlock_exchange_beats);
    assert_eq!(danger_turn.post_roll_settle_delay_ms, 4500);
    assert!(!danger_turn.allow_suppress_dm_narration);
    assert!(danger_turn.preserve_travel_speech);

    let journal = engine.eval_journal_policy().expect("eval_journal_policy");
    assert_eq!(journal.max_clue_chars, 480);
    assert!((journal.dedup_token_overlap_ratio - 0.75).abs() < 1e-9);
    assert!(journal.keep_distinct_documents_separate);
    assert!(journal.bridge_open_clues_to_leads);
    assert_eq!(journal.multi_hop_via_prefix, "Via ");
}

#[test]
fn real_scripts_copy_hot_reloads_live_and_rolls_back_on_syntax_error() {
    let src_dir = real_scripts_dir();
    let temp_dir = TempDir::new().expect("create tempdir");

    for file in REAL_SCRIPT_FILES {
        fs::copy(src_dir.join(file), temp_dir.path().join(file))
            .expect("copy real roleplay script");
    }

    let mut engine = RoleplayLuaEngine::load(temp_dir.path()).expect("load copied scripts");
    engine.set_reload_throttle(std::time::Duration::ZERO);
    let stage_input = sample_stage_input(0);

    let initial = engine
        .compose_storybook_stage(&stage_input)
        .expect("initial stage compose");
    assert!((initial.figures[0].scale - 1.06).abs() < 1e-5);
    assert_eq!(engine.status().reload_count, 0);
    assert!(engine.status().last_reload_ok);

    // Edit config.lua (with a comment line so file length changes immediately for ScriptWatch).
    let config_path = temp_dir.path().join("config.lua");
    let config_src = fs::read_to_string(&config_path).expect("read config.lua");
    let updated_config = config_src.replacen(
        "M.speaker_scale = 1.06",
        "-- hot reload override\nM.speaker_scale = 1.25",
        1,
    );
    assert_ne!(updated_config, config_src, "speaker_scale line must exist");
    fs::write(&config_path, updated_config).expect("write updated config.lua");

    let reloaded = engine
        .compose_storybook_stage(&stage_input)
        .expect("hot-reloaded stage compose");
    assert_eq!(engine.status().reload_count, 1);
    assert!(engine.status().last_reload_ok);
    assert!((reloaded.figures[0].scale - 1.25).abs() < 1e-5);

    // Break staging.lua with invalid Lua syntax and verify fail-closed rollback.
    let staging_path = temp_dir.path().join("staging.lua");
    let original_staging = fs::read_to_string(&staging_path).expect("read staging.lua");
    fs::write(
        &staging_path,
        "local M = {\nfunction M.compose_storybook_stage( BROKEN SYNTAX !!!\n",
    )
    .expect("write broken staging.lua");

    let broken_reload = engine.reload_if_changed();
    assert!(
        matches!(broken_reload, Some(Err(_))),
        "expected reload error on broken staging.lua, got {broken_reload:?}"
    );
    assert!(!engine.status().last_reload_ok);
    assert!(engine.status().last_error.is_some());
    assert_eq!(engine.status().reload_count, 1);

    let during_error = engine
        .compose_storybook_stage(&stage_input)
        .expect("last-good VM must remain active");
    assert!((during_error.figures[0].scale - 1.25).abs() < 1e-5);

    // Restore valid staging.lua and verify clean recovery.
    fs::write(&staging_path, original_staging).expect("restore valid staging.lua");
    let recovered = engine
        .compose_storybook_stage(&stage_input)
        .expect("recovered stage compose");
    assert!(engine.status().last_reload_ok);
    assert!(engine.status().last_error.is_none());
    assert_eq!(engine.status().reload_count, 2);
    assert!((recovered.figures[0].scale - 1.25).abs() < 1e-5);
}

#[test]
fn real_battle_view_lua_resolves_default_saved_replay_and_emits_spawn_transition_configure() {
    use df_roleplay_script::{
        BattleViewInput, RoleplayCommand, RoleplayEvent, RoleplayHostSnapshot,
    };

    let scripts_dir = real_scripts_dir();
    let mut engine = RoleplayLuaEngine::load(&scripts_dir).expect("load real roleplay scripts");

    let default_spec = engine
        .resolve_battle_view(&BattleViewInput::default())
        .expect("resolve default battle view");
    assert_eq!(default_spec.level, "74a03f36");
    assert_eq!(
        default_spec.replay_id.as_deref(),
        Some("74a03f36-1797360705498-8")
    );
    assert_eq!(default_spec.preset, "warband");
    assert!(!default_spec.dev_tools);
    assert!(default_spec.resume_live);
    assert!(!default_spec.review_only);
    assert_eq!(default_spec.transition_style, "fade");

    let review_spec = engine
        .resolve_battle_view(&BattleViewInput {
            review_only: true,
            dev_tools: Some(true),
            ..Default::default()
        })
        .expect("resolve review-only battle view");
    assert!(review_spec.review_only);
    assert!(!review_spec.resume_live);
    assert!(review_spec.dev_tools);

    let barn_spec = engine
        .resolve_battle_view(&BattleViewInput {
            arena: Some("barn".to_owned()),
            transition_style: Some("wipe".to_owned()),
            transition_ms: Some(900),
            paused: Some(true),
            seek_step: Some(4),
            ..Default::default()
        })
        .expect("resolve barn battle view");
    assert_eq!(barn_spec.level, "58d333ae");
    assert_eq!(barn_spec.replay_id.as_deref(), Some("latest"));
    assert_eq!(barn_spec.transition_style, "wipe");
    assert_eq!(barn_spec.transition_ms, 900);
    assert_eq!(barn_spec.paused, Some(true));
    assert_eq!(barn_spec.seek_step, Some(4));
    assert!(!barn_spec.resume_live);

    // Verify Lua scripts can emit spawn, transition, and configure battle view commands via rp.cmd.
    let temp = TempDir::new().expect("tempdir");
    for file in REAL_SCRIPT_FILES {
        fs::copy(scripts_dir.join(file), temp.path().join(file)).expect("copy script");
    }
    let dir_path = temp.path().join("director.lua");
    let orig = fs::read_to_string(&dir_path).expect("read director.lua");
    let patched = orig.replacen(
        "return M",
        concat!(
            "local _orig_handle = M.handle_event\n",
            "function M.handle_event(event)\n",
            "  if event and event.kind == 'battle_view_test' then\n",
            "    M.battle_view.spawn({ arena = 'church' })\n",
            "    M.battle_view.configure({ preset = 'goblin_ambush', paused = true, seek_step = 2 })\n",
            "    M.battle_view.transition({ to = 'tabletop', transition_style = 'cut', transition_ms = 0 })\n",
            "    return\n",
            "  end\n",
            "  return _orig_handle(event)\n",
            "end\n",
            "return M",
        ),
        1,
    );
    fs::write(&dir_path, patched).expect("write patched director.lua");

    let mut test_engine = RoleplayLuaEngine::load(temp.path()).expect("load patched");
    let dispatched = test_engine
        .dispatch_event(
            &RoleplayEvent {
                kind: "battle_view_test".to_owned(),
                ..Default::default()
            },
            RoleplayHostSnapshot::default(),
        )
        .expect("dispatch battle_view_test");
    assert_eq!(dispatched.commands.len(), 3);
    assert!(matches!(
        &dispatched.commands[0],
        RoleplayCommand::SpawnBattleView(spec)
            if spec.level == "34eb266d" && spec.replay_id.as_deref() == Some("34eb266d-1797311560805-47")
    ));
    assert!(matches!(
        &dispatched.commands[1],
        RoleplayCommand::ConfigureBattleView(spec)
            if spec.preset == "goblin_ambush" && spec.paused == Some(true) && spec.seek_step == Some(2)
    ));
    assert!(matches!(
        &dispatched.commands[2],
        RoleplayCommand::TransitionBattleView { to, spec }
            if to == "tabletop" && spec.transition_style == "cut" && spec.fixture == "painters_day.json"
    ));
}

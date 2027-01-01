-- Roleplay director configuration for DungeonFlux.
-- Pure Lua 5.4 data table; live-editable with zero Rust recompilation.
-- Runs inside the hardened server-only `df-roleplay-script` sandbox (no io/os/debug).

local M = {}

--------------------------------------------------------------------------------
-- Visual Strategy
--------------------------------------------------------------------------------

--- Default visual strategy when no per-session override is supplied.
--- Valid values: "composition" (storybook background plate + layered sprites)
--- or "full_screen_reference" (full-frame turn renders).
M.visual_strategy = "composition"

--- Fallback camera POV when a scene opens without an explicit POV id.
M.default_pov = "establishing"

--- Fallback lighting band when none is provided by the scene or world clock.
M.default_lighting_band = "day"

--------------------------------------------------------------------------------
-- Storybook Stage Layout & Emotion Fallbacks
--------------------------------------------------------------------------------

--- Horizontal stage bounds (percentage of viewport width) for party heroes (left).
M.hero_x_min = 18.0
M.hero_x_max = 42.0

--- Horizontal stage bounds (percentage of viewport width) for NPCs (right).
M.npc_x_min = 58.0
M.npc_x_max = 82.0

--- Center horizontal anchor when exactly one actor is on stage.
M.single_actor_x = 50.0

--- Shared baseline vertical anchor (percentage from top of viewport).
M.stage_y_percent = 80.0

--- Scale multipliers for active speaker vs. listening figures.
M.speaker_scale = 1.06
M.listener_scale = 0.96

--- Base z-index offsets so the active speaker always layers above listeners.
M.speaker_z_base = 50
M.listener_z_base = 10

--- Number of animation frames cycled by `speech_beat % frame_count`.
M.talking_frame_count = 3
M.idle_frame_count = 3

--- Default Tier-1 mood key when an emotion has no ready asset and no Tier-2 mapping.
M.default_emotion = "pride"

--- Hardened calm/baseline pose policy so staged characters always adopt natural, scene-fitting
--- stances instead of stiff neutral mannequin poses.
M.calm_pose_policy = {
    hero_calm_mood = "pride",
    hero_calm_frame = 1,
    npc_calm_prefer_talking = true,
    npc_calm_fallback_frame = 1,
}

--- Scene-adaptive figure lighting & color-match CSS filters keyed by lighting band.
--- Applied live via `--df-figure-filter` in `ui.lua` so cutouts sit inside the live-action backdrop.
M.figure_filter_by_lighting_band = {
    dawn = "saturate(0.86) contrast(0.93) brightness(0.92) sepia(0.10) drop-shadow(-0.4cqw 0.2cqw 0.8cqw rgba(10, 12, 24, 0.48))",
    day = "saturate(0.84) contrast(0.92) brightness(0.94) sepia(0.06) drop-shadow(-0.4cqw 0.2cqw 0.8cqw rgba(4, 8, 16, 0.45))",
    dusk = "saturate(0.90) contrast(0.95) brightness(0.88) sepia(0.16) drop-shadow(-0.5cqw 0.25cqw 0.9cqw rgba(16, 8, 12, 0.56))",
    night = "saturate(0.76) contrast(0.96) brightness(0.76) hue-rotate(-8deg) drop-shadow(-0.4cqw 0.25cqw 1.0cqw rgba(2, 5, 14, 0.72))",
    indoor_fixed = "saturate(0.88) contrast(0.94) brightness(0.90) sepia(0.12) drop-shadow(-0.35cqw 0.2cqw 0.85cqw rgba(12, 8, 6, 0.58))",
}

--- Dynamic weather modifier catalog (random roll or narrative-driven override).
--- Every background plate prompt always injects `world_clock.weather` + time-of-day lighting;
--- `ui.lua` reads `active_weather` to harmonize figure grading and atmospheric stage tint.
M.active_weather = "rain"
M.weather_mode = "narrative_or_random" -- "narrative_or_random" | "locked"
M.weather_presets = {
    clear = {
        label = "Clear skies",
        plate_cue = "clear crisp air, clean atmospheric perspective, bright sky reflections",
        stage_tint = "transparent",
    },
    mist = {
        label = "Rolling river mist",
        plate_cue = "cool drifting mist softening distant roofs, damp stone sheen, diffused highlights",
        stage_tint = "rgba(182, 206, 224, 0.08)",
    },
    drizzle = {
        label = "Light drizzle",
        plate_cue = "fine silver drizzle, glistening wet cobblestones, pooled rainwater reflections",
        stage_tint = "rgba(120, 152, 186, 0.11)",
    },
    rain = {
        label = "Steady rain",
        plate_cue = "slanting steady rainfall, drenched eaves, rippling puddles, moody overcast sky",
        stage_tint = "rgba(72, 102, 142, 0.16)",
    },
    storm = {
        label = "Thunderstorm",
        plate_cue = "heavy storm clouds, wind-driven rain sheets, dramatic lightning rim-light and dark wet stone",
        stage_tint = "rgba(32, 48, 78, 0.22)",
    },
    overcast = {
        label = "Heavy overcast",
        plate_cue = "thick silver-gray cloud deck, soft shadowless diffuse light, muted slate palette",
        stage_tint = "rgba(130, 144, 162, 0.10)",
    },
    snow = {
        label = "Falling snow",
        plate_cue = "drifting snowflakes, frosted timber eaves, cold pale blue ambient bounce light",
        stage_tint = "rgba(208, 226, 248, 0.12)",
    },
}

--- Deterministic Tier-2 -> Tier-1 emotion fallback map.
M.emotion_fallbacks = {
    amusement = "joy",
    affection = "joy",
    trust = "joy",
    pride = "joy",
    attraction = "joy",
    curious = "surprise",
    pensive = "sadness",
    disgust = "irritation",
    jealousy = "irritation",
    embarrassment = "fear",
}

--------------------------------------------------------------------------------
-- Pacing & Tempo Guardrails
--------------------------------------------------------------------------------

--- Maximum repeated skill checks on the same obstacle before forcing resolution.
M.obstacle_max_checks = 2

--- Maximum turns spent stalled on one obstacle before forcing resolution.
M.obstacle_max_turns = 3

--- Turns spent in a single room without progression before injecting a world move.
M.room_stall_turns = 4

--- Minimum turns between injected world moves to avoid overwhelming the table.
M.world_move_cooldown_turns = 3

--- Upper clamp on a single requested time advance (in in-world minutes).
M.max_time_advance_min = 480

--- Real-time world clock rate: 6 in-game minutes per 1 real-time minute (1 in-game hour = 10 real minutes).
M.world_clock_game_minutes_per_real_minute = 6.0

--- Human-readable world clock dilation label shared with Storyteller & NPC prompts.
M.time_dilation_label = "1 in-game hour = 10 real-time minutes (6x realtime)"

--- Turns without an emotional shift before actor emotions settle back toward baseline (`BL-39`).
M.emotion_decay_turns = 8

--------------------------------------------------------------------------------
-- Cast Schedule & Prewarm Horizon
--------------------------------------------------------------------------------

--- Minutes ahead of `now_minute` to prewarm upcoming actors in nearby locations.
M.prewarm_lookahead_minutes = 120

--- Graph distance (hops) for prewarming adjacent locations.
M.prewarm_location_hops = 1

--- Graph distance (hops) for flagging upcoming boss/antagonist presence.
M.boss_warning_hops = 2

--- Cast roles treated as major threats for boss prewarm and dramatic framing.
M.boss_roles = {
    boss = true,
    antagonist = true,
}

--------------------------------------------------------------------------------
-- Director Hook Tunables (Clock Bands & Dramatic Framing)
--------------------------------------------------------------------------------

--- Minutes past midnight (0..1439) marking each lighting band transition.
M.dawn_start_minute = 300   -- 05:00
M.day_start_minute = 480    -- 08:00
M.dusk_start_minute = 1080  -- 18:00
M.night_start_minute = 1260 -- 21:00

--- Camera POV hint emitted when a boss or antagonist enters the scene.
M.boss_entry_pov = "dramatic"

--- Camera POV hint emitted during intimate one-on-one or quiet dialogue beats.
M.focal_pov = "focal"

--- Lighting mode/band identifiers used by `director.handle_event`.
M.indoor_lighting_mode = "indoor_fixed"
M.indoor_lighting_band = "indoor_fixed"
M.outdoor_lighting_mode = "outdoor_windowed"

--- Baseline emotion toward which calm actors gently settle when `settle_emotions` fires.
M.settle_target_emotion = "pride"

--- Emotions exempt from automatic calm-settling (already settled or high-arousal crisis).
M.settle_skip_emotions = {
    trust = true,
    rage = true,
    terror = true,
}

--- Default tempo intensity hint keyed by lighting band.
M.tempo_by_lighting_band = {
    dawn = "measured",
    day = "steady",
    dusk = "measured",
    night = "tense",
    indoor_fixed = "steady",
}

--- Tempo intensity hints for dramatic boss beats, intimate dialogue, and room-stall moves.
M.boss_tempo_hint = "tense"
M.intimate_tempo_hint = "reflective"
M.world_move_tempo_hint = "escalate"

--------------------------------------------------------------------------------
-- NPC Time-of-Day Feelings & Player World-Authority Policy
--------------------------------------------------------------------------------

--- Prefix required for a player message to issue an explicit world/weather/time override.
M.admin_command_prefix = "/admin"

--- Direct Player <-> NPC & Multi-NPC Group Direction gameplay policy (hot-reloadable).
M.dialogue_direction = {
    -- When a player speaks directly `To: <NPC>` already in the room (non-admin), skip synchronous
    -- Storyteller narration and let the NPC reply directly via Pass 2 (~7s on Codex).
    direct_npc_fast_path = true,
    direct_npc_clock_advance_minutes = 1,
    suppress_dm_narration_on_direct_npc = true,
    -- When a player speaks ambiguously (`To: Everyone`) with >= this many NPCs present, the
    -- Storyteller directs who cuts in first and yields the floor back to players after at most
    -- 1 brief reaction beat (`BL-30`, `BL-31`).
    ambiguous_group_min_npcs = 2,
    ambiguous_group_max_exchange_beats = 1,
    max_speculative_npcs = 1,
    dm_interjects_only_on = {
        scene_entry = true,
        new_character_intro = true,
        dice_roll = true,
        world_twist = true,
        admin_override = true,
    },
}

--- Period-keyed NPC circadian feelings and baseline energy (live-tunable in Lua).
M.npc_time_of_day_feelings = {
    dawn = {
        energy = "waking",
        feeling = "groggy, quiet, shaking off sleep over early chores",
        preferred_npc_mood = "trust",
        storyteller_cue = "NPCs are just waking: voices are softer, movements unhurried, and some are still opening shutters or brewing tea.",
    },
    morning = {
        energy = "fresh",
        feeling = "alert, brisk, focused on morning trade and tasks",
        preferred_npc_mood = "trust",
        storyteller_cue = "NPCs are crisp, alert, and busy with morning deliveries, errands, and opening routines.",
    },
    midday = {
        energy = "peak",
        feeling = "active, bustling, direct in the midday rush",
        preferred_npc_mood = "joy",
        storyteller_cue = "NPCs are at peak energy, direct and lively amidst midday crowds and bright sun.",
    },
    afternoon = {
        energy = "steady",
        feeling = "warm, settled into routine, beginning to feel the long shift",
        preferred_npc_mood = "trust",
        storyteller_cue = "NPCs are steady and pragmatic, though the afternoon shift is starting to show in their posture.",
    },
    evening = {
        energy = "winding_down",
        feeling = "tired, weary after a long day, eager to close up and rest",
        preferred_npc_mood = "trust",
        storyteller_cue = "NPCs are visibly tired in the evening: yawning, wiping down counters, packing stalls, and less patient with long detours.",
    },
    dusk = {
        energy = "weary",
        feeling = "fatigued and watchful as lanterns are lit",
        preferred_npc_mood = "trust",
        storyteller_cue = "NPCs are tired and watchful as shadows lengthen, ready to bolt doors or head for a warm hearth.",
    },
    night = {
        energy = "exhausted_or_guarded",
        feeling = "drowsy, hushed, reluctant to be disturbed or tense in the dark",
        preferred_npc_mood = "trust",
        storyteller_cue = "NPCs awake at night are either drowsy and curt at being woken, or tense and guarded in the lamplight.",
    },
}

--- Role-specific overrides for time-of-day feelings (e.g., guards stay alert at night).
M.npc_role_time_overrides = {
    antagonist = {
        evening = "composed, calculating, taking advantage of tired locals",
        night = "alert, guarded, operating quietly under cover of darkness",
    },
    guard = {
        evening = "tired on watch, leaning on a halberd, sharper with strangers",
        night = "alert, suspicious, lantern raised against the dark",
    },
}

--------------------------------------------------------------------------------
-- Lobby Seat Policy
--------------------------------------------------------------------------------

--- Seat ordering in the session lobby: "fifo" orders active seats by join time
--- and compacts remaining seats forward into slot 1..N whenever a seat leaves.
M.lobby_seat_ordering = "fifo"
M.lobby_compact_on_leave = true

--------------------------------------------------------------------------------
-- TV HUD & Stage Presentation Policy (hot-reloadable, zero Rust recompile)
--------------------------------------------------------------------------------

--- Permanent owner rule: NEVER show floating name tag pills on TV stage figures.
M.show_stage_nameplates = false

--- Classic brass world clock styling tokens (consumed live by `ui.lua`).
M.clock_hud = {
    dial_size = "3.0cqw",
    time_font_size = "1.52cqw",
    meta_font_size = "1.02cqw",
    top_offset = "-1.35cqw",
    padding = "0.42cqw 1.15cqw 0.42cqw 0.48cqw",
    gap = "0.72cqw",
}

--------------------------------------------------------------------------------
-- Social Voice, Presentation Timing & Encounter Routing Policies
--------------------------------------------------------------------------------

--- Social disposition thresholds, rapport clamps, and expressive TTS intensity floor.
M.social_voice = {
    high_drama_intensity_floor = 65,
    friendly_rapport_threshold = 45,
    min_rapport_delta = -100,
    max_rapport_delta = 100,
}

--- Dynamic world-clock time dilation rates (`BL-33`):
--- - Heavy interactions (deep dialogue / mystery / investigation): 30 real mins = 1 in-game hour (`2.0`).
--- - High-pace sections (brisk travel / tension / danger / combat): 15 real mins = 1 in-game hour (`4.0`).
M.world_clock_dilation = {
    heavy_interaction_game_mins_per_real_min = 2.0,
    high_pace_game_mins_per_real_min = 4.0,
}

--- TV narration dwell, speech queue wait, camera grounding, and observer-safe private speech policy
--- (slowed ~25% with clear inter-beat breathing gaps for player choices, `BL-31`).
M.presentation_timing = {
    dm_done_dwell_ms = 6250,
    dm_speaker_dwell_ms = 2500,
    min_player_bubble_dwell_ms = 3000,
    max_speech_queue_wait_ms = 45000,
    max_npc_sequencing_delay_ms = 15000,
    npc_exchange_breath_ms = 1200,
    grounded_speaker_zoom_percent = 105,
    scenery_inspect_zoom_percent = 104,
    scenery_inspect_camera_ms = 2500,
    private_speech_observer_template = "{speaker} answers quietly—only {hero} catches the words.",
}

--- 3D tactical battle arena routing and tabletop brawl fallback AC.
M.encounter_routing = {
    default_level_id = "34eb266d",
    default_preset = "bandit_captain",
    fallback_brawl_ac = 10,
    scene_levels = {
        church = "34eb266d",
        barn = "58d333ae",
        ghost_town = "fb3b5ed5",
    },
}

return M

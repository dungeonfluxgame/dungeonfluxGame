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
M.stage_y_percent = 84.0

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
M.default_emotion = "joy"

--- Deterministic Tier-2 -> Tier-1 emotion fallback map.
M.emotion_fallbacks = {
    amusement = "joy",
    affection = "joy",
    trust = "joy",
    pride = "joy",
    attraction = "joy",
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

--- Turns without an emotional shift before actor emotions settle back toward baseline.
M.emotion_decay_turns = 4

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

--- Baseline emotion toward which calm NPCs gently settle when `settle_emotions` fires.
M.settle_target_emotion = "trust"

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

return M

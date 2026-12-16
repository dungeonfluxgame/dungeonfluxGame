-- Roleplay director entrypoint for `df-roleplay-script`.
-- Coordinates visual strategy, storybook staging, pacing guardrails, cast schedules,
-- and lifecycle hooks from live-editable Lua 5.4 scripts. Pure deterministic Lua; sandbox-safe.

local config = require("config")
local staging = require("staging")
local pacing = require("pacing")
local schedule = require("schedule")
local ui = require("ui")
local expressions = require("expressions")
local prompts = require("prompts")
local turn_policy = require("turn_policy")
local journal_policy = require("journal_policy")

local M = {}

--- Normalize strategy override strings into canonical mode identifiers.
local function resolve_strategy_name(configured_override)
    local raw = configured_override
    if type(raw) ~= "string" or raw == "" then
        raw = config.visual_strategy
    end
    if type(raw) == "string" then
        local lower = string.lower(raw)
        if lower == "full_screen_reference" or lower == "full_screen" or lower == "b" then
            return "full_screen_reference"
        end
    end
    return "composition"
end

--- Derive a lighting band ("dawn" | "day" | "dusk" | "night") from an in-world minute.
local function lighting_band_for_minute(world_minute)
    local m = tonumber(world_minute)
    if m == nil then
        return nil
    end
    local minute_of_day = math.floor(m) % 1440
    if minute_of_day < 0 then
        minute_of_day = minute_of_day + 1440
    end

    if minute_of_day >= config.night_start_minute or minute_of_day < config.dawn_start_minute then
        return "night"
    elseif minute_of_day >= config.dusk_start_minute then
        return "dusk"
    elseif minute_of_day >= config.day_start_minute then
        return "day"
    else
        return "dawn"
    end
end

--- 1. Decide visual rendering strategy and whether a new background plate/frame is needed.
---
--- @param input table `{ configured_override, location_id, pov_id, lighting_band, room_changed, pov_changed, lighting_changed, room_dirty, turn_render_requested }`
--- @return table `{ strategy, should_render_plate, selected_pov, lighting_band }`
function M.decide_visual_strategy(input)
    input = input or {}

    local strategy = resolve_strategy_name(input.configured_override)
    local room_changed = input.room_changed == true
    local pov_changed = input.pov_changed == true
    local lighting_changed = input.lighting_changed == true
    local room_dirty = input.room_dirty == true
    local turn_render_requested = input.turn_render_requested == true

    local should_render_plate
    if strategy == "full_screen_reference" then
        should_render_plate = turn_render_requested or room_changed or room_dirty
    else
        -- Composition mode skips pure dialogue turns when room, POV, and lighting are unchanged.
        should_render_plate = room_changed or pov_changed or lighting_changed or room_dirty
    end

    local selected_pov = (type(input.pov_id) == "string" and input.pov_id ~= "")
        and input.pov_id
        or config.default_pov

    local lighting_band = (type(input.lighting_band) == "string" and input.lighting_band ~= "")
        and input.lighting_band
        or config.default_lighting_band

    return {
        strategy = strategy,
        should_render_plate = should_render_plate,
        selected_pov = selected_pov,
        lighting_band = lighting_band,
    }
end

--- 2. Compose deterministic storybook figure placement, scale, facing, and mood frames.
function M.compose_storybook_stage(input)
    return staging.compose_storybook_stage(input)
end

--- 3. Evaluate obstacle caps, room-stall world moves, time clamping, and emotion decay.
function M.evaluate_pacing(input)
    return pacing.evaluate_pacing(input)
end

--- 4. Evaluate active/departed cast, 1-hop prewarm targets, and 2-hop boss alerts.
function M.evaluate_cast_schedule(input)
    return schedule.evaluate_cast_schedule(input)
end

--- 5. Lifecycle director hook for scene transitions, turn beats, clock ticks, and cast changes.
---
--- @param kind string `"scene_open" | "pre_turn" | "post_turn" | "clock_tick" | "cast_change"`
--- @param input table `{ location_id, pov_id, turn_index, world_minute, payload }`
--- @return table `{ pov_override, lighting_hint, tempo_hint, notes }`
function M.on_hook(kind, input)
    input = input or {}
    local payload = type(input.payload) == "table" and input.payload or {}
    local pov_override = nil
    local lighting_hint = nil
    local tempo_hint = nil
    local notes = {}

    if kind == "scene_open" then
        if type(input.pov_id) ~= "string" or input.pov_id == "" then
            pov_override = config.default_pov
            notes[#notes + 1] = "scene_open: defaulted POV to " .. config.default_pov
        end
        local band = lighting_band_for_minute(input.world_minute)
        if band ~= nil then
            lighting_hint = band
        end
    elseif kind == "pre_turn" then
        if payload.urgent == true or payload.combat_imminent == true then
            tempo_hint = "brisk"
            notes[#notes + 1] = "pre_turn: raised tempo to brisk for urgent beat"
        end
    elseif kind == "post_turn" then
        if payload.room_stalled == true then
            tempo_hint = "escalate"
            notes[#notes + 1] = "post_turn: room stall flagged for escalation"
        elseif payload.quiet_beat == true then
            tempo_hint = "reflective"
            notes[#notes + 1] = "post_turn: settled tempo for quiet beat"
        end
    elseif kind == "clock_tick" then
        local band = lighting_band_for_minute(input.world_minute)
        if band ~= nil then
            lighting_hint = band
            if band == "night" then
                tempo_hint = "tense"
                notes[#notes + 1] = "clock_tick: nightfall lighting and tense pacing"
            elseif band == "dusk" then
                tempo_hint = "measured"
                notes[#notes + 1] = "clock_tick: dusk lighting transition"
            elseif band == "dawn" then
                tempo_hint = "measured"
                notes[#notes + 1] = "clock_tick: dawn lighting transition"
            end
        end
    elseif kind == "cast_change" then
        local role = payload.role
        local is_boss = (type(role) == "string" and config.boss_roles[role] == true)
            or payload.boss_entered == true
            or payload.upcoming_boss == true
        if is_boss then
            pov_override = config.boss_entry_pov
            tempo_hint = "tense"
            notes[#notes + 1] = "cast_change: boss presence shifted POV to " .. config.boss_entry_pov
        elseif payload.actor_entered == true then
            notes[#notes + 1] = "cast_change: actor entered scene"
        elseif payload.actor_departed == true then
            notes[#notes + 1] = "cast_change: actor departed scene"
        end
    end

    return {
        pov_override = pov_override,
        lighting_hint = lighting_hint,
        tempo_hint = tempo_hint,
        notes = notes,
    }
end

-- Alias for Rust callers invoking `director.run_director_hook`.
M.run_director_hook = M.on_hook

--- Runtime UI CRUD entrypoint for live TV and Phone UI adjustments (`assets/roleplay/scripts/ui.lua`).
M.compose_ui = ui.compose_ui

--- Character expression & talking strip schedule (`assets/roleplay/scripts/expressions.lua`).
M.plan_expressions = expressions.plan_expressions

--- Hot-reloadable narrative craft, turn-loop, and journal policies.
M.prompts = prompts
M.evaluate_turn_policy = turn_policy.evaluate_turn_policy
M.clue_policy = journal_policy.clue_policy

--------------------------------------------------------------------------------
-- Host API (`rp.*` + `rp.cmd.*`) Event Director
--------------------------------------------------------------------------------

--- Read an optional field from `event` directly, falling back to `event.payload`.
local function event_field(event, key)
    if type(event) ~= "table" then
        return nil
    end
    if event[key] ~= nil then
        return event[key]
    end
    if type(event.payload) == "table" then
        return event.payload[key]
    end
    return nil
end

--- Resolve the active location ID from `rp.location()` with fallback to `event.location_id`.
local function resolve_location_id(loc, event)
    if type(loc) == "table" and type(loc.location_id) == "string" and loc.location_id ~= "" then
        return loc.location_id
    end
    if type(event) == "table" and type(event.location_id) == "string" and event.location_id ~= "" then
        return event.location_id
    end
    return ""
end

--- Emit a diagnostic log line through the Rust host when available.
local function log_host(level, msg)
    if type(rp) == "table" and type(rp.log) == "function" then
        rp.log(level, msg)
    end
end

--- Read the current in-world clock from the Rust host with safe defaults.
local function read_clock()
    local clock = type(rp) == "table" and type(rp.clock) == "function" and rp.clock() or nil
    if type(clock) ~= "table" then
        return {
            day = 1,
            hour = 8,
            minute = 0,
            total_minutes = config.day_start_minute,
            period = config.default_lighting_band,
        }
    end
    return clock
end

--- Read the current location view from the Rust host with safe defaults.
local function read_location()
    local loc = type(rp) == "table" and type(rp.location) == "function" and rp.location() or nil
    if type(loc) ~= "table" then
        return {
            location_id = "",
            name = "",
            pov_id = config.default_pov,
            lighting_mode = config.outdoor_lighting_mode,
            adjacent_locations = {},
            povs = {},
        }
    end
    return loc
end

--- Compute the effective lighting band for a location and clock state.
--- Indoor-fixed locations stay on `"indoor_fixed"`; outdoor locations follow the clock.
local function resolve_lighting_band(loc, clock, minute_override)
    if type(loc) == "table" and loc.lighting_mode == config.indoor_lighting_mode then
        return config.indoor_lighting_band
    end
    if minute_override ~= nil then
        local from_min = lighting_band_for_minute(minute_override)
        if from_min ~= nil then
            return from_min
        end
    end
    if type(clock) == "table" and type(clock.period) == "string" and clock.period ~= "" then
        return clock.period
    end
    local from_clock = type(clock) == "table" and lighting_band_for_minute(clock.total_minutes) or nil
    return from_clock or config.default_lighting_band
end

--- Check whether a backdrop plate is already cached on the Rust host.
local function is_pov_cached(location_id, pov_id, lighting_band)
    if type(rp) == "table" and type(rp.cached_pov) == "function" then
        return rp.cached_pov(location_id, pov_id, lighting_band) == true
    end
    return false
end

--- Resolve the exact pose asset path for a staged figure via `rp.pose(...)`.
local function resolve_figure_picture(fig, actor)
    local beat = 0
    if type(actor) == "table" and actor.speech_beat ~= nil then
        beat = math.floor(tonumber(actor.speech_beat) or 0)
    elseif fig.frame_index ~= nil then
        beat = math.floor(tonumber(fig.frame_index) or 0)
    end
    if beat < 0 then
        beat = 0
    end

    local picture = nil
    if type(rp) == "table" and type(rp.pose) == "function" then
        if fig.use_talking then
            picture = rp.pose(fig.actor_key, "talking", true, beat)
        else
            picture = rp.pose(fig.actor_key, fig.mood_key, false, beat)
        end
        if (type(picture) ~= "string" or picture == "") and fig.use_talking then
            -- Fall back to emotional idle pose if talking frames are missing for this actor.
            local fallback_mood = (
                type(actor) == "table"
                and type(actor.dominant_emotion) == "string"
                and actor.dominant_emotion ~= ""
            ) and actor.dominant_emotion or config.default_emotion
            picture = rp.pose(fig.actor_key, fallback_mood, false, 0)
        end
    end

    if type(picture) ~= "string" or picture == "" then
        if type(actor) == "table" and type(actor.fallback_picture) == "string" then
            picture = actor.fallback_picture
        else
            picture = ""
        end
    end
    return picture
end

--- Compose and emit `rp.cmd.stage_figure` commands for all visible party + active NPCs.
--- Optionally emits `rp.cmd.clear_stale_figures(keep_keys)` when `clear_stale == true`.
local function emit_stage_cast(loc_id, pov_id, party, npcs, active_set, active_speaker, speech_beat, clear_stale)
    local visible_actors, actor_by_key = staging.build_visible_cast(
        party,
        npcs,
        active_set,
        active_speaker,
        speech_beat
    )
    local composed = staging.compose_storybook_stage({
        location_id = loc_id,
        pov_id = pov_id,
        actors = visible_actors,
    })

    local keep_keys = {}
    for i = 1, #composed.figures do
        local fig = composed.figures[i]
        local actor = actor_by_key[fig.actor_key]
        local picture = resolve_figure_picture(fig, actor)
        rp.cmd.stage_figure({
            actor_key = fig.actor_key,
            display_name = fig.display_name,
            picture = picture,
            mood = fig.mood_key,
            speaking = fig.speaking,
            facing = fig.facing,
            x_percent = fig.x_percent,
            y_percent = fig.y_percent,
            scale = fig.scale,
            z_index = fig.z_index,
            layer = fig.layer or "foreground",
        })
        keep_keys[#keep_keys + 1] = fig.actor_key
    end

    if clear_stale then
        rp.cmd.clear_stale_figures(keep_keys)
    end
    return keep_keys
end

--- Handle `"scene_open"`: schedule cast, pick POV & backdrop, stage figures, prewarm, cue tempo.
local function handle_scene_open(event)
    local clock = read_clock()
    local loc = read_location()
    local loc_id = resolve_location_id(loc, event)
    local locations = rp.locations() or {}
    local party = rp.party() or {}
    local npcs = rp.npcs() or {}
    local now_min = math.floor(tonumber(clock.total_minutes) or 0)

    local sched = schedule.evaluate_cast_schedule({
        current_location_id = loc_id,
        now_minute = now_min,
        locations = locations,
        cast = npcs,
    })
    local active_set = schedule.to_actor_set(sched.active_actors)
    local boss_active = schedule.has_active_boss(npcs, active_set)

    -- Pick POV: boss presence forces dramatic framing; otherwise event override or establishing.
    local pov_id
    if boss_active then
        pov_id = config.boss_entry_pov
    elseif type(event.pov_id) == "string" and event.pov_id ~= "" then
        pov_id = event.pov_id
    else
        pov_id = config.default_pov
    end

    local lighting_band = resolve_lighting_band(loc, clock)
    local strategy = resolve_strategy_name(rp.strategy_override())
    local cached = is_pov_cached(loc_id, pov_id, lighting_band)

    if loc_id ~= "" then
        rp.cmd.set_backdrop({
            location_id = loc_id,
            pov_id = pov_id,
            lighting_band = lighting_band,
            render_if_missing = not cached,
            strategy = strategy,
        })
    end

    emit_stage_cast(
        loc_id,
        pov_id,
        party,
        npcs,
        active_set,
        event.active_speaker,
        event_field(event, "speech_beat"),
        true
    )

    rp.cmd.prewarm({
        locations = sched.prewarm_locations,
        actors = sched.prewarm_actors,
        bosses = sched.upcoming_bosses,
    })

    local intensity_hint
    local note
    if boss_active then
        intensity_hint = config.boss_tempo_hint
        note = "scene_open: active boss in scene, dramatic framing"
    elseif #sched.upcoming_bosses > 0 then
        intensity_hint = config.boss_tempo_hint
        note = "scene_open: upcoming boss within warning horizon"
    else
        intensity_hint = config.tempo_by_lighting_band[lighting_band] or "steady"
        note = "scene_open: establishing " .. tostring(loc_id)
    end

    rp.cmd.cue_tempo({
        intensity_hint = intensity_hint,
        lighting_hint = lighting_band,
        note = note,
    })

    log_host("info", "scene_open handled for " .. tostring(loc_id) .. " pov=" .. tostring(pov_id))
end

--- Handle `"turn"`: pacing, clock advance, cast diffs, visual strategy, staging, prewarm, emotion decay.
local function handle_turn(event)
    local clock = read_clock()
    local loc = read_location()
    local loc_id = resolve_location_id(loc, event)
    local locations = rp.locations() or {}
    local party = rp.party() or {}
    local npcs = rp.npcs() or {}
    local pstate = rp.pacing_state() or {}
    local now_min = math.floor(tonumber(clock.total_minutes) or 0)

    -- 1. Evaluate pacing guardrails and clamp any requested time advance.
    local pace = pacing.evaluate_pacing({
        turns_in_room = pstate.turns_in_room,
        obstacle_checks = pstate.obstacle_checks,
        obstacle_turns = pstate.obstacle_turns,
        turns_since_world_move = pstate.turns_since_world_move,
        requested_time_advance_min = event.requested_time_advance_min or 0,
        turns_since_emotion_shift = pstate.turns_since_emotion_shift,
    })

    rp.cmd.emit_pacing({
        force_obstacle_resolution = pace.force_obstacle_resolution,
        inject_world_move = pace.inject_world_move,
        settle_emotions = pace.settle_emotions,
    })

    local clamped = pace.clamped_time_advance_min or 0
    if clamped > 0 then
        rp.cmd.advance_clock(clamped)
    end

    -- 2. Re-evaluate cast schedule at updated clock minute and detect arrivals/departures.
    local before_sched = schedule.evaluate_cast_schedule({
        current_location_id = loc_id,
        now_minute = now_min,
        locations = locations,
        cast = npcs,
    })
    local after_min = now_min + clamped
    local after_sched = schedule.evaluate_cast_schedule({
        current_location_id = loc_id,
        now_minute = after_min,
        locations = locations,
        cast = npcs,
    })

    local arrived, departed = schedule.diff_active_cast(before_sched.active_actors, after_sched.active_actors)
    local arrived_set = schedule.to_actor_set(arrived)
    local after_active_set = schedule.to_actor_set(after_sched.active_actors)
    local boss_arrived = (event_field(event, "boss_entered") == true)
        or schedule.has_active_boss(npcs, arrived_set)
    local intimate_dialogue = event_field(event, "intimate_dialogue") == true

    -- 3. Decide POV, lighting, and visual strategy.
    local current_pov = (type(loc.pov_id) == "string" and loc.pov_id ~= "") and loc.pov_id or config.default_pov
    local target_pov = (type(event.pov_id) == "string" and event.pov_id ~= "") and event.pov_id or current_pov
    local pov_changed = event.pov_changed == true

    if boss_arrived then
        target_pov = config.boss_entry_pov
        if target_pov ~= current_pov then
            pov_changed = true
        end
    elseif intimate_dialogue then
        target_pov = config.focal_pov
        if target_pov ~= current_pov then
            pov_changed = true
        end
    end

    local before_lighting = resolve_lighting_band(loc, clock)
    local after_lighting = clamped > 0 and resolve_lighting_band(loc, clock, after_min) or before_lighting
    local lighting_changed = (event.lighting_changed == true) or (after_lighting ~= before_lighting)
    local room_changed = event.room_changed == true

    local vis = M.decide_visual_strategy({
        configured_override = rp.strategy_override(),
        location_id = loc_id,
        pov_id = target_pov,
        lighting_band = after_lighting,
        room_changed = room_changed,
        pov_changed = pov_changed,
        lighting_changed = lighting_changed,
        room_dirty = event.room_dirty == true,
        turn_render_requested = event.turn_render_requested == true,
    })

    if loc_id ~= "" and (vis.should_render_plate or pov_changed or lighting_changed) then
        local cached = is_pov_cached(loc_id, vis.selected_pov, vis.lighting_band)
        rp.cmd.set_backdrop({
            location_id = loc_id,
            pov_id = vis.selected_pov,
            lighting_band = vis.lighting_band,
            render_if_missing = vis.should_render_plate or (not cached),
            strategy = vis.strategy,
        })
    end

    -- 4. Re-stage all visible party + active NPC figures and clear stale/departed ones.
    emit_stage_cast(
        loc_id,
        vis.selected_pov,
        party,
        npcs,
        after_active_set,
        event.active_speaker,
        event_field(event, "speech_beat"),
        true
    )

    -- 5. Prewarm adjacent locations/actors on room change or when bosses are within 2 hops.
    if room_changed or #after_sched.upcoming_bosses > 0 then
        rp.cmd.prewarm({
            locations = after_sched.prewarm_locations,
            actors = after_sched.prewarm_actors,
            bosses = after_sched.upcoming_bosses,
        })
    end

    -- 6. Gently settle calm NPCs toward `"trust"` when emotion decay triggers.
    if pace.settle_emotions then
        local settle_updates = pacing.select_emotions_to_settle(npcs, after_active_set)
        for i = 1, #settle_updates do
            rp.cmd.set_emotion(settle_updates[i])
        end
    end

    -- 7. Emit tempo cues for dramatic arrivals, world moves, intimate beats, or lighting shifts.
    if boss_arrived then
        rp.cmd.cue_tempo({
            intensity_hint = config.boss_tempo_hint,
            lighting_hint = after_lighting,
            note = "turn: boss arrived in scene",
        })
    elseif pace.inject_world_move then
        rp.cmd.cue_tempo({
            intensity_hint = config.world_move_tempo_hint,
            lighting_hint = after_lighting,
            note = "turn: room stall triggered world move",
        })
    elseif intimate_dialogue then
        rp.cmd.cue_tempo({
            intensity_hint = config.intimate_tempo_hint,
            lighting_hint = after_lighting,
            note = "turn: intimate dialogue focal beat",
        })
    elseif lighting_changed then
        rp.cmd.cue_tempo({
            intensity_hint = config.tempo_by_lighting_band[after_lighting] or "steady",
            lighting_hint = after_lighting,
            note = "turn: lighting shifted to " .. tostring(after_lighting),
        })
    end

    if #arrived > 0 or #departed > 0 then
        log_host("info", "turn cast delta: arrived=" .. tostring(#arrived) .. " departed=" .. tostring(#departed))
    end
end

--- Handle `"dialogue_beat"`: ultra-fast zero-backdrop-cost speaker/listener pose update.
local function handle_dialogue_beat(event)
    local clock = read_clock()
    local loc = read_location()
    local loc_id = resolve_location_id(loc, event)
    local locations = rp.locations() or {}
    local party = rp.party() or {}
    local npcs = rp.npcs() or {}
    local now_min = math.floor(tonumber(clock.total_minutes) or 0)

    local sched = schedule.evaluate_cast_schedule({
        current_location_id = loc_id,
        now_minute = now_min,
        locations = locations,
        cast = npcs,
    })
    local active_set = schedule.to_actor_set(sched.active_actors)
    local pov_id = (type(loc.pov_id) == "string" and loc.pov_id ~= "") and loc.pov_id or config.default_pov
    local speaker = event.active_speaker or event_field(event, "speaker")
    local beat = event_field(event, "speech_beat")
    if beat == nil then
        beat = event_field(event, "beat")
    end

    -- Pure sprite/pose swap: zero backdrop, zero prewarm, zero clock mutation.
    emit_stage_cast(loc_id, pov_id, party, npcs, active_set, speaker, beat, false)
end

--- Handle `"clock_tick"`: check schedule departures, update outdoor backdrop on band shift, cue tempo.
local function handle_clock_tick(event)
    local clock = read_clock()
    local loc = read_location()
    local loc_id = resolve_location_id(loc, event)
    local locations = rp.locations() or {}
    local party = rp.party() or {}
    local npcs = rp.npcs() or {}
    local now_min = math.floor(tonumber(clock.total_minutes) or 0)

    local sched = schedule.evaluate_cast_schedule({
        current_location_id = loc_id,
        now_minute = now_min,
        locations = locations,
        cast = npcs,
    })

    local pov_id = (type(loc.pov_id) == "string" and loc.pov_id ~= "") and loc.pov_id or config.default_pov

    if #sched.departed_actors > 0 then
        local active_set = schedule.to_actor_set(sched.active_actors)
        emit_stage_cast(loc_id, pov_id, party, npcs, active_set, nil, nil, true)
    end

    local lighting_band = resolve_lighting_band(loc, clock)
    local prev_band = event_field(event, "previous_lighting_band")
    if (type(prev_band) ~= "string" or prev_band == "") and event_field(event, "previous_minute") ~= nil then
        prev_band = lighting_band_for_minute(event_field(event, "previous_minute"))
    end
    local lighting_changed = (event.lighting_changed == true)
        or (type(prev_band) == "string" and prev_band ~= "" and prev_band ~= lighting_band)

    if loc_id ~= "" and loc.lighting_mode == config.outdoor_lighting_mode and lighting_changed then
        local strategy = resolve_strategy_name(rp.strategy_override())
        local cached = is_pov_cached(loc_id, pov_id, lighting_band)
        rp.cmd.set_backdrop({
            location_id = loc_id,
            pov_id = pov_id,
            lighting_band = lighting_band,
            render_if_missing = not cached,
            strategy = strategy,
        })
    end

    rp.cmd.cue_tempo({
        intensity_hint = config.tempo_by_lighting_band[lighting_band] or "steady",
        lighting_hint = lighting_band,
        note = "clock_tick: lighting band " .. tostring(lighting_band),
    })
end

--- Handle `"cast_change"`: re-stage active cast and elevate POV/tempo when a boss enters.
local function handle_cast_change(event)
    local clock = read_clock()
    local loc = read_location()
    local loc_id = resolve_location_id(loc, event)
    local locations = rp.locations() or {}
    local party = rp.party() or {}
    local npcs = rp.npcs() or {}
    local now_min = math.floor(tonumber(clock.total_minutes) or 0)

    local sched = schedule.evaluate_cast_schedule({
        current_location_id = loc_id,
        now_minute = now_min,
        locations = locations,
        cast = npcs,
    })
    local active_set = schedule.to_actor_set(sched.active_actors)

    local boss_present = (event_field(event, "boss_entered") == true)
        or schedule.is_boss_role(event_field(event, "role"))
        or schedule.has_active_boss(npcs, active_set)

    local lighting_band = resolve_lighting_band(loc, clock)
    local pov_id
    if boss_present then
        pov_id = config.boss_entry_pov
    elseif type(event.pov_id) == "string" and event.pov_id ~= "" then
        pov_id = event.pov_id
    elseif type(loc.pov_id) == "string" and loc.pov_id ~= "" then
        pov_id = loc.pov_id
    else
        pov_id = config.default_pov
    end

    if boss_present then
        if loc_id ~= "" then
            local strategy = resolve_strategy_name(rp.strategy_override())
            local cached = is_pov_cached(loc_id, pov_id, lighting_band)
            rp.cmd.set_backdrop({
                location_id = loc_id,
                pov_id = pov_id,
                lighting_band = lighting_band,
                render_if_missing = not cached,
                strategy = strategy,
            })
        end
        rp.cmd.cue_tempo({
            intensity_hint = config.boss_tempo_hint,
            lighting_hint = lighting_band,
            note = "cast_change: boss or antagonist entered scene",
        })
    end

    emit_stage_cast(
        loc_id,
        pov_id,
        party,
        npcs,
        active_set,
        event.active_speaker,
        event_field(event, "speech_beat"),
        true
    )
end

--- 6. Primary event-driven roleplay director entrypoint using the `rp.*` + `rp.cmd.*` Host API.
---
--- Dispatches `"scene_open"`, `"turn"`, `"dialogue_beat"`, `"clock_tick"`, and `"cast_change"`.
--- All roleplay behavior lives here and in its helper modules (`config`, `staging`, `pacing`,
--- `schedule`) so edits take effect live on disk with zero Rust compilation.
---
--- @param event table `{ kind = "scene_open"|"turn"|"dialogue_beat"|"clock_tick"|"cast_change", ... }`
function M.handle_event(event)
    event = type(event) == "table" and event or {}
    local kind = event.kind

    if kind == "scene_open" then
        handle_scene_open(event)
    elseif kind == "turn" then
        handle_turn(event)
    elseif kind == "dialogue_beat" then
        handle_dialogue_beat(event)
    elseif kind == "clock_tick" then
        handle_clock_tick(event)
    elseif kind == "cast_change" then
        handle_cast_change(event)
    else
        log_host("warn", "handle_event: unhandled event kind=" .. tostring(kind))
    end
end

--- 7. Dialogue routing & DM direction policy (hot-reloadable in Lua).
--- Decides whether an incoming player line should use the fast direct-NPC path,
--- ambiguous multi-NPC group direction, or full Storyteller narration.
function M.decide_dialogue_routing(input)
    input = type(input) == "table" and input or {}
    local policy = config.dialogue_direction or {}
    local is_admin = input.is_admin_override == true
    local target = type(input.target_npc) == "string" and input.target_npc or ""
    local npc_count = tonumber(input.present_npc_count) or 0

    if is_admin then
        return { mode = "admin_storyteller", suppress_dm = false, max_exchange_beats = 1 }
    end
    if target ~= "" and policy.direct_npc_fast_path ~= false then
        return {
            mode = "direct_npc_fast_path",
            suppress_dm = policy.suppress_dm_narration_on_direct_npc ~= false,
            clock_advance_minutes = policy.direct_npc_clock_advance_minutes or 1,
            max_exchange_beats = 1,
        }
    end
    local min_group = policy.ambiguous_group_min_npcs or 2
    if target == "" and npc_count >= min_group then
        return {
            mode = "ambiguous_group_direction",
            suppress_dm = false,
            max_exchange_beats = policy.ambiguous_group_max_exchange_beats or 2,
        }
    end
    return { mode = "storyteller_turn", suppress_dm = false, max_exchange_beats = 1 }
end

return M

-- The turn loop. The runtime calls `turns.tick()` at its battle pace and on a manual step.
-- All loop state lives in the ECS resource `battle.driver`, so a live reload continues the fight.

local M = {}

local ROUND_CAP = 30      -- guard: a fight that runs this many rounds ends as a draw
local ACTIONS_PER_TURN_CAP = 40 -- guard against a turn that never ends

local function driver()
    local state = ecs.get_resource("battle.driver")
    if not state then
        state = { begun = false, turn_id = nil, attacked = false, moved = false, dashed = false, disengaged = false, steps = 0 }
        ecs.set_resource("battle.driver", state)
    end
    return state
end

local function fresh_turn(state, id)
    state.turn_id = id
    state.attacked, state.moved, state.dashed, state.disengaged = false, false, false, false
    state.left_reach = false
    state.used, state.hid, state.marked, state.inspired, state.flurried = {}, false, false, false, false
    state.last_critical = false
    state.readied = false
    state.shoved, state.dropped_prone, state.dragged = false, false, false
    state.steps = 0
end

local function finish(reason, winner)
    ecs.set_resource("battle.state", { phase = "ended", winner = winner, reason = reason })
    host.log("battle_end", { winner = tostring(winner), reason = reason })
end

--- Start a battle from `encounter` (default: encounter.lua).
function M.start(encounter)
    local rules = require("rules")
    local state = driver()
    state.begun = true
    state.turn_id = nil
    encounter = encounter or require("encounter")
    if type(encounter.rebuild) == "function" then encounter = encounter.rebuild() end
    state.round_cap = (type(encounter.max_rounds) == "number" and encounter.max_rounds > 0)
        and math.floor(encounter.max_rounds) or ROUND_CAP
    ecs.set_resource("battle.driver", state)
    rules.begin(encounter)
    return true
end

local function end_turn(rules, state, id, why)
    host.log("turn_end", { id = id, why = why, steps = state.steps })
    rules.end_turn(id)
    state.turn_id = nil
end

local function tick()
    local rules = require("rules")
    local tactics = require("tactics")
    local hand = require("hand")
    local state = driver()

    local battle = ecs.get_resource("battle.state")
    if not state.begun and (not battle or battle.phase == "setup") then
        M.start()
        battle = ecs.get_resource("battle.state")
    end
    if not battle or battle.phase ~= "running" then
        return battle and battle.phase or "setup"
    end

    local outcome = rules.outcome()
    if outcome then
        finish(outcome.reason, outcome.winner)
        return "ended"
    end
    local turn = ecs.get_resource("battle.turn")
    local round_cap = state.round_cap or ROUND_CAP
    if turn.round > round_cap then
        finish("round cap " .. round_cap, "draw")
        return "ended"
    end

    -- A paused move waits on the first reactor's answer (opportunity attack or decline): the rules
    -- publish who acts as `battle.turn.acting` (rules/state.lua).
    local id = turn.acting or turn.active
    local reacting = turn.pending ~= nil and turn.pending.offers ~= nil and turn.pending.offers[1] ~= nil
    local legal = rules.legal_actions(id)
    if hand.hold(id, legal) then return "waiting" end
    if not reacting and state.turn_id ~= id then fresh_turn(state, id) end
    state.steps = state.steps + 1

    local world = tactics.read_world()
    local action = tactics.choose(id, legal, world, state)
    local played = hand.controls(id)
    -- Pair this decision with the exact emitted interval reported by motions.tick.
    -- Keep review data out of ECS, dice, replays and the player's feed.
    local function key(value)
        if type(value) == "string" or type(value) == "number" then return value end
    end
    local review = {
        actor = id, round = turn.round, step = state.steps, kind = action.kind,
        reaction = reacting, player = played, choices = #legal,
        target = key(action.target), spell = key(action.spell), attack = key(action.attack),
        weapon = key(action.weapon), feature = key(action.feature), option = key(action.option),
    }
    -- The opening feed predates the first choreography bookmark.
    if not ecs.get_resource("battle.motions") then
        local opening = ecs.get_resource("battle.feed") or {}
        review.after_seq = opening[#opening] and opening[#opening].seq or 0
    end
    host.log("action_selected", review)
    if reacting then
        local ok, result = rules.apply(id, action)
        review.result = ok and "applied" or (played and "refused" or "decline_fallback")
        if not ok then
            host.log("action_refused", { id = id, kind = action.kind, reason = tostring(result) })
            if played then
                hand.refuse(id, result)
            else
                rules.apply(id, { kind = "decline" })
            end
        end
        return "running", review
    end
    if action.kind == "end_turn" and state.steps == 1 then
        host.log("turn_idle", { id = id, round = turn.round, why = action.reason or "no reason given" })
    end
    if action.kind == "end_turn" or state.steps > ACTIONS_PER_TURN_CAP then
        review.result = action.kind == "end_turn" and "ended" or "step_cap"
        end_turn(rules, state, id, action.kind == "end_turn" and "done" or "step cap")
    else
        local ok, result = rules.apply(id, action)
        review.result = ok and "applied" or (played and "refused" or "refused_end")
        if not ok and played then
            host.log("action_refused", { id = id, kind = action.kind, reason = tostring(result) })
            hand.refuse(id, result)
        elseif not ok then
            host.log("action_refused", { id = id, kind = action.kind, reason = tostring(result) })
            end_turn(rules, state, id, "refused")
        else
            if action.kind == "attack" or action.kind == "multiattack" then
                state.attacked = true
                for _, e in ipairs(type(result) == "table" and result or {}) do
                    if e.name == "attack_roll" and e.payload.attacker == id and e.payload.critical then state.last_critical = true end
                end
            end
            if action.kind == "move" then
                state.moved = true
                if action.drag then state.dragged = true end
                if tactics.beside_foe(id, world) then state.left_reach = true end
            end
            if action.kind == "shove" then state.shoved = true end
            if action.kind == "drop_prone" then state.dropped_prone = true end
            if action.kind == "dash" then state.dashed = true end
            if action.kind == "ready" then state.readied = true end
            if action.kind == "hide" then state.hid = true end
            if action.kind == "feature" then
                state.used = state.used or {}
                state.used[action.feature .. ":" .. tostring(action.option)] = true
                if action.feature == "cunning_action" and action.option == "hide" then state.hid = true end
                if action.feature == "hunters_mark" or action.feature == "hex" then state.marked = true end
                if action.feature == "bardic_inspiration" then state.inspired = true end
                if action.feature == "flurry_of_blows" then state.flurried = true end
            end
            if action.kind == "disengage" then state.disengaged = true end
        end
    end
    ecs.set_resource("battle.driver", state)
    return "running", review
end

--- One tick: one action (or one end of turn) for the active combatant. Returns the battle phase,
--- or "waiting" while a hero played from a phone waits for its player (scripts/hand.lua). The
--- rules publish what the page shows of each combatant after it (rules.publish), and the
--- choreography cues the motions of the tick's events (scripts/motions.lua): motion only shows
--- what the rules decided, so a choreography error is logged and the battle goes on.
function M.tick()
    local phase, review = tick()
    require("rules").publish()
    local shown, problem = pcall(require("motions").tick, review)
    if not shown then host.log("motion_error", { error = tostring(problem) }) end
    return phase
end

--- Called by the runtime after a live reload of `modules` (their names): the combatants' Stats are
--- built again from the data as it is now (rules.refresh), keeping what the fight changed.
function M.reloaded(modules)
    return require("rules").refresh(modules)
end

--- Run ticks until the battle ends (the dev server and tests); returns the final `battle.state`.
function M.run_to_end(max_ticks)
    for _ = 1, max_ticks or 5000 do
        if M.tick() == "ended" then break end
    end
    return ecs.get_resource("battle.state")
end

return M

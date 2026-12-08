-- Phone control (scripts/hand.lua): a controlled hero waits for its player with its legal list,
-- plays the queued choice through tactics.choose, and refuses a stale or unknown choice.
local T = {}

local HERO = "hero_fighter"

local function hand() return ecs.get_resource("battle.hand") or {} end

local function claim(id)
    local state = hand()
    state.controlled = state.controlled or {}
    state.controlled[id] = true
    ecs.set_resource("battle.hand", state)
end

local function queue(id, option, stamp)
    local state = hand()
    state.queued = state.queued or {}
    state.queued[id] = { option = option, stamp = stamp }
    ecs.set_resource("battle.hand", state)
end

local function active() return ecs.get_resource("battle.turn").active end

-- Starts the default fight and ticks until `id` is to act; returns the tick's answer.
local function start_until(id)
    local turns = require("turns")
    turns.start(require("encounter"))
    for _ = 1, 400 do
        if active() == id then return end
        turns.tick()
    end
    error("never reached " .. id .. "'s turn")
end

local function index_of(list, kind)
    for index, option in ipairs(list) do
        if option.kind == kind then return index end
    end
    return nil
end

function T.an_unclaimed_hero_is_played_by_tactics()
    start_until(HERO)
    local turns = require("turns")
    t.eq(turns.tick(), "running")
    t.eq(hand().waiting, nil)
end

function T.a_claimed_hero_waits_with_its_legal_list_and_the_battle_holds()
    start_until(HERO)
    claim(HERO)
    local turns = require("turns")
    local turn_before = ecs.get_resource("battle.turn")
    t.eq(turns.tick(), "waiting")
    local waiting = hand().waiting
    t.eq(waiting.id, HERO)
    t.eq(#waiting.offered, #require("rules").legal_actions(HERO))
    t.ok(index_of(waiting.offered, "end_turn") ~= nil, "end_turn is offered")
    t.eq(turns.tick(), "waiting")
    t.eq(hand().waiting.stamp, waiting.stamp, "a second waiting tick keeps the stamp")
    t.eq(ecs.get_resource("battle.turn").round, turn_before.round)
    t.eq(active(), HERO)
end

function T.a_queued_choice_is_played_through_tactics_choose()
    start_until(HERO)
    claim(HERO)
    local turns = require("turns")
    turns.tick()
    local waiting = hand().waiting
    queue(HERO, index_of(waiting.offered, "end_turn"), waiting.stamp)
    t.eq(turns.tick(), "running")
    t.ok(active() ~= HERO, "the turn passed on")
    t.eq(hand().waiting, nil)
    t.eq(hand().played.stamp, waiting.stamp)
end

function T.a_queued_move_moves_the_hero_and_a_new_wait_follows()
    start_until(HERO)
    claim(HERO)
    local turns = require("turns")
    turns.tick()
    local waiting = hand().waiting
    local option = index_of(waiting.offered, "move")
    local goal = waiting.offered[option]
    queue(HERO, option, waiting.stamp)
    t.eq(turns.tick(), "running")
    local position
    for _, entity in ipairs(ecs.query({ "Combatant" })) do
        if ecs.get(entity, "Combatant").id == HERO then position = ecs.get(entity, "Position") end
    end
    t.eq(position.col, goal.col)
    t.eq(position.row, goal.row)
    t.eq(turns.tick(), "waiting")
    t.ok(hand().waiting.stamp > waiting.stamp, "the new wait has a new stamp")
end

function T.a_stale_stamp_is_refused_and_the_wait_stays()
    start_until(HERO)
    claim(HERO)
    local turns = require("turns")
    turns.tick()
    local waiting = hand().waiting
    queue(HERO, 1, waiting.stamp - 1)
    t.eq(turns.tick(), "waiting")
    t.eq(hand().refused.reason, "stale")
    t.eq(hand().waiting.stamp, waiting.stamp)
    t.eq(active(), HERO)
end

function T.an_option_outside_the_offered_list_is_refused()
    start_until(HERO)
    claim(HERO)
    local turns = require("turns")
    turns.tick()
    local waiting = hand().waiting
    queue(HERO, #waiting.offered + 1, waiting.stamp)
    t.eq(turns.tick(), "waiting")
    t.eq(hand().refused.reason, "unknown_option")
    t.eq(active(), HERO)
end

function T.a_choice_no_longer_legal_is_refused_as_changed()
    start_until(HERO)
    claim(HERO)
    local turns = require("turns")
    turns.tick()
    local state = hand()
    state.waiting.offered[1] = { kind = "dash", invented = true }
    ecs.set_resource("battle.hand", state)
    queue(HERO, 1, state.waiting.stamp)
    t.eq(turns.tick(), "waiting")
    t.eq(hand().refused.reason, "changed")
end

function T.a_released_hero_goes_back_to_tactics()
    start_until(HERO)
    claim(HERO)
    local turns = require("turns")
    turns.tick()
    local state = hand()
    state.controlled[HERO] = nil
    ecs.set_resource("battle.hand", state)
    t.eq(turns.tick(), "running")
    t.eq(hand().waiting, nil)
end

function T.a_claimed_reactor_waits_on_a_paused_move_and_can_decline()
    local rules = require("rules")
    local turns = require("turns")
    turns.start(require("encounter"))
    local foe
    for _ = 1, 400 do
        local id = active()
        if id ~= HERO and id ~= "hero_archer" then
            foe = id
            break
        end
        turns.tick()
    end
    t.ok(foe ~= nil, "a foe's turn came")
    local entities = {}
    for _, entity in ipairs(ecs.query({ "Combatant" })) do entities[ecs.get(entity, "Combatant").id] = entity end
    local at = ecs.get(entities[foe], "Position")
    ecs.set(entities[HERO], "Position", { col = at.col - 1, row = at.row })
    claim(HERO)
    local away
    for _, option in ipairs(rules.legal_actions(foe)) do
        local gap = math.max(math.abs((option.col or 0) - (at.col - 1)), math.abs((option.row or 0) - at.row))
        if option.kind == "move" and not option.drag and gap > 1 then away = option end
    end
    t.ok(away ~= nil, "the foe can step away")
    t.ok(rules.apply(foe, away), "the move starts")
    t.eq(rules.pending().reactor, HERO)
    t.eq(turns.tick(), "waiting")
    local waiting = hand().waiting
    t.eq(waiting.id, HERO)
    t.ok(index_of(waiting.offered, "opportunity") ~= nil, "the opportunity attack is offered")
    queue(HERO, index_of(waiting.offered, "decline"), waiting.stamp)
    t.eq(turns.tick(), "running")
    t.eq(rules.pending(), nil)
end

return T

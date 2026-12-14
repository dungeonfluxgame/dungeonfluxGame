-- Turns and rounds (SRD 5.2.1 p. 13 "Your Turn"): what happens when a turn starts and ends.
-- Start: actions, Bonus Action, Reaction and movement refresh; effects that last "until the start
-- of <someone>'s next turn" end; Regeneration (Troll, p. 333); a dying hero's Death Saving Throw
-- (p. 17). End: repeated saves (Hold Person), Sleep's second save, Spirit Guardians, and effects
-- that last "until the end of <someone>'s turn" end.

local state = require("rules.state")
local conditions = require("rules.conditions")
local concentration = require("rules.concentration")
local damage = require("rules.damage")
local death = require("rules.death")
local movement = require("rules.movement")
local saves = require("rules.saves")
local features = require("rules.features")

local M = {}

local function refresh(view)
    local res = view.res
    res.turn_count = (res.turn_count or 0) + 1
    res.action = 1
    res.bonus_action = 1
    res.reaction = 1
    -- A status with `no_bonus_action` (Ice Devil Ice Spear) takes the Bonus Action away.
    if conditions.any_instance(view, "no_bonus_action") then res.bonus_action = 0 end
    -- `start`: where the turn began (a Charge measures the move toward its target from there).
    res.turn = { start = { col = view.pos.col, row = view.pos.row } }
    view.res = res
    movement.sync(view)
end

local function regenerate(ctx, view)
    local regeneration = view.stats.traits and view.stats.traits.regeneration
    if not regeneration or view.conditions.dead then return end
    local blocked = view.res.regeneration_blocked
    view.res.regeneration_blocked = nil
    state.put(view, "res")
    if blocked then
        state.emit(ctx, "regeneration", { who = view.id, amount = 0, blocked = true, hp = view.health.hp })
        -- It dies only if it starts its turn with 0 HP and doesn't regenerate.
        if view.health.hp == 0 then damage.die(ctx, view, "regeneration_blocked") end
        return
    end
    if view.health.hp < view.health.max then
        damage.heal(ctx, view, regeneration.amount, view.id, { reason = "regeneration" })
    end
end

function M.begin(ctx, id)
    local view = state.get(ctx, id)
    -- A dead creature takes no turn (p. 17): no turn line and nothing refreshes. Its turns still
    -- count, so what lasts until the start of its turn ends on schedule.
    if view.conditions.dead then
        view.res.turn_count = (view.res.turn_count or 0) + 1
        state.put(view, "res")
        conditions.expire(ctx, "turn_start", id, view.res.turn_count)
        concentration.sweep(ctx)
        return false
    end
    refresh(view)
    local turn = state.turn()
    state.emit(ctx, "turn_start", { who = id, round = turn.round, turn_count = view.res.turn_count })
    conditions.expire(ctx, "turn_start", id, view.res.turn_count)
    concentration.sweep(ctx)
    regenerate(ctx, view)
    require("rules.attack").attached_turn_start(ctx, view)
    features.recharge(ctx, view)
    features.run_turn("turn_start", ctx, view)
    movement.sync(view)
    if death.dying(view) then death.death_save(ctx, view) end
    -- Command (p. 116): the word may end this turn at once. Returns true when it does.
    return require("rules.spells").follow_command(ctx, state.get(ctx, id))
end

-- Saves repeated at the end of the bearer's turn (Hold Person p. 141; Sleep p. 163).
local function end_of_turn_saves(ctx, view)
    for _, name in ipairs(conditions.present(view)) do
        local entry = view.conditions[name]
        for _, instance in ipairs(entry and entry.instances or {}) do
            if instance.save and instance.save.at == "turn_end" then
                local result = saves.roll(ctx, view, instance.save.ability, instance.save.dc,
                    { reason = instance.spell or name, source = instance.source })
                if result.success then
                    conditions.remove(ctx, view, name, "saved", function(i) return i == instance end)
                end
            end
        end
    end
    -- A monster rider's second save (Cockatrice Petrifying Bite p. 275; rules/attack.lua apply_riders):
    -- at the end of the target's next turn, a success ends the effect, a failure turns it into the
    -- rider's `fail` riders.
    for _, name in ipairs(conditions.present(view)) do
        local entry = view.conditions[name]
        for _, instance in ipairs(entry and entry.instances or {}) do
            local again = instance.repeat_save
            if again and instance.repeat_turn <= view.res.turn_count then
                local result = saves.roll(ctx, view, again.ability, again.dc,
                    { reason = name, source = instance.source })
                conditions.remove(ctx, view, name, result.success and "saved" or "worsened",
                    function(i) return i == instance end)
                if not result.success then
                    local source = state.get(ctx, instance.source) or view
                    require("rules.attack").apply_riders(ctx, source, view, again.fail, 0, again, name)
                end
            end
        end
    end
    -- Sleep: Incapacitated until the end of its next turn, then a second save or Unconscious.
    local incapacitated = view.conditions.incapacitated
    for _, instance in ipairs(incapacitated and incapacitated.instances or {}) do
        local ends = instance.ends
        if instance.then_save and ends and ends.of == view.id and ends.turn <= view.res.turn_count then
            local result = saves.roll(ctx, view, instance.then_save.ability, instance.then_save.dc,
                { reason = instance.spell, source = instance.source })
            if not result.success then
                conditions.add(ctx, view, instance.then_save.condition, { source = instance.source,
                    spell = instance.spell, concentration = instance.concentration,
                    ends_on_damage = instance.ends_on_damage })
            end
        end
    end
end

function M.finish(ctx, id)
    local view = state.get(ctx, id)
    if not view.conditions.dead then
        end_of_turn_saves(ctx, view)
        require("rules.spells").guardian_turn_end(ctx, view)
        features.run_turn("turn_end", ctx, view)
    end
    conditions.expire(ctx, "turn_end", id, view.res.turn_count or 0)
    concentration.sweep(ctx)
    movement.clear_free_move(view)
    if not view.conditions.dead then
        state.emit(ctx, "turn_end", { who = id, turn_count = view.res.turn_count })
    end
end

-- Hook round_start for every living combatant's features.
function M.round_start(ctx)
    for _, view in ipairs(state.all(ctx)) do
        if not view.conditions.dead then features.run_turn("round_start", ctx, view) end
    end
end

-- End `id`'s turn and start the next combatant's.
function M.advance(ctx, id)
    M.finish(ctx, id)
    return M.next(ctx)
end

-- Start the next combatant's turn after the active one has finished. Dead combatants' turns pass at
-- once (their timed effects still end on schedule), and so do turns a Command ends.
function M.next(ctx)
    local outcome = require("rules.outcome")
    for _ = 1, 1 + #(state.turn().order) do
        local turn = state.turn()
        turn.index = turn.index + 1
        if turn.index > #turn.order then
            turn.index = 1
            turn.round = turn.round + 1
            state.set_turn(turn)
            state.emit(ctx, "round_start", { round = turn.round })
            local reserve = ecs.get_resource("battle.reinforcements")
            if reserve and reserve.round and turn.round >= reserve.round and not outcome.decided(ctx) then
                require("rules.reinforcements").arrive(ctx, turn, reserve.enemies)
                state.set_turn(turn)
            end
            M.round_start(ctx)
        end
        turn.active = turn.order[turn.index]
        state.set_turn(turn)
        local commanded = M.begin(ctx, turn.active)
        local active = state.get(ctx, turn.active)
        if (not active.conditions.dead and not commanded) or outcome.decided(ctx) then return turn.active end
        M.finish(ctx, turn.active)
    end
    return state.turn().active
end

return M

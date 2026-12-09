-- Death Saving Throws and stabilizing (SRD 5.2.1 pp. 17-18).

local state = require("rules.state")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")

local M = {}

function M.dying(view)
    return view.stats.source == "hero" and view.health.hp == 0 and not view.conditions.dead
        and not (view.death and view.death.stable)
end

function M.make_stable(ctx, view, source)
    -- A Stable creature's successes and failures reset to zero (p. 17).
    view.death = { successes = 0, failures = 0, stable = true }
    state.put(view, "death")
    conditions.add(ctx, view, "stable", { source = source })
end

-- At the start of a dying hero's turn (p. 17). Returns the event payload.
function M.death_save(ctx, view)
    -- Hook death_save: Advantage or Disadvantage, and the lowest face that counts as a 20 (Defy
    -- Death, p. 49: 18).
    local before = require("rules.features").run("death_save", ctx, { saver = view, advantage = {},
        disadvantage = {}, revive_min = 20 }, { view }, { view })
    local roll = dice.d20(view, "death_save", #before.advantage > 0, #before.disadvantage > 0)
    local face = roll.kept
    local death = view.death
    death.successes = death.successes or 0
    death.failures = death.failures or 0
    local result, failures_added
    if face >= before.revive_min then
        result = "revived"
    elseif face == 1 then
        -- A 1 counts as two failures (p. 17).
        failures_added = 2
        death.failures = math.min(3, death.failures + failures_added)
        result = "critical_failure"
    elseif face < 10 then
        failures_added = 1
        death.failures = math.min(3, death.failures + failures_added)
        result = "failure"
    else
        death.successes = death.successes + 1
        result = "success"
    end
    local event = { who = view.id, faces = roll.faces, kept = face, dc = 10, result = result,
        successes = death.successes, failures = death.failures, failures_added = failures_added, mode = roll.mode,
        advantage = before.advantage, disadvantage = before.disadvantage,
        revive_min = before.revive_min ~= 20 and before.revive_min or nil }
    if result == "revived" then
        state.emit(ctx, "death_save", event)
        damage.heal(ctx, view, 1, view.id, { reason = "death_save_20" })
        return event
    end
    state.put(view, "death")
    if death.failures >= 3 then
        event.result = "died"
        state.emit(ctx, "death_save", event)
        damage.die(ctx, view, "death_saves")
    elseif death.successes >= 3 then
        event.result = "stabilised"
        state.emit(ctx, "death_save", event)
        M.make_stable(ctx, view, view.id)
    else
        state.emit(ctx, "death_save", event)
    end
    return event
end

-- The Help action to stabilize a creature at 0 HP, or first aid to wake a knocked-out creature:
-- a DC 10 Wisdom (Medicine) check (pp. 17-18).
function M.stabilize(ctx, helper, target)
    local check = saves.check(ctx, helper, "wis", "medicine", 10, { reason = "stabilize" })
    local event = { helper = helper.id, target = target.id, check_total = check.total, success = check.success }
    if check.success then
        if target.health.hp == 0 then
            M.make_stable(ctx, target, helper.id)
            event.result = "stable"
        else
            conditions.remove(ctx, target, "unconscious", "first_aid")
            conditions.remove(ctx, target, "knocked_out", "first_aid")
            event.result = "awake"
        end
    else
        event.result = "failed"
    end
    state.emit(ctx, "stabilize", event)
    return event
end

return M

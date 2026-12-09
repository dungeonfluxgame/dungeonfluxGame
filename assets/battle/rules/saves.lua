-- Saving throws and ability checks (D20 Tests, SRD 5.2.1 pp. 6-8; Rules Glossary).

local util = require("rules.util")
local state = require("rules.state")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local stats = require("rules.stats")
local data = require("data.conditions")
local features = require("rules.features")

local M = {}

--- The penalty rolled for each status with `d20_penalty = { count, sides }` on `view` (a Sphinx's
--- roar or another rider: subtract the die from every D20 Test), summed; 0 with none.
function M.d20_penalty(view)
    local total = 0
    for _, instance in ipairs(conditions.instances_with(view, "d20_penalty")) do
        for _, face in ipairs(dice.faces(view, "d20_penalty", instance.d20_penalty[1], instance.d20_penalty[2])) do
            total = total + face
        end
    end
    return total
end

local function bless(ctx, view, result)
    if view.conditions.blessed then
        local faces = dice.faces(view, "bless", 1, 4)
        result.bless = faces[1]
        result.total = result.total + faces[1]
    end
    -- Bane (p. 112): subtract the penalty die from the save.
    if view.conditions.baned then
        local penalty = view.conditions.baned.instances[1].penalty
        local faces = dice.faces(view, "bane", penalty[1], penalty[2])
        result.bane = faces[1]
        result.total = result.total - faces[1]
    end
    local penalty = M.d20_penalty(view)
    if penalty > 0 then result.d20_penalty, result.total = penalty, result.total - penalty end
end

-- Hook save_result (rules/features/HOOKS.md): a feature may change the success and the share of
-- the damage taken (Evasion, Legendary Resistance). The default share: all on a failure; half on
-- a success when the effect halves (`opts.half`), else none.
local function settle(ctx, view, result, opts, source)
    local multiplier = 1
    if result.success then multiplier = opts.half and 0.5 or 0 end
    -- Its features' events follow the save's (`state.after`): they act on its result.
    local on_result, after = state.after(function()
        return features.run("save_result", ctx, { saver = view, ability = result.ability, dc = result.dc,
            source = source, reason = opts.reason, spell = opts.spell, against = opts.against,
            natural = result.kept, total = result.total, auto_fail = result.auto_fail, success = result.success,
            half = opts.half or false, damage_multiplier = multiplier }, { view, source }, { view })
    end)
    if after.success ~= result.success then result.changed_by = after.changed_by or "feature" end
    -- A feature that rerolled the save (Countercharm) or changed its total: the event shows the new numbers.
    if after.natural ~= result.kept or after.total ~= result.total then
        -- The success follows the new total unless a feature decided it (Legendary Resistance).
        if after.success == result.success and not result.auto_fail then
            after.success = after.total >= result.dc
            if after.damage_multiplier == multiplier then
                after.damage_multiplier = after.success and (opts.half and 0.5 or 0) or 1
            end
        end
        result.rerolled_from = { kept = result.kept, total = result.total }
        result.kept, result.total = after.natural, after.total
        result.changed_by = result.changed_by or after.changed_by or "feature"
    end
    result.success = after.success
    result.damage_multiplier = after.damage_multiplier
    state.emit(ctx, "saving_throw", result)
    state.release(on_result)
    return result
end

-- A saving throw. opts: { reason, source, spell, against = condition id, cover = cover name for
-- DEX, advantage = bool, disadvantage = bool, half = bool (the effect's damage halves on a
-- success) }. Returns the result (with `success` and `damage_multiplier` 0, 0.5 or 1) and emits
-- "saving_throw".
function M.roll(ctx, view, ability, dc, opts)
    opts = opts or {}
    local result = { who = view.id, ability = ability, dc = dc, reason = opts.reason, source = opts.source }
    local source = opts.source and state.get(ctx, opts.source) or nil
    -- Paralyzed, Petrified, Stunned and Unconscious fail STR and DEX saves automatically.
    for _, name in ipairs(conditions.NAMES) do
        if view.conditions[name] and util.contains(data.conditions[name].auto_fail_saves, ability) then
            result.success = false
            result.auto_fail = name
            return settle(ctx, view, result, opts, source)
        end
    end
    local advantage, disadvantage = {}, {}
    if opts.advantage then advantage[#advantage + 1] = "effect" end
    if opts.disadvantage then disadvantage[#disadvantage + 1] = "effect" end
    -- Dodge: Advantage on DEX saves unless Incapacitated or Speed 0 (p. 181).
    if ability == "dex" and view.conditions.dodging and not conditions.incapacitated(view)
        and not conditions.speed_zero(view) then
        advantage[#advantage + 1] = "dodging"
    end
    if ability == "dex" and view.conditions.restrained then disadvantage[#disadvantage + 1] = "restrained" end
    for _, instance in ipairs(conditions.instances_with(view, "disadvantage_ability")) do
        if instance.disadvantage_ability == ability then disadvantage[#disadvantage + 1] = "disadvantage_" .. ability end
    end
    if opts.against and util.contains(view.stats.save_advantage_against, opts.against) then
        advantage[#advantage + 1] = "species_" .. opts.against
    end
    -- Hook save_roll: Advantage, Disadvantage and a bonus before the d20.
    local before = features.run("save_roll", ctx, { saver = view, ability = ability, dc = dc, source = source,
        reason = opts.reason, spell = opts.spell, advantage = advantage, disadvantage = disadvantage, bonus = 0 },
        { view, source }, { view })
    local roll = dice.d20(view, "save", #advantage > 0, #disadvantage > 0)
    local bonus = (view.stats.saves[ability] or 0) + before.bonus
    local cover_bonus = 0
    if ability == "dex" and opts.cover then
        local grid = require("rules.grid")
        cover_bonus = grid.COVER_BONUS[opts.cover] or 0
    end
    local exhaustion = 2 * conditions.exhaustion(view)
    result.faces, result.kept, result.mode = roll.faces, roll.kept, roll.mode
    result.advantage, result.disadvantage = advantage, disadvantage
    result.bonus, result.cover_bonus, result.exhaustion_penalty = bonus, cover_bonus, exhaustion
    result.total = roll.kept + bonus + cover_bonus - exhaustion
    bless(ctx, view, result)
    result.success = result.total >= dc
    return settle(ctx, view, result, opts, source)
end

-- An ability check, with a skill when it has one. opts: { reason, dc, advantage, disadvantage }.
function M.check(ctx, view, ability, skill, dc, opts)
    opts = opts or {}
    local advantage, disadvantage = {}, {}
    if opts.advantage then advantage[#advantage + 1] = opts.advantage end
    if opts.disadvantage then disadvantage[#disadvantage + 1] = opts.disadvantage end
    if view.conditions.poisoned then disadvantage[#disadvantage + 1] = "poisoned" end
    for _, instance in ipairs(conditions.instances_with(view, "disadvantage_ability")) do
        if instance.disadvantage_ability == ability then disadvantage[#disadvantage + 1] = "disadvantage_" .. ability end
    end
    if view.conditions.frightened then
        local source = view.conditions.frightened.source
        local feared = source and state.get(ctx, source)
        if feared and require("rules.grid").line_of_sight(view, feared) then
            disadvantage[#disadvantage + 1] = "frightened"
        end
    end
    -- Hook check_roll: Advantage, Disadvantage, a bonus and a lowest d20 (Reliable Talent) before the d20.
    local proficient = skill ~= nil and util.contains(view.stats.skill_proficiencies or {}, skill)
    local before = features.run("check_roll", ctx, { checker = view, ability = ability, skill = skill, dc = dc,
        reason = opts.reason, initiative = false, proficient = proficient, advantage = advantage,
        disadvantage = disadvantage, bonus = 0, min_d20 = nil }, { view }, { view })
    local roll = dice.d20(view, "check", #advantage > 0, #disadvantage > 0)
    local kept = roll.kept
    if before.min_d20 and kept < before.min_d20 then kept = before.min_d20 end
    -- A feature may have the check use another ability (Primal Knowledge: Strength).
    ability = before.ability
    local bonus = stats.check_bonus(view.stats, ability, skill) + before.bonus
    local exhaustion = 2 * conditions.exhaustion(view)
    local result = { who = view.id, ability = ability, skill = skill, dc = dc, reason = opts.reason,
        faces = roll.faces, kept = kept, mode = roll.mode, advantage = advantage, disadvantage = disadvantage,
        min_d20 = kept ~= roll.kept and before.min_d20 or nil, proficient = proficient,
        bonus = bonus, exhaustion_penalty = exhaustion, total = kept + bonus - exhaustion }
    local penalty = M.d20_penalty(view)
    if penalty > 0 then result.d20_penalty, result.total = penalty, result.total - penalty end
    -- Guidance (p. 138): its die on checks with the chosen skill.
    local guidance = view.conditions.guidance
    for _, instance in ipairs(guidance and guidance.instances or {}) do
        if skill and instance.skill == skill and not result.guidance then
            result.guidance = dice.faces(view, "guidance", instance.check_bonus[1], instance.check_bonus[2])[1]
            result.total = result.total + result.guidance
        end
    end
    if dc then result.success = result.total >= dc end
    -- Hook check_result: after the roll, a feature may add to the total (Bardic Inspiration, Tactical
    -- Mind) or treat the d20 as another face (Stroke of Luck: `natural = 20`); the success follows.
    -- Its features' events follow the check's (`state.after`): they act on its result.
    local on_result, after = state.after(function()
        return features.run("check_result", ctx, { checker = view, ability = ability, skill = skill, dc = dc,
            reason = opts.reason, natural = kept, total = result.total, success = result.success, notes = {} },
            { view }, { view })
    end)
    if after.natural ~= kept or after.total ~= result.total then
        result.total = after.total + (after.natural - kept)
        result.natural = after.natural ~= kept and after.natural or nil
        result.changed_by = after.notes
        if dc then result.success = result.total >= dc end
    end
    state.emit(ctx, "ability_check", result)
    state.release(on_result)
    return result
end

return M

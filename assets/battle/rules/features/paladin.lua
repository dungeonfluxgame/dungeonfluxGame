-- Paladin features (SRD 5.2.1 pp. 53-57) and the Oath of Devotion subclass (pp. 56-57). Numbers by
-- level come from data/classes/paladin.lua; a sheet feature set to `true` (or any non-table) reads
-- them at Stats.level.
--
-- Policies, disclosed (the SRD leaves the choice to the player or the table):
--   * Aura of Protection: a creature benefits from one Aura of Protection at a time. When several
--     Paladins' auras reach it, the one giving the larger bonus applies (a tie goes to the lower id).
--   * Sacred Weapon: the imbue lasts until it is replaced; its 10-minute clock and its end when the
--     weapon is put down are not modelled. Its Radiant option changes the weapon's first damage part.
--   * Abjure Foes: the action names its targets (enemies within 60 ft). Frightened ends on damage and
--     lasts until the end of the Paladin's next turn, an approximation of 1 minute. On its turn the
--     target does one of move, action or Bonus Action (a one_thing status).
--   * Lay On Hands is a bonus action, reaches 5 ft and draws on the pool (5 x level, Long Rest).
--
-- Pending, needing core hooks or spells (requests in artifacts/tmp/battle-splat/requests-paladin.md):
-- Smite of Protection (half cover after Divine Smite), Paladin's Smite's free Divine Smite cast,
-- Faithful Steed's free Find Steed, Holy Nimbus's Radiant Damage at the start of an enemy's turn, and
-- Sunlight.

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local saves = require("rules.saves")
local grid = require("rules.grid")
local util = require("rules.util")
local weapons = require("data.weapons")
local paladin = require("data.classes.paladin")

local TOUCH_FT = 5
local ABJURE_FT = paladin.abjure_foes_range_ft
local DIVINE_SENSE_FT = 60
local DIVINE_SENSE_TYPES = { celestial = true, fiend = true, undead = true }
local HOLY_WARD_TYPES = { fiend = true, undead = true }

local function scaled_range(stats)
    return paladin.columns.aura_ft[stats.level]
end

local function same_side(a, b)
    return a.info.side == b.info.side
end

local function cha_bonus(view)
    return math.max(1, util.modifier(view.stats.abilities.cha))
end

-- Whether `view` holds a melee weapon attack: a melee weapon, or the Unarmed Strike.
local function melee_strike(entry)
    if not entry then return false end
    if entry.id == "unarmed_strike" then return true end
    local weapon = entry.weapon and weapons[entry.weapon]
    return weapon ~= nil and weapon.kind == "melee"
end

-- Lay On Hands (p. 53): a bonus action; restore Hit Points from the pool, or spend 5 from it to end
-- Poisoned (or, with Restoring Touch, another listed condition, 5 each). Reach 5 ft.
features.define("lay_on_hands", {
    name = "Lay On Hands", page = 53,
    uses = function(stats) return { max = paladin.lay_on_hands_per_level * stats.level, recharge = "long" } end,
    offers = function(view, list, _, rules_ctx)
        if (view.res.bonus_action or 0) <= 0 or features.left(view, "lay_on_hands") <= 0 then return end
        for _, ally in ipairs(state.all(rules_ctx)) do
            if not ally.conditions.dead and same_side(view, ally) and grid.distance(view, ally) <= TOUCH_FT
                and (ally.health.hp < ally.health.max or conditions.has(ally, "poisoned")) then
                list[#list + 1] = { kind = "feature", feature = "lay_on_hands", bonus_action = true, target = ally.id }
            end
        end
    end,
    apply = function(me, action, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target then return false, "no_target" end
        if target.conditions.dead then return false, "target_dead" end
        if target.id ~= me.id and grid.distance(me, target) > TOUCH_FT then return false, "out_of_reach" end
        local amount = action.amount or 0
        if type(amount) ~= "number" or amount < 0 or amount % 1 ~= 0 then return false, "bad_amount" end
        local cures = action.cure or {}
        local restoring = features.has(me, "restoring_touch") ~= nil
        local seen = {}
        for _, name in ipairs(cures) do
            if seen[name] then return false, "duplicate_cure" end
            seen[name] = true
            local curable = name == "poisoned"
                or (restoring and util.contains(paladin.restoring_touch_conditions, name))
            if not curable then return false, "not_curable" end
            if not conditions.has(target, name) then return false, "not_affected" end
        end
        local cost = amount + #cures * paladin.lay_on_hands_condition_cost
        if cost <= 0 then return false, "nothing_to_do" end
        if features.left(me, "lay_on_hands") < cost then return false, "no_uses" end

        me.res.bonus_action = me.res.bonus_action - 1
        features.spend(me, "lay_on_hands", cost)
        local healed = 0
        if amount > 0 then
            healed = damage.heal(rules_ctx, target, amount, me.id, { reason = "lay_on_hands" })
        end
        for _, name in ipairs(cures) do
            conditions.remove(rules_ctx, target, name, "lay_on_hands")
        end
        state.emit(rules_ctx, "lay_on_hands", { who = me.id, target = target.id, amount = amount, healed = healed,
            cured = cures, cost = cost, pool_left = features.left(me, "lay_on_hands") })
        return true
    end,
})

-- Paladin's Smite (p. 54): one free cast of Divine Smite per Long Rest. The Divine Smite spell is
-- another agent's; its cast spends this use once that path exists (pending).
features.define("paladins_smite", {
    name = "Paladin's Smite", page = 54,
    uses = function() return { max = 1, recharge = "long" } end,
})

-- Divine Sense (Channel Divinity effect, p. 54): a bonus action and one Channel Divinity use. Detects
-- Celestials, Fiends and Undead within 60 ft (the detection is reported; its 10-minute duration is not).
features.define("divine_sense", {
    name = "Divine Sense", page = 54,
    offers = function(view, list)
        if (view.res.bonus_action or 0) > 0 and features.left(view, "channel_divinity") > 0 then
            list[#list + 1] = { kind = "feature", feature = "divine_sense", bonus_action = true, uses = 1 }
        end
    end,
    apply = function(me, _, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(me, "channel_divinity") <= 0 then return false, "no_uses" end
        me.res.bonus_action = me.res.bonus_action - 1
        features.spend(me, "channel_divinity")
        local detected = {}
        for _, view in ipairs(state.all(rules_ctx)) do
            if view.id ~= me.id and not view.conditions.dead and DIVINE_SENSE_TYPES[view.stats.creature_type]
                and grid.distance(me, view) <= DIVINE_SENSE_FT then
                detected[#detected + 1] = { id = view.id, creature_type = view.stats.creature_type }
            end
        end
        state.emit(rules_ctx, "divine_sense", { who = me.id, detected = detected, radius = DIVINE_SENSE_FT })
        return true
    end,
})

-- Sacred Weapon (Oath of Devotion, p. 56): when you take the Attack action, one Channel Divinity use
-- imbues a melee weapon you hold. Adds your Charisma modifier (min +1) to its attack rolls; its hits
-- deal their normal type, or Radiant when chosen. The imbue is the `sacred_weapon` condition.
local function holds_weapon(view, weapon)
    for _, entry in ipairs(view.stats.attacks or {}) do
        if entry.weapon == weapon then return true end
    end
    return false
end

features.define("sacred_weapon", {
    name = "Sacred Weapon", page = 56,
    apply = function(me, action, _, rules_ctx)
        if (me.res.action or 0) <= 0 then return false, "no_action" end
        local weapon = weapons[action.weapon]
        if not weapon or weapon.kind ~= "melee" then return false, "not_melee_weapon" end
        if not holds_weapon(me, action.weapon) then return false, "not_held" end
        if features.left(me, "channel_divinity") <= 0 then return false, "no_uses" end
        features.spend(me, "channel_divinity")
        conditions.remove(rules_ctx, me, "sacred_weapon", "replaced")
        conditions.add(rules_ctx, me, "sacred_weapon", { source = me.id, weapon = action.weapon,
            radiant = action.radiant == true })
        state.emit(rules_ctx, "sacred_weapon", { who = me.id, weapon = action.weapon,
            radiant = action.radiant == true, bonus = cha_bonus(me) })
        return true
    end,
    attack_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id or ctx.spell or ctx.mode ~= "melee" or not ctx.entry then return end
        local imbue = conditions.from(me, "sacred_weapon", me.id)
        if not imbue or ctx.entry.weapon ~= imbue.weapon then return end
        ctx.bonus = ctx.bonus + cha_bonus(me)
    end,
    damage_roll = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.entry or not ctx.rolled[1] then return end
        local imbue = conditions.from(me, "sacred_weapon", me.id)
        if not imbue or not imbue.radiant or ctx.entry.weapon ~= imbue.weapon then return end
        ctx.rolled[1].type = "radiant"
        state.emit(rules_ctx, "sacred_weapon_radiant", { who = me.id, weapon = imbue.weapon })
    end,
})

-- Faithful Steed (p. 55): Find Steed always prepared, and once per Long Rest without a slot. The
-- spell is another agent's; this entry names the feature for the sheet.
features.define("faithful_steed", { name = "Faithful Steed", page = 55 })

-- Aura of Protection (p. 55): a 10-ft Emanation (30 ft from level 18), inactive while Incapacitated;
-- you and allies in it add the Charisma modifier (min +1) to saving throws. The aura reads its range
-- from the class column, so Aura Expansion needs no hook of its own.

-- The Paladin whose Aura of Protection `subject` uses: the largest bonus, ties to the lower id.
local function chosen_protector(rules_ctx, subject)
    local best
    for _, holder in ipairs(state.all(rules_ctx)) do
        if features.has(holder, "aura_of_protection") and not conditions.incapacitated(holder)
            and same_side(holder, subject)
            and (holder.id == subject.id or grid.distance(holder, subject) <= scaled_range(holder.stats)) then
            if not best or cha_bonus(holder) > cha_bonus(best)
                or (cha_bonus(holder) == cha_bonus(best) and holder.id < best.id) then
                best = holder
            end
        end
    end
    return best
end

features.define("aura_of_protection", {
    name = "Aura of Protection", page = 55,
    aura = function(me)
        if conditions.incapacitated(me) then return nil end
        return {
            range = scaled_range(me.stats), affects = "allies",
            save_roll = function(ctx, holder, _, hook_rules_ctx, subject)
                local chosen = chosen_protector(hook_rules_ctx, subject)
                if chosen and chosen.id == holder.id then ctx.bonus = ctx.bonus + cha_bonus(holder) end
            end,
        }
    end,
})

features.define("aura_expansion", { name = "Aura Expansion", page = 55 })

-- Abjure Foes (p. 55): a Magic action and one Channel Divinity use. Up to your Charisma modifier
-- (min 1) enemies within 60 ft make a Wisdom save against your spell save DC or are Frightened.
features.define("abjure_foes", {
    name = "Abjure Foes", page = 55,
    apply = function(me, action, _, rules_ctx)
        if (me.res.action or 0) <= 0 then return false, "no_action" end
        if not me.stats.spellcasting then return false, "no_spellcasting" end
        if features.left(me, "channel_divinity") <= 0 then return false, "no_uses" end
        local ids = action.targets or {}
        if #ids < 1 then return false, "no_targets" end
        if #ids > math.max(1, util.modifier(me.stats.abilities.cha)) then return false, "too_many_targets" end
        local views, seen = {}, {}
        for _, id in ipairs(ids) do
            local view = state.get(rules_ctx, id)
            if not view or seen[id] or view.conditions.dead or view.id == me.id or same_side(view, me) then
                return false, "bad_target"
            end
            if grid.distance(me, view) > ABJURE_FT then return false, "out_of_range" end
            seen[id] = true
            views[#views + 1] = view
        end

        me.res.action = me.res.action - 1
        features.spend(me, "channel_divinity")
        local dc = me.stats.spellcasting.dc
        for _, view in ipairs(views) do
            local result = saves.roll(rules_ctx, view, "wis", dc, { reason = "abjure_foes", source = me.id })
            if not result.success then
                conditions.add(rules_ctx, view, "frightened", { source = me.id, one_thing = true,
                    ends_on_damage = true, ends = conditions.next_turn(me, "turn_end") })
            end
            state.emit(rules_ctx, "abjure_foes", { who = me.id, target = view.id, dc = dc, total = result.total,
                success = result.success })
        end
        return true
    end,
})

-- Radiant Strikes (p. 55): a melee weapon or Unarmed Strike hit deals an extra 1d8 Radiant damage.
features.define("radiant_strikes", {
    name = "Radiant Strikes", page = 55,
    attack_hit = function(ctx, me)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell or ctx.mode ~= "melee" then return end
        if not melee_strike(ctx.entry) then return end
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { paladin.radiant_strikes_dice[1], paladin.radiant_strikes_dice[2] },
            type = "radiant" }
    end,
})

features.define("restoring_touch", { name = "Restoring Touch", page = 55 })

-- Aura of Courage (p. 55) and Aura of Devotion (p. 56): the Paladin and its allies in its Aura of
-- Protection are immune to Frightened (Courage) or Charmed (Devotion). The immunity refuses a new
-- instance (the core's condition_immunity hook); a creature already in that condition when it enters
-- keeps it (not modelled).
local function immunity_aura(condition)
    return function(me)
        if conditions.incapacitated(me) or not features.has(me, "aura_of_protection") then return nil end
        return {
            range = scaled_range(me.stats), affects = "allies",
            condition_immunity = function(ctx)
                if ctx.condition == condition then ctx.immune = true end
            end,
        }
    end
end

features.define("aura_of_courage", { name = "Aura of Courage", page = 55, aura = immunity_aura("frightened") })

-- Oath of Devotion (p. 56): Oath Spells are always prepared (sheet). Smite of Protection's half cover
-- needs a cover hook (pending, see the header).
features.define("oath_of_devotion_spells", { name = "Oath of Devotion Spells", page = 56 })
features.define("aura_of_devotion", { name = "Aura of Devotion", page = 56, aura = immunity_aura("charmed") })
features.define("smite_of_protection", { name = "Smite of Protection", page = 57 })

-- Holy Nimbus (p. 57): a bonus action, once per Long Rest; its use comes back when the Paladin expends
-- a level 5 spell slot (no action; `option = "restore"`). Holy Ward: Advantage on saves forced by a
-- Fiend or an Undead, while the imbue lasts. The Radiant Damage and Sunlight parts are pending.
local function restore_nimbus(me, rules_ctx)
    local record = me.res.uses and me.res.uses.holy_nimbus
    if not record or record.left >= record.max then return false, "no_expended_use" end
    local level = paladin.holy_nimbus_restore_level
    if ((me.res.slots or {})[level] or 0) <= 0 then return false, "no_slot" end
    require("rules.spells").spend_slot(me, level, true)
    record.left = record.left + 1
    state.put(me, "res")
    state.emit(rules_ctx, "holy_nimbus_restored", { who = me.id, slot = level })
    return true
end

features.define("holy_nimbus", {
    name = "Holy Nimbus", page = 57,
    uses = function() return { max = 1, recharge = "long" } end,
    offers = function(view, list)
        if (view.res.bonus_action or 0) > 0 and features.left(view, "holy_nimbus") > 0
            and not conditions.has(view, "holy_nimbus") then
            list[#list + 1] = { kind = "feature", feature = "holy_nimbus", bonus_action = true, uses = 1 }
        end
        if features.left(view, "holy_nimbus") <= 0 and ((view.res.slots or {})[paladin.holy_nimbus_restore_level] or 0) > 0 then
            list[#list + 1] = { kind = "feature", feature = "holy_nimbus", option = "restore", uses = 0 }
        end
    end,
    apply = function(me, action, _, rules_ctx)
        if action.option == "restore" then return restore_nimbus(me, rules_ctx) end
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(me, "holy_nimbus") <= 0 then return false, "no_uses" end
        me.res.bonus_action = me.res.bonus_action - 1
        features.spend(me, "holy_nimbus")
        conditions.add(rules_ctx, me, "holy_nimbus", { source = me.id })
        state.emit(rules_ctx, "holy_nimbus", { who = me.id })
        return true
    end,
    save_roll = function(ctx, me)
        if ctx.saver.id ~= me.id or not conditions.has(me, "holy_nimbus") then return end
        if not ctx.source or not HOLY_WARD_TYPES[ctx.source.stats.creature_type] then return end
        ctx.advantage[#ctx.advantage + 1] = "holy_ward"
    end,
})

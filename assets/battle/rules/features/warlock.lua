-- Warlock features (SRD 5.2.1 pp. 70-76), the Eldritch Invocations (pp. 72-74) and the Fiend Patron
-- (p. 76). Numbers come from data/classes/warlock.lua at Stats.level; a feature parameter may
-- override them: dark_ones_own_luck = { uses = n }, fiendish_resilience = { damage_type = "fire" },
-- an invocation that is about a cantrip takes { spell = "eldritch_blast" } (the default).
--
-- Pact Magic (p. 71): the Warlock's slots are the `pact_magic` limited-use pool, all of one level
-- (the pact column of data/classes/warlock.lua), and recharge on a Short Rest. The features below
-- that spend a slot (Eldritch Smite, Hurl Through Hell) take it from that pool. The core must spend
-- the same pool for a Warlock's spell casts (artifacts/tmp/battle-splat/requests-warlock.md W1).
--
-- Disclosed policies, like Indomitable and Shield:
-- - Dark One's Own Luck (p. 76) is decided after the d20: on a failed saving throw or ability check it
--   can turn into a success; the d10 is rolled then and spent (check_result for checks, save_result
--   for saves).
-- - Hurl Through Hell (p. 76) is used on the first hit each turn while it has a use; with none left,
--   one Pact Magic slot restores it, as the feature says. The target is taken off the grid with
--   banish.send and comes back when the Warlock's next turn starts (the core's turn_start end; SRD says
--   the end of that turn, a core gap the requests file names). It is Incapacitated until the end of the
--   Warlock's next turn.
-- - Repelling Blast (p. 74) pushes on the hit of its beam, after the damage: attack_hit's after_damage
--   (spell_damage and spell_resolved carry no target or hit per beam, see requests-warlock.md).
-- - Pact of the Blade (p. 74): the bond covers the melee weapon the Warlock attacks with; Charisma
--   replaces Strength or Dexterity only when it gives the higher modifier, and the damage type is
--   the one the attack chose (`options.pact_damage`, one of the Pact Weapon types) or the weapon's.
-- - Eldritch Smite and Lifedrinker (pp. 72-73): once per turn each, on a hit with the bonded weapon.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local dice = require("rules.dice")
local damage = require("rules.damage")
local conditions = require("rules.conditions")
local movement = require("rules.movement")
local weapons = require("data.weapons")
local banish = require("rules.banish")
local warlock = require("data.classes.warlock")

-- Pact Magic (p. 71): { count, slot level } at a Warlock level.
local function pact_slots_at(stats)
    return warlock.columns.pact_slots[stats.level]
end

-- Spend one Pact Magic slot. Returns its level, or nil when none is left.
local function spend_pact(view)
    if features.left(view, "pact_magic") <= 0 then return nil end
    features.spend(view, "pact_magic")
    return pact_slots_at(view.stats)[2]
end

local function turn_of(view)
    view.res.turn = view.res.turn or {}
    return view.res.turn
end

-- Whether `view` is bonded to its pact weapon (Pact of the Blade, p. 74).
local function bonded(view)
    return view.res.pact_bond == true
end

-- Whether a weapon attack's entry is a melee weapon (the pact weapon is melee).
local function melee_weapon(entry)
    local weapon = entry and not entry.natural and entry.weapon and weapons[entry.weapon]
    return weapon and weapon.kind == "melee" or false
end

-- The damage type a pact weapon or a pact extra damage deals: the option the attack chose, else
-- `default`. An unknown choice is emitted and the default is used.
local function pact_type(me, rules_ctx, options, key, default)
    local choice = options and options[key]
    if choice == nil then return default end
    if util.contains(warlock.pact_weapon_types, choice) then return choice end
    state.emit(rules_ctx, "pact_damage_refused", { who = me.id, choice = choice })
    return default
end

-- The cantrip an invocation is about: its parameter, else Eldritch Blast.
local function cantrip_of(params)
    if type(params) == "table" and params.spell then return params.spell end
    return "eldritch_blast"
end

-- Agonizing Blast (p. 72): add Charisma to each damage roll of the chosen cantrip. spell_damage runs
-- once per roll (once per beam that hits), so a critical hit doubles the dice and not this bonus.
features.define("agonizing_blast", {
    name = "Agonizing Blast", page = 72,
    spell_damage = function(ctx, me, params, rules_ctx)
        if ctx.spell ~= cantrip_of(params) then return end
        local part = ctx.rolled[1]
        if not part then return end
        local bonus = util.modifier(me.stats.abilities.cha)
        ctx.rolled[1] = { type = part.type, sides = part.sides, faces = part.faces, bonus = part.bonus + bonus,
            total = part.total + bonus }
        state.emit(rules_ctx, "agonizing_blast", { who = me.id, spell = ctx.spell, bonus = bonus })
    end,
})

-- Eldritch Spear (p. 73): the chosen cantrip's range grows by 30 feet per Warlock level (a cast option,
-- so the reach check and the attack's range use it). Only a cantrip whose range is 10 feet or more.
features.define("eldritch_spear", {
    name = "Eldritch Spear", page = 73,
    cast_options = function(ctx, me, params, rules_ctx)
        if ctx.spell ~= cantrip_of(params) then return end
        if type(ctx.spell_data.range) ~= "number" or ctx.spell_data.range < 10 then return end
        ctx.reach = ctx.reach + warlock.eldritch_spear_ft_per_level * me.stats.level
        state.emit(rules_ctx, "eldritch_spear", { who = me.id, spell = ctx.spell, reach = ctx.reach })
    end,
})

-- Repelling Blast (p. 74): on a hit with the chosen cantrip against a Large or smaller target, push
-- it up to 10 feet straight away after the damage (the core's push: a drop is the core's fall).
-- It stays on attack_hit: the beam's target and hit are only known there (requests-warlock.md).
features.define("repelling_blast", {
    name = "Repelling Blast", page = 74,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell ~= cantrip_of(params) then return end
        local target = ctx.target
        if (util.SIZE_RANK[target.info.size] or 2) > util.SIZE_RANK.large then return end
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if not target.conditions.dead then movement.push(rules_ctx, me, target, warlock.repelling_blast_ft) end
        end
    end,
})

-- Devil's Sight (p. 72): darkvision of 120 feet (the sight rules read it).
features.define("devils_sight", {
    name = "Devil's Sight", page = 72,
    build = function(stats)
        stats.senses = stats.senses or {}
        stats.senses.darkvision = math.max(stats.senses.darkvision or 0, warlock.devils_sight_ft)
    end,
})

-- Eldritch Mind (p. 72): Advantage on Constitution saves to keep Concentration.
features.define("eldritch_mind", {
    name = "Eldritch Mind", page = 72,
    save_roll = function(ctx, me)
        if ctx.saver.id == me.id and ctx.ability == "con" and ctx.reason == "concentration" then
            ctx.advantage[#ctx.advantage + 1] = "eldritch_mind"
        end
    end,
})

-- Pact of the Blade (p. 74): a Bonus Action bonds the Warlock to its melee weapon, or ends the bond.
-- While bonded, Charisma may replace the attack's Strength or Dexterity (attack and damage rolls).
features.define("pact_of_the_blade", {
    name = "Pact of the Blade", page = 74,
    offers = function(view, list)
        if (view.res.bonus_action or 0) > 0 then
            list[#list + 1] = { kind = "feature", feature = "pact_of_the_blade", bonus_action = true }
        end
    end,
    apply = function(view, _, _, rules_ctx)
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        view.res.bonus_action = view.res.bonus_action - 1
        local bond = not bonded(view)
        view.res.pact_bond = bond or nil
        state.put(view, "res")
        state.emit(rules_ctx, "pact_bond", { who = view.id, bonded = bond })
        return true
    end,
    attack_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id or not bonded(me) or not melee_weapon(ctx.entry) then return end
        local gain = util.modifier(me.stats.abilities.cha) - util.modifier(me.stats.abilities[ctx.entry.ability or "str"])
        if gain > 0 then ctx.bonus = ctx.bonus + gain end
    end,
    damage_roll = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not bonded(me) or not melee_weapon(ctx.entry) then return end
        local part = ctx.rolled[1]
        if not part then return end
        local gain = util.modifier(me.stats.abilities.cha) - util.modifier(me.stats.abilities[ctx.entry.ability or "str"])
        local bonus = part.bonus + math.max(0, gain)
        local faces = 0
        for _, face in ipairs(part.faces) do faces = faces + face end
        ctx.rolled[1] = { type = pact_type(me, rules_ctx, ctx.options, "pact_damage", part.type), sides = part.sides,
            faces = part.faces, bonus = bonus, total = faces + bonus }
    end,
})

-- Eldritch Smite (p. 72): once per turn on a hit with the pact weapon, expend a Pact Magic slot for
-- 1d8 plus one more d8 per slot level of Force damage; a Huge or smaller target is knocked Prone.
features.define("eldritch_smite", {
    name = "Eldritch Smite", page = 72,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or not bonded(me) or not melee_weapon(ctx.entry) then return end
        local turn = turn_of(me)
        if turn.smite_used then return end
        local slot = spend_pact(me)
        if not slot then return end
        turn.smite_used = true
        state.put(me, "res")
        local target = ctx.target
        local dice_count = 1 + slot
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { dice_count, 8 }, type = "force", source = "eldritch_smite" }
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if not target.conditions.dead and (util.SIZE_RANK[target.info.size] or 2) <= util.SIZE_RANK.huge then
                conditions.add(rules_ctx, target, "prone", { source = me.id })
            end
        end
        state.emit(rules_ctx, "eldritch_smite", { who = me.id, target = target.id, slot = slot, dice = dice_count })
    end,
})

-- Lifedrinker (p. 73): once per turn on a hit with the pact weapon, an extra 1d6 Necrotic, Psychic or
-- Radiant damage (the attack's choice, default Necrotic). Its Hit Point regain needs a Hit Dice spend
-- the core does not have yet (W6).
features.define("lifedrinker", {
    name = "Lifedrinker", page = 73,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or not bonded(me) or not melee_weapon(ctx.entry) then return end
        local turn = turn_of(me)
        if turn.lifedrinker_used then return end
        turn.lifedrinker_used = true
        state.put(me, "res")
        local kind = pact_type(me, rules_ctx, ctx.options, "lifedrinker_damage", "necrotic")
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { 1, 6 }, type = kind, source = "lifedrinker" }
        state.emit(rules_ctx, "lifedrinker", { who = me.id, target = ctx.target.id, type = kind, dice = 1 })
    end,
})

-- Mystic Arcanum (p. 72): one free cast per Long Rest of each arcanum spell (levels 6-9). The sheet
-- gives each arcanum spell its own pool: free_use = "mystic_arcanum_<level>".
features.define("mystic_arcanum", { name = "Mystic Arcanum", page = 72 })
for level = 6, 9 do
    features.define("mystic_arcanum_" .. level, {
        name = "Mystic Arcanum (level " .. level .. " spell)", page = 72,
        uses = function() return { max = 1, recharge = "long" } end,
    })
end

-- Pact Magic (p. 71): the slots, all of one level, back on a Short Rest.
features.define("pact_magic", {
    name = "Pact Magic", page = 71,
    uses = function(stats) return { max = pact_slots_at(stats)[1], recharge = "short" } end,
})

-- Dark One's Blessing (Fiend, p. 76): when the Warlock reduces a creature to 0 Hit Points, it gains
-- Temporary Hit Points equal to its Charisma modifier plus its Warlock level (minimum 1). The core
-- runs reduced_to_zero for the creature that was reduced, not its attacker, yet (W2).
features.define("dark_ones_blessing", {
    name = "Dark One's Blessing", page = 76,
    reduced_to_zero = function(ctx, me, _, rules_ctx)
        if not ctx.source or ctx.source.id ~= me.id then return end
        local amount = math.max(1, util.modifier(me.stats.abilities.cha) + me.stats.level)
        damage.grant_temp(rules_ctx, me, amount, "dark_ones_blessing")
    end,
})

-- Dark One's Own Luck (Fiend, p. 76): on a failed saving throw, add 1d10 to it once per roll, using
-- one of the uses (Charisma modifier, minimum 1, per Long Rest). See the header for the policy.
features.define("dark_ones_own_luck", {
    name = "Dark One's Own Luck", page = 76,
    uses = function(stats, params)
        if type(params) == "table" and params.uses then return { max = params.uses, recharge = "long" } end
        return { max = math.max(1, util.modifier(stats.abilities.cha)), recharge = "long" }
    end,
    save_result = function(ctx, me, _, rules_ctx)
        if ctx.saver.id ~= me.id or ctx.success or ctx.total == nil then return end
        if features.left(me, "dark_ones_own_luck") <= 0 then return end
        features.spend(me, "dark_ones_own_luck")
        local face = dice.faces(me, "dark_ones_own_luck", warlock.dark_ones_own_luck_dice[1],
            warlock.dark_ones_own_luck_dice[2])[1]
        local total = ctx.total + face
        ctx.success = total >= ctx.dc
        ctx.changed_by = ctx.success and me.id or nil
        if ctx.success then ctx.damage_multiplier = ctx.half and 0.5 or 0 end
        state.emit(rules_ctx, "dark_ones_own_luck", { who = me.id, ability = ctx.ability, faces = { face },
            total = total, dc = ctx.dc, success = ctx.success })
    end,
    -- The same d10 on a failed ability check (check_result: the total moves, the core recomputes success).
    check_result = function(ctx, me, _, rules_ctx)
        if ctx.checker.id ~= me.id or ctx.success ~= false then return end
        if features.left(me, "dark_ones_own_luck") <= 0 then return end
        features.spend(me, "dark_ones_own_luck")
        local face = dice.faces(me, "dark_ones_own_luck", warlock.dark_ones_own_luck_dice[1],
            warlock.dark_ones_own_luck_dice[2])[1]
        ctx.total = ctx.total + face
        ctx.notes[#ctx.notes + 1] = "dark_ones_own_luck"
        state.emit(rules_ctx, "dark_ones_own_luck", { who = me.id, ability = ctx.ability, faces = { face },
            total = ctx.total, dc = ctx.dc, success = ctx.total >= ctx.dc })
    end,
})

-- Fiendish Resilience (Fiend, p. 76): Resistance to the damage type chosen at a rest (the parameter;
-- Force is not allowed).
features.define("fiendish_resilience", {
    name = "Fiendish Resilience", page = 76,
    damage_taken = function(ctx, me, params)
        if ctx.target.id ~= me.id or type(params) ~= "table" then return end
        local kind = params.damage_type
        if kind and kind ~= "force" then ctx.resist[#ctx.resist + 1] = kind end
    end,
})

-- Hurl Through Hell (Fiend, p. 76): once per turn on a hit, the target makes a Charisma save against
-- the Warlock's spell save DC. On a failure it takes 8d10 Psychic damage unless it is a Fiend, and it
-- is Incapacitated until the end of the Warlock's next turn. Once per Long Rest; a Pact Magic slot
-- (no action) restores the use.
features.define("hurl_through_hell", {
    name = "Hurl Through Hell", page = 76,
    uses = function() return { max = 1, recharge = "long" } end,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.target.conditions.dead then return end
        local turn = turn_of(me)
        if turn.hurl_used then return end
        local record = me.res.uses and me.res.uses.hurl_through_hell
        if not record then return end
        if record.left <= 0 then
            if not spend_pact(me) then return end
            record.left = record.max
        end
        features.spend(me, "hurl_through_hell")
        turn.hurl_used = true
        state.put(me, "res")
        local target = ctx.target
        local dc = me.stats.spellcasting.dc
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if target.conditions.dead then return end
            local result = require("rules.saves").roll(rules_ctx, target, "cha", dc,
                { reason = "hurl_through_hell", source = me.id })
            if result.success then return end
            if target.stats.creature_type ~= "fiend" then
                damage.roll_and_apply(rules_ctx, me, target,
                    { { dice = warlock.hurl_through_hell.dice, type = warlock.hurl_through_hell.type } },
                    { cause = "feature" })
            end
            if target.conditions.dead then return end
            -- Off the grid until the Warlock's next turn starts (banish.send's rounds; see the header).
            banish.send(rules_ctx, target, { spell = "hurl_through_hell", source = me.id, rounds = 1 })
            conditions.add(rules_ctx, target, "incapacitated",
                { source = me.id, ends = conditions.next_turn(me, "turn_end") })
            state.emit(rules_ctx, "hurl_through_hell", { who = me.id, target = target.id, dc = dc,
                total = result.total, hurled = true })
        end
    end,
})

-- Features whose effect is in the sheet's numbers, outside a fight, or that the sheet lists:
-- Eldritch Invocations (the choice), Magical Cunning and Eldritch Master (a 1-minute rite, p. 72),
-- Contact Patron (p. 72), Fiend Spells (the sheet's always-prepared list, p. 76), and the invocations
-- that cast a spell without a slot or grant a feat or a familiar (their spell is the sheet's
-- entry). Thirsting Blade and Devouring Blade's Extra Attack (W7) and Gift of the Protectors' death
-- save (W8) need core hooks and are listed in requests-warlock.md.
local SHEET_ONLY = {
    eldritch_invocations = 71, magical_cunning = 72, contact_patron = 72, eldritch_master = 72,
    fiend_spells = 76, armor_of_shadows = 72, ascendant_step = 72, devouring_blade = 72,
    fiendish_vigor = 73, gaze_of_two_minds = 73, gift_of_the_depths = 73, gift_of_the_protectors = 73,
    investment_of_the_chain_master = 73, lessons_of_the_first_ones = 73, mask_of_many_faces = 73,
    master_of_myriad_forms = 73, misty_visions = 74, one_with_shadows = 74, otherworldly_leap = 74,
    pact_of_the_chain = 74, pact_of_the_tome = 74, thirsting_blade = 74, visions_of_distant_realms = 74,
    whispers_of_the_grave = 74, witch_sight = 74,
}
for id, page in pairs(SHEET_ONLY) do
    features.define(id, { name = id, page = page })
end

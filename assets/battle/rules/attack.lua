-- Attack rolls and weapon attacks (SRD 5.2.1 pp. 7-8 D20 Tests, Advantage/Disadvantage; p. 15
-- Ranged and Melee Attacks, Cover; p. 16 Critical Hits; pp. 89-90 weapon properties and mastery
-- properties; p. 87 Savage Attacker; p. 49 Champion).

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local sight = require("rules.sight")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local data_conditions = require("data.conditions").conditions
local features = require("rules.features")

local M = {}

local function hostile(a, b) return a.info.side ~= b.info.side end

-- Whether the attack can be made now. Returns ok, reason, info { distance, cover }.
-- `at` = { col, row } checks from another square (for planning); nil uses the attacker's square.
function M.check(ctx, attacker, entry, target, mode, at)
    if conditions.incapacitated(attacker) then return false, "incapacitated" end
    if target.id == attacker.id or not hostile(attacker, target) then return false, "invalid_target" end
    if target.conditions.dead then return false, "target_dead" end
    -- A spell token (Spiritual Weapon, Arcane Sword) can't be targeted.
    if target.info.token and not target.info.targetable then return false, "not_targetable" end
    if conditions.from(attacker, "charmed", target.id) then return false, "charmed" end
    local attached = M.attachment(attacker)
    if attached and attached.attack == entry.id then return false, "attached" end
    -- Two-Handed (p. 89): a hero's weapon needs both hands, so not with a shield in one. A stat
    -- block's actions are used as written (a Hobgoblin's Longbow with its Shield in its AC).
    if entry.two_handed and attacker.stats.shield and attacker.stats.source == "hero" then
        return false, "two_handed_shield"
    end
    local col, row = attacker.pos.col, attacker.pos.row
    if at then col, row = at.col, at.row end
    local distance = grid.distance_from(attacker, col, row, target)
    local thrown = attacker.res.thrown and attacker.res.thrown[entry.id]
    if thrown ~= nil and thrown <= 0 then return false, "no_weapon" end
    if entry.save then
        if distance > (entry.reach or 5) then return false, "out_of_reach" end
    elseif mode == "melee" then
        if not entry.melee then return false, "not_melee" end
        if distance > (entry.reach or 5) then return false, "out_of_reach" end
        if distance <= 5 and not at and not grid.adjacent_reachable(ctx, attacker, target) then
            return false, "blocked"
        end
    elseif mode == "ranged" then
        if not entry.ranged then return false, "not_ranged" end
        if not entry.range or distance > entry.range[2] then return false, "out_of_range" end
        if entry.ammunition then
            local left = attacker.res.ammunition and attacker.res.ammunition[entry.ammunition]
            if not left or left <= 0 then return false, "no_ammunition" end
        end
    else
        return false, "unknown_mode"
    end
    local cover = grid.cover(ctx, attacker, target, state.all(ctx), col, row)
    if cover == "total" then return false, "total_cover" end
    return true, nil, { distance = distance, cover = cover }
end

local function add(list, reason) list[#list + 1] = reason end

--- The status marks that change an attack from `attacker` at `target`: an iterator of (status name,
--- instance) for the attacker's `attacks_made` and the target's `attacks_against` instances.
function M.marks(attacker, target)
    local found = {}
    local function scan(view, field, other)
        local names = {}
        for name in pairs(view.conditions or {}) do names[#names + 1] = name end
        table.sort(names)
        for _, name in ipairs(names) do
            local status = view.conditions[name]
            for _, instance in ipairs(type(status) == "table" and status.instances or {}) do
                if instance[field] and (field ~= "attacks_against" or not instance.against_by or instance.against_by == other.id) then
                    found[#found + 1] = { name, instance, view }
                end
            end
        end
    end
    scan(attacker, "attacks_made", target)
    scan(target, "attacks_against", attacker)
    local index = 0
    return function()
        index = index + 1
        local item = found[index]
        if item then return item[1], item[2], item[3] end
    end
end

-- Sources of Advantage and Disadvantage on an attack roll (they cancel, p. 8). No marks consumed.
-- spec: { mode, range = {normal, long}, heavy_ability, spell, distance (from a Spiritual Weapon) }
function M.reasons(ctx, attacker, target, spec)
    local advantage, disadvantage = {}, {}
    local distance = spec.distance or grid.distance(attacker, target)
    local sees_target = sight.can_see(ctx, attacker, target)
    local seen_by_target = sight.can_see(ctx, target, attacker)
    if not sees_target then add(disadvantage, "unseen_target") end
    if not seen_by_target then add(advantage, "unseen_attacker") end
    -- Conditions on the attacker.
    if attacker.conditions.blinded then add(disadvantage, "blinded") end
    if attacker.conditions.poisoned then add(disadvantage, "poisoned") end
    if attacker.conditions.prone then add(disadvantage, "prone") end
    if attacker.conditions.restrained then add(disadvantage, "restrained") end
    if attacker.conditions.frightened then
        local source = attacker.conditions.frightened.source
        local feared = source and state.get(ctx, source)
        if feared and grid.line_of_sight(attacker, feared) then add(disadvantage, "frightened") end
    end
    if attacker.conditions.grappled and not conditions.from(attacker, "grappled", target.id) then
        add(disadvantage, "grappled")
    end
    if attacker.conditions.sapped then add(disadvantage, "sapped") end
    -- Status fields (rules/features/HOOKS.md): `attacks_made` on the attacker, `attacks_against` on
    -- the target (only the `against_by` creature's attacks when set), `disadvantage_ability` when the
    -- attack uses that ability.
    for name, instance in M.marks(attacker, target) do
        local list = (instance.attacks_made or instance.attacks_against) == "advantage" and advantage or disadvantage
        add(list, name)
    end
    local ability = spec.entry and spec.entry.ability
    for _, instance in ipairs(conditions.instances_with(attacker, "disadvantage_ability")) do
        if ability and instance.disadvantage_ability == ability then add(disadvantage, "disadvantage_" .. ability) end
    end
    -- Conditions on the target.
    for _, name in ipairs(conditions.NAMES) do
        if target.conditions[name] and data_conditions[name].attacks_against == "advantage" then add(advantage, name) end
    end
    if target.conditions.prone then
        if distance <= 5 then add(advantage, "prone_target") else add(disadvantage, "prone_target") end
    end
    if target.conditions.dodging and seen_by_target and not conditions.incapacitated(target)
        and not conditions.speed_zero(target) then
        add(disadvantage, "dodging")
    end
    -- The attack itself.
    if spec.heavy_ability and attacker.stats.abilities[spec.heavy_ability] < 13 then add(disadvantage, "heavy") end
    if spec.mode == "ranged" then
        if spec.range and distance > spec.range[1] then add(disadvantage, "long_range") end
        for _, other in ipairs(state.all(ctx)) do
            if hostile(other, attacker) and not conditions.incapacitated(other)
                and grid.distance(other, attacker) <= 5 and sight.can_see(ctx, other, attacker) then
                add(disadvantage, "hostile_nearby")
                break
            end
        end
    end
    local traits = attacker.stats.traits or {}
    if traits.sunlight_sensitivity and sight.lighting() == "sunlight" then add(disadvantage, "sunlight") end
    if traits.pack_tactics then
        for _, ally in ipairs(state.all(ctx)) do
            if ally.id ~= attacker.id and not hostile(ally, attacker) and not conditions.incapacitated(ally)
                and grid.distance(ally, target) <= 5 then
                add(advantage, "pack_tactics")
                break
            end
        end
    end
    -- Marks on the target.
    if conditions.from(target, "vexed", attacker.id) then add(advantage, "vex") end
    local helped = target.conditions.helped
    if helped then
        for _, instance in ipairs(helped.instances or {}) do
            local helper = state.get(ctx, instance.source)
            if helper and helper.id ~= attacker.id and not hostile(helper, attacker) then
                add(advantage, "help")
                break
            end
        end
    end
    if target.conditions.guided then add(advantage, "guided") end
    return advantage, disadvantage
end

-- Armor Class against this attack, with cover and effects (Shield of Faith, Shield). A status
-- instance with `base_ac = { base, ability, unarmored }` is another way to calculate the base AC
-- (Mage Armor: 13 + Dex while not wearing armor; a Shield still adds its +2); the creature uses the
-- highest one it may (SRD 5.2.1 p. 177 "Armor Class"). `ac_floor = n` means the AC can't be less
-- than n (Barkskin). Both end with their status. Returns the AC and what cover and the Shield spell
-- add to it: { cover_bonus, shield_bonus }.
function M.armor_class(target, cover)
    local stats = target.stats
    local ac = stats.ac
    for _, instance in ipairs(conditions.instances_with(target, "base_ac")) do
        local formula = instance.base_ac
        if not (formula.unarmored and stats.armor) then
            local by_formula = formula.base + (formula.ability and util.modifier(stats.abilities[formula.ability]) or 0)
                + (stats.shield and 2 or 0)
            if by_formula > ac then ac = by_formula end
        end
    end
    for _, instance in ipairs(conditions.instances_with(target, "ac_penalty")) do ac = ac - instance.ac_penalty end
    for _, instance in ipairs(conditions.instances_with(target, "ac_floor")) do
        if instance.ac_floor > ac then ac = instance.ac_floor end
    end
    local added = { cover_bonus = grid.COVER_BONUS[cover] or 0, shield_bonus = target.conditions.shielded and 5 or 0 }
    ac = ac + added.cover_bonus + added.shield_bonus
    if target.conditions.shield_of_faith then ac = ac + 2 end
    return ac, added
end

local function consume_marks(ctx, attacker, target, advantage)
    conditions.remove(ctx, attacker, "sapped", "used")
    -- A mark with `once = true` is spent by the attack roll it changed.
    for name, instance, holder in M.marks(attacker, target) do
        if instance.once then conditions.remove(ctx, holder, name, "used", function(i) return i == instance end) end
    end
    conditions.remove(ctx, target, "vexed", "used", function(i) return i.source == attacker.id end)
    if util.contains(advantage, "help") then
        conditions.remove(ctx, target, "helped", "used", function(i)
            local helper = state.get(ctx, i.source)
            return helper ~= nil and not hostile(helper, attacker)
        end)
    end
    if util.contains(advantage, "guided") then conditions.remove(ctx, target, "guided", "used") end
    -- Hide (p. 183): a hidden creature stops being hidden when it makes an attack roll.
    if attacker.conditions.hidden then
        conditions.remove(ctx, attacker, "hidden", "attacked")
        conditions.remove(ctx, attacker, "invisible", "attacked", function(i) return i.source == "hide" end)
    end
end

-- The Shield spell (p. 161): a reaction when hit. Policy: cast it when +5 AC turns the hit into a
-- miss (disclosed: the rules choose this reaction for the target).
local function shield_reaction(ctx, target, total, ac, natural_twenty)
    if natural_twenty or total >= ac + 5 then return false end
    local spells = require("rules.spells")
    return spells.react_shield(ctx, target)
end

-- Whether weapon entry `entry` (nil for a spell attack) has property `flag`.
local function weapon_flag(entry, flag) return entry ~= nil and entry[flag] == true end

-- Roll an attack. spec: { to_hit, mode, range, heavy_ability, crit_range, name, attack, spell, entry,
-- options (the weapon_attack opts) }. Returns the roll result (also emitted as "attack_roll") and the
-- attack_hit hook's context, whose `after_damage` list the caller runs once the damage is dealt.
function M.roll(ctx, attacker, target, spec, info)
    local advantage, disadvantage = M.reasons(ctx, attacker, target, spec)
    -- Hook attack_roll (rules/features/HOOKS.md): Advantage, Disadvantage, bonus, crit range, notes.
    local before = features.run("attack_roll", ctx, { attacker = attacker, target = target, mode = spec.mode,
        spell = spec.spell, entry = spec.entry, options = spec.options, distance = info.distance, cover = info.cover,
        advantage = advantage, disadvantage = disadvantage, bonus = 0, crit_range = spec.crit_range or 20,
        notes = {}, forgo_advantage = false }, { attacker, target }, { attacker, target })
    -- A feature may give up the roll's Advantage for its effect (Brutal Strike, p. 29).
    if before.forgo_advantage and #advantage > 0 then
        for index = #advantage, 1, -1 do advantage[index] = nil end
        before.notes[#before.notes + 1] = "forgo_advantage"
    end
    local roll = dice.d20(attacker, "attack", #advantage > 0, #disadvantage > 0)
    consume_marks(ctx, attacker, target, advantage)
    local bless = 0
    if attacker.conditions.blessed then bless = dice.faces(attacker, "bless", 1, 4)[1] end
    -- Bane (p. 112): subtract the penalty die from the attack roll.
    local bane = 0
    if attacker.conditions.baned then
        local penalty = attacker.conditions.baned.instances[1].penalty
        bane = dice.faces(attacker, "bane", penalty[1], penalty[2])[1]
    end
    local exhaustion = 2 * conditions.exhaustion(attacker)
    local d20_penalty = require("rules.saves").d20_penalty(attacker)
    local total = roll.kept + spec.to_hit + before.bonus + bless - bane - exhaustion - d20_penalty
    -- Sanctuary (p. 159) ends when the warded creature makes an attack roll.
    require("rules.spells").end_sanctuary(ctx, attacker, "attacked")
    local ac, ac_added = M.armor_class(target, info.cover)
    local crit_range = before.crit_range
    -- A 1 always misses; a 20 (or a Champion's 19) always hits (pp. 7, 16, 49).
    local hit = roll.kept ~= 1 and (roll.kept >= crit_range or total >= ac)
    local shielded = false
    if hit and roll.kept < crit_range and target.stats.spellcasting then
        shielded = shield_reaction(ctx, target, total, ac, false)
        if shielded then
            ac, ac_added = M.armor_class(target, info.cover)
            hit = total >= ac
        end
    end
    local critical = hit and roll.kept >= crit_range
    local auto_critical = false
    if hit and not critical and info.distance <= 5 then
        for _, name in ipairs(conditions.NAMES) do
            if target.conditions[name] and data_conditions[name].auto_critical_within then auto_critical = true end
        end
        critical = auto_critical
    end
    -- Hook attack_hit: extra damage dice, a miss made a hit, a changed Critical Hit or total.
    local before_hit = hit
    -- Its features' events follow the attack roll's (`state.after`): they act on the hit.
    local on_hit, after = state.after(function()
        return features.run("attack_hit", ctx, { attacker = attacker, target = target, mode = spec.mode,
            spell = spec.spell, entry = spec.entry, options = spec.options, total = total, ac = ac,
            natural = roll.kept, roll_mode = roll.mode, advantage = advantage, disadvantage = disadvantage,
            hit = hit, critical = critical, extra_damage = {}, after_damage = {} },
            { attacker, target }, { attacker, target })
    end)
    hit = after.hit
    -- A feature that changed the total (Boon of Fate's 2d4) without deciding the hit itself: the
    -- hit follows the new total (a natural 1 still misses, a Critical Hit still hits).
    if after.total ~= total and after.hit == (before_hit) then
        total = after.total
        hit = roll.kept ~= 1 and (roll.kept >= crit_range or total >= ac)
    end
    critical = hit and after.critical
    local result = {
        attacker = attacker.id, target = target.id, attack = spec.attack, name = spec.name, mode = spec.mode,
        spell = spec.spell, distance = info.distance, cover = info.cover, ac = ac,
        cover_bonus = ac_added.cover_bonus, shield_bonus = ac_added.shield_bonus,
        faces = roll.faces, kept = roll.kept, roll_mode = roll.mode, advantage = advantage, disadvantage = disadvantage,
        bonus = spec.to_hit, bless = bless, bane = bane, exhaustion_penalty = exhaustion,
        d20_penalty = d20_penalty > 0 and d20_penalty or nil, total = total,
        hit = hit, critical = critical, auto_critical = auto_critical, shield = shielded,
        natural = roll.kept == 20 and "twenty" or (roll.kept == 1 and "one" or nil),
        bonus_features = before.bonus, crit_range = crit_range, notes = before.notes,
        extra_damage = hit and after.extra_damage or nil,
        -- The weapon's kind from its data, for the battlefield's animation (never guessed from
        -- its name): a ranged roll, a thrown weapon, a Heavy or Two-Handed one (p. 89).
        ranged = spec.mode == "ranged", thrown = spec.mode == "ranged" and weapon_flag(spec.entry, "thrown"),
        heavy = weapon_flag(spec.entry, "heavy") or weapon_flag(spec.entry, "two_handed"),
    }
    state.emit(ctx, "attack_roll", result)
    state.release(on_hit)
    return result, after
end

-- Run the effects attack_hit hooks queued for right after the attack's damage (Cunning Strike).
function M.after_damage(hooked)
    for _, fn in ipairs(hooked and hooked.after_damage or {}) do fn() end
end

-- Push a creature up to `feet` straight away from `from` (rules/movement.lua).
function M.push(ctx, from, target, feet, pull)
    return require("rules.movement").push(ctx, from, target, feet, pull)
end

local function weapon_parts(attacker, entry, opts, roll_mode, target)
    local source = entry.damage
    if opts.mode == "ranged" and entry.thrown_damage then source = entry.thrown_damage end
    -- A stat block's damage against a Bloodied target (state.bloodied: Blood Hawk).
    if entry.bloodied_damage and target and state.bloodied(target) then source = entry.bloodied_damage end
    -- A stat block's damage while the attacker itself is Bloodied (Swarm of Bats: `bloodied = { damage }`).
    if entry.bloodied and state.bloodied(attacker) then source = entry.bloodied.damage end
    local parts = {}
    for index, part in ipairs(source) do
        if part.requires == nil or (part.requires == "advantage" and roll_mode == "advantage") then
            local copy = util.copy(part)
            -- Light extra attack and Cleave: no ability modifier unless negative (pp. 89-90).
            if index == 1 and opts.no_modifier and entry.ability then
                local mod = util.modifier(attacker.stats.abilities[entry.ability])
                copy.bonus = (copy.bonus or 0) - mod + math.min(0, mod)
            end
            parts[#parts + 1] = copy
        end
    end
    return parts
end

---------------------------------------------------------------- attach riders

--- The attachment `view` holds (its `attached` status instance: { target, attack, drain, covers }),
--- or nil.
function M.attachment(view)
    local entry = view.conditions.attached
    return entry and entry.instances[1] or nil
end

--- A creature attaches to `target` (Stirge Proboscis p. 329, Darkmantle Crush): while attached it
--- can't use that attack again, the target takes `drain` damage at the start of each of the
--- attacher's turns, and the target has the `covers` condition (Blinded). It detaches by spending
--- 5 ft of its movement (rules/movement.lua), when the target or a creature within 5 ft of it
--- takes the `detach` action, or when either dies. Altitude and carried movement are not modelled:
--- the attacher keeps its square.
function M.attach(ctx, attacker, target, rider, attack_id)
    conditions.add(ctx, attacker, "attached", { source = attacker.id, target = target.id, attack = attack_id,
        drain = rider.drain, covers = rider.covers, quiet = true })
    if rider.covers then conditions.add(ctx, target, rider.covers, { source = attacker.id, attached = true }) end
    state.emit(ctx, "attached", { who = attacker.id, target = target.id, attack = attack_id, covers = rider.covers })
end

--- End `attacher`'s attachment. Returns true when it was attached.
function M.detach(ctx, attacker, reason, by)
    local attached = M.attachment(attacker)
    if not attached then return false end
    conditions.remove(ctx, attacker, "attached", reason)
    local target = state.get(ctx, attached.target)
    if target and attached.covers then
        conditions.remove(ctx, target, attached.covers, "detached", function(i) return i.attached and i.source == attacker.id end)
    end
    state.emit(ctx, "detached", { who = attacker.id, target = attached.target, reason = reason, by = by })
    return true
end

--- At the start of the attacher's turn: the attached target takes the drain, or the attachment
--- ends when the target is gone.
function M.attached_turn_start(ctx, view)
    local attached = M.attachment(view)
    if not attached then return end
    local target = state.get(ctx, attached.target)
    if not target or target.conditions.dead then
        M.detach(ctx, view, "target_gone")
        return
    end
    if attached.drain then
        damage.roll_and_apply(ctx, view, target, { util.copy(attached.drain) }, { source = view.id, cause = "attach_drain" })
    end
end

-- How long a condition rider lasts (monster data, rules/features/HOOKS.md "Riders"): the instance
-- fields for `ends` ("end_of_target_next_turn", "start_of_target_next_turn",
-- "end_of_source_next_turn", "start_of_source_next_turn", "repeat_save" with the save that applied
-- it, "grapple" while the attacker Grapples the target, "action_reused" until the attacker uses the
-- action `cause` again: rules/monster_actions.lua), `rounds` or `minutes` (until the start of the
-- source's turn that many rounds on; a minute is 10 rounds), `ends_on_damage` and `ends_on_source`
-- (the source's ends that end it: { "dead" } for the Erinyes' rope, which turns to dust).
local function rider_duration(attacker, target, rider, save, cause)
    local out = { ends_on_damage = rider.ends_on_damage, ends_on_source = rider.ends_on_source }
    local ends = rider.ends
    if ends == "end_of_target_next_turn" then out.ends = conditions.next_turn(target, "turn_end")
    elseif ends == "start_of_target_next_turn" then out.ends = conditions.next_turn(target, "turn_start")
    elseif ends == "end_of_source_next_turn" then out.ends = conditions.next_turn(attacker, "turn_end")
    elseif ends == "start_of_source_next_turn" then out.ends = conditions.next_turn(attacker, "turn_start")
    elseif ends == "grapple" then
        -- Until the grapple ends (Chain Devil's Restrained, Roper's Poisoned): rules/conditions.lua.
        out.with_grapple = attacker.id
    elseif ends == "action_reused" then
        out.reused_by = cause
    elseif ends == "repeat_save" and save then
        out.save = { ability = save.ability, dc = save.dc, at = "turn_end" }
        -- "After 1 minute, it succeeds automatically" (monster_actions `auto_success_after`).
        out.ends = rider.stop
    end
    local rounds = rider.rounds or (rider.minutes and rider.minutes * 10)
    if rounds then
        out.ends = { at = "turn_start", of = attacker.id, turn = (attacker.res.turn_count or 0) + rounds }
    end
    return out
end

-- Whether a save rider applies to the target's creature type or species (Darkmantle: not Undead;
-- Wererat: Humanoid only; Ghoul Claw: not an Elf).
local function rider_fits_type(rider, target)
    local creature_type = target.stats.creature_type
    if rider.not_creature_type and creature_type == rider.not_creature_type then return false end
    if rider.not_species and target.stats.species == rider.not_species then return false end
    if rider.humanoid_only and creature_type ~= "humanoid" then return false end
    return true
end

-- Rider kinds that give the target a status of the same name carrying these core fields (the
-- status's duration comes from the rider's `ends`, `rounds` or `minutes`).
local STATUS_RIDERS = {
    no_reactions = function() return { no_reactions = true } end,
    speed_halved = function() return { speed_halved = true } end,
    speed_zero = function() return { speed_zero = true } end,
    speed_reduced = function(rider) return { speed_penalty = rider.feet } end,
    one_action_or_bonus_action = function() return { one_thing = { "action", "bonus_action" } } end,
    one_action_or_move = function() return { one_thing = { "action", "movement_ft" } } end,
    no_bonus_action_or_reaction = function() return { no_bonus_action = true, no_reactions = true } end,
    ac_penalty = function(rider) return { ac_penalty = rider.amount } end,
    concentration_disadvantage = function() return { concentration_disadvantage = true } end,
    strength_tests_disadvantage = function() return { disadvantage_ability = "str" } end,
    damage_reduction = function(rider) return { damage_penalty = rider.dice } end,
    disadvantage_next_attack = function() return { attacks_made = "disadvantage", once = true } end,
    grant_advantage = function() return { attacks_against = "advantage", once = true } end,
    d20_penalty = function(rider) return { d20_penalty = rider.dice } end,
}

-- Apply an attack's riders to the target it hit (or that failed its save). Rider kinds:
-- `condition` (`max_size`, duration fields above), `save` ({ ability, dc, fail = riders,
-- fail_by = n with fail_by_riders replacing `fail` when the save misses by n or more,
-- repeat_save = { ability, dc, fail = riders }: at the end of the target's next turn it saves
-- again, ending the effect on a success, taking `fail` on a failure}) and `reduce_max_hp` (by the
-- damage `dealt`), `attach` (`drain`, `covers`, `max_size`, `needs = "advantage"`: M.attach) and
-- `bloodied` handled by the damage (`bloodied_damage` on the attack). Any other kind is reported as
-- `rider_not_modelled`. `save` is the save that applied these riders, for `ends = "repeat_save"`;
-- `extra` fields go on each condition instance; `roll_mode` is the attack roll's.
function M.apply_riders(ctx, attacker, target, riders, dealt, save, cause, extra, roll_mode)
    for _, rider in ipairs(riders or {}) do
        if target.conditions.dead then return end
        -- A rider that lasts until the grapple ends needs the attacker's grapple on the target.
        local held = rider.ends ~= "grapple" or conditions.from(target, "grappled", attacker.id) ~= nil
        if not held then
            state.emit(ctx, "rider_skipped", { who = attacker.id, target = target.id, rider = rider.kind,
                reason = "not_grappled", cause = cause })
        elseif rider.kind == "condition" then
            local fits = rider.max_size == nil
                or (util.SIZE_RANK[target.info.size] or 2) <= (util.SIZE_RANK[rider.max_size] or 2)
            if fits then
                local opts = rider_duration(attacker, target, rider, save, cause)
                opts.source = attacker.id
                opts.dc = rider.escape_dc
                -- A grapple from a reach attack holds at that reach (Roper Tentacle 60 ft).
                if rider.condition == "grappled" then
                    local entry = require("rules.stats").attack(attacker.stats, cause)
                    opts.reach = entry and entry.reach and entry.reach > 5 and entry.reach or nil
                end
                for key, value in pairs(extra or {}) do opts[key] = value end
                conditions.add(ctx, target, rider.condition, opts)
            end
        elseif rider.kind == "save" then
            if rider_fits_type(rider, target) then
                local result = require("rules.saves").roll(ctx, target, rider.ability, rider.dc,
                    { reason = cause, source = attacker.id })
                if not result.success then
                    local missed_by = rider.dc - result.total
                    local follow = rider.fail
                    if rider.fail_by and missed_by >= rider.fail_by then follow = rider.fail_by_riders end
                    local again = rider.repeat_save
                        and { repeat_save = rider.repeat_save, repeat_turn = (target.res.turn_count or 0) + 1 } or nil
                    M.apply_riders(ctx, attacker, target, follow, dealt, rider, cause, again, roll_mode)
                end
            end
        elseif rider.kind == "attach" then
            local fits = rider.max_size == nil
                or (util.SIZE_RANK[target.info.size] or 2) <= (util.SIZE_RANK[rider.max_size] or 2)
            local needs = rider.needs == nil or (rider.needs == "advantage" and roll_mode == "advantage")
            if fits and needs and not M.attachment(attacker) then M.attach(ctx, attacker, target, rider, cause) end
        elseif STATUS_RIDERS[rider.kind] then
            local opts = rider_duration(attacker, target, rider, save, cause)
            opts.source = attacker.id
            for key, value in pairs(STATUS_RIDERS[rider.kind](rider)) do opts[key] = value end
            for key, value in pairs(extra or {}) do opts[key] = value end
            conditions.add(ctx, target, rider.kind, opts)
        elseif rider.kind == "push" or rider.kind == "pull" then
            local fits = rider.max_size == nil
                or (util.SIZE_RANK[target.info.size] or 2) <= (util.SIZE_RANK[rider.max_size] or 2)
            if fits then M.push(ctx, attacker, target, rider.feet, rider.kind == "pull") end
        elseif rider.kind == "exhaustion" then
            conditions.add(ctx, target, "exhaustion", { source = attacker.id, levels = rider.levels or 1 })
        elseif rider.kind == "reduce_max_hp" then
            if (dealt or 0) > 0 then damage.reduce_max(ctx, target, dealt, attacker.id) end
        else
            state.emit(ctx, "rider_not_modelled", { who = attacker.id, target = target.id, rider = rider.kind,
                cause = cause })
        end
    end
end

local function mastery_on_hit(ctx, attacker, target, entry, opts, dealt)
    local mastery = entry.mastery
    if not mastery or opts.mastery == false then return end
    -- Cleave (p. 90) needs only the hit, so it still applies when the hit kills the first creature.
    if target.conditions.dead and mastery ~= "cleave" then return end
    local event = { who = attacker.id, target = target.id, mastery = mastery }
    if mastery == "vex" and dealt > 0 then
        conditions.add(ctx, target, "vexed", { source = attacker.id, ends = conditions.next_turn(attacker, "turn_end") })
    elseif mastery == "sap" then
        conditions.add(ctx, target, "sapped", { source = attacker.id, ends = conditions.next_turn(attacker, "turn_start") })
    elseif mastery == "slow" and dealt > 0 then
        conditions.add(ctx, target, "slowed", { source = attacker.id, ends = conditions.next_turn(attacker, "turn_start") })
    elseif mastery == "topple" then
        local mod = util.modifier(attacker.stats.abilities[entry.ability or "str"])
        local dc = 8 + mod + attacker.stats.proficiency
        local result = require("rules.saves").roll(ctx, target, "con", dc, { reason = "topple", source = attacker.id })
        if not result.success then conditions.add(ctx, target, "prone", { source = attacker.id }) end
    elseif mastery == "push" and opts.push then
        if (util.SIZE_RANK[target.info.size] or 2) <= util.SIZE_RANK.large then M.push(ctx, attacker, target, 10) end
    elseif mastery == "cleave" and opts.mode == "melee" then
        local turn = attacker.res.turn or {}
        if not turn.cleave_used then
            turn.cleave_from = target.id
            turn.cleave_weapon = entry.id
            attacker.res.turn = turn
            state.put(attacker, "res")
        end
    else
        return
    end
    state.emit(ctx, "mastery", event)
end

local function spend_pieces(ctx, attacker, entry, opts)
    local res = attacker.res
    if opts.mode == "ranged" and entry.ammunition then
        res.ammunition[entry.ammunition] = res.ammunition[entry.ammunition] - 1
        res.ammunition_used = res.ammunition_used or {}
        res.ammunition_used[entry.ammunition] = (res.ammunition_used[entry.ammunition] or 0) + 1
    elseif opts.mode == "ranged" and entry.thrown and res.thrown and res.thrown[entry.id] then
        res.thrown[entry.id] = res.thrown[entry.id] - 1
    else
        return
    end
    state.put(attacker, "res")
end

-- Charge (Goat Ram, Pony/Camel Hooves, ...): the attacker moved at least `charge.move_ft` straight
-- toward the target this turn. Disclosed: measured as the distance to the target closing by at least
-- that much since the turn's start square.
local function charged(attacker, target, charge)
    local start = attacker.res.turn and attacker.res.turn.start
    if not charge or not start then return false end
    local before = grid.distance_between(start.col, start.row, grid.width(attacker.info.size),
        target.pos.col, target.pos.row, grid.width(target.info.size))
    return before - grid.distance(attacker, target) >= charge.move_ft
end

--- The ability a Heavy weapon needs at 13 or more (p. 89: Strength for a melee or thrown attack,
--- Dexterity for a ranged one), or nil. A stat block's attack bonus is final, so a monster's
--- stat-block attack never has the Heavy penalty.
function M.heavy_ability(attacker, entry, mode)
    if not entry.heavy or attacker.stats.source == "monster" then return nil end
    return mode == "ranged" and not entry.thrown and "dex" or "str"
end

-- A weapon (or natural weapon) attack. opts: { mode, knockout, mastery, push, savage, no_modifier,
-- spend, action (the Attack action as given: features read their own fields from it) }. Returns the
-- roll result.
function M.weapon_attack(ctx, attacker, target, entry, opts)
    local ok, reason, info = M.check(ctx, attacker, entry, target, opts.mode)
    if not ok then return nil, reason end
    -- Time Stop (p. 170) ends when an attack affects another creature.
    require("rules.spells").break_time_stop(ctx, attacker.id, "affected_other")
    local heavy_ability = M.heavy_ability(attacker, entry, opts.mode)
    local spec = {
        to_hit = entry.to_hit, mode = opts.mode, range = entry.range, heavy_ability = heavy_ability,
        name = entry.name, attack = entry.id, entry = entry, options = opts,
    }
    local result, hooked = M.roll(ctx, attacker, target, spec, info)
    spend_pieces(ctx, attacker, entry, opts)
    local charge = charged(attacker, target, entry.charge) and entry.charge or nil
    if charge then state.emit(ctx, "charge", { who = attacker.id, target = target.id, attack = entry.id }) end
    if result.hit then
        local parts = weapon_parts(attacker, entry, opts, result.roll_mode, target)
        -- Hook damage_dice: before the dice are rolled a feature may change the weapon's parts
        -- (Martial Arts replaces the die with its Martial Arts die).
        parts = features.run("damage_dice", ctx, { attacker = attacker, target = target, entry = entry,
            weapon = not entry.natural, mode = opts.mode, critical = result.critical, options = opts, parts = parts },
            { attacker }).parts
        -- A Charge replaces the damage (`damage`) or adds to it (`extra_damage`).
        if charge and charge.damage then parts = util.copy(charge.damage) end
        for _, extra in ipairs(charge and charge.extra_damage or {}) do parts[#parts + 1] = util.copy(extra) end
        local mark = require("rules.spells").mark_damage(attacker, target)
        if mark then parts[#parts + 1] = mark end
        for _, extra in ipairs(result.extra_damage or {}) do parts[#parts + 1] = extra end
        local rolled = dice.parts(attacker, "damage", parts, result.critical and 2 or 1)
        -- A status with `damage_penalty = { count, sides }` (Weakening Breath) lowers the damage.
        for _, instance in ipairs(conditions.instances_with(attacker, "damage_penalty")) do
            local penalty = 0
            for _, face in ipairs(dice.faces(attacker, "damage_penalty", instance.damage_penalty[1], instance.damage_penalty[2])) do
                penalty = penalty + face
            end
            local first = rolled[1]
            if first then
                local cut = math.min(penalty, first.total)
                first.total, first.penalty = first.total - cut, cut
            end
        end
        -- Hook damage_roll: a feature may reroll (Savage Attacker).
        rolled = features.run("damage_roll", ctx, { attacker = attacker, target = target, entry = entry,
            weapon = not entry.natural, critical = result.critical, parts = parts, rolled = rolled,
            options = opts }, { attacker }).rolled
        local melee = opts.mode == "melee"
        local event = damage.apply(ctx, target, rolled, {
            source = attacker.id, critical = result.critical, melee = melee, knockout = opts.knockout and melee,
            cause = "attack", attack_roll = true,
        })
        result.damage = event
        M.after_damage(hooked)
        -- A stat-block attack that pushes on a hit (Fire Giant Hammer Throw).
        if entry.push_feet and not target.conditions.dead then M.push(ctx, attacker, target, entry.push_feet) end
        M.apply_riders(ctx, attacker, target, entry.riders, event.total, nil, entry.id, nil, result.roll_mode)
        if charge then M.apply_riders(ctx, attacker, target, charge.riders, event.total, nil, entry.id, nil, result.roll_mode) end
        mastery_on_hit(ctx, attacker, target, entry, opts, event.total)
        -- A smite may follow a melee hit (spells flagged `after_hit`, rules/spells.lua).
        if melee then require("rules.spells").open_hit_window(ctx, attacker, target) end
    elseif entry.mastery == "graze" and opts.mastery ~= false then
        -- Graze (p. 90): on a miss, damage equal to the attack's ability modifier.
        local mod = util.modifier(attacker.stats.abilities[entry.ability or "str"])
        if mod > 0 then
            state.emit(ctx, "mastery", { who = attacker.id, target = target.id, mastery = "graze" })
            result.damage = damage.apply(ctx, target, { { type = entry.damage[1].type, total = mod, faces = {} } },
                { source = attacker.id, cause = "graze" })
        end
    end
    return result
end

-- A stat-block action that forces a saving throw instead of an attack roll (Life Drain).
function M.save_action(ctx, attacker, target, entry)
    local ok, reason = M.check(ctx, attacker, entry, target, "melee")
    if not ok then return nil, reason end
    local saves = require("rules.saves")
    local result = saves.roll(ctx, target, entry.save.ability, entry.save.dc, { reason = entry.id, source = attacker.id })
    local outcome = { attacker = attacker.id, target = target.id, attack = entry.id, save = result }
    if not result.success then
        local event = damage.roll_and_apply(ctx, attacker, target, entry.damage, { source = attacker.id, cause = entry.id })
        outcome.damage = event
        M.apply_riders(ctx, attacker, target, entry.riders, event.total, entry.save, entry.id)
    end
    return outcome
end

return M

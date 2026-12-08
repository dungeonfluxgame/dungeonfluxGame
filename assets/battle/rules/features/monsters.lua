-- Monster traits as features (SRD 5.2.1 "Monsters A-Z" pp. 258-343, "Animals" pp. 344-364). A stat
-- block lists its traits in data/monsters/<band>.lua as `traits = { <id> = true | {params} }`;
-- they become Stats.features (requests-F.md R1). The core itself handles pack_tactics,
-- sunlight_sensitivity, undead_fortitude, regeneration and nimble_escape: none is defined here.
-- Traits with no effect in a fight (amphibious, water_breathing, spider_climb, illumination,
-- mimicry, telepathic_bond, training, ...) stay data only.

local features = require("rules.features")
local state = require("rules.state")
local grid = require("rules.grid")
local damage = require("rules.damage")
local dice = require("rules.dice")
local saves = require("rules.saves")
local conditions = require("rules.conditions")

-- SHARED TRAIT IDS (defined once, in this file; a band file never defines them again):
--   magic_resistance = true
--   legendary_resistance = { uses = 3, uses_in_lair = 4 }
--   parry = { ac_bonus = 2 }                                 (in `traits`, not `reactions`)
--   bloodied_fury = true
--   flyby = true
--   death_burst = { ability = "dex", dc = 10, area = { shape = "emanation", size = 5, origin = "self" },
--                   damage = { part(2, 4, 0, "fire") }, half = true }
--   fire_aura = { area = { shape = "emanation", size = 10, origin = "self" }, damage = { part(1, 10, 0, "fire") },
--                 not_while_incapacitated = true }   (the last only when the stat block says so: Azer)
--   corrosive_form = { damage = { part(1, 8, 0, "acid") } }  (or `true`: no damage back, Gray Ooze)
-- Implemented by the core (list in `traits`, never define): pack_tactics, sunlight_sensitivity,
-- undead_fortitude, regeneration, nimble_escape.
-- Data only, no code (list in `traits`): amphibious, water_breathing, hold_breath, spider_climb,
-- web_walker, ice_walk, illumination, mimicry, keen_senses, standing_leap, running_leap, swarm,
-- amorphous, incorporeal_movement, telepathic_bond, training, siege_monster, tunneler, earth_glide,
-- immutable_form, coven_magic, and the restorations (demonic_, diabolical_, fiendish_, ...).

-- Bloodied (p. 16): at or below half of the Hit Point maximum.
local function bloodied(view)
    return view.health.hp * 2 <= view.health.max
end

-- Within an emanation of `area.size` feet from `owner` (another living creature).
local function in_emanation(owner, other, area)
    return other.id ~= owner.id and not other.conditions.dead and grid.distance(owner, other) <= area.size
end

-- The params of an area trait when they have the shared shape (area = emanation with a size, damage
-- = parts); otherwise nil, and a `monster_trait_invalid` log line instead of a broken battle (the
-- band test's MK.check_band names the stat block).
local function area_params(owner, trait, params)
    if type(params) == "table" and type(params.area) == "table" and math.type(params.area.size) == "integer"
        and type(params.damage) == "table" then
        return params
    end
    host.log("monster_trait_invalid", { who = owner.id, trait = trait })
    return nil
end

-- Magic Resistance (e.g. the Archmage): Advantage on saving throws against spells and other
-- magical effects. Disclosed: "magical effects" here are spells (the save names a spell, by
-- `spell` or by a spell id as its `reason`).
local function against_spell(ctx)
    return ctx.spell ~= nil or (ctx.reason ~= nil and require("data.spells")[ctx.reason] ~= nil)
end

features.define("magic_resistance", {
    name = "Magic Resistance",
    save_roll = function(ctx, owner)
        if ctx.saver == owner and against_spell(ctx) then ctx.advantage[#ctx.advantage + 1] = "magic_resistance" end
    end,
})

-- Legendary Resistance (X/Day, e.g. Aboleth p. 258): if the creature fails a saving throw, it can
-- choose to succeed instead. Policy: it always does while a use is left (disclosed).
features.define("legendary_resistance", {
    name = "Legendary Resistance",
    uses = function(_, params)
        return { max = type(params) == "table" and params.uses or 3, recharge = "long" }
    end,
    save_result = function(ctx, owner, _, rules_ctx)
        if ctx.saver ~= owner or ctx.success then return end
        if not features.spend(owner, "legendary_resistance") then return end
        ctx.success = true
        ctx.changed_by = "legendary_resistance"
        ctx.damage_multiplier = ctx.half and 0.5 or 0
        state.emit(rules_ctx, "legendary_resistance", { who = owner.id, reason = ctx.reason,
            uses_left = features.left(owner, "legendary_resistance") })
    end,
})

-- Parry (Knight p. 302, Warrior Veteran p. 337, ...; a Reaction): when hit by a melee attack roll,
-- the creature adds `ac_bonus` to its AC against that attack, which may make it miss; a natural 20
-- still hits. Policy (disclosed): it always parries while its Reaction is left.
features.define("parry", {
    name = "Parry", page = 302,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.target.id ~= me.id or not ctx.hit or ctx.mode ~= "melee" or ctx.natural == 20 then return end
        if (me.res.reaction or 0) < 1 or conditions.incapacitated(me) then return end
        local bonus = type(params) == "table" and params.ac_bonus or 2
        if ctx.total >= ctx.ac + bonus then return end
        ctx.hit = false
        me.res.reaction = me.res.reaction - 1
        state.put(me, "res")
        state.emit(rules_ctx, "parry", { who = me.id, attacker = ctx.attacker.id, total = ctx.total,
            ac = ctx.ac + bonus })
    end,
})

-- Bloodied Fury (Boar p. 346, ...): while Bloodied, Advantage on its attack rolls.
features.define("bloodied_fury", {
    name = "Bloodied Fury", page = 346,
    attack_roll = function(ctx, owner)
        if ctx.attacker.id ~= owner.id or not bloodied(owner) then return end
        ctx.advantage[#ctx.advantage + 1] = "bloodied_fury"
    end,
})

-- Flyby (Giant Wasp p. 354, Owl, ...): it doesn't provoke an Opportunity Attack when it moves out of
-- an enemy's reach. Disclosed: Stats carry no flight yet, so every move counts as flying.
features.define("flyby", {
    name = "Flyby", page = 354,
    reaction_offers = function(event, list, owner)
        if event.kind ~= "leaving_square" or event.mover.id ~= owner.id then return end
        for index = #list, 1, -1 do
            if list[index].kind == "opportunity" and list[index].target == owner.id then table.remove(list, index) end
        end
    end,
})

-- Death Burst (Mephits p. 307-308, Magmin p. 305): when the creature dies, each creature in its
-- `area` makes an `ability` save against `dc` and takes `damage` (rolled once), half on a success
-- when `half`. Policy: it bursts when reduced to 0 Hit Points and nothing keeps it up.
features.define("death_burst", {
    name = "Death Burst", page = 307,
    reduced_to_zero = function(ctx, owner, params, rules_ctx)
        if ctx.target.id ~= owner.id or ctx.hp_after > 0 then return end
        params = area_params(owner, "death_burst", params)
        if not params then return end
        local rolled = dice.parts(owner, "damage", params.damage, 1)
        local hit = {}
        for _, other in ipairs(state.all(rules_ctx)) do
            if in_emanation(owner, other, params.area) then
                local result = saves.roll(rules_ctx, other, params.ability, params.dc,
                    { reason = "death_burst", source = owner.id, half = params.half })
                local parts = rolled
                if result.success then parts = params.half and require("rules.spells").halved(rolled) or {} end
                if #parts > 0 then
                    damage.apply(rules_ctx, other, parts, { source = owner.id, cause = "death_burst" })
                end
                hit[#hit + 1] = other.id
            end
        end
        state.emit(rules_ctx, "death_burst", { who = owner.id, size = params.area.size, creatures = hit })
    end,
})

-- Fire Aura (Fire Elemental p. 284, Salamander p. 321, ...): at the end of each of its turns, each
-- other creature in its `area` takes `damage`. Disclosed: no creature is spared by choice.
features.define("fire_aura", {
    name = "Fire Aura", page = 284,
    turn_end = function(me, params, rules_ctx)
        params = area_params(me, "fire_aura", params)
        if not params or (params.not_while_incapacitated and conditions.incapacitated(me)) then return end
        for _, other in ipairs(state.all(rules_ctx)) do
            if in_emanation(me, other, params.area) and other.health.hp > 0 then
                damage.roll_and_apply(rules_ctx, me, other, params.damage, { source = me.id, cause = "fire_aura" })
            end
        end
    end,
})

-- Corrosive Form (Black Pudding p. 265; Gray Ooze p. 293): a creature that hits it with a melee attack
-- roll takes `damage` right after the attack's damage (the Black Pudding's 1d8 Acid; the Gray Ooze's
-- form, `true`, deals none). Not modelled: the corroded weapon or ammunition.
features.define("corrosive_form", {
    name = "Corrosive Form", page = 265,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.target.id ~= me.id or not ctx.hit or ctx.mode ~= "melee" then return end
        if type(params) ~= "table" or type(params.damage) ~= "table" then return end
        ctx.after_damage[#ctx.after_damage + 1] = function()
            local attacker = state.get(rules_ctx, ctx.attacker.id)
            if attacker.conditions.dead then return end
            damage.roll_and_apply(rules_ctx, me, attacker, params.damage, { source = me.id, cause = "corrosive_form" })
        end
    end,
})

-- Traits found in one Challenge Rating band live in rules/features/monsters/<band>.lua (the bands of
-- data/monsters.lua); a trait shared by several bands is defined once, here or in the lowest band
-- that has it. A band file not written yet is skipped; one that fails to load is skipped and
-- reported (data/slices.lua).
local slices = require("data.slices")
for _, band in ipairs(slices.BANDS) do
    slices.load("rules.features.monsters." .. band, { optional = true, any_value = true })
end

-- Species traits with a fight effect (SRD 5.2.1 pp. 84-86): Dragonborn, Dwarf, Elf, Gnome, Goliath,
-- Halfling, Human, Orc and Tiefling. A trait id is the sheet's species_traits key where the sheet
-- has one (darkvision, damage_resistance, hit_point_bonus, lineage_cantrips, adrenaline_rush,
-- relentless_endurance), else the trait's name in snake case. Traits that only name a sheet entry
-- are defined without hooks. Requests the core still needs are in
-- artifacts/tmp/battle-splat/requests-species.md.
--
-- Disclosed policies, like the Shield and Uncanny Dodge reactions: Stone's Endurance and Storm's
-- Thunder are taken on the first damage they can answer while a Reaction is left; Relentless
-- Endurance drops the creature to 1 HP on the first 0-HP drop it is not killed outright by.
-- Breath Weapon costs the action until the core lets it replace one attack of the Attack action.
-- Dwarven Resilience and the Fiendish Legacies (resistance and advantage) are the core's species
-- data (data/heroes.lua) and read by rules/sheet.lua, so they have no hook here.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local grid = require("rules.grid")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local conditions = require("rules.conditions")
local movement = require("rules.movement")
local spells = require("rules.spells")

-- The damage type of each Draconic Ancestor (SRD p. 84).
local DRACONIC = { black = "acid", blue = "lightning", brass = "fire", bronze = "lightning", copper = "acid",
    gold = "fire", green = "poison", red = "fire", silver = "cold", white = "cold" }
-- Breath Weapon's shapes (p. 84): a 15-foot Cone or a 30-foot Line (one square wide).
local BREATH_SHAPES = { cone = 15, line = 30 }
-- Abilities whose saves a Gnome has Advantage on (p. 85).
local MENTAL = { int = true, wis = true, cha = true }

-- Breath Weapon's dice by character level (p. 84): 1d10, 2d10 at 5, 3d10 at 11, 4d10 at 17.
local function breath_dice(level)
    if level >= 17 then return 4 end
    if level >= 11 then return 3 end
    if level >= 5 then return 2 end
    return 1
end

-- The damage type of the Draconic Ancestry `view` chose, or nil.
local function ancestry_type(view)
    local params = features.has(view, "draconic_ancestry")
    local ancestry = type(params) == "table" and params.ancestry
    return ancestry and DRACONIC[ancestry] or nil
end

-- Uses of a Giant Ancestry benefit: Proficiency Bonus per Long Rest (p. 85).
local function giant_uses(stats) return { max = stats.proficiency, recharge = "long" } end

-- Take `amount` off the damage parts, last part first; returns the amount taken off.
local function reduce(parts, amount)
    local cut = 0
    for index = #parts, 1, -1 do
        if cut >= amount then break end
        local take = math.min(amount - cut, parts[index].total)
        parts[index].total = parts[index].total - take
        cut = cut + take
    end
    return cut
end

-- The creatures (not `me`, not dead) with a square inside `cells`.
local function creatures_in(rules_ctx, me, cells)
    local inside = {}
    for _, cell in ipairs(cells) do inside[grid.key(cell.col, cell.row)] = true end
    local found = {}
    for _, view in ipairs(state.all(rules_ctx)) do
        if view.id ~= me.id and not view.conditions.dead then
            for _, square in ipairs(grid.space(view)) do
                if inside[grid.key(square.col, square.row)] then
                    found[#found + 1] = view
                    break
                end
            end
        end
    end
    return found
end

-- Breath Weapon (p. 84): when you take the Attack action, replace one attack with a Cone or Line.
-- Each creature in it makes a DEX save (DC 8 + CON + PB): a failure takes the dice, a success half.
-- Uses: Proficiency Bonus per Long Rest. Cover does not change the area yet (request).
features.define("breath_weapon", {
    name = "Breath Weapon", page = 84,
    uses = function(stats) return { max = stats.proficiency, recharge = "long" } end,
    offers = function(view, list)
        if not ancestry_type(view) or (view.res.action or 0) <= 0 then return end
        if features.left(view, "breath_weapon") <= 0 then return end
        for shape in pairs(BREATH_SHAPES) do
            list[#list + 1] = { kind = "feature", feature = "breath_weapon", action = true, uses = 1, option = shape }
        end
    end,
    apply = function(me, action, _, rules_ctx)
        local dtype = ancestry_type(me)
        if not dtype then return false, "no_ancestry" end
        local feet = BREATH_SHAPES[action.option]
        if not feet then return false, "bad_shape" end
        if not action.toward then return false, "no_target" end
        if (me.res.action or 0) <= 0 then return false, "no_action" end
        if features.left(me, "breath_weapon") <= 0 then return false, "no_uses" end
        local cells = spells.area(me, { area = { shape = action.option, size = feet } }, { toward = action.toward })
        if not cells then return false, "no_target" end
        features.spend(me, "breath_weapon")
        me.res.action = me.res.action - 1
        state.put(me, "res")
        local dc = 8 + util.modifier(me.stats.abilities.con) + me.stats.proficiency
        local count = breath_dice(me.stats.level)
        local rolled = dice.parts(me, "breath_weapon", { { dice = { count, 10 }, type = dtype } }, 1)[1]
        local victims = creatures_in(rules_ctx, me, cells)
        for _, target in ipairs(victims) do
            local result = saves.roll(rules_ctx, target, "dex", dc,
                { reason = "breath_weapon", source = me.id, half = true })
            local share = math.floor(rolled.total * result.damage_multiplier)
            if share > 0 then
                damage.apply(rules_ctx, target, { { type = dtype, total = share, faces = rolled.faces,
                    sides = 10, bonus = 0 } }, { source = me.id, cause = "breath_weapon" })
            end
        end
        state.emit(rules_ctx, "breath_weapon", { who = me.id, shape = action.option, dc = dc, dice = count,
            total = rolled.total, targets = #victims })
        return true
    end,
})

-- Damage Resistance (p. 84): Resistance to the Draconic Ancestry's damage type. Dwarves and
-- Tiefling use the same sheet key for their own resistances (the core's species data).
features.define("damage_resistance", {
    name = "Damage Resistance", page = 84,
    damage_taken = function(ctx, me)
        if ctx.target.id ~= me.id then return end
        local dtype = ancestry_type(me)
        if dtype then ctx.resist[#ctx.resist + 1] = dtype end
    end,
})

-- Draconic Ancestry (p. 84): the chosen dragon, as params { ancestry = "red" } (Breath Weapon and
-- Damage Resistance read it). Appearance has no battle effect.
features.define("draconic_ancestry", { name = "Draconic Ancestry", page = 84 })

-- Draconic Flight (p. 84), level 5: a Bonus Action, once per Long Rest, for a Fly Speed equal to
-- the Speed for 10 minutes. Flying does not move the creature yet (request): this records the use.
features.define("draconic_flight", {
    name = "Draconic Flight", page = 84,
    uses = function() return { max = 1, recharge = "long" } end,
    offers = function(view, list)
        if view.stats.level < 5 or (view.res.bonus_action or 0) <= 0 then return end
        if features.left(view, "draconic_flight") <= 0 then return end
        list[#list + 1] = { kind = "feature", feature = "draconic_flight", bonus_action = true, uses = 1 }
    end,
    apply = function(me, _, _, rules_ctx)
        if me.stats.level < 5 then return false, "level" end
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(me, "draconic_flight") <= 0 then return false, "no_uses" end
        features.spend(me, "draconic_flight")
        me.res.bonus_action = me.res.bonus_action - 1
        state.put(me, "res")
        state.emit(rules_ctx, "draconic_flight", { who = me.id, fly_ft = movement.speed(me) })
        return true
    end,
})

-- Darkvision (Dwarf, Elf, Gnome, Orc, Tiefling): the sheet's darkvision_feet is the range.
features.define("darkvision", { name = "Darkvision", page = 84 })

-- Dwarven Toughness (p. 84): the Hit Point maximum (the sheet's hit_points) includes it.
features.define("hit_point_bonus", { name = "Dwarven Toughness", page = 84 })

-- Stonecunning (Dwarf p. 84): a Bonus Action for Tremorsense 60 ft on stone (the core has no
-- Tremorsense sense yet: request).
features.define("stonecunning", { name = "Stonecunning", page = 84 })

-- Keen Senses, Trance (Elf p. 85): proficiency and the Long Rest time; outside the fight.
features.define("keen_senses", { name = "Keen Senses", page = 85 })
features.define("trance", { name = "Trance", page = 85 })

-- Elven Lineage, Gnomish Lineage and Fiendish Legacy cantrips: the sheet's spells name them.
features.define("lineage_cantrips", { name = "Lineage cantrips", page = 84 })

-- Fey Ancestry (Elf p. 85): Advantage on saves against the Charmed condition. The core applies a
-- save's Advantage through `save_advantage_against` when the effect names the condition.
features.define("fey_ancestry", {
    name = "Fey Ancestry", page = 85,
    build = function(stats)
        if not util.contains(stats.save_advantage_against, "charmed") then
            stats.save_advantage_against[#stats.save_advantage_against + 1] = "charmed"
        end
    end,
})

-- Gnomish Cunning (Gnome p. 85): Advantage on Intelligence, Wisdom and Charisma saves.
features.define("gnomish_cunning", {
    name = "Gnomish Cunning", page = 85,
    save_roll = function(ctx, me)
        if ctx.saver.id ~= me.id or not MENTAL[ctx.ability] then return end
        ctx.advantage[#ctx.advantage + 1] = "gnomish_cunning"
    end,
})

-- Giant Ancestry (Goliath p. 85): the chosen benefit is one feature id. Each is used Proficiency
-- Bonus times per Long Rest.

-- Cloud's Jaunt: a Bonus Action, teleport up to 30 ft to an unoccupied space the Goliath can see.
features.define("cloud_jaunt", {
    name = "Cloud's Jaunt", page = 85,
    uses = giant_uses,
    apply = function(me, action, _, rules_ctx)
        if not action.point then return false, "no_point" end
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(me, "cloud_jaunt") <= 0 then return false, "no_uses" end
        local width = grid.width(me.info.size)
        if grid.distance_between(me.pos.col, me.pos.row, width, action.point.col, action.point.row, 1) > 30 then
            return false, "too_far"
        end
        if not host.grid.line_of_sight(me.pos.col, me.pos.row, action.point.col, action.point.row) then
            return false, "not_seen"
        end
        local ok, reason = movement.teleport(rules_ctx, me, action.point.col, action.point.row, "cloud_jaunt")
        if not ok then return false, reason end
        features.spend(me, "cloud_jaunt")
        me.res.bonus_action = me.res.bonus_action - 1
        state.put(me, "res")
        return true
    end,
    offers = function(view, list)
        if (view.res.bonus_action or 0) > 0 and features.left(view, "cloud_jaunt") > 0 then
            list[#list + 1] = { kind = "feature", feature = "cloud_jaunt", bonus_action = true, uses = 1 }
        end
    end,
})

-- Fire's Burn: on a hit, 1d10 extra Fire damage.
features.define("fire_burn", {
    name = "Fire's Burn", page = 85,
    uses = giant_uses,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or features.left(me, "fire_burn") <= 0 then return end
        features.spend(me, "fire_burn")
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { 1, 10 }, type = "fire", source = "fire_burn" }
        state.emit(rules_ctx, "fire_burn", { who = me.id, target = ctx.target.id })
    end,
})

-- Frost's Chill: on a hit, 1d6 extra Cold damage and the target's Speed is 10 ft less until the
-- start of the Goliath's next turn (the chilled condition, as Ray of Frost).
features.define("frost_chill", {
    name = "Frost's Chill", page = 85,
    uses = giant_uses,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or features.left(me, "frost_chill") <= 0 then return end
        features.spend(me, "frost_chill")
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { 1, 6 }, type = "cold", source = "frost_chill" }
        local target = ctx.target
        ctx.after_damage = ctx.after_damage or {}
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if target.conditions.dead then return end
            conditions.add(rules_ctx, target, "chilled", { source = me.id, ends = conditions.next_turn(me, "turn_start") })
        end
    end,
})

-- Hill's Tumble: on a hit against a Large or smaller creature, the target gets Prone.
features.define("hill_tumble", {
    name = "Hill's Tumble", page = 85,
    uses = giant_uses,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or features.left(me, "hill_tumble") <= 0 then return end
        local target = ctx.target
        if (util.SIZE_RANK[target.info.size] or 2) > util.SIZE_RANK.large then return end
        features.spend(me, "hill_tumble")
        ctx.after_damage = ctx.after_damage or {}
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if target.conditions.dead then return end
            conditions.add(rules_ctx, target, "prone", { source = me.id })
        end
    end,
})

-- Stone's Endurance: a Reaction when the Goliath takes damage: 1d12 + CON, taken off the damage.
features.define("stone_endurance", {
    name = "Stone's Endurance", page = 85,
    uses = giant_uses,
    damage_taken = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or (me.res.reaction or 0) <= 0 then return end
        if features.left(me, "stone_endurance") <= 0 or conditions.incapacitated(me) then return end
        local roll = dice.faces(me, "stone_endurance", 1, 12)[1] + util.modifier(me.stats.abilities.con)
        features.spend(me, "stone_endurance")
        me.res.reaction = me.res.reaction - 1
        state.put(me, "res")
        local cut = reduce(ctx.parts, roll)
        state.emit(rules_ctx, "stone_endurance", { who = me.id, roll = roll, reduced = cut })
    end,
})

-- Storm's Thunder: a Reaction when the Goliath takes damage from a creature within 60 ft: 1d8
-- Thunder damage to that creature.
features.define("storm_thunder", {
    name = "Storm's Thunder", page = 85,
    uses = giant_uses,
    damage_taken = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or not ctx.source or ctx.source.id == me.id then return end
        if (me.res.reaction or 0) <= 0 or conditions.incapacitated(me) then return end
        if features.left(me, "storm_thunder") <= 0 or grid.distance(me, ctx.source) > 60 then return end
        local rolled = dice.parts(me, "storm_thunder", { { dice = { 1, 8 }, type = "thunder" } }, 1)
        features.spend(me, "storm_thunder")
        me.res.reaction = me.res.reaction - 1
        state.put(me, "res")
        damage.apply(rules_ctx, ctx.source, rolled, { source = me.id, cause = "storm_thunder" })
        state.emit(rules_ctx, "storm_thunder", { who = me.id, target = ctx.source.id, total = rolled[1].total })
    end,
})

-- Large Form (Goliath p. 85), level 5: size change; Powerful Build (p. 85): a grapple escape and
-- carrying capacity. Named only (request: size change and grapple checks).
features.define("large_form", { name = "Large Form", page = 85 })
features.define("powerful_build", { name = "Powerful Build", page = 85 })

-- Brave (Halfling p. 85): Advantage on saves against the Frightened condition (save_advantage_against).
features.define("brave", {
    name = "Brave", page = 85,
    build = function(stats)
        if not util.contains(stats.save_advantage_against, "frightened") then
            stats.save_advantage_against[#stats.save_advantage_against + 1] = "frightened"
        end
    end,
})

-- Halfling Nimbleness (p. 85): move through a larger creature's space (request: movement).
-- Naturally Stealthy (p. 85): Hide behind a larger creature (request: Hide action).
features.define("halfling_nimbleness", { name = "Halfling Nimbleness", page = 85 })
features.define("naturally_stealthy", { name = "Naturally Stealthy", page = 85 })

-- Luck (Halfling p. 85): a natural 1 on an attack roll is rerolled and the new roll is used. Saves
-- and ability checks have no post-roll hook yet (request).
features.define("luck", {
    name = "Luck", page = 85,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or ctx.natural ~= 1 then return end
        local face = dice.faces(me, "luck", 1, 20)[1]
        ctx.hit = face == 20 or (face ~= 1 and ctx.total - 1 + face >= ctx.ac)
        ctx.critical = face == 20
        state.emit(rules_ctx, "luck", { who = me.id, test = "attack", from = 1, to = face, hit = ctx.hit })
    end,
})

-- Resourceful, Skillful and Versatile (Human p. 86): Heroic Inspiration (request: no state yet),
-- a skill proficiency and an Origin feat, both in the sheet's numbers.
features.define("resourceful", { name = "Resourceful", page = 86 })
features.define("skillful", { name = "Skillful", page = 86 })
features.define("versatile", { name = "Versatile", page = 86 })

-- Adrenaline Rush (Orc p. 86): a Bonus Action Dash and Temporary Hit Points equal to the
-- Proficiency Bonus; used Proficiency Bonus times, regained on a Short or Long Rest.
features.define("adrenaline_rush", {
    name = "Adrenaline Rush", page = 86,
    uses = function(stats) return { max = stats.proficiency, recharge = "short" } end,
    offers = function(view, list)
        if (view.res.bonus_action or 0) <= 0 or features.left(view, "adrenaline_rush") <= 0 then return end
        if movement.speed(view) <= 0 then return end
        list[#list + 1] = { kind = "feature", feature = "adrenaline_rush", bonus_action = true, uses = 1 }
    end,
    apply = function(me, _, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if movement.speed(me) <= 0 then return false, "no_speed" end
        if features.left(me, "adrenaline_rush") <= 0 then return false, "no_uses" end
        features.spend(me, "adrenaline_rush")
        me.res.bonus_action = me.res.bonus_action - 1
        state.put(me, "res")
        local turn = movement.turn_of(me)
        turn.dashes = (turn.dashes or 0) + 1
        movement.sync(me)
        state.put(me, "res")
        state.emit(rules_ctx, "dash", { who = me.id, cost = "bonus_action", remaining_ft = movement.remaining(me) })
        local temp = me.stats.proficiency
        damage.grant_temp(rules_ctx, me, temp, "adrenaline_rush")
        return true
    end,
})

-- Relentless Endurance (Orc p. 86): dropped to 0 but not killed outright (the damage past 0 is less
-- than the Hit Point maximum), the creature drops to 1 HP instead; once per Long Rest.
features.define("relentless_endurance", {
    name = "Relentless Endurance", page = 86,
    uses = function() return { max = 1, recharge = "long" } end,
    reduced_to_zero = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or features.left(me, "relentless_endurance") <= 0 then return end
        local past_zero = ctx.total - ctx.target.health.hp
        if past_zero >= ctx.target.health.max then return end
        features.spend(me, "relentless_endurance")
        ctx.hp_after = 1
        ctx.kept_up_by = me.id
        state.emit(rules_ctx, "relentless_endurance", { who = me.id, total = ctx.total, hp = 1 })
    end,
})

-- Otherworldly Presence (Tiefling p. 86): the Thaumaturgy cantrip (the spell list) (named only).
features.define("otherworldly_presence", { name = "Otherworldly Presence", page = 86 })


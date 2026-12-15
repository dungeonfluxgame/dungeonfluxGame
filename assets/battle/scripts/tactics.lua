-- Deterministic tactics for both sides. Port of crates/df-combat/src/tactical.rs with fixes.
-- Pure choices from `rules.legal_actions(id)`: nothing here computes a rules outcome.
-- No battle state is kept in locals; `turns.lua` passes what it knows in `ctx`.
--
-- Action shapes read from the rules (see planning/battle-lua.md, adapted to rules/actions.lua):
--   { kind = "attack"|"multiattack", weapon = <id or table>, target = <id>, damage_type?, damage?, ranged?, reach?, advantage?, disadvantage? }
--   { kind = "move", path = { {col,row}, ... } }   dash, disengage, dodge, stand, death_save,
--   second_wind, action_surge, help, medicine / healers_kit / stabilize ({ target = id }), end_turn.

local M = {}

local SQUARE_FT = 5

---------------------------------------------------------------- reading the world

local function first(...)
    for index = 1, select("#", ...) do
        local value = select(index, ...)
        if value ~= nil then return value end
    end
    return nil
end

--- Read every combatant from the ECS into a plain table keyed by id.
function M.read_world()
    local config = ecs.get_resource("battle.config")
    local world = { by_id = {}, list = {}, tokens = {},
        warband = config and (config.preset == "warband" or config.preset == "warband_arsenal") }
    for _, entity in ipairs(ecs.query({ "Combatant" })) do
        local info = ecs.get(entity, "Combatant")
        if info.token then
            -- A spell token (Spiritual Weapon ...) takes no turn and is no one's ally or foe.
            world.tokens[info.id] = ecs.get(entity, "Position") or { col = 0, row = 0 }
            goto continue
        end
        local position = ecs.get(entity, "Position") or { col = 0, row = 0 }
        local health = ecs.get(entity, "Health") or { hp = 0, max = 1 }
        local entry = {
            id = info.id,
            name = info.name,
            side = info.side,
            size = info.size,
            col = position.col,
            row = position.row,
            hp = health.hp,
            max = health.max,
            stats = ecs.get(entity, "Stats") or {},
            death = ecs.get(entity, "DeathSaves") or {},
            conditions = ecs.get(entity, "Conditions") or {},
            resources = ecs.get(entity, "Resources") or {},
        }
        world.by_id[entry.id] = entry
        world.list[#world.list + 1] = entry
        ::continue::
    end
    table.sort(world.list, function(a, b) return tostring(a.id) < tostring(b.id) end)
    return world
end

local function distance_ft(a, b)
    local dc, dr = math.abs(a.col - b.col), math.abs(a.row - b.row)
    return math.max(dc, dr) * SQUARE_FT
end

local function point(p)
    return { col = first(p.col, p[1]), row = first(p.row, p[2]) }
end

local function path_end(action)
    local path = action.path or {}
    if #path == 0 then return nil end
    return point(path[#path])
end

local function standing(c) return c.hp > 0 end

local function dead(c)
    return c.hp <= 0 and ((c.death.failures or 0) >= 3 or c.conditions.dead ~= nil)
end

local function down(c)
    return c.hp <= 0 and not dead(c)
end

local function opposing(me, world)
    local out = {}
    for _, other in ipairs(world.list) do
        if other.side ~= me.side and not dead(other) then out[#out + 1] = other end
    end
    return out
end

local function nearest_standing(me, at, foes)
    local best
    for _, foe in ipairs(foes) do
        if standing(foe) then
            local d = distance_ft(at, foe)
            if best == nil or d < best then best = d end
        end
    end
    return best
end

---------------------------------------------------------------- weapons and damage

local function weapon_id(action)
    local weapon = action.weapon
    if type(weapon) == "table" then return first(weapon.id, weapon.name) end
    return weapon
end

local function find_weapon(me, action)
    if type(action.weapon) == "table" then return action.weapon end
    local id = weapon_id(action)
    for _, attack in ipairs(me.stats.attacks or {}) do
        if attack.id == id or attack.name == id then return attack end
    end
    return {}
end

local function set_of(list)
    local out = {}
    if type(list) ~= "table" then return out end
    for key, value in pairs(list) do
        if type(key) == "number" then out[value] = true else out[key] = value and true or nil end
    end
    return out
end

local function defenses(target)
    local d = target.stats.damage_defenses or target.stats.defenses or {}
    return {
        vulnerable = set_of(first(d.vulnerabilities, d.vulnerable, target.stats.vulnerabilities)),
        resistant = set_of(first(d.resistances, d.resistant, target.stats.resistances)),
        immune = set_of(first(d.immunities, d.immune, target.stats.immunities)),
    }
end

--- Expected damage of "NdM+K" or a number; 5 when unknown.
local function average_damage(spec)
    if type(spec) == "number" then return spec end
    if type(spec) == "table" then
        return first(spec.average, spec.avg, 5)
    end
    if type(spec) ~= "string" then return 5 end
    local total = 0
    for sign, count, sides in spec:gmatch("([+-]?)%s*(%d*)d(%d+)") do
        local part = (tonumber(count) or 1) * (tonumber(sides) + 1) / 2
        total = total + (sign == "-" and -part or part)
    end
    local stripped = spec:gsub("%d*d%d+", "")
    for sign, flat in stripped:gmatch("([+-])%s*(%d+)") do
        total = total + (sign == "-" and -tonumber(flat) or tonumber(flat))
    end
    if total == 0 then return tonumber(spec) or 5 end
    return total
end

local function is_ranged(action, weapon)
    if action.kind == "cast" then return true end
    local ranged = first(action.ranged, weapon.ranged)
    if ranged ~= nil then return ranged end
    local range = first(action.range, weapon.range)
    return range ~= nil and range ~= "melee" and range ~= 5
end

local function util_contains(list, value)
    if type(list) ~= "table" then return false end
    for _, v in ipairs(list) do if v == value then return true end end
    return false
end

local function spell_of(action)
    if action.kind ~= "cast" then return nil end
    return (tostring(action.spell):gsub("-", "_"))
end

local function spell_data(action)
    local ok, spells = pcall(require, "data.spells")
    return ok and spells[spell_of(action)] or {}
end

--- Whether the attack is a ranged attack roll (a bow, or a spell attack such as Poison Spray).
--- It has disadvantage beside a foe; a save cantrip (Sacred Flame) does not.
local function needs_ranged_roll(action, weapon)
    if action.kind == "cast" then return spell_data(action).attack == "ranged" end
    return action.mode == "ranged" or weapon.ranged and not weapon.melee
end

local HEAL_SPELLS = {
    healing_word = true,
    cure_wounds = true,
    mass_healing_word = true,
    mass_cure_wounds = true,
    heal = true,
    mass_heal = true,
}

--- The creature a cast aims at (first of `targets` for darts and rays).
local function cast_target(action)
    local target = action.target or (action.targets and action.targets[1])
    if target == nil then
        local foes = (action.affects or action).foes
        target = foes and foes[1]
    end
    return target
end

--- The foes and allies an area offer would catch, as id lists (rules gives them with each
--- candidate origin). nil for a single-target spell.
local function area_lists(action)
    local affects = action.affects or action
    local foes, allies = affects.foes, affects.allies
    if foes == nil and allies == nil then return nil end
    return foes or {}, allies or {}
end

--- A caster, or a creature whose every attack is ranged: worth grabbing before it gets away.
--- A cast that puts a striking spell token in play (not a command of a token already out).
local function is_token_spell(action)
    if action.kind ~= "cast" or action.token_command then return false end
    local token = spell_data(action).token
    return token ~= nil and token.cost ~= "none"
end

local function is_ranged_foe_early(foe)
    if foe.stats.spellcasting then
        local cls = foe.stats.class
        if cls ~= "paladin" and cls ~= "fighter" and cls ~= "barbarian" and cls ~= "monk" then
            return true
        end
    end
    local any = false
    for _, attack in ipairs(foe.stats.attacks or {}) do
        any = true
        if attack.melee or not attack.ranged then return false end
    end
    return any
end

local function feature_on(me, id)
    local f = me.stats.features
    return f ~= nil and f[id] ~= nil and f[id] ~= false
end

local function careful_or_sculpt(me)
    local f = me.stats.features or {}
    return f.sculpt_spells or f.careful_spell
end

--- A damaging spell worth casting: it hits a foe and, unless Sculpt Spells or Careful Spell
--- takes them out, no ally.
local function damaging_cast(action, world, me)
    if (action.kind ~= "cast" and action.kind ~= "monster_action") or not action.damage then return false end
    -- After a Quickened Spell only cantrips may follow this turn (rules/features/sorcerer.lua).
    local turn = me.resources and me.resources.turn
    if action.kind == "cast" and turn and turn.quickened and (action.level or 0) >= 1 then return false end
    local foes, allies = area_lists(action)
    if foes then
        if #foes == 0 then return false end
        if #allies > 0 and not careful_or_sculpt(me) then return false end
        return true
    end
    local target = world.by_id[cast_target(action)]
    if not target or target.side == me.side then return false end
    if action.point or action.toward then
        for _, ally in ipairs(world.list) do
            if ally.side == me.side and ally.hp > 0 and ally.id ~= me.id and distance_ft(ally, target) <= 20 then
                return careful_or_sculpt(me) and true or false
            end
        end
    end
    return true
end

---------------------------------------------------------------- control actions

--- The condition a non-damaging save spell puts on a failed save (Hold Person: paralyzed), or nil.
local function spell_condition(action)
    if action.kind ~= "cast" or (action.damage or 0) > 0 then return nil end
    local data = spell_data(action)
    for _, effect in ipairs(data.on_fail or {}) do
        if effect.kind == "condition" then return effect.condition, data end
    end
    return nil
end

-- What a condition on a foe is worth (frightened and charmed foes cannot or will not attack us).
local CONDITION_VALUE = { frightened = 45, charmed = 45, paralyzed = 70, stunned = 70, restrained = 40, grappled = 35,
    incapacitated = 60, blinded = 30, poisoned = 15, prone = 10 }
-- Stat-block actions whose condition is not a rider in the data (Scare frightens).
local ACTION_CONDITION = { scare = "frightened" }

--- The condition a non-damaging stat-block action puts on a foe, or nil.
local function control_condition(me, action)
    local from_spell = spell_condition(action)
    if from_spell then return from_spell end
    for _, entry in ipairs(me.stats.actions or {}) do
        if entry.id == action.action then
            for _, rider in ipairs(entry.riders or {}) do
                if rider.kind == "condition" then return rider.condition end
            end
        end
    end
    return ACTION_CONDITION[action.action]
end

--- Score a save-or-condition monster action on its target: the condition's worth, more on the foe
--- that hits hardest and again when that foe stands within reach of us. Nil when it is no use.
local function control_score(me, action, world)
    local condition = control_condition(me, action)
    local value = condition and CONDITION_VALUE[condition]
    local target = world.by_id[cast_target(action)]
    if not (value and target) or target.conditions[condition] or target.side == me.side then return nil end
    if action.kind == "cast" then
        local data = spell_data(action)
        if data.concentration and me.conditions.concentrating then return nil end
        if data.creature_types and not util_contains(data.creature_types, target.stats.creature_type) then return nil end
    end
    local strongest = 0
    for _, attack in ipairs(target.stats.attacks or {}) do
        if (attack.damage_avg or 0) > strongest then strongest = attack.damage_avg end
    end
    if distance_ft(me, target) <= 2 * SQUARE_FT then value = value * 2 end
    return 90 + value + strongest
end

---------------------------------------------------------------- scoring attacks

local FALL_MIN_M = 3.048 -- a drop of 10 ft or more is a fall (SRD 5.2.1 p. 181; rules/movement.lua)

--- Whether a push of up to `squares` squares from `target` in direction (sc, sr) ends in a fall:
--- no floor there (nil height) or a floor at least FALL_MIN_M lower.
local function ledge_beyond(target, sc, sr, squares)
    local here = host.grid.height(target.col, target.row)
    for step = 1, squares do
        local there = host.grid.height(target.col + sc * step, target.row + sr * step)
        if there == nil or (here ~= nil and here - there >= FALL_MIN_M) then return true end
    end
    return false
end

local function score_attack(me, action, world, foes, ctx)
    if (action.kind == "monster_action" or spell_condition(action)) and (action.damage or 0) == 0 then
        return control_score(me, action, world) or -1000
    end
    local target = world.by_id[cast_target(action)]
    if not target then return -1000 end
    local weapon = find_weapon(me, action)
    local score = 100
    local damage = average_damage(first(action.damage_avg, weapon.damage_avg, action.damage, weapon.damage))
    local attacks = first(action.attacks, action.count, 1)
    if action.kind == "multiattack" and attacks == 1 then attacks = 2 end
    local expected = damage * attacks

    local dtype = first(action.damage_type, weapon.damage_type)
    if dtype then
        local d = defenses(target)
        if d.immune[dtype] then
            score = score - 80
        elseif d.resistant[dtype] then
            score = score - 30
        end
        if d.vulnerable[dtype] then score = score + 25 end
    end

    if target.hp > 0 then
        score = score + 30 * (1 - target.hp / math.max(target.max, 1))
        if expected >= target.hp then score = score + 40 end
    elseif me.side == "heroes" then
        score = score - 100 -- never spend an attack on a dying monster-side body when others stand
    else
        score = score - 20 -- finish a downed hero only when nothing standing is in reach
    end
    score = score + expected
    if attacks > 1 then score = score + 15 end

    -- An area catches every listed foe: more foe hit points caught, a better origin.
    local area_foes = area_lists(action)
    if area_foes then
        local caught = 0
        for _, id in ipairs(area_foes) do
            local foe = world.by_id[id]
            if foe then caught = caught + math.min(foe.hp, damage) end
        end
        score = score + caught + 10 * (#area_foes - 1)
    end
    -- Cover on the target costs accuracy: prefer one in the open.
    if action.cover == "half" then score = score - 6 elseif action.cover == "three_quarters" then score = score - 15 end

    -- An ally beside the target: Pack Tactics for wolves, Sneak Attack for rogues, flanking in general.
    local ally_beside = false
    for _, ally in ipairs(world.list) do
        if ally.side == me.side and ally.id ~= me.id and ally.hp > 0 and distance_ft(ally, target) <= SQUARE_FT then
            ally_beside = true
        end
    end
    local features = me.stats.features or {}
    local traits = me.stats.traits or {}
    if ally_beside and (features.sneak_attack or traits.pack_tactics or util_contains(traits, "pack_tactics")) then
        score = score + 20
    end
    -- Weapon masteries: pick the weapon whose mastery fits the moment.
    local mastery = weapon.mastery
    if mastery then
        local multi = (me.stats.attacks_per_action or 1) > 1
        if mastery == "topple" and not target.conditions.prone and (multi or ally_beside) then score = score + 14 end
        if mastery == "vex" and (multi or ally_beside) then score = score + 8 end
        -- Graze still deals damage on a miss: worth most when the hit chance is half or less.
        if mastery == "graze" and (target.stats.ac or 0) - (weapon.to_hit or 5) >= 11 then score = score + 14 end
        if mastery == "sap" then score = score + 4 end
        if mastery == "slow" then
            score = score + 4
            -- Slowing the foe protects a shooter it is chasing.
            for _, ally in ipairs(world.list) do
                if ally.side == me.side and ally.id ~= me.id and ally.hp > 0 and distance_ft(ally, target) > SQUARE_FT then
                    for _, shot in ipairs(ally.stats.attacks or {}) do
                        if shot.ranged and not shot.melee then score = score + 10 break end
                    end
                end
            end
        end
        if mastery == "cleave" then
            for _, other in ipairs(foes) do
                if other.id ~= target.id and standing(other) and distance_ft(other, target) <= SQUARE_FT then
                    score = score + 12
                    break
                end
            end
        end
        if mastery == "push" and host and host.grid and host.grid.height then
            local dc, dr = target.col - me.col, target.row - me.row
            local sc, sr = (dc > 0 and 1) or (dc < 0 and -1) or 0, (dr > 0 and 1) or (dr < 0 and -1) or 0
            if ledge_beyond(target, sc, sr, 2) then
                score = score + 60
                action.push = true -- Push mastery: shove the foe 10 ft, off the ledge
            end
        end
    end
    -- A condition the attack puts on a hit (a grapple, a paralysing claw) is worth half its value.
    for _, rider in ipairs(weapon.riders or {}) do
        if rider.kind == "condition" then
            local worth = CONDITION_VALUE[rider.condition]
            if worth and not target.conditions[rider.condition] then score = score + worth / 2 end
        elseif rider.kind == "save" and rider.not_creature_type ~= (target.stats.creature_type or false) then
            -- A save rider (the ghoul's paralysing claw): its failed-save conditions count the same.
            for _, effect in ipairs(rider.fail or {}) do
                local worth = effect.kind == "condition" and CONDITION_VALUE[effect.condition]
                if worth and not target.conditions[effect.condition] then score = score + worth / 2 end
            end
        end
    end
    -- Repelling Blast: push a foe off a ledge (the square beyond it has no floor).
    if (action.spell == "eldritch_blast" or action.spell == "eldritch-blast") and feature_on(me, "repelling_blast")
        and host and host.grid and host.grid.height then
        local dc, dr = target.col - me.col, target.row - me.row
        local sc, sr = (dc > 0 and 1) or (dc < 0 and -1) or 0, (dr > 0 and 1) or (dr < 0 and -1) or 0
        -- The push is up to 10 ft (two squares): a missing floor on either one drops the foe.
        if ledge_beyond(target, sc, sr, 2) then score = score + 60 end
    end

    -- A recharging or limited stat-block action that is ready is worth using over a plain attack.
    if action.kind == "monster_action" then score = score + 25 end

    -- Tactical combos: capitalize on allies' setups (paralyzed/stunned/prone/grappled) and
    -- disrupt enemy concentration spells.
    local in_melee = not is_ranged(action, weapon) and distance_ft(me, target) <= (weapon.reach or SQUARE_FT)
    if target.conditions.paralyzed then
        score = score + (in_melee and 45 or 20)
    elseif target.conditions.stunned then
        score = score + 35
    end
    if target.conditions.prone and in_melee then
        score = score + 22
    end
    if target.conditions.grappled then
        local act_id = tostring(action.action or weapon_id(action) or "")
        if act_id == "bite" or act_id == "swallow" or act_id == "constrict" then
            score = score + 35
        elseif in_melee then
            score = score + 12
        end
    end
    if target.conditions.concentrating and target.side ~= me.side then
        score = score + 20
    end

    if action.advantage then score = score + 10 end
    if action.disadvantage then score = score - 15 end
    if action.kind == "cast" then
        -- Open with the slot spell while the foes are fresh; cantrips after.
        if (action.level or 0) > 0 and target.hp >= target.max then score = score + 20 end
        if (action.level or 0) > 0 and target.hp < target.max then score = score - 10 end
    end
    if needs_ranged_roll(action, weapon) or (action.kind ~= "cast" and is_ranged(action, weapon)) then
        for _, foe in ipairs(foes) do
            if standing(foe) and distance_ft(me, foe) <= SQUARE_FT then
                score = score - 35 -- a ranged attack in melee range is at disadvantage
                break
            end
        end
    end
    return score
end

---------------------------------------------------------------- helpers over the offer list

local function by_kind(actions, kind)
    local out = {}
    for _, action in ipairs(actions) do
        if action.kind == kind then out[#out + 1] = action end
    end
    return out
end

local function has(actions, kind)
    for _, action in ipairs(actions) do
        if action.kind == kind or (action.kind == "feature" and action.feature == kind) then return action end
    end
    return nil
end

local function moves_of(actions)
    local out = {}
    for _, action in ipairs(actions) do
        if action.kind == "move" then out[#out + 1] = action end
    end
    return out
end

-- A move ending in a fall weighs this many feet more than its walk, so it is taken only when no move
-- on foot does as well.
local FALL_WEIGHT_FT = 100

--- The feet a move spends: its `cost` (climbing and Difficult Terrain included), else 5 ft a square
--- plus the `climb_ft` of each square climbed into; plus FALL_WEIGHT_FT when it ends in a fall.
local function move_feet(move)
    local feet = move.cost
    if feet == nil then
        feet = 0
        for _, square in ipairs(move.path or {}) do feet = feet + SQUARE_FT + (square.climb_ft or 0) end
    end
    return feet + (move.fall_ft and FALL_WEIGHT_FT or 0)
end

--- `actions` without the moves that end in a fall for nothing: a fall is taken only to land beside a
--- standing foe that `me` then attacks (no attack yet this turn), when its dice (3.5 a d6, at most
--- 20d6, SRD p. 181) can't drop `me`.
local function without_rash_falls(me, actions, world, ctx)
    local foes = opposing(me, world)
    local can_attack = not ctx.attacked and #(me.stats.attacks or {}) > 0
    local kept = {}
    for _, action in ipairs(actions) do
        local worth = true
        if action.kind == "move" and action.fall_ft then
            local e = path_end(action)
            local dice = math.min(20, action.fall_ft // 10)
            worth = can_attack and e ~= nil and dice * 3.5 < me.hp
                and (nearest_standing(me, e, foes) or math.huge) <= SQUARE_FT
        end
        if worth then kept[#kept + 1] = action end
    end
    return kept
end

local function has_bonus(actions, kind)
    for _, action in ipairs(actions) do
        if action.kind == kind and action.bonus_action then return action end
    end
    return nil
end

local function is_attack(action)
    return action.kind == "attack" or action.kind == "multiattack" or action.kind == "cast"
        or action.kind == "monster_action"
end

local function best_by_score(list, scorer)
    local best, best_score
    for _, item in ipairs(list) do
        local s = scorer(item)
        if best == nil or s > best_score then best, best_score = item, s end
    end
    return best, best_score
end

local HEAL_KINDS = { medicine = true, healers_kit = true, stabilize = true, administer = true, heal = true }

---------------------------------------------------------------- reaching a foe

local NEIGHBOURS = {
    { 1, 0 }, { -1, 0 }, { 0, 1 }, { 0, -1 }, { 1, 1 }, { 1, -1 }, { -1, 1 }, { -1, -1 },
}

--- Steps (squares) from every square to the nearest of `foes`, around pillars and walls.
--- Returns a table keyed "col,row", or nil when the host has no grid.
local function flood_from(foes)
    if not (host and host.grid and host.grid.size and host.grid.open and host.grid.wall) then return nil end
    local cols, rows = host.grid.size()
    local steps, queue, head = {}, {}, 1
    for _, foe in ipairs(foes) do
        local key = foe.col .. "," .. foe.row
        if steps[key] == nil then
            steps[key] = 0
            queue[#queue + 1] = { foe.col, foe.row }
        end
    end
    while head <= #queue do
        local col, row = queue[head][1], queue[head][2]
        head = head + 1
        local here = steps[col .. "," .. row]
        for _, d in ipairs(NEIGHBOURS) do
            local nc, nr = col + d[1], row + d[2]
            local key = nc .. "," .. nr
            if nc >= 0 and nr >= 0 and nc < cols and nr < rows and steps[key] == nil
                and host.grid.open(nc, nr) and not host.grid.wall(col, row, nc, nr) then
                steps[key] = here + 1
                queue[#queue + 1] = { nc, nr }
            end
        end
    end
    return steps
end

--- Whether the creature can still shoot: a ranged weapon with ammunition left, or a thrown piece.
local function can_shoot(me)
    local left = (me.resources and me.resources.ammunition) or {}
    for _, attack in ipairs(me.stats.attacks or {}) do
        if attack.ranged and not attack.melee then
            if not attack.ammunition or (left[attack.ammunition] or 0) > 0 then return true end
        end
    end
    return false
end

--- A thrower: its best weapon by average damage is a thrown one (javelins, handaxes).
local function thrower_build(me)
    local best, best_avg = nil, -1
    for _, attack in ipairs(me.stats.attacks or {}) do
        local avg = attack.damage_avg or 0
        if avg > best_avg and attack.id ~= "unarmed_strike" then best, best_avg = attack, avg end
    end
    return best ~= nil and best.thrown == true
end

local function loading_weapon(action)
    local ok, weapons = pcall(require, "data.weapons")
    local entry = ok and weapons[tostring(action.weapon)]
    return entry and entry.properties and entry.properties.loading
end

--- Whether the creature's own best attack is a melee one (a melee build), by average damage.
local function melee_build(me)
    local best_melee, best_ranged = 0, 0
    for _, attack in ipairs(me.stats.attacks or {}) do
        local avg = attack.damage_avg or 0
        if attack.melee and avg > best_melee then best_melee = avg end
        if attack.ranged and not attack.melee and avg > best_ranged then best_ranged = avg end
    end
    return best_melee > 0 and best_melee > best_ranged
end

---------------------------------------------------------------- the choice

--- Choose the next action for `id` from `actions`.
--- `world` comes from `read_world()`; `ctx = { attacked = bool, moved = bool }` is the turn so far.
--- Returns an action table; `{ kind = "end_turn" }` when nothing useful is left.
local function choose_action(id, actions, world, ctx)
    ctx = ctx or {}
    local me = world.by_id[id]
    local end_turn = { kind = "end_turn" }
    local function idle(reason)
        return { kind = "end_turn", reason = reason }
    end
    if not me then return idle("not in the battle") end
    actions = without_rash_falls(me, actions, world, ctx)

    -- A reaction offer (opportunity or readied attack): take the best attack, else decline.
    local reaction_attacks, decline = {}, nil
    for _, action in ipairs(actions) do
        if action.reaction then
            local protective = require("styles").REACTIONS[tostring(action.feature or action.spell)]
            if action.kind == "decline" then
                decline = action
            elseif not protective then
                reaction_attacks[#reaction_attacks + 1] = action
            end
        elseif action.kind == "legendary" and world.by_id[cast_target(action)] then
            -- A legendary action between turns: take it like a free attack on a foe.
            reaction_attacks[#reaction_attacks + 1] = action
        end
    end
    if decline then
        local foes = opposing(me, world)
        local styles = require("styles")
        local best, best_score = best_by_score(reaction_attacks, function(a) return score_attack(me, a, world, foes, ctx) end)
        -- A protective reaction (Shield, Counterspell, Uncanny Dodge ...) beats an attack when its style says so.
        for _, action in ipairs(actions) do
            if action.reaction and action.kind ~= "decline" and action ~= best then
                -- The pause that offers the reaction says what is being cast (Counterspell's `against`).
                local offer = action
                local turn = ecs.get_resource("battle.turn")
                for _, pending in ipairs(turn and turn.pending and turn.pending.offers or {}) do
                    if pending.reactor == id and pending.spell == action.spell and pending.against then
                        offer = {}
                        for key, value in pairs(action) do offer[key] = value end
                        offer.against = pending.against
                    end
                end
                local score = styles.react_score({ me = me, world = world, foes = foes, offer = offer, ctx = ctx })
                if score > 0 and (best == nil or score >= 80) then best, best_score = action, score end
            end
        end
        return best or decline
    end

    -- A dying creature rolls its death save.
    local save = has(actions, "death_save")
    if save then return save end
    if me.hp <= 0 then return has(actions, "end_turn") or end_turn end

    local foes = opposing(me, world)
    local live_foes = {}
    for _, foe in ipairs(foes) do if standing(foe) then live_foes[#live_foes + 1] = foe end end
    local adjacent = nearest_standing(me, me, live_foes) ~= nil and nearest_standing(me, me, live_foes) <= SQUARE_FT
    local hurt = me.hp <= me.max / 2
    local near_death = me.hp <= me.max / 4

    -- Prone: stand up first so attacks are not at Disadvantage (unless we intentionally dropped
    -- prone this turn against ranged fire).
    local stand = has(actions, "stand")
    if stand and not ctx.dropped_prone then return stand end

    -- Detach a hostile attached creature (e.g. Stirge) from self or an adjacent ally; never
    -- pull an allied attached creature off an enemy.
    for _, offer in ipairs(by_kind(actions, "detach")) do
        local attached = world.by_id[offer.target]
        if attached and attached.side ~= me.side then return offer end
    end

    -- Shake an adjacent sleeping ally awake (SRD 5.2.1 p. 163).
    local wake = has(actions, "wake")
    if wake then return wake end

    -- Move Hunter's Mark onto the weakest standing foe before attacking (Bonus Action, p. 141).
    do
        local best_mark, best_hp
        for _, offer in ipairs(actions) do
            local foe = offer.kind == "move_mark" and world.by_id[offer.target]
            if foe and foe.side ~= me.side and standing(foe) and (best_hp == nil or foe.hp < best_hp) then
                best_mark, best_hp = offer, foe.hp
            end
        end
        if best_mark then return best_mark end
    end

    if world.warband then
        local move = require("warband").position(me, live_foes, actions, ctx)
        if move then return move end
    end

    -- Spell duelists favour their signature spell. Respect real offers, line of sight,
    -- friendly fire and target scores, then fall back to the normal tactics if blocked.
    if me.stats.duel_spell then
        local casts = {}
        for _, action in ipairs(actions) do
            if action.kind == "cast" and spell_of(action) == me.stats.duel_spell and damaging_cast(action, world, me) then
                casts[#casts + 1] = action
            end
        end
        local best = best_by_score(casts, function(a) return score_attack(me, a, world, foes, ctx) end)
        if best then return best end
    end

    -- Help a dying ally: Healing Word (a bonus action, at range), Cure Wounds, Spare the Dying,
    -- then first aid. Not beside them yet: walk over. Heroes only.
    if me.side == "heroes" then
        local dying
        for _, ally in ipairs(world.list) do
            if ally.side == me.side and down(ally) and (ally.death.stable ~= true) then dying = ally; break end
        end
        if dying then
            local order = { "healing_word", "cure_wounds", "spare_the_dying" }
            for _, wanted in ipairs(order) do
                for _, a in ipairs(actions) do
                    if spell_of(a) == wanted and cast_target(a) == dying.id then return a end
                end
            end
            for _, a in ipairs(actions) do
                if HEAL_KINDS[a.kind] and a.target == dying.id then return a end
            end
            -- Not beside the dying ally yet: walk to the nearest square next to them.
            local closest, closest_cost
            for _, m in ipairs(moves_of(actions)) do
                local e = path_end(m)
                if e and distance_ft(e, dying) <= SQUARE_FT then
                    local cost = move_feet(m)
                    if closest == nil or cost < closest_cost then closest, closest_cost = m, cost end
                end
            end
            if closest and not adjacent then return closest end
        end
        -- A standing ally who is low: Healing Word at range first, Cure Wounds only when very low.
        local low
        for _, ally in ipairs(world.list) do
            if ally.side == me.side and ally.hp > 0 and ally.hp <= ally.max * 0.4 then
                if low == nil or ally.hp / ally.max < low.hp / low.max then low = ally end
            end
        end
        if low then
            for _, a in ipairs(actions) do
                if spell_of(a) == "healing_word" and cast_target(a) == low.id then return a end
            end
            if low.hp <= low.max * 0.35 then
                for _, a in ipairs(actions) do
                    if spell_of(a) == "cure_wounds" and cast_target(a) == low.id
                        and (low.id == me.id or not adjacent) then
                        return a
                    end
                end
            end
        end
    end

    -- Second Wind when hurt.
    local wind = has(actions, "second_wind")
    if wind and hurt then return wind end

    local attacks = {}
    local can_move = #by_kind(actions, "move") > 0
    local dash_offered = has(actions, "dash") ~= nil
    for _, action in ipairs(actions) do
        if (action.kind == "monster_action" or spell_condition(action)) and (action.damage or 0) == 0 then
            if control_score(me, action, world) then attacks[#attacks + 1] = action end
        elseif (action.kind == "cast" or action.kind == "monster_action") and not damaging_cast(action, world, me) then
            -- a heal, buff or area spell that would hit an ally is not an attack
        elseif is_attack(action) then
            -- A melee weapon thrown is a last resort: close in instead while there is movement.
            local thrown_melee = action.mode == "ranged" and find_weapon(me, action).melee and not thrower_build(me)
            -- A ranged shot at disadvantage from afar (long range) is worse than closing in.
            local long_shot = action.mode == "ranged" and action.disadvantage and not adjacent
            -- A melee build closes in and uses its best melee weapon instead of shooting.
            local bow_for_melee = action.mode == "ranged" and not adjacent and melee_build(me) and not thrower_build(me)
            local can_close = can_move or (dash_offered and not ctx.dashed)
            -- A Loading weapon fires once per action: no second shot of an Extra Attack.
            if action.kind == "attack" and ctx.attacked and loading_weapon(action) and not action.light then
                thrown_melee, long_shot = true, true
                can_close = true
            end
            if not ((thrown_melee or long_shot or bow_for_melee) and can_close and not action.reaction) then
                attacks[#attacks + 1] = action
            end
        end
    end

    -- Action Surge: the action is spent after an attack and a foe is still in reach.
    local surge = has(actions, "action_surge")
    if surge and #attacks == 0 and ctx.attacked and #live_foes > 0 then
        local reach = nearest_standing(me, me, live_foes)
        local archer = false
        for _, attack in ipairs(me.stats.attacks or {}) do
            if attack.ranged and not attack.melee then archer = true end
        end
        if reach and (reach <= SQUARE_FT or archer) then return surge end
    end

    local moves = by_kind(actions, "move")
    local disengage = has(actions, "disengage")
    -- Prefer Bonus Action Dash (Nimble Escape / Cunning Action) so the Action stays free to attack.
    local dash = has_bonus(actions, "dash") or has(actions, "dash")

    -- A live spell token (Spiritual Weapon, Arcane Sword, Arcane Hand ...) is commanded every turn
    -- it can be: the weakest foe it reaches (the one it can finish) is struck.
    do
        local best, best_hp
        for _, offer in ipairs(actions) do
            local foe = offer.kind == "cast" and offer.token_command and world.by_id[offer.target]
            if foe and foe.side ~= me.side and foe.hp > 0 and (best == nil or foe.hp < best_hp) then
                best, best_hp = offer, foe.hp
            end
        end
        if best then return best end
    end

    -- A move-only token (Faithful Hound, the Mislead double) is sent where it matters: the hound beside
    -- the nearest foe it is not already touching, the double beside the foe that is closing on the caster.
    do
        local foe
        for _, other in ipairs(live_foes) do
            if foe == nil or distance_ft(me, other) < distance_ft(me, foe) then foe = other end
        end
        for _, offer in ipairs(actions) do
            if foe and offer.kind == "cast" and offer.token_command and offer.point and not offer.target then
                local token_at
                for id, at in pairs(world.tokens) do
                    if id:find(me.id .. "/", 1, true) == 1 then token_at = at end
                end
                local wanted = offer.spell ~= "mislead" or distance_ft(me, foe) <= 20
                if token_at and wanted and distance_ft(token_at, foe) > SQUARE_FT
                    and distance_ft(offer.point, foe) <= SQUARE_FT then
                    return offer
                end
            end
        end
    end

    -- Surrounded and badly hurt: Dodge (attacks against it have Disadvantage) before anything else.
    local dodge = has(actions, "dodge")
    if dodge and not ctx.attacked and me.hp <= me.max * 0.35 then
        local beside = 0
        for _, foe in ipairs(live_foes) do if distance_ft(me, foe) <= SQUARE_FT then beside = beside + 1 end end
        if beside >= 2 then return dodge end
    end

    -- Grappled ranged/caster or near-death combatant attempts to Escape the grapple (p. 182).
    local escape = has(actions, "escape")
    if escape and not ctx.attacked and (is_ranged_foe_early(me) or near_death or #attacks == 0) then
        return escape
    end

    -- A weak or disadvantaged attacker Helps an ally who is fighting the same foe (p. 183).
    if not ctx.attacked then
        local mine = 0
        local all_disadv = #attacks > 0
        for _, a in ipairs(attacks) do
            mine = math.max(mine, average_damage(first(a.damage_avg, find_weapon(me, a).damage_avg, a.damage)))
            if not a.disadvantage then all_disadv = false end
        end
        if mine < 6 or all_disadv then
            for _, offer in ipairs(by_kind(actions, "help")) do
                local foe = world.by_id[offer.target]
                for _, ally in ipairs(world.list) do
                    if foe and ally.side == me.side and ally.id ~= me.id and ally.hp > 0
                        and distance_ft(ally, foe) <= SQUARE_FT then
                        for _, shot in ipairs(ally.stats.attacks or {}) do
                            if (shot.damage_avg or 0) >= 6 then return offer end
                        end
                    end
                end
            end
        end
    end

    -- A strong martial fighter uses Shove Prone (SRD 5.2.1 p. 190) against a high-AC standing foe
    -- (AC >= 18) or when attacks are disadvantaged (unless it already wields a Topple/Vex weapon),
    -- or Shove Push to peel a foe off a squishy/hurt ally.
    if not ctx.shoved and not ctx.attacked and (me.stats.abilities and (me.stats.abilities.str or 10) >= 14) and melee_build(me) then
        local has_mastery_setup = false
        local all_disadv = #attacks > 0
        for _, a in ipairs(attacks) do
            local m = find_weapon(me, a).mastery
            if m == "topple" or m == "vex" then has_mastery_setup = true end
            if not a.disadvantage then all_disadv = false end
        end
        local extra = (me.stats.attacks_per_action or 1) >= 2
        for _, offer in ipairs(by_kind(actions, "shove")) do
            local foe = world.by_id[offer.target]
            if foe and standing(foe) then
                if offer.shove == "prone" and not foe.conditions.prone and not has_mastery_setup
                    and ((foe.ac or 10) >= 18 or all_disadv or #attacks == 0) then
                    local ally_beside = false
                    for _, ally in ipairs(world.list) do
                        if ally.side == me.side and ally.id ~= me.id and standing(ally)
                            and distance_ft(ally, foe) <= SQUARE_FT then
                            ally_beside = true
                            break
                        end
                    end
                    if extra or ally_beside then return offer end
                elseif offer.shove == "push" then
                    for _, ally in ipairs(world.list) do
                        if ally.side == me.side and ally.id ~= me.id and standing(ally)
                            and (is_ranged_foe_early(ally) or ally.hp <= ally.max * 0.4)
                            and distance_ft(ally, foe) <= SQUARE_FT then
                            return offer
                        end
                    end
                end
            end
        end
    end

    -- A strong creature grapples a caster or an archer beside it, so it cannot get away.
    if not ctx.attacked and (me.stats.abilities and (me.stats.abilities.str or 10) >= 16) then
        for _, offer in ipairs(by_kind(actions, "grapple")) do
            local foe = world.by_id[offer.target]
            if foe and not foe.conditions.grappled and is_ranged_foe_early(foe) then return offer end
        end
    end

    -- If grappling a foe and no attack remains, drag them (half speed, p. 182) toward melee allies.
    if not ctx.dragged and (ctx.attacked or #attacks == 0) then
        local best_drag, best_drag_score
        for _, m in ipairs(moves) do
            if m.drag and #m.drag > 0 and (m.fall_ft or 0) == 0 then
                local e = path_end(m)
                if e then
                    local score = 0
                    for _, ally in ipairs(world.list) do
                        if ally.side == me.side and ally.id ~= me.id and standing(ally) then
                            local d = distance_ft(e, ally)
                            if melee_build(ally) then score = score - d else score = score + d end
                        end
                    end
                    if best_drag == nil or score > best_drag_score then
                        best_drag, best_drag_score = m, score
                    end
                end
            end
        end
        if best_drag then return best_drag end
    end

    -- A badly hurt melee fighter beside a foe leaves it with Disengage, then runs.
    if adjacent and near_death and #live_foes > 0 and #moves > 0 then
        local leave = has_bonus(actions, "disengage") or disengage
        if leave and not ctx.disengaged then return leave end
        if ctx.disengaged then
            local far = best_by_score(moves, function(m)
                local e = path_end(m)
                return e and (nearest_standing(me, e, live_foes) or 0) * 100 - move_feet(m) or -1
            end)
            if far then return far end
        end
    end

    -- Ranged attackers in melee range prefer the free-of-opportunity step away (bonus Disengage).
    if adjacent and #moves > 0 and #attacks > 0 then
        local ranged_only = true
        for _, attack in ipairs(attacks) do
            if not is_ranged(attack, find_weapon(me, attack)) then ranged_only = false end
        end
        local bonus_leave = has_bonus(actions, "disengage")
        if ranged_only and bonus_leave and not ctx.disengaged then
            return bonus_leave
        end
        -- No Disengage: a plain step back beats shooting at Disadvantage in melee range.
        if ranged_only and not bonus_leave and not ctx.disengaged and not ctx.moved and not me.stats.spellcasting then
            local all_hampered = true
            for _, attack in ipairs(attacks) do if not attack.disadvantage then all_hampered = false end end
            if all_hampered then
                local step, step_d
                for _, m in ipairs(moves) do
                    local e = path_end(m)
                    local d = e and nearest_standing(me, e, live_foes)
                    if d and d > SQUARE_FT and d <= 60 and (step == nil or d < step_d) then step, step_d = m, d end
                end
                if step then return step end
            end
        end
        if ranged_only and ctx.disengaged then
            local away = best_by_score(moves, function(m)
                local e = path_end(m)
                if not e then return -1 end
                local d = nearest_standing(me, e, live_foes) or 0
                return d > SQUARE_FT and d * 100 - move_feet(m) or -1
            end)
            if away and path_end(away) then
                local d = nearest_standing(me, path_end(away), live_foes) or 0
                if d > SQUARE_FT then return away end
            end
        end
    end

    -- Bonus Action Hide (Cunning Action / Nimble Escape) when not adjacent and not already hidden.
    local hide = has_bonus(actions, "hide")
    if hide and not ctx.hid and not adjacent and not me.conditions.hidden then
        return hide
    end

    -- Class and monster features (Rage, Cunning Action, Flurry, Smite, Spirit Guardians ...).
    do
        local styles = require("styles")
        local allies = {}
        for _, other in ipairs(world.list) do
            if other.side == me.side and other.id ~= me.id and other.hp > 0 then allies[#allies + 1] = other end
        end
        local count = 0
        for _, foe in ipairs(live_foes) do if distance_ft(me, foe) <= SQUARE_FT then count = count + 1 end end
        local base = {
            me = me, world = world, foes = live_foes, allies = allies, ctx = ctx, adjacent = count,
            nearest = nearest_standing(me, me, live_foes), hp_frac = me.hp / math.max(me.max, 1), hurt = hurt,
            surrounded = count >= 2,
        }
        local pick, pick_score
        for _, action in ipairs(actions) do
            if (action.kind == "feature" or (action.kind == "cast" and (action.spell == "spirit_guardians" or action.spell == "divine_smite" or is_token_spell(action))))
                and not (ctx.used and ctx.used[(action.feature or action.spell) .. ":" .. tostring(action.option)]) then
                base.offer = action
                local score = styles.score(base)
                if score >= 50 and (pick == nil or score > pick_score) then pick, pick_score = action, score end
            end
        end
        if pick then return pick end
    end

    -- A caster leaves a foe's reach only with Disengage (a bonus one, or the action when badly
    -- hurt), never by a plain step that gives an opportunity attack.
    if adjacent and me.stats.spellcasting and #moves > 0 and not ctx.left_reach and not ctx.attacked then
        local bonus_leave = has_bonus(actions, "disengage")
        local leave = bonus_leave or (hurt and disengage)
        if leave and not ctx.disengaged then return leave end
        if ctx.disengaged then
            local retreat, retreat_d, retreat_cost
            for _, m in ipairs(moves) do
                local e = path_end(m)
                local d = e and nearest_standing(me, e, live_foes)
                if d and d > SQUARE_FT then
                    local cost = move_feet(m)
                    if retreat == nil or d < retreat_d or (d == retreat_d and cost < retreat_cost) then
                        retreat, retreat_d, retreat_cost = m, d, cost
                    end
                end
            end
            if retreat then return retreat end
        end
    end

    -- Positioning: cover when hurt against ranged foes, a clear line of fire for a ranged attacker,
    -- and never in a line with allies in front of a foe caster's Lightning Bolt.
    if not adjacent and #moves > 0 and not ctx.moved and not ctx.left_reach and #live_foes > 0 then
        local pick = M.reposition(me, moves, world, live_foes, hurt, #attacks > 0)
        if pick then return pick end
    end

    -- After a cast, a duelist may have repositioned for cover above. Spending the action
    -- does not mean the target was out of range. Do not rush it with the leftover movement.
    if me.resources.action == 0 and (me.stats.duel_spell
        or world.warband and #attacks == 0 and require("warband").skirmisher(me)) then return end_turn end

    -- Attack: the best-scored legal attack.
    if #attacks > 0 then
        local best = best_by_score(attacks, function(a) return score_attack(me, a, world, foes, ctx) end)
        return best
    end

    -- Beside a living foe, a melee creature stays where it is. It never walks out of reach.
    if adjacent then
        return idle("beside a foe with no attack left; stays in place")
    end

    -- Out of reach and out of movement: a melee build dashes to get more, then closes in.
    if #moves == 0 and dash and not ctx.dashed and not adjacent and #live_foes > 0 and (melee_build(me) or not can_shoot(me)) then
        return dash
    end

    -- Out of reach of a melee foe that will reach us this turn: Ready an attack for when it arrives
    -- (the first blow is ours) instead of walking into its reach.
    if not adjacent and not ctx.readied and #live_foes > 0 then
        local ready = has(actions, "ready")
        local near, near_ft
        for _, foe in ipairs(live_foes) do
            local d = distance_ft(me, foe)
            if near == nil or d < near_ft then near, near_ft = foe, d end
        end
        if ready and near and not is_ranged_foe_early(near) and near_ft > (me.stats.speed or 30) + SQUARE_FT
            and near_ft <= (near.stats.speed or 30) + SQUARE_FT and melee_build(me) then
            return ready
        end
    end

    -- Out of reach: move toward the nearest foe by the way around pillars and walls (Dash if far).
    if #moves > 0 and #live_foes > 0 and not ctx.left_reach then
        local archer = (can_shoot(me) and not melee_build(me)) or me.stats.spellcasting ~= nil
        local steps = flood_from(live_foes)
        local function metric(square)
            local cheb = nearest_standing(me, square, live_foes)
            local flooded = steps and steps[square.col .. "," .. square.row]
            return flooded and flooded * SQUARE_FT or cheb
        end
        local here = metric(me)
        local best_move, best_d = nil, here
        for _, m in ipairs(moves) do
            local e = path_end(m)
            if e then
                local d = metric(e)
                local cheb = nearest_standing(me, e, live_foes)
                -- An archer never ends a move beside a foe.
                local ok = d ~= nil and (not archer or cheb > SQUARE_FT)
                if ok and (best_move == nil
                    or d < best_d
                    or (d == best_d and move_feet(m) < move_feet(best_move))) then
                    best_move, best_d = m, d
                end
            end
        end
        if best_move and best_d < here then
            -- Out of reach this turn and the action is free: Dash first.
            if dash and not ctx.dashed and best_d > SQUARE_FT and best_d > (me.stats.speed or 30) / 2 then
                return dash
            end
            return best_move
        end
        if dash and not ctx.dashed and not ctx.moved then return dash end
        if ctx.dashed and not ctx.moved then
            -- Dashed but no square is nearer: nothing more to do.
            return idle("no square is nearer to any foe")
        end
    end

    -- Search for a hidden enemy when no visible attack is available (SRD 5.2.1 p. 187).
    local search = has(actions, "search")
    if search and not ctx.attacked then
        return search
    end

    -- Standard Action Hide when out of reach and hidden cover is available (p. 183).
    local action_hide = has(actions, "hide")
    if action_hide and not action_hide.bonus_action and not ctx.hid and not adjacent and not me.conditions.hidden
        and (me.stats.abilities and (me.stats.abilities.dex or 10) >= 14) then
        return action_hide
    end

    if has(actions, "dodge") and #live_foes > 0 and not ctx.attacked then
        return has(actions, "dodge")
    end

    -- Badly hurt and exposed to ranged foes with no melee foe nearby: drop prone for free
    -- (SRD 5.2.1 p. 14, Being Prone) so incoming ranged attacks have Disadvantage.
    local drop_prone = has(actions, "drop_prone")
    if drop_prone and not adjacent and not ctx.dropped_prone and me.hp <= me.max * 0.35 then
        for _, foe in ipairs(live_foes) do
            if is_ranged_foe_early(foe) then return drop_prone end
        end
    end
    if #live_foes == 0 then return idle("no standing foe") end
    if #moves == 0 then return idle("no move is possible (speed 0, boxed in or no movement left)") end
    return idle("nothing useful left")
end

-- Eye and body heights of a medium figure, metres above its floor (rules/grid.lua eye_m, body_m).
local EYE_M, BODY_M = 1.35, 0.9
local COVER_RANK = { none = 0, half = 1, three_quarters = 2, total = 3 }

local function cover_rank(from, to)
    if not (host and host.grid and host.grid.cover) then return 0 end
    -- The 3D query (eyes of a medium figure to the middle of its body) sees walls and ledges.
    if host.grid.cover3d then
        return COVER_RANK[host.grid.cover3d(from.col, from.row, EYE_M, to.col, to.row, BODY_M)] or 0
    end
    return COVER_RANK[host.grid.cover(from.col, from.row, to.col, to.row)] or 0
end

local function is_ranged_foe(foe)
    if foe.stats.spellcasting then return true end
    for _, attack in ipairs(foe.stats.attacks or {}) do
        if attack.ranged and not attack.melee then return true end
    end
    return false
end

--- How many allies stand on the line between a foe caster and `square` (a Lightning Bolt hits all).
local function line_exposure(square, me, world, foes)
    local hits = 0
    for _, foe in ipairs(foes) do
        if foe.stats.spellcasting then
            local dc, dr = square.col - foe.col, square.row - foe.row
            if dc == 0 or dr == 0 or math.abs(dc) == math.abs(dr) then
                local steps = math.max(math.abs(dc), math.abs(dr))
                local sc, sr = (dc > 0 and 1) or (dc < 0 and -1) or 0, (dr > 0 and 1) or (dr < 0 and -1) or 0
                for _, ally in ipairs(world.list) do
                    if ally.side == me.side and ally.id ~= me.id and ally.hp > 0 then
                        for step = 1, steps - 1 do
                            if ally.col == foe.col + sc * step and ally.row == foe.row + sr * step then
                                hits = hits + 1
                            end
                        end
                    end
                end
            end
        end
    end
    return hits
end

--- A better square to stand on from `moves`, or nil. Lower score is better:
---   hurt: cover from ranged foes (a wall or an ally between); a healthy ranged attacker: no cover
---   on the nearest foe and a clear line; everyone: out of a foe caster's Lightning Bolt line.
function M.reposition(me, moves, world, foes, hurt, has_attack)
    local ranged_foes = {}
    for _, foe in ipairs(foes) do if is_ranged_foe(foe) then ranged_foes[#ranged_foes + 1] = foe end end
    local shooter = me.stats.spellcasting ~= nil
    for _, attack in ipairs(me.stats.attacks or {}) do
        if attack.ranged and not attack.melee then shooter = true end
    end
    local function score(square)
        local total = 0
        if hurt then
            for _, foe in ipairs(ranged_foes) do total = total - 10 * cover_rank(foe, square) end
        elseif shooter and has_attack then
            local near, near_d
            for _, foe in ipairs(foes) do
                local d = distance_ft(square, foe)
                if near == nil or d < near_d then near, near_d = foe, d end
            end
            if near then
                local rank = cover_rank(square, near)
                total = total + (rank >= 3 and 100 or 8 * rank)
            end
        end
        total = total + 15 * line_exposure(square, me, world, foes)
        for _, foe in ipairs(foes) do
            if distance_ft(square, foe) <= SQUARE_FT then total = total + 100 end
        end
        return total
    end
    local current = score(me)
    local best, best_score
    for _, m in ipairs(moves) do
        local e = path_end(m)
        if e then
            local s = score(e)
            if best == nil or s < best_score or (s == best_score and move_feet(m) < move_feet(best)) then
                best, best_score = m, s
            end
        end
    end
    if best and best_score <= current - 4 then return best end
    return nil
end

--- Whether `id` stands beside a living foe in `world`.
function M.beside_foe(id, world)
    local me = world.by_id[id]
    if not me then return false end
    for _, foe in ipairs(opposing(me, world)) do
        if standing(foe) and distance_ft(me, foe) <= SQUARE_FT then return true end
    end
    return false
end

--- Convenience: read the world and the rules' offers, then choose.
function M.next_action(id, ctx)
    local rules = require("rules")
    return M.choose(id, rules.legal_actions(id), M.read_world(), ctx)
end

---------------------------------------------------------------- Metamagic and Sculpt Spells

local function sorcery_points(me)
    local uses = me.resources and me.resources.uses
    return uses and uses.font_of_magic and uses.font_of_magic.left or 0
end

local function cha_modifier(me)
    local cha = me.stats.abilities and me.stats.abilities.cha or 10
    return math.floor((cha - 10) / 2)
end

--- Fill in the Metamagic and Sculpt Spells fields of a chosen cast (the rules read them from the
--- action; the offers do not carry them). One Metamagic option per spell, best first: Careful
--- (allies in the area), Heightened (a dangerous foe's save), Twinned (a second foe), Quickened
--- (a levelled spell with a cantrip left for the Action).
local function decorate_cast(me, pick, actions, world)
    local data = spell_data(pick)
    local points = sorcery_points(me)
    local allies = (pick.affects or pick).allies or {}
    -- Sculpt Spells: an Evocation wizard keeps allies out of the damage.
    if feature_on(me, "sculpt_spells") and data.school == "evocation" and #allies > 0
        and #allies <= 1 + (data.level or 0) then
        pick.sculpt = allies
        return pick
    end
    if points <= 0 then return pick end
    if feature_on(me, "careful_spell") and data.save and #allies > 0 and #allies <= math.max(1, cha_modifier(me)) then
        pick.metamagic, pick.careful_targets = { "careful_spell" }, allies
        return pick
    end
    local target = world.by_id[cast_target(pick)]
    if feature_on(me, "heightened_spell") and points >= 2 and data.save and target and target.side ~= me.side
        and target.max >= 30 and target.hp >= target.max * 0.5 then
        pick.metamagic, pick.heightened_target = { "heightened_spell" }, target.id
        return pick
    end
    if feature_on(me, "twinned_spell") and data.upcast and data.upcast.targets and target and target.side ~= me.side
        and not pick.point and not pick.toward then
        for _, other in ipairs(world.list) do
            if other.side ~= me.side and other.id ~= target.id and standing(other) and distance_ft(me, other) <= (data.range or 0) then
                pick.metamagic, pick.targets = { "twinned_spell" }, { target.id, other.id }
                return pick
            end
        end
    end
    local turn = me.resources and me.resources.turn or {}
    if feature_on(me, "quickened_spell") and points >= 2 and (pick.level or 0) >= 1 and data.cast == "action"
        and not turn.leveled_cast and not turn.quickened and (me.resources.bonus_action or 0) > 0 then
        for _, action in ipairs(actions) do
            if action.kind == "cast" and (action.level or 0) == 0 and damaging_cast(action, world, me) then
                pick.metamagic = { "quickened_spell" }
                return pick
            end
        end
    end
    return pick
end

function M.choose(id, actions, world, ctx)
    -- A hero played from a phone takes its player's checked choice as it is (scripts/hand.lua).
    local chosen = require("hand").take(id, actions)
    if chosen then return chosen end
    local pick = choose_action(id, actions, world, ctx)
    local me = world.by_id[id]
    if me and pick and pick.kind == "cast" and not pick.reaction then
        pick = decorate_cast(me, pick, actions, world)
    elseif me and pick and pick.feature == "lay_on_hands" and pick.amount == nil and not pick.cure then
        -- A raw offer only names the patient. Spend the bonus action on
        -- healing without changing the offered choices or an explicit cure.
        local target = world.by_id[pick.target]
        local pool = me.resources.uses and me.resources.uses.lay_on_hands
        if target and pool and pool.left > 0 and target.hp < target.max then
            pick = require("rules.util").copy(pick)
            pick.amount = math.min(pool.left, target.max - target.hp)
        end
    end
    return pick
end

return M

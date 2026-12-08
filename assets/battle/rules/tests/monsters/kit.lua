-- The monster tests' setup (not a test file). The helpers every band test file uses:
--   MK.check_band(band)        -> list of data problems (empty when the band is sound);
--   MK.attack_tests(band)      registers one test per attack: it hits for the listed damage;
--   MK.fight(kind, opts)       a battle: the monster "m" at (5, 5) beside a hero "hero" at (4, 5)
--                              (or `hero_at`), every die rigged with H.rig by the caller;
--   MK.lows(d20)               every d20 shows `d20`, every other die 1.

local H = require("rules.tests.helper")
local util = require("rules.util")
local state = require("rules.state")

local MK = {}

local SIZES = { tiny = true, small = true, medium = true, large = true, huge = true, gargantuan = true }
local TYPES = { aberration = true, beast = true, celestial = true, construct = true, dragon = true, elemental = true,
    fey = true, fiend = true, giant = true, humanoid = true, monstrosity = true, ooze = true, plant = true,
    undead = true }
local DAMAGE = { acid = true, bludgeoning = true, cold = true, fire = true, force = true, lightning = true,
    necrotic = true, piercing = true, poison = true, psychic = true, radiant = true, slashing = true, thunder = true }
local ABILITIES = { str = true, dex = true, con = true, int = true, wis = true, cha = true }

-- The average of "XdY+Z" (rounded down), or nil.
local function average(text)
    local count, sides, sign, bonus = text:match("^(%d+)d(%d+)([+-]?)(%d*)$")
    if not count then return nil end
    local value = tonumber(count) * (tonumber(sides) + 1) // 2
    if bonus ~= "" then value = value + (sign == "-" and -1 or 1) * tonumber(bonus) end
    return value
end

local function check_part(bad, where, part)
    if type(part.dice) ~= "table" or math.type(part.dice[1]) ~= "integer" then bad(where, "dice") end
    if not DAMAGE[part.type] then bad(where, "damage type " .. tostring(part.type)) end
    if part.requires ~= nil and part.requires ~= "advantage" then bad(where, "requires " .. tostring(part.requires)) end
end

--- The problems of one band file (each "id: what"), sorted.
function MK.check_band(band)
    local problems = {}
    local function bad(id, what) problems[#problems + 1] = id .. ": " .. what end
    local weapons = require("data.weapons")
    for id, m in pairs(require("data.monsters." .. band)) do
        for _, field in ipairs({ "name", "page", "size", "creature_type", "ac", "hp", "hit_dice", "speed",
            "initiative", "abilities", "saves", "cr", "xp", "attacks" }) do
            if m[field] == nil then bad(id, "no " .. field) end
        end
        if not SIZES[m.size] then bad(id, "size " .. tostring(m.size)) end
        if not TYPES[m.creature_type] then bad(id, "creature type " .. tostring(m.creature_type)) end
        if m.hit_dice and average(m.hit_dice) ~= m.hp then
            bad(id, "hp is not the average of " .. tostring(m.hit_dice))
        end
        local ok, pb = pcall(util.proficiency_for_cr, m.cr)
        if not ok then bad(id, "cr " .. tostring(m.cr)) pb = 2 end
        for ability in pairs(ABILITIES) do
            local mod = util.modifier((m.abilities or {})[ability] or 10)
            local save = (m.saves or {})[ability]
            if save ~= mod and save ~= mod + pb then
                bad(id, ability .. " save is neither the modifier nor modifier + PB")
            end
        end
        for skill, bonus in pairs(m.skills or {}) do
            local ability = require("rules.stats").SKILL_ABILITY[skill]
            if not ability then bad(id, "skill " .. skill) end
            if ability and bonus < util.modifier(m.abilities[ability]) then
                bad(id, "skill " .. skill .. " below modifier")
            end
        end
        for _, list in pairs(m.defenses or {}) do
            for _, entry in ipairs(list) do
                if type(entry) ~= "string" then bad(id, "defense entry") end
            end
        end
        local ids = {}
        for index, attack in ipairs(m.attacks or {}) do
            local where = id .. "." .. tostring(attack.id or index)
            if type(attack.id) ~= "string" then bad(where, "no id") else ids[attack.id] = true end
            if attack.weapon and not weapons[attack.weapon] then bad(where, "weapon " .. attack.weapon) end
            if attack.save then
                if not ABILITIES[attack.save.ability] or math.type(attack.save.dc) ~= "integer" then
                    bad(where, "save")
                end
            else
                if math.type(attack.to_hit) ~= "integer" then bad(where, "to_hit") end
                if not attack.melee and not attack.ranged then bad(where, "melee or ranged") end
                if attack.melee and math.type(attack.reach) ~= "integer" then bad(where, "reach") end
                if attack.ranged and type(attack.range) ~= "table" then bad(where, "range") end
            end
            if type(attack.damage) ~= "table" then bad(where, "damage list") end
            for _, part in ipairs(attack.damage or {}) do check_part(bad, where, part) end
        end
        local traits = m.traits or {}
        for _, trait in ipairs({ "death_burst", "fire_aura", "corrosive_form" }) do
            local params = traits[trait]
            if trait == "corrosive_form" and params == true then params = nil end
            if params ~= nil then
                if type(params) ~= "table" or type(params.damage) ~= "table" then
                    bad(id, trait .. " needs { damage = { parts } } (rules/features/monsters.lua)")
                else
                    for _, part in ipairs(params.damage) do check_part(bad, id .. "." .. trait, part) end
                end
                if trait ~= "corrosive_form" and (type(params) ~= "table" or type(params.area) ~= "table"
                    or params.area.shape ~= "emanation" or math.type(params.area.size) ~= "integer") then
                    bad(id, trait .. " needs area = { shape = \"emanation\", size = ft, origin = \"self\" }")
                end
            end
        end
        if traits.parry ~= nil and (type(traits.parry) ~= "table" or math.type(traits.parry.ac_bonus) ~= "integer") then
            bad(id, "parry needs { ac_bonus = n }")
        end
        if (m.reactions or {}).parry ~= nil then bad(id, "parry goes in traits, not reactions") end
        if m.multiattack then
            if math.type(m.multiattack.count) ~= "integer" then bad(id, "multiattack count") end
            for _, attack_id in ipairs(m.multiattack.attacks or {}) do
                if not ids[attack_id] then bad(id, "multiattack names " .. attack_id) end
            end
        end
    end
    table.sort(problems)
    return problems
end

--- A battle with monster `kind` as "m" at (5, 5) and a level 3 fighter "hero" at opts.hero_at
--- (default (4, 5)), the hero given AC opts.hero_ac (default its own) and 500 Hit Points.
function MK.fight(kind, opts)
    opts = opts or {}
    local at = opts.hero_at or { 4, 5 }
    H.start({ heroes = { { id = "hero", col = at[1], row = at[2] } },
        monsters = { { id = "m", kind = kind, col = 5, row = 5 } } })
    H.patch("hero", "health", { hp = 500, max = 500 })
    if opts.hero_ac then
        local view = H.view("hero")
        view.stats.ac = opts.hero_ac
        state.put(view, "stats")
    end
    H.activate("m")
end

--- Every die shows its lowest face (1) except the d20s, which show `d20`, until the next rig.
local function lows(d20)
    local function faces(count, sides)
        local out = {}
        for i = 1, count do out[i] = sides == 20 and d20 or 1 end
        return out
    end
    host.roll = faces
    local answers, serial = {}, 0
    host.request_draw = function(_, _, spec)
        serial = serial + 1
        answers[serial] = faces(spec.count, spec.sides)
        return serial
    end
    host.draw_result = function(id) return answers[id] end
end

MK.lows = lows

-- The damage an attack deals to `target` with every die at 1 (Advantage-only parts left out;
-- the target's Resistances and Immunities apply).
local function expected(attack, target)
    local damage = require("rules.damage")
    local total = 0
    for _, part in ipairs(attack.damage) do
        if part.requires == nil then
            total = total + damage.defended(target, part.type, math.max(0, (part.dice[1] or 0) + (part.bonus or 0)))
        end
    end
    return total
end

--- One test per attack of every stat block in `band`: an attack roll of 19 hits AC 5 (a save
--- action: the hero rolls 1 and fails) and deals the listed damage with every damage die at 1.
--- An attack with a `charge`, `hit_save` or other conditional part checks only its base parts.
function MK.attack_tests(band)
    local ids = {}
    for id in pairs(require("data.monsters." .. band)) do ids[#ids + 1] = id end
    table.sort(ids)
    for _, id in ipairs(ids) do
        local m = require("data.monsters." .. band)[id]
        for _, attack in ipairs(m.attacks) do
            H.test(id .. ": " .. attack.id .. " deals its listed damage", function()
                local width = util.SIZE_SQUARES[m.size] or 1
                local ranged_only = not attack.save and not attack.melee
                MK.fight(id, { hero_at = { 5 + width + (ranged_only and 2 or 0), 5 }, hero_ac = 5 })
                lows(attack.save and 1 or 19)
                local mode = attack.save and nil or (attack.melee and "melee" or "ranged")
                local ok, events = require("rules").apply("m", { kind = "attack", attack = attack.id, target = "hero",
                    mode = mode })
                t.ok(ok, tostring(events))
                local dealt = H.named(events, "damage")
                t.ok(#dealt >= 1, "a damage event")
                t.eq(dealt[1].total, expected(attack, H.view("hero")))
            end)
        end
    end
end

return MK

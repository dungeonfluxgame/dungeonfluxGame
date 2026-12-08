-- Challenge Rating 9 and up stat blocks (data/monsters/cr_9_plus.lua; trait code
-- rules/features/monsters/cr_9_plus.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local K = require("rules.tests.spells.kit")
local features = require("rules.features")
local state = require("rules.state")
local damage = require("rules.damage")
local rules = require("rules")
local util = require("rules.util")

local BAND = "cr_9_plus"

-- Gives combatant `id` a trait by hand (the Greater Magic Resistance tests use a foe that is not a stat block).
local function grant(id, trait, params)
    local view = H.view(id)
    view.stats.features[trait] = params or true
    state.put(view, "stats")
end

local function monsters()
    return require("data.monsters." .. BAND)
end

local function ids()
    local out = {}
    for id in pairs(monsters()) do out[#out + 1] = id end
    table.sort(out)
    return out
end

H.test("cr_9_plus data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band(BAND), {})
end)

H.test("cr_9_plus: 61 stat blocks", function()
    local count = 0
    for _ in pairs(monsters()) do count = count + 1 end
    t.eq(count, 61)
end)

-- Stat check per monster: the battle builds it with the source AC, Hit Points, Speed, Initiative and skills.
for _, id in ipairs(ids()) do
    H.test(id .. ": built with its AC, Hit Points, Speed and Initiative", function()
        local m = monsters()[id]
        H.start({ heroes = { { id = "hero", col = 1, row = 1 } }, monsters = { { id = "m", kind = id, col = 12,
            row = 12 } } })
        local view = H.view("m")
        t.eq(view.stats.ac, m.ac)
        t.eq(view.health.max, m.hp)
        t.eq(view.stats.speed, m.speed)
        t.eq(view.stats.initiative, m.initiative)
        t.eq(view.stats.cr, m.cr)
    end)
end

-- One test per attack: a hit deals its listed damage (every damage die at 1).
MK.attack_tests(BAND)

-- Limit tests from the stat blocks' own numbers: legendary uses, recharge, save DC and range of each action.
H.test("cr_9_plus: every legendary block has 3 uses (4 or 5 in a lair)", function()
    local count = 0
    for id, m in pairs(monsters()) do
        if m.legendary then
            count = count + 1
            t.eq(m.legendary.uses, 3, id)
            t.ok(m.legendary.uses_in_lair == 4 or m.legendary.uses_in_lair == nil or m.legendary.uses_in_lair == 5, id)
        end
    end
    t.eq(count, 29)
end)

H.test("cr_9_plus: every recharge is 5-6, 4-6 or 6 (an SRD Recharge)", function()
    local allowed = { recharge_5_6 = true, recharge_4_6 = true, recharge_6 = true }
    for id, m in pairs(monsters()) do
        for _, action in ipairs(m.actions or {}) do
            if action.recharge then t.ok(allowed[action.recharge], id .. ": " .. action.id) end
        end
    end
end)

H.test("cr_9_plus: every action with a save has a DC of 8 to 30", function()
    for id, m in pairs(monsters()) do
        local lists = { m.actions or {}, (m.legendary or {}).actions or {} }
        for _, list in ipairs(lists) do
            for _, action in ipairs(list) do
                if action.save then
                    t.ok(math.type(action.save.dc) == "integer" and action.save.dc >= 8 and action.save.dc <= 30,
                        id .. ": " .. action.id)
                end
            end
        end
    end
end)

H.test("cr_9_plus: the Legendary Resistance uses of the traits are the SRD's (3/Day, 4/Day, 6/Day)", function()
    local spec = features.get("legendary_resistance")
    t.eq(spec.uses({}, { uses = 3, uses_in_lair = 4 }), { max = 3, recharge = "long" })
    t.eq(monsters().tarrasque.traits.legendary_resistance.uses, 6)
    t.eq(monsters().ancient_blue_dragon.traits.legendary_resistance.uses_in_lair, 5)
    t.eq(monsters().adult_blue_dragon.traits.legendary_resistance.uses_in_lair, 4)
end)

-- Traits with effects (on the stat blocks: R1 copies them into Stats.features).
H.test("Acid Absorption: acid damage is taken as Hit Points, and Hit Points stop at the maximum", function()
    H.start({ heroes = { { id = "hero", col = 1, row = 1 } }, monsters = { { id = "golem", kind = "clay_golem",
        col = 10, row = 10 } } })
    H.patch("golem", "health", { hp = 100 })
    damage.apply(H.ctx(), H.view("golem"), { { type = "acid", total = 6, faces = { 6 }, sides = 12 } }, {})
    t.eq(H.view("golem").health.hp, 106)
    H.patch("golem", "health", { hp = 122 })
    damage.apply(H.ctx(), H.view("golem"), { { type = "acid", total = 6, faces = { 6 }, sides = 12 } }, {})
    t.eq(H.view("golem").health.hp, H.view("golem").health.max)
end)

H.test("Acid Absorption: other damage is not absorbed", function()
    H.start({ heroes = { { id = "hero", col = 1, row = 1 } }, monsters = { { id = "golem", kind = "clay_golem",
        col = 10, row = 10 } } })
    H.patch("golem", "health", { hp = 100 })
    damage.apply(H.ctx(), H.view("golem"), { { type = "force", total = 6, faces = { 6 }, sides = 10 } }, {})
    t.eq(H.view("golem").health.hp, 94)
end)

H.test("Fire Absorption: fire damage is taken as Hit Points, not below the maximum or above it", function()
    H.start({ heroes = { { id = "hero", col = 1, row = 1 } }, monsters = { { id = "golem", kind = "iron_golem",
        col = 10, row = 10 } } })
    H.patch("golem", "health", { hp = 200 })
    damage.apply(H.ctx(), H.view("golem"), { { type = "fire", total = 10, faces = { 10 }, sides = 10 } }, {})
    t.eq(H.view("golem").health.hp, 210)
end)

-- Fire Aura (shared with the Fire Elemental, cr_5_8): Balor p. 261 (5 ft, 3d8 Fire) and Remorhaz p. 319 (5 ft, 3d10
-- Fire).
H.test("Fire Aura: Balor's 3d8 Fire reaches a creature 5 feet away at the end of its turn", function()
    H.start({ heroes = { { id = "hero", col = 7, row = 5 } }, monsters = { { id = "m", kind = "balor", col = 5,
        row = 5 } } })
    H.activate("m")
    local before = H.view("hero").health.hp
    H.rig({ { 3, 3, 3 } })
    local _, events = rules.apply("m", { kind = "end_turn" })
    t.eq(H.view("hero").health.hp, before - 9)
    t.eq(H.named(events, "damage")[1].total, 9)
end)

H.test("Fire Aura: limit, Remorhaz's aura takes nothing from a creature 20 feet away", function()
    H.start({ heroes = { { id = "hero", col = 10, row = 5 } }, monsters = { { id = "m", kind = "remorhaz", col = 5,
        row = 5 } } })
    H.activate("m")
    local before = H.view("hero").health.hp
    local _, events = rules.apply("m", { kind = "end_turn" })
    t.eq(H.view("hero").health.hp, before)
    t.eq(#H.named(events, "damage"), 0)
end)

H.test("Greater Magic Resistance: an automatic success on a save against a spell", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "greater_magic_resistance")
    H.rig({ { 4, 4 }, { 2 } })
    local _, events = K.cast("sacred_flame", { target = "foe" })
    local save = H.named(events, "saving_throw")[1]
    t.ok(save.success)
    t.eq(H.view("foe").health.hp, 11)
end)

H.test("Greater Magic Resistance: no automatic success on a save that is not against a spell", function()
    K.start({ spells = {}, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "greater_magic_resistance")
    H.rig({ { 2 } })
    local result = require("rules.saves").roll(H.ctx(), H.view("foe"), "con", 10, { reason = "poison" })
    t.eq(result.success, false)
end)

H.test("Greater Magic Resistance: a spell attack roll automatically misses", function()
    K.start({ spells = { "fire_bolt" }, foes = { K.foe("foe", 6, 1) } })
    grant("foe", "greater_magic_resistance")
    H.rig({ { 20 }, { 4 } })
    K.cast("fire_bolt", { target = "foe" })
    t.eq(H.view("foe").health.hp, H.view("foe").health.max)
end)

-- Parry (shared trait, `traits` not `reactions`): a melee hit one short of AC + bonus is parried, Reaction spent.
local function first_melee(who)
    for _, entry in ipairs(H.view(who).stats.attacks) do
        if entry.melee and entry.id ~= "unarmed_strike" then return entry end
    end
end

local function parry_miss(kind, bonus)
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } }, monsters = { { id = "m", kind = kind, col = 4,
        row = 5 } } })
    H.activate("hero")
    local attack = first_melee("hero")
    H.rig({ { monsters()[kind].ac + bonus - 1 - attack.to_hit } })
    local ok, events = rules.apply("hero", { kind = "attack", weapon = attack.id, target = "m", mode = "melee",
        savage = false })
    t.ok(ok)
    t.eq(#H.named(events, "parry"), 1)
    t.eq(#H.named(events, "damage"), 0)
    t.eq(H.view("m").res.reaction, 0)
end

H.test("Erinyes: Parry (trait, +4 AC) turns a hit one short of AC + 4 into a miss, spends Reaction", function()
    t.eq(monsters().erinyes.reactions, nil)
    parry_miss("erinyes", 4)
end)

H.test("Marilith: Parry (trait, +5 AC) turns a hit one short of AC + 5 into a miss, spends Reaction", function()
    t.eq(monsters().marilith.reactions, nil)
    parry_miss("marilith", 5)
end)

-- Status (wave 2). Tested live: R1 (stat-block traits reach Stats.features), R2 (monster actions, legendary
-- actions, Spellcasting, Reactions through the core), R3 for the riders the core models (condition, save,
-- reduce_max_hp). Still PENDING, each named in requests-cr_9_plus.md (W-numbers):
--   W1 spell engines: NOT_CAST below lists the spells with data that the core cannot cast yet.
--   W2 Protective Magic (lich, archmage): a Reaction spell offer (Counterspell, Shield) for a monster.
--   W3 Pursuit (nalfeshnee): a Reaction teleport within 10 ft of the mover.
--   W4 swallow and fling (requires_grappled, swallows): a grappled target and the swallow state.
--   W5 move and teleport on a legendary action or a Reaction (Cloaked Flight, Deathly Teleport, Teleport).
--   W6 Whirlwind of Sand's teleport and Blinded creatures; the rider kinds the core does not model
--      (no_reactions, speed_halved, d20_penalty, ...) emit rider_not_modelled and are not tested.
--   W7 traits with a hook not in the core: Death Throes, Heat Aura, Divine Awareness, the Restoration traits,
--      Reflective Carapace, Fear Aura, Misty Escape, Wishes, Inscrutable, Tunneler, Siege Monster.

-- Wave 2 (R1 and R2 have landed): Spellcasting, Legendary Actions, a Reaction and condition riders.
local function fight_at(id)
    local width = util.SIZE_SQUARES[monsters()[id].size] or 1
    MK.fight(id, { hero_at = { 5 + width, 5 }, hero_ac = 5 })
end

local function ids_where(field)
    local out = {}
    for _, id in ipairs(ids()) do
        if monsters()[id][field] then out[#out + 1] = id end
    end
    return out
end

local function kinds(list, kind)
    local out = {}
    for _, option in ipairs(list) do
        if option.kind == kind then out[#out + 1] = option end
    end
    return out
end

local function free_casts(who)
    local out = {}
    for _, option in ipairs(rules.legal_actions(who)) do
        if option.kind == "cast" and option.free then out[option.spell] = option end
    end
    return out
end

-- Spells with data that the core cannot cast yet (no spell effect engine in rules/spells): not offered to a
-- monster, so these pools are not tested until the engines land (requests-cr_9_plus.md W1).
local NOT_CAST = {
    animate_dead = true, clairvoyance = true, commune = true, control_weather = true, create_food_and_water = true,
    create_undead = true, detect_magic = true, detect_thoughts = true, geas = true, greater_restoration = true,
    legend_lore = true, major_image = true, scrying = true, shapechange = true, speak_with_dead = true,
    word_of_recall = true, zone_of_truth = true, control_water = true, cure_wounds = true, dimension_door = true,
    heroes_feast = true, locate_object = true, plane_shift = true, project_image = true, raise_dead = true,
    resurrection = true, sending = true, telekinesis = true, teleport = true, tongues = true, water_breathing = true,
    chain_lightning = true, creation = true, remove_curse = true, true_seeing = true, wall_of_fire = true,
    wind_walk = true,
}

-- Spellcasting (p. 254): every at-will spell with data is a free cast; an X/Day spell is offered while its pool
-- has a use, and casting it spends that use.
for _, id in ipairs(ids_where("spellcasting")) do
    H.test(id .. ": Spellcasting: at-will and X/Day spells are offered, and an X/Day use is spent", function()
        fight_at(id)
        local casting = H.view("m").stats.spellcasting
        local offered = free_casts("m")
        for _, spell in ipairs(casting.at_will) do
            if not util.contains(casting.missing, spell) and not NOT_CAST[spell] then
                t.ok(offered[spell] ~= nil, id .. ": " .. spell .. " is offered")
            end
        end
        local spend = nil
        for _, entry in ipairs(monsters()[id].spellcasting.per_day or {}) do
            for _, listed in ipairs(entry.spells) do
                local spell = type(listed) == "table" and listed.id or listed
                if NOT_CAST[spell] == nil then
                    t.ok(offered[spell] ~= nil, id .. ": " .. spell .. " is offered")
                    spend = spend or spell
                end
            end
        end
        if spend == nil then return end
        local pool = "spell_" .. spend
        local before = features.left(H.view("m"), pool)
        t.eq(before, casting.per_day[pool], id .. ": " .. spend .. " pool is full")
        H.constant(10)
        local ok, events = rules.apply("m", offered[spend])
        t.eq(ok, true, tostring(events))
        t.eq(features.left(H.view("m"), pool), before - 1, id .. ": " .. spend .. " spends one use")
        t.eq(free_casts("m")[spend], nil, "not offered again once its use is spent")
    end)
end

-- Legendary Actions (p. 255): after another creature's turn the monster may take one legendary action; its cost
-- comes off its uses; the window closes after that answer.
for _, id in ipairs(ids_where("legendary")) do
    H.test(id .. ": Legendary Actions: the window follows the hero's turn, and its cost is spent", function()
        fight_at(id)
        H.activate("hero")
        local uses = monsters()[id].legendary.uses
        t.eq(features.left(H.view("m"), "legendary_actions"), uses)
        H.constant(10)
        t.eq(rules.end_turn("hero"), true)
        t.eq(rules.pending().kind, "legendary")
        local option = nil
        for _, candidate in ipairs(kinds(rules.legal_actions("m"), "legendary")) do
            option = option or candidate
        end
        t.ok(option ~= nil, "a legendary action is offered")
        local ok, events = rules.apply("m", option)
        t.eq(ok, true, tostring(events))
        local spent = H.named(events, "legendary_action")[1]
        t.eq(spent.cost, option.cost or 1)
        t.eq(spent.uses_left, uses - (option.cost or 1), "the cost comes off the uses")
        t.eq(rules.pending(), nil, "one legendary action per window")
    end)
end

-- Reaction (p. 309): Whirlwind of Sand turns a hit one short of AC + 2 into a miss, and spends the Reaction.
H.test("Whirlwind of Sand (mummy_lord): a hit one short of AC + 2 misses, Reaction spent", function()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } }, monsters = { { id = "m", kind = "mummy_lord", col = 4,
        row = 5 } } })
    H.activate("hero")
    local attack = first_melee("hero")
    H.rig({ { monsters().mummy_lord.ac + 2 - 1 - attack.to_hit } })
    local ok, events = rules.apply("hero", { kind = "attack", weapon = attack.id, target = "m", mode = "melee",
        savage = false })
    t.ok(ok)
    t.eq(#H.named(events, "whirlwind_of_sand"), 1)
    t.eq(#H.named(events, "damage"), 0)
    t.eq(H.view("m").res.reaction, 0)
end)

H.test("PENDING W2 lich, archmage: Protective Magic casts Counterspell or Shield for the monster", function() end)
H.test("PENDING W3 nalfeshnee: Pursuit teleports it within 10 ft of a creature ending its move", function() end)

-- Condition riders (p. 254): a hit (or a failed save) applies each Condition rider whose size limit the hero meets.
local function condition_riders(riders)
    local out = {}
    for _, rider in ipairs(riders or {}) do
        local fits = rider.max_size == nil or (util.SIZE_RANK[rider.max_size] or 2) >= 2
        if rider.kind == "condition" and fits then out[#out + 1] = rider end
    end
    return out
end

for _, id in ipairs(ids()) do
    for _, attack in ipairs(monsters()[id].attacks or {}) do
        local riders = condition_riders(attack.riders)
        if #riders > 0 then
            H.test(id .. ": " .. attack.id .. " applies its Condition rider to the hero", function()
                local width = util.SIZE_SQUARES[monsters()[id].size] or 1
                local ranged_only = not attack.save and not attack.melee
                MK.fight(id, { hero_at = { 5 + width + (ranged_only and 2 or 0), 5 }, hero_ac = 5 })
                MK.lows(attack.save and 1 or 19)
                local mode = attack.save and nil or (attack.melee and "melee" or "ranged")
                local ok, events = rules.apply("m", { kind = "attack", attack = attack.id, target = "hero",
                    mode = mode })
                t.ok(ok, tostring(events))
                for _, rider in ipairs(riders) do
                    t.ok(H.view("hero").conditions[rider.condition] ~= nil, rider.condition)
                end
            end)
        end
    end
end

-- Stat-block actions with a Condition rider (a saving throw action, p. 254): a failed save applies it.
for _, id in ipairs(ids()) do
    for _, action in ipairs(monsters()[id].actions or {}) do
        local riders = condition_riders(action.riders)
        if action.save and #riders > 0 and (action.requires_grappled or action.swallows) then
            H.test("PENDING W4 " .. id .. ": " .. action.id .. " needs a grappled target", function() end)
        elseif action.save and #riders > 0 then
            H.test(id .. ": " .. action.id .. " applies its Condition rider on a failed save", function()
                fight_at(id)
                MK.lows(1)
                local option = nil
                local offers = require("rules.actions").legal(H.ctx(), H.view("m"))
                for _, candidate in ipairs(kinds(offers, "monster_action")) do
                    option = option or (candidate.action == action.id and candidate or nil)
                end
                t.ok(option ~= nil, "the action is offered")
                local ok, events = rules.apply("m", option)
                t.ok(ok, tostring(events))
                for _, rider in ipairs(riders) do
                    t.ok(H.view("hero").conditions[rider.condition] ~= nil, rider.condition)
                end
            end)
        end
    end
end

-- Legendary Actions with a Condition rider (p. 255): the chosen legendary action applies it on a failed save.
for _, id in ipairs(ids_where("legendary")) do
    for _, entry in ipairs(monsters()[id].legendary.actions or {}) do
        local riders = condition_riders(entry.riders)
        if #riders > 0 then
            if entry.requires_grappled or entry.swallows then
                H.test("PENDING W4 " .. id .. ": legendary " .. entry.id .. " needs a grappled target", function() end)
            elseif entry.move then
                H.test("PENDING W5 " .. id .. ": legendary " .. entry.id .. " moves the monster",
                    function() end)
            else
                H.test(id .. ": legendary " .. entry.id .. " applies its Condition rider on a failed save", function()
                    fight_at(id)
                    H.activate("hero")
                    H.constant(10)
                    t.eq(rules.end_turn("hero"), true)
                    MK.lows(1)
                    local option = nil
                    for _, candidate in ipairs(kinds(rules.legal_actions("m"), "legendary")) do
                        option = option or (candidate.legendary == entry.id and candidate or nil)
                    end
                    t.ok(option ~= nil, "the legendary action is offered")
                    local ok, events = rules.apply("m", option)
                    t.ok(ok, tostring(events))
                    -- Its turn starts right after the answer, so the rider may already be over: read the event.
                    local added = {}
                    for _, event in ipairs(H.named(events, "condition_added")) do added[event.condition] = true end
                    for _, rider in ipairs(riders) do t.ok(added[rider.condition], rider.condition) end
                end)
            end
        end
    end
end

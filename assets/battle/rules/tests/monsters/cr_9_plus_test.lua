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
--   W6 Whirlwind of Sand's teleport and Blinded creatures (its AC and Reaction are tested).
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
    wind_walk = true, greater_restoration = true,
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

-- Status riders (p. 254): a hit or a failed save applies each Condition rider and each status rider the core models
-- (rules/attack.lua STATUS_RIDERS, and exhaustion), where the hero meets its size limit.
local STATUS_KINDS = { no_reactions = true, speed_halved = true, speed_zero = true, speed_reduced = true,
    one_action_or_bonus_action = true, one_action_or_move = true, no_bonus_action_or_reaction = true,
    ac_penalty = true, concentration_disadvantage = true, strength_tests_disadvantage = true,
    damage_reduction = true, d20_penalty = true, disadvantage_next_attack = true, grant_advantage = true,
    exhaustion = true }

local function status_riders(riders)
    local out = {}
    for _, rider in ipairs(riders or {}) do
        local fits = rider.max_size == nil or (util.SIZE_RANK[rider.max_size] or 2) >= 2
        if (rider.kind == "condition" or STATUS_KINDS[rider.kind]) and fits then out[#out + 1] = rider end
    end
    return out
end

-- The status a rider applies is named by its condition, or by its kind (status riders).
local function status_name(rider)
    return rider.condition or rider.kind
end

-- The instance fields a status rider sets (rules/attack.lua STATUS_RIDERS), checked on the hero's instance.
local function status_fields(rider)
    local kind = rider.kind
    if kind == "speed_reduced" then return { speed_penalty = rider.feet } end
    if kind == "ac_penalty" then return { ac_penalty = rider.amount } end
    if kind == "d20_penalty" then return { d20_penalty = rider.dice } end
    if kind == "damage_reduction" then return { damage_penalty = rider.dice } end
    if kind == "strength_tests_disadvantage" then return { disadvantage_ability = "str" } end
    if kind == "disadvantage_next_attack" then return { attacks_made = "disadvantage", once = true } end
    if kind == "concentration_disadvantage" then return { concentration_disadvantage = true } end
    if kind == "speed_halved" then return { speed_halved = true } end
    if kind == "speed_zero" then return { speed_zero = true } end
    return {}
end

-- The hero holds the rider's status, with the fields it sets.
local function check_status(rider)
    local name = status_name(rider)
    local entry = H.view("hero").conditions[name]
    t.ok(entry ~= nil, name)
    if entry == nil then return end
    local instance = entry.instances[#entry.instances]
    for field, value in pairs(status_fields(rider)) do t.eq(instance[field], value, name .. "." .. field) end
end

for _, id in ipairs(ids()) do
    for _, attack in ipairs(monsters()[id].attacks or {}) do
        local riders = status_riders(attack.riders)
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
                for _, rider in ipairs(riders) do check_status(rider) end
            end)
        end
    end
end

-- Whether an action of stat block `id` lists `action_id` in its `sequence` (it runs through that action).
local function sequenced(id, action_id)
    for _, other in ipairs(monsters()[id].actions or {}) do
        if other.sequence and util.contains(other.sequence, action_id) then return true end
    end
    return false
end

-- Stat-block actions with a Condition rider (a saving throw action, p. 254): a failed save applies it.
for _, id in ipairs(ids()) do
    for _, action in ipairs(monsters()[id].actions or {}) do
        local riders = status_riders(action.riders)
        if action.save and #riders > 0 and (action.requires_grappled or action.swallows) then
            H.test("PENDING W4 " .. id .. ": " .. action.id .. " needs a grappled target", function() end)
        elseif action.save and #riders > 0 and action.needs then
            H.test("PENDING " .. id .. ": " .. action.id .. " needs " .. action.needs, function() end)
        elseif action.save and #riders > 0 and not sequenced(id, action.id) then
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
                for _, rider in ipairs(riders) do check_status(rider) end
            end)
        end
    end
end

-- Legendary Actions with a Condition rider (p. 255): the chosen legendary action applies it on a failed save.
for _, id in ipairs(ids_where("legendary")) do
    for _, entry in ipairs(monsters()[id].legendary.actions or {}) do
        local riders = status_riders(entry.riders)
        if #riders > 0 then
            if entry.requires_grappled or entry.swallows then
                H.test("PENDING W4 " .. id .. ": legendary " .. entry.id .. " needs a grappled target", function() end)
            elseif entry.move then
                H.test("PENDING W5 " .. id .. ": legendary " .. entry.id .. " moves the monster",
                    function() end)
            elseif entry.needs then
                H.test("PENDING " .. id .. ": legendary " .. entry.id .. " needs " .. entry.needs, function() end)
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
                    for _, rider in ipairs(riders) do t.ok(added[status_name(rider)], status_name(rider)) end
                end)
            end
        end
    end
end

-- Wave 3: the status riders live (above), and the rider timing, push, second failure, exhaustion and excludes
-- of the stat blocks. Each test rolls its save with MK.lows and reads the hero's statuses.
local function take(action_id)
    local option = nil
    for _, candidate in ipairs(kinds(require("rules.actions").legal(H.ctx(), H.view("m")), "monster_action")) do
        option = option or (candidate.action == action_id and candidate or nil)
    end
    if option == nil then return false, "not offered" end
    return rules.apply("m", option)
end

-- A Legendary Action taken after the hero's turn (its window), with every d20 at `d20`.
local function take_legendary(legendary_id, d20)
    H.activate("hero")
    H.constant(10)
    t.eq(rules.end_turn("hero"), true)
    local option = nil
    for _, candidate in ipairs(kinds(rules.legal_actions("m"), "legendary")) do
        option = option or (candidate.legendary == legendary_id and candidate or nil)
    end
    if option == nil then return false, "not offered" end
    MK.lows(d20)
    return rules.apply("m", option)
end

local function present(name)
    return H.view("hero").conditions[name] ~= nil
end

H.test("adult_copper_dragon: Slowing Breath, saved against, applies none of its three statuses", function()
    fight_at("adult_copper_dragon")
    MK.lows(20)
    local ok, events = take("slowing_breath")
    t.ok(ok, tostring(events))
    t.ok(not present("no_reactions") and not present("speed_halved") and not present("one_action_or_bonus_action"))
end)

H.test("adult_copper_dragon: Slowing Breath's statuses last until the end of the hero's next turn", function()
    fight_at("adult_copper_dragon")
    MK.lows(1)
    local ok, events = take("slowing_breath")
    t.ok(ok, tostring(events))
    t.ok(present("no_reactions") and present("speed_halved") and present("one_action_or_bonus_action"))
    rules.end_turn("m")
    H.activate("hero")
    t.ok(present("speed_halved"), "still in force during the hero's turn")
    rules.end_turn("hero")
    t.ok(not present("no_reactions") and not present("speed_halved") and not present("one_action_or_bonus_action"))
end)

H.test("adult_silver_dragon: Paralyzing Breath, a second failure at the hero's next turn's end, paralyzes it", function()
    fight_at("adult_silver_dragon")
    MK.lows(1)
    local start = H.view("m").res.turn_count or 0
    local ok, events = take("paralyzing_breath")
    t.ok(ok, tostring(events))
    t.ok(present("incapacitated"))
    t.ok(not present("paralyzed"), "the second save comes at the end of the hero's next turn")
    rules.end_turn("m")
    H.activate("hero")
    rules.end_turn("hero")
    t.ok(present("paralyzed"), "a second failure paralyzes it")
    t.eq(H.view("hero").conditions.paralyzed.instances[1].ends.turn, start + 10, "auto success one minute on")
end)

H.test("young_gold_dragon: Weakening Breath, a failed save applies both statuses until the repeat save succeeds", function()
    fight_at("young_gold_dragon")
    MK.lows(1)
    local start = H.view("m").res.turn_count or 0
    local ok, events = take("weakening_breath")
    t.ok(ok, tostring(events))
    t.ok(present("strength_tests_disadvantage") and present("damage_reduction"))
    t.eq(H.view("hero").conditions.damage_reduction.instances[1].ends.turn, start + 10, "one minute on")
    rules.end_turn("m")
    H.activate("hero")
    MK.lows(1)
    rules.end_turn("hero")
    t.ok(present("damage_reduction"), "a failed repeat save keeps it")
    MK.lows(20)
    H.activate("hero")
    rules.end_turn("hero")
    t.ok(not present("strength_tests_disadvantage") and not present("damage_reduction"), "a successful repeat save ends it")
end)

H.test("adult_bronze_dragon: Repulsion Breath pushes a creature that fails its save 60 feet, and knocks it Prone", function()
    MK.fight("adult_bronze_dragon", { hero_at = { 14, 9 } })
    H.place("m", 16, 9)
    MK.lows(1)
    local ok, events = take("repulsion_breath")
    t.ok(ok, tostring(events))
    t.eq(H.view("hero").pos.col, 2, "12 squares (60 feet) straight away from the dragon")
    t.ok(present("prone"))
end)

H.test("adult_bronze_dragon: Repulsion Breath, saved against, neither pushes nor knocks Prone", function()
    MK.fight("adult_bronze_dragon", { hero_at = { 14, 9 } })
    H.place("m", 16, 9)
    MK.lows(20)
    local ok, events = take("repulsion_breath")
    t.ok(ok, tostring(events))
    t.eq(H.view("hero").pos.col, 14)
    t.ok(not present("prone"))
end)

H.test("sphinx_of_lore: Weight of Years, a failed save gives one level of Exhaustion", function()
    fight_at("sphinx_of_lore")
    local ok, events = take_legendary("weight_of_years", 1)
    t.ok(ok, tostring(events))
    t.eq(H.view("hero").conditions.exhaustion.level, 1)
end)

H.test("sphinx_of_lore: Weight of Years, saved against, gives no Exhaustion", function()
    fight_at("sphinx_of_lore")
    local ok, events = take_legendary("weight_of_years", 20)
    t.ok(ok, tostring(events))
    t.ok(not present("exhaustion"))
end)

H.test("lich: Disrupt Life skips an Undead creature (excludes = undead)", function()
    fight_at("lich")
    local view = H.view("hero")
    view.stats.creature_type = "undead"
    state.put(view, "stats")
    local ok, events = take_legendary("disrupt_life", 1)
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "damage"), 0)
end)

H.test("lich: Disrupt Life hurts a living creature in its Emanation", function()
    fight_at("lich")
    local ok, events = take_legendary("disrupt_life", 1)
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "damage"), 1)
end)

-- The action fields of the stat blocks above the core's first riders: sequences, "each enemy", a trait the action
-- needs, a target's condition, a kill threshold, a drain, a teleport and an action used twice as the Multiattack.
local function action_names(events)
    local out = {}
    for _, event in ipairs(H.named(events, "monster_action")) do out[#out + 1] = event.action end
    return out
end

local function offered(action_id)
    for _, candidate in ipairs(kinds(require("rules.actions").legal(H.ctx(), H.view("m")), "monster_action")) do
        if candidate.action == action_id then return true end
    end
    return false
end

H.test("sphinx_of_valor: Roar runs the First, Second and Third Roar in order, one per use, then has no use left", function()
    fight_at("sphinx_of_valor")
    t.ok(not offered("first_roar") and not offered("second_roar"), "a roar of the sequence is not offered alone")
    t.eq(select(2, rules.apply("m", { kind = "monster_action", action = "second_roar" })), "part_of_sequence")
    for _, expected in ipairs({ "first_roar", "second_roar", "third_roar" }) do
        H.activate("m")
        MK.lows(20)
        local ok, events = take("roar")
        t.ok(ok, tostring(events))
        t.eq(action_names(events), { expected })
    end
    H.activate("m")
    t.ok(not offered("roar"), "3/Day: no use left")
    features.rest(H.view("m"), "long")
    t.ok(offered("roar"), "a Long Rest resets the sequence")
end)

H.test("sphinx_of_valor: a roar affects each enemy, not the sphinx's allies (Third Roar damages the hero only)", function()
    H.start({ heroes = { { id = "hero", col = 7, row = 5 } },
        monsters = { { id = "m", kind = "sphinx_of_valor", col = 5, row = 5 }, { id = "goblin", kind = "goblin", col = 5, row = 7 } } })
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.activate("m")
    t.ok(features.spend(H.view("m"), "roar", 2), "the first two roars are used")
    MK.lows(1)
    local ok, events = take("roar")
    t.ok(ok, tostring(events))
    t.eq(action_names(events), { "third_roar" })
    local hurt = {}
    for _, event in ipairs(H.named(events, "damage")) do hurt[#hurt + 1] = event.target end
    t.eq(hurt, { "hero" })
    t.ok(H.view("goblin").conditions.prone == nil, "the goblin ally is not knocked Prone")
    t.ok(present("prone"))
end)

H.test("erinyes: Entangling Rope needs the Magic Rope trait", function()
    fight_at("erinyes")
    t.ok(offered("entangling_rope"))
    local view = H.view("m")
    view.stats.features.magic_rope = nil
    state.put(view, "stats")
    t.ok(not offered("entangling_rope"))
    t.eq(select(2, rules.apply("m", { kind = "monster_action", action = "entangling_rope", target = "hero" })),
        "missing_trait")
end)

H.test("erinyes: the rope's Restrained lasts until the erinyes uses Entangling Rope again, or until it dies", function()
    fight_at("erinyes")
    MK.lows(1)
    local ok, events = take("entangling_rope")
    t.ok(ok, tostring(events))
    t.ok(present("restrained"))
    rules.end_turn("m")
    H.activate("hero")
    rules.end_turn("hero")
    t.ok(present("restrained"), "no turn ends it")
    H.activate("m")
    MK.lows(1)
    ok, events = take("entangling_rope")
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "condition_removed"), 1, "the first rope lets go")
    t.eq(#H.view("hero").conditions.restrained.instances, 1)
    damage.die(H.ctx(), H.view("m"), "test")
    t.ok(not present("restrained"), "the rope turns to dust when the erinyes dies")
end)

H.test("erinyes: Entangling Rope is part of the Multiattack (three Withering Sword attacks and the rope)", function()
    fight_at("erinyes")
    MK.lows(20)
    local ok, events = take("entangling_rope")
    t.ok(ok, tostring(events))
    t.eq(H.view("m").res.action, 0)
    t.eq(H.view("m").res.turn.attacks_left, 3)
    t.ok(not offered("entangling_rope"), "once per turn")
end)

H.test("planetar: the Multiattack may be Holy Burst twice, hitting each enemy, and then no Radiant Sword attack", function()
    H.start({ heroes = { { id = "hero", col = 9, row = 5 } },
        monsters = { { id = "m", kind = "planetar", col = 5, row = 5 }, { id = "goblin", kind = "goblin", col = 9, row = 6 } } })
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.activate("m")
    for use = 1, 2 do
        MK.lows(1)
        local ok, events = take("holy_burst")
        t.ok(ok, tostring(events))
        local hurt = {}
        for _, event in ipairs(H.named(events, "damage")) do hurt[#hurt + 1] = event.target end
        t.eq(hurt, { "hero" }, "use " .. use .. ": the goblin ally is not an enemy")
    end
    t.ok(not offered("holy_burst"), "twice only")
    local ok, reason = rules.apply("m", { kind = "attack", attack = "radiant_sword", target = "hero", mode = "melee" })
    t.ok(not ok, "the Action went to the Multiattack")
    t.ok(reason ~= nil)
end)

H.test("solar: Slaying Bow kills a creature with 100 Hit Points or fewer that fails its save", function()
    fight_at("solar")
    H.patch("hero", "health", { hp = 100, max = 500 })
    MK.lows(1)
    local ok, events = take("slaying_bow")
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "damage"), 0)
    t.eq(H.named(events, "died")[1].reason, "slaying_bow")
    t.ok(H.view("hero").conditions.dead ~= nil)
end)

H.test("solar: Slaying Bow damages a creature with more than 100 Hit Points, and replaces one of two attacks", function()
    fight_at("solar")
    H.patch("hero", "health", { hp = 101, max = 500 })
    MK.lows(1)
    local ok, events = take("slaying_bow")
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "damage")[1].hp_before - H.named(events, "damage")[1].hp_after, 4 + 6 + 8, "4d8 + 6 and 8d8 at 1s")
    t.ok(H.view("hero").conditions.dead == nil)
    t.eq(H.view("m").res.turn.attacks_left, 1, "one Flying Sword attack left")
    t.ok(not offered("slaying_bow"), "only one attack is replaced")
    MK.lows(19)
    ok, events = rules.apply("m", { kind = "attack", attack = "flying_sword", target = "hero", mode = "melee" })
    t.ok(ok, tostring(events))
end)

H.test("solar: Radiant Teleport moves it beside a far creature and blasts its 10-foot Emanation there", function()
    MK.fight("solar", { hero_at = { 16, 5 }, hero_ac = 5 })
    local ok, events = take_legendary("radiant_teleport", 1)
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "teleport"), 1)
    local pos = H.view("m").pos
    t.ok(pos.col ~= 5 or pos.row ~= 5, "the solar moved")
    t.ok(require("rules.grid").distance(H.view("m"), H.view("hero")) <= 10)
    t.eq(H.named(events, "damage")[1].target, "hero")
end)

H.test("solar: Radiant Teleport refuses an occupied destination or one beyond 60 feet", function()
    MK.fight("solar", { hero_at = { 16, 5 }, hero_ac = 5 })
    local entry = H.view("m").stats.legendary.actions[2]
    t.eq(entry.id, "radiant_teleport")
    local monster_actions = require("rules.monster_actions")
    local function try(point)
        return select(2, monster_actions.resolve(H.ctx(), H.view("m"), entry, { point = point }, function() end))
    end
    t.eq(try({ col = 16, row = 5 }), "occupied")
    t.eq(try({ col = 19, row = 5 }), "out_of_range", "65 feet from the solar's space")
end)

H.test("vampire: Bite needs a Grappled, Incapacitated or Restrained target", function()
    fight_at("vampire")
    t.ok(not offered("bite"))
    require("rules.conditions").add(H.ctx(), H.view("hero"), "restrained", { source = "test" })
    t.ok(offered("bite"))
end)

H.test("vampire: Bite lowers the target's Hit Point maximum by the Necrotic damage, and the vampire regains it", function()
    fight_at("vampire")
    H.patch("m", "health", { hp = 50 })
    require("rules.conditions").add(H.ctx(), H.view("hero"), "grappled", { source = "m" })
    MK.lows(1)
    local ok, events = take("bite")
    t.ok(ok, tostring(events))
    t.eq(H.view("hero").health.max, 500 - 3, "3d8 Necrotic at 1s")
    t.eq(H.view("hero").health.hp, 500 - 5 - 3)
    t.eq(H.view("m").health.hp, 53)
end)

-- Still PENDING (requests-cr_9_plus.md W8 and W4 to W5, W2, W3): the riders and action fields the core has no
-- code for yet.
H.test("PENDING W8 mummy_lord: Rotting Fist's curse (hit point maximum loss per day, no rest benefit)", function() end)
H.test("PENDING W8 rakshasa: Cursed Touch's curse (no rest benefit, Hit Point maximum loss)", function() end)
H.test("PENDING W8 horned_devil: Infernal Tail's infernal wound (necrotic damage, stanch check)", function() end)

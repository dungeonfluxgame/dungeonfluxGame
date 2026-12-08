-- Challenge Rating 9 and up stat blocks (data/monsters/cr_9_plus.lua; trait code
-- rules/features/monsters/cr_9_plus.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local K = require("rules.tests.spells.kit")
local features = require("rules.features")
local state = require("rules.state")
local damage = require("rules.damage")
local rules = require("rules")

local BAND = "cr_9_plus"

-- Gives combatant `id` a trait by hand until the core reads stat block traits (requests-F.md R1).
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

-- Traits with effects (granted by hand until R1 lands).
H.test("Acid Absorption: acid damage is taken as Hit Points, and Hit Points stop at the maximum", function()
    H.start({ heroes = { { id = "hero", col = 1, row = 1 } }, monsters = { { id = "golem", kind = "clay_golem",
        col = 10, row = 10 } } })
    grant("golem", "acid_absorption")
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
    grant("golem", "acid_absorption")
    H.patch("golem", "health", { hp = 100 })
    damage.apply(H.ctx(), H.view("golem"), { { type = "force", total = 6, faces = { 6 }, sides = 10 } }, {})
    t.eq(H.view("golem").health.hp, 94)
end)

H.test("Fire Absorption: fire damage is taken as Hit Points, not below the maximum or above it", function()
    H.start({ heroes = { { id = "hero", col = 1, row = 1 } }, monsters = { { id = "golem", kind = "iron_golem",
        col = 10, row = 10 } } })
    grant("golem", "fire_absorption")
    H.patch("golem", "health", { hp = 200 })
    damage.apply(H.ctx(), H.view("golem"), { { type = "fire", total = 10, faces = { 10 }, sides = 10 } }, {})
    t.eq(H.view("golem").health.hp, 210)
end)

-- Fire Aura (shared with the Fire Elemental, cr_5_8): Balor p. 261 (5 ft, 3d8 Fire) and Remorhaz p. 319 (5 ft, 3d10
-- Fire).
H.test("Fire Aura: Balor's 3d8 Fire reaches a creature 5 feet away at the end of its turn", function()
    H.start({ heroes = { { id = "hero", col = 7, row = 5 } }, monsters = { { id = "m", kind = "balor", col = 5,
        row = 5 } } })
    grant("m", "fire_aura", monsters().balor.traits.fire_aura)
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
    grant("m", "fire_aura", monsters().remorhaz.traits.fire_aura)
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
    grant("m", "parry", { ac_bonus = bonus })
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

-- PENDING (no test until the core requests in artifacts/tmp/battle-splat/requests-cr_9_plus.md land):
--   R1 monster traits reach Stats.features (every trait by hand until then).
--   R2 monster actions, legendary actions, reactions and spellcasting are offered and resolved by the core:
--      each action's effect, its recharge roll, its per-day and per-round limits, its save DC and range.
--   R3 riders the core does not know yet: no_reactions, speed_halved, speed_zero, one_action_or_move,
--      one_action_or_bonus_action, no_bonus_action_or_reaction, concentration_disadvantage, d20_penalty,
--      disadvantage_next_attack, strength_tests_disadvantage, damage_reduction, ac_penalty, infernal_wound,
--      curse (rest benefit and max HP loss), exhaustion, repeat_save, second_failure, auto_success_after.
--   R4 move and teleport on a monster action (teleport_feet, move = half_speed, half_fly_speed, speed,
--      half_speed with an attack, and no-Opportunity-Attack moves), pull and push (pull, push_feet).
--   R5 area shapes: emanation and cylinder with height, sphere with origin point, line with width.
--   R6 traits with a hook: Fire Aura, Heat Aura, Death Throes, Fear Aura, Reflective Carapace, Divine
--      Awareness, the Restoration traits, Misty Escape, Wishes, Inscrutable, Tunneler, Greater Magic
--      Resistance against a save that names a spell by reason only, Siege Monster (object damage).

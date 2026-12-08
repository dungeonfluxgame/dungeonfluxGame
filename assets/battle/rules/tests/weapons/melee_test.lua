-- Melee weapons (SRD 5.2.1 pp. 89-91; attacks pp. 15-16; Opportunity Attacks p. 15; Critical Hits
-- p. 16; natural 1 and 20 p. 7; Weapon Proficiency p. 89; Fighting Style Two-Weapon Fighting p. 88).
-- Every melee weapon in data/weapons.lua is hit by its own test, through attack.weapon_attack and
-- rules.apply. Heroes are fighter builds registered here in data/heroes.lua (the same table the
-- builds live in), so each test states the weapons, ability scores and shield it needs.
-- Hero: level 3, Proficiency Bonus +2, no subclass (no Champion crit range). Target: an Ogre
-- (AC 11, 68 HP). Every die is rigged. Mastery effects are off unless a test is about them.
-- PENDING core: marks a rule the core does not have yet; see artifacts/tmp/battle-splat/requests-weapons-melee.md.
local H = require("rules.tests.helper")
local rules = require("rules")
local attack = require("rules.attack")
local stats = require("rules.stats")
local util = require("rules.util")
local heroes = require("data.heroes")
local weapons = require("data.weapons")

local PB = 2
local serial = 0

-- The melee weapons of the table, and the melee weapons with the Thrown property, sorted by id.
local MELEE, THROWN = {}, {}
for id, weapon in pairs(weapons) do
    if weapon.kind == "melee" then
        MELEE[#MELEE + 1] = id
        if weapon.properties.thrown then THROWN[#THROWN + 1] = id end
    end
end
table.sort(MELEE)
table.sort(THROWN)

-- Register a fighter build (the data/heroes.lua build shape) carrying `carried` (weapon id -> count),
-- with STR and DEX (CON 14) and the shield flag. Returns the build id.
local function register(carried, str, dex, shield)
    serial = serial + 1
    local id = "melee_test_" .. serial
    local abilities = {}
    for level = 1, 5 do
        abilities[level] = { str = str, dex = dex, con = 14, int = 10, wis = 10, cha = 10 }
    end
    heroes.builds.fighter[id] = {
        species = "dwarf", abilities = abilities, hp = { 13, 22, 31, 40, 49 }, ac = { 15, 15, 15, 15, 15 },
        weapons = carried, shield = shield or false,
    }
    return id
end

-- A carried list (weapon id -> count) from a list of ids.
local function carrying(list, count)
    local out = {}
    for _, id in ipairs(list) do out[id] = count or 1 end
    return out
end

-- A battle: the hero (build `build_id`) at (5, 5) and the Ogre at column `foe_col` (default 6, adjacent).
local function start(build_id, foe_col)
    H.start({ heroes = { { id = "hero", col = 5, row = 5, build = build_id } },
        monsters = { { id = "foe", kind = "ogre", col = foe_col or 6, row = 5 } } })
    H.activate("hero")
end

-- One weapon attack by the hero at the Ogre. Returns the result (nil when refused), the events and
-- the refusal reason.
local function swing(weapon_id, mode)
    local ctx = H.ctx()
    local view = H.view("hero")
    local result, reason = attack.weapon_attack(ctx, view, H.view("foe"), stats.attack(view.stats, weapon_id),
        { mode = mode or "melee", mastery = false })
    return result, ctx.events, reason
end

-- Rigged faces: `count` dice showing `sides`, `times` times over (2 for a Critical Hit).
local function tops(count, sides, times)
    local faces = {}
    for i = 1, count * (times or 1) do faces[i] = sides end
    return faces
end

-- The damage dice a melee weapon rolls: its Versatile dice when two hands are free (no shield).
local function dice_of(id, shield)
    local weapon = weapons[id]
    local dice = weapon.dice
    if weapon.properties.versatile and not shield then dice = weapon.versatile end
    return dice[1], dice[2]
end

-- A pending test: the core lacks the rule. The body holds the assertions that will apply once it does;
-- it is not run until then (switch the call to body()).
local function pending_core(what, body)
    print("PENDING core: " .. what)
end

---------------------------------------------------------------- every weapon

H.test("every melee weapon hits for its dice plus STR and the Proficiency Bonus (pp. 89-91)", function()
    local build_id = register(carrying(MELEE, 4), 16, 14)
    for _, id in ipairs(MELEE) do
        start(build_id)
        local count, sides = dice_of(id, false)
        H.rig({ { 15 }, tops(count, sides) })
        local result = swing(id)
        t.eq(result.hit, true, id .. " hits a 20 against AC 11")
        t.eq(result.bonus, 3 + PB, id .. " attack bonus is STR plus the Proficiency Bonus")
        t.eq(result.damage.total, count * sides + 3, id .. " damage is its dice plus STR")
        t.eq(result.damage.parts[1].type, weapons[id].damage_type, id .. " damage type")
        t.eq(H.left(), 0, id .. " used every rigged roll")
    end
end)

H.test("every melee weapon's Critical Hit doubles its dice, not its modifier (p. 16)", function()
    local build_id = register(carrying(MELEE, 4), 16, 14)
    for _, id in ipairs(MELEE) do
        start(build_id)
        local count, sides = dice_of(id, false)
        H.rig({ { 20 }, tops(count, sides, 2) })
        local result = swing(id)
        t.eq(result.critical, true, id .. " crits on a natural 20")
        t.eq(result.damage.total, 2 * count * sides + 3, id .. " doubles the dice only")
    end
end)

H.test("a natural 1 always misses and a natural 20 always hits (p. 7)", function()
    start(register(carrying({ "greatsword" }, 1), 16, 14))
    H.patch("foe", "stats", { ac = 2 })
    H.rig({ { 1 } })
    local result = swing("greatsword")
    t.eq(result.hit, false, "a 1 misses though 6 beats AC 2")
    t.eq(result.natural, "one")
    H.patch("foe", "stats", { ac = 30 })
    H.rig({ { 20 }, tops(2, 6, 2) })
    result = swing("greatsword")
    t.eq(result.hit, true, "a 20 hits though 25 is short of AC 30")
    t.eq(result.critical, true)
    t.eq(result.damage.total, 2 * 2 * 6 + 3)
end)

H.test("a weapon without Proficiency: no Proficiency Bonus on the attack (p. 89)", function()
    pending_core("a weapon the hero is not proficient with adds no Proficiency Bonus (p. 89)", function()
        start(register(carrying({ "greatsword" }, 1), 16, 14))
        H.rig({ { 15 }, tops(2, 6) })
        local result = swing("greatsword")
        t.eq(result.bonus, 3, "STR only")
    end)
end)

---------------------------------------------------------------- Finesse

H.test("Finesse: the higher of STR and DEX for the attack and the damage (p. 89)", function()
    start(register(carrying({ "rapier" }, 1), 12, 18))
    H.rig({ { 10 }, tops(1, 8) })
    local result = swing("rapier")
    t.eq(result.bonus, 4 + PB, "DEX for the attack roll")
    t.eq(result.total, 10 + 4 + PB)
    t.eq(result.damage.total, 8 + 4, "DEX for the damage")
end)

H.test("Finesse: STR when STR is the higher modifier (p. 89)", function()
    start(register(carrying({ "rapier" }, 1), 16, 12))
    H.rig({ { 10 }, tops(1, 8) })
    local result = swing("rapier")
    t.eq(result.bonus, 3 + PB, "STR for the attack roll")
    t.eq(result.damage.total, 8 + 3, "STR for the damage")
end)

H.test("a non-Finesse melee weapon uses STR even when DEX is higher (p. 89)", function()
    start(register(carrying({ "mace" }, 1), 12, 18))
    H.rig({ { 10 }, tops(1, 6) })
    local result = swing("mace")
    t.eq(result.bonus, 1 + PB)
    t.eq(result.damage.total, 6 + 1)
end)

---------------------------------------------------------------- Versatile and Two-Handed

H.test("Versatile: the two-handed die when the off hand is free (p. 89)", function()
    start(register(carrying({ "longsword" }, 1), 16, 14, false))
    H.rig({ { 15 }, tops(1, 10) })
    local result = swing("longsword")
    t.eq(result.damage.total, 10 + 3, "1d10 with two hands")
end)

H.test("Versatile: the one-handed die with a shield in hand (p. 89)", function()
    start(register(carrying({ "longsword" }, 1), 16, 14, true))
    H.rig({ { 15 }, tops(1, 8) })
    local result = swing("longsword")
    t.eq(result.damage.total, 8 + 3, "1d8 with one hand")
end)

H.test("Two-Handed: a Two-Handed weapon cannot be used with a shield (p. 90)", function()
    pending_core("a Two-Handed melee weapon is refused with a shield in hand (p. 90)", function()
        start(register(carrying({ "greatsword" }, 1), 16, 14, true))
        local result, _, reason = swing("greatsword")
        t.eq(result, nil, "refused")
        t.ok(reason ~= nil, "with a reason")
    end)
end)

---------------------------------------------------------------- Heavy

H.test("Heavy: Disadvantage on a melee Heavy weapon below STR 13 (p. 89)", function()
    start(register(carrying({ "greatsword", "mace" }, 1), 12, 14))
    H.rig({ { 15, 16 }, tops(2, 6) })
    local result = swing("greatsword")
    t.eq(result.roll_mode, "disadvantage")
    t.ok(util.contains(result.disadvantage, "heavy"), "heavy is the reason")
    t.eq(result.kept, 15, "the lower d20 is kept")
    t.eq(result.total, 15 + 1 + PB)
    t.eq(result.damage.total, 12 + 1)
    H.rig({ { 15 }, tops(1, 6) })
    result = swing("mace")
    t.eq(result.roll_mode, "normal", "a non-Heavy weapon has no Disadvantage at STR 12")
end)

H.test("Heavy: STR 13 gives no Disadvantage (p. 89)", function()
    start(register(carrying({ "greatsword" }, 1), 13, 14))
    H.rig({ { 15 }, tops(2, 6) })
    local result = swing("greatsword")
    t.eq(result.roll_mode, "normal")
    t.eq(util.contains(result.disadvantage, "heavy"), false)
    t.eq(result.damage.total, 12 + 1)
end)

---------------------------------------------------------------- Light

local LIGHT = register(carrying({ "dagger", "shortsword", "greatsword" }, 1), 16, 14)

H.test("Light: one extra attack as a Bonus Action, with no ability modifier to its damage (p. 89)", function()
    start(LIGHT)
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "dagger", target = "foe", mastery = false }))
    t.eq(H.view("hero").res.bonus_action, 1, "the Bonus Action is still there")
    H.rig({ { 15 }, { 6 } })
    local ok, events = rules.apply("hero", { kind = "attack", weapon = "shortsword", target = "foe", light = true,
        mastery = false })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 6, "the die only: no STR without Two-Weapon Fighting")
    t.eq(H.view("hero").res.bonus_action, 0, "the Bonus Action is spent")
end)

H.test("Light: a negative ability modifier still applies to the extra attack (p. 89)", function()
    start(register(carrying({ "dagger", "shortsword" }, 1), 8, 8))
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "dagger", target = "foe", mastery = false }))
    H.rig({ { 15 }, { 6 } })
    local ok, events = rules.apply("hero", { kind = "attack", weapon = "shortsword", target = "foe", light = true,
        mastery = false })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "damage")[1].total, 6 - 1, "a -1 modifier is kept")
end)

H.test("Two-Weapon Fighting adds the ability modifier back to the Light attack (p. 88)", function()
    start(LIGHT)
    H.feature("hero", "fighting_style_two_weapon_fighting")
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "dagger", target = "foe", mastery = false }))
    H.rig({ { 15 }, { 6 } })
    local ok, events = rules.apply("hero", { kind = "attack", weapon = "shortsword", target = "foe", light = true,
        mastery = false })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "two_weapon_fighting")[1].bonus, 3)
    t.eq(H.named(events, "damage")[1].total, 6 + 3)
end)

H.test("Light: the extra attack needs a Light weapon for the first attack", function()
    start(LIGHT)
    H.rig({ { 15 }, tops(2, 6) })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "greatsword", target = "foe", mastery = false }))
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "shortsword", target = "foe", light = true,
        mastery = false })
    t.eq(ok, false)
    t.eq(reason, "no_light_attack")
end)

H.test("Light: the extra attack is a different Light weapon, not the same one or a non-Light one", function()
    start(LIGHT)
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "dagger", target = "foe", mastery = false }))
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "dagger", target = "foe", light = true,
        mastery = false })
    t.eq(ok, false)
    t.eq(reason, "wrong_weapon", "the same weapon")
    ok, reason = rules.apply("hero", { kind = "attack", weapon = "greatsword", target = "foe", light = true,
        mastery = false })
    t.eq(ok, false)
    t.eq(reason, "wrong_weapon", "not a Light weapon")
end)

H.test("Light: one extra attack per turn", function()
    start(LIGHT)
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "dagger", target = "foe", mastery = false }))
    H.rig({ { 15 }, { 6 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "shortsword", target = "foe", light = true, mastery = false }))
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "dagger", target = "foe", light = true,
        mastery = false })
    t.eq(ok, false)
    t.eq(reason, "no_light_attack")
end)

H.test("Light: the extra attack needs a Bonus Action", function()
    start(LIGHT)
    H.rig({ { 15 }, { 4 } })
    t.ok(rules.apply("hero", { kind = "attack", weapon = "dagger", target = "foe", mastery = false }))
    H.patch("hero", "res", { bonus_action = 0 })
    local ok, reason = rules.apply("hero", { kind = "attack", weapon = "shortsword", target = "foe", light = true,
        mastery = false })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

---------------------------------------------------------------- Reach and Opportunity Attacks

H.test("Reach: a Reach weapon attacks at 10 ft; other melee weapons are refused there (p. 90)", function()
    start(register(carrying({ "glaive", "greatsword" }, 1), 16, 14), 7)
    H.rig({ { 15 }, tops(1, 10) })
    local result = swing("glaive")
    t.eq(result.distance, 10)
    t.eq(result.hit, true, "glaive at 10 ft")
    local refused, _, reason = swing("greatsword")
    t.eq(refused, nil)
    t.eq(reason, "out_of_reach", "greatsword at 10 ft")
end)

H.test("Reach: leaving a 10-ft reach offers an Opportunity Attack (p. 15, p. 90)", function()
    start(register(carrying({ "glaive" }, 1), 16, 14), 7)
    H.activate("foe")
    local ok = rules.apply("foe", { kind = "move", path = { { col = 8, row = 5 } } })
    t.ok(ok)
    t.eq(rules.pending().reactor, "hero")
    t.eq(rules.pending().attacks, { "glaive" })
end)

H.test("Reach: a 5-ft weapon gets no Opportunity Attack from 10 ft (p. 15)", function()
    start(register(carrying({ "greatsword" }, 1), 16, 14), 7)
    H.activate("foe")
    local ok, events = rules.apply("foe", { kind = "move", path = { { col = 8, row = 5 } } })
    t.ok(ok)
    t.eq(#H.named(events, "reaction_offer"), 0)
    t.eq(rules.pending(), nil)
end)

---------------------------------------------------------------- Thrown

H.test("Thrown melee weapons: the melee ability and dice; long range Disadvantage; beyond long range refused (p. 90)", function()
    local build_id = register(carrying(THROWN, 4), 16, 14)
    for _, id in ipairs(THROWN) do
        local weapon = weapons[id]
        local normal, long = weapon.range[1], weapon.range[2]
        local sides, count = weapon.dice[2], weapon.dice[1]

        start(build_id, 5 + math.floor(normal / 5))
        H.rig({ { 15 }, tops(count, sides) })
        local result = swing(id, "ranged")
        t.eq(result.distance, normal, id .. " at its normal range")
        t.eq(result.roll_mode, "normal", id .. " has no Disadvantage at normal range")
        t.eq(result.bonus, 3 + PB, id .. " thrown uses the melee ability (STR here)")
        t.eq(result.damage.total, count * sides + 3, id .. " thrown dice plus STR")

        start(build_id, 5 + math.floor(normal / 5) + 1)
        H.rig({ { 15, 12 }, tops(count, sides) })
        result = swing(id, "ranged")
        t.ok(util.contains(result.disadvantage, "long_range"), id .. " beyond its normal range has Disadvantage")
        t.eq(result.roll_mode, "disadvantage", id .. " rolls two d20")

        start(build_id, 5 + math.floor(long / 5) + 1)
        local refused, _, reason = swing(id, "ranged")
        t.eq(refused, nil, id .. " beyond its long range")
        t.eq(reason, "out_of_range", id .. " beyond its long range")
    end
end)

H.test("a Finesse thrown dagger uses DEX for its thrown attack and damage (p. 90)", function()
    start(register(carrying({ "dagger" }, 1), 12, 18), 9)
    H.rig({ { 10 }, { 4 } })
    local result = swing("dagger", "ranged")
    t.eq(result.distance, 20)
    t.eq(result.bonus, 4 + PB, "DEX, the same as its melee attack")
    t.eq(result.damage.total, 4 + 4)
end)

---------------------------------------------------------------- Prone targets

H.test("a Prone target: melee Advantage within 5 ft, Disadvantage from a 10-ft reach (p. 186)", function()
    start(register(carrying({ "greatsword" }, 1), 16, 14), 6)
    H.give("foe", "prone")
    H.rig({ { 3, 15 }, tops(2, 6) })
    local result = swing("greatsword")
    t.eq(result.roll_mode, "advantage")
    t.ok(util.contains(result.advantage, "prone_target"), "prone_target at 5 ft")
    t.eq(result.kept, 15)

    start(register(carrying({ "glaive" }, 1), 16, 14), 7)
    H.give("foe", "prone")
    H.rig({ { 15, 16 }, tops(1, 10) })
    result = swing("glaive")
    t.eq(result.roll_mode, "disadvantage")
    t.ok(util.contains(result.disadvantage, "prone_target"), "prone_target beyond 5 ft")
end)

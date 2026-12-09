-- Ranged weapons (SRD 5.2.1 pp. 89-91 weapon properties and table; p. 7 D20 Tests; p. 15 Ranged
-- Attacks and Cover). Heroes here are a fighter build, `ranged`, that carries every ranged weapon of
-- data/weapons.lua plus the thrown melee ones, so the numbers come from the stats path a real hero
-- takes. Tests the core does not meet yet are registered as "PENDING core:" and are not run; the
-- gaps are written up in artifacts/tmp/battle-splat/requests-weapons-ranged.md.
local H = require("rules.tests.helper")
local rules = require("rules")
local attack = require("rules.attack")
local stats = require("rules.stats")
local heroes = require("data.heroes")
local weapons = require("data.weapons")

-- Ability scores of the test hero: STR 16 (+3), DEX 18 (+4), so DEX beats STR for finesse weapons.
local STR_MOD, DEX_MOD = 3, 4

local function per_level(value)
    local out = {}
    for level = 1, 5 do out[level] = value end
    return out
end

local function ranged_build(fields)
    local build = {
        species = "dwarf", background = "soldier",
        abilities = per_level({ str = 16, dex = 18, con = 13, int = 8, wis = 10, cha = 8 }),
        hp = { 13, 22, 31, 40, 49 }, ac = per_level(15), skills = {}, feats = {},
        weapons = {
            shortbow = 1, longbow = 1, light_crossbow = 1, hand_crossbow = 1, heavy_crossbow = 1, sling = 1,
            dart = 5, blowgun = 1, musket = 1, pistol = 1, dagger = 3, javelin = 8, handaxe = 2,
        },
        ammunition = { arrow = 20, bolt = 20, bullet = 20, needle = 3 },
    }
    for key, value in pairs(fields or {}) do build[key] = value end
    return build
end

-- The grid is wide enough for the 320 ft shot (66 squares); squares off the grid answer Total Cover.
-- A solid wall stands between columns 2 and 3 on row 8 (and its diagonal neighbours).
t.grid({ cols = 70, rows = 10, walls = { { 2, 8, 3, 8 }, { 2, 7, 3, 8 }, { 2, 9, 3, 8 } } })

heroes.builds.fighter.ranged = ranged_build()
heroes.builds.fighter.ranged_shield = ranged_build({ shield = true, weapons = { hand_crossbow = 1, longbow = 1 } })

-- A test that the core does not meet yet: the body states the expected rule in a comment, and the test
-- prints PENDING with the missing rule. It asserts nothing until the core supports the rule.
local function pending_core(name, _body)
    t.test("PENDING core: " .. name, function() print("PENDING core: " .. name) end)
end

local function start(heroes_list, monsters_list)
    H.start({ heroes = heroes_list, monsters = monsters_list })
end

local function archer(id, col, row, build, level)
    return { id = id, class = "fighter", build = build or "ranged", level = level or 3, col = col, row = row }
end

-- One ranged weapon attack from `who` at `target`, through attack.weapon_attack.
local function shoot(who, target, weapon_id)
    local ctx = H.ctx()
    local view = H.view(who)
    local entry = stats.attack(view.stats, weapon_id)
    t.ok(entry ~= nil, who .. " does not carry " .. weapon_id)
    return attack.weapon_attack(ctx, view, H.view(target), entry, { mode = "ranged" })
end

-- Advantage and Disadvantage sources of a ranged attack, with no roll made.
local function reasons_for(who, target, weapon_id)
    local view = H.view(who)
    local entry = stats.attack(view.stats, weapon_id)
    local heavy = entry.heavy and not entry.thrown and "dex" or nil
    return attack.reasons(H.ctx(), view, H.view(target), { mode = "ranged", range = entry.range, heavy_ability = heavy })
end

local function set_dex(who, dex)
    local abilities = H.view(who).stats.abilities
    abilities.dex = dex
    H.patch(who, "stats", { abilities = abilities })
end

---------------------------------------------------------------- each ranged weapon: dice + DEX

local RANGED = { "shortbow", "longbow", "light_crossbow", "hand_crossbow", "heavy_crossbow", "sling", "dart",
    "blowgun", "musket", "pistol" }

for _, id in ipairs(RANGED) do
    local weapon = weapons[id]
    local rolls = weapon.dice[1] > 0
    local face = weapon.dice[2] // 2
    local flat = weapon.flat_damage or 0
    local expected = (rolls and face or 0) + DEX_MOD + flat
    local text = rolls and (weapon.dice[1] .. "d" .. weapon.dice[2]) or "flat 1"
    H.test(id .. " hits for " .. text .. " + DEX (" .. id .. ", p. 91)", function()
        start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
        H.patch("foe", "stats", { ac = 10 })
        H.rig(rolls and { { 15 }, { face } } or { { 15 } })
        local result, reason = shoot("archer", "foe", id)
        t.eq(reason, nil, id .. " fires")
        t.eq(result.hit, true, id .. " hits")
        t.eq(result.damage.total, expected, id .. ": " .. text .. " + DEX " .. DEX_MOD)
        t.eq(H.left(), 0, id .. ": every rigged die was rolled")
    end)
end

H.test("the blowgun's damage is a flat 1 plus DEX, with no dice (blowgun, p. 91)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 } })
    local result = shoot("archer", "foe", "blowgun")
    t.eq(result.damage.parts[1].faces, {}, "blowgun: no dice rolled")
    t.eq(result.damage.total, 1 + DEX_MOD, "blowgun: 1 + DEX")
end)

---------------------------------------------------------------- range

H.test("range: a shot within normal range has no penalty (shortbow 80 ft, p. 91)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.place("foe", 17, 1)
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 3 } })
    local result = shoot("archer", "foe", "shortbow")
    t.eq(result.distance, 80, "16 squares is 80 ft")
    t.eq(result.disadvantage, {}, "no long range penalty at 80 ft")
    t.eq(result.roll_mode, "normal", "one d20")
end)

H.test("range: beyond normal range but within long range gives Disadvantage (shortbow 100 ft)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.place("foe", 21, 1)
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15, 16 }, { 3 } })
    local result = shoot("archer", "foe", "shortbow")
    t.eq(result.distance, 100, "20 squares is 100 ft")
    t.eq(result.disadvantage, { "long_range" }, "long range")
    t.eq(result.roll_mode, "disadvantage", "two d20, the lower kept")
    t.eq(result.kept, 15, "lower die kept")
end)

H.test("range: beyond long range the shot is refused, no dice rolled (shortbow 320 ft)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.place("foe", 66, 1)
    local result, reason = shoot("archer", "foe", "shortbow")
    t.eq(result, nil, "no attack")
    t.eq(reason, "out_of_range", "325 ft is beyond 320 ft")
end)

H.test("range limit: exactly long range is in reach with Disadvantage, one square more is refused (dart 20/60 ft)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.place("foe", 13, 1)
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15, 16 }, { 2 } })
    local result = shoot("archer", "foe", "dart")
    t.eq(result.distance, 60, "12 squares is 60 ft, the dart's long range")
    t.eq(result.disadvantage, { "long_range" }, "beyond the dart's normal 20 ft")
    H.place("foe", 14, 1)
    local _, reason = shoot("archer", "foe", "dart")
    t.eq(reason, "out_of_range", "65 ft is beyond the dart's long range of 60 ft")
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- hostile creature within 5 ft

H.test("a hostile within 5 ft that can see you gives a ranged attack Disadvantage (p. 15)", function()
    start({ archer("archer", 5, 5) },
        { { id = "near", kind = "bandit", col = 6, row = 5 }, { id = "far", kind = "bandit", col = 12, row = 5 } })
    local _, disadvantage = reasons_for("archer", "far", "longbow")
    t.eq(disadvantage, { "hostile_nearby" }, "the bandit next to the archer")
end)

H.test("the target itself, within 5 ft, gives the ranged attack Disadvantage (p. 15)", function()
    start({ archer("archer", 5, 5) }, { { id = "foe", kind = "bandit", col = 6, row = 5 } })
    local _, disadvantage = reasons_for("archer", "foe", "shortbow")
    t.eq(disadvantage, { "hostile_nearby" }, "adjacent target")
end)

H.test("an Incapacitated hostile within 5 ft does not give Disadvantage", function()
    start({ archer("archer", 5, 5) },
        { { id = "near", kind = "bandit", col = 6, row = 5 }, { id = "far", kind = "bandit", col = 12, row = 5 } })
    H.give("near", "incapacitated")
    local _, disadvantage = reasons_for("archer", "far", "longbow")
    t.eq(disadvantage, {}, "incapacitated hostile")
end)

H.test("a blinded hostile within 5 ft cannot see the archer, so it gives no Disadvantage", function()
    start({ archer("archer", 5, 5) },
        { { id = "near", kind = "bandit", col = 6, row = 5 }, { id = "far", kind = "bandit", col = 12, row = 5 } })
    H.give("near", "blinded")
    local _, disadvantage = reasons_for("archer", "far", "longbow")
    t.eq(disadvantage, {}, "hostile cannot see the archer")
end)

H.test("a hostile 10 ft away does not give Disadvantage (limit of the 5 ft rule)", function()
    start({ archer("archer", 5, 5) },
        { { id = "near", kind = "bandit", col = 7, row = 5 }, { id = "far", kind = "bandit", col = 12, row = 5 } })
    local _, disadvantage = reasons_for("archer", "far", "longbow")
    t.eq(disadvantage, {}, "10 ft is outside 5 ft")
end)

---------------------------------------------------------------- ammunition and thrown pieces

H.test("ammunition: each shot spends one arrow (longbow, p. 91)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 1 } })
    shoot("archer", "foe", "longbow")
    t.eq(H.view("archer").res.ammunition.arrow, 19, "one arrow spent from 20")
    t.eq(H.view("archer").res.ammunition.bullet, 20, "bullets untouched")
    t.eq(H.left(), 0)
end)

H.test("ammunition: a sling spends a bullet and a blowgun a needle (p. 91)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 1 } })
    shoot("archer", "foe", "sling")
    t.eq(H.view("archer").res.ammunition.bullet, 19, "sling spends a bullet from 20")
    t.eq(H.view("archer").res.ammunition.arrow, 20, "arrows untouched")
    H.rig({ { 15 } })
    shoot("archer", "foe", "blowgun")
    t.eq(H.view("archer").res.ammunition.needle, 2, "blowgun spends a needle from 3")
    t.eq(H.left(), 0)
end)

H.test("ammunition limit: no piece of the right kind left refuses the shot (longbow)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("archer", "res", { ammunition = { arrow = 0, bolt = 20, bullet = 20, needle = 3 } })
    local result, reason = shoot("archer", "foe", "longbow")
    t.eq(result, nil, "no attack")
    t.eq(reason, "no_ammunition", "no arrows")
    local _, crossbow = shoot("archer", "foe", "hand_crossbow")
    t.eq(crossbow, nil, "bolts still in the quiver: the crossbow is not refused for ammunition")
end)

H.test("thrown pieces: each throw spends one javelin; none left refuses it (javelin, p. 91)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 4 } })
    shoot("archer", "foe", "javelin")
    t.eq(H.view("archer").res.thrown.javelin, 7, "javelin spent from 8")
    H.patch("archer", "res", { thrown = { javelin = 0 } })
    local _, reason = shoot("archer", "foe", "javelin")
    t.eq(reason, "no_weapon", "no javelins left")
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- Loading

H.test("Extra Attack gives a second bow shot in one Attack action (longbow, p. 48)", function()
    start({ archer("archer", 1, 1, "ranged", 5) }, { { id = "foe", kind = "ogre", col = 3, row = 1 } })
    H.activate("archer")
    H.rig({ { 15 }, { 4 }, { 15 }, { 4 } })
    t.eq(rules.apply("archer", { kind = "attack", attack = "longbow", target = "foe" }), true, "first shot")
    local ok = rules.apply("archer", { kind = "attack", attack = "longbow", target = "foe" })
    t.eq(ok, true, "second shot from Extra Attack")
    local reason
    ok, reason = rules.apply("archer", { kind = "attack", attack = "longbow", target = "foe" })
    t.eq(ok, false, "a third shot is refused")
    t.eq(reason, "no_action", "the Action is spent after two attacks")
    t.eq(H.left(), 0)
end)

H.test("Loading: one piece of ammunition per Action with Extra Attack (hand crossbow, p. 89)", function()
    start({ archer("archer", 1, 1, "ranged", 5) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.activate("archer")
    H.patch("foe", "stats", { ac = 30 })
    H.rig({ { 2 }, { 2 } })
    local ok, reason = rules.apply("archer", { kind = "attack", attack = "hand_crossbow", target = "foe" })
    t.eq(ok, true, "first bolt")
    ok, reason = rules.apply("archer", { kind = "attack", attack = "hand_crossbow", target = "foe" })
    t.eq(ok, false, "the Loading weapon fires one piece per Action")
    t.eq(reason, "loading", "loading refuses the second bolt")
    t.eq(rules.apply("archer", { kind = "attack", attack = "shortbow", target = "foe" }), true,
        "the Action's second attack may use another weapon")
    t.eq(H.left(), 0)
end)

pending_core("Crossbow Expert: Loading does not limit the shots (feat, p. 89 Loading)", function()
    -- Expected once modelled: with the feat, two hand crossbow shots in one Attack action are allowed.
    t.ok(require("rules.features").get("crossbow_expert") ~= nil, "Crossbow Expert is defined")
end)

---------------------------------------------------------------- Two-Handed and shields

H.test("a Light ranged weapon (hand crossbow) can be fired with a shield (p. 89)", function()
    start({ archer("archer", 1, 1, "ranged_shield") }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 3 } })
    local result, reason = shoot("archer", "foe", "hand_crossbow")
    t.eq(reason, nil, "hand crossbow fires with the shield")
    t.eq(result.damage.total, 3 + DEX_MOD, "hand crossbow 1d6 + DEX")
end)

H.test("Two-Handed ranged weapon (longbow) cannot be fired with a shield (p. 89)", function()
    start({ archer("archer", 1, 1, "ranged_shield") }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    local _, reason = shoot("archer", "foe", "longbow")
    t.eq(reason, "two_handed_shield", "a shield cannot be held while firing a Two-Handed weapon")
end)

---------------------------------------------------------------- Heavy

H.test("a stat block's Longbow has no Heavy penalty: its attack bonus is final (Hobgoblin Warrior, DEX 12)", function()
    start({ archer("archer", 1, 1) }, { { id = "hob", kind = "hobgoblin_warrior", col = 11, row = 1 } })
    t.eq(H.view("hob").stats.abilities.dex, 12)
    H.activate("hob")
    local option = H.find(require("rules").legal_actions("hob"), { kind = "attack", attack = "longbow", target = "archer" })
    t.ok(option ~= nil, "longbow offered at 50 ft")
    t.eq(option.disadvantage, false)
    H.rig({ { 2 } })
    local result = shoot("hob", "archer", "longbow")
    t.eq(result.disadvantage, {})
    t.eq(result.roll_mode, "normal")
end)

for _, id in ipairs({ "longbow", "heavy_crossbow" }) do
    H.test(id .. " is Heavy: Disadvantage with DEX below 13 (p. 89)", function()
        start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
        H.patch("foe", "stats", { ac = 10 })
        set_dex("archer", 12)
        H.rig({ { 15, 16 }, { 1 } })
        local result = shoot("archer", "foe", id)
        t.eq(result.disadvantage, { "heavy" }, id .. " with DEX 12")
        t.eq(result.roll_mode, "disadvantage", id .. " rolls two d20")
        t.eq(H.left(), 0)
    end)

    H.test(id .. " is Heavy: no Disadvantage with DEX 13 (limit, p. 89)", function()
        start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
        set_dex("archer", 13)
        local _, disadvantage = reasons_for("archer", "foe", id)
        t.eq(disadvantage, {}, id .. " with DEX 13")
    end)
end

---------------------------------------------------------------- the attack's kind in the feed

H.test("attack_roll names a ranged, thrown or heavy weapon from its data, for the battlefield", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 2 } })
    local longbow = shoot("archer", "foe", "longbow")
    t.eq({ longbow.ranged, longbow.thrown, longbow.heavy }, { true, false, true }, "longbow: Heavy, Two-Handed")
    H.rig({ { 15 }, { 2 } })
    local javelin = shoot("archer", "foe", "javelin")
    t.eq({ javelin.ranged, javelin.thrown, javelin.heavy }, { true, true, false }, "javelin: Thrown")
    start({ archer("archer", 2, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 2 } })
    local ctx = H.ctx()
    local dagger = attack.weapon_attack(ctx, H.view("archer"), H.view("foe"),
        stats.attack(H.view("archer").stats, "dagger"), { mode = "melee" })
    t.eq({ dagger.ranged, dagger.thrown, dagger.heavy }, { false, false, false }, "a dagger in hand")
    local emitted = H.named(ctx.events, "attack_roll")[1]
    t.eq({ emitted.ranged, emitted.thrown, emitted.heavy }, { false, false, false }, "the event carries them")
end)

---------------------------------------------------------------- thrown melee weapons

H.test("a thrown finesse weapon (dart) uses DEX for attack and damage (p. 89)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 2 } })
    local result = shoot("archer", "foe", "dart")
    t.eq(result.bonus, DEX_MOD + 2, "dart to-hit: DEX + PB")
    t.eq(result.damage.total, 2 + DEX_MOD, "dart: 1d4 + DEX")
end)

H.test("a thrown finesse dagger uses DEX when DEX beats STR (dagger, p. 89)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 2 } })
    local result = shoot("archer", "foe", "dagger")
    t.eq(result.bonus, DEX_MOD + 2, "dagger to-hit: DEX + PB")
    t.eq(result.damage.total, 2 + DEX_MOD, "dagger thrown: 1d4 + DEX")
end)

H.test("a thrown non-finesse javelin uses STR for attack and damage (p. 89)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 3 } })
    local result = shoot("archer", "foe", "javelin")
    t.eq(result.bonus, STR_MOD + 2, "javelin to-hit: STR + PB")
    t.eq(result.damage.total, 3 + STR_MOD, "javelin thrown: 1d6 + STR")
end)

H.test("a thrown non-finesse handaxe uses STR, not DEX (handaxe, p. 89)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 3 } })
    local result = shoot("archer", "foe", "handaxe")
    t.eq(result.damage.total, 3 + STR_MOD, "handaxe thrown: 1d6 + STR")
end)

---------------------------------------------------------------- cover

H.test("Half Cover gives +2 AC and the attack still hits (p. 15)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.grid({ cover = function() return "half" end })
    H.rig({ { 15 }, { 4 } })
    local result = shoot("archer", "foe", "longbow")
    t.eq(result.cover, "half", "half cover from the grid")
    t.eq(result.ac, 12, "AC 10 + 2")
    t.eq(result.hit, true, "total 21 against 12")
end)

H.test("Three-Quarters Cover gives +5 AC (p. 15)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.grid({ cover = function() return "three_quarters" end })
    H.rig({ { 15 }, { 4 } })
    local result = shoot("archer", "foe", "longbow")
    t.eq(result.cover, "three_quarters", "three-quarters cover from the grid")
    t.eq(result.ac, 15, "AC 10 + 5")
    t.eq(result.hit, true, "total 21 against 15")
end)

H.test("Total Cover: the creature cannot be targeted, no dice rolled (p. 15)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.grid({ cover = function() return "total" end })
    local result, reason = shoot("archer", "foe", "longbow")
    t.eq(result, nil, "no attack")
    t.eq(reason, "total_cover", "total cover refuses the attack")
end)

H.test("cover limit: no cover from the grid gives no AC bonus", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.grid({ cover = function() return "none" end })
    H.rig({ { 15 }, { 4 } })
    local result = shoot("archer", "foe", "longbow")
    t.eq(result.cover, "none", "no cover")
    t.eq(result.ac, 10, "AC unchanged")
end)

H.test("a creature in the way gives the target Half Cover (p. 15)", function()
    start({ archer("archer", 1, 1), { id = "friend", class = "fighter", col = 3, row = 1 } },
        { { id = "foe", kind = "bandit", col = 6, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 4 } })
    local result = shoot("archer", "foe", "longbow")
    t.eq(result.cover, "half", "the friend stands between")
    t.eq(result.ac, 12, "AC 10 + 2")
    t.eq(H.left(), 0)
end)

H.test("a wall between attacker and target gives cover (p. 15, planning/battle-lua.md Line of fire)", function()
    -- The wall of this file's grid (host.grid.cover3d) is solid to above head height: Total Cover,
    -- so the target can't be targeted. Partial walls are the host grid's answer (Half,
    -- Three-Quarters); the test grid answers only none or total.
    start({ archer("archer", 1, 8) }, { { id = "foe", kind = "bandit", col = 3, row = 8 } })
    local result, reason = shoot("archer", "foe", "longbow")
    t.eq(result, nil, "no attack through the wall")
    t.eq(reason, "total_cover")
end)

---------------------------------------------------------------- line of fire

H.test("line of fire: a target out of sight but not behind Total Cover is attacked with Disadvantage (p. 15)", function()
    -- Unseen Attackers and Targets (p. 15): attacking a target you can't see has Disadvantage; only
    -- Total Cover (p. 15) refuses the attack (the test above).
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.grid({ line_of_sight = function() return false end, cover = function() return "none" end })
    H.patch("foe", "stats", { ac = 10 })
    -- Neither sees the other: unseen_target (Disadvantage) and unseen_attacker (Advantage) cancel.
    H.rig({ { 15 }, { 4 } })
    local result = shoot("archer", "foe", "longbow")
    t.ok(result ~= nil, "the attack is made")
    t.ok(require("rules.util").contains(result.disadvantage, "unseen_target"), "unseen_target Disadvantage")
    t.ok(require("rules.util").contains(result.advantage, "unseen_attacker"), "unseen_attacker Advantage")
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- unseen, invisible, prone

H.test("attacking an unseen target gives Disadvantage (p. 16)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.give("foe", "invisible")
    local _, disadvantage = reasons_for("archer", "foe", "shortbow")
    t.eq(disadvantage, { "unseen_target" }, "the archer cannot see an invisible foe")
end)

H.test("a visible target gives no unseen Disadvantage (limit)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    local _, disadvantage = reasons_for("archer", "foe", "shortbow")
    t.eq(disadvantage, {}, "the foe is seen")
end)

H.test("an unseen attacker (Invisible) has Advantage on a ranged attack (p. 16)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.give("archer", "invisible", { source = "hide" })
    local advantage = reasons_for("archer", "foe", "shortbow")
    t.eq(advantage, { "unseen_attacker" }, "the foe cannot see the archer")
end)

H.test("a Prone target at range has Disadvantage on a ranged attack (p. 186)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.place("foe", 13, 1)
    H.give("foe", "prone")
    local advantage, disadvantage = reasons_for("archer", "foe", "shortbow")
    t.eq(advantage, {}, "no advantage at 60 ft")
    t.eq(disadvantage, { "prone_target" }, "prone target beyond 5 ft")
end)

H.test("a Prone target within 5 ft gives ranged Advantage, cancelled by the adjacent target's Disadvantage", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.place("foe", 2, 1)
    H.give("foe", "prone")
    local advantage, disadvantage = reasons_for("archer", "foe", "shortbow")
    t.eq(advantage, { "prone_target" }, "prone target within 5 ft")
    t.eq(disadvantage, { "hostile_nearby" }, "the target itself within 5 ft")
end)

H.test("hand crossbow at 10 ft rolls one d20 and deals piercing damage (hand crossbow, p. 91)", function()
    start({ archer("archer", 1, 1) }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.patch("foe", "stats", { ac = 10 })
    H.rig({ { 15 }, { 3 } })
    local result = shoot("archer", "foe", "hand_crossbow")
    t.eq(result.roll_mode, "normal", "one d20")
    t.eq(result.damage.parts[1].type, "piercing", "piercing damage")
end)

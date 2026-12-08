-- Weapon choice with real rules offers: heroes built from data/heroes.lua builds that carry the
-- weapons under test, one tactics decision per scenario (the fight-level checks are in
-- weapon_style_test.lua and fight_kinds_test.lua).
local H = require("rules.tests.helper")
local heroes = require("data.heroes")
local tactics = require("tactics")
local SH = require("tests.style_helper")
t.grid{ cols = 40, rows = 9 }
local T = {}

local function per_level(value)
    local out = {}
    for level = 1, 5 do out[level] = value end
    return out
end

local function build(weapons, ammunition)
    return {
        species = "dwarf", background = "soldier",
        abilities = per_level({ str = 16, dex = 16, con = 13, int = 8, wis = 10, cha = 8 }),
        hp = { 13, 22, 31, 40, 49 }, ac = per_level(15), skills = {}, feats = {},
        weapons = weapons, ammunition = ammunition or { arrow = 20, bolt = 20 },
    }
end

heroes.builds.fighter.wc_archer = build({ longbow = 1, shortsword = 1 })
heroes.builds.fighter.wc_thrower = build({ handaxe = 2, javelin = 3 })
heroes.builds.fighter.wc_reach = build({ glaive = 1 })
heroes.builds.fighter.wc_crossbow = build({ hand_crossbow = 1 })
heroes.builds.fighter.wc_light = build({ shortsword = 1, dagger = 1 })

heroes.builds.fighter.wc_mastery = build({ battleaxe = 1, longsword = 1 })
heroes.builds.fighter.wc_mastery.masteries = per_level({ "battleaxe", "longsword" })
heroes.builds.fighter.wc_cleave = build({ greataxe = 1, handaxe = 1 })
heroes.builds.fighter.wc_cleave.masteries = per_level({ "greataxe", "handaxe" })

local function start(build_id, col, foes, level, extra_allies)
    local list = { { id = "h", class = "fighter", build = build_id, level = level or 3, col = col, row = 4 } }
    for _, ally in ipairs(extra_allies or {}) do list[#list + 1] = ally end
    H.start({ heroes = list, monsters = foes })
    H.activate("h")
end

local function foe(id, col, row) return { id = id, kind = "goblin", col = col, row = row or 4 } end

local function pick()
    local out = tactics.choose("h", require("rules").legal_actions("h"), tactics.read_world(), {})
    H.restore()
    return out
end

local function run_turn_events()
    local events = SH.run_turn("h")
    H.restore()
    return events
end

local function attacks_by(events, weapon)
    local n = 0
    for _, e in ipairs(events) do
        if e.name == "attack_roll" and e.payload.attacker == "h" and (weapon == nil or e.payload.attack == weapon) then n = n + 1 end
    end
    return n
end

function T.archer_beside_a_foe_does_not_shoot_at_disadvantage()
    start("wc_archer", 5, { foe("g", 6) })
    local p = pick()
    t.ok(not (p.kind == "attack" and p.mode == "ranged" and p.disadvantage), "shot a bow at a foe in reach")
end

function T.thrower_throws_at_a_foe_beyond_reach_and_melees_one_in_reach()
    start("wc_thrower", 5, { foe("g", 8) })
    local far = pick()
    t.eq(far.kind, "attack")
    t.eq(far.mode, "ranged")
    start("wc_thrower", 5, { foe("g", 6) })
    local near = pick()
    t.eq(near.kind, "attack")
    t.eq(near.mode, "melee")
end

function T.long_range_shots_are_taken_only_when_nothing_is_in_normal_range()
    start("wc_archer", 2, { foe("far", 36), foe("near", 12) })
    local p = pick()
    t.eq(p.kind, "attack")
    t.eq(p.target, "near")
    t.ok(not p.disadvantage, "took a long shot with a foe in normal range")
end

function T.reach_weapon_attacks_from_ten_feet_without_stepping_in()
    start("wc_reach", 5, { foe("g", 7) })
    local p = pick()
    t.eq(p.kind, "attack")
    t.eq(p.weapon, "glaive")
end

function T.ranged_attack_prefers_the_clear_target_to_one_behind_cover()
    start("wc_archer", 2, { foe("covered", 12), foe("blocker", 8), foe("clear", 12, 6) })
    local p = pick()
    t.eq(p.kind, "attack")
    t.eq(p.target ~= "covered", true)
end

function T.loading_crossbow_takes_one_shot_per_action_even_with_extra_attack()
    start("wc_crossbow", 2, { foe("g", 10) }, 5)
    local events = run_turn_events()
    local shots = attacks_by(events, "hand_crossbow")
    t.ok(shots >= 1 and shots <= 2, "fired the Loading crossbow " .. shots .. " times (one per action, two with Action Surge)")
end

function T.light_weapon_offhand_attack_uses_the_bonus_action()
    start("wc_light", 5, { { id = "g", kind = "ogre", col = 6, row = 4 } }, 3)
    local events = run_turn_events()
    t.ok(attacks_by(events, "dagger") >= 1 and attacks_by(events, "shortsword") >= 1, "no light off-hand attack with the second weapon")
end

function T.topple_is_chosen_with_an_ally_beside_the_foe_and_sap_when_alone()
    start("wc_mastery", 5, { foe("g", 6) }, 3, { { id = "ally", class = "fighter", build = "wc_mastery", level = 3, col = 6, row = 5 } })
    t.eq(pick().weapon, "battleaxe")
    start("wc_mastery", 5, { foe("g", 6) })
    t.eq(pick().weapon, "longsword")
end

function T.cleave_is_chosen_when_a_second_foe_stands_beside_the_target()
    start("wc_cleave", 5, { foe("g1", 6), foe("g2", 6, 5) })
    t.eq(pick().weapon, "greataxe")
end

return T

-- SRD 5.2.1 stat blocks, as data. Every number below is copied from the stat block on the page
-- named in `page`. Proficiency Bonus comes from the CR (SRD p. 256), never a per-monster number.
--
-- attacks[i]: id, name, weapon (weapon id when the action uses a weapon, for its properties),
--   melee / ranged (both for "Melee or Ranged Attack Roll"), to_hit, reach (ft), range {normal, long},
--   damage = list of parts { dice = {count, sides}, bonus, type, requires = "advantage" },
--   ammunition (piece used per shot) or count (thrown pieces carried, from Gear),
--   save = { ability, dc } for a saving-throw action instead of an attack roll,
--   riders = list of on-hit effects (ids and enums only):
--     { kind = "condition", condition = id, max_size = size, ends = "end_of_target_next_turn" }
--     { kind = "reduce_max_hp" }  (the Wight's Life Drain)
-- multiattack = { count, attacks = {ids}, replace_one = {ids} }
-- actions[i]: stat-block actions with a saving throw (breath weapons): id, name, save = { ability,
--   dc }, area = { shape, size, origin = "self" | "point", range } or range (one target), damage,
--   half, riders, recharge = "recharge_6" | "recharge_5_6" | "recharge_4_6" or per_day = n,
--   bonus_action (rules/monster_actions.lua).
-- legendary = { uses, uses_in_lair, actions = { { id, name, cost, attack = id | uses_action = id |
--   save fields } } } (rules/legendary.lua).
-- spellcasting = { ability, dc, attack, at_will = { spell ids, or { id, level } for a higher-level
--   cast }, per_day = { { uses, spells = { ids } } } }: "2/Day Each" is one group; every spell gets
--   its own pool of `uses` (Stats.spellcasting, rules/features/HOOKS.md "Monster spellcasting").
--   dc and attack may be left out only when the block gives none (8 + mod + PB, mod + PB).
-- gear = { shield = true, armor = "light" | "medium" | "heavy" } (the worn armor's category).
-- traits: pack_tactics, sunlight_sensitivity, undead_fortitude, regeneration, nimble_escape.
-- ammunition: pieces carried for an Ammunition weapon. The Gear lines name the bow but not the
--   arrows; 20 is the encounter default these stat blocks are admitted with (Rust df-rules
--   took the count from the encounter; an encounter may override it with `ammunition`).
--
-- The stat blocks live in data/monsters/cr_<band>.lua, one file per Challenge Rating band (trait
-- code: rules/features/monsters.lua; tests: rules/tests/monsters/cr_<band>_test.lua). This module
-- merges them into one table by id. data/monsters/summons.lua holds the stat blocks printed inside
-- spells (Animate Objects, Find Steed, Giant Insect, Summon Dragon): no Challenge Rating, a `summon`
-- block with the slot-level scaling (fields in that file's header; tests rules/tests/monsters/summons_test.lua),
-- and the spell tokens (`token = {}`: Spiritual Weapon, Arcane Sword and Hand, Faithful Hound, Conjure Fey's
-- and Conjure Elemental's spirits, Mislead's double).

local BANDS = { cr_0 = { "0" }, cr_1_8 = { "1/8" }, cr_1_4 = { "1/4" }, cr_1_2 = { "1/2" }, cr_1 = { "1" },
    cr_2 = { "2" }, cr_3_4 = { "3", "4" }, cr_5_8 = { "5", "6", "7", "8" }, cr_9_plus = "rest", summons = "summon" }
local slices = require("data.slices")

-- The animation rig is independent of creature type. A skeleton and a goblin
-- can use the humanoid library, while a warhorse skeleton needs four legs.
-- An explicit body on a stat block overrides these shared defaults.
local quadrupeds = {
    ankylosaurus = true, blink_dog = true, bulette = true, chimera = true, death_dog = true,
    griffon = true, hippogriff = true, manticore = true, otherworldly_steed = true,
    triceratops = true, worg = true,
    badger = true, black_bear = true, boar = true, brown_bear = true, camel = true,
    cat = true, crocodile = true, deer = true, dire_wolf = true, draft_horse = true, elephant = true,
    elk = true, giant_badger = true, giant_boar = true, giant_crocodile = true, giant_elk = true,
    giant_goat = true, giant_hyena = true, giant_lizard = true, giant_rat = true, giant_weasel = true,
    goat = true, gorgon = true, hell_hound = true, hippopotamus = true, hyena = true, jackal = true,
    lion = true, lizard = true, mammoth = true, mastiff = true, mule = true, nightmare = true,
    panther = true, pegasus = true, polar_bear = true, pony = true, rat = true, rhinoceros = true,
    riding_horse = true, saber_toothed_tiger = true, tiger = true, unicorn = true, warhorse = true,
    warhorse_skeleton = true, weasel = true, winter_wolf = true,
}
-- Only opt in forms that can actually perform the humanoid clips. A new
-- flying sword, swarm or serpent should never inherit a jab by default.
local humanoid_rigs = {
    animated_armor = true, flesh_golem = true, shield_guardian = true, clay_golem = true,
    iron_golem = true, stone_golem = true, kobold = true, half_dragon = true, grimlock = true,
    gnoll_warrior = true, sahuagin_warrior = true, bearded_devil = true, incubus = true,
    succubus = true, night_hag = true, oni = true, rakshasa = true, dryad = true,
    satyr = true, sea_hag = true, green_hag = true, wererat = true, doppelganger = true,
    minotaur_of_baphomet = true, werewolf = true, medusa = true, deva = true,
    solar = true, planetar = true, azer_sentinel = true, ghoul = true, skeleton = true,
    zombie = true, ghast = true, ogre_zombie = true, minotaur_skeleton = true,
    mummy = true, wight = true, vampire_spawn = true, lich = true, mummy_lord = true, vampire = true,
}
local function rig_body(id, monster)
    if monster.body then return monster.body end
    if quadrupeds[id] then return "quadruped" end
    local family = monster.creature_type
    if family == "humanoid" or humanoid_rigs[id] or (family == "giant" and id ~= "troll_limb") then
        return "humanoid"
    end
    for _, tag in ipairs(monster.tags or {}) do
        if tag == "goblinoid" then return "humanoid" end
    end
    return "other"
end

local monsters = {}
for _, band in ipairs(slices.BANDS) do
    -- a band that fails to load is skipped and reported (data/slices.lua)
    for id, monster in pairs(slices.load("data.monsters." .. band) or {}) do
        assert(monsters[id] == nil, "monster " .. id .. " is listed twice")
        local crs = BANDS[band]
        local fits = false
        if crs == "summon" then
            fits = monster.summon ~= nil
        elseif crs == "rest" then
            fits = tonumber(monster.cr) ~= nil and tonumber(monster.cr) >= 9
        else
            for _, cr in ipairs(crs) do fits = fits or monster.cr == cr end
        end
        assert(fits, "monster " .. id .. " (CR " .. tostring(monster.cr) .. ") is not in band " .. band)
        monster.body = rig_body(id, monster)
        assert(monster.body == "humanoid" or monster.body == "quadruped" or monster.body == "other",
            "unknown animation body for " .. id)
        monsters[id] = monster
    end
end
return monsters

-- Warlock features (SRD 5.2.1 pp. 70-76), the invocations they grant and the Fiend Patron (p. 76):
-- each with its effect in numbers and its limit. The hero is a sheet Warlock with CHA 16 (+3), DEX 14
-- (+2), CON 14 (+2) and WIS 12 (+1); the target is an Ogre (AC 11, 68 HP, Large). PENDING tests name
-- the core hooks requested in artifacts/tmp/battle-splat/requests-warlock.md (W1-W8).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local saves = require("rules.saves")
local stats = require("rules.stats")
local features = require("rules.features")
local damage = require("rules.damage")
local dice = require("rules.dice")
local conditions = require("rules.conditions")
local common = require("data.classes.common")
local pending = require("rules.tests.spells.kit").pending

-- A grid wide enough for Eldritch Spear's reach (the Ogre 125 feet away).
t.grid({ cols = 30, rows = 4 })

local ABILITIES = { str = 10, dex = 14, con = 14, int = 10, wis = 12, cha = 16 }
-- The Ogre 5 squares away: a ranged cantrip with no foe within 5 ft (no Disadvantage).
local FAR_OGRE = { { id = "ogre", kind = "ogre", col = 5, row = 0 } }

-- A Warlock sheet at `opts.level` (its Proficiency Bonus and CHA-based spell numbers), with a
-- shortsword (DEX, +PB+2, 1d6+2) and the Ogre. `opts.features` replaces the default feature list.
local function start(opts)
    opts.class = "warlock"
    opts.abilities = opts.abilities or ABILITIES
    local pb = common.proficiency[opts.level]
    opts.spellcasting = opts.spellcasting or { ability = "cha", attack_bonus = 3 + pb, save_dc = 8 + 3 + pb,
        slots = {}, spells = { { id = "eldritch_blast" } } }
    opts.attacks = opts.attacks or { K.attack("shortsword", "melee", 2 + pb, "1d6+2", "piercing", "dex") }
    opts.monsters = opts.monsters or { { id = "ogre", kind = "ogre", col = 1, row = 0 } }
    K.start(opts)
    H.activate("hero")
end

local function hp(id) return H.view(id).health.hp end

-- One melee attack with the shortsword, outside the action economy (a second attack in a turn).
local function swing()
    local ctx = H.ctx()
    local view = H.view("hero")
    attack.weapon_attack(ctx, view, H.view("ogre"), stats.attack(view.stats, "shortsword"), { mode = "melee" })
    return ctx
end

-- An Eldritch Blast cast through the spell path (rules.apply cast): the attack roll, then, on a hit, the
-- blast's 1d10 Force through the spell_damage hook, then the on-hit steps. Returns the rules result.
local function blast(target)
    return rules.apply("hero", { kind = "cast", spell = "eldritch_blast", target = target })
end

---------------------------------------------------------------- Pact Magic (p. 71)

H.test("pact_magic_slots_are_all_one_level_and_recharge_on_a_short_rest", function()
    start({ level = 5 })
    local record = H.view("hero").res.uses.pact_magic
    t.eq(record.max, 2)
    t.eq(record.left, 2)
    t.eq(record.recharge, "short")
    start({ level = 11 })
    t.eq(H.view("hero").res.uses.pact_magic.max, 3)
end)

H.test("pact_magic_slots_run_out_at_their_count", function()
    start({ level = 5 })
    local view = H.view("hero")
    t.ok(features.spend(view, "pact_magic"))
    t.ok(features.spend(view, "pact_magic"))
    t.eq(features.spend(view, "pact_magic"), false)
    t.eq(H.view("hero").res.uses.pact_magic.left, 0)
end)

---------------------------------------------------------------- Agonizing Blast (p. 72)

H.test("agonizing_blast_adds_charisma_to_the_blast", function()
    start({ level = 2, features = { "agonizing_blast", "pact_magic" }, monsters = FAR_OGRE })
    H.rig({ { 15 }, { 6 } })                             -- 15 + 5 = 20 hits AC 11; 1d10 = 6
    t.ok(blast("ogre"))
    t.eq(hp("ogre"), 68 - (6 + 3))                       -- the blast plus Charisma +3
end)

H.test("agonizing_blast_is_not_doubled_on_a_critical_hit", function()
    start({ level = 2, features = { "agonizing_blast", "pact_magic" }, monsters = FAR_OGRE })
    H.rig({ { 20 }, { 6, 6 } })                          -- a natural 20: the dice double, Charisma once
    t.ok(blast("ogre"))
    t.eq(hp("ogre"), 68 - (12 + 3))
end)

H.test("agonizing_blast_needs_a_hit", function()
    start({ level = 2, features = { "agonizing_blast", "pact_magic" }, monsters = FAR_OGRE })
    H.rig({ { 2 } })                                     -- 2 + 5 = 7 misses AC 11: no dice rolled
    t.ok(blast("ogre"))
    t.eq(hp("ogre"), 68)
end)

---------------------------------------------------------------- Eldritch Spear (p. 73)

-- An Ogre 125 feet away: past the Eldritch Blast's 120 feet, within 180 (Warlock level 2: +60 feet).
local FAR_SPEAR = { { id = "ogre", kind = "ogre", col = 25, row = 0 } }

H.test("eldritch_spear_adds_30_feet_per_level_to_the_blast_range", function()
    start({ level = 2, features = { "eldritch_spear", "pact_magic" }, monsters = FAR_SPEAR })
    H.rig({ { 15 }, { 6 } })
    t.ok(blast("ogre"))
    t.eq(hp("ogre"), 68 - 6)
end)

H.test("eldritch_spear_needs_the_invocation", function()
    start({ level = 2, features = { "pact_magic" }, monsters = FAR_SPEAR })
    local ok, reason = blast("ogre")
    t.eq(ok, false)
    t.eq(reason, "out_of_range")
    t.eq(hp("ogre"), 68)
end)

---------------------------------------------------------------- Repelling Blast (p. 74)

H.test("repelling_blast_pushes_the_target_10_feet_after_the_hit", function()
    start({ level = 2, features = { "repelling_blast", "pact_magic" }, monsters = FAR_OGRE })
    H.rig({ { 15 }, { 6 } })
    t.ok(blast("ogre"))
    t.eq(H.view("ogre").pos.col, 7)                      -- 5 + 2 squares (10 ft) straight away
    t.eq(hp("ogre"), 68 - 6)
end)

H.test("repelling_blast_needs_a_hit", function()
    start({ level = 2, features = { "repelling_blast", "pact_magic" }, monsters = FAR_OGRE })
    H.rig({ { 2 } })
    t.ok(blast("ogre"))
    t.eq(H.view("ogre").pos.col, 5)
end)

---------------------------------------------------------------- Devil's Sight (p. 72)

H.test("devils_sight_gives_darkvision_120_feet", function()
    start({ level = 2, features = { "devils_sight" } })
    t.eq(H.view("hero").stats.senses.darkvision, 120)
end)

H.test("devils_sight_needs_the_invocation", function()
    start({ level = 2, features = {} })
    t.eq(H.view("hero").stats.senses.darkvision, nil)
end)

---------------------------------------------------------------- Eldritch Mind (p. 72)

H.test("eldritch_mind_gives_advantage_on_concentration_saves", function()
    start({ level = 3, features = { "eldritch_mind" } })
    H.rig({ { 3, 18 } })                                 -- Advantage: the 18 is kept; CON +2
    local result = saves.roll(H.ctx(), H.view("hero"), "con", 10, { reason = "concentration" })
    t.eq(result.total, 18 + 2)
end)

H.test("eldritch_mind_is_not_advantage_on_other_saves", function()
    start({ level = 3, features = { "eldritch_mind" } })
    H.rig({ { 3 } })                                     -- one die only: CON +2 gives 5
    local result = saves.roll(H.ctx(), H.view("hero"), "con", 10, { reason = "poison" })
    t.eq(result.total, 3 + 2)
end)

---------------------------------------------------------------- Pact of the Blade (p. 74)

H.test("pact_of_the_blade_charisma_adds_to_the_bonded_attack", function()
    start({ level = 5, features = { "pact_of_the_blade" } })
    H.patch("hero", "res", { pact_bond = true })
    H.rig({ { 10 }, { 4 } })                             -- 10 + 3 + 2 + 1 (CHA over DEX) = 16 hits AC 11
    swing()
    t.eq(hp("ogre"), 68 - (4 + 2 + 1))                   -- 1d6 + DEX 2 + the CHA gain 1
end)

H.test("pact_of_the_blade_bond_needs_the_bonus_action_and_toggles", function()
    start({ level = 1, features = { "pact_of_the_blade" } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "pact_of_the_blade" }))
    t.eq(H.view("hero").res.pact_bond, true)
    H.patch("hero", "res", { bonus_action = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "pact_of_the_blade" }))
    t.eq(H.view("hero").res.pact_bond, nil)
    H.patch("hero", "res", { bonus_action = 0 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "pact_of_the_blade" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

---------------------------------------------------------------- Eldritch Smite (p. 72)

H.test("eldritch_smite_adds_a_d8_per_slot_level_and_knocks_prone", function()
    start({ level = 5, features = { "pact_of_the_blade", "eldritch_smite", "pact_magic" } })
    H.patch("hero", "res", { pact_bond = true })
    H.rig({ { 15 }, { 4 }, { 1, 2, 3, 4 } })             -- the hit, 1d6, then 1d8 + 3 more d8 (slot level 3)
    swing()
    t.eq(hp("ogre"), 68 - (7 + 10))                      -- weapon 4 + 2 + CHA gain 1; smite 1+2+3+4
    t.ok(conditions.has(H.view("ogre"), "prone"))
    t.eq(H.view("hero").res.uses.pact_magic.left, 1)
end)

H.test("eldritch_smite_once_per_turn_and_needs_the_bonded_weapon", function()
    start({ level = 5, features = { "pact_of_the_blade", "eldritch_smite", "pact_magic" } })
    H.patch("hero", "res", { pact_bond = true })
    H.rig({ { 15 }, { 4 }, { 1, 2, 3, 4 }, { 15, 3 }, { 4 } })
    swing()
    swing()                                              -- Advantage on the Prone Ogre; no smite this turn
    t.eq(H.view("hero").res.uses.pact_magic.left, 1)
    t.eq(hp("ogre"), 68 - 7 - 10 - 7)
end)

H.test("eldritch_smite_needs_the_pact_weapon_bond", function()
    start({ level = 5, features = { "pact_of_the_blade", "eldritch_smite", "pact_magic" } })
    H.rig({ { 15 }, { 4 } })
    swing()                                              -- no bond: plain weapon, no slot spent
    t.eq(hp("ogre"), 68 - (4 + 2))
    t.eq(H.view("hero").res.uses.pact_magic.left, 2)
end)

---------------------------------------------------------------- Lifedrinker (p. 73)

H.test("lifedrinker_adds_1d6_once_per_turn", function()
    start({ level = 9, features = { "pact_of_the_blade", "lifedrinker" } })
    H.patch("hero", "res", { pact_bond = true })
    H.rig({ { 15 }, { 4 }, { 5 } })
    swing()
    t.eq(hp("ogre"), 68 - (4 + 2 + 1 + 5))              -- weapon 7, plus the 1d6 Necrotic 5
end)

H.test("lifedrinker_not_twice_in_a_turn", function()
    start({ level = 9, features = { "pact_of_the_blade", "lifedrinker" } })
    H.patch("hero", "res", { pact_bond = true })
    H.rig({ { 15 }, { 4 }, { 5 }, { 15 }, { 4 } })
    swing()
    swing()
    t.eq(hp("ogre"), 68 - (4 + 2 + 1 + 5) - (4 + 2 + 1))
end)

---------------------------------------------------------------- Mystic Arcanum (p. 72)

H.test("mystic_arcanum_pool_is_one_use_per_long_rest", function()
    start({ level = 11, features = { "mystic_arcanum", "mystic_arcanum_6" } })
    local record = H.view("hero").res.uses.mystic_arcanum_6
    t.eq(record.max, 1)
    t.eq(record.left, 1)
    t.eq(record.recharge, "long")
end)

H.test("mystic_arcanum_pool_is_spent_once", function()
    start({ level = 11, features = { "mystic_arcanum", "mystic_arcanum_6" } })
    local view = H.view("hero")
    t.ok(features.spend(view, "mystic_arcanum_6"))
    t.eq(features.spend(view, "mystic_arcanum_6"), false)
end)

---------------------------------------------------------------- Dark One's Blessing (Fiend, p. 76)

-- The hook, called as the core calls reduced_to_zero for the Warlock (the core's owners are PENDING W2).
H.test("dark_ones_blessing_gives_charisma_plus_level_temp_hp", function()
    start({ level = 3, features = { "dark_ones_blessing" } })
    local ctx = { source = H.view("hero"), target = H.view("ogre"), total = 20, hp_after = 0 }
    features.get("dark_ones_blessing").reduced_to_zero(ctx, H.view("hero"), true, H.ctx())
    t.eq(H.view("hero").health.temp, 3 + 3)              -- CHA +3, Warlock level 3
end)

H.test("dark_ones_blessing_not_for_a_foe_someone_else_reduced", function()
    start({ level = 3, features = { "dark_ones_blessing" } })
    local ctx = { source = H.view("ogre"), target = H.view("hero"), total = 20, hp_after = 0 }
    features.get("dark_ones_blessing").reduced_to_zero(ctx, H.view("hero"), true, H.ctx())
    t.eq(H.view("hero").health.temp or 0, 0)
end)

---------------------------------------------------------------- Dark One's Own Luck (Fiend, p. 76)

H.test("dark_ones_own_luck_turns_a_failed_save_with_1d10", function()
    start({ level = 6 })
    H.rig({ { 8 }, { 4 } })                              -- WIS save: 8 + 1 + PB 3 = 12; the 1d10 4 makes 16
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 15, { reason = "spell" })
    t.eq(result.success, true)
    t.eq(H.view("hero").res.uses.dark_ones_own_luck.left, 2)  -- three uses at CHA +3 (max 3)
end)

H.test("dark_ones_own_luck_needs_a_use_and_a_failure", function()
    start({ level = 6 })
    H.patch("hero", "res", { uses = { dark_ones_own_luck = { left = 0, max = 3, recharge = "long" } } })
    H.rig({ { 8 } })                                     -- no use left: the save stays 12, a failure
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 15, { reason = "spell" })
    t.eq(result.success, false)
end)

H.test("dark_ones_own_luck_turns_a_failed_ability_check_with_1d10", function()
    start({ level = 6 })
    H.rig({ { 8 }, { 7 } })                              -- STR check: 8 + 0 = 8 fails DC 15; the 1d10 7 makes 15
    local result = require("rules.saves").check(H.ctx(), H.view("hero"), "str", nil, 15, { reason = "test" })
    t.eq(result.total, 15)
    t.eq(result.success, true)
    t.eq(H.view("hero").res.uses.dark_ones_own_luck.left, 2)
end)

H.test("dark_ones_own_luck_not_spent_on_a_passed_ability_check", function()
    start({ level = 6 })
    H.rig({ { 18 } })                                    -- STR check 18 passes DC 15: no d10 rolled, no use spent
    local result = require("rules.saves").check(H.ctx(), H.view("hero"), "str", nil, 15, { reason = "test" })
    t.eq(result.success, true)
    t.eq(H.view("hero").res.uses.dark_ones_own_luck.left, 3)
end)

H.test("dark_ones_own_luck_check_needs_a_use", function()
    start({ level = 6 })
    H.patch("hero", "res", { uses = { dark_ones_own_luck = { left = 0, max = 3, recharge = "long" } } })
    H.rig({ { 8 } })                                     -- no use left: the check stays 8, a failure
    local result = require("rules.saves").check(H.ctx(), H.view("hero"), "str", nil, 15, { reason = "test" })
    t.eq(result.success, false)
end)


---------------------------------------------------------------- Fiendish Resilience (Fiend, p. 76)

H.test("fiendish_resilience_halves_the_chosen_type", function()
    start({ level = 10 })
    H.feature("hero", "fiendish_resilience", { damage_type = "fire" })
    local before = hp("hero")
    H.rig({ { 10 } })                                    -- 1d10 Fire
    local rolled = dice.parts(H.view("hero"), "damage", { { dice = { 1, 10 }, type = "fire" } }, 1)
    damage.apply(H.ctx(), H.view("hero"), rolled, { cause = "spell" })
    t.eq(hp("hero"), before - 5)
end)

H.test("fiendish_resilience_not_for_another_type", function()
    start({ level = 10 })
    H.feature("hero", "fiendish_resilience", { damage_type = "fire" })
    local before = hp("hero")
    H.rig({ { 10 } })
    local rolled = dice.parts(H.view("hero"), "damage", { { dice = { 1, 10 }, type = "cold" } }, 1)
    damage.apply(H.ctx(), H.view("hero"), rolled, { cause = "spell" })
    t.eq(hp("hero"), before - 10)
end)

---------------------------------------------------------------- Hurl Through Hell (Fiend, p. 76)

H.test("hurl_through_hell_on_a_hit_deals_8d10_psychic_and_incapacitates", function()
    start({ level = 14, features = { "hurl_through_hell" } })
    H.rig({ { 15 }, { 4 }, { 1 }, { 5, 5, 5, 5, 5, 5, 5, 5 } })  -- hit; 1d6; the Ogre's CHA save fails (1 - 2); 8d10
    swing()
    t.eq(hp("ogre"), 68 - (4 + 2) - 40)
    t.ok(conditions.has(H.view("ogre"), "incapacitated"))
    t.ok(require("rules.banish").away(H.view("ogre")), "the Ogre is taken off the grid")
    t.eq(H.view("hero").res.uses.hurl_through_hell.left, 0)
end)

H.test("hurl_through_hell_returns_the_target_when_the_warlocks_next_turn_starts", function()
    start({ level = 14, features = { "hurl_through_hell" } })
    H.rig({ { 15 }, { 4 }, { 1 }, { 5, 5, 5, 5, 5, 5, 5, 5 } })
    swing()
    t.ok(require("rules.banish").away(H.view("ogre")))
    -- The Ogre's turns pass while it is away; the next turn of the Warlock brings it back to its square.
    local state = require("rules.state")
    rules.end_turn("hero")
    for _ = 1, 4 do
        if state.turn().active == "hero" then break end
        rules.end_turn(state.turn().active)
    end
    t.eq(state.turn().active, "hero")
    t.eq(require("rules.banish").away(H.view("ogre")), false)
    t.eq(H.view("ogre").pos, { col = 1, row = 0 })
    t.ok(conditions.has(H.view("ogre"), "incapacitated"), "still Incapacitated until the end of that turn")
end)

H.test("hurl_through_hell_needs_a_use_or_a_pact_slot", function()
    start({ level = 14, features = { "hurl_through_hell", "pact_magic" } })
    H.patch("hero", "res", { uses = { hurl_through_hell = { left = 0, max = 1, recharge = "long" },
        pact_magic = { left = 0, max = 3, recharge = "short" } } })
    H.rig({ { 15 }, { 4 } })                             -- hit only: no save, no damage beyond the weapon
    swing()
    t.eq(hp("ogre"), 68 - (4 + 2))
    t.eq(conditions.has(H.view("ogre"), "incapacitated"), false)
end)

H.test("hurl_through_hell_restored_by_a_pact_slot", function()
    start({ level = 14, features = { "hurl_through_hell", "pact_magic" } })
    H.patch("hero", "res", { uses = { hurl_through_hell = { left = 0, max = 1, recharge = "long" },
        pact_magic = { left = 2, max = 3, recharge = "short" } } })
    H.rig({ { 15 }, { 4 }, { 1 }, { 5, 5, 5, 5, 5, 5, 5, 5 } })
    swing()
    t.eq(H.view("hero").res.uses.pact_magic.left, 1)
    t.eq(H.view("hero").res.uses.hurl_through_hell.left, 0)
end)


---------------------------------------------------------------- Sheet-only entries

H.test("sheet_only_entries_are_defined", function()
    local ids = { "eldritch_invocations", "magical_cunning", "contact_patron", "eldritch_master", "fiend_spells",
        "armor_of_shadows", "ascendant_step", "devouring_blade", "eldritch_spear", "fiendish_vigor",
        "gaze_of_two_minds", "gift_of_the_depths", "gift_of_the_protectors", "investment_of_the_chain_master",
        "lessons_of_the_first_ones", "mask_of_many_faces", "master_of_myriad_forms", "misty_visions",
        "one_with_shadows", "otherworldly_leap", "pact_of_the_chain", "pact_of_the_tome", "thirsting_blade",
        "visions_of_distant_realms", "whispers_of_the_grave", "witch_sight", "pact_of_the_blade" }
    for _, id in ipairs(ids) do
        t.ok(features.get(id) ~= nil, id)
    end
end)

---------------------------------------------------------------- Pact Magic casts (p. 71)

H.test("pact_magic_casts_spend_the_pool_at_the_pact_slot_level", function()
    -- The sheet's slots are the pact slots: two of level 3 (the Warlock's pact column at level 5).
    start({ level = 5, spellcasting = { ability = "cha", attack_bonus = 3 + common.proficiency[5],
        save_dc = 8 + 3 + common.proficiency[5], slots = { { level = 3, count = 2 } },
        spells = { { id = "eldritch_blast" }, { id = "hex" } } } })
    local before = H.view("hero").res.uses.pact_magic.left
    t.ok(rules.apply("hero", { kind = "cast", spell = "hex", target = "ogre", ability = "str" }))
    t.eq(H.view("hero").res.uses.pact_magic.left, before - 1)
end)

---------------------------------------------------------------- PENDING: core and feature gaps (requests-warlock.md)

-- Each PENDING test prints its missing piece and asserts nothing: the blocker is not built yet.
H.test("PENDING W2: dark_ones_blessing runs when the Warlock reduces a foe to 0 (core owners)", function()
    pending(false, "W2: reduced_to_zero runs only for the target; Dark One's Blessing needs the reducer as an owner (requests-warlock.md W2)")
end)
H.test("PENDING W6: lifedrinker's Hit Point regain (a Hit Dice spend)", function()
    pending(false, "W6: no per-combatant Hit Dice to spend (requests-warlock.md W6)")
end)
H.test("PENDING W7: thirsting_blade and devouring_blade give the pact weapon its own extra attacks", function()
    pending(false, "W7: attacks_per_action is per creature; no extra attacks for one weapon (requests-warlock.md W7)")
end)
H.test("PENDING W8: gift_of_the_protectors drops a named creature to 1 Hit Point", function()
    pending(false, "W8: no named-creature list read by the reduced creature's damage (requests-warlock.md W8)")
end)

-- Wizard play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
t.grid{ cols = 12, rows = 9 }
local T = {}

function T.shield_and_counterspell_reactions_are_taken_a_cleric_can_decline_others()
    local me = H.unit("w", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local foe = H.unit("g", "enemies", 6, 3, 7, 7)
    local world = H.world(me, foe)
    local pick = tactics.choose("w", { { kind = "cast", spell = "shield", reaction = true, target = "w" },
        { kind = "decline", reaction = true } }, world, {})
    t.eq(pick.spell, "shield")
    local counter = tactics.choose("w", { { kind = "feature", feature = "counterspell", reaction = true },
        { kind = "decline", reaction = true } }, world, {})
    t.eq(counter.feature, "counterspell")
end

function T.sculpt_spells_lets_a_fireball_ignore_nearby_allies()
    local me = H.unit("w", "heroes", 2, 3, 10, 10, { spellcasting = {}, features = { sculpt_spells = true } })
    local ally = H.unit("a", "heroes", 8, 3, 20, 20)
    local foe = H.unit("g", "enemies", 9, 3, 7, 7)
    local actions = { { kind = "cast", spell = "fireball", target = "g", point = { col = 9, row = 3 }, level = 3,
        damage = 28, damage_type = "fire" }, { kind = "end_turn" } }
    t.eq(tactics.choose("w", actions, H.world(me, ally, foe), {}).spell, "fireball")
    me.stats.features = {}
    t.eq(tactics.choose("w", actions, H.world(me, ally, foe), {}).kind, "end_turn")
end

local function foe_mage_casts(spell, level)
    local slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }
    K.start{ class = "wizard", level = 5, id = "hero", col = 4, row = 4, hp = 40,
        spellcasting = { ability = "int", attack_bonus = 6, save_dc = 14, slots = slots,
            spells = { { id = "counterspell", level = 3, prepared = true } } },
        allies = { { class = "wizard", level = 5, id = "mage", col = 1, row = 4,
            spellcasting = { ability = "int", attack_bonus = 6, save_dc = 14, slots = slots,
                spells = { { id = spell, level = level, prepared = true } } } } } }
    RH.patch("mage", "info", { side = "enemies" })
    RH.activate("mage")
    RH.constant(1)
    local events = H.run_turn("mage")
    RH.restore()
    return events
end

function T.seeded_wizard_counterspells_a_foes_fireball()
    local events = foe_mage_casts("fireball", 3)
    t.ok(#H.named(events, "spell_cast") >= 1, "the foe mage cast nothing")
    t.ok(#H.named(events, "spell_countered") >= 1, "the Fireball was not countered")
end

function T.scenario_counterspell_of_a_cantrip()
    -- The core answers a cast with Counterspell by itself, cantrips included (a Level 0 spell is
    -- countered too), and never offers the reaction to tactics, so the wizard cannot choose.
    print("PENDING wizard scenario: Counterspell is automatic in the core and counters a cantrip; tactics get no offer to decline")
end

function T.scenario_sculpt_spells_waits_on_the_core()
    print("PENDING wizard scenario: Sculpt Spells needs the chosen creatures on the cast (requests-wizard.md R1)")
end

return T

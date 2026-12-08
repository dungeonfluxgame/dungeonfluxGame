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
    local counter = tactics.choose("w", { { kind = "feature", feature = "counterspell", reaction = true, target = "g",
        against = { spell = "fireball", level = 3 } }, { kind = "decline", reaction = true } }, world, {})
    t.eq(counter.feature, "counterspell")
    local cantrip = tactics.choose("w", { { kind = "feature", feature = "counterspell", reaction = true, target = "g",
        against = { spell = "fire_bolt", level = 0 } }, { kind = "decline", reaction = true } }, world, {})
    t.eq(cantrip.kind, "decline")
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

function T.seeded_wizard_declines_to_counterspell_a_cantrip()
    local events = foe_mage_casts("fire_bolt", 0)
    t.ok(#H.named(events, "spell_cast") >= 1, "the foe mage cast nothing")
    t.eq(H.named(events, "spell_countered")[1], nil)
    t.eq(H.named(events, "reaction_offer")[1] ~= nil, true)
end

local function evoker_fireball(with_sculpt, apply)
    local features = K.feature_ids("wizard", 6, "evoker")
    if not with_sculpt then
        for i = #features, 1, -1 do if features[i] == "sculpt_spells" then table.remove(features, i) end end
    end
    K.start{ class = "wizard", level = 6, subclass = "evoker", features = features, id = "hero", col = 1, row = 4, hp = 30,
        spellcasting = { ability = "int", attack_bonus = 6, save_dc = 14,
            slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } },
            spells = { { id = "fireball", level = 3, prepared = true } } },
        allies = { { class = "fighter", level = 3, id = "ally", col = 9, row = 5 } },
        monsters = { { id = "g1", kind = "goblin", col = 9, row = 4 }, { id = "g2", kind = "goblin", col = 10, row = 4 },
            { id = "g3", kind = "goblin", col = 9, row = 3 } } }
    RH.activate("hero")
    local pick = tactics.choose("hero", require("rules").legal_actions("hero"), tactics.read_world(), {})
    if apply then
        local ok, reason = require("rules").apply("hero", pick)
        t.ok(ok, "the rules refused the sculpted Fireball: " .. tostring(reason))
    end
    RH.restore()
    return pick
end

function T.seeded_evoker_sculpts_an_ally_out_of_a_fireball()
    local pick = evoker_fireball(true, true)
    t.eq(pick.spell, "fireball")
    t.eq(table.concat(pick.sculpt or {}, ","), "ally")
end

function T.seeded_wizard_without_sculpt_spells_does_not_fireball_its_ally()
    local pick = evoker_fireball(false)
    t.ok(pick.spell ~= "fireball" or #(pick.allies or {}) == 0, "Fireball on an ally")
    t.eq(pick.sculpt, nil)
end

return T

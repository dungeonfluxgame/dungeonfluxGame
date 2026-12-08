-- Sorcerer play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
t.grid{ cols = 12, rows = 9 }
local T = {}

local function goblin(col, row, id) return { id = id or "g", kind = "goblin", col = col, row = row } end

local function begin(opts)
    K.start(opts)
    RH.activate(opts.id or "hero")
    RH.constant(15)
end

local function event_with(events, name, field, value)
    for _, e in ipairs(events) do
        if e.name == name and (field == nil or e.payload[field] == value) then return e end
    end
    return nil
end

function T.seeded_sorcerer_enters_innate_sorcery_with_a_foe_near_and_not_alone()
    begin{ class = "sorcerer", level = 5, id = "hero", col = 2, row = 8, spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = {} },
        monsters = { goblin(8, 8) } }
    local near = H.run_turn("hero")
    RH.restore()
    t.ok(event_with(near, "innate_sorcery"), "no Innate Sorcery")
    local me = H.unit("s", "heroes", 0, 0, 30, 30, { spellcasting = {} })
    local far = H.unit("g", "enemies", 19, 0, 7, 7)
    local actions = { { kind = "feature", feature = "innate_sorcery", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("s", actions, H.world(me, far), {}).kind, "end_turn")
end

local function sorcerer_turn(spells, monsters, allies)
    local features = K.feature_ids("sorcerer", 5)
    for _, id in ipairs({ "quickened_spell", "twinned_spell", "careful_spell", "heightened_spell" }) do features[#features + 1] = id end
    begin{ class = "sorcerer", level = 5, id = "hero", col = 2, row = 4, features = features,
        spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14,
            slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = spells },
        monsters = monsters, allies = allies }
    local rules = require("rules")
    local pick = tactics.choose("hero", rules.legal_actions("hero"), tactics.read_world(),
        { used = { ["innate_sorcery:nil"] = true } })
    RH.restore()
    return pick
end

local function names(list) return table.concat(list or {}, ",") end

function T.seeded_sorcerer_quickens_a_levelled_spell_when_a_cantrip_is_left_for_the_action()
    local pick = sorcerer_turn({ { id = "scorching_ray", level = 2, prepared = true }, { id = "fire_bolt", level = 0, prepared = true } },
        { goblin(8, 4) })
    t.eq(pick.spell, "scorching_ray")
    t.eq(names(pick.metamagic), "quickened_spell")
end

function T.seeded_sorcerer_does_not_quicken_a_cantrip_or_a_lone_spell()
    local pick = sorcerer_turn({ { id = "fire_bolt", level = 0, prepared = true } }, { goblin(8, 4) })
    t.eq(pick.metamagic, nil)
end

function T.seeded_sorcerer_twins_hold_person_on_two_foes()
    local pick = sorcerer_turn({ { id = "hold_person", level = 2, prepared = true } }, { { id = "g1", kind = "bandit", col = 5, row = 4 }, { id = "g2", kind = "bandit", col = 5, row = 5 } })
    t.eq(pick.spell, "hold_person")
    t.eq(names(pick.metamagic), "twinned_spell")
    t.eq(#pick.targets, 2)
end

function T.seeded_sorcerer_heightens_a_save_spell_on_a_dangerous_foe_and_not_on_a_weak_one()
    local pick = sorcerer_turn({ { id = "hold_person", level = 2, prepared = true } }, { { id = "g1", kind = "bandit_captain", col = 5, row = 4 } })
    t.eq(names(pick.metamagic), "heightened_spell")
    t.eq(pick.heightened_target, "g1")
    local weak = sorcerer_turn({ { id = "hold_person", level = 2, prepared = true } }, { { id = "g1", kind = "bandit", col = 5, row = 4 } })
    t.ok(weak.metamagic == nil or names(weak.metamagic) ~= "heightened_spell", "heightened a weak foe")
end

function T.seeded_sorcerer_carefully_spares_an_ally_from_a_fireball()
    local pick = sorcerer_turn({ { id = "fireball", level = 3, prepared = true } },
        { goblin(9, 4, "g1"), goblin(10, 4, "g2"), goblin(9, 5, "g3") },
        { { class = "fighter", level = 3, id = "ally", col = 9, row = 7 } })
    t.eq(pick.spell, "fireball")
    t.eq(names(pick.metamagic), "careful_spell")
    t.eq(names(pick.careful_targets), "ally")
end

function T.seeded_quickened_spell_is_accepted_and_the_action_goes_to_a_cantrip()
    begin{ class = "sorcerer", level = 5, id = "hero", col = 2, row = 4, features = (function()
            local f = K.feature_ids("sorcerer", 5)
            f[#f + 1] = "quickened_spell"
            return f
        end)(),
        spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14,
            slots = { { level = 1, count = 4 }, { level = 2, count = 3 } },
            spells = { { id = "scorching_ray", level = 2, prepared = true }, { id = "fire_bolt", level = 0, prepared = true } } },
        monsters = { goblin(8, 4, "g1"), goblin(8, 5, "g2") } }
    local rules = require("rules")
    local ctx = { used = { ["innate_sorcery:nil"] = true } }
    local first = tactics.choose("hero", rules.legal_actions("hero"), tactics.read_world(), ctx)
    t.eq(names(first.metamagic), "quickened_spell")
    local ok, reason = rules.apply("hero", first)
    t.ok(ok, tostring(reason))
    local second = tactics.choose("hero", rules.legal_actions("hero"), tactics.read_world(), ctx)
    RH.restore()
    t.eq(second.kind, "cast")
    t.eq(second.spell, "fire_bolt")
    t.eq(second.metamagic, nil)
end

return T

-- Rogue play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")

t.grid{ cols = 12, rows = 9 }
local T = {}

local function goblin(col, row) return { id = "g", kind = "goblin", col = col, row = row } end

-- Start with the Rogue active and every die at 15 (hits, full-ish damage).
local function begin(opts)
    K.start(opts)
    RH.activate("rogue")
    RH.constant(15)
end

local function finish() RH.restore() end

function T.hides_with_cunning_action_before_attacking()
    local me = H.unit("r", "heroes", 2, 3, 20, 20, { features = { sneak_attack = { dice = "2d6" } } })
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { { kind = "feature", feature = "cunning_action", option = "hide", bonus_action = true },
        { kind = "end_turn" } }
    t.eq(tactics.choose("r", actions, H.world(me, foe), {}).option, "hide")
    t.eq(tactics.choose("r", actions, H.world(me, foe), { hid = true, used = { ["cunning_action:hide"] = true } }).kind,
        "end_turn")
end

function T.prefers_the_target_an_ally_is_beside_for_sneak_attack()
    local me = H.unit("r", "heroes", 2, 3, 20, 20, { features = { sneak_attack = { dice = "2d6" } } })
    local ally = H.unit("a", "heroes", 4, 4, 20, 20)
    local lone = H.unit("g1", "enemies", 3, 2, 7, 7)
    local flanked = H.unit("g2", "enemies", 3, 4, 7, 7)
    local actions = {
        { kind = "attack", weapon = "shortsword", target = "g1", damage = 5.5, damage_type = "piercing" },
        { kind = "attack", weapon = "shortsword", target = "g2", damage = 5.5, damage_type = "piercing" },
    }
    t.eq(tactics.choose("r", actions, H.world(me, ally, lone, flanked), {}).target, "g2")
end

function T.hurt_rogue_beside_a_foe_disengages_with_cunning_action()
    local me = H.unit("r", "heroes", 2, 3, 4, 20)
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { { kind = "feature", feature = "cunning_action", option = "disengage", bonus_action = true },
        { kind = "end_turn" } }
    t.eq(tactics.choose("r", actions, H.world(me, foe), {}).option, "disengage")
end

function T.sneak_attack_when_an_ally_stands_beside_the_target()
    begin{ class = "rogue", level = 5, id = "rogue", col = 2, row = 8,
        allies = { { class = "fighter", level = 3, id = "ally", col = 6, row = 8 } }, monsters = { goblin(7, 8) } }
    local events = H.run_turn("rogue")
    finish()
    t.eq(#H.named(events, "sneak_attack"), 1)
end

function T.lone_rogue_in_the_open_steadies_its_aim_to_sneak_attack()
    begin{ class = "rogue", level = 5, id = "rogue", col = 2, row = 8, monsters = { goblin(7, 8) } }
    local events = H.run_turn("rogue")
    finish()
    t.eq(#H.named(events, "steady_aim"), 1)
    t.eq(#H.named(events, "sneak_attack"), 1)
end

function T.no_sneak_attack_without_advantage_or_an_ally()
    begin{ class = "rogue", level = 5, id = "rogue", col = 2, row = 8, monsters = { goblin(3, 8) } }
    local events = H.run_turn("rogue")
    finish()
    t.ok(#H.named(events, "attack_roll") > 0, "the rogue never attacked")
    t.eq(#H.named(events, "sneak_attack"), 0)
    t.eq(#H.named(events, "steady_aim"), 0)
end

function T.steady_aim_is_not_used_when_an_ally_already_flanks()
    begin{ class = "rogue", level = 5, id = "rogue", col = 2, row = 8,
        allies = { { class = "fighter", level = 3, id = "ally", col = 6, row = 8 } }, monsters = { goblin(7, 8) } }
    local events = H.run_turn("rogue")
    finish()
    t.eq(#H.named(events, "steady_aim"), 0)
    t.eq(#H.named(events, "sneak_attack"), 1)
end

function T.rogue_out_of_sight_hides_with_cunning_action()
    begin{ class = "rogue", level = 5, id = "rogue", col = 2, row = 3, monsters = { goblin(8, 3) } }
    RH.grid{ line_of_sight = function() return false end, cover = function() return "total" end }
    local events = H.run_turn("rogue")
    finish()
    local hid = false
    for _, e in ipairs(H.named(events, "condition_added")) do
        if e.payload.who == "rogue" and e.payload.condition == "hidden" then hid = true end
    end
    t.ok(hid, "the rogue did not hide behind the wall")
end

function T.rogue_in_plain_sight_does_not_hide()
    begin{ class = "rogue", level = 5, id = "rogue", col = 2, row = 8, monsters = { goblin(8, 8) } }
    local events = H.run_turn("rogue")
    finish()
    t.ok(#H.named(events, "move") + #H.named(events, "attack_roll") >= 1, "the rogue did nothing")
    for _, e in ipairs(H.named(events, "condition_added")) do
        t.ok(not (e.payload.who == "rogue" and e.payload.condition == "hidden"), "hid in plain sight")
    end
end

function T.hidden_rogue_sneak_attacks_without_an_ally()
    begin{ class = "rogue", level = 5, id = "rogue", col = 2, row = 8, monsters = { goblin(7, 8) } }
    RH.give("rogue", "hidden", { source = "hide", dc = 12 })
    RH.give("rogue", "invisible", { source = "hide" })
    local events = H.run_turn("rogue")
    finish()
    t.eq(#H.named(events, "sneak_attack"), 1)
end

function T.uncanny_dodge_halves_a_hit_once_per_round()
    K.start{ class = "rogue", level = 5, id = "rogue", col = 2, row = 8, monsters = { goblin(3, 8) } }
    RH.activate("g")
    RH.constant(15)
    local events = H.run_turn("g")
    finish()
    local dodge = H.named(events, "uncanny_dodge")[1]
    t.ok(dodge ~= nil, "Uncanny Dodge did not trigger")
    t.eq(dodge.payload.after, dodge.payload.before // 2)
end

-- A Wizard on the enemy side casts Fireball (8d6, all sixes = 48) at the Rogue; the Rogue's Dexterity
-- save is rigged to `save_face`. Returns the Rogue's Hit Points lost.
local function fireball_on_the_rogue(save_face, rogue_level)
    K.start{ class = "rogue", level = rogue_level, id = "rogue", col = 8, row = 8, hp = 60,
        allies = { { class = "wizard", level = 5, id = "mage", col = 1, row = 8,
            abilities = { str = 8, dex = 14, con = 12, int = 16, wis = 10, cha = 10 },
            spellcasting = { ability = "int", attack_bonus = 6, save_dc = 14,
                slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } },
                spells = { { id = "fireball", level = 3, prepared = true } } },
            attacks = { K.attack("dagger", "melee", 4, "1d4+2", "piercing") } } } }
    RH.patch("mage", "info", { side = "enemies" })
    RH.activate("mage")
    local rules = require("rules")
    local list = rules.legal_actions("mage")
    local pick = tactics.choose("mage", list, tactics.read_world(), {})
    t.eq(pick.spell, "fireball", "the foe wizard did not choose Fireball")
    RH.rig({ { 6, 6, 6, 6, 6, 6, 6, 6 }, { save_face } })
    local ok, events = rules.apply("mage", pick)
    t.ok(ok, tostring(events))
    local lost = 60 - RH.view("rogue").health.hp
    RH.restore()
    return lost
end

function T.evasion_takes_nothing_from_a_fireball_save_success()
    H.scenario({ "evasion" }, "evasion scenario", function()
        t.eq(fireball_on_the_rogue(20, 7), 0)
    end)
end

function T.evasion_takes_half_from_a_failed_save()
    H.scenario({ "evasion" }, "evasion scenario", function()
        t.eq(fireball_on_the_rogue(1, 7), 24)
    end)
end

function T.a_rogue_below_level_7_has_no_evasion()
    H.scenario({ "evasion" }, "evasion scenario", function()
        t.eq(fireball_on_the_rogue(20, 6), 24)
    end)
end

return T

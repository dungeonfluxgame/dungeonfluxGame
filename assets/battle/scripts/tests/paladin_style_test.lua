-- Paladin play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
t.grid{ cols = 12, rows = 9 }
local T = {}

function T.smites_after_a_critical_hit()
    local me = H.unit("p", "heroes", 2, 3, 30, 30)
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { { kind = "feature", feature = "divine_smite", target = "g", bonus_action = true },
        { kind = "end_turn" } }
    t.eq(tactics.choose("p", actions, H.world(me, foe), { last_critical = true }).feature, "divine_smite")
end

function T.lays_on_hands_on_a_dying_ally()
    local me = H.unit("p", "heroes", 2, 3, 30, 30)
    local down = H.unit("d", "heroes", 3, 3, 0, 20)
    local foe = H.unit("g", "enemies", 15, 3, 7, 7)
    local actions = { { kind = "feature", feature = "lay_on_hands", target = "d" }, { kind = "end_turn" } }
    t.eq(tactics.choose("p", actions, H.world(me, down, foe), {}).feature, "lay_on_hands")
end

local SMITER = { ability = "cha", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 2 } },
    spells = { { id = "divine_smite", level = 1, prepared = true } } }

local function paladin_turn(kind, roll)
    K.start{ class = "paladin", level = 5, id = "hero", col = 2, row = 4, spellcasting = SMITER,
        monsters = { { id = "g1", kind = kind, col = 3, row = 4 } } }
    RH.activate("hero")
    if roll == 20 then
        -- a natural 20 on the first d20, then the lowest of every die: the goblin survives to be smitten
        RH.constant(1)
        local plain_roll, plain_request, plain_result, first, forced = host.roll, host.request_draw, host.draw_result, true, {}
        host.roll = function(count, sides)
            if first and sides == 20 then
                first = false
                return { 20 }
            end
            return plain_roll(count, sides)
        end
        host.request_draw = function(a, b, spec)
            local id = plain_request(a, b, spec)
            if first and spec.sides == 20 then
                first = false
                forced[id] = { 20 }
            end
            return id
        end
        host.draw_result = function(id) return forced[id] or plain_result(id) end
    else
        RH.constant(roll)
    end
    local events = H.run_turn("hero")
    RH.restore()
    return events
end

local function smited(events)
    for _, e in ipairs(H.named(events, "spell_cast")) do
        if e.payload.spell == "divine_smite" then return true end
    end
    return false
end

function T.seeded_paladin_smites_on_a_critical_hit()
    local events = paladin_turn("goblin", 20)
    t.ok(H.named(events, "attack_roll")[1] ~= nil, "no attack")
    t.ok(smited(events), "no Divine Smite on a critical hit")
end

function T.seeded_paladin_smites_a_dangerous_foe()
    t.ok(smited(paladin_turn("ogre", 18)), "no Divine Smite on an ogre")
end

function T.seeded_paladin_saves_slots_on_trash()
    local events = paladin_turn("goblin", 15)
    t.ok(#H.named(events, "attack_roll") >= 1, "the paladin did not attack")
    t.ok(not smited(events), "smote a goblin")
end

return T

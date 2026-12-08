-- Warlock play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
local PLATEAU = {}
for col = 0, 5 do
    for row = 0, 8 do PLATEAU[#PLATEAU + 1] = { col, row, 6 } end
end
t.grid{ cols = 12, rows = 9, heights = PLATEAU }
local T = {}

function T.hex_goes_up_first_and_only_once()
    local me = H.unit("k", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { { kind = "feature", feature = "hex", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("k", actions, H.world(me, foe), {}).feature, "hex")
    t.eq(tactics.choose("k", actions, H.world(me, foe), { used = { ["hex:nil"] = true }, marked = true }).kind, "end_turn")
end

function T.eldritch_blast_prefers_the_target_beside_a_ledge()
    -- The runner grid is flat: a ledge needs t.grid with no_floor squares, so this uses a stub.
    local saved = host.grid.height
    host.grid.height = function(col, row) if col == 6 then return nil end return 0 end
    local me = H.unit("k", "heroes", 2, 3, 10, 10, { spellcasting = {}, features = { repelling_blast = true } })
    local near_edge = H.unit("g1", "enemies", 5, 3, 7, 7)
    local inland = H.unit("g2", "enemies", 3, 5, 7, 7)
    local actions = {
        { kind = "cast", spell = "eldritch_blast", target = "g2", level = 0, damage = 5.5, damage_type = "force" },
        { kind = "cast", spell = "eldritch_blast", target = "g1", level = 0, damage = 5.5, damage_type = "force" },
    }
    local pick = tactics.choose("k", actions, H.world(me, near_edge, inland), {})
    host.grid.height = saved
    t.eq(pick.target, "g1")
end

function T.seeded_warlock_blasts_the_foe_beside_a_ledge_and_it_falls()
    K.start{ class = "warlock", level = 5, id = "hero", col = 2, row = 4,
        features = { "repelling_blast", "pact_magic" },
        spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14, slots = { { level = 3, count = 2 } },
            spells = { { id = "eldritch_blast", level = 0, prepared = true } } },
        monsters = { { id = "edge", kind = "ogre", col = 5, row = 4 }, { id = "flat", kind = "ogre", col = 5, row = 6 } } }
    RH.activate("hero")
    RH.constant(15)
    local rules = require("rules")
    local pick = tactics.choose("hero", rules.legal_actions("hero"), tactics.read_world(), { used = { ["hex:nil"] = true }, marked = true })
    t.eq(pick.spell, "eldritch_blast")
    t.eq(pick.target, "edge")
    local ok, events = rules.apply("hero", pick)
    t.ok(ok, tostring(events))
    local pushed = RH.view("edge").pos
    RH.restore()
    t.ok(pushed.col >= 6, "the foe was not pushed")
    t.ok(#H.named(events, "fell") + #H.named(events, "push") >= 1, "no push or fall event")
end

return T

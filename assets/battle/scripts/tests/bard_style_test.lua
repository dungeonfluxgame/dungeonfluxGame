-- Bard play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.inspires_an_ally_not_itself()
    local me = H.unit("b", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local ally = H.unit("a", "heroes", 3, 3, 20, 20)
    local foe = H.unit("g", "enemies", 9, 3, 7, 7)
    local actions = { { kind = "feature", feature = "bardic_inspiration", target = "b", bonus_action = true },
        { kind = "feature", feature = "bardic_inspiration", target = "a", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("b", actions, H.world(me, ally, foe), {}).target, "a")
end

function T.cutting_words_reaction_is_taken()
    local me = H.unit("b", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local pick = tactics.choose("b", { { kind = "feature", feature = "cutting_words", reaction = true },
        { kind = "decline", reaction = true } }, H.world(me, foe), {})
    t.eq(pick.feature, "cutting_words")
end

function T.scenario_cutting_words_turns_a_hit_into_a_miss()
    H.scenario({ "build:bard", "cutting_words" }, "bard scenario", function()
        t.ok(false, "write the seeded scenario when Bard features land")
    end)
end

return T

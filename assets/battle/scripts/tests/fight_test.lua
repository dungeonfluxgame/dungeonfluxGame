-- The default fight runs to a winner, and the same seed gives the same result.
-- The runner puts the dice back at the seed for each test, so two tests compare fights:
-- the first records a fingerprint in this file's upvalue, the second checks it.
local T = {}

local function fight()
    local turns = require("turns")
    turns.start(require("encounter"))
    local state = turns.run_to_end(5000)
    local feed = ecs.get_resource("battle.feed") or {}
    local turn = ecs.get_resource("battle.turn")
    local last = feed[#feed]
    return state, string.format("%s/%s/r%d/seq%s/hp%s", tostring(state.winner), tostring(state.reason),
        turn.round, tostring(last and last.seq), table.concat((function()
            local hp = {}
            for _, e in ipairs(ecs.query({ "Combatant" })) do
                hp[#hp + 1] = ecs.get(e, "Combatant").id .. "=" .. ecs.get(e, "Health").hp
            end
            table.sort(hp)
            return hp
        end)(), ","))
end

local recorded

function T.a_default_fight_reaches_a_winner()
    local state, fingerprint = fight()
    t.eq(state.phase, "ended")
    t.ok(state.winner == "heroes" or state.winner == "enemies", "no winner: " .. tostring(state.winner))
    recorded = fingerprint
end

function T.b_same_seed_gives_the_same_fight()
    local _, fingerprint = fight()
    t.eq(fingerprint, recorded, "the same seed gave a different fight")
end

return T

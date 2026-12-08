-- Placeholder turn loop for the runtime's own tests: one tick is one hit and the end of the turn.
local rules = require("rules")
local turns = {}

function turns.start(encounter)
    rules.begin(encounter)
end

function turns.tick()
    local turn = ecs.get_resource("battle.turn")
    rules.hit(turn.order[turn.index % #turn.order + 1])
    rules.end_turn()
end

return turns

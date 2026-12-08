-- Placeholder rules for the runtime's own tests: each tick hits the other combatant.
local damage = require("rules.damage")
local rules = {}

function rules.begin(encounter)
    local ids = {}
    for _, spec in ipairs(encounter.combatants) do
        local id = ecs.spawn()
        ecs.set(id, "Combatant", { id = spec.id, name = spec.name, side = spec.side })
        ecs.set(id, "Health", { hp = spec.hp, max = spec.hp, temp = 0 })
        ids[#ids + 1] = id
    end
    ecs.set_resource("battle.turn", { round = 1, order = ids, index = 1, active = ids[1] })
    ecs.set_resource("battle.state", { phase = "running" })
end

function rules.hit(target)
    local health = ecs.get(target, "Health")
    local amount = damage.amount()
    health.hp = health.hp - amount
    ecs.set(target, "Health", health)
    host.event("damage", { target = target, amount = amount })
end

function rules.end_turn()
    local turn = ecs.get_resource("battle.turn")
    turn.index = turn.index % #turn.order + 1
    if turn.index == 1 then turn.round = turn.round + 1 end
    turn.active = turn.order[turn.index]
    ecs.set_resource("battle.turn", turn)
end

return rules

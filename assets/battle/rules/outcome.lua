-- When the fight is over (SRD 5.2.1 p. 13 "Combat": until one side is defeated).
-- A side is defeated when none of its creatures is still in the fight: dead or Unconscious
-- creatures are out, except a Troll at 0 Hit Points, whose Regeneration can raise it (p. 333).

local state = require("rules.state")

local M = {}

-- A spell token (`info.token`) and a creature banished off the grid (rules/banish.lua) are not in the fight.
function M.in_fight(view)
    if view.conditions.dead or view.info.token or view.conditions.banished then return false end
    if view.conditions.unconscious then
        local regeneration = view.stats.traits and view.stats.traits.regeneration
        return regeneration ~= nil and view.conditions.knocked_out == nil
    end
    return true
end

function M.result(ctx)
    local standing = { heroes = false, enemies = false }
    for _, view in ipairs(state.all(ctx)) do
        if M.in_fight(view) then standing[view.info.side] = true end
    end
    if standing.heroes and not standing.enemies then return { winner = "heroes", reason = "enemies_defeated" } end
    if standing.enemies and not standing.heroes then return { winner = "enemies", reason = "heroes_defeated" } end
    if not standing.enemies and not standing.heroes then return { winner = "none", reason = "everyone_down" } end
    return nil
end

function M.decided(ctx)
    return M.result(ctx) ~= nil
end

return M

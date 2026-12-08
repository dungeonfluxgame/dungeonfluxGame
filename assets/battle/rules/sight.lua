-- Who can see whom (SRD 5.2.1 "Vision and Light", p. 16; Blinded p. 177; Invisible p. 184;
-- Darkvision p. 180). Lighting is the encounter's: "bright", "dim", "darkness" or "sunlight".

local state = require("rules.state")
local grid = require("rules.grid")

local M = {}

function M.lighting()
    local rules = state.rules_resource()
    return rules and rules.lighting or "bright"
end

function M.can_see(ctx, observer, target)
    if observer.id == target.id then return true end
    if observer.conditions.dead or observer.conditions.unconscious then return false end
    if observer.conditions.blinded then return false end
    if target.conditions.invisible then return false end
    if not grid.line_of_sight(observer, target) then return false end
    if M.lighting() == "darkness" then
        local range = observer.stats.senses and observer.stats.senses.darkvision
        if not range or grid.distance(observer, target) > range then return false end
    end
    return true
end

return M

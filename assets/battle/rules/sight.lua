-- Who can see whom (SRD 5.2.1 "Vision and Light", p. 16; Blinded p. 177; Invisible p. 184;
-- Darkvision p. 180). Lighting is the encounter's: "bright", "dim", "darkness" or "sunlight".

local state = require("rules.state")
local grid = require("rules.grid")

local M = {}

function M.lighting()
    local rules = state.rules_resource()
    return rules and rules.lighting or "bright"
end

-- Whether `view` stands in a Heavily Obscured area (Fog Cloud p. 133; Vision and Light p. 16):
-- a creature there can't be seen, and sees nothing outside it, as if Blinded. Disclosed: only the
-- two creatures' squares are checked, not the fog along the line between them.
function M.obscured(ctx, view)
    for _, caster in ipairs(state.all(ctx)) do
        local fog = caster.conditions.fog_cloud
        for _, zone in ipairs(fog and fog.instances or {}) do
            if zone.heavily_obscured and grid.distance_between(zone.col, zone.row, 1, view.pos.col, view.pos.row,
                grid.width(view.info.size)) <= zone.radius then
                return true
            end
        end
    end
    return false
end

function M.can_see(ctx, observer, target)
    if observer.id == target.id then return true end
    if M.obscured(ctx, observer) or M.obscured(ctx, target) then return false end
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

-- All randomness of the rules. A hero's dice are the player's own (host.request_draw, answered at
-- once by the dev runtime and read back with host.draw_result); every other die is host.roll.
-- Nothing here keeps state: the seeded host owns the dice stream.

local M = {}

-- Faces for `count` dice of `sides`. `who` is the rolling combatant's view (nil for the GM).
function M.faces(who, kind, count, sides)
    assert(count >= 1 and sides >= 1, "dice need a count and sides")
    if who and who.info and who.info.player then
        local id = host.request_draw(kind, who.id, { count = count, sides = sides })
        local faces = host.draw_result(id)
        assert(type(faces) == "table", "draw " .. tostring(id) .. " has no answer yet")
        return faces
    end
    return host.roll(count, sides)
end

-- A d20 test (SRD p. 7): one d20, or two with Advantage or Disadvantage (they cancel).
-- Returns { faces, kept, mode }. mode is "advantage", "disadvantage" or "normal".
function M.d20(who, kind, advantage, disadvantage)
    local mode = "normal"
    if advantage and not disadvantage then mode = "advantage" end
    if disadvantage and not advantage then mode = "disadvantage" end
    local faces = M.faces(who, kind, mode == "normal" and 1 or 2, 20)
    local kept = faces[1]
    if mode == "advantage" then kept = math.max(faces[1], faces[2]) end
    if mode == "disadvantage" then kept = math.min(faces[1], faces[2]) end
    return { faces = faces, kept = kept, mode = mode }
end

-- Roll a list of damage or healing parts { dice = {count, sides}, bonus, type }. `multiplier`
-- doubles the dice of a Critical Hit (SRD p. 16). Returns rolled parts with their faces.
function M.parts(who, kind, parts, multiplier)
    local rolled = {}
    for _, part in ipairs(parts) do
        local count = (part.dice and part.dice[1] or 0) * (multiplier or 1)
        local sides = part.dice and part.dice[2] or 0
        local faces = {}
        if count > 0 then faces = M.faces(who, kind, count, sides) end
        local total = (part.bonus or 0)
        for _, face in ipairs(faces) do total = total + face end
        rolled[#rolled + 1] = {
            type = part.type, sides = sides, faces = faces, bonus = part.bonus or 0,
            total = math.max(0, total),
        }
    end
    return rolled
end

return M

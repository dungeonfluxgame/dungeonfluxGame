-- Small pure helpers shared by the rules modules. No state.

local M = {}

M.ABILITIES = { "str", "dex", "con", "int", "wis", "cha" }

-- Ability modifier: (score - 10) / 2, rounded down (SRD p. 6).
function M.modifier(score)
    return (score - 10) // 2
end

-- Space in squares per size (SRD p. 14).
M.SIZE_SQUARES = { tiny = 1, small = 1, medium = 1, large = 2, huge = 3, gargantuan = 4 }
M.SIZE_RANK = { tiny = 0, small = 1, medium = 2, large = 3, huge = 4, gargantuan = 5 }

-- Proficiency Bonus by Challenge Rating (SRD p. 256).
function M.proficiency_for_cr(cr)
    local value
    if cr == "1/8" or cr == "1/4" or cr == "1/2" then
        value = 0
    else
        value = math.tointeger(tonumber(cr))
    end
    assert(value, "unknown challenge rating " .. tostring(cr))
    if value <= 4 then return 2 end
    if value <= 8 then return 3 end
    if value <= 12 then return 4 end
    if value <= 16 then return 5 end
    if value <= 20 then return 6 end
    if value <= 24 then return 7 end
    if value <= 28 then return 8 end
    return 9
end

function M.copy(value)
    if type(value) ~= "table" then return value end
    local out = {}
    for key, item in pairs(value) do out[key] = M.copy(item) end
    return out
end

--- Whether two values are equal, tables compared field by field.
function M.same(a, b)
    if type(a) ~= "table" or type(b) ~= "table" then return a == b end
    for key, item in pairs(a) do
        if not M.same(item, b[key]) then return false end
    end
    for key in pairs(b) do
        if a[key] == nil then return false end
    end
    return true
end

function M.contains(list, wanted)
    for _, item in ipairs(list or {}) do
        if item == wanted then return true end
    end
    return false
end

function M.set(list)
    local out = {}
    for _, item in ipairs(list or {}) do out[item] = true end
    return out
end

-- Sum of a list of faces.
function M.sum(faces)
    local total = 0
    for _, face in ipairs(faces) do total = total + face end
    return total
end

-- "2d6+3" for a damage part, for display.
function M.dice_text(count, sides, bonus)
    local text = ""
    if count and count > 0 then text = count .. "d" .. sides end
    bonus = bonus or 0
    if bonus > 0 then
        text = text .. (text == "" and "" or "+") .. bonus
    elseif bonus < 0 then
        text = text .. bonus
    end
    if text == "" then text = "0" end
    return text
end

-- Average of count dice of `sides` plus bonus, rounded down (stat block convention).
function M.average(count, sides, bonus)
    return (count * (sides + 1)) // 2 + (bonus or 0)
end

return M

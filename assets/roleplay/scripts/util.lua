-- Shared pure Lua 5.4 utilities for DungeonFlux roleplay scripts.
-- Pure deterministic Lua; sandbox-safe (no io/os/debug). Edits take effect live with zero Rust recompile.

local M = {}

local MINUTES_PER_DAY = 1440

--- Trim leading and trailing ASCII whitespace; non-strings return `""`.
function M.trim(value)
    if type(value) ~= "string" then
        return ""
    end
    return (string.gsub(value, "^%s*(.-)%s*$", "%1"))
end

--- Return true when `value` is a non-empty string.
function M.non_empty(value)
    return type(value) == "string" and value ~= ""
end

--- Return `value` when it is a non-empty string, otherwise `fallback`.
function M.non_empty_or(value, fallback)
    if M.non_empty(value) then
        return value
    end
    return fallback
end

--- Lowercase `value` if it is a string, otherwise return `""`.
function M.lower_str(value)
    if type(value) ~= "string" then
        return ""
    end
    return string.lower(value)
end

--- Return true when a music mood string represents active danger or combat start.
function M.is_danger_mood(mood)
    local lower = string.lower(M.trim(mood))
    return lower == "danger" or lower == "combat_start"
end

--- Return `value` when it is a table, otherwise a fresh empty table `{}`.
function M.as_table(value)
    if type(value) == "table" then
        return value
    end
    return {}
end

--- Coerce `value` to an integer (truncating toward negative infinity), defaulting to `0`.
function M.to_int(value)
    return math.floor(tonumber(value) or 0)
end

--- Coerce `value` to a non-negative integer (`>= 0`), defaulting to `0`.
function M.to_non_negative_int(value)
    local n = tonumber(value)
    if n == nil or n < 0 then
        return 0
    end
    return math.floor(n)
end

--- Clamp numeric `value` into the inclusive range `[min_val, max_val]`.
function M.clamp(value, min_val, max_val)
    if value < min_val then
        return min_val
    elseif value > max_val then
        return max_val
    end
    return value
end

--- Convert an array of strings into a fast `{ [str] = true }` lookup set, skipping empty/non-string entries.
function M.string_set(list)
    local set = {}
    if type(list) ~= "table" then
        return set
    end
    for i = 1, #list do
        local item = list[i]
        if M.non_empty(item) then
            set[item] = true
        end
    end
    return set
end

--- Append `value` to `list` only if it is a non-empty string not already recorded in `seen`.
function M.push_unique(list, seen, value)
    if not M.non_empty(value) then
        return
    end
    if not seen[value] then
        seen[value] = true
        list[#list + 1] = value
    end
end

--- Normalize an in-world minute into `[0, 1439]`, or `nil` when `world_minute` is not numeric.
function M.minute_of_day(world_minute)
    local m = tonumber(world_minute)
    if m == nil then
        return nil
    end
    local mod = math.floor(m) % MINUTES_PER_DAY
    if mod < 0 then
        mod = mod + MINUTES_PER_DAY
    end
    return mod
end

--- Derive a 4-band lighting band (`"dawn" | "day" | "dusk" | "night"`) from an in-world minute
--- using configured start-minute thresholds (defaulting to 05:00 / 08:00 / 18:00 / 21:00).
function M.lighting_band_for_minute(world_minute, thresholds)
    local mod = M.minute_of_day(world_minute)
    if mod == nil then
        return nil
    end
    local cfg = M.as_table(thresholds)
    local dawn_start = cfg.dawn_start_minute or 300
    local day_start = cfg.day_start_minute or 480
    local dusk_start = cfg.dusk_start_minute or 1080
    local night_start = cfg.night_start_minute or 1260

    if mod >= night_start or mod < dawn_start then
        return "night"
    elseif mod >= dusk_start then
        return "dusk"
    elseif mod >= day_start then
        return "day"
    else
        return "dawn"
    end
end

--- Derive the 5-band TV clock period (`"dawn" | "morning" | "day" | "dusk" | "night"`)
--- from an in-world minute (05:00 dawn, 07:00 morning, 10:00 day, 18:00 dusk, 21:00 night).
function M.clock_period_for_minute(world_minute)
    local mod = M.minute_of_day(world_minute)
    if mod == nil then
        return nil
    end
    if mod >= 1260 or mod < 300 then
        return "night"
    elseif mod >= 1080 then
        return "dusk"
    elseif mod >= 600 then
        return "day"
    elseif mod >= 420 then
        return "morning"
    else
        return "dawn"
    end
end

return M

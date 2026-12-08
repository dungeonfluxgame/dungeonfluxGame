-- Loads the files a table is split into (data/spells.lua, data/monsters.lua, rules/spells/all.lua,
-- rules/features/monsters.lua). A slice that fails to load (a syntax or runtime error, such as a
-- half-saved file) is skipped so the battle still starts: its error goes to the log as
-- `BATTLE data_slice_failed error=... file=...`, to the feed as a `data_slice_failed` event, and to
-- M.failures(). Duplicate ids and a wrong level or band stay hard errors in the loaders.

local M = {}

-- The spell slices (data/spells/<slice>.lua, rules/spells/<slice>.lua): by level, levels 1-3 split
-- by the id's first letter.
M.SPELLS = { "level0", "level1_a_l", "level1_m_z", "level2_a_l", "level2_m_z", "level3_a_l", "level3_m_z",
    "level4", "level5", "level6", "level7", "level8", "level9" }

-- The monster bands by Challenge Rating (data/monsters/<band>.lua, rules/features/monsters/<band>.lua),
-- and `summons`: the stat blocks printed inside spells (no Challenge Rating).
M.BANDS = { "cr_0", "cr_1_8", "cr_1_4", "cr_1_2", "cr_1", "cr_2", "cr_3_4", "cr_5_8", "cr_9_plus", "summons" }

-- failed[module] = { module, file, error }; a later clean load of the module clears it.
local failed = {}

--- Requires `module` and returns its table, or nil when it failed (recorded). opts.optional: a file
--- not written yet is skipped (not recorded); opts.any_value: the module only registers features
--- and may return nothing (its value is returned as is).
function M.load(module, opts)
    opts = opts or {}
    local ok, value = pcall(require, module)
    if ok and (opts.any_value or type(value) == "table") then
        failed[module] = nil
        return value
    end
    local message = ok and "the slice returned " .. type(value) .. ", not a table" or tostring(value)
    if not ok and opts.optional and message:find("module '" .. module .. "' not found", 1, true) then return nil end
    local file = module:gsub("%.", "/") .. ".lua"
    failed[module] = { module = module, file = file, error = message }
    host.log("data_slice_failed", { file = file, error = message })
    host.event("data_slice_failed", { kind = "data_slice_failed", file = file, error = message })
    return nil
end

--- The slices that failed to load and still stand, sorted by file: list of { module, file, error }.
function M.failures()
    local list = {}
    for _, entry in pairs(failed) do list[#list + 1] = entry end
    table.sort(list, function(a, b) return a.file < b.file end)
    return list
end

return M

-- The battle's module loader: `require` through `package.path`, and live reload of a saved file
-- with the modules that required it. Modules keep no battle state, so reloading them is safe; the
-- ECS world is never touched here. The host passes `find(name) -> file, source`.
local find = ...
local loaded = package.loaded
-- files[module] = the file it was found in, recorded before it loads so that a module which failed
-- (often under a caller's pcall) is reloaded with its dependents once its file is fixed;
-- dependents[module] = { [module_that_required_it] = true }
local files, dependents, loading = {}, {}, {}

local function is_loading(name)
    for _, active in ipairs(loading) do
        if active == name then return true end
    end
    return false
end

function require(name)
    if type(name) ~= "string" then error("require needs a module name", 2) end
    local parent = loading[#loading]
    if parent then
        local set = dependents[name] or {}
        set[parent] = true
        dependents[name] = set
    end
    local value = loaded[name]
    if value ~= nil then return value end
    if is_loading(name) then error("circular require of module '" .. name .. "'", 2) end
    local file, source = find(name)
    files[name] = file
    local chunk, syntax_error = load(source, "@" .. file, "t")
    if not chunk then error(syntax_error, 0) end
    loading[#loading + 1] = name
    local ok, result = pcall(chunk, name, file)
    loading[#loading] = nil
    if not ok then error(result, 0) end
    if result == nil then result = true end
    loaded[name] = result
    return result
end

local internals = {}

-- The modules found in `file`, loaded or failed, and every loaded module that required one of
-- them, transitively. Each is loaded again from a fresh run of its chunk.
local function affected_modules(file)
    local affected, queue = {}, {}
    for name, from in pairs(files) do
        if from == file then queue[#queue + 1] = name end
    end
    while #queue > 0 do
        local name = table.remove(queue)
        if not affected[name] then
            affected[name] = true
            for dependent in pairs(dependents[name] or {}) do
                if loaded[dependent] ~= nil then queue[#queue + 1] = dependent end
            end
        end
    end
    local names = {}
    for name in pairs(affected) do names[#names + 1] = name end
    table.sort(names)
    return names
end

-- Reloads a saved file. Returns true and the number of modules reloaded, or false and the error;
-- on failure every affected module keeps its last good version.
function internals.reload(file, source)
    local chunk, syntax_error = load(source, "@" .. file, "t")
    if not chunk then return false, syntax_error end
    local names = affected_modules(file)
    local previous = {}
    for _, name in ipairs(names) do
        previous[name] = loaded[name]
        loaded[name] = nil
    end
    for _, name in ipairs(names) do
        if loaded[name] == nil then
            local ok, load_error = pcall(require, name)
            if not ok then
                for restored, value in pairs(previous) do loaded[restored] = value end
                return false, load_error
            end
        end
    end
    return true, #names
end

function internals.start()
    local turns = require("turns")
    turns.start(require("encounter"))
end

-- One `turns.tick()`. Each answer `tactics.choose(id, ...)` gives during it (an action, or a
-- reactor's answer to an offer) is passed to `note(id, action)` for the replay; the tactics module
-- is put back as it was when the tick ends, even when it fails. Scripts without a tactics module
-- tick as before.
function internals.tick(note)
    local found, tactics = pcall(require, "tactics")
    local choose = found and type(tactics) == "table" and tactics.choose
    if not note or type(choose) ~= "function" then
        require("turns").tick()
        return
    end
    tactics.choose = function(id, ...)
        local action = choose(id, ...)
        note(tostring(id), action)
        return action
    end
    local ok, failure = pcall(function() require("turns").tick() end)
    tactics.choose = choose
    if not ok then error(failure, 0) end
end

return internals

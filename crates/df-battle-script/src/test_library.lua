-- The assert library of the Lua tests, installed as the global `t`. A test file registers its tests
-- with t.test(name, function() ... end); the runner calls each in a fresh world. A failed check
-- raises an error at the line of the test that called it.
local registered = {}
t = {}

-- Each test must make at least one check (t.eq, t.ok, t.fails or assert) or print a line that
-- starts with PENDING; a test that does neither cannot fail and the runner reports it as failed.
local current = { checks = 0, pending = false }
local lua_assert, lua_print = assert, print

function assert(value, ...)
    current.checks = current.checks + 1
    return lua_assert(value, ...)
end

function print(...)
    local first = select("#", ...) > 0 and tostring((select(1, ...))) or ""
    if string.find(first, "^%s*PENDING") then current.pending = true end
    return lua_print(...)
end

-- Called by the runner before each test.
function registered.begin(name)
    current.checks = 0
    current.pending = string.find(name, "^%s*PENDING") ~= nil
end

-- Called by the runner after a test that raised nothing: "checked", "pending" or "empty".
function registered.verdict()
    if current.checks > 0 then return "checked" end
    if current.pending then return "pending" end
    return "empty"
end

local function describe(value, depth)
    depth = depth or 0
    if type(value) == "string" then return string.format("%q", value) end
    if type(value) ~= "table" then return tostring(value) end
    if depth > 3 then return "{...}" end
    local keys = {}
    for key in pairs(value) do keys[#keys + 1] = key end
    table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
    local parts = {}
    for _, key in ipairs(keys) do
        local label = type(key) == "string" and key or "[" .. tostring(key) .. "]"
        parts[#parts + 1] = label .. " = " .. describe(value[key], depth + 1)
    end
    return "{ " .. table.concat(parts, ", ") .. " }"
end

local function same(actual, expected)
    if actual == expected then return true end
    if type(actual) ~= "table" or type(expected) ~= "table" then return false end
    for key, value in pairs(expected) do
        if not same(actual[key], value) then return false end
    end
    for key in pairs(actual) do
        if expected[key] == nil then return false end
    end
    return true
end

local function with_message(message, text)
    if message then return message .. ": " .. text end
    return text
end

-- The grid for every test of this file, at the file's top level:
-- t.grid{ cols = 8, rows = 8, heights = { {col, row, metres}, ... },
--         no_floor = { {col, row}, ... }, walls = { {from_col, from_row, to_col, to_row}, ... } }
-- Squares not listed stand at height 0; the default grid is 20 by 20 and flat.
function t.grid(spec)
    if type(spec) ~= "table" then error("t.grid needs a table", 2) end
    registered.grid = spec
end

-- The motion database for every test of this file, at the file's top level: the shipped one
-- (assets/battle/models), with the weapon class of each weapon id the tests' combatants hold:
-- t.motions{ longsword = "one_handed_blade", longbow = "bow" }
-- Without it `host.motion.play` answers nil, "no_database". Loading it takes a few seconds.
function t.motions(weapons)
    if type(weapons) ~= "table" then error("t.motions needs a table of weapon classes", 2) end
    registered.motions = weapons
end

function t.test(name, body)
    if type(name) ~= "string" or name == "" then error("t.test needs a name", 2) end
    if type(body) ~= "function" then error("t.test needs a function", 2) end
    registered[#registered + 1] = { name = name, body = body }
end

-- Deep equality: tables match when every key holds an equal value.
function t.eq(actual, expected, message)
    current.checks = current.checks + 1
    if not same(actual, expected) then
        local text = "expected " .. describe(expected) .. ", got " .. describe(actual)
        error(with_message(message, text), 2)
    end
end

function t.ok(value, message)
    current.checks = current.checks + 1
    if not value then error(message or ("expected a true value, got " .. describe(value)), 2) end
    return value
end

-- Calls `body` and expects it to raise an error, containing `fragment` when one is given.
-- Returns the error.
function t.fails(body, fragment)
    current.checks = current.checks + 1
    local ok, raised = pcall(body)
    if ok then error("expected an error, none was raised", 2) end
    if fragment and not string.find(tostring(raised), fragment, 1, true) then
        local text = "expected an error containing " .. describe(fragment)
        error(text .. ", got " .. describe(raised), 2)
    end
    return raised
end

return registered

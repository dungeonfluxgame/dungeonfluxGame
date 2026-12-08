-- The split tables' loaders (data/slices.lua; data/spells.lua, data/monsters.lua, rules/spells/all.lua,
-- rules/features/monsters.lua): a slice that fails to load is skipped and reported, the rest load;
-- duplicates and a wrong level or band stay hard errors; every committed slice loads cleanly.
local H = require("rules.tests.helper")
local slices = require("data.slices")

-- Reloads `loader` while `require(module)` returns `fake()` (or raises its error); returns pcall's
-- result, the host.log lines and the feed events. Restores require, host and package.loaded, and
-- reloads `module` cleanly so its failure is cleared.
local function reload_with(loader, module, fake)
    local real_require, real_log, real_event = require, host.log, host.event
    local kept = { [loader] = package.loaded[loader], [module] = package.loaded[module] }
    local logged, fed = {}, {}
    package.loaded[loader], package.loaded[module] = nil, nil
    require = function(name)
        if name == module then return fake() end
        return real_require(name)
    end
    host.log = function(kind, fields) logged[#logged + 1] = { kind = kind, fields = fields } end
    host.event = function(name, payload) fed[#fed + 1] = { name = name, payload = payload } end
    local ok, value = pcall(require, loader)
    require, host.log, host.event = real_require, real_log, real_event
    package.loaded[loader], package.loaded[module] = kept[loader], kept[module]
    slices.load(module, { optional = true, any_value = module:find("^rules%.features%.") ~= nil })
    return ok, value, logged, fed
end

-- A half-saved file: the real syntax error Lua gives for it.
local function half_saved(file)
    return function() error(select(2, load("return {\n    fireball = { name = ", "@" .. file)), 0) end
end

local function failure_of(file, value)
    for _, entry in ipairs(value) do
        if entry.file == file then return entry end
    end
end

H.test("a spell slice with a syntax error is skipped and reported; the other slices load", function()
    local ok, spells, logged, fed = reload_with("data.spells", "data.spells.level3_a_l",
        half_saved("data/spells/level3_a_l.lua"))
    t.ok(ok, tostring(spells))
    t.eq(spells.fireball, nil)                       -- level3_a_l skipped
    t.eq(spells.fire_bolt.level, 0)                  -- level0 loaded
    t.eq(spells.spirit_guardians.level, 3)           -- level3_m_z loaded
    t.eq(#logged, 1)
    t.eq(logged[1].kind, "data_slice_failed")
    t.eq(logged[1].fields.file, "data/spells/level3_a_l.lua")
    t.ok(logged[1].fields.error:find("data/spells/level3_a_l.lua:2:", 1, true), logged[1].fields.error)
    t.eq(fed[1].name, "data_slice_failed")
    t.eq(fed[1].payload.file, "data/spells/level3_a_l.lua")
end)

H.test("a failed slice stays in slices.failures() until it loads cleanly", function()
    local seen
    local real_require = require
    local kept = package.loaded["data.monsters.cr_2"]
    package.loaded["data.monsters.cr_2"] = nil
    require = function(name)
        if name == "data.monsters.cr_2" then error("data/monsters/cr_2.lua:27: unexpected symbol near '='", 0) end
        return real_require(name)
    end
    local real_log, real_event = host.log, host.event
    host.log, host.event = function() end, function() end
    t.eq(slices.load("data.monsters.cr_2"), nil)
    require, host.log, host.event = real_require, real_log, real_event
    seen = failure_of("data/monsters/cr_2.lua", slices.failures())
    t.eq(seen.module, "data.monsters.cr_2")
    t.eq(seen.error, "data/monsters/cr_2.lua:27: unexpected symbol near '='")
    package.loaded["data.monsters.cr_2"] = kept
    t.eq(slices.load("data.monsters.cr_2").ogre.name, "Ogre")
    t.eq(failure_of("data/monsters/cr_2.lua", slices.failures()), nil)
end)

H.test("a monster band that fails to load is skipped; the other bands load", function()
    local ok, monsters, logged = reload_with("data.monsters", "data.monsters.cr_5_8", function()
        error("data/monsters/cr_5_8.lua:9: attempt to call a nil value (global 'abilities')", 0)
    end)
    t.ok(ok, tostring(monsters))
    t.eq(monsters.troll, nil)
    t.eq(monsters.ogre.name, "Ogre")
    t.eq(monsters.hyena.name, "Hyena")
    t.eq(logged[1].fields.file, "data/monsters/cr_5_8.lua")
end)

H.test("a slice that returns no table is a failed slice", function()
    local ok, monsters, logged = reload_with("data.monsters", "data.monsters.cr_1", function() return true end)
    t.ok(ok, tostring(monsters))
    t.eq(logged[1].fields.error, "the slice returned boolean, not a table")
end)

H.test("an effect-code slice not written yet is skipped without a report; a broken one is reported", function()
    local ok, defs, logged = reload_with("rules.spells.all", "rules.spells.level9", function()
        error("module 'rules.spells.level9' not found; tried rules/spells/level9.lua", 0)
    end)
    t.ok(ok, tostring(defs))
    t.eq(#logged, 0)
    t.eq(type(defs.eldritch_blast.resolve), "function")
    ok, defs, logged = reload_with("rules.spells.all", "rules.spells.level9", function()
        error("rules/spells/level9.lua:3: '=' expected near 'wish'", 0)
    end)
    t.ok(ok, tostring(defs))
    t.eq(logged[1].fields.file, "rules/spells/level9.lua")
    t.eq(type(defs.eldritch_blast.resolve), "function")
end)

H.test("a monster trait file that fails to load is skipped and reported", function()
    local ok, _, logged = reload_with("rules.features.monsters", "rules.features.monsters.cr_1", function()
        error("rules/features/monsters/cr_1.lua:5: unfinished string near '\"Brute'", 0)
    end)
    t.ok(ok)
    local files = {}
    for _, line in ipairs(logged) do files[line.fields.file] = true end
    t.ok(files["rules/features/monsters/cr_1.lua"], "cr_1 reported")
end)

H.test("a spell listed twice or in the wrong level's slice is still a hard error", function()
    local ok, err = reload_with("data.spells", "data.spells.level4", function()
        return { fireball = { name = "Fireball", level = 3 } }
    end)
    t.eq(ok, false)
    t.ok(tostring(err):find("spell fireball is listed twice", 1, true), tostring(err))
    ok, err = reload_with("data.spells", "data.spells.level4", function()
        return { cone_of_cold = { name = "Cone of Cold", level = 5 } }
    end)
    t.eq(ok, false)
    t.ok(tostring(err):find("spell cone_of_cold is not in its level's slice", 1, true), tostring(err))
end)

H.test("a monster in the wrong band is still a hard error", function()
    local ok, err = reload_with("data.monsters", "data.monsters.cr_1", function()
        return { imp = { name = "Imp", cr = "1" }, quasit = { name = "Quasit", cr = "2" } }
    end)
    t.eq(ok, false)
    t.ok(tostring(err):find("monster quasit (CR 2) is not in band cr_1", 1, true), tostring(err))
end)

-- The suite fails on a broken committed slice: each one is loaded afresh from its file.
H.test("every committed spell and monster slice loads cleanly", function()
    local modules = {}
    for _, slice in ipairs(slices.SPELLS) do
        modules[#modules + 1] = { "data.spells." .. slice }
        modules[#modules + 1] = { "rules.spells." .. slice, true }
    end
    for _, band in ipairs(slices.BANDS) do
        modules[#modules + 1] = { "data.monsters." .. band }
        modules[#modules + 1] = { "rules.features.monsters." .. band, true, true }
    end
    local problems = {}
    for _, entry in ipairs(modules) do
        local module, optional, any_value = entry[1], entry[2], entry[3]
        local kept = package.loaded[module]
        package.loaded[module] = nil
        local ok, value = pcall(require, module)
        local missing = not ok and optional and tostring(value):find("module '" .. module .. "' not found", 1, true)
        if not missing and not (ok and (any_value or type(value) == "table")) then
            problems[#problems + 1] = module .. ": " .. tostring(value)
        end
        package.loaded[module] = kept
    end
    t.eq(problems, {})
    t.eq(slices.failures(), {})
end)

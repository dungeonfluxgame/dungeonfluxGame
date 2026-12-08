-- Persistent zones (rules/zones.lua): a spell's `persist` data makes a status on its caster that
-- triggers on entering, at turn start and end, per 5 feet moved, drifts, slows and blocks.
-- Test spells are added to the spell data for one test and removed after it.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local rules = require("rules")
local data = require("data.spells")
local zones = require("rules.zones")

local function with_spells(defs, fn)
    for id, spell in pairs(defs) do
        spell.id = id
        spell.name = spell.name or id
        spell.school = "evocation"
        spell.page = 1
        spell.components = spell.components or { "v", "s" }
        spell.cast = spell.cast or "action"
        spell.duration = "1_minute"
        data[id] = spell
    end
    local ok, err = pcall(fn)
    for id in pairs(defs) do data[id] = nil end
    if not ok then error(err, 0) end
end

local function ids(defs)
    local list = {}
    for id in pairs(defs) do list[#list + 1] = id end
    return list
end

local function run(defs, opts, fn)
    with_spells(defs, function()
        opts.spells = ids(defs)
        K.start(opts)
        fn()
    end)
end

local EMANATION = { t_emanation = { level = 3, range = "self", concentration = true, duration_rounds = 10,
    area = { shape = "emanation", size = 10, origin = "self" }, save = { ability = "wis", half = true },
    damage = { { dice = { 3, 8 }, type = "radiant" } },
    persist = { follows = "caster", triggers = { enter = true, turn_end = true } } } }

H.test("zone: an Emanation that follows its caster saves and damages a creature it newly reaches", function()
    run(EMANATION, { foes = { K.foe("a", 6, 1), K.foe("b", 8, 1) } }, function()
        H.rig({})
        t.ok(K.cast("t_emanation"))
        t.ok(H.view("caster").conditions.zone_t_emanation, "the zone is a status on the caster")
        t.eq(H.view("a").health.hp, 11, "nothing at the cast: nobody is inside")
        H.activate("a")
        H.rig({ { 3, 3, 3 }, { 5 } })
        local ok, events = rules.apply("a", { kind = "move", path = { { col = 5, row = 1 }, { col = 4, row = 1 },
            { col = 3, row = 1 } } })
        t.ok(ok, tostring(events))
        t.eq(H.view("a").health.hp, 11 - 9, "9 Radiant on a failed save (WIS 5 < DC 14)")
        t.eq(#H.named(events, "zone_effect"), 1)
        t.eq(H.left(), 0)
        -- The caster walks toward b: the zone moves with it and reaches b.
        rules.end_turn("a")
        H.activate("caster")
        H.rig({ { 2, 2, 2 }, { 20 } })
        local moved = rules.apply("caster", { kind = "move", path = { { col = 1, row = 2 }, { col = 2, row = 3 },
            { col = 3, row = 4 }, { col = 4, row = 4 }, { col = 5, row = 4 }, { col = 6, row = 3 } } })
        t.ok(moved)
        t.eq(H.view("b").health.hp, 11 - 3, "a successful save halves 6 Radiant")
    end)
end)

H.test("zone: a creature is affected once per turn by the same zone", function()
    run(EMANATION, { foes = { K.foe("a", 5, 1) } }, function()
        H.rig({})
        t.ok(K.cast("t_emanation"))
        H.activate("a")
        H.rig({ { 1, 1, 1 }, { 5 } })
        t.ok(rules.apply("a", { kind = "move", path = { { col = 4, row = 1 }, { col = 3, row = 1 } } }))
        t.eq(H.view("a").health.hp, 11 - 3, "entering saved and took damage")
        t.ok(rules.end_turn("a"), "ending the turn inside does not roll again")
        t.eq(H.left(), 0)
        t.eq(H.view("a").health.hp, 11 - 3)
    end)
end)

H.test("zone: ending a turn inside saves when the creature did not enter this turn", function()
    run(EMANATION, { foes = { K.foe("a", 3, 1) } }, function()
        H.rig({})
        t.ok(K.cast("t_emanation"))
        H.activate("a")
        H.rig({ { 2, 2, 2 }, { 5 } })
        t.ok(rules.end_turn("a"))
        t.eq(H.view("a").health.hp, 11 - 6)
    end)
end)

local SPIKES = { t_spikes = { level = 2, range = 150, concentration = true, duration_rounds = 100,
    area = { shape = "sphere", size = 20, origin = "point" },
    persist = { difficult = true, once_per_turn = false, triggers = { per_5ft = true },
        parts = { { dice = { 2, 4 }, type = "piercing" } } } } }

H.test("zone: Spike Growth style, difficult terrain and damage for every square moved inside", function()
    run(SPIKES, { foes = { K.foe("a", 12, 1) } }, function()
        H.rig({})
        t.ok(K.cast("t_spikes", { point = { col = 6, row = 1 } }))
        t.ok(#H.view("caster").conditions.zone_t_spikes.instances[1].squares > 0)
        H.activate("a")
        H.rig({ { 1, 1 }, { 2, 2 } })
        local ok, events = rules.apply("a", { kind = "move", path = { { col = 11, row = 1 }, { col = 10, row = 1 },
            { col = 9, row = 1 } } })
        t.ok(ok, tostring(events))
        t.eq(H.named(events, "move")[1].cost_ft, 5 + 10 + 10, "each square inside costs 5 more")
        t.eq(H.view("a").health.hp, 11 - 2 - 4, "2d4 at each of the two squares inside")
    end)
end)

H.test("zone: the zone ends with the caster's Concentration; terrain and damage go with it", function()
    run(SPIKES, { foes = { K.foe("a", 12, 1) } }, function()
        H.rig({})
        t.ok(K.cast("t_spikes", { point = { col = 6, row = 1 } }))
        require("rules.concentration").stop(H.ctx(), H.view("caster"), "test")
        t.eq(H.view("caster").conditions.zone_t_spikes, nil)
        H.activate("a")
        H.rig({})
        local ok, events = rules.apply("a", { kind = "move", path = { { col = 11, row = 1 }, { col = 10, row = 1 },
            { col = 9, row = 1 } } })
        t.ok(ok, tostring(events))
        t.eq(H.named(events, "move")[1].cost_ft, 15)
        t.eq(H.view("a").health.hp, 11)
    end)
end)

local CLOUD = { t_cloud = { level = 5, range = 120, concentration = true, duration_rounds = 10,
    area = { shape = "sphere", size = 20, origin = "point" }, save = { ability = "con" },
    damage = { { dice = { 5, 8 }, type = "poison" } },
    persist = { heavily_obscured = true, on_cast = true, drift = { ft = 10 },
        triggers = { enter = true, turn_start = true } } } }

H.test("zone: Cloudkill style, hits at the cast, drifts 10 ft away each caster turn, saves at turn start", function()
    run(CLOUD, { foes = { K.foe("a", 9, 1), K.foe("far", 19, 1) } }, function()
        H.rig({ { 1, 1, 1, 1, 1 }, { 2 } })
        t.ok(K.cast("t_cloud", { point = { col = 8, row = 1 } }))
        t.eq(H.view("a").health.hp, 11 - 5, "the creature inside saved at the cast: CON +1, 3 < 14, full damage")
        t.eq(H.view("far").health.hp, 11)
        local instance = H.view("caster").conditions.zone_t_cloud.instances[1]
        t.ok(instance.heavily_obscured and #instance.squares > 0, "squares for rules/sight.lua")
        K.next_turn()
        t.eq(H.view("caster").conditions.zone_t_cloud.instances[1].origin, { col = 10, row = 1 }, "moved 10 ft away")
    end)
end)

local WALL = { t_wall = { level = 4, range = 120, concentration = true, duration_rounds = 10,
    area = { shape = "line", size = 20, origin = "point" }, persist = { blocks = true } } }

H.test("zone: a wall is placed at a point toward a direction and nobody steps into it", function()
    run(WALL, { foes = { K.foe("a", 4, 3) } }, function()
        H.rig({})
        t.ok(K.cast("t_wall", { point = { col = 5, row = 1 }, toward = { col = 5, row = 5 } }))
        local squares = H.view("caster").conditions.zone_t_wall.instances[1].squares
        t.ok(#squares >= 3, "a line of squares")
        H.activate("a")
        local ok = rules.apply("a", { kind = "move", path = { { col = 5, row = 3 } } })
        t.eq(ok, false, "the wall square cannot be entered")
        t.eq(H.view("a").pos, { col = 4, row = 3 })
    end)
end)

H.test("zone: Cone and Line need a direction at a point", function()
    run(WALL, { foes = { K.foe("a", 4, 3) } }, function()
        local ok, reason = K.cast("t_wall", { point = { col = 5, row = 1 } })
        t.eq(ok, false)
        t.eq(reason, "no_direction")
    end)
end)

local SHELL = { t_dome = { level = 5, range = 120, concentration = true, duration_rounds = 10,
    area = { shape = "sphere", size = 20, origin = "point" }, persist = { shell = true, blocks = true } } }

H.test("zone: a ring or dome keeps only the band at the edge of its Sphere", function()
    run(SHELL, { foes = {} }, function()
        t.ok(K.cast("t_dome", { point = { col = 10, row = 8 } }))
        local set = {}
        for _, square in ipairs(H.view("caster").conditions.zone_t_dome.instances[1].squares) do
            set[square.col .. "," .. square.row] = true
        end
        t.ok(set["14,8"], "4 squares out is the wall")
        t.ok(set["10,12"])
        t.eq(set["10,8"], nil, "the middle is open")
        t.eq(set["12,8"], nil)
    end)
end)

local PANELS = { t_stone = { level = 5, range = 120, concentration = true, duration_rounds = 100,
    area = { shape = "line", size = 20, origin = "point" },
    persist = { blocks = true, panel = { hp = 30, ac = 15, squares_per = 2, immune = { "poison" } } } } }

H.test("zone: wall panels have Hit Points; a broken panel is a gap", function()
    run(PANELS, { foes = { K.foe("a", 4, 3) } }, function()
        t.ok(K.cast("t_stone", { point = { col = 5, row = 1 }, toward = { col = 5, row = 5 } }))
        local ctx = H.ctx()
        local rec = zones.all(ctx)[1]
        t.eq(#rec.instance.panels, 2, "four squares, two 10-ft panels")
        t.eq(zones.damage_wall(ctx, rec, { col = 5, row = 2 }, 12, "fire"), 18)
        t.eq(zones.damage_wall(ctx, rec, { col = 5, row = 3 }, 99, "poison"), 18, "immune")
        t.eq(zones.step_cost(H.ctx(), H.view("a"), 5, 3), zones.BLOCKED)
        t.eq(zones.damage_wall(ctx, rec, { col = 5, row = 2 }, 18, "fire"), 0)
        local after = H.ctx()
        t.eq(zones.step_cost(after, H.view("a"), 5, 3), 0, "the first panel is gone")
        t.eq(zones.step_cost(after, H.view("a"), 5, 4), zones.BLOCKED, "the second stands")
    end)
end)

local BOLT = { t_bolt = { level = 1, range = 60, save = { ability = "dex" }, damage = { { dice = { 1, 6 }, type = "fire" } } } }

local function with_pair(first, fn)
    local defs = {}
    for id, spell in pairs(first) do defs[id] = spell end
    for id, spell in pairs(BOLT) do defs[id] = spell end
    run(defs, { foes = { K.foe("a", 9, 3) } }, fn)
end

H.test("zone: a wall of force blocks spells aimed through it; silence blocks Verbal spells; antimagic blocks all", function()
    local defs = { t_force = { level = 5, range = 120, concentration = true, duration_rounds = 100,
        area = { shape = "line", size = 20, origin = "point" }, persist = { blocks = true, blocks_effects = true } } }
    with_pair(defs, function()
        H.place("caster", 1, 3)
        t.ok(K.cast("t_force", { point = { col = 5, row = 1 }, toward = { col = 5, row = 5 } }))
        K.next_turn()
        t.eq(select(2, K.cast("t_bolt", { target = "a" })), "blocked_by_wall")
    end)
    local quiet = { t_quiet = { level = 2, range = 120, concentration = true, duration_rounds = 100,
        area = { shape = "sphere", size = 20, origin = "point" }, persist = { silence = true } } }
    with_pair(quiet, function()
        t.ok(K.cast("t_quiet", { point = { col = 2, row = 1 } }))
        K.next_turn()
        t.eq(select(2, K.cast("t_bolt", { target = "a" })), "silenced")
    end)
    local field = { t_field = { level = 8, range = "self", concentration = true, duration_rounds = 100,
        area = { shape = "sphere", size = 10, origin = "self" }, persist = { follows = "caster", antimagic = true } } }
    with_pair(field, function()
        t.ok(K.cast("t_field"))
        K.next_turn()
        t.eq(select(2, K.cast("t_bolt", { target = "a" })), "antimagic_field")
    end)
end)

local ORB = { t_orb = { level = 2, range = 60, cast = "action", concentration = true, duration_rounds = 10,
    area = { shape = "sphere", size = 5, origin = "point" }, save = { ability = "dex", half = true },
    damage = { { dice = { 2, 6 }, type = "fire" } },
    persist = { triggers = { turn_end = true, enter = true }, move = { cost = "bonus_action", ft = 30 } } } }

H.test("zone: a Flaming Sphere style zone is moved by a Bonus Action up to its limit", function()
    run(ORB, { foes = { K.foe("a", 12, 1) } }, function()
        t.ok(K.cast("t_orb", { point = { col = 6, row = 1 } }))
        t.eq(select(2, K.cast("t_orb", { move = true, point = { col = 14, row = 1 } })), "too_far")
        H.rig({ { 3, 3 }, { 1 } })
        t.ok(K.cast("t_orb", { move = true, point = { col = 11, row = 1 } }))
        t.eq(H.view("caster").conditions.zone_t_orb.instances[1].origin, { col = 11, row = 1 })
        t.eq(H.view("a").health.hp, 11 - 6, "the foe it rolled up to saved and took the damage")
        t.eq(H.view("caster").res.bonus_action, 0)
        t.eq(select(2, K.cast("t_orb", { move = true, point = { col = 10, row = 1 } })), "no_bonus_action")
    end)
end)

local FIELD = { t_field2 = { level = 8, range = "self", concentration = true, duration_rounds = 100,
    area = { shape = "emanation", size = 10, origin = "self" },
    persist = { follows = "caster", antimagic = true, include_origin = true } } }

H.test("zone: an emanation can include the caster's own square, and an Antimagic Field refuses its caster", function()
    with_spells(FIELD, function()
        K.start({ spells = { "t_field2", "fire_bolt" }, foes = { K.foe("a", 20, 3) } })
        t.ok(K.cast("t_field2"))
        local rec = zones.all(H.ctx())[1]
        t.ok(rec.set[require("rules.grid").key(H.view("caster").pos.col, H.view("caster").pos.row)],
            "the caster's square is in")
        K.next_turn()
        t.eq(select(2, K.cast("fire_bolt", { target = "a" })), "antimagic_field")
    end)
end)

local ANTILIFE = { t_shell = { level = 5, range = "self", concentration = true, duration_rounds = 100,
    area = { shape = "emanation", size = 10, origin = "self" },
    persist = { follows = "caster", blocks = true, blocks_except_types = { "construct", "undead" } } } }

H.test("zone: a blocking zone can spare some creature types (Antilife Shell)", function()
    run(ANTILIFE, { foes = { K.foe("a", 4, 3) } }, function()
        t.ok(K.cast("t_shell"))
        local ctx = H.ctx()
        local mover = H.view("a")
        t.eq(zones.step_cost(ctx, mover, 3, 3), zones.BLOCKED, "a humanoid is stopped")
        mover.stats.creature_type = "undead"
        t.eq(zones.step_cost(ctx, mover, 3, 3), 0, "an undead walks through")
    end)
end)

local STRIKE = { t_strike = { level = 5, range = 60, save = { ability = "dex", half = true },
    damage = { { dice = { 4, 6 }, type = "fire" }, { dice = { 4, 6 }, type = "radiant" } },
    upcast = { dice = 1, parts = { 1, 2 } } } }

H.test("spell data: every part listed in upcast.parts gains the upcast dice", function()
    with_spells(STRIKE, function()
        local spells = require("rules.spells")
        local parts = spells.damage_parts(nil, data.t_strike, 7)
        t.eq(parts[1].dice[1], 6)
        t.eq(parts[2].dice[1], 6)
        data.t_strike.upcast.parts = nil
        parts = spells.damage_parts(nil, data.t_strike, 7)
        t.eq(parts[2].dice[1], 4, "by default only the first part scales")
    end)
end)

H.test("Flaming Sphere: a 5-ft sphere with a 3x3 trigger area; moved, it stops at the first creature and it saves", function()
    K.start({ spells = { "flaming_sphere" }, foes = { K.foe("a", 8, 1) } })
    t.ok(K.cast("flaming_sphere", { point = { col = 4, row = 1 } }))
    local rec = zones.all(H.ctx())[1]
    t.eq(#rec.instance.squares, 9, "the squares within 5 ft of the sphere")
    H.rig({ { 4, 3 }, { 5 } })
    t.ok(K.cast("flaming_sphere", { move = true, point = { col = 10, row = 1 } }))
    t.eq(H.view("caster").conditions.zone_flaming_sphere.instances[1].origin, { col = 8, row = 1 }, "stopped at a")
    t.eq(H.view("a").health.hp, 11 - 7, "rammed: the save failed")
end)

H.test("Blade Barrier: the ring form is a band at the edge of a 60-ft circle", function()
    K.start({ spells = { "blade_barrier" }, foes = { K.foe("edge", 16, 7), K.foe("mid", 10, 7) } })
    t.eq(select(2, K.cast("blade_barrier", { point = { col = 10, row = 7 }, form = "cube" })), "unknown_form")
    H.rig({ { 5, 5, 5, 5, 5, 5 }, { 2 } })
    local ok, events = K.cast("blade_barrier", { point = { col = 10, row = 7 }, form = "ring" })
    t.ok(ok, tostring(events))
    t.ok(H.view("edge").health.hp < 11, "the edge is the wall")
    t.eq(H.view("mid").health.hp, 11, "the middle is open")
end)

local BUFF = { t_hero = { level = 1, range = "touch", allies = true, effect = "t_hero", duration_rounds = 10,
    condition_immunity = { "frightened" }, resistance = { "fire" }, ac_floor = 17 } }

H.test("buff data: condition_immunity, resistance and ac_floor reach the status", function()
    run(BUFF, { foes = {} }, function()
        t.ok(K.cast("t_hero", { target = "caster" }))
        local status = H.view("caster").conditions.t_hero.instances[1]
        t.eq(status.condition_immunity, { "frightened" })
        t.eq(status.resistance, { "fire" })
        t.eq(status.ac_floor, 17)
    end)
end)

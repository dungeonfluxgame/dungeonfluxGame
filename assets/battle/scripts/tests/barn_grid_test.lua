-- The Barn-shaped floor: 12 x 9 with pillars (no floor) and a few walls. Seeded fights on it.
t.grid{
    cols = 12, rows = 9,
    no_floor = { { 4, 2 }, { 4, 6 }, { 7, 2 }, { 7, 6 } },
    walls = { { 5, 4, 6, 4 }, { 5, 3, 5, 4 }, { 6, 3, 6, 4 } },
}

local tactics = require("tactics")
local turns = require("turns")
local T = {}

local function play(max_ticks)
    turns.start(require("encounter"))
    local all, seen = {}, 0
    for _ = 1, max_ticks do
        local phase = turns.tick()
        for _, e in ipairs(ecs.get_resource("battle.feed") or {}) do
            if e.seq > seen then all[#all + 1] = e; seen = e.seq end
        end
        if phase == "ended" then break end
    end
    return all
end

local function who_of(e)
    local p = e.payload
    return p.who or p.attacker
end

function T.melee_fighter_closes_instead_of_shooting_a_bow()
    local events = play(1500)
    local shots, melee = 0, 0
    for _, e in ipairs(events) do
        if e.name == "attack_roll" and e.payload.attacker == "hero_fighter" then
            if e.payload.mode == "ranged" then shots = shots + 1 else melee = melee + 1 end
        end
    end
    t.eq(shots, 0, "the melee Fighter shot a bow")
    t.ok(melee > 0, "the melee Fighter never swung a melee weapon")
end

function T.no_creature_wastes_a_turn()
    local events = play(1500)
    local current, idle, dead = nil, {}, {}
    for _, e in ipairs(events) do
        if e.name == "died" then dead[e.payload.who] = true end
        if e.name == "turn_start" and not dead[e.payload.who] then current = { who = e.payload.who, n = 0, round = e.payload.round } end
        if current and e.name ~= "turn_start" and e.name ~= "turn_end" and who_of(e) == current.who then
            current.n = current.n + 1
        end
        if e.name == "turn_end" and current then
            if current.n == 0 then idle[#idle + 1] = current.who .. "@" .. tostring(current.round) end
            current = nil
        end
    end
    t.eq(#idle, 0, "turns with no action: " .. table.concat(idle, ","))
end

return T

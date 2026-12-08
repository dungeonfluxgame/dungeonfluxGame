-- The default battle: edit the table at the top, save, and the next battle uses it.
-- Returns the encounter table `rules.begin` takes.

local SETUP = {
    level_id = "58d333ae", -- The Barn
    scene_id = "barn",
    seed = 20261207,
    heroes = {
        { id = "hero_fighter", name = "Brannoch", class = "fighter", build = "melee", level = 3 },
        { id = "hero_archer", name = "Ilsa", class = "fighter", build = "longbow", level = 3 },
    },
    monsters = {
        { id = "goblin_1", name = "Goblin", kind = "goblin" },
        { id = "goblin_2", name = "Goblin", kind = "goblin" },
        { id = "wolf_1", name = "Wolf", kind = "wolf" },
    },
    -- Heroes start in the first columns from the west, monsters from the east.
    hero_first_col = 1,
    monster_first_col = nil, -- nil: the last column of the grid
}

local FALLBACK_COLS, FALLBACK_ROWS = 20, 14

local function grid_size()
    if host and host.grid and host.grid.size then
        local cols, rows = host.grid.size()
        if cols and rows and cols > 0 and rows > 0 then
            return cols, rows
        end
    end
    return FALLBACK_COLS, FALLBACK_ROWS
end

local function is_open(col, row)
    if host and host.grid and host.grid.open then
        return host.grid.open(col, row)
    end
    return true
end

-- Open squares for `count` combatants: scan columns from the edge inward, rows from the middle out.
local function pick_squares(count, first_col, step)
    local cols, rows = grid_size()
    local squares = {}
    local mid = math.floor((rows - 1) / 2)
    local order = { mid }
    for offset = 1, rows do
        if mid - offset >= 0 then order[#order + 1] = mid - offset end
        if mid + offset <= rows - 1 then order[#order + 1] = mid + offset end
    end
    local col = first_col
    while #squares < count and col >= 0 and col < cols do
        for _, row in ipairs(order) do
            if #squares >= count then break end
            if is_open(col, row) then
                squares[#squares + 1] = { col = col, row = row }
            end
        end
        col = col + step
    end
    return squares
end

local function copy_with_start(entry, square)
    local out = {}
    for key, value in pairs(entry) do out[key] = value end
    out.col, out.row = square.col, square.row
    return out
end

local function build()
    local cols = grid_size()
    local hero_squares = pick_squares(#SETUP.heroes, SETUP.hero_first_col, 1)
    local monster_squares = pick_squares(#SETUP.monsters, SETUP.monster_first_col or (cols - 2), -1)
    local heroes, monsters = {}, {}
    for index, entry in ipairs(SETUP.heroes) do
        heroes[index] = copy_with_start(entry, hero_squares[index] or { col = 0, row = index })
    end
    for index, entry in ipairs(SETUP.monsters) do
        monsters[index] = copy_with_start(entry, monster_squares[index] or { col = cols - 1, row = index })
    end
    return {
        level_id = SETUP.level_id,
        scene_id = SETUP.scene_id,
        seed = SETUP.seed,
        heroes = heroes,
        monsters = monsters,
    }
end

return build()

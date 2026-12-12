-- The default battle: edit the table at the top, save, and the next battle uses it.
-- Returns the encounter table `rules.begin` takes.

local SETUP = {
    -- Used when the host's `battle.config` names no level and scene (the host names the level the
    -- page shows; the demo is the scene manifest with `default: true`, the Church).
    level_id = "34eb266d", -- Church of the Holy Apostles
    scene_id = "church",
    seed = 20261207,
    preset = "default", -- one of PRESETS below
    -- Used when `battle.party` is empty.
    default_heroes = {
        { id = "hero_fighter", name = "Brannoch", class = "fighter", build = "melee", level = 3 },
        { id = "hero_archer", name = "Ilsa", class = "fighter", build = "longbow", level = 3 },
    },
    -- Level 20 champions used automatically by the `gauntlet_*` presets when `battle.party` is empty.
    gauntlet_heroes = {
        { id = "ser_veyra", name = "Ser Veyra", class = "paladin", build = "devotion", level = 20 },
        { id = "master_kuro", name = "Master Kuro", class = "monk", build = "open_hand", level = 20 },
        { id = "archmage_orion", name = "Archmage Orion", class = "wizard", build = "evoker", level = 20 },
        { id = "high_priestess_lyra", name = "High Priestess Lyra", class = "cleric", build = "life", level = 20 },
    },
    -- Heroes start in the columns from this share of the grid's width in from the west, monsters
    -- the same share in from the east: close enough that the fight starts within a few turns.
    start_inset_share = 0.2,
}

-- Monster groups, chosen by SETUP.preset (or by `battle.config.preset` when the host sets it).
local PRESETS = {
    default = {
        { name = "Goblin", kind = "goblin" }, { name = "Goblin", kind = "goblin" }, { name = "Wolf", kind = "wolf" },
    },
    goblin_ambush = {
        { name = "Goblin", kind = "goblin" }, { name = "Goblin", kind = "goblin" },
        { name = "Goblin", kind = "goblin" }, { name = "Goblin", kind = "goblin" },
    },
    wolves = {
        { name = "Wolf", kind = "wolf" }, { name = "Wolf", kind = "wolf" }, { name = "Wolf", kind = "wolf" },
    },
    skeletons_and_zombie = {
        { name = "Skeleton", kind = "skeleton" }, { name = "Skeleton", kind = "skeleton" },
        { name = "Zombie", kind = "zombie" },
    },
    -- Poisoners: each Dretch's Fetid Cloud (1/Day, CON save, Poisoned until the end of the target's
    -- next turn; rules/features/monsters/cr_1_4.lua), the Quasit's Rend and the Giant Vulture's Gouge
    -- (Poisoned until the end of a turn, SRD 5.2.1 pp. 281, 317, 354).
    poisoners = {
        { name = "Dretch", kind = "dretch" }, { name = "Dretch", kind = "dretch" },
        { name = "Quasit", kind = "quasit" }, { name = "Giant Vulture", kind = "giant_vulture" },
    },
    -- There is no Bandit Captain stat block yet: a Scout leads the bandits.
    bandit_captain = {
        { name = "Captain", kind = "scout" }, { name = "Bandit", kind = "bandit" },
        { name = "Bandit", kind = "bandit" }, { name = "Bandit", kind = "bandit" },
    },
    -- A dev check of the falls: Medium Berserkers (Greataxe 1d12 + 3, SRD 5.2.1 p. 263) fit the
    -- narrow levels a Large Ogre cannot path through, and can drop a level 1 hero, so heroes go
    -- down and die on the battlefield.
    heroes_fall = {
        { name = "Berserker", kind = "berserker" }, { name = "Berserker", kind = "berserker" },
        { name = "Berserker", kind = "berserker" },
    },
    -- The Bell Before Dusk (1st predefined adventure) climax tech-demo battle at the River Gate:
    -- two drowned riverbed husks climbing the flooded steps plus one of Ilse Corran's bargemen
    -- guarding the crated moon-bell. Tuned for a fast, winnable Level 1-3 showcase fight.
    bell_before_dusk_gate = {
        { name = "Drowned Husk", kind = "zombie" },
        { name = "Silt Husk", kind = "zombie" },
        { name = "Barge Guard", kind = "bandit" },
    },
    -- The Crucible of the Ashen Crown: 5 escalating brutal high-level gauntlet waves.
    gauntlet_w1_ambush = {
        { name = "Velvet Blade", kind = "assassin" },
        { name = "Shadow Stalker", kind = "assassin" },
        { name = "Cinder Fiend", kind = "barbed_devil" },
        { name = "Brimstone Guard", kind = "barbed_devil" },
    },
    gauntlet_w2_vampire = {
        { name = "Lord Cassian", kind = "vampire" },
        { name = "Night Fang", kind = "assassin" },
        { name = "Crimson Blade", kind = "assassin" },
        { name = "Hellspike", kind = "barbed_devil" },
    },
    gauntlet_w3_dragons = {
        { name = "Maledrix the Mire", kind = "adult_black_dragon" },
        { name = "Stormcoil", kind = "behir" },
        { name = "Gale Wraith", kind = "air_elemental" },
    },
    gauntlet_w4_sanctum = {
        { name = "Vizier Malakor", kind = "rakshasa" },
        { name = "Frostmaw", kind = "adult_white_dragon" },
        { name = "Lady Vespera", kind = "vampire" },
    },
    gauntlet_w5_finale = {
        { name = "Ignis-Vorn", kind = "balor" },
        { name = "Vorathax", kind = "ancient_black_dragon" },
    },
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

local function height_of(col, row)
    if host and host.grid and host.grid.height then return host.grid.height(col, row) end
    return nil
end

-- Open squares for `count` combatants: scan columns from `first_col` out to its edge (`step` points
-- inward, away from that edge), then inward from it; rows from the middle out.
-- Everyone starts on the floor level of the first square found; if that level has too few open
-- squares, the rest are taken from any level.
local function pick_squares(count, first_col, step)
    local cols, rows = grid_size()
    local mid = math.floor((rows - 1) / 2)
    local order = { mid }
    for offset = 1, rows do
        if mid - offset >= 0 then order[#order + 1] = mid - offset end
        if mid + offset <= rows - 1 then order[#order + 1] = mid + offset end
    end
    local columns = {}
    for col = first_col, step > 0 and 0 or cols - 1, -step do columns[#columns + 1] = col end
    for col = first_col + step, step > 0 and cols - 1 or 0, step do columns[#columns + 1] = col end
    local open_squares = {}
    for _, col in ipairs(columns) do
        for _, row in ipairs(order) do
            if is_open(col, row) then
                open_squares[#open_squares + 1] = { col = col, row = row, height = height_of(col, row) }
            end
        end
    end
    local level = open_squares[1] and open_squares[1].height
    local squares = {}
    for _, square in ipairs(open_squares) do
        if #squares < count and square.height == level then squares[#squares + 1] = square end
    end
    for _, square in ipairs(open_squares) do
        if #squares >= count then break end
        local taken = false
        for _, got in ipairs(squares) do if got == square then taken = true end end
        if not taken then squares[#squares + 1] = square end
    end
    return squares
end

local function copy_with_start(entry, square)
    local out = {}
    for key, value in pairs(entry) do out[key] = value end
    out.col, out.row = square.col, square.row
    return out
end

-- The game's hero sheets, from the `battle.party` resource (a list of sheet tables), or nil.
-- Filters out any internal `__df_dynamic_encounter` envelope forwarded by the host.
local function party_sheets()
    local party = ecs and ecs.get_resource and ecs.get_resource("battle.party")
    if type(party) ~= "table" then return nil end
    local raw = party.heroes or party
    local sheets = {}
    for _, entry in ipairs(raw) do
        if type(entry) == "table" and not entry.__df_dynamic_encounter then
            sheets[#sheets + 1] = entry
        end
    end
    if #sheets == 0 then return nil end
    return sheets
end

-- Dynamic scene-matched encounter spec passed by `df-battle-host` via `battle.encounter` or a
-- `__df_dynamic_encounter` envelope inside `battle.party` (survives runtime reset deterministically).
local function dynamic_encounter()
    if not (ecs and ecs.get_resource) then return nil end
    local direct = ecs.get_resource("battle.encounter")
    if type(direct) == "table" and type(direct.enemies) == "table" and #direct.enemies > 0 then
        return direct
    end
    local party = ecs.get_resource("battle.party")
    if type(party) == "table" then
        local raw = party.heroes or party
        for _, entry in ipairs(raw) do
            if type(entry) == "table" and entry.__df_dynamic_encounter and type(entry.encounter) == "table" then
                if ecs.set_resource then
                    ecs.set_resource("battle.encounter", entry.encounter)
                end
                return entry.encounter
            end
        end
    end
    return nil
end

local function hero_entries()
    local sheets = party_sheets()
    if not sheets then
        local config = ecs and ecs.get_resource and ecs.get_resource("battle.config")
        local preset = tostring((config and config.preset) or SETUP.preset)
        if preset:sub(1, 9) == "gauntlet_" then return SETUP.gauntlet_heroes end
        return SETUP.default_heroes
    end
    local out = {}
    for index, sheet in ipairs(sheets) do
        local id = tostring(sheet.id or sheet.name or index)
        if type(sheet.ability_scores) == "table" then
            out[index] = { id = id, name = sheet.name, sheet = sheet }
        else
            out[index] = {
                id = id,
                name = sheet.name,
                class = sheet.class or "fighter",
                build = sheet.build,
                level = sheet.level or 1,
            }
        end
    end
    return out
end

local function monster_entries(hero_count)
    local config = ecs and ecs.get_resource and ecs.get_resource("battle.config")
    local name = (config and config.preset) or SETUP.preset
    local group = assert(PRESETS[name], "unknown encounter preset " .. tostring(name))
    local count = #group
    local is_gauntlet = tostring(name):sub(1, 9) == "gauntlet_"
    if not is_gauntlet and type(hero_count) == "number" then
        if hero_count == 1 and count > 2 then
            count = 2
        elseif hero_count > 2 then
            -- Scale enemies to match 3-6 player parties while capping at 6 for clean turn pace.
            count = math.min(6, math.max(count, hero_count))
        end
    end
    local out = {}
    local name_counts = {}
    for index = 1, count do
        local entry = group[((index - 1) % #group) + 1]
        local seen = (name_counts[entry.name] or 0) + 1
        name_counts[entry.name] = seen
        local label = seen == 1 and entry.name or (entry.name .. " " .. seen)
        out[index] = { id = entry.kind .. "_" .. index, name = label, kind = entry.kind }
    end
    return out
end

local function dynamic_monster_entries(dynamic)
    local monsters = require("data.monsters")
    local out = {}
    for index, raw in ipairs(dynamic.enemies or {}) do
        if type(raw) == "table" then
            local kind = tostring(raw.kind or raw.srd_statblock_id or "bandit")
            if not monsters[kind] then kind = monsters.bandit and "bandit" or "guard" end
            local id = tostring(raw.id or (kind .. "_" .. index))
            local name = tostring(raw.name or monsters[kind].name or id)
            local entry = { id = id, name = name, kind = kind }
            if type(raw.hp) == "number" and raw.hp > 0 then entry.hp = math.floor(raw.hp) end
            if type(raw.ac) == "number" and raw.ac > 0 then entry.ac = math.floor(raw.ac) end
            if type(raw.starting_zone) == "string" then entry.starting_zone = raw.starting_zone end
            out[#out + 1] = entry
        end
    end
    return out
end

local function dynamic_ally_entries(dynamic)
    local monsters = require("data.monsters")
    local out = {}
    for index, raw in ipairs(dynamic.allies or {}) do
        if type(raw) == "table" then
            local kind = tostring(raw.kind or raw.srd_statblock_id or "guard")
            if not monsters[kind] then kind = monsters.guard and "guard" or "commoner" end
            local id = tostring(raw.id or ("ally_" .. kind .. "_" .. index))
            local name = tostring(raw.name or monsters[kind].name or id)
            local entry = { id = id, name = name, kind = kind, ally = true }
            if type(raw.hp) == "number" and raw.hp > 0 then entry.hp = math.floor(raw.hp) end
            if type(raw.ac) == "number" and raw.ac > 0 then entry.ac = math.floor(raw.ac) end
            if type(raw.starting_zone) == "string" then entry.starting_zone = raw.starting_zone end
            out[#out + 1] = entry
        end
    end
    return out
end

local function build()
    local cols = grid_size()
    local heroes_in = hero_entries()
    local dynamic = dynamic_encounter()
    local allies_in = dynamic and dynamic_ally_entries(dynamic) or {}
    local hero_side_in = {}
    for _, entry in ipairs(heroes_in) do hero_side_in[#hero_side_in + 1] = entry end
    for _, entry in ipairs(allies_in) do hero_side_in[#hero_side_in + 1] = entry end

    local monsters_in
    if dynamic then
        monsters_in = dynamic_monster_entries(dynamic)
    end
    if not monsters_in or #monsters_in == 0 then
        monsters_in = monster_entries(#heroes_in)
    end

    local inset = math.floor(cols * SETUP.start_inset_share)
    local hero_squares = pick_squares(#hero_side_in, inset, 1)
    local monster_squares = pick_squares(#monsters_in, cols - 1 - inset, -1)
    local config = ecs and ecs.get_resource and ecs.get_resource("battle.config")
    local heroes, monsters = {}, {}
    for index, entry in ipairs(hero_side_in) do
        heroes[index] = copy_with_start(entry, hero_squares[index] or { col = 0, row = index })
    end
    for index, entry in ipairs(monsters_in) do
        monsters[index] = copy_with_start(entry, monster_squares[index] or { col = cols - 1, row = index })
    end
    local out = {
        level_id = (config and config.level_id) or SETUP.level_id,
        scene_id = (config and config.scene_id) or SETUP.scene_id,
        seed = SETUP.seed,
        heroes = heroes,
        monsters = monsters,
    }
    if dynamic then
        if type(dynamic.lighting) == "string" and dynamic.lighting ~= "" then
            out.lighting = dynamic.lighting
        end
        if type(dynamic.surprised_side) == "string" and dynamic.surprised_side ~= "" then
            out.surprised_side = dynamic.surprised_side
        elseif dynamic.surprise == "party_surprised" then
            out.surprised_side = "heroes"
        elseif dynamic.surprise == "enemies_surprised" then
            out.surprised_side = "enemies"
        end
    end
    return out
end

-- The runtime hands this table to `turns.start`, which calls `rebuild` so the party and preset
-- chosen after this module loaded are used.
local encounter = build()
encounter.rebuild = build
return encounter

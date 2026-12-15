-- The default battle: edit the table at the top, save, and the next battle uses it.
-- Returns the encounter table `rules.begin` takes.

local SETUP = {
    -- Used when the host's `battle.config` names no level and scene (the host names the level the
    -- page shows; the demo is the scene manifest with `default: true`, the Church).
    level_id = "74a03f36", -- Slufter - Texel
    scene_id = "scan-74a03f36",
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
    -- A tight 1v1 pure-melee showcase duel capped at 5 rounds.
    duel_1v1_heroes = {
        { id = "hero_fighter", name = "Kaelen", class = "paladin", level = 5, kit = { "longsword" } },
    },
    -- Extended 8-round pure-melee choreography review gauntlet (high HP so both fighters trade
    -- slashes, thrusts, parries, blocks, staggers, and crits across many exchanges).
    choreo_gauntlet_heroes = {
        { id = "hero_fighter", name = "Kaelen", class = "paladin", level = 5, kit = { "longsword" }, hp = 120 },
    },
    -- The exhibition is self-contained. The two sides use the same at-will casting rules.
    duel_heroes = {
        { id = "hero_wizard", name = "Maren", class = "wizard", level = 5, duel_spell = "fire_bolt" },
        { id = "hero_cleric", name = "Wren", class = "cleric", level = 5, duel_spell = "guiding_bolt" },
        { id = "hero_archer", name = "Lyra", class = "ranger", level = 5, duel_spell = "ray_of_frost" },
        { id = "hero_fighter", name = "Kaelen", class = "paladin", level = 5, duel_spell = "magic_missile" },
    },
    -- Four vanguards, two flank archers and a back line including a Life cleric.
    warband_heroes = {
        { id = "hero_fighter", name = "Kaelen", class = "paladin", level = 5 },
        { id = "hero_barbarian", name = "Bram", class = "barbarian", level = 5 },
        { id = "warband_kuro", name = "Kuro", class = "monk", level = 5 },
        { id = "warband_veyra", name = "Veyra", class = "fighter", level = 5 },
        { id = "hero_archer", name = "Lyra", class = "ranger", level = 5 },
        { id = "warband_vex", name = "Vex", class = "rogue", level = 5 },
        { id = "hero_cleric", name = "Wren", class = "cleric", level = 5 },
        { id = "hero_wizard", name = "Maren", class = "wizard", level = 5 },
        { id = "warband_iris", name = "Iris", class = "sorcerer", level = 5, duel_spell = "ray_of_frost" },
        { id = "warband_orion", name = "Orion", class = "warlock", level = 5 },
    },
    warband_reserve = {
        round = 3,
        enemies = {
            { id = "warband_aldric", name = "Aldric", class = "fighter", level = 3, lane = -2,
                kit = { "warhammer", "trident" } },
            { id = "warband_drav", name = "Drav", class = "fighter", level = 3, lane = 2,
                kit = { "war_pick", "blowgun" } },
            { id = "warband_vesper", name = "Vesper", class = "bard", level = 5, lane = 0 },
            { id = "skeleton_13", name = "Rattle", kind = "skeleton", lane = -4 },
            { id = "warband_pike", name = "Pike", class = "druid", level = 5, lane = 4 },
        },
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
    duel_1v1 = {
        { id = "knight_1", name = "Harl", class = "fighter", level = 5, kit = { "longsword" } },
    },
    choreo_gauntlet = {
        { id = "knight_1", name = "Harl", class = "fighter", level = 5, kit = { "longsword" }, hp = 120 },
    },
    spell_duel = {
        { name = "Vaelor", kind = "knight", duel_spell = "lightning_bolt" },
        { name = "Nox", kind = "cultist", duel_spell = "shatter" },
        { name = "Sable", kind = "assassin", duel_spell = "acid_splash" },
        { name = "Corvin", kind = "bandit_captain", duel_spell = "vicious_mockery" },
    },
    warband = {
        { name = "Garran", kind = "berserker" },
        { name = "Harl", kind = "knight" },
        { name = "Rusk", kind = "ogre" },
        { name = "Corvin", kind = "bandit_captain" },
        { name = "Thorn", kind = "skeleton" },
        { name = "Skrit", kind = "goblin" },
        { name = "Sable", kind = "assassin", duel_spell = "acid_splash" },
        { name = "Nox", kind = "cultist", duel_spell = "shatter" },
        { name = "Vaelor", kind = "zombie", duel_spell = "lightning_bolt" },
        { name = "Mord", kind = "bandit", duel_spell = "guiding_bolt" },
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
    -- Prefer the dominant walkable floor level (most open squares in 0.25 m bins, breaking ties
    -- toward the lower floor) so combatants start on real ground rather than isolated prop tops
    -- (car hoods, crates) that happen to sit near the spawn edge.
    local bin_counts = {}
    local best_bin, best_count = nil, 0
    for _, square in ipairs(open_squares) do
        if type(square.height) == "number" then
            local bin = math.floor(square.height * 4 + 0.5)
            local n = (bin_counts[bin] or 0) + 1
            bin_counts[bin] = n
            if n > best_count or (n == best_count and (best_bin == nil or bin < best_bin)) then
                best_bin, best_count = bin, n
            end
        end
    end
    local level = open_squares[1] and open_squares[1].height
    local function on_main_floor(square)
        if best_bin ~= nil and type(square.height) == "number" then
            return math.abs(square.height - best_bin * 0.25) <= 0.30
        end
        return square.height == level
    end
    local squares = {}
    for _, square in ipairs(open_squares) do
        if #squares < count and on_main_floor(square) then squares[#squares + 1] = square end
    end
    for _, square in ipairs(open_squares) do
        if #squares >= count then break end
        local taken = false
        for _, got in ipairs(squares) do if got == square then taken = true end end
        if not taken then squares[#squares + 1] = square end
    end
    return squares
end

-- A loose echelon on each side of the centre. Keep the duel off the map edges on slopes,
-- where the most common elevation may be a single diagonal strip. Prefer nearby open ground
-- to an exact mark and fall back to normal deployment if a side has too few squares.
-- Each mark is { ranks behind the front, rows from the centre lane }.
local DUEL_1V1_MARKS = { { 0, 0 } }
local DUEL_MARKS = { { 0, 0 }, { 1, -2 }, { 1, 2 }, { 0, -4 } }
local WARBAND_MARKS = {
    { 0, -1 }, { 0, 1 }, { 0, -3 }, { 0, 3 },
    { 2, -4 }, { 2, 4 },
    { 1, 0 }, { 3, -2 }, { 3, 2 }, { 3, 0 },
}

local function formation_squares(marks, foes)
    local cols, rows = grid_size()
    local mid = math.floor((cols - 1) / 2)
    local gap = math.min(marks == WARBAND_MARKS and 2 or 3, math.floor(cols / 4))
    local left, right = mid - gap, cols - 1 - (mid - gap)
    local centre = math.floor(rows / 2)
    local lane = centre
    local best_lane_cost
    for y = 0, rows - 1 do
        local both_open = is_open(left, y) and is_open(right, y)
        local any_open = both_open or is_open(left, y) or is_open(right, y)
        if any_open then
            local edge_y = math.max(0, 3 - y, y - (rows - 4))
            local cost = (y - centre)^2 + (both_open and 0 or 16) + 25 * edge_y^2
            if not best_lane_cost or cost < best_lane_cost then
                best_lane_cost = cost
                lane = y
            end
        end
    end
    local grid = require("rules.grid")
    local monsters = require("data.monsters")
    local function team(front, back, first, last, entries)
        local squares, used = {}, {}
        local function fits(col, row, width)
            for _, cell in ipairs(grid.cells(col, row, width)) do
                if used[grid.key(cell.col, cell.row)] or not is_open(cell.col, cell.row) then return false end
            end
            return true
        end
        for i, mark in ipairs(marks) do
            local mon = entries and entries[i] and entries[i].kind and monsters[entries[i].kind]
            local width = mon and grid.width(mon.size) or 1
            local x = front + mark[1] * back
            local y = lane + mark[2]
            local best, score
            for col = first, last - width + 1 do
                for row = 0, rows - width do
                    local cost = (col - x)^2 + (row - y)^2
                    -- Keep all formations well inland of the scan/grid edges so cameras never look into the void.
                    local edge_col = math.max(0, 3 - col, col + width - 1 - (cols - 4))
                    local edge_row = math.max(0, 3 - row, row + width - 1 - (rows - 4))
                    if marks == WARBAND_MARKS then
                        local excess = math.max(0, math.abs(row - centre) - 4)
                        cost = cost + 4 * (excess^2 + edge_col^2 + edge_row^2)
                    else
                        cost = cost + 12 * (edge_col^2 + edge_row^2)
                    end
                    if (not score or cost < score) and fits(col, row, width) then
                        best, score = { col = col, row = row }, cost
                    end
                end
            end
            if not best then return nil end
            for _, cell in ipairs(grid.cells(best.col, best.row, width)) do
                used[grid.key(cell.col, cell.row)] = true
            end
            squares[i] = best
        end
        return squares
    end
    return team(left, -1, 0, mid), team(right, 1, mid + 1, cols - 1, foes)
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
        if preset == "duel_1v1" then return SETUP.duel_1v1_heroes end
        if preset == "choreo_gauntlet" then return SETUP.choreo_gauntlet_heroes end
        if preset == "spell_duel" then return SETUP.duel_heroes end
        if preset == "warband" or preset == "warband_arsenal" then return SETUP.warband_heroes end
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
    if name == "warband_arsenal" then name = "warband" end
    local group = assert(PRESETS[name], "unknown encounter preset " .. tostring(name))
    local count = #group
    local is_gauntlet = tostring(name):sub(1, 9) == "gauntlet_"
    if not is_gauntlet and name ~= "warband" and type(hero_count) == "number" then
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
        out[index] = {
            id = entry.id or ((entry.kind or entry.class or "foe") .. "_" .. index),
            name = label,
            kind = entry.kind,
            class = entry.class,
            level = entry.level,
            kit = entry.kit,
            hp = entry.hp,
            ac = entry.ac,
            duel_spell = entry.duel_spell,
        }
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

-- A second equipment layout for the same deployment. Each kit fits
-- the page's main, off-hand and ranged slots. Rusk and Vaelor keep
-- their monster blocks, Large footprint and innate lightning.
local function arsenal(battle)
    local kits = {
        hero_fighter = { "longsword", "javelin" },
        hero_barbarian = { "greataxe", "handaxe" },
        warband_kuro = { "spear", "dagger" },
        warband_veyra = { "halberd", "light_hammer" },
        hero_archer = { "longbow", "scimitar", "shortsword" },
        warband_vex = { "shortbow", "rapier" },
        hero_cleric = { "mace" },
        hero_wizard = { "quarterstaff", "sling" },
        warband_iris = { "club", "dart" },
        warband_orion = { "sickle", "light_crossbow" },
    }
    for _, entry in ipairs(battle.heroes) do entry.kit = kits[entry.id] end
    local function rival(entry, id, build, kit)
        entry.id, entry.class, entry.build = "warband_" .. id, "fighter", build
        entry.kind, entry.duel_spell = nil, nil
        entry.level, entry.kit = 3, kit
    end
    local foes = battle.monsters
    rival(foes[1], "garran", "melee", { "maul" })
    rival(foes[2], "harl", "melee", { "greatsword" })
    rival(foes[4], "corvin", "longbow", { "flail", "pistol" })
    rival(foes[5], "thorn", "longbow", { "battleaxe", "heavy_crossbow" })
    rival(foes[6], "skrit", "longbow", { "whip", "hand_crossbow" })
    rival(foes[7], "sable", "melee", { "glaive" })
    rival(foes[8], "nox", "melee", { "pike" })
    rival(foes[10], "mord", "longbow", { "morningstar", "musket" })
    local rook = battle.reinforcements.enemies[4]
    rook.name = "Rook"
    rival(rook, "rook", "melee", { "lance" })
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
    if not dynamic and (heroes_in == SETUP.duel_1v1_heroes or heroes_in == SETUP.choreo_gauntlet_heroes or heroes_in == SETUP.duel_heroes or heroes_in == SETUP.warband_heroes) then
        local marks = heroes_in == SETUP.warband_heroes and WARBAND_MARKS
            or ((heroes_in == SETUP.duel_1v1_heroes or heroes_in == SETUP.choreo_gauntlet_heroes) and DUEL_1V1_MARKS or DUEL_MARKS)
        local west, east = formation_squares(marks, monsters_in)
        if west and east then hero_squares, monster_squares = west, east end
        if marks == WARBAND_MARKS and not (west and east) then
            -- Normal deployment only finds single squares on cramped maps.
            monsters_in[3] = { id = "guard_3", name = monsters_in[3].name, kind = "guard" }
        end
    end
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
        reinforcements = not dynamic and heroes_in == SETUP.warband_heroes
            and require("rules.util").copy(SETUP.warband_reserve) or nil,
        max_rounds = (config and config.preset == "duel_1v1") and 5
            or ((config and config.preset == "choreo_gauntlet") and 8 or nil),
    }
    if out.reinforcements and config and config.preset == "warband_arsenal" then arsenal(out) end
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

-- Geometry on the 5-foot grid (SRD "Playing on a Grid", p. 13; "Movement and Position", p. 14;
-- "Cover", p. 15). A creature's Position is the north-west square of its space; Large covers
-- 2 by 2 squares, Huge 3 by 3, Gargantuan 4 by 4.
--
-- Line of fire (planning/battle-lua.md "Line of fire and areas of effect"). Terrain sight and cover
-- come from the voxels in 3D (host.grid.sight3d and cover3d; the 2D host.grid.line_of_sight and
-- cover where the host has no 3D query): from a creature's eyes, 0.75 of its figure height above
-- its floor, to the target's eyes for sight and to the middle of its figure for cover. A creature
-- between gives Half Cover by the corner method: from the attacker's best corner, a line to a
-- corner of the target's square passes through the inside of the creature's square; the attacker
-- uses its best pair of squares. Prone or dead creatures, and ones less than half the target's
-- height, give none.
--
-- Distance (disclosed): grid squares count 5 ft, diagonals included (p. 13), and the floor height
-- difference counts as one more axis the same way: the distance is the larger of the two, the
-- height rounded to the nearest 5 ft.
--
-- Floors and walls (planning/battle-lua.md "Floor heights, walls and pathing"): host.grid.height
-- gives each square's floor height in metres (nil: no floor, impassable) and host.grid.wall
-- whether solid voxels stand between two adjacent squares. Without them the floor is flat and
-- open. What a height change costs is decided in rules/movement.lua.

local util = require("rules.util")

local M = {}

M.COVER_RANK = { none = 0, half = 1, three_quarters = 2, total = 3 }
M.COVER_NAME = { [0] = "none", "half", "three_quarters", "total" }
M.COVER_BONUS = { none = 0, half = 2, three_quarters = 5, total = 0 }

-- Representative figure heights (decimetres) per size: eye heights, and whether a creature covers
-- half of a target.
local HEIGHT = { tiny = 6, small = 12, medium = 18, large = 30, huge = 45, gargantuan = 60 }

local FEET_PER_METRE = 1 / 0.3048

local function key(col, row) return row * 4096 + col end
M.key = key

function M.width(size)
    return util.SIZE_SQUARES[size] or 1
end

function M.cells(col, row, width)
    local out = {}
    for dc = 0, width - 1 do
        for dr = 0, width - 1 do out[#out + 1] = { col = col + dc, row = row + dr } end
    end
    return out
end

function M.space(view)
    return M.cells(view.pos.col, view.pos.row, M.width(view.info.size))
end

-- A creature's eye height and the middle of its figure, in metres above its floor.
function M.eye_m(view) return 0.75 * (HEIGHT[view.info.size] or 18) / 10 end
function M.body_m(view) return 0.5 * (HEIGHT[view.info.size] or 18) / 10 end

-- The floor height of a square in metres for distances (0 without a floor or a height query).
local function floor_m(col, row)
    if not host.grid.height then return 0 end
    return host.grid.height(col, row) or 0
end
M.floor_m = floor_m

-- The floor height difference between two squares in feet, rounded to the nearest 5 ft.
function M.vertical_ft(a_col, a_row, b_col, b_row)
    local metres = math.abs(floor_m(a_col, a_row) - floor_m(b_col, b_row))
    return math.floor(metres * FEET_PER_METRE / 5 + 0.5) * 5
end

-- Distance in feet between the nearest squares of two spaces (p. 13 "Ranges"), with the height
-- difference between their floors.
function M.distance_between(a_col, a_row, a_width, b_col, b_row, b_width)
    local dc = math.max(0, a_col - (b_col + b_width - 1), b_col - (a_col + a_width - 1))
    local dr = math.max(0, a_row - (b_row + b_width - 1), b_row - (a_row + a_width - 1))
    local flat = math.max(dc, dr) * 5
    if not host.grid.height then return flat end
    return math.max(flat, M.vertical_ft(a_col, a_row, b_col, b_row))
end

function M.distance(a, b)
    return M.distance_between(a.pos.col, a.pos.row, M.width(a.info.size), b.pos.col, b.pos.row, M.width(b.info.size))
end

-- Distance when `a` stands at (col, row) instead of its current square.
function M.distance_from(a, col, row, b)
    return M.distance_between(col, row, M.width(a.info.size), b.pos.col, b.pos.row, M.width(b.info.size))
end

-- Floor height in metres, or nil where there is no floor.
function M.height(ctx, col, row)
    if not host.grid.height then return 0 end
    local k = key(col, row)
    local cached = ctx.grid.height[k]
    if cached == nil then
        cached = host.grid.height(col, row)
        if cached == nil then cached = false end
        ctx.grid.height[k] = cached
    end
    return cached or nil
end

-- A square a creature can stand in: open, with a floor.
function M.open(ctx, col, row)
    local k = key(col, row)
    local cached = ctx.grid.open[k]
    if cached == nil then
        cached = col >= 0 and row >= 0 and host.grid.open(col, row) and M.height(ctx, col, row) ~= nil or false
        ctx.grid.open[k] = cached
    end
    return cached
end

-- Whether a wall stands between two adjacent squares.
function M.wall(ctx, from_col, from_row, to_col, to_row)
    if not host.grid.wall then return false end
    local k = key(from_col, from_row) .. ">" .. key(to_col, to_row)
    local cached = ctx.grid.wall[k]
    if cached == nil then
        cached = host.grid.wall(from_col, from_row, to_col, to_row) and true or false
        ctx.grid.wall[k] = cached
    end
    return cached
end

-- The way between two adjacent squares is clear: no wall, and a diagonal doesn't cut a corner
-- (both orthogonal neighbours open and reachable without a wall from either end, p. 13).
function M.edge_clear(ctx, from_col, from_row, to_col, to_row)
    if M.wall(ctx, from_col, from_row, to_col, to_row) then return false end
    if from_col ~= to_col and from_row ~= to_row then
        for _, corner in ipairs({ { from_col, to_row }, { to_col, from_row } }) do
            local c, r = corner[1], corner[2]
            if not M.open(ctx, c, r) or M.wall(ctx, from_col, from_row, c, r) or M.wall(ctx, c, r, to_col, to_row) then
                return false
            end
        end
    end
    return true
end

-- Difficult Terrain from the level, when the host reports it (host.grid.difficult).
function M.difficult(ctx, col, row)
    if not host.grid.difficult then return false end
    local k = key(col, row)
    local cached = ctx.grid.difficult[k]
    if cached == nil then
        cached = host.grid.difficult(col, row) and true or false
        ctx.grid.difficult[k] = cached
    end
    return cached
end

-- Water to swim in (SRD p. 189 "Swimming"): the level's, when the host reports it
-- (host.grid.water(col, row) -> bool), else the encounter's `water = { { col, row } }` squares.
function M.water(ctx, col, row)
    local k = key(col, row)
    local cached = ctx.grid.water[k]
    if cached == nil then
        if host.grid.water then
            cached = host.grid.water(col, row) and true or false
        else
            local water = require("rules.state").rules_resource().water
            cached = water ~= nil and water[tostring(k)] == true
        end
        ctx.grid.water[k] = cached
    end
    return cached
end

-- One square step: adjacent, the target open, and a diagonal never crosses a blocked corner (p. 13).
function M.step_clear(ctx, from_col, from_row, to_col, to_row)
    if math.max(math.abs(from_col - to_col), math.abs(from_row - to_row)) ~= 1 then return false end
    if not M.open(ctx, to_col, to_row) then return false end
    return M.edge_clear(ctx, from_col, from_row, to_col, to_row)
end

function M.space_open(ctx, col, row, width)
    for _, cell in ipairs(M.cells(col, row, width)) do
        if not M.open(ctx, cell.col, cell.row) then return false end
    end
    return true
end

-- Terrain cover of a point `to_h` metres above (tc, tr)'s floor against eyes `from_h` metres above
-- (fc, fr)'s floor: "none" | "half" | "three_quarters" | "total".
function M.terrain_cover(fc, fr, fh, tc, tr, th)
    if host.grid.cover3d then return host.grid.cover3d(fc, fr, fh, tc, tr, th) end
    return host.grid.cover(fc, fr, tc, tr)
end

-- Whether eyes `from_h` metres above (fc, fr)'s floor see a point `to_h` metres above (tc, tr)'s.
function M.sees_point(fc, fr, fh, tc, tr, th)
    if host.grid.sight3d then return host.grid.sight3d(fc, fr, fh, tc, tr, th) end
    return host.grid.line_of_sight(fc, fr, tc, tr)
end

-- Whether the segment between two points, in half-square units (a square's corners are even, its
-- centre odd), passes through the open interior of `cell` (exact integer arithmetic; touching an
-- edge or a corner does not count).
local function crosses(origin, finish, cell_col, cell_row)
    local minimum = { cell_col * 2, cell_row * 2 }
    local low_n, low_d = 0, 1
    local high_n, high_d = 1, 1
    for axis = 1, 2 do
        local delta = finish[axis] - origin[axis]
        if delta == 0 then
            if origin[axis] <= minimum[axis] or origin[axis] >= minimum[axis] + 2 then return false end
        else
            local first_n, first_d = minimum[axis] - origin[axis], delta
            local last_n, last_d = minimum[axis] + 2 - origin[axis], delta
            if delta < 0 then
                first_n, first_d = -last_n, -last_d
                last_n, last_d = origin[axis] - minimum[axis], -delta
            end
            if first_n * low_d > low_n * first_d then low_n, low_d = first_n, first_d end
            if last_n * high_d < high_n * last_d then high_n, high_d = last_n, last_d end
        end
    end
    return low_n * high_d < high_n * low_d
end

-- Whether the centre-to-centre segment from one square to another passes through `cell`.
function M.intersects(from_col, from_row, to_col, to_row, cell_col, cell_row)
    return crosses({ from_col * 2 + 1, from_row * 2 + 1 }, { to_col * 2 + 1, to_row * 2 + 1 }, cell_col, cell_row)
end

-- Whether creatures (`blockers`, a list of squares) give Half Cover to square `to` against an
-- attacker in square `from`: from every corner of `from`, some line to a corner of `to` passes
-- through a blocker's square.
local function creature_cover(from, to, blockers)
    if #blockers == 0 then return false end
    for _, a in ipairs({ { 0, 0 }, { 2, 0 }, { 0, 2 }, { 2, 2 } }) do
        local corner = { from.col * 2 + a[1], from.row * 2 + a[2] }
        local blocked = false
        for _, b in ipairs({ { 0, 0 }, { 2, 0 }, { 0, 2 }, { 2, 2 } }) do
            local target = { to.col * 2 + b[1], to.row * 2 + b[2] }
            for _, cell in ipairs(blockers) do
                if crosses(corner, target, cell.col, cell.row) then
                    blocked = true
                    break
                end
            end
            if blocked then break end
        end
        if not blocked then return false end
    end
    return true
end

local function covers_half(creature, target)
    return (HEIGHT[creature.info.size] or 18) * 2 >= (HEIGHT[target.info.size] or 18)
end

-- The cover a zone between two squares gives (rules/zones.lua): a zone with `total_cover`,
-- `three_quarters_cover` or `half_cover` that the line crosses (Wall of Stone, Wall of Thorns,
-- Blade Barrier). Returns a COVER_RANK.
local function zone_cover(ctx, from, to)
    local zones = require("rules.zones")
    for rank, field in ipairs({ "total_cover", "three_quarters_cover", "half_cover" }) do
        if zones.blocks_line(ctx, from.col, from.row, to.col, to.row, field) then return 4 - rank end
    end
    return 0
end

-- Cover of `target` against an attack from `attacker` (p. 15): the best of the attacker's square
-- pairs; terrain from host.grid.cover and zones, intervening living creatures give Half Cover. A
-- creature lying Prone or dead gives none.
function M.cover(ctx, attacker, target, everyone, from_col, from_row)
    from_col = from_col or attacker.pos.col
    from_row = from_row or attacker.pos.row
    local attacker_cells = M.cells(from_col, from_row, M.width(attacker.info.size))
    local target_cells = M.space(target)
    local blockers = {}
    for _, other in ipairs(everyone) do
        if other.id ~= attacker.id and other.id ~= target.id and not other.conditions.dead
            and not other.conditions.prone and covers_half(other, target) then
            for _, cell in ipairs(M.space(other)) do blockers[#blockers + 1] = cell end
        end
    end
    local eye, body = M.eye_m(attacker), M.body_m(target)
    local best = 3
    for _, from in ipairs(attacker_cells) do
        for _, to in ipairs(target_cells) do
            local rank = M.COVER_RANK[M.terrain_cover(from.col, from.row, eye, to.col, to.row, body)] or 3
            if rank < 3 then rank = math.max(rank, zone_cover(ctx, from, to)) end
            if rank < 1 and creature_cover(from, to, blockers) then rank = 1 end
            if rank < best then best = rank end
            if best == 0 then return "none" end
        end
    end
    return M.COVER_NAME[best]
end

-- Whether any square of one space has line of sight to any square of the other, eyes to eyes.
function M.line_of_sight(a, b)
    local eye, other_eye = M.eye_m(a), M.eye_m(b)
    for _, from in ipairs(M.space(a)) do
        for _, to in ipairs(M.space(b)) do
            if M.sees_point(from.col, from.row, eye, to.col, to.row, other_eye) then return true end
        end
    end
    return false
end

-- A melee attack between adjacent spaces needs one square pair with a clear way (no wall, no
-- cut corner).
function M.adjacent_reachable(ctx, a, b)
    for _, from in ipairs(M.space(a)) do
        for _, to in ipairs(M.space(b)) do
            if math.max(math.abs(from.col - to.col), math.abs(from.row - to.row)) == 1
                and M.edge_clear(ctx, from.col, from.row, to.col, to.row) then
                return true
            end
        end
    end
    return false
end

---------------------------------------------------------------- a small binary heap

local function heap_less(a, b)
    if a[1] ~= b[1] then return a[1] < b[1] end
    return a[2] < b[2]
end

local function heap_push(heap, item)
    heap[#heap + 1] = item
    local index = #heap
    while index > 1 do
        local parent = index // 2
        if heap_less(heap[index], heap[parent]) then
            heap[index], heap[parent] = heap[parent], heap[index]
            index = parent
        else
            break
        end
    end
end

local function heap_pop(heap)
    local top = heap[1]
    local last = table.remove(heap)
    if #heap > 0 then
        heap[1] = last
        local index = 1
        while true do
            local left, right, smallest = index * 2, index * 2 + 1, index
            if left <= #heap and heap_less(heap[left], heap[smallest]) then smallest = left end
            if right <= #heap and heap_less(heap[right], heap[smallest]) then smallest = right end
            if smallest == index then break end
            heap[index], heap[smallest] = heap[smallest], heap[index]
            index = smallest
        end
    end
    return top
end

---------------------------------------------------------------- movement cost and paths

-- The creatures a mover must respect: everyone else who is not dead. A spell token (Spiritual
-- Weapon: `info.token`) occupies no space.
function M.occupants(mover, everyone)
    local list = {}
    for _, other in ipairs(everyone) do
        if other.id ~= mover.id and not other.conditions.dead and not other.info.token then list[#list + 1] = other end
    end
    return list
end

local function overlaps(col, row, width, other)
    local ow = M.width(other.info.size)
    return col < other.pos.col + ow and other.pos.col < col + width
        and row < other.pos.row + ow and other.pos.row < row + width
end
M.overlaps = overlaps

-- Cost in feet for `mover` to step its space to (to_col, to_row), or nil when it can't; and the
-- metres it falls on landing when the step goes over a drop it falls from.
-- opts: { crawling, flying, incapacitated = fn(view), hostile = fn(view), extra = fn(col,row)->feet,
-- multiplier = fn(col,row)->feet per foot,
-- height = fn(from_col, from_row, to_col, to_row) -> extra feet or nil (rules/movement.lua),
-- fall = fn(from_col, from_row, to_col, to_row) -> metres fallen or nil (rules/movement.lua) }.
-- A space falls only when every square of it does (the least drop counts); a step with some of its
-- squares over the drop and some not can't be taken.
-- Difficult Terrain and any other creature's space cost 5 extra feet; crawling 5 more (p. 14,
-- p. 179 "Crawling"). A hostile creature's space can be crossed only if it is Incapacitated or
-- two sizes apart (p. 14).
function M.step_cost(ctx, mover, from_col, from_row, to_col, to_row, occupants, opts)
    local width = M.width(mover.info.size)
    for dc = 0, width - 1 do
        for dr = 0, width - 1 do
            if not M.step_clear(ctx, from_col + dc, from_row + dr, to_col + dc, to_row + dr) then return nil end
        end
    end
    local climb = 0
    if opts.height then
        for dc = 0, width - 1 do
            for dr = 0, width - 1 do
                local extra = opts.height(from_col + dc, from_row + dr, to_col + dc, to_row + dr)
                if extra == nil then return nil end
                if extra > climb then climb = extra end
            end
        end
    end
    local fall, falling = nil, 0
    if opts.fall then
        for dc = 0, width - 1 do
            for dr = 0, width - 1 do
                local metres = opts.fall(from_col + dc, from_row + dr, to_col + dc, to_row + dr)
                if metres then
                    falling = falling + 1
                    if fall == nil or metres < fall then fall = metres end
                end
            end
        end
        if falling > 0 and falling < width * width then return nil end
    end
    -- The ground's Difficult Terrain does not slow a flier (`opts.flying`).
    local difficult = false
    for dc = 0, width - 1 do
        for dr = 0, width - 1 do
            if not opts.flying and M.difficult(ctx, to_col + dc, to_row + dr) then difficult = true end
        end
    end
    for _, other in ipairs(occupants) do
        if overlaps(to_col, to_row, width, other) then
            if opts.hostile(other) and not opts.incapacitated(other) then
                local gap = math.abs((util.SIZE_RANK[mover.info.size] or 2) - (util.SIZE_RANK[other.info.size] or 2))
                if gap < 2 then return nil end
            end
            difficult = true
        end
    end
    local cost = 5 + climb
    if difficult then cost = cost + 5 end
    -- A zone where each foot costs more feet (Wall of Thorns: 4) replaces Difficult Terrain's 2.
    local factor = opts.multiplier and opts.multiplier(to_col, to_row) or 1
    if factor > (difficult and 2 or 1) then cost = cost + 5 * (factor - (difficult and 2 or 1)) end
    if opts.crawling then cost = cost + 5 end
    if opts.extra then cost = cost + opts.extra(to_col, to_row) end
    return cost, fall
end

function M.occupied(col, row, width, occupants)
    for _, other in ipairs(occupants) do
        if overlaps(col, row, width, other) then return true end
    end
    return false
end

-- `price(col, row)` remembered per square: the world does not change during one search, and each
-- square is stepped into from up to 8 neighbours (measured: most of a tick's time, 2026-12-08).
local function per_square(price)
    if not price then return nil end
    local known = {}
    return function(col, row)
        local k = key(col, row)
        local value = known[k]
        if value == nil then
            value = price(col, row)
            known[k] = value
        end
        return value
    end
end

-- Cheapest paths from the mover's square over move cost in feet: A* toward `goal_key` (the
-- heuristic is 5 ft per square of grid distance, never more than the true cost), or every square
-- within `max_cost` when there is no goal. Returns nodes[key] = { cost, col, row, parent, fall_m }.
-- A square reached by a fall (`fall_m`, the metres fallen: opts.fall) ends its path: the fall
-- leaves the creature Prone, so nothing is searched on from it, and a way there without a fall
-- replaces it whatever it costs.
function M.search(ctx, mover, occupants, opts, max_cost, goal_key)
    opts = setmetatable({ extra = per_square(opts.extra), multiplier = per_square(opts.multiplier) },
        { __index = opts })
    local cols, rows = host.grid.size()
    local width = M.width(mover.info.size)
    local start = key(mover.pos.col, mover.pos.row)
    local nodes = { [start] = { cost = 0, col = mover.pos.col, row = mover.pos.row } }
    local goal_col, goal_row = nil, nil
    if goal_key then goal_col, goal_row = goal_key % 4096, goal_key // 4096 end
    local function estimate(col, row)
        if not goal_col then return 0 end
        return math.max(math.abs(goal_col - col), math.abs(goal_row - row)) * 5
    end
    local heap = { { estimate(mover.pos.col, mover.pos.row), start, 0 } }
    local done = {}
    while #heap > 0 do
        local item = heap_pop(heap)
        local k = item[2]
        local node = nodes[k]
        -- An item whose node was since reached another way is stale.
        local current = node.cost == item[3]
        if current and node.fall_m and k == goal_key then break end
        if current and not node.fall_m and not done[k] then
            done[k] = true
            if k == goal_key then break end
            for dc = -1, 1 do
                for dr = -1, 1 do
                    if dc ~= 0 or dr ~= 0 then
                        local col, row = node.col + dc, node.row + dr
                        if col >= 0 and row >= 0 and col + width <= cols and row + width <= rows then
                            local step, fall = M.step_cost(ctx, mover, node.col, node.row, col, row, occupants, opts)
                            if step then
                                local cost = node.cost + step
                                local nk = key(col, row)
                                local old = nodes[nk]
                                local better = not old or (old.fall_m and not fall)
                                    or ((old.fall_m == nil) == (fall == nil) and cost < old.cost)
                                if (not max_cost or cost <= max_cost) and better then
                                    nodes[nk] = { cost = cost, col = col, row = row, parent = k, fall_m = fall }
                                    heap_push(heap, { cost + estimate(col, row), nk, cost })
                                end
                            end
                        end
                    end
                end
            end
        end
    end
    return nodes
end

function M.path_to(nodes, goal_key)
    local path = {}
    local k = goal_key
    while nodes[k] and nodes[k].parent do
        table.insert(path, 1, { col = nodes[k].col, row = nodes[k].row })
        k = nodes[k].parent
    end
    return path
end

return M

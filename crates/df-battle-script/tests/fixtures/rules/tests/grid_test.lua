-- The runner's own fixture for t.grid and host.grid.height / host.grid.wall.
t.grid{
    cols = 4,
    rows = 3,
    heights = { { 1, 0, 2.5 } },
    no_floor = { { 3, 2 } },
    walls = { { 0, 0, 0, 1 } },
}

t.test("heights and missing floors", function()
    local cols, rows = host.grid.size()
    t.eq({ cols, rows }, { 4, 3 })
    t.eq(host.grid.height(1, 0), 2.5)
    t.eq(host.grid.height(0, 0), 0)
    t.eq(host.grid.height(3, 2), nil)
    t.eq(host.grid.open(3, 2), false)
    t.eq(host.grid.height(-1, 0), nil)
end)

t.test("walls stand both ways and at the edge", function()
    t.eq(host.grid.wall(0, 1, 0, 0), true)
    t.eq(host.grid.wall(0, 0, 1, 0), false)
    t.eq(host.grid.wall(3, 2, 4, 2), true)
end)

t.test("the 3D sight line stops at a wall, a raised floor and the grid edge", function()
    t.eq(host.grid.sight3d(0, 0, 1.5, 0, 2, 1.5), false)
    t.eq(host.grid.cover3d(0, 0, 1.5, 0, 2, 1.5), "total")
    t.eq(host.grid.sight3d(0, 0, 1.5, 2, 0, 1.0), false, "the raised floor at (1, 0)")
    t.eq(host.grid.sight3d(0, 1, 1.5, 3, 1, 1.0), true)
    t.eq(host.grid.cover3d(0, 0, 1.5, 9, 0, 1.0), "total")
    t.eq(host.grid.sight3d(0, 0, 1.5, 9, 0, 1.0), false)
end)

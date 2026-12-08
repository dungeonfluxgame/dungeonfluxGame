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

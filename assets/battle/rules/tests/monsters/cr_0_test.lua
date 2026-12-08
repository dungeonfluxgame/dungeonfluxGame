-- Challenge Rating 0 stat blocks (data/monsters/cr_0.lua; trait code rules/features/monsters.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")

H.test("cr_0 data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band("cr_0"), {})
end)

H.test("cr_0: 29 stat blocks", function()
    local count = 0
    for _ in pairs(require("data.monsters.cr_0")) do count = count + 1 end
    t.eq(count, 29)
end)

MK.attack_tests("cr_0")

H.test("Hyena: Pack Tactics gives Advantage with an ally beside the target", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hyena", col = 5, row = 5 }, { id = "pal", kind = "hyena", col = 4, row = 6 } } })
    H.activate("m")
    H.rig({ { 3, 17 }, { 4 } })
    local _, events = require("rules").apply("m", { kind = "attack", attack = "bite", target = "hero" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq(roll.roll_mode, "advantage")
    t.eq(roll.kept, 17)
end)

H.test("Hyena: no Pack Tactics when the ally is Incapacitated", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = {
        { id = "m", kind = "hyena", col = 5, row = 5 }, { id = "pal", kind = "hyena", col = 4, row = 6 } } })
    H.give("pal", "incapacitated")
    H.activate("m")
    H.rig({ { 3 } })
    local _, events = require("rules").apply("m", { kind = "attack", attack = "bite", target = "hero" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "normal")
end)

H.test("Badger: Resistance to Poison halves it", function()
    MK.fight("badger")
    local damage = require("rules.damage")
    local event = damage.apply(H.ctx(), H.view("m"), { { type = "poison", total = 4, faces = { 4 }, sides = 4 } }, {})
    t.eq(event.total, 2)
    t.eq(H.view("m").health.hp, 3)
end)

H.test("Lemure: Fire immunity and Charmed immunity", function()
    MK.fight("lemure")
    local damage = require("rules.damage")
    t.eq(damage.apply(H.ctx(), H.view("m"), { { type = "fire", total = 9, faces = { 9 }, sides = 10 } }, {}).total, 0)
    t.eq(require("rules.conditions").add(H.ctx(), H.view("m"), "charmed", { source = "hero" }), false)
end)

H.test("Shrieker Fungus: no attacks; its Shriek is a reaction lasting 10 rounds (data)", function()
    local fungus = require("data.monsters.cr_0").shrieker_fungus
    t.eq(#fungus.attacks, 0)
    t.eq(fungus.reactions.shriek.rounds, 10)
    MK.fight("shrieker_fungus")
    t.eq(H.view("m").stats.speed, 5)
end)

H.test("Seahorse: Bubble Dash is an underwater action at its swim speed (data); no attacks", function()
    local seahorse = require("data.monsters.cr_0").seahorse
    t.eq(#seahorse.attacks, 0)
    t.eq({ seahorse.actions[1].id, seahorse.actions[1].underwater }, { "bubble_dash", true })
    MK.fight("seahorse")
    t.eq(H.view("m").health.hp, seahorse.hp)
end)

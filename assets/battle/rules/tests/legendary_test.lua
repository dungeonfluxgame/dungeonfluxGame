-- Legendary Actions (SRD 5.2.1 "Monsters" p. 255; Aboleth p. 258): uses, the window right after
-- another creature's turn, one action per window, the refill at the start of the monster's turn,
-- and more uses in its lair.
local H = require("rules.tests.helper")
local rules = require("rules")
local features = require("rules.features")
local state = require("rules.state")

local function fight(in_lair)
    H.start({ heroes = { { id = "hero", col = 6, row = 5 }, { id = "ally", col = 15, row = 15 } },
        monsters = { { id = "m", kind = "aboleth", col = 3, row = 5, in_lair = in_lair } } })
    H.activate("hero")
end

local function kinds(list, kind)
    local out = {}
    for _, option in ipairs(list) do
        if option.kind == kind then out[#out + 1] = option end
    end
    return out
end

H.test("after a hero's turn the aboleth may take one legendary action, then the next turn starts", function()
    fight()
    t.eq(features.left(H.view("m"), "legendary_actions"), 3)
    local ok, events = rules.end_turn("hero")
    t.eq(ok, true)
    t.eq(H.named(events, "legendary_window")[1].monsters, { "m" })
    t.eq(rules.pending().reactor, "m")
    t.eq(rules.pending().kind, "legendary")
    t.eq(rules.legal_actions("hero"), {}, "the hero waits")
    local options = rules.legal_actions("m")
    local lash = nil
    for _, option in ipairs(kinds(options, "legendary")) do
        if option.legendary == "lash" and option.target == "hero" then lash = option end
    end
    t.ok(lash ~= nil, "Lash at the hero 15 ft away (reach 15)")
    t.ok(#kinds(options, "decline") == 1)
    local after = state.turn().index
    H.rig({ { 2 } })
    ok, events = rules.apply("m", lash)
    t.eq(ok, true)
    t.eq(H.named(events, "legendary_action")[1].uses_left, 2)
    t.eq(#H.named(events, "attack_roll"), 1)
    t.eq(rules.pending(), nil, "one legendary action per window")
    t.ok(state.turn().index ~= after or state.turn().round > 1, "the next turn has started")
end)

H.test("Psychic Drain uses Consume Memories as a legendary action; declining spends nothing", function()
    fight()
    rules.end_turn("hero")
    local drain = nil
    for _, option in ipairs(kinds(rules.legal_actions("m"), "legendary")) do
        if option.legendary == "psychic_drain" and option.target == "hero" then drain = option end
    end
    t.ok(drain ~= nil, "Consume Memories reaches 30 ft")
    t.eq(rules.apply("m", { kind = "decline" }), true)
    t.eq(features.left(H.view("m"), "legendary_actions"), 3)
    t.eq(rules.pending(), nil)
end)

H.test("uses refill at the start of the aboleth's turn; 4 uses in its lair", function()
    fight(true)
    t.eq(features.left(H.view("m"), "legendary_actions"), 4)
    local view = H.view("m")
    view.res.uses.legendary_actions.left = 0
    state.put(view, "res")
    t.eq(rules.end_turn("hero"), true)
    t.eq(rules.pending(), nil, "no window with no uses left")
    H.activate("m")
    t.eq(features.left(H.view("m"), "legendary_actions"), 4)
end)

H.test("no window after the monster's own turn", function()
    fight()
    H.activate("m")
    rules.end_turn("m")
    local pending = rules.pending()
    t.ok(pending == nil or pending.reactor ~= "m")
end)

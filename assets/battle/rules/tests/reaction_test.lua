-- Opportunity Attacks (SRD 5.2.1 p. 15), readied attacks (Ready p. 186), Disengage (p. 180),
-- through rules.apply, rules.pending and rules.legal_actions.
local H = require("rules.tests.helper")
local rules = require("rules")
local features = require("rules.features")
local state = require("rules.state")

-- A test reaction in the shape of Redirect Attack (Goblin Boss p. 290): when it is attacked, an
-- ally within 5 ft becomes the target instead.
features.define("test_redirect", {
    reaction_offers = function(event, list, view)
        if event.kind == "attack_declared" and event.target.id == view.id then
            list[#list + 1] = { reactor = view.id, kind = "feature", feature = "test_redirect", target = event.attacker.id }
        end
    end,
    apply = function(view, action, _, rules_ctx)
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.id ~= view.id and other.info.side == view.info.side then action.offer.retarget = other.id end
        end
        view.res.reaction = 0
        state.put(view, "res")
        return true
    end,
})

local function path(squares)
    local out = {}
    for _, square in ipairs(squares) do out[#out + 1] = { col = square[1], row = square[2] } end
    return out
end

local function start(heroes, monsters)
    H.start({ heroes = heroes, monsters = monsters })
    H.activate(heroes[1].id)
end

H.test("leaving reach offers an Opportunity Attack; the mover waits; a decline lets it go on", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 6, row = 5 } })
    local ok, events = rules.apply("hero", { kind = "move", path = path({ { 4, 5 }, { 3, 5 } }) })
    t.ok(ok)
    t.eq(H.named(events, "reaction_offer")[1].reactor, "foe")
    t.eq(rules.pending(), { mover = "hero", reactor = "foe", kind = "opportunity", attacks = { "scimitar", "unarmed_strike" } })
    t.eq(H.view("hero").pos, { col = 5, row = 5 }, "the attack comes before the hero leaves")
    t.eq(rules.legal_actions("hero"), {})
    local refused, reason = rules.apply("hero", { kind = "dodge" })
    t.eq(refused, false)
    t.eq(reason, "pending_reaction")
    local choices = rules.legal_actions("foe")
    t.ok(H.find(choices, { kind = "opportunity", attack = "scimitar", reaction = true }) ~= nil, "attack offered")
    t.ok(H.find(choices, { kind = "decline" }) ~= nil, "decline offered")
    t.ok(rules.apply("foe", { kind = "decline" }))
    t.eq(H.view("hero").pos, { col = 3, row = 5 })
    t.eq(rules.pending(), nil)
end)

H.test("an Opportunity Attack spends the Reaction, which returns at the reactor's turn", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 6, row = 5 } })
    rules.apply("hero", { kind = "move", path = path({ { 4, 5 }, { 3, 5 } }) })
    H.rig({ { 15 }, { 3 } })
    local ok, events = rules.apply("foe", { kind = "opportunity", attack = "scimitar" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "attack_roll")[1].hit, true)
    t.eq(H.view("hero").health.hp, 31 - 4)
    t.eq(H.view("hero").pos, { col = 3, row = 5 }, "the move goes on")
    t.eq(H.view("foe").res.reaction, 0)
    H.activate("foe")
    t.eq(H.view("foe").res.reaction, 1)
end)

H.test("Disengage: no Opportunity Attacks for the rest of the turn", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 6, row = 5 } })
    t.ok(rules.apply("hero", { kind = "disengage" }))
    local ok, events = rules.apply("hero", { kind = "move", path = path({ { 4, 5 }, { 3, 5 } }) })
    t.ok(ok)
    t.eq(#H.named(events, "reaction_offer"), 0)
    t.eq(H.view("hero").pos, { col = 3, row = 5 })
end)

H.test("the Troll's Rend reaches 10 ft for its Opportunity Attack", function()
    start({ { id = "hero", col = 7, row = 5 } }, { { id = "troll", kind = "troll", col = 5, row = 5 } })
    local ok, events = rules.apply("hero", { kind = "move", path = path({ { 8, 5 } }) })
    t.ok(ok)
    t.eq(H.named(events, "reaction_offer")[1].attacks, { "unarmed_strike" }, "only the 5 ft reach is left")
    rules.apply("troll", { kind = "decline" })
    ok, events = rules.apply("hero", { kind = "move", path = path({ { 9, 5 } }) })
    t.ok(ok)
    t.eq(H.named(events, "reaction_offer")[1].attacks, { "rend" })
end)

H.test("a creature that drops from an Opportunity Attack stops; the rest of its path is cancelled", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 6, row = 5 } })
    H.patch("hero", "health", { hp = 1 })
    rules.apply("hero", { kind = "move", path = path({ { 4, 5 }, { 3, 5 } }) })
    H.rig({ { 15 }, { 3 } })
    local ok, events = rules.apply("foe", { kind = "opportunity", attack = "scimitar" })
    t.ok(ok)
    t.eq(#H.named(events, "move_cancelled"), 1)
    t.eq(H.view("hero").pos, { col = 5, row = 5 })
    t.eq(rules.pending(), nil)
end)

H.test("several reactors answer in initiative order", function()
    start({ { id = "hero", col = 5, row = 5 } },
        { { id = "b1", kind = "bandit", col = 6, row = 5 }, { id = "b2", kind = "bandit", col = 6, row = 4 } })
    rules.apply("hero", { kind = "move", path = path({ { 4, 5 }, { 3, 5 } }) })
    t.eq(rules.pending().reactor, "b1")
    t.eq(rules.legal_actions("b2"), {}, "b2 waits its turn to answer")
    rules.apply("b1", { kind = "decline" })
    t.eq(rules.pending().reactor, "b2")
    rules.apply("b2", { kind = "decline" })
    t.eq(H.view("hero").pos, { col = 3, row = 5 })
end)

H.test("no Opportunity Attack through a blocked corner (p. 15)", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 6, row = 6 } })
    H.grid({ open = function(col, row) return not ((col == 6 and row == 5) or (col == 5 and row == 6)) end })
    local ok, events = rules.apply("hero", { kind = "move", path = path({ { 4, 5 } }) })
    t.ok(ok)
    t.eq(#H.named(events, "reaction_offer"), 0)
end)

H.test("ending the turn declines open offers", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 6, row = 5 } })
    rules.apply("hero", { kind = "move", path = path({ { 4, 5 } }) })
    t.ok(rules.pending() ~= nil)
    local ok, events = rules.end_turn("hero")
    t.ok(ok)
    t.eq(#H.named(events, "reaction_declined"), 1)
    t.eq(rules.pending(), nil)
    t.eq(H.view("hero").pos, { col = 4, row = 5 }, "the declined move finishes before the turn ends")
end)

H.test("a readied attack fires when an enemy enters reach", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 9, row = 5 } })
    t.ok(rules.apply("hero", { kind = "ready", attack = "greatsword" }))
    H.activate("foe")
    local ok, events = rules.apply("foe", { kind = "move", path = path({ { 8, 5 }, { 7, 5 }, { 6, 5 } }) })
    t.ok(ok)
    t.eq(H.named(events, "reaction_offer")[1].reaction, "readied")
    t.eq(H.view("foe").pos, { col = 6, row = 5 })
    H.rig({ { 15 }, { 3, 3 }, { 1, 1 } })
    ok, events = rules.apply("hero", { kind = "readied", attack = "greatsword" })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "readied_attack"), 1)
    t.eq(H.view("hero").conditions.readied, nil, "used")
    t.eq(H.view("hero").res.reaction, 0)
end)

H.test("a reaction before an attack roll pauses the attack; its answer can change the target", function()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } },
        monsters = { { id = "boss", kind = "bandit", col = 6, row = 5 }, { id = "guard", kind = "bandit", col = 6, row = 6 } } })
    H.feature("boss", "test_redirect")
    H.activate("hero")
    local ok, events = rules.apply("hero", { kind = "attack", attack = "greatsword", target = "boss" })
    t.eq(ok, true)
    t.eq(#H.named(events, "attack_roll"), 0, "nothing rolled yet")
    t.eq(H.view("hero").res.action, 1, "nothing spent yet")
    t.eq(rules.pending().reactor, "boss")
    t.ok(H.find(rules.legal_actions("boss"), { kind = "feature", feature = "test_redirect" }) ~= nil)
    H.rig({ { 2 } })
    ok, events = rules.apply("boss", { kind = "feature", feature = "test_redirect" })
    t.eq(ok, true)
    t.eq(H.named(events, "attack_roll")[1].target, "guard", "the attack goes on against the ally")
    t.eq(H.view("hero").res.action, 0)
    t.eq(rules.pending(), nil)
    t.eq(H.left(), 0)
end)

H.test("a declined reaction lets the attack go on against its target", function()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } }, monsters = { { id = "boss", kind = "bandit", col = 6, row = 5 } } })
    H.feature("boss", "test_redirect")
    H.activate("hero")
    rules.apply("hero", { kind = "attack", attack = "greatsword", target = "boss" })
    H.rig({ { 2 } })
    local ok, events = rules.apply("boss", { kind = "decline" })
    t.eq(ok, true)
    t.eq(H.named(events, "attack_roll")[1].target, "boss")
end)

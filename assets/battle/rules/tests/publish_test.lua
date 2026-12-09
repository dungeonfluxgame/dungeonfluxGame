-- What the rules publish for the host (planning/battle-lua.md "Runtime editing"): Bloodied, the
-- Armor Class now and the acting combatant; the feed's words; the Stats rebuilt after a data
-- reload; and the host's queries.
local H = require("rules.tests.helper")
local rules = require("rules")
local state = require("rules.state")
local damage = require("rules.damage")
local words = require("rules.words")
local monsters = require("data.monsters")

local function start()
    H.start({ heroes = { { id = "hero", col = 5, row = 5, level = 1 } },
        monsters = { { id = "foe", kind = "goblin", col = 6, row = 5 } } })
end

local function hurt(id, amount)
    damage.apply(H.ctx(), H.view(id), { { type = "slashing", total = amount } }, {})
end

H.test("Bloodied is half the Hit Point maximum or fewer, and never at 0 (2024 Rules Glossary)", function()
    start()
    local foe = H.view("foe")
    t.eq(foe.health.max, 10)
    t.eq(state.bloodied(foe), false)
    hurt("foe", 4)
    t.eq(state.bloodied(H.view("foe")), false, "6 of 10 is more than half")
    hurt("foe", 1)
    t.eq(state.bloodied(H.view("foe")), true, "5 of 10 is half")
    hurt("foe", 5)
    t.eq(H.view("foe").health.hp, 0)
    t.eq(state.bloodied(H.view("foe")), false, "0 is not Bloodied")
end)

H.test("each combatant's Derived component holds its Armor Class now and whether it is Bloodied", function()
    start()
    rules.publish()
    local foe = H.view("foe")
    t.eq(ecs.get(foe.entity, "Derived"), { ac = 15, bloodied = false })
    H.give("foe", "shielded", { source = "foe" })
    hurt("foe", 6)
    rules.publish()
    t.eq(ecs.get(H.view("foe").entity, "Derived"), { ac = 20, bloodied = true }, "Shield's +5 and Bloodied")
end)

H.test("battle.turn.acting is the first reactor of a paused move, else the active combatant", function()
    start()
    local turn = state.turn()
    t.eq(turn.acting, turn.active)
    turn.pending = { mover = turn.active, offers = { { reactor = "foe", kind = "opportunity" } } }
    state.set_turn(turn)
    t.eq(state.turn().acting, "foe")
    turn.pending = nil
    state.set_turn(turn)
    t.eq(state.turn().acting, turn.active)
end)

H.test("an event with a template carries its words; combatants stay for the host to name", function()
    t.eq(words.of("rage", { who = "hero-1" }), "{who} flies into a rage")
    t.eq(words.of("abjure_foes", { who = "a", target = "b" }), "{who} abjures {target}")
    t.eq(words.of("abjure_foes", { who = "a", target = "b", total = 14, dc = 13 }), "{who} abjures {target}: 14 vs DC 13")
    t.eq(words.of("attack_roll", { attacker = "a" }), nil, "the host words its own events")
    local _, detail = words.of("initiative", { who = "a" })
    t.eq(detail, "d20 + initiative bonus: highest acts first")
end)

H.test("conditions and other states read by their display names, never their ids", function()
    t.eq(words.of("condition_added", { who = "k", condition = "bardic_inspiration", sides = 6 }),
        "{who} gains Bardic Inspiration (d6)")
    t.eq(words.of("condition_removed", { who = "k", condition = "bardic_inspiration", reason = "rolled" }),
        "{who}'s Bardic Inspiration fades")
    t.eq(words.of("condition_added", { who = "k", condition = "prone" }), "{who} is Prone")
    t.eq(words.of("condition_removed", { who = "k", condition = "prone" }), "{who} is no longer Prone")
    t.eq(words.of("condition_added", { who = "k", condition = "hunters_mark" }), "{who} gains Hunter's Mark")
    t.eq(words.of("bardic_inspiration_roll", { who = "k", from = "l", faces = { 4 }, total = 15 }),
        "{who} adds Bardic Inspiration: 4")
end)

H.test("a data reload rebuilds Stats and moves Hit Points by the change in the maximum", function()
    start()
    hurt("foe", 3)
    H.give("foe", "prone", { source = "hero" })
    local goblin = monsters.goblin
    local ac, hp = goblin.ac, goblin.hp
    goblin.ac, goblin.hp = 17, 14
    local ok, changed = pcall(rules.refresh)
    goblin.ac, goblin.hp = ac, hp
    t.ok(ok, tostring(changed))
    t.eq(changed, 1, "only the goblin's block changed")
    local foe = H.view("foe")
    t.eq(foe.stats.ac, 17)
    t.eq(foe.health.max, 14)
    t.eq(foe.health.hp, 11, "the 3 damage taken stays")
    t.ok(foe.conditions.prone ~= nil, "conditions stay")
    t.eq(ecs.get(foe.entity, "Derived").ac, 17)
    t.eq(rules.refresh(), 1, "back to the data as it is")
    t.eq(H.view("foe").health.hp, 7)
end)

H.test("a data reload keeps a creature at 0 at 0, a standing one at 1 or more, and runtime Stats changes", function()
    start()
    hurt("foe", 8)
    local view = H.view("foe")
    view.stats.fly = 60
    state.put(view, "stats")
    local goblin = monsters.goblin
    local hp = goblin.hp
    goblin.hp = 4
    local ok, failure = pcall(rules.refresh)
    goblin.hp = hp
    t.ok(ok, tostring(failure))
    t.eq(H.view("foe").health.max, 4)
    t.eq(H.view("foe").health.hp, 1, "a standing creature is never dropped by a data edit")
    t.eq(H.view("foe").stats.fly, 60, "a Stats field the fight changed stays")
    rules.refresh()
    hurt("foe", 50)
    goblin.hp = 20
    rules.refresh()
    goblin.hp = hp
    t.eq(H.view("foe").health.hp, 0, "0 stays 0")
    rules.refresh()
end)

H.test("the inspect query answers distance and cover from the active combatant", function()
    start()
    local active = state.turn().active
    local answer = rules.query("inspect", { col = 9, row = 5 })
    t.eq(answer.from, active)
    local view = H.view(active)
    t.eq(answer.distance_ft, (9 - view.pos.col) * 5)
    t.eq(answer.cover, active == "hero" and "half" or "none", "a creature between gives Half Cover")
    t.fails(function() rules.query("nothing", {}) end)
end)

H.test("events held back by state.after follow the event that decides them, and an error drops them", function()
    start()
    local ctx = H.ctx()
    local held, answer = state.after(function()
        state.emit(ctx, "sneak_attack", { who = "hero", target = "foe", dice = 1 })
        return 7
    end)
    t.eq(answer, 7)
    t.eq(#ctx.events, 0, "nothing is emitted while held")
    state.emit(ctx, "attack_roll", { attacker = "hero", target = "foe" })
    state.release(held)
    t.eq({ ctx.events[1].name, ctx.events[2].name }, { "attack_roll", "sneak_attack" })
    t.fails(function() state.after(function() error("broken hook") end) end, "broken hook")
    state.emit(ctx, "rage", { who = "hero" })
    t.eq(ctx.events[3].name, "rage", "an error leaves nothing held")
end)

H.test("every state kept as a condition reads as words when it starts and ends, never as its id", function()
    local data = require("data.conditions")
    for id in pairs(data.statuses) do
        -- A state named after no spell or feature needs its own words ("The help on X fades").
        local named = require("data.spells")[id] ~= nil or require("rules.features").get(id) ~= nil
        t.ok(named or words.STATES[id], id .. " has words of its own")
        for _, event in ipairs({ "condition_added", "condition_removed" }) do
            local text = words.of(event, { who = "k", source = "l", condition = id })
            t.ok(text and not text:find("_", 1, true), event .. " " .. id .. ": " .. tostring(text))
        end
    end
    t.eq(words.of("condition_added", { who = "a", source = "b", condition = "helped" }), "{source} helps an ally against {who}")
    t.eq(words.of("condition_removed", { who = "a", condition = "helped", reason = "used" }), "The help on {who} fades")
end)

H.test("a dead combatant gets no turn: no turn line, and its timed effects still end", function()
    start()
    H.activate("hero")
    local active, other = "hero", "foe"
    hurt(other, 200)
    t.ok(H.view(other).conditions.dead ~= nil, "a monster at 0 is dead")
    local before = H.view(other).res.turn_count or 0
    local _, events = rules.end_turn(active)
    for _, event in ipairs(events or {}) do
        t.ok(not (event.name == "turn_start" and event.payload.who == other), "no turn line for the dead")
        t.ok(not (event.name == "turn_end" and event.payload.who == other), "no turn end for the dead")
    end
    t.eq(H.view(other).res.turn_count, before + 1, "its turns still count")
end)

H.test("a data reload with a summon, a creature in another shape and a dead one rebuilds each it can", function()
    local summons = require("rules.summons")
    local forms = require("rules.forms")
    H.start({ heroes = { { id = "hero", col = 5, row = 5, level = 1 } },
        monsters = { { id = "foe", kind = "goblin", col = 6, row = 5 },
            { id = "dead", kind = "goblin", col = 9, row = 9 } } })
    local ctx = H.ctx()
    local summon = summons.create(ctx, H.view("hero"), { kind = "goblin" })[1]
    t.ok(forms.assume(ctx, H.view("foe"), "boar", { spell = "polymorph", concentration = false }))
    hurt("dead", 200)
    t.ok(H.view("dead").conditions.dead ~= nil)
    local goblin = monsters.goblin
    local ac = goblin.ac
    goblin.ac = 17
    local ok, changed = pcall(rules.refresh)
    goblin.ac = ac
    t.ok(ok, tostring(changed))
    t.eq(changed, 2, "the shaped goblin and the dead one")
    t.eq(H.view("foe").res.form.stats.ac, 17, "the shape's own Stats, for when it reverts")
    t.eq(H.view("dead").stats.ac, 17)
    t.eq(H.view("dead").health.hp, 0)
    t.eq(H.view(summon).stats.ac, 15, "a summon keeps the Stats it was made with")
    rules.refresh()
end)

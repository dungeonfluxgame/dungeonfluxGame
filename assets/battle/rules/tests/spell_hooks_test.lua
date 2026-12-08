-- Where the core calls spell code (requests-G.md 3-7): the smite window after a melee hit, reactions
-- to damage and falls, spell reaction offers, the round of death, and rules.spawn.
local H = require("rules.tests.helper")
local rules = require("rules")
local spells = require("rules.spells")
local attack = require("rules.attack")
local damage = require("rules.damage")
local movement = require("rules.movement")
local stats = require("rules.stats")
local state = require("rules.state")

-- Replace spells[name] with `fn` while `body` runs.
local function patched(name, fn, body)
    local real = spells[name]
    spells[name] = fn
    local ok, err = pcall(body)
    spells[name] = real
    if not ok then error(err, 0) end
end

local function start()
    H.start({ heroes = { { id = "hero", col = 5, row = 5 } }, monsters = { { id = "foe", kind = "ogre", col = 6, row = 5 } } })
    H.activate("hero")
end

H.test("a melee weapon hit opens the smite window on its target; a miss does not", function()
    start()
    local hero = H.view("hero")
    H.rig({ { 1 } })
    attack.weapon_attack(H.ctx(), hero, H.view("foe"), stats.attack(hero.stats, hero.stats.attacks[1].id),
        { mode = "melee", savage = false })
    t.eq(H.view("hero").res.hit_window, nil)
    H.rig({ { 19 }, { 3, 3 } })
    attack.weapon_attack(H.ctx(), hero, H.view("foe"), stats.attack(hero.stats, hero.stats.attacks[1].id),
        { mode = "melee", savage = false })
    t.eq(H.view("hero").res.hit_window.target, "foe")
end)

H.test("damage that is taken asks spell code to react with the amount; none taken asks nothing", function()
    start()
    local seen = {}
    patched("react", function(_, event) seen[#seen + 1] = event return 0 end, function()
        damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 4 } }, { source = "foe" })
        damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 0 } }, { source = "foe" })
    end)
    t.eq(seen, { { kind = "damaged", target = "hero", source = "foe", amount = 4 } })
end)

H.test("a fall asks spell code first; a soft landing takes no damage and is not Prone", function()
    start()
    local seen = {}
    patched("react", function(_, event)
        seen[#seen + 1] = { kind = event.kind, target = event.target, feet = event.feet }
        if event.kind == "falling" then event.soft_landing = true end
        return 1
    end, function()
        local ctx = H.ctx()
        local hp = H.view("hero").health.hp
        movement.fall(ctx, H.view("hero"), 6.096, "foe")
        t.eq(seen, { { kind = "falling", target = "hero", feet = 20 } })
        t.eq(H.view("hero").health.hp, hp)
        t.eq(H.view("hero").conditions.prone, nil)
        t.eq(H.named(ctx.events, "fell")[1].soft_landing, true)
    end)
    seen = {}
    patched("react", function(_, event) seen[#seen + 1] = event.kind return 0 end, function()
        H.rig({ { 2, 2 } })
        movement.fall(H.ctx(), H.view("hero"), 6.096, "foe")
    end)
    t.eq(seen, { "falling", "damaged" })
    t.ok(H.view("hero").conditions.prone)
end)

H.test("death records its round in the dead instance", function()
    start()
    damage.die(H.ctx(), H.view("foe"), "damage")
    t.eq(H.view("foe").conditions.dead.instances[1].died_round, state.turn().round)
end)

H.test("a spell's reaction offer pauses a move; its cast choice casts through cast_reaction", function()
    start()
    local cast = nil
    patched("reaction_offers", function(_, event, list)
        if event.kind == "leaving_square" then
            list[#list + 1] = { reactor = "foe", kind = "reaction", spell = "test_spell", level = 1, target = "hero" }
            list[#list + 1] = { kind = "reaction", spell = "no_reactor" }
        end
    end, function()
        patched("cast_reaction", function(_, caster, id, fields)
            cast = { caster = caster.id, spell = id, target = fields.target, level = fields.level }
            return true
        end, function()
            local ok = rules.apply("hero", { kind = "move", path = { { col = 4, row = 5 } } })
            t.ok(ok)
            local offers = state.turn().pending.offers
            t.eq(#offers, 2, "an Opportunity Attack and the spell; the offer with no reactor is left out")
            t.ok(rules.apply("foe", { kind = "decline" }))
            local choices = rules.legal_actions("foe")
            t.eq(choices[1], { kind = "cast", spell = "test_spell", level = 1, target = "hero", reaction = true })
            t.ok(rules.apply("foe", choices[1]))
        end)
    end)
    t.eq(cast, { caster = "foe", spell = "test_spell", target = "hero", level = 1 })
    t.eq(H.view("hero").pos.col, 4)
end)

H.test("rules.spawn makes a summoned creature with its overrides", function()
    start()
    local entity = rules.spawn({ id = "wolf", kind = "dire_wolf", col = 1, row = 1, hp = 7, ac = 15, summoner = "hero",
        spell = "test_spell" }, "heroes")
    local index = state.rules_resource()
    index.index.wolf = entity
    index.ids[#index.ids + 1] = "wolf"
    state.set_rules_resource(index)
    local wolf = H.view("wolf")
    t.eq({ wolf.health.hp, wolf.health.max, wolf.stats.ac, wolf.stats.base_ac }, { 7, 7, 15, 15 })
    t.eq({ wolf.info.side, wolf.info.summoner, wolf.info.spell, wolf.info.player, wolf.info.kind },
        { "heroes", "hero", "test_spell", false, "dire_wolf" })
end)

H.test("Time Stop ends when its caster attacks or damages another creature (p. 170)", function()
    start()
    H.give("hero", "time_stop", { source = "hero" })
    local hero = H.view("hero")
    H.rig({ { 1 } })
    local ctx = H.ctx()
    attack.weapon_attack(ctx, hero, H.view("foe"), stats.attack(hero.stats, hero.stats.attacks[1].id),
        { mode = "melee", savage = false })
    t.eq(H.view("hero").conditions.time_stop, nil)
    t.eq(H.named(ctx.events, "time_stop_ended")[1].why, "affected_other")
    H.give("hero", "time_stop", { source = "hero" })
    damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 2 } }, { source = "hero" })
    t.ok(H.view("hero").conditions.time_stop, "harming itself does not end it")
    damage.apply(H.ctx(), H.view("foe"), { { type = "fire", total = 2 } }, { source = "hero" })
    t.eq(H.view("hero").conditions.time_stop, nil)
end)

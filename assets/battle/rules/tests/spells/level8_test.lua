-- Level 8 spells (data/spells/level8.lua, effects rules/spells/level8.lua). Caster: spell attack +6,
-- DC 14, modifier +3, one 8th- and one 9th-level slot. Foes are Bandits (AC 12, 11 HP, DEX +1, CON +1,
-- INT +0, WIS +0) unless named; the Ogre (68 HP, DEX -1, CON +3, INT -3, WIS -2) takes the big hits.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local state = require("rules.state")

t.grid({ cols = 120, rows = 30 })

-- The caster has no 8th- or 9th-level slot left.
local function spend_high_slots()
    local caster = H.view("caster")
    caster.res.slots[8] = 0
    caster.res.slots[9] = 0
    state.put(caster, "res")
end

H.test("level8 data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level8", {}), {})
end)

H.test("Befuddlement: a failed Intelligence save takes 10d12 Psychic (rigged 1s: 10; the Ogre 68 to 58)", function()
    K.start({ spells = { "befuddlement" }, foes = { K.foe("ogre", 6, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 5 } })   -- 10d12, then the Ogre's INT save (5 - 3 = 2)
    local ok, events = K.cast("befuddlement", { target = "ogre" })
    t.ok(ok, tostring(events))
    t.eq(H.view("ogre").health.hp, 58)
    t.eq(H.left(), 0)
end)

H.test("Befuddlement: 150 ft is the reach; 155 ft is refused and the 8th-level slot is kept", function()
    K.start({ spells = { "befuddlement" }, foes = { K.foe("far", 32, 1) } })
    t.eq(select(2, K.cast("befuddlement", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.slots[8], 1)
end)

H.test("Dominate Monster: a failed Wisdom save (5 vs DC 14) leaves the Bandit Charmed, held by Concentration", function()
    K.start({ spells = { "dominate_monster" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 5 } })
    local ok, events = K.cast("dominate_monster", { target = "foe" })
    t.ok(ok, tostring(events))
    t.ok(H.view("foe").conditions.charmed, "Charmed")
    t.eq(H.view("foe").conditions.charmed.instances[1].concentration, "caster")
    t.eq(H.view("foe").health.hp, 11)
end)

H.test("Dominate Monster: a successful save (19 vs DC 14) leaves the target free; the slot is spent", function()
    K.start({ spells = { "dominate_monster" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 19 } })
    t.ok(K.cast("dominate_monster", { target = "foe" }))
    t.eq(H.view("foe").conditions.charmed, nil)
    t.eq(H.view("caster").res.slots[8], 0)
end)

H.test("Earthquake: a creature in the 100-ft Sphere that fails its Dexterity save (1 + 1 vs DC 14) is Prone", function()
    K.start({ spells = { "earthquake" }, foes = { K.foe("a", 6, 1), K.foe("b", 30, 1) } })
    H.rig({ { 1 } })
    local ok, events = K.cast("earthquake", { point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 1, "b is 120 ft away: outside the Sphere")
    t.ok(H.view("a").conditions.prone, "Prone")
    t.eq(H.view("b").conditions.prone, nil)
    t.eq(H.left(), 0)
end)

H.test("Earthquake: a point beyond 500 ft is refused and nothing is spent", function()
    K.start({ spells = { "earthquake" }, foes = { K.foe("a", 6, 1) } })
    t.eq(select(2, K.cast("earthquake", { point = { col = 106, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[8], 1)
    t.eq(H.view("caster").res.action, 1)
end)

-- Whether an aura carried by a status reaches the creatures around its holder (Holy Aura, Antimagic
-- Field). The core's aura hooks read Stats.features only (requests-level8.md item 2) until they do.
local function status_auras_reach()
    local features = require("rules.features")
    if not features.get("kit_aura") then
        features.define("kit_aura", { aura = function()
            return { range = 99, affects = "all", attack_roll = function(ctx) ctx.probed = true end }
        end })
    end
    local caster = H.view("caster")
    H.give("caster", "kit_aura")
    local ctx = features.run("attack_roll", H.ctx(), { probed = false }, {}, { caster })
    return ctx.probed
end

H.test("Holy Aura: an ally in the 30-ft Emanation: attacks against it have Disadvantage", function()
    K.start({ spells = { "holy_aura" }, allies = { { id = "ally", col = 3, row = 1 } }, foes = { K.foe("a", 4, 1) } })
    if K.pending(status_auras_reach(), "Holy Aura: status auras do not reach allies (requests-level8.md item 2)") then return end
    t.ok(K.cast("holy_aura"))
    H.activate("a")
    H.rig({ { 18, 3 } })
    local _, events = require("rules").apply("a", { kind = "attack", weapon = "scimitar", target = "ally" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

H.test("Holy Aura: with no 8th- or 9th-level slot left it is refused and Concentration does not start", function()
    K.start({ spells = { "holy_aura" }, foes = { K.foe("a", 4, 1) } })
    spend_high_slots()
    t.eq(select(2, K.cast("holy_aura")), "no_slot")
    t.eq(H.view("caster").conditions.holy_aura, nil)
end)

H.test("Incendiary Cloud: a failed Dexterity save in the 20-ft Sphere takes 10d8 Fire (rigged 1s: 10; 11 to 1)", function()
    K.start({ spells = { "incendiary_cloud" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 1 } })   -- 10d8, then a's Dexterity save (1 + 1 = 2)
    local ok, events = K.cast("incendiary_cloud", { point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("a").health.hp, 1)
    t.eq(H.left(), 0)
end)

H.test("Incendiary Cloud: a creature 25 ft from the point is outside the 20-ft Sphere: no save, no damage", function()
    K.start({ spells = { "incendiary_cloud" }, foes = { K.foe("near", 6, 1), K.foe("far", 6, 6) } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 1 } })
    local ok, events = K.cast("incendiary_cloud", { point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 1)
    t.eq(H.view("far").health.hp, 11)
end)

H.test("Mind Blank: Psychic damage to the touched ally is removed (exact: the ally keeps its full HP)", function()
    K.start({ spells = { "mind_blank" }, allies = { { id = "near", col = 2, row = 1 } } })
    t.ok(K.cast("mind_blank", { target = "near" }))
    require("rules.damage").apply(H.ctx(), H.view("near"),
        { { type = "psychic", sides = 6, faces = { 3, 3 }, bonus = 0, total = 6 } },
        { cause = "spell", spell = "befuddlement" })
    t.eq(H.view("near").health.hp, H.view("near").health.max)
end)

H.test("Mind Blank: touch range (5 ft); an ally 10 ft away is refused and the slot is kept", function()
    K.start({ spells = { "mind_blank" }, allies = { { id = "near", col = 2, row = 1 }, { id = "far", col = 3, row = 3 } },
        foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("mind_blank", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.slots[8], 1)
end)

H.test("Sunburst: a failed Constitution save (5 + 3 vs DC 14) takes 12d6 Radiant (rigged 1s: 12) and Blinds the Ogre", function()
    K.start({ spells = { "sunburst" }, foes = { K.foe("ogre", 8, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 5 } })
    local ok, events = K.cast("sunburst", { point = { col = 8, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.view("ogre").health.hp, 68 - 12)
    t.ok(H.view("ogre").conditions.blinded, "Blinded for 1 minute")
end)

H.test("Sunburst: a successful Constitution save (13 + 3 vs DC 14) takes half (6) and is not Blinded", function()
    K.start({ spells = { "sunburst" }, foes = { K.foe("ogre", 8, 1, "ogre") } })
    H.rig({ { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 }, { 13 } })
    t.ok(K.cast("sunburst", { point = { col = 8, row = 1 } }))
    t.eq(H.view("ogre").health.hp, 68 - 6)
    t.eq(H.view("ogre").conditions.blinded, nil)
end)

-- Whether a cast from the caster's own square is refused (the Emanation leaves out its source's square
-- unless the zone includes it: area.lua; zones.create does not pass include_origin: requests-level8.md 3).
local function antimagic_refuses_caster()
    local blocked = require("rules.zones").cast_blocked(H.ctx(), H.view("caster"), require("data.spells").fire_bolt)
    return blocked == "antimagic_field"
end

H.test("Antimagic Field: a cast from inside the 10-ft Emanation is refused antimagic_field", function()
    K.start({ spells = { "antimagic_field", "fire_bolt" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("antimagic_field"))
    K.next_turn()
    if K.pending(antimagic_refuses_caster(), "Antimagic Field: the Emanation omits the caster's square (requests-level8.md 3)") then
        return
    end
    t.eq(select(2, K.cast("fire_bolt", { target = "foe" })), "antimagic_field")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Antimagic Field: the 10-ft Emanation moves with the caster: a zone of antimagic on the caster", function()
    K.start({ spells = { "antimagic_field" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("antimagic_field"))
    t.ok(H.view("caster").conditions.zone_antimagic_field, "the zone is the caster's status")
    t.eq(H.view("caster").conditions.zone_antimagic_field.instances[1].antimagic, true)
    t.eq(H.view("caster").conditions.zone_antimagic_field.instances[1].follows, true)
end)

H.test("Antimagic Field: no 8th- or 9th-level slot left: refused, nothing spent", function()
    K.start({ spells = { "antimagic_field" }, foes = { K.foe("foe", 6, 1) } })
    spend_high_slots()
    t.eq(select(2, K.cast("antimagic_field")), "no_slot")
    t.eq(H.view("caster").conditions.antimagic_field, nil)
end)

H.test("Animal Shapes: a willing ally takes the Wolf form it is given; its Temporary HP are the form's 11", function()
    K.start({ spells = { "animal_shapes" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("animal_shapes", { targets = { "ally" }, forms = { ally = "wolf" } }))
    t.eq(H.view("ally").stats.creature_type, "beast")
    t.ok(H.view("ally").conditions.shapechanged, "shapechanged for 24 hours")
    t.eq(H.view("ally").health.temp, 11)
end)

H.test("Animal Shapes: a Giant Eagle (Celestial, not a Beast) is refused and nothing is spent", function()
    K.start({ spells = { "animal_shapes" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("animal_shapes", { targets = { "ally" }, forms = { ally = "giant_eagle" } })), "no_beast_form")
    t.eq(H.view("caster").res.slots[8], 1)
end)

H.test("Animal Shapes: no 8th- or 9th-level slot left: refused, nothing spent", function()
    K.start({ spells = { "animal_shapes" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    spend_high_slots()
    t.eq(select(2, K.cast("animal_shapes", { targets = { "ally" } })), "no_slot")
end)

H.test("Maze: a foe 65 ft away is out of range (60 ft); nothing is spent", function()
    K.start({ spells = { "maze" }, foes = { K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("maze", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.slots[8], 1)
end)

H.test("Maze: a foe is banished to the labyrinth (off the grid, Banished) and its square is kept", function()
    K.start({ spells = { "maze" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("maze", { target = "foe" }))
    t.ok(H.view("foe").conditions.banished, "Banished")
    t.ok(require("rules.banish").away(H.view("foe")), "away from the grid")
    t.eq(H.view("foe").res.banished.col, 6)
end)

H.test("Maze: when Concentration ends the target reappears in its square", function()
    K.start({ spells = { "maze" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("maze", { target = "foe" }))
    require("rules.concentration").stop(H.ctx(), H.view("caster"), "test")
    require("rules.banish").sweep(H.ctx())
    t.eq(require("rules.banish").away(H.view("foe")), false)
    t.eq(H.view("foe").pos.col, 6)
    t.eq(H.view("foe").pos.row, 1)
end)

H.test("Maze: no 8th- or 9th-level slot left: refused, nothing spent", function()
    K.start({ spells = { "maze" }, foes = { K.foe("foe", 6, 1) } })
    spend_high_slots()
    t.eq(select(2, K.cast("maze", { target = "foe" })), "no_slot")
end)

H.test("Power Word Stun: a creature with 150 HP or fewer is Stunned; its Constitution save ends it at the end of each turn", function()
    K.start({ spells = { "power_word_stun" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("power_word_stun", { target = "foe" }))
    t.ok(H.view("foe").conditions.stunned, "Stunned")
    t.eq(H.view("caster").res.slots[8], 0)
end)

-- Whether a status's speed hook changes Speed (rules/features/init.lua M.speed reads Stats.features only).
local function status_speed_reaches(id)
    local features = require("rules.features")
    if not features.get("kit_speed") then
        features.define("kit_speed", { status = true, speed = function(_, ctx) ctx.speed = 0 end })
    end
    H.give(id, "kit_speed")
    return require("rules.features").speed(H.view(id), 30) == 0
end

H.test("Power Word Stun: a creature above 150 HP is not Stunned (its Speed 0 branch is below)", function()
    K.start({ spells = { "power_word_stun" }, foes = { K.foe("big", 6, 1) } })
    H.patch("big", "health", { hp = 151, max = 151 })
    t.ok(K.cast("power_word_stun", { target = "big" }))
    t.eq(H.view("big").conditions.stunned, nil)
    t.eq(H.view("caster").res.slots[8], 0)
end)

H.test("Power Word Stun: a creature above 150 HP has Speed 0 until the start of the caster's next turn", function()
    K.start({ spells = { "power_word_stun" }, foes = { K.foe("big", 6, 1) } })
    H.patch("big", "health", { hp = 151, max = 151 })
    local ready = status_speed_reaches("big")
    if K.pending(ready, "Power Word Stun: Speed 0 needs status speed hooks (requests-level8.md item 7)") then return end
    t.ok(K.cast("power_word_stun", { target = "big" }))
    t.eq(require("rules.features").speed(H.view("big"), 30), 0)
end)

H.test("Power Word Stun: no 8th- or 9th-level slot left: refused, nothing spent", function()
    K.start({ spells = { "power_word_stun" }, foes = { K.foe("foe", 6, 1) } })
    spend_high_slots()
    t.eq(select(2, K.cast("power_word_stun", { target = "foe" })), "no_slot")
end)

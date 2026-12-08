-- Level 2 spells, A to L (data/spells/level2_a_l.lua, effects rules/spells/level2_a_l.lua). Caster:
-- spell attack +6, DC 14, modifier +3, character level 5, slots 4,3,3,3,3,2,2,1,1. Foes are Bandits
-- (AC 12, 11 HP, DEX +1, CON +1, STR/WIS/CHA +0) unless named. Spells waiting on the core print
-- PENDING and pass until the core has the hook (artifacts/tmp/battle-splat/requests-level2_a_l.md).
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local rules = require("rules")

-- A spell whose effect code the core runs (rules/spells/all.lua) is live.
local function READY(id) return K.custom(id) end

t.grid({ cols = 30, rows = 10 })

H.test("level2_a_l data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level2_a_l", { "find_steed" }), {})
end)

-- Aid (p. 107): +5 Hit Point maximum and current, +5 per slot level above 2; range 30 ft.
H.test("Aid: each target's Hit Point maximum and current Hit Points rise by 5", function()
    K.start({ spells = { "aid" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 15, 15) } })
    local max, hp = H.view("ally").health.max, H.view("ally").health.hp
    t.ok(K.cast("aid", { targets = { "caster", "ally" } }))
    t.eq(H.view("ally").health.max, max + 5)
    t.eq(H.view("ally").health.hp, hp + 5)
    t.eq(H.view("caster").res.slots[2], 2, "a level 2 slot")
end)

H.test("Aid: at 3rd level each target gains 10 more Hit Points", function()
    K.start({ spells = { "aid" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 15, 15) } })
    local max = H.view("ally").health.max
    t.ok(K.cast("aid", { targets = { "caster", "ally" }, level = 3 }))
    t.eq(H.view("ally").health.max, max + 10)
    t.eq(H.view("caster").res.slots[3], 2, "a level 3 slot")
end)

H.test("Aid: a target beyond 30 ft is refused, and nothing is spent", function()
    K.start({ spells = { "aid" }, allies = { { id = "far", col = 9, row = 1 } }, foes = { K.foe("foe", 15, 15) } })
    t.eq(select(2, K.cast("aid", { targets = { "far" } })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
    t.eq(H.view("caster").res.action, 1)
end)

-- Hold Person (p. 141): a humanoid's Wisdom save or Paralyzed; a save at the end of each of its turns.
H.test("Hold Person: a failed Wisdom save paralyzes; the repeated save at the end of its turn ends it", function()
    K.start({ spells = { "hold_person" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 8 } })
    t.ok(K.cast("hold_person", { target = "foe" }))
    t.ok(H.view("foe").conditions.paralyzed ~= nil, "Paralyzed on 8 < 14")
    t.ok(H.view("caster").conditions.concentrating ~= nil, "concentration")
    t.eq(H.view("caster").res.slots[2], 2)
    H.activate("foe")
    H.rig({ { 18 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").conditions.paralyzed, nil, "18 saves at the end of its turn")
end)

H.test("Hold Person: at 3rd level it holds two humanoids; each fails its own Wisdom save", function()
    K.start({ spells = { "hold_person" }, foes = { K.foe("a", 6, 1), K.foe("b", 7, 1) } })
    H.rig({ { 8 }, { 8 } })
    t.ok(K.cast("hold_person", { targets = { "a", "b" }, level = 3 }))
    t.ok(H.view("a").conditions.paralyzed ~= nil)
    t.ok(H.view("b").conditions.paralyzed ~= nil)
    t.eq(H.view("caster").res.slots[3], 2, "a level 3 slot")
end)

H.test("Hold Person: humanoids only; a wolf is refused and no slot is spent", function()
    K.start({ spells = { "hold_person" }, foes = { K.foe("wolf", 6, 1, "wolf") } })
    t.eq(select(2, K.cast("hold_person", { target = "wolf" })), "wrong_creature_type")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- Darkness (p. 122): a 15-ft Sphere of magical Darkness on a point within 60 ft; concentration.
H.test("Darkness: a 15-ft heavily obscuring Sphere on the point, held by Concentration", function()
    K.start({ spells = { "darkness" }, foes = { K.foe("foe", 19, 19) } })
    t.ok(K.cast("darkness", { point = { col = 6, row = 1 } }))
    local instance = H.view("caster").conditions.zone_darkness.instances[1]
    t.eq(instance.shape.size, 15)
    t.eq(instance.origin, { col = 6, row = 1 })
    t.eq(instance.heavily_obscured, true)
    t.ok(#instance.squares > 0, "squares for rules/sight.lua")
    t.ok(H.view("caster").conditions.concentrating ~= nil)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Darkness: a point 65 ft away is refused, and nothing is spent", function()
    K.start({ spells = { "darkness" }, foes = { K.foe("foe", 19, 19) } })
    t.eq(select(2, K.cast("darkness", { point = { col = 14, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- Gust of Wind (p. 138): a 60-ft Line of 10 ft from the caster; a failed Strength save is pushed 15 ft.
H.test("Gust of Wind: a failed Strength save pushes the creature 15 ft; a save keeps it in place", function()
    K.start({ spells = { "gust_of_wind" }, foes = { K.foe("foe", 5, 1) } })
    H.rig({ { 2 } })
    t.ok(K.cast("gust_of_wind", { toward = { col = 5, row = 1 } }))
    t.eq(H.view("foe").pos.col, 8, "2 < 14: pushed 3 squares")
    t.ok(H.view("caster").conditions.concentrating ~= nil)
    K.start({ spells = { "gust_of_wind" }, foes = { K.foe("foe", 5, 1) } })
    H.rig({ { 18 } })
    t.ok(K.cast("gust_of_wind", { toward = { col = 5, row = 1 } }))
    t.eq(H.view("foe").pos.col, 5, "18 saves")
end)

H.test("Gust of Wind: the Line needs its aim, and nothing is spent without it", function()
    K.start({ spells = { "gust_of_wind" }, foes = { K.foe("foe", 5, 1) } })
    t.eq(select(2, K.cast("gust_of_wind", {})), "no_toward")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- Invisibility (p. 143): a touched creature is Invisible; concentration, up to 1 hour.
H.test("Invisibility: a touched ally is Invisible, held by Concentration", function()
    K.start({ spells = { "invisibility" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 15,
            15) } })
    t.ok(K.cast("invisibility", { target = "ally" }))
    t.ok(H.view("ally").conditions.invisible ~= nil, "Invisible")
    t.ok(H.view("caster").conditions.concentrating ~= nil)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Invisibility: at 3rd level a second touched ally is Invisible too", function()
    K.start({ spells = { "invisibility" }, allies = { { id = "ally", col = 2, row = 1 },
        { id = "ally2", col = 2, row = 2 } }, foes = { K.foe("foe", 15, 15) } })
    t.ok(K.cast("invisibility", { targets = { "ally", "ally2" }, level = 3 }))
    t.ok(H.view("ally2").conditions.invisible ~= nil, "Invisible")
    t.eq(H.view("caster").res.slots[3], 2, "a level 3 slot")
end)

H.test("Invisibility: touch is 5 ft; an ally 10 ft away is refused", function()
    K.start({ spells = { "invisibility" }, allies = { { id = "ally", col = 3, row = 1 } }, foes = { K.foe("foe", 15,
            15) } })
    t.eq(select(2, K.cast("invisibility", { target = "ally" })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- Barkskin (p. 112): a Bonus Action on a touched creature; Armor Class 17 at least, for 1 hour.
H.test("Barkskin: a Bonus Action on a touched ally; the status lasts without Concentration", function()
    K.start({ spells = { "barkskin" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 15,
            15) } })
    t.ok(K.cast("barkskin", { target = "ally" }))
    t.ok(H.view("ally").conditions.barkskin ~= nil)
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(H.view("caster").res.slots[2], 2, "a level 2 slot")
end)

H.test("Barkskin: Armor Class is at least 17 while the status lasts; a higher Armor Class stays", function()
    K.start({ spells = { "barkskin" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 15,
            15) } })
    H.patch("ally", "stats", { ac = 12 })
    local armor_class = require("rules.attack").armor_class
    t.eq(armor_class(H.view("ally"), "none"), 12, "before the spell")
    t.ok(K.cast("barkskin", { target = "ally" }))
    t.eq(armor_class(H.view("ally"), "none"), 17, "raised to the floor")
    H.patch("ally", "stats", { ac = 19 })
    t.eq(armor_class(H.view("ally"), "none"), 19, "a higher Armor Class is kept")
end)

H.test("Barkskin: no Bonus Action left, nothing is cast", function()
    K.start({ spells = { "barkskin" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 15,
            15) } })
    H.patch("caster", "res", { bonus_action = 0 })
    t.eq(select(2, K.cast("barkskin", { target = "ally" })), "no_bonus_action")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- Blur (p. 114): any creature has Disadvantage on attack rolls against the caster.
H.test("Blur: a self spell on the caster, held by Concentration", function()
    K.start({ spells = { "blur" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("blur", { target = "caster" }))
    t.ok(H.view("caster").conditions.blurred ~= nil)
    t.ok(H.view("caster").conditions.concentrating ~= nil)
end)

H.test("Blur: it is only on the caster; a foe is refused", function()
    K.start({ spells = { "blur" }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("blur", { target = "foe" })), "not_an_ally")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Blur: an attack on the blurred caster has Disadvantage", function()
    K.start({ spells = { "blur" }, foes = { K.foe("foe", 2, 1) } })
    t.ok(K.cast("blur", { target = "caster" }))
    H.activate("foe")
    H.rig({ { 18, 3 } })
    local _, events = rules.apply("foe", { kind = "attack", weapon = "scimitar", target = "caster" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
end)

-- Calm Emotions (p. 114): a 20-ft Sphere on a point within 60 ft; a Charisma save per creature.
H.test("Calm Emotions: each creature in the Sphere makes a Charisma save; a failure is Calmed", function()
    K.start({ spells = { "calm_emotions" }, foes = { K.foe("a", 6, 1), K.foe("b", 7, 1) } })
    H.rig({ { 4 }, { 18 } })
    t.ok(K.cast("calm_emotions", { point = { col = 6, row = 1 } }))
    t.ok(H.view("a").conditions.calmed ~= nil, "4 < 14")
    t.eq(H.view("b").conditions.calmed, nil, "18 saves")
end)

H.test("Calm Emotions: a point 65 ft away is refused, and nothing is spent", function()
    K.start({ spells = { "calm_emotions" }, foes = { K.foe("a", 14, 1) } })
    t.eq(select(2, K.cast("calm_emotions", { point = { col = 14, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Calm Emotions: the Calmed effects (immunity, indifference) and the Humanoid filter wait on the core", function()
    if K.pending(false,
            "Calm Emotions: effects, Humanoid filter need core hooks (requests-level2_a_l.md R2, R4)") then return end
end)

-- Acid Arrow (p. 107): a ranged spell attack, 4d4 Acid; on a miss half of it.
H.test("Acid Arrow: a hit deals 4d4 Acid and marks 2d4 more for the end of the target's next turn", function()
    if K.pending(READY("acid_arrow"), "Acid Arrow: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "acid_arrow" }, foes = { K.foe("foe", 7, 1) } })
    H.rig({ { 15 }, { 2, 2, 2, 2 } })
    t.ok(K.cast("acid_arrow", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 11 - 8)
    t.ok(H.view("foe").conditions.acid_arrow ~= nil, "later damage marked")
end)

H.test("Acid Arrow: the marked 2d4 Acid is dealt at the end of the target's next turn, then the mark ends", function()
    if K.pending(READY("acid_arrow"), "Acid Arrow later damage: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "acid_arrow" }, foes = { K.foe("foe", 7, 1) } })
    H.rig({ { 15 }, { 2, 2, 2, 2 } })
    t.ok(K.cast("acid_arrow", { target = "foe" }))
    H.activate("foe")
    H.rig({ { 1, 1 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").health.hp, 11 - 8 - 2, "1 + 1 more at the end of its turn")
    t.eq(H.view("foe").conditions.acid_arrow, nil)
end)

H.test("Acid Arrow: a miss deals half the initial damage and nothing later", function()
    if K.pending(READY("acid_arrow"),
            "Acid Arrow miss: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "acid_arrow" }, foes = { K.foe("foe", 7, 1) } })
    H.rig({ { 3 }, { 4, 4, 4, 4 } })
    t.ok(K.cast("acid_arrow", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 11 - 8, "16 halved")
    t.eq(H.view("foe").conditions.acid_arrow, nil)
end)

H.test("Acid Arrow: a slot of 3rd level adds 1d4 to the 4d4 and 1d4 to the later damage", function()
    if K.pending(READY("acid_arrow"), "Acid Arrow upcast: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "acid_arrow" }, foes = { K.foe("foe", 7, 1) } })
    H.rig({ { 15 }, { 2, 2, 2, 2, 2 } })
    t.ok(K.cast("acid_arrow", { target = "foe", level = 3 }))
    t.eq(H.view("foe").health.hp, 11 - 10, "5d4 at 3rd level")
    t.eq(H.view("caster").res.slots[3], 2, "a level 3 slot")
    t.eq(H.view("foe").conditions.acid_arrow.instances[1].parts[1].dice[1], 3, "3d4 later")
end)

H.test("Acid Arrow: range 90 ft; a target 100 ft away is refused", function()
    if K.pending(READY("acid_arrow"),
            "Acid Arrow range: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "acid_arrow" }, foes = { K.foe("far", 20, 1) } })
    t.eq(select(2, K.cast("acid_arrow", { target = "far" })), "out_of_range")
end)

-- Alter Self (p. 107): the chosen option, while Concentration lasts.
H.test("Alter Self: the chosen option is held by Concentration", function()
    if K.pending(READY("alter_self"), "Alter Self: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "alter_self" } })
    t.ok(K.cast("alter_self", { choice = "natural_weapons" }))
    t.eq(H.view("caster").conditions.altered_self.instances[1].option, "natural_weapons")
    t.ok(H.view("caster").conditions.concentrating ~= nil)
end)

H.test("Alter Self: an option off the list is refused", function()
    if K.pending(READY("alter_self"), "Alter Self: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "alter_self" } })
    t.eq(select(2, K.cast("alter_self", { choice = "flight" })), "no_choice")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Alter Self: Natural Weapons' 1d6 in place of the unarmed strike needs the core's unarmed-strike hook",
        function()
    if K.pending(false,
            "Alter Self Natural Weapons: needs an unarmed-strike hook (requests-level2_a_l.md R5)") then return end
end)

-- Blindness/Deafness (p. 113): a Constitution save or the chosen condition; repeated each turn.
H.test("Blindness/Deafness: a failed Constitution save blinds; the repeated save at the end of its turn ends it",
        function()
    if K.pending(READY("blindness_deafness"),
            "Blindness/Deafness: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "blindness_deafness" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 6 } })
    t.ok(K.cast("blindness_deafness", { target = "foe", choice = "blinded" }))
    t.ok(H.view("foe").conditions.blinded ~= nil, "6 + 1 < 14")
    t.eq(H.view("caster").res.slots[2], 2)
    H.activate("foe")
    H.rig({ { 18 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").conditions.blinded, nil, "18 + 1 saves")
end)

H.test("Blindness/Deafness: at 3rd level it reaches two creatures", function()
    if K.pending(READY("blindness_deafness"),
            "Blindness/Deafness: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "blindness_deafness" }, foes = { K.foe("a", 6, 1), K.foe("b", 7, 1) } })
    H.rig({ { 6 }, { 6 } })
    t.ok(K.cast("blindness_deafness", { targets = { "a", "b" }, choice = "deafened", level = 3 }))
    t.ok(H.view("a").conditions.deafened ~= nil)
    t.ok(H.view("b").conditions.deafened ~= nil)
    t.eq(H.view("caster").res.slots[3], 2, "a level 3 slot")
end)

H.test("Blindness/Deafness: a choice off the list is refused", function()
    if K.pending(READY("blindness_deafness"),
            "Blindness/Deafness: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "blindness_deafness" }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("blindness_deafness", { target = "foe", choice = "paralyzed" })), "no_choice")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- Dragon's Breath (p. 126): a Bonus Action on a touched creature; the chosen type; a Cone later.
H.test("Dragon's Breath: the touched ally holds the breath for the chosen damage type", function()
    if K.pending(READY("dragon_s_breath"),
            "Dragon's Breath: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "dragon_s_breath" }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.ok(K.cast("dragon_s_breath", { target = "ally", damage_type = "fire" }))
    t.eq(H.view("ally").conditions.dragons_breath.instances[1].damage_type, "fire")
    t.eq(H.view("caster").res.bonus_action, 0)
end)

H.test("Dragon's Breath: a damage type off the list is refused", function()
    if K.pending(READY("dragon_s_breath"),
            "Dragon's Breath: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "dragon_s_breath" }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.eq(select(2, K.cast("dragon_s_breath", { target = "ally", damage_type = "radiant" })), "no_damage_type")
end)

H.test("Dragon's Breath: the Cone's 3d6 breath and its halved saves need the status hook", function()
    if K.pending(false, "Dragon's Breath Cone: offers and apply for status ids (requests-level2_a_l.md R2)") then return end
end)

-- Enhance Ability (p. 127): Advantage on checks with the chosen ability; one choice per target.
H.test("Enhance Ability: the touched ally has Advantage on Strength checks, held by Concentration", function()
    if K.pending(READY("enhance_ability"),
            "Enhance Ability: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "enhance_ability" }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.ok(K.cast("enhance_ability", { targets = { "ally" }, choices = { "str" } }))
    t.eq(H.view("ally").conditions.enhanced_ability.instances[1].ability, "str")
    t.ok(H.view("caster").conditions.concentrating ~= nil)
end)

H.test("Enhance Ability: at 3rd level two allies each take their own ability", function()
    if K.pending(READY("enhance_ability"),
            "Enhance Ability: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "enhance_ability" }, allies = { { id = "ally", col = 2, row = 1 },
        { id = "ally2", col = 2, row = 2 } } })
    t.ok(K.cast("enhance_ability", { targets = { "ally", "ally2" }, choices = { "str", "dex" }, level = 3 }))
    t.eq(H.view("ally").conditions.enhanced_ability.instances[1].ability, "str")
    t.eq(H.view("ally2").conditions.enhanced_ability.instances[1].ability, "dex")
    t.eq(H.view("caster").res.slots[3], 2, "a level 3 slot")
end)

H.test("Enhance Ability: an ability off the list is refused", function()
    if K.pending(READY("enhance_ability"),
            "Enhance Ability: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "enhance_ability" }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.eq(select(2, K.cast("enhance_ability", { targets = { "ally" }, choices = { "luck" } })), "no_choice")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- Enlarge/Reduce (p. 127): an unwilling creature's Constitution save; then Concentration.
H.test("Enlarge/Reduce: a failed Constitution save holds the chosen size change", function()
    if K.pending(READY("enlarge_reduce"),
            "Enlarge/Reduce: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "enlarge_reduce" }, foes = { K.foe("foe", 5, 1) } })
    H.rig({ { 4 } })
    t.ok(K.cast("enlarge_reduce", { target = "foe", choice = "enlarge" }))
    t.eq(H.view("foe").conditions.enlarge_reduce.instances[1].mode, "enlarge", "4 + 1 < 14")
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Enlarge/Reduce: a choice other than enlarge or reduce is refused", function()
    if K.pending(READY("enlarge_reduce"),
            "Enlarge/Reduce: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "enlarge_reduce" }, foes = { K.foe("foe", 5, 1) } })
    t.eq(select(2, K.cast("enlarge_reduce", { target = "foe", choice = "shrink" })), "no_choice")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Enlarge/Reduce: the size change (weapons, checks, Speed) needs the core's size model", function()
    if K.pending(false,
            "Enlarge/Reduce size change: the core needs a size model (requests-level2_a_l.md R6)") then return end
end)

H.test("Find Steed: the steed is a summoned Otherworldly Steed; its stat block is not in data/monsters yet", function()
    if K.pending(false,
            "Find Steed: no Otherworldly Steed stat block in data/monsters (requests-level2_a_l.md R7, D2)") then return end
end)

-- Flame Blade (p. 132): a Bonus Action; a Magic action melee spell attack, 3d6 + modifier Fire.
H.test("Flame Blade: a Bonus Action conjures the blade, held by Concentration", function()
    K.start({ spells = { "flame_blade" }, foes = { K.foe("foe", 2, 1) } })
    t.ok(K.cast("flame_blade"))
    t.eq(H.view("caster").res.bonus_action, 0)
    t.ok(H.view("caster").conditions.flame_blade ~= nil, "the blade")
    t.ok(H.view("caster").conditions.concentrating ~= nil)
    t.eq(H.view("caster").res.slots[2], 2, "a level 2 slot")
end)

H.test("Flame Blade: no Bonus Action left, nothing is conjured", function()
    K.start({ spells = { "flame_blade" }, foes = { K.foe("foe", 2, 1) } })
    H.patch("caster", "res", { bonus_action = 0 })
    t.eq(select(2, K.cast("flame_blade")), "no_bonus_action")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Flame Blade: its Magic action attack (3d6 + 3 Fire, 5 ft) needs offers and apply for status ids", function()
    if K.pending(false,
            "Flame Blade Magic action: offers and apply for status ids (requests-level2_a_l.md R2)") then return end
end)

-- Flaming Sphere (p. 132): a 5-ft sphere within 60 ft; a Dexterity save at the end of a turn.
H.test("Flaming Sphere: placed on the point within 60 ft, held by Concentration", function()
    K.start({ spells = { "flaming_sphere" } })
    t.ok(K.cast("flaming_sphere", { point = { col = 6, row = 1 } }))
    t.eq(H.view("caster").conditions.zone_flaming_sphere.instances[1].origin.col, 6)
    t.ok(H.view("caster").conditions.concentrating ~= nil)
    t.eq(H.view("caster").res.slots[2], 2)
end)

H.test("Flaming Sphere: a point 65 ft away is refused", function()
    K.start({ spells = { "flaming_sphere" } })
    t.eq(select(2, K.cast("flaming_sphere", { point = { col = 14, row = 1 } })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Flaming Sphere: a creature ending its turn within 5 ft makes a Dexterity save; a failure takes 2d6", function()
    K.start({ spells = { "flaming_sphere" }, foes = { K.foe("foe", 7, 1) } })
    t.ok(K.cast("flaming_sphere", { point = { col = 6, row = 1 } }))
    H.activate("foe")
    H.rig({ { 4, 3 }, { 5 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").health.hp, 11 - 7, "4 + 3; 5 + 1 fails the save")
end)

H.test("Flaming Sphere: a Dexterity save that succeeds takes half the 2d6", function()
    K.start({ spells = { "flaming_sphere" }, foes = { K.foe("foe", 7, 1) } })
    t.ok(K.cast("flaming_sphere", { point = { col = 6, row = 1 } }))
    H.activate("foe")
    H.rig({ { 4, 3 }, { 18 } })
    rules.end_turn("foe")
    t.eq(H.view("foe").health.hp, 11 - 3, "7 halved to 3 on 18 + 1")
end)

H.test("Flaming Sphere: a creature 10 ft from its edge is not reached at its turn end", function()
    K.start({ spells = { "flaming_sphere" }, foes = { K.foe("far", 9, 1) } })
    t.ok(K.cast("flaming_sphere", { point = { col = 6, row = 1 } }))
    H.activate("far")
    H.rig({})
    rules.end_turn("far")
    t.eq(H.view("far").health.hp, 11, "no save rolled, no damage")
end)

H.test("Flaming Sphere: the Bonus Action moves it up to 30 ft; a move of 40 ft is refused first", function()
    K.start({ spells = { "flaming_sphere" } })
    t.ok(K.cast("flaming_sphere", { point = { col = 6, row = 1 } }))
    t.eq(select(2, K.cast("flaming_sphere", { move = true, point = { col = 14, row = 1 } })), "too_far")
    t.eq(H.view("caster").res.bonus_action, 1, "nothing spent")
    t.ok(K.cast("flaming_sphere", { move = true, point = { col = 8, row = 1 } }))
    t.eq(H.view("caster").conditions.zone_flaming_sphere.instances[1].origin.col, 8)
    t.eq(H.view("caster").res.bonus_action, 0)
end)

H.test("Flaming Sphere: stopping at a creature it rams, and that creature's save, need a move hook", function()
    if K.pending(false, "Flaming Sphere ram: the move stops at a creature (requests-level2_a_l.md R5)") then return end
end)

-- Heat Metal (p. 139): 2d8 Fire at once; a failed Constitution save leaves Disadvantage.
H.test("Heat Metal: 2d8 Fire at once; a failed Constitution save leaves the creature heated", function()
    if K.pending(READY("heat_metal"), "Heat Metal: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "heat_metal" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 5, 4 }, { 3 } })
    t.ok(K.cast("heat_metal", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 11 - 9)
    t.ok(H.view("foe").conditions.heated ~= nil, "3 + 1 < 14")
end)

H.test("Heat Metal: at 3rd level the Fire is 3d8", function()
    if K.pending(READY("heat_metal"), "Heat Metal: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "heat_metal" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 1, 2, 2 }, { 18 } })
    t.ok(K.cast("heat_metal", { target = "foe", level = 3 }))
    t.eq(H.view("foe").health.hp, 11 - 5, "3d8 rolled 5")
    t.eq(H.view("foe").conditions.heated, nil, "18 + 1 saves")
end)

H.test("Heat Metal: range 60 ft; a creature 65 ft away is refused", function()
    if K.pending(READY("heat_metal"), "Heat Metal: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "heat_metal" }, foes = { K.foe("foe", 14, 1) } })
    t.eq(select(2, K.cast("heat_metal", { target = "foe" })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

-- Lesser Restoration (p. 144): a Bonus Action ends one of Blinded, Deafened, Paralyzed or Poisoned.
H.test("Lesser Restoration: a Bonus Action ends the chosen condition on the touched ally", function()
    if K.pending(READY("lesser_restoration"),
            "Lesser Restoration: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "lesser_restoration" }, allies = { { id = "ally", col = 2, row = 1 } } })
    H.give("ally", "paralyzed")
    t.ok(K.cast("lesser_restoration", { target = "ally", choice = "paralyzed" }))
    t.eq(H.view("ally").conditions.paralyzed, nil)
    t.eq(H.view("caster").res.bonus_action, 0)
end)

H.test("Lesser Restoration: a condition off the list is refused", function()
    if K.pending(READY("lesser_restoration"),
            "Lesser Restoration: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "lesser_restoration" }, allies = { { id = "ally", col = 2, row = 1 } } })
    H.give("ally", "charmed")
    t.eq(select(2, K.cast("lesser_restoration", { target = "ally", choice = "charmed" })), "no_choice")
    t.ok(H.view("ally").conditions.charmed ~= nil, "still charmed")
end)

-- Levitate (p. 144): a Constitution save unless willing; the target rises 20 ft.
H.test("Levitate: a failed Constitution save lifts the foe 20 ft, held by Concentration", function()
    if K.pending(READY("levitate"), "Levitate: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "levitate" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 4 } })
    t.ok(K.cast("levitate", { target = "foe" }))
    t.eq(H.view("foe").conditions.levitating.instances[1].feet, 20)
    t.ok(H.view("caster").conditions.concentrating ~= nil)
end)

H.test("Levitate: range 60 ft; a target 65 ft away is refused", function()
    if K.pending(READY("levitate"), "Levitate: rules/spells.lua custom effects (requests-F.md R3)") then return end
    K.start({ spells = { "levitate" }, foes = { K.foe("foe", 14, 1) } })
    t.eq(select(2, K.cast("levitate", { target = "foe" })), "out_of_range")
    t.eq(H.view("caster").res.slots[2], 3)
end)

H.test("Levitate: the altitude and the movement of the levitating creature need the core", function()
    if K.pending(false,
            "Levitate movement: needs altitude and climbing (requests-level2_a_l.md R8)") then return end
end)

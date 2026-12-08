-- Level 1 spells A to L (data/spells/level1_a_l.lua, effects rules/spells/level1_a_l.lua). Caster:
-- spell attack +6, DC 14, modifier +3, character level 5 (see kit.lua). Foes are Bandits (AC 12, 11 HP,
-- DEX +1, CON +1, WIS +0, CHA +0) unless named. Dice: a rig lists the rolls in the order the rules roll.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")
local rules = require("rules")

t.grid({ cols = 30, rows = 10 })

H.test("level1_a_l data: every spell has its fields and something that resolves it", function()
    t.eq(K.check_slice("level1_a_l", { "divine_smite", "ensnaring_strike", "expeditious_retreat",
        "feather_fall", "jump" }), {})
end)

H.test("Animal Friendship: a Beast that fails the WIS save is Charmed; a Humanoid is refused", function()
    K.start({ spells = { "animal_friendship" }, foes = { K.foe("wolf", 6, 1, "wolf"), K.foe("g", 6, 3) } })
    t.eq(select(2, K.cast("animal_friendship", { target = "g" })), "wrong_creature_type")
    H.rig({ { 1 } })
    t.ok(K.cast("animal_friendship", { target = "wolf" }))
    t.ok(H.view("wolf").conditions.charmed, "a 1 on the save fails (1 + WIS +1 < 14)")
end)

H.test("Bane: each target that fails subtracts 1d4 from its attacks; four targets are refused", function()
    K.start({ spells = { "bane" }, foes = { K.foe("a", 2, 1), K.foe("b", 2, 3), K.foe("c", 3, 3), K.foe("d", 4, 3) } })
    H.rig({ { 1 }, { 1 }, { 20 } })
    t.ok(K.cast("bane", { targets = { "a", "b", "c" } }))
    t.ok(H.view("a").conditions.baned and H.view("b").conditions.baned, "a and b fail")
    t.eq(H.view("c").conditions.baned, nil, "c succeeds on 20")
    H.activate("a")
    H.rig({ { 1 }, { 3 } })
    local _, events = rules.apply("a", { kind = "attack", weapon = "scimitar", target = "caster" })
    t.eq(H.named(events, "attack_roll")[1].bane, 3, "1d4 rolled 3, subtracted")
    K.next_turn()
    t.eq(select(2, K.cast("bane", { targets = { "a", "b", "c", "d" } })), "too_many_targets")
end)

H.test("Bless: an ally gets Bless and Concentration; a foe is refused", function()
    K.start({ spells = { "bless" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("bless", { targets = { "foe" } })), "not_an_ally")
    t.ok(K.cast("bless", { targets = { "ally" } }))
    t.ok(H.view("ally").conditions.blessed, "Bless on the ally")
    t.ok(H.view("caster").conditions.concentrating, "Concentration on the caster")
end)

H.test("Burning Hands: the cone catches the creatures in it; a success halves the 3d6", function()
    K.start({ spells = { "burning_hands" }, foes = { K.foe("a", 2, 1), K.foe("b", 4, 1), K.foe("far", 6, 1) } })
    H.rig({ { 2, 3, 4 }, { 20 }, { 1 } })
    t.ok(K.cast("burning_hands", { toward = { col = 3, row = 1 } }))
    t.eq(H.view("a").health.hp, 11 - 4, "a saves (21): half of 9")
    t.eq(H.view("b").health.hp, 11 - 9, "b fails (2): 9")
    t.eq(H.view("far").health.hp, 11, "outside the 15-ft cone")
end)

H.test("Burning Hands: a slot above 1st adds 1d6 for each level; one roll covers the cone", function()
    K.start({ spells = { "burning_hands" }, foes = { K.foe("a", 2, 1) } })
    H.rig({ { 1, 1, 1, 1 }, { 1 } })
    t.ok(K.cast("burning_hands", { toward = { col = 3, row = 1 }, level = 2 }))
    t.eq(H.view("a").health.hp, 11 - 4, "4d6 rolled once, failed save")
    t.eq(H.left(), 0)
end)

H.test("Charm Person: a Humanoid that fails is Charmed; a Beast is refused", function()
    K.start({ spells = { "charm_person" }, foes = { K.foe("bandit", 6, 1), K.foe("wolf", 6, 3, "wolf") } })
    t.eq(select(2, K.cast("charm_person", { target = "wolf" })), "wrong_creature_type")
    H.rig({ { 1 } })
    t.ok(K.cast("charm_person", { target = "bandit" }))
    t.ok(H.view("bandit").conditions.charmed, "a 1 fails the WIS save")
end)

H.test("Chromatic Orb: 3d8 at 90 ft (the core's attack path); 95 ft is out of range", function()
    K.start({ spells = { "chromatic_orb" }, foes = { K.foe("far", 20, 1), K.foe("foe", 19, 1) } })
    t.eq(select(2, K.cast("chromatic_orb", { target = "far", damage_type = "cold" })), "out_of_range")
    H.rig({ { 15 }, { 2, 3, 4 } })
    t.ok(K.cast("chromatic_orb", { target = "foe", damage_type = "cold" }))
    t.eq(H.view("foe").health.hp, 11 - 9)
end)

H.test("Color Spray: a Cone creature that fails the CON save is Blinded to the end of the caster's next turn", function()
    K.start({ spells = { "color_spray" }, foes = { K.foe("a", 2, 1), K.foe("b", 3, 1), K.foe("far", 7, 1) } })
    H.rig({ { 1 }, { 20 } })
    t.ok(K.cast("color_spray", { toward = { col = 3, row = 1 } }))
    t.ok(H.view("a").conditions.blinded, "a fails (2 < 14)")
    t.eq(H.view("b").conditions.blinded, nil, "b saves (21)")
    t.eq(H.view("far").conditions.blinded, nil, "outside the cone")
    K.next_turn()
    t.ok(H.view("a").conditions.blinded, "still blinded during the caster's next turn")
    rules.end_turn("caster")
    t.eq(H.view("a").conditions.blinded, nil, "ends at the end of that turn")
    t.eq(H.view("caster").res.slots[1], 3, "a 1st-level slot is spent")
end)

H.test("Command: a failed WIS save sets the word the target follows; an unknown word is refused", function()
    K.start({ spells = { "command" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("command", { target = "foe", command = "halt" }))
    t.eq(H.view("foe").conditions.commanded.instances[1].word, "halt")
    K.next_turn()
    t.eq(select(2, K.cast("command", { target = "foe", command = "dance" })), "no_command")
end)

H.test("Cure Wounds: 2d8 plus the modifier to an ally in touch; a 2nd-level slot adds 2d8", function()
    K.start({ spells = { "cure_wounds" }, allies = { { id = "ally", col = 2, row = 1 } },
        foes = { K.foe("foe", 6, 1) } })
    H.patch("ally", "health", { hp = 1 })
    H.rig({ { 4, 5 } })
    t.ok(K.cast("cure_wounds", { target = "ally" }))
    t.eq(H.view("ally").health.hp, 1 + 9 + 3)
    K.next_turn()
    H.patch("ally", "health", { hp = 1 })
    H.rig({ { 1, 1, 1, 1 } })
    t.ok(K.cast("cure_wounds", { target = "ally", level = 2 }))
    t.eq(H.view("ally").health.hp, 1 + 4 + 3)
end)

H.test("Cure Wounds: touch range only; a foe is not an ally", function()
    K.start({ spells = { "cure_wounds" }, allies = { { id = "ally", col = 3, row = 1 } },
        foes = { K.foe("foe", 2, 1) } })
    t.eq(select(2, K.cast("cure_wounds", { target = "ally" })), "out_of_range")
    t.eq(select(2, K.cast("cure_wounds", { target = "foe" })), "not_an_ally")
end)

H.test("Dissonant Whispers: a failed WIS save takes 3d6 Psychic; 65 ft is out of range", function()
    K.start({ spells = { "dissonant_whispers" }, foes = { K.foe("foe", 6, 1), K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("dissonant_whispers", { target = "far" })), "out_of_range")
    H.rig({ { 2, 3, 4 }, { 1 } })
    t.ok(K.cast("dissonant_whispers", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 11 - 9)
end)

H.test("Divine Favor: weapon attacks deal an extra 1d4 Radiant", function()
    if K.pending(K.custom("divine_favor") and K.status_hooks(), "Divine Favor: R2 and R3") then return end
end)

H.test("Divine Smite: a Bonus Action after a melee hit deals 2d8 Radiant", function()
    if K.pending(false, "Divine Smite: a rider after a weapon hit (requests-level1_a_l.md)") then return end
end)

H.test("Ensnaring Strike: a Bonus Action after a weapon hit restrains the target", function()
    if K.pending(false, "Ensnaring Strike: a rider after a weapon hit (requests-level1_a_l.md)") then return end
end)

H.test("Entangle: a 20-ft square; each creature (not you) makes a STR save or is Restrained", function()
    if K.pending(false, "Entangle: a cube centred on a point (area.lua aims cubes; requests-level1_a_l.md)") then
        return
    end
end)

H.test("Expeditious Retreat: a Bonus Action Dash each turn while Concentrating", function()
    if K.pending(false, "Expeditious Retreat: a bonus Dash grant (requests-level1_a_l.md)") then return end
end)

H.test("Faerie Fire: the cube of outlined creatures; attacks on them have Advantage", function()
    if K.pending(false, "Faerie Fire: a cube centred on a point (requests-level1_a_l.md)") then return end
end)

H.test("False Life: 2d4 + 4 Temporary Hit Points; 5 more for each slot level above 1", function()
    if K.pending(K.custom("false_life"), "False Life: Temporary Hit Points through a spell def (R3)") then return end
end)

H.test("Feather Fall: a Reaction slows falling creatures to 60 ft a round", function()
    if K.pending(false, "Feather Fall: a Reaction spell (requests-level1_a_l.md)") then return end
end)

H.test("Fog Cloud: a 20-ft Heavily Obscured Sphere 120 ft away; 125 ft is out of range", function()
    K.start({ spells = { "fog_cloud" }, foes = { K.foe("foe", 6, 3) } })
    t.eq(select(2, K.cast("fog_cloud", { point = { col = 26, row = 1 } })), "out_of_range")
    t.ok(K.cast("fog_cloud", { point = { col = 25, row = 1 } }))
    local fog = H.view("caster").conditions.fog_cloud.instances[1]
    t.eq({ fog.radius, fog.heavily_obscured }, { 20, true })
end)

H.test("Fog Cloud: a new Concentration spell ends the fog", function()
    K.start({ spells = { "fog_cloud", "bless" }, foes = { K.foe("foe", 6, 3) } })
    t.ok(K.cast("fog_cloud", { point = { col = 12, row = 1 } }))
    K.next_turn()
    t.ok(K.cast("bless", { targets = { "caster" } }))
    t.eq(H.view("caster").conditions.fog_cloud, nil, "Concentration moved to Bless")
end)

H.test("Grease: a 10-ft square; each creature makes a DEX save or falls Prone", function()
    if K.pending(false, "Grease: a cube centred on a point (requests-level1_a_l.md)") then return end
end)

H.test("Guiding Bolt: a ranged spell attack for 4d6 Radiant and the mark; 125 ft is out of range", function()
    K.start({ spells = { "guiding_bolt" }, foes = { K.foe("foe", 6, 1), K.foe("far", 26, 1) } })
    t.eq(select(2, K.cast("guiding_bolt", { target = "far" })), "out_of_range")
    H.rig({ { 15 }, { 1, 2, 3, 4 } })
    t.ok(K.cast("guiding_bolt", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 1)
    t.ok(H.view("foe").conditions.guided, "the next attack against it has Advantage")
end)

H.test("Guiding Bolt: the next attack against the target has Advantage", function()
    if K.pending(K.status_hooks(), "Guiding Bolt: hooks carried by statuses (R2)") then return end
end)

H.test("Healing Word: 2d4 plus the modifier as a Bonus Action; 65 ft is out of range", function()
    K.start({ spells = { "healing_word" }, allies = { { id = "ally", col = 6, row = 1 },
        { id = "far", col = 14, row = 1 } }, foes = { K.foe("foe", 2, 3) } })
    H.patch("ally", "health", { hp = 1 })
    t.eq(select(2, K.cast("healing_word", { target = "far" })), "out_of_range")
    H.rig({ { 3, 4 } })
    t.ok(K.cast("healing_word", { target = "ally" }))
    t.eq(H.view("ally").health.hp, 1 + 7 + 3)
    t.eq(select(2, K.cast("healing_word", { target = "ally" })), "no_bonus_action")
end)

H.test("Hellish Rebuke: a Reaction, so it is refused as a Magic action", function()
    K.start({ spells = { "hellish_rebuke" }, foes = { K.foe("foe", 2, 1) } })
    t.eq(select(2, K.cast("hellish_rebuke", { target = "foe" })), "reaction_spell")
end)

H.test("Hellish Rebuke: 2d10 Fire to the attacker on a failed DEX save; half on a success", function()
    if K.pending(K.custom("hellish_rebuke"), "Hellish Rebuke: cast as a Reaction (requests-level1_a_l.md)") then
        return
    end
end)

H.test("Heroism: an ally gets Heroism on Concentration; a foe is refused", function()
    K.start({ spells = { "heroism" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("heroism", { target = "foe" })), "not_an_ally")
    t.ok(K.cast("heroism", { target = "ally" }))
    t.ok(H.view("ally").conditions.heroism, "Heroism on the ally")
end)

H.test("Heroism: Temporary Hit Points at the start of each turn; Frightened immunity", function()
    if K.pending(K.status_hooks(), "Heroism: hooks carried by statuses (R2)") then return end
end)

H.test("Hex: the caster's hits deal 1d6 Necrotic; the chosen ability has Disadvantage", function()
    if K.pending(K.custom("hex"), "Hex: the curse through a spell def (R3) and status hooks (R2)") then return end
end)

H.test("Hideous Laughter: a failed WIS save is Incapacitated and Prone", function()
    K.start({ spells = { "hideous_laughter" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("hideous_laughter", { target = "a" }))
    t.ok(H.view("a").conditions.incapacitated and H.view("a").conditions.prone, "a fails")
    t.eq(H.view("a").health.hp, 11)
end)

H.test("Hideous Laughter: the target repeats the save at the end of its turn; a success ends the Incapacitated", function()
    K.start({ spells = { "hideous_laughter" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 1 } })
    t.ok(K.cast("hideous_laughter", { target = "a" }))
    H.activate("a")
    H.rig({ { 20 } })
    rules.end_turn("a")
    t.eq(H.view("a").conditions.incapacitated, nil, "the repeat save succeeds")
end)

H.test("Hunter's Mark: 1d6 Force extra on the caster's hits; 95 ft is out of range", function()
    K.start({ level = 1, spells = { "hunters_mark", "fire_bolt" }, foes = { K.foe("foe", 6, 1), K.foe("far", 20, 1) } })
    t.eq(select(2, K.cast("hunters_mark", { target = "far" })), "out_of_range")
    t.ok(K.cast("hunters_mark", { target = "foe" }))
    t.ok(H.view("foe").conditions.hunters_mark, "the mark is on the foe")
    H.rig({ { 15 }, { 4 }, { 3 } })
    t.ok(K.cast("fire_bolt", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 11 - 4 - 3)
end)

H.test("Ice Knife: a ranged spell attack; the 2d6 Cold burst waits on the core (R3)", function()
    if K.pending(K.custom("ice_knife"), "Ice Knife: the 5-ft burst through a spell def (R3)") then return end
end)

H.test("Ice Knife: 60 ft is the range", function()
    K.start({ spells = { "ice_knife" }, foes = { K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("ice_knife", { target = "far" })), "out_of_range")
end)

H.test("Inflict Wounds: 2d10 Necrotic on a failed CON save; a success takes half", function()
    K.start({ spells = { "inflict_wounds" }, allies = {}, foes = { K.foe("a", 2, 1), K.foe("b", 2, 2) } })
    H.rig({ { 4, 5 }, { 1 } })
    t.ok(K.cast("inflict_wounds", { target = "a" }))
    t.eq(H.view("a").health.hp, 11 - 9)
    K.next_turn()
    H.rig({ { 4, 5 }, { 20 } })
    t.ok(K.cast("inflict_wounds", { target = "b" }))
    t.eq(H.view("b").health.hp, 11 - 4, "half of 9 on a success")
end)

H.test("Jump: a Bonus Action movement grant; waits on the core's movement grant", function()
    if K.pending(K.custom("jump"), "Jump: a movement grant (requests-level1_a_l.md)") then return end
end)

H.test("Longstrider: an ally gets Longstrider on Speed; a foe is refused", function()
    K.start({ spells = { "longstrider" }, allies = { { id = "ally", col = 2, row = 1 } }, foes = { K.foe("foe", 6, 1) } })
    t.eq(select(2, K.cast("longstrider", { target = "foe" })), "not_an_ally")
    t.ok(K.cast("longstrider", { target = "ally" }))
    t.ok(H.view("ally").conditions.longstrider, "the status is on the ally")
end)

H.test("Longstrider: Speed +10 feet while it lasts", function()
    if K.pending(K.status_hooks(), "Longstrider: speed through status hooks (R2)") then return end
end)

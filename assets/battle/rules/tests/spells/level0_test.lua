-- Cantrips (data/spells/level0.lua, effects rules/spells/level0.lua). Caster: spell attack +6,
-- DC 14, modifier +3, character level 5 unless a test says otherwise (two dice per cantrip).
-- Foes are Bandits (AC 12, 11 HP, DEX +1, CON +1, WIS +0) unless named.
local H = require("rules.tests.helper")
local K = require("rules.tests.spells.kit")

t.grid({ cols = 30, rows = 10 })

-- Whether the core dispatches a status's `apply` as a feature action: rules/features/init.lua
-- M.apply reads Stats.features only, so a status's offers and apply wait on requests-F.md R2.
local function status_actions()
    local features = require("rules.features")
    if not features.get("level0_probe") then
        features.define("level0_probe", { apply = function() return true end })
    end
    local view = { id = "level0_probe", stats = { features = {} }, conditions = { level0_probe = { instances = { {} } } } }
    return features.apply({}, view, { kind = "feature", feature = "level0_probe" }) == true
end

H.test("level0 data: every cantrip has its fields and something that resolves it", function()
    t.eq(K.check_slice("level0", {}), {})
end)

H.test("Acid Splash: each creature in the 5-ft Sphere makes a DEX save or takes 2d6 Acid", function()
    K.start({ spells = { "acid_splash" }, foes = { K.foe("a", 6, 1), K.foe("b", 7, 1) } })
    H.rig({ { 3, 4 }, { 5 }, { 18 } })
    local ok, events = K.cast("acid_splash", { point = { col = 6, row = 1 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "saving_throw"), 2)
    t.eq(H.view("a").health.hp, 11 - 7, "a failed (6 < 14)")
    t.eq(H.view("b").health.hp, 11, "b saved (19): no damage, the spell has no half")
    t.eq(H.view("caster").res.slots[1], 4, "a cantrip spends no slot")
end)

H.test("Acid Splash: the point must be within 60 ft; nothing is spent", function()
    K.start({ spells = { "acid_splash" }, foes = { K.foe("a", 14, 1) } })
    local ok, reason = K.cast("acid_splash", { point = { col = 14, row = 1 } })
    t.eq(ok, false)
    t.eq(reason, "out_of_range")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Chill Touch: a melee spell attack for 2d10 Necrotic; the target is marked", function()
    K.start({ spells = { "chill_touch" }, foes = { K.foe("foe", 2, 1) } })
    H.rig({ { 15 }, { 4, 6 } })
    local ok, events = K.cast("chill_touch", { target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "attack_roll")[1].total, 15 + 6)
    t.eq(H.view("foe").health.hp, 1)
    t.ok(H.view("foe").conditions.chill_touch, "no healing until the end of the caster's next turn")
end)

H.test("Chill Touch: Touch range, a foe 10 ft away is out of reach", function()
    K.start({ spells = { "chill_touch" }, foes = { K.foe("foe", 3, 1) } })
    t.eq(select(2, K.cast("chill_touch", { target = "foe" })), "out_of_range")
end)

H.test("Eldritch Blast: one beam of 1d10 Force at level 1", function()
    K.start({ spells = { "eldritch_blast" }, level = 1, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 15 }, { 7 } })
    t.ok(K.cast("eldritch_blast", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 4)
end)

H.test("Eldritch Blast: two beams at level 5, each its own attack roll, at two targets", function()
    if K.pending(K.custom("eldritch_blast"), "Eldritch Blast beams: rules/spells.lua custom effects (R3)") then
        return
    end
    K.start({ spells = { "eldritch_blast" }, foes = { K.foe("a", 6, 1), K.foe("b", 6, 3) } })
    t.eq(select(2, K.cast("eldritch_blast", { targets = { "a", "b", "a" } })), "too_many_targets")
    H.rig({ { 15 }, { 3 }, { 2 } })
    local ok, events = K.cast("eldritch_blast", { targets = { "a", "b" } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "attack_roll"), 2)
    t.eq(H.view("a").health.hp, 8)
    t.eq(H.view("b").health.hp, 11, "a 2 misses (8 < 12)")
end)

H.test("Fire Bolt: 120 ft range; 125 ft is refused", function()
    K.start({ spells = { "fire_bolt" }, foes = { K.foe("near", 25, 1), K.foe("far", 26, 3) } })
    t.eq(select(2, K.cast("fire_bolt", { target = "far" })), "out_of_range")
    H.rig({ { 10 }, { 1, 2 } })
    t.ok(K.cast("fire_bolt", { target = "near" }))
    t.eq(H.view("near").health.hp, 8)
end)

H.test("Poison Spray: 2d12 Poison at level 5, a ranged spell attack within 30 ft", function()
    K.start({ spells = { "poison_spray" }, foes = { K.foe("foe", 7, 1), K.foe("far", 8, 3) } })
    H.rig({ { 12 }, { 2, 3 } })
    t.ok(K.cast("poison_spray", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 6)
    t.eq(select(2, K.cast("poison_spray", { target = "far" })), "no_action", "one action")
end)

H.test("Poison Spray: 35 ft is out of range", function()
    K.start({ spells = { "poison_spray" }, foes = { K.foe("far", 8, 1) } })
    t.eq(select(2, K.cast("poison_spray", { target = "far" })), "out_of_range")
end)

H.test("Ray of Frost: 2d8 Cold and Speed -10 ft until the start of the caster's next turn", function()
    K.start({ spells = { "ray_of_frost" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 14 }, { 2, 2 } })
    t.ok(K.cast("ray_of_frost", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 7)
    t.eq(H.view("foe").conditions.chilled.instances[1].feet, 10)
    K.next_turn()
    t.eq(H.view("foe").conditions.chilled, nil, "ends at the start of the caster's next turn")
end)

H.test("Ray of Frost: 60 ft range; 65 ft is refused", function()
    K.start({ spells = { "ray_of_frost" }, foes = { K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("ray_of_frost", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Sacred Flame: DEX save or 2d8 Radiant; no half on a success", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 4, 4 }, { 3 } })
    t.ok(K.cast("sacred_flame", { target = "a" }))
    t.eq(H.view("a").health.hp, 3)
    K.next_turn()
    H.rig({ { 4, 4 }, { 13 } })
    t.ok(K.cast("sacred_flame", { target = "a" }))
    t.eq(H.view("a").health.hp, 3, "14 saves: no damage")
end)

H.test("Sacred Flame: 60 ft range; 65 ft is refused", function()
    K.start({ spells = { "sacred_flame" }, foes = { K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("sacred_flame", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Shocking Grasp: a melee spell attack for 2d8 Lightning; Touch range", function()
    K.start({ spells = { "shocking_grasp" }, foes = { K.foe("foe", 2, 1), K.foe("far", 4, 1) } })
    t.eq(select(2, K.cast("shocking_grasp", { target = "far" })), "out_of_range")
    H.rig({ { 9 }, { 3, 5 } })
    t.ok(K.cast("shocking_grasp", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 3)
end)

H.test("Sorcerous Burst: the chosen type; an 8 adds a d8, at most the modifier (+3) of them", function()
    if K.pending(K.custom("sorcerous_burst"), "Sorcerous Burst: rules/spells.lua custom effects (R3)") then return end
    K.start({ spells = { "sorcerous_burst" }, foes = { K.foe("ogre", 8, 1, "ogre") } })
    H.rig({ { 15 }, { 8, 3 }, { 8 }, { 8 }, { 2 } })
    local ok, events = K.cast("sorcerous_burst", { target = "ogre", damage_type = "cold" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "damage")[1].parts[1].type, "cold")
    t.eq(H.view("ogre").health.hp, 68 - 29)
    K.next_turn()
    H.patch("ogre", "health", { hp = 68 })
    H.rig({ { 15 }, { 8, 8 }, { 8 }, { 8 }, { 8 } })
    local _, again = K.cast("sorcerous_burst", { target = "ogre", damage_type = "thunder" })
    t.eq(H.named(again, "damage")[1].total, 40, "three extra dice, no fourth")
    t.eq(H.left(), 0)
end)

H.test("Sorcerous Burst: a type off its list is refused", function()
    K.start({ spells = { "sorcerous_burst" }, foes = { K.foe("foe", 8, 1) } })
    t.eq(select(2, K.cast("sorcerous_burst", { target = "foe", damage_type = "radiant" })), "no_damage_type")
end)

H.test("Starry Wisp: 2d8 Radiant; the mark lasts to the end of the caster's next turn", function()
    K.start({ spells = { "starry_wisp" }, foes = { K.foe("foe", 6, 1) } })
    H.rig({ { 16 }, { 1, 1 } })
    t.ok(K.cast("starry_wisp", { target = "foe" }))
    t.eq(H.view("foe").health.hp, 9)
    t.ok(H.view("foe").conditions.starry_wisp)
    local rules = require("rules")
    K.next_turn()
    t.ok(H.view("foe").conditions.starry_wisp, "still there during the caster's next turn")
    rules.end_turn("caster")
    t.eq(H.view("foe").conditions.starry_wisp, nil)
end)

H.test("Starry Wisp: 60 ft range; 65 ft is refused", function()
    K.start({ spells = { "starry_wisp" }, foes = { K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("starry_wisp", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("True Strike: the dagger with Intelligence (+6), 1d4+3 plus 1d6 Radiant at level 5", function()
    if K.pending(K.custom("true_strike"), "True Strike: rules/spells.lua custom effects (R3)") then return end
    K.start({ spells = { "true_strike" }, foes = { K.foe("foe", 2, 1) } })
    H.rig({ { 10 }, { 2 }, { 4 } })
    local ok, events = K.cast("true_strike", { weapon = "dagger", target = "foe", damage_type = "radiant" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "attack_roll")[1].bonus, 6)
    local parts = H.named(events, "damage")[1].parts
    t.eq({ parts[1].type, parts[1].total, parts[2].type, parts[2].total }, { "radiant", 5, "radiant", 4 })
end)

H.test("True Strike: needs a weapon the caster carries", function()
    if K.pending(K.custom("true_strike"), "True Strike: rules/spells.lua custom effects (R3)") then return end
    K.start({ spells = { "true_strike" }, foes = { K.foe("foe", 2, 1) } })
    t.eq(select(2, K.cast("true_strike", { weapon = "longsword", target = "foe" })), "no_weapon")
end)

H.test("Vicious Mockery: WIS save or 2d6 Psychic; a success takes nothing", function()
    K.start({ spells = { "vicious_mockery" }, foes = { K.foe("a", 6, 1) } })
    H.rig({ { 2, 3 }, { 14 } })
    t.ok(K.cast("vicious_mockery", { target = "a" }))
    t.eq(H.view("a").health.hp, 11)
    t.eq(H.view("a").conditions.mocked, nil)
    K.next_turn()
    H.rig({ { 2, 3 }, { 5 } })
    t.ok(K.cast("vicious_mockery", { target = "a" }))
    t.eq(H.view("a").health.hp, 6)
    t.ok(H.view("a").conditions.mocked)
end)

H.test("Vicious Mockery: 60 ft range; 65 ft is refused", function()
    K.start({ spells = { "vicious_mockery" }, foes = { K.foe("far", 14, 1) } })
    t.eq(select(2, K.cast("vicious_mockery", { target = "far" })), "out_of_range")
    t.eq(H.view("caster").res.action, 1)
end)

H.test("Vicious Mockery: Disadvantage on the target's next attack roll only", function()
    if K.pending(K.status_hooks(), "Vicious Mockery: hooks carried by statuses (R2)") then return end
    K.start({ spells = { "vicious_mockery" }, foes = { K.foe("a", 2, 1) } })
    H.rig({ { 2, 3 }, { 5 } })
    t.ok(K.cast("vicious_mockery", { target = "a" }))
    H.activate("a")
    local rules = require("rules")
    H.rig({ { 18, 3 } })
    local _, events = rules.apply("a", { kind = "attack", weapon = "scimitar", target = "caster" })
    t.eq(H.named(events, "attack_roll")[1].roll_mode, "disadvantage")
    t.eq(H.view("a").conditions.mocked, nil, "spent")
end)

H.test("Spare the Dying: 30 ft at level 5, 15 ft at level 1", function()
    K.start({ spells = { "spare_the_dying" }, allies = { { id = "ally", col = 7, row = 1 } },
        foes = { K.foe("foe", 20, 8) } })
    H.patch("ally", "health", { hp = 0 })
    H.give("ally", "unconscious")
    t.ok(K.cast("spare_the_dying", { target = "ally" }))
    t.ok(H.view("ally").death.stable)
    K.start({ spells = { "spare_the_dying" }, level = 1, allies = { { id = "ally", col = 5, row = 1 } },
        foes = { K.foe("foe", 20, 8) } })
    H.patch("ally", "health", { hp = 0 })
    H.give("ally", "unconscious")
    t.eq(select(2, K.cast("spare_the_dying", { target = "ally" })), "out_of_range")
end)

H.test("Produce Flame: a Bonus Action lights the flame; casting it again replaces it", function()
    if K.pending(K.custom("produce_flame"), "Produce Flame: rules/spells.lua custom effects (R3)") then return end
    K.start({ spells = { "produce_flame" }, foes = { K.foe("foe", 6, 1) } })
    t.ok(K.cast("produce_flame"))
    t.eq(H.view("caster").res.bonus_action, 0)
    t.eq(H.view("caster").res.action, 1, "the hurl is a later Magic action")
    t.eq(#H.view("caster").conditions.produce_flame.instances, 1)
end)

H.test("Produce Flame: the hurl is a ranged spell attack within 60 ft for 2d8 Fire", function()
    if K.pending(status_actions(), "Produce Flame hurl: a status's offers and apply are not dispatched (R2)") then
        return
    end
    K.start({ spells = { "produce_flame" }, foes = { K.foe("foe", 6, 1), K.foe("far", 14, 1) } })
    t.ok(K.cast("produce_flame"))
    local rules = require("rules")
    local refused = select(2, rules.apply("caster", { kind = "feature", feature = "produce_flame", target = "far" }))
    t.eq(refused, "out_of_range")
    H.rig({ { 15 }, { 3, 3 } })
    t.ok(rules.apply("caster", { kind = "feature", feature = "produce_flame", target = "foe" }))
    t.eq(H.view("foe").health.hp, 5)
end)

H.test("Guidance: an ally's check with the chosen skill gains 1d4, on Concentration", function()
    local saves = require("rules.saves")
    K.start({ spells = { "guidance" }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.ok(K.cast("guidance", { target = "ally", skill = "acrobatics" }))
    t.ok(H.view("caster").conditions.concentrating ~= nil, "Concentration")
    H.rig({ { 8 }, { 2 } })
    local check = saves.check(H.ctx(), H.view("ally"), "dex", "acrobatics", 10)
    t.eq(check.guidance, 2)
end)

H.test("Guidance: Touch range; another skill gets no die", function()
    local saves = require("rules.saves")
    K.start({ spells = { "guidance" },
        allies = { { id = "far", col = 4, row = 1 }, { id = "ally", col = 2, row = 1 } } })
    t.eq(select(2, K.cast("guidance", { target = "far", skill = "acrobatics" })), "out_of_range")
    t.ok(K.cast("guidance", { target = "ally", skill = "acrobatics" }))
    H.rig({ { 8 } })
    t.eq(saves.check(H.ctx(), H.view("ally"), "dex", "stealth", 10).guidance, nil)
end)

H.test("Resistance: damage of the chosen type is reduced by 1d4", function()
    local damage = require("rules.damage")
    K.start({ spells = { "resistance" }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.ok(K.cast("resistance", { target = "ally", damage_type = "fire" }))
    H.rig({ { 3 } })
    t.eq(damage.apply(H.ctx(), H.view("ally"), { { type = "fire", total = 8 } }, {}).total, 5)
end)

H.test("Resistance: a damage type is required; another type is not reduced", function()
    local damage = require("rules.damage")
    K.start({ spells = { "resistance" }, allies = { { id = "ally", col = 2, row = 1 } } })
    t.eq(select(2, K.cast("resistance", { target = "ally" })), "no_damage_type")
    t.ok(K.cast("resistance", { target = "ally", damage_type = "fire" }))
    t.eq(damage.apply(H.ctx(), H.view("ally"), { { type = "cold", total = 8 } }, {}).total, 8)
end)

H.test("Shillelagh: a Bonus Action; the Quarterstaff hits with +6 and 1d10 + 3 at level 5", function()
    local spells = require("rules.spells")
    K.start({ spells = { "shillelagh" } })
    t.ok(K.cast("shillelagh"))
    t.eq(H.view("caster").res.bonus_action, 0)
    local entry = spells.empowered(H.view("caster"), { weapon = "quarterstaff", to_hit = 2,
        damage = { { dice = { 1, 6 }, bonus = 0, type = "bludgeoning" } } })
    t.eq({ entry.to_hit, entry.damage[1].dice, entry.damage[1].bonus }, { 6, { 1, 10 }, 3 })
end)

H.test("Shillelagh: a Dagger is not changed; at level 1 the die is a d8", function()
    local spells = require("rules.spells")
    K.start({ spells = { "shillelagh" }, level = 1 })
    t.ok(K.cast("shillelagh"))
    local dagger = { weapon = "dagger", to_hit = 2, damage = { { dice = { 1, 4 }, bonus = 0, type = "piercing" } } }
    t.eq(spells.empowered(H.view("caster"), dagger).to_hit, 2)
    local staff = spells.empowered(H.view("caster"), { weapon = "quarterstaff", to_hit = 2,
        damage = { { dice = { 1, 6 }, bonus = 0, type = "bludgeoning" } } })
    t.eq(staff.damage[1].dice, { 1, 8 })
end)

H.test("Shillelagh: a second Bonus Action spell is refused", function()
    K.start({ spells = { "shillelagh" } })
    t.ok(K.cast("shillelagh"))
    t.eq(select(2, K.cast("shillelagh")), "no_bonus_action")
end)

H.test("Cantrip dice scale with the character level: three dice at level 11, four at level 17", function()
    local function dice(count)
        local faces = {}
        for i = 1, count do faces[i] = 2 end
        return faces
    end
    -- Attack cantrips: the attack roll (15 hits the Bandit's AC 12), then the damage dice.
    local attacks = { { "chill_touch", 2 }, { "fire_bolt", 6 }, { "poison_spray", 6 }, { "ray_of_frost", 6 },
        { "shocking_grasp", 2 }, { "starry_wisp", 6 } }
    for _, level in ipairs({ 11, 17 }) do
        local count = level == 11 and 3 or 4
        for _, case in ipairs(attacks) do
            K.start({ spells = { case[1] }, level = level, foes = { K.foe("foe", case[2], 1) } })
            H.rig({ { 15 }, dice(count) })
            local ok, events = K.cast(case[1], { target = "foe" })
            t.ok(ok, case[1] .. ": " .. tostring(events))
            t.eq(H.left(), 0, case[1] .. " rolled " .. count .. " dice at level " .. level)
        end
        -- Save cantrips: the damage dice first, then the Bandit's save (2 fails).
        K.start({ spells = { "acid_splash" }, level = level, foes = { K.foe("foe", 6, 1) } })
        H.rig({ dice(count), { 2 } })
        t.ok(K.cast("acid_splash", { point = { col = 6, row = 1 } }))
        t.eq(H.left(), 0, "acid_splash rolled " .. count .. " dice at level " .. level)
        K.start({ spells = { "sacred_flame" }, level = level, foes = { K.foe("foe", 6, 1) } })
        H.rig({ dice(count), { 2 } })
        t.ok(K.cast("sacred_flame", { target = "foe" }))
        t.eq(H.left(), 0, "sacred_flame rolled " .. count .. " dice at level " .. level)
        K.start({ spells = { "vicious_mockery" }, level = level, foes = { K.foe("foe", 6, 1) } })
        H.rig({ dice(count), { 2 } })
        t.ok(K.cast("vicious_mockery", { target = "foe" }))
        t.eq(H.left(), 0, "vicious_mockery rolled " .. count .. " dice at level " .. level)
    end
end)

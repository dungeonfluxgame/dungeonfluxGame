-- The stat blocks printed inside spells (data/monsters/summons.lua): each is a valid block of a
-- base-level cast, names its spell, and its `summon` scaling gives the SRD 5.2.1 numbers.
local H = require("rules.tests.helper")
local monsters = require("data.monsters")
local summons = require("data.monsters.summons")
local spells = require("data.spells")
local stats = require("rules.stats")

-- The value a `summon` scaling { base, per_level, above } gives at slot level `level`.
local function at_level(scaling, level) return scaling.base + scaling.per_level * (level - scaling.above) end

H.test("summons: every block is in data/monsters, marked `summon`, and names a spell of its level", function()
    local count = 0
    for id, block in pairs(summons) do
        count = count + 1
        t.ok(monsters[id] == block, id .. " is merged into data/monsters")
        t.ok(block.summon ~= nil, id .. " has a summon block")
        local spell = spells[block.summon.spell]
        t.ok(spell ~= nil, id .. ": spell " .. tostring(block.summon.spell))
        t.eq(spell.level, block.summon.level, id .. ": the spell's level")
        t.eq({ block.cr, block.xp }, { "0", 0 }, id .. ": CR None, XP 0")
        if not block.token then t.eq(block.summon.proficiency, "summoner", id) end
    end
    t.eq(count, 11, "4 stat blocks and 7 spell tokens")
end)

H.test("summons: each block loads as Stats, with spell-attack Bonuses and spell save DCs", function()
    for id, block in pairs(summons) do
        if block.token then goto continue end
        local built = stats.monster(id)
        t.eq(built.ref, id)
        local all = { block.attacks }
        for _, form in pairs(block.forms or {}) do all[#all + 1] = form.attacks or {} end
        for _, list in ipairs(all) do
            for _, attack in ipairs(list) do t.eq(attack.to_hit, "spell_attack", id .. " " .. attack.id) end
        end
        for _, form in pairs(block.forms or {}) do
            for _, action in ipairs(form.actions or {}) do
                if action.save then t.eq(action.save.dc, "spell_dc", id .. " " .. action.id) end
            end
        end
        for _, action in ipairs(block.actions or {}) do t.eq(action.save.dc, "spell_dc", id .. " " .. action.id) end
        ::continue::
    end
end)

-- Spell tokens (HOOKS.md "Spell tokens"): no Hit Points; the spell says how the caster commands it.
local TOKENS = {
    spiritual_weapon = { cost = "bonus_action", move = 20 },  -- p. 165: a Bonus Action, up to 20 feet
    arcane_sword = { cost = "bonus_action", move = 30 },      -- p. 110: a Bonus Action, up to 30 feet
    arcane_hand = { cost = "bonus_action", move = 60 },       -- p. 110: a Bonus Action, up to 60 feet
    faithful_hound = { cost = "action", move = 30, strike = false },     -- p. 129: a Magic action, up to 30 feet
    conjure_fey = { cost = "bonus_action", move = 30 },       -- p. 118: a Bonus Action, teleport 30 feet
    mislead = { cost = "action", move = { speed_multiple = 2 }, strike = false }, -- p. 150: a Magic action, twice your Speed
    conjure_elemental = { cost = "none" },                                -- p. 118: the spirit does not move
}

H.test("summons: spell tokens load as Stats, and their spells say how the caster commands them", function()
    local count = 0
    for id, block in pairs(summons) do
        if block.token then
            count = count + 1
            t.eq(block.hp, nil, id .. " has no Hit Points of its own")
            t.eq(stats.monster(id).ref, id)
            local spell = spells[block.summon.spell]
            t.eq(spell.token, TOKENS[block.summon.spell], id .. ": " .. block.summon.spell)
        end
    end
    t.eq(count, 7)
    t.eq(summons.arcane_hand.token, { targetable = true, ac = 20, hp = "caster_max" }, "Arcane Hand: an object")
    for id, block in pairs(summons) do
        if block.token and id ~= "arcane_hand" then t.eq(block.token, {}, id .. " cannot be targeted") end
    end
    t.eq({ summons.arcane_hand.size, summons.elemental_spirit.size }, { "large", "large" })
    t.eq(summons.phantom_hound.senses.truesight, 30)
    t.eq(spells.conjure_fey.on_hit[1].condition, "frightened")
end)

H.test("summons: AC and HP scale with the slot level as printed, and the stored values are the base cast", function()
    local steed, insect, dragon = summons.otherworldly_steed, summons.giant_insect, summons.draconic_spirit
    -- Find Steed (p. 130): AC 10 + level, HP 5 + 10 per level; Fly 60 ft. from a level 4 slot.
    t.eq({ at_level(steed.summon.ac, 2), at_level(steed.summon.hp, 2) }, { steed.ac, steed.hp })
    t.eq({ at_level(steed.summon.ac, 4), at_level(steed.summon.hp, 4) }, { 14, 45 })
    t.eq(steed.summon.fly, { ft = 60, from_level = 4 })
    t.eq(steed.fly, nil, "no Fly Speed at the base level")
    -- Giant Insect (p. 135): AC 11 + level, HP 30 + 10 per level above 4.
    t.eq({ at_level(insect.summon.ac, 4), at_level(insect.summon.hp, 4) }, { insect.ac, insect.hp })
    t.eq({ at_level(insect.summon.ac, 6), at_level(insect.summon.hp, 6) }, { 17, 50 })
    -- Summon Dragon (p. 166): AC 14 + level, HP 50 + 10 per level above 5.
    t.eq({ at_level(dragon.summon.ac, 5), at_level(dragon.summon.hp, 5) }, { dragon.ac, dragon.hp })
    t.eq({ at_level(dragon.summon.ac, 9), at_level(dragon.summon.hp, 9) }, { 23, 90 })
end)

H.test("summons: the multiattacks and damage follow the spell's level", function()
    local insect, dragon = summons.giant_insect, summons.draconic_spirit
    t.eq(insect.summon.multiattack, "half_level")
    t.eq(insect.multiattack.count, 4 // 2)
    t.eq(dragon.multiattack.count, 5 // 2)
    t.eq(dragon.multiattack.with_action, "breath_weapon")
    t.eq(dragon.attacks[1].damage[1], { dice = { 1, 6 }, bonus = 4, type = "piercing", add_level = true })
    t.eq(insect.attacks[1].damage[1].add_level, true)
    t.eq(insect.attacks[1].damage[2], { dice = { 1, 4 }, bonus = 0, type = "poison" }, "1d4 Poison, no level")
    t.eq(dragon.actions[1].damage[1].type, "chosen")
    t.eq(dragon.damage_types, dragon.defenses.resistances, "the breath is a type the spirit resists")
end)

H.test("summons: forms replace a same-id attack (Animated Object sizes, steed kinds) or add one", function()
    local object, steed, insect = summons.animated_object, summons.otherworldly_steed, summons.giant_insect
    t.eq(object.attacks[1].damage[1].dice, { 1, 4 })
    t.eq(object.forms.large.attacks[1].id, object.attacks[1].id)
    t.eq({ object.forms.large.hp, object.forms.huge.hp }, { 20, 40 })
    t.eq(object.forms.huge.attacks[1].damage[1].add_modifier, true)
    t.eq(object.attacks[1].damage[1].add_modifier, nil, "Medium or smaller adds no modifier")
    t.eq(steed.forms.fey.attacks[1].id, steed.attacks[1].id)
    t.eq(steed.forms.fey.attacks[1].damage[1].type, "psychic")
    t.eq(steed.forms.fiend.attacks[1].damage[1].type, "necrotic")
    t.eq(insect.forms.spider.attacks[1].id, "web_bolt")
    t.eq(insect.forms.wasp.fly, 40)
end)

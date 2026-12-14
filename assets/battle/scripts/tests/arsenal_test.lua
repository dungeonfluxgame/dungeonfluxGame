local rules = require("rules")
local state = require("rules.state")
local stats = require("rules.stats")
local weapons = require("data.weapons")
local heroes = require("data.heroes")
local encounter = require("encounter")
local T = {}
t.grid{ cols = 12, rows = 12 }

local function deployed(preset)
    ecs.set_resource("battle.config", { preset = preset })
    rules.begin(encounter.rebuild())
    t.eq(#state.turn().order, 20)
    for _ = 1, 40 do t.ok(rules.end_turn(state.turn().active)) end
    t.eq(#state.turn().order, 25)
    local classes, armed, slots, players, ogre = {}, {}, {}, 0, false
    for _, actor in ipairs(state.all(state.new_ctx())) do
        if actor.info.player then players = players + 1 end
        if actor.info.kind == "ogre" then ogre = actor.info.size == "large" end
        if actor.stats.class then
            classes[actor.stats.class] = true
            if actor.stats.spellcasting then slots[actor.stats.class] = actor.res.slots[1] end
        end
        for _, attack in ipairs(actor.stats.attacks) do
            local id = attack.weapon
            if id then
                local weapon = weapons[id]
                t.ok(weapon, "unknown weapon " .. id)
                armed[id] = true
                if actor.stats.class then
                    t.ok(stats.weapon_proficient(actor.stats.class, id), "missing training for " .. id)
                    if weapon.ammunition then t.ok((actor.res.ammunition[weapon.ammunition] or 0) > 0, id) end
                    if weapon.properties.thrown then t.ok((actor.res.thrown[id] or 0) > 0, id) end
                    t.ok(not (actor.stats.shield and weapon.properties.two_handed), id)
                end
            end
        end
    end
    t.eq(players, 10)
    t.ok(ogre, "the ogre occupies a Large footprint")
    for class in pairs(heroes.classes) do t.ok(classes[class], "missing class " .. class) end
    t.ok(slots.bard and slots.druid, "the reserve casters have actual spell slots")
    return armed
end

function T.warband_adds_bard_and_druid_as_enemy_reinforcements()
    deployed("warband")
end

function T.the_arsenal_equips_every_weapon_with_ammunition_and_class_training()
    local armed = deployed("warband_arsenal")
    for id in pairs(weapons) do t.ok(armed[id], "missing weapon " .. id) end
end

function T.every_issued_weapon_can_be_used_in_a_rules_legal_attack()
    local helper = require("rules.tests.helper")
    ecs.set_resource("battle.config", { preset = "warband_arsenal" })
    local battle = encounter.rebuild()
    local seen = {}
    for _, team in ipairs({ battle.heroes, battle.monsters, battle.reinforcements.enemies }) do
        for _, unit in ipairs(team) do
            -- Bring the opponent into reach. Keep the full supplied kit
            -- and side so shield, ammunition and class rules still apply.
            local hero = { id = "opponent", class = "fighter", level = 1, col = 4, row = 5 }
            local foe = { id = "opponent", kind = "guard", col = 5, row = 5 }
            if team == battle.heroes then
                unit.col, unit.row, hero = 4, 5, unit
            else
                unit.col, unit.row, foe = 5, 5, unit
            end
            rules.begin({ heroes = { hero }, monsters = { foe } })
            helper.activate(unit.id)
            for _, offer in ipairs(rules.legal_actions(unit.id)) do
                if offer.kind == "attack" then seen[offer.weapon or offer.attack] = true end
            end
        end
    end
    for id in pairs(weapons) do t.ok(seen[id], "no legal offer for " .. id) end
end

function T.kits_reject_unknown_untrained_and_shield_incompatible_gear()
    t.fails(function() stats.hero("fighter", nil, 3, { "missing_gear" }) end, "unknown weapon")
    t.fails(function() stats.hero("wizard", nil, 5, { "lance" }) end, "lacks training")
    t.fails(function() stats.hero("paladin", nil, 5, { "greatsword" }) end, "requires two hands")
    local _, kit = stats.hero("fighter", nil, 3, { "whip" })
    local _, original = stats.hero("fighter", nil, 3)
    t.ok(kit.weapons.whip and original.weapons.greatsword and not original.weapons.whip)
end

return T

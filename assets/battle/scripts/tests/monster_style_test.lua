-- Monster archetype play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
t.grid{ cols = 14, rows = 9 }
local T = {}

function T.pack_tactics_wolf_picks_the_flanked_target()
    local wolf = H.unit("w", "enemies", 5, 5, 11, 11, { traits = { pack_tactics = true } })
    local mate = H.unit("w2", "enemies", 3, 4, 11, 11)
    local lone = H.unit("h1", "heroes", 6, 5, 20, 20)
    local flanked = H.unit("h2", "heroes", 4, 4, 20, 20)
    local actions = {
        { kind = "attack", weapon = "bite", target = "h1", damage = 7, damage_type = "piercing" },
        { kind = "attack", weapon = "bite", target = "h2", damage = 7, damage_type = "piercing" },
    }
    t.eq(tactics.choose("w", actions, H.world(wolf, mate, lone, flanked), {}).target, "h2")
end

function T.dragon_breathes_when_two_foes_are_in_range_and_it_has_recharged()
    local dragon = H.unit("d", "enemies", 10, 5, 100, 100)
    local a, b = H.unit("h1", "heroes", 5, 5, 20, 20), H.unit("h2", "heroes", 5, 6, 20, 20)
    local actions = { { kind = "feature", feature = "breath_weapon", point = { col = 5, row = 5 } },
        { kind = "end_turn" } }
    t.eq(tactics.choose("d", actions, H.world(dragon, a, b), {}).feature, "breath_weapon")
end

function T.ranged_kiter_steps_away_with_a_bonus_disengage()
    local archer = H.unit("a", "heroes", 2, 3, 10, 10, { attacks = { { id = "longbow", ranged = true } } })
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = {
        { kind = "attack", weapon = "longbow", target = "g", ranged = true, damage = 5, damage_type = "piercing" },
        { kind = "disengage", bonus_action = true },
        { kind = "move", path = { { col = 1, row = 3 }, { col = 0, row = 3 } } },
    }
    t.eq(tactics.choose("a", actions, H.world(archer, foe), {}).kind, "disengage")
end

local function dragon_turn(heroes, dragon_col)
    K.start{ class = "fighter", level = 5, id = "h1", col = heroes[1][1], row = heroes[1][2],
        allies = heroes[2],
        monsters = { { id = "d", kind = "young_red_dragon", col = dragon_col, row = 4 } } }
    RH.activate("d")
    RH.constant(15)
    local rules = require("rules")
    local pick = tactics.choose("d", rules.legal_actions("d"), tactics.read_world(), {})
    RH.restore()
    return pick
end

local function hero(id, col, row) return { class = "fighter", level = 5, id = id, col = col, row = row } end

function T.seeded_young_dragon_breathes_on_a_clump_of_heroes_rather_than_biting()
    local pick = dragon_turn({ { 4, 4 }, { hero("h2", 4, 5), hero("h3", 5, 4) } }, 9)
    t.eq(pick.kind, "monster_action")
    t.eq(pick.action, "fire_breath")
    t.ok(#pick.foes >= 2, "the breath caught " .. #pick.foes .. " heroes")
    t.eq(#pick.allies, 0)
end

function T.seeded_dragon_does_not_breathe_on_a_lone_hero_standing_beside_its_ally()
    K.start{ class = "fighter", level = 5, id = "h1", col = 5, row = 4,
        monsters = { { id = "d", kind = "young_red_dragon", col = 9, row = 4 }, { id = "g", kind = "goblin", col = 5, row = 5 } } }
    RH.activate("d")
    local pick = tactics.choose("d", require("rules").legal_actions("d"), tactics.read_world(), {})
    RH.restore()
    t.ok(pick.kind ~= "monster_action" or #(pick.allies or {}) == 0, "the dragon breathed on its own goblin")
end

function T.seeded_quasit_scares_the_hero_about_to_hit_it()
    K.start{ class = "fighter", level = 5, id = "h1", col = 4, row = 4,
        allies = { hero("h2", 4, 8) },
        monsters = { { id = "m", kind = "quasit", col = 5, row = 4 } } }
    RH.activate("m")
    RH.constant(15)
    local pick = tactics.choose("m", require("rules").legal_actions("m"), tactics.read_world(), {})
    RH.restore()
    t.eq(pick.action, "scare")
    t.eq(pick.target, "h1")
end

function T.seeded_quasit_does_not_scare_a_hero_already_frightened()
    K.start{ class = "fighter", level = 5, id = "h1", col = 4, row = 4, monsters = { { id = "m", kind = "quasit", col = 5, row = 4 } } }
    RH.give("h1", "frightened", { source = "m" })
    RH.activate("m")
    local pick = tactics.choose("m", require("rules").legal_actions("m"), tactics.read_world(), {})
    RH.restore()
    t.ok(pick.action ~= "scare", "scared a frightened hero")
end

function T.seeded_pirate_uses_panache_on_the_strongest_melee_hero()
    K.start{ class = "fighter", level = 5, id = "h1", col = 4, row = 4,
        allies = { { class = "wizard", level = 5, id = "h2", col = 4, row = 5,
            spellcasting = { ability = "int", attack_bonus = 5, save_dc = 13, slots = { { level = 1, count = 2 } }, spells = {} } } },
        monsters = { { id = "m", kind = "pirate", col = 8, row = 4 } } }
    RH.activate("m")
    RH.constant(15)
    local pick = tactics.choose("m", require("rules").legal_actions("m"), tactics.read_world(), {})
    RH.restore()
    t.eq(pick.action, "enthralling_panache")
    t.eq(pick.target, "h1")
end

function T.seeded_constrictor_snake_constricts_a_hero_it_has_not_grappled()
    K.start{ class = "fighter", level = 5, id = "h1", col = 4, row = 4, monsters = { { id = "m", kind = "giant_constrictor_snake", col = 5, row = 4 } } }
    RH.activate("m")
    RH.constant(15)
    local pick = tactics.choose("m", require("rules").legal_actions("m"), tactics.read_world(), {})
    RH.restore()
    t.eq(pick.attack, "constrict")
end

function T.seeded_constrictor_snake_keeps_squeezing_a_hero_it_already_holds()
    K.start{ class = "fighter", level = 5, id = "h1", col = 4, row = 4, monsters = { { id = "m", kind = "giant_constrictor_snake", col = 5, row = 4 } } }
    RH.give("h1", "grappled", { source = "m" })
    RH.activate("m")
    local pick = tactics.choose("m", require("rules").legal_actions("m"), tactics.read_world(), {})
    RH.restore()
    t.eq(pick.attack, "constrict") -- the bigger damage, with no grapple bonus left to chase
end

local function caster_picks(kind, distance)
    K.start{ class = "fighter", level = 5, id = "h1", col = 2, row = 4,
        monsters = { { id = "m", kind = kind, col = 2 + distance, row = 4 } } }
    RH.activate("m")
    local pick = tactics.choose("m", require("rules").legal_actions("m"), tactics.read_world(), {})
    RH.restore()
    return pick
end

function T.seeded_mage_casts_a_spell_rather_than_swinging_a_weapon()
    local pick = caster_picks("mage", 2)
    t.eq(pick.kind, "cast")
end

function T.seeded_cultist_fanatic_holds_a_hero_rather_than_stabbing_it()
    local pick = caster_picks("cultist_fanatic", 1)
    t.eq(pick.kind, "cast")
    t.eq(pick.spell, "hold_person")
end

function T.seeded_dryad_charms_a_hero_beside_it()
    local pick = caster_picks("dryad", 1)
    t.eq(pick.kind, "cast")
end

local function ghoul_picks(target_class)
    K.start{ class = target_class, level = 5, id = "h1", col = 4, row = 4, monsters = { { id = "m", kind = "ghoul", col = 5, row = 4 } } }
    RH.activate("m")
    local pick = tactics.choose("m", require("rules").legal_actions("m"), tactics.read_world(), {})
    RH.restore()
    return pick
end

function T.seeded_ghoul_claws_a_hero_to_paralyse_it()
    t.eq(ghoul_picks("fighter").attack, "claw")
end

function T.seeded_ghoul_does_not_claw_a_hero_already_paralysed()
    K.start{ class = "fighter", level = 5, id = "h1", col = 4, row = 4, monsters = { { id = "m", kind = "ghoul", col = 5, row = 4 } } }
    RH.give("h1", "paralyzed", { source = "m" })
    RH.activate("m")
    local pick = tactics.choose("m", require("rules").legal_actions("m"), tactics.read_world(), {})
    RH.restore()
    t.eq(pick.kind, "attack")
    t.eq(pick.attack, "bite")
end


function T.seeded_dragon_uses_a_legendary_action_after_a_heros_turn()
    K.start{ class = "fighter", level = 5, id = "hero", col = 4, row = 4,
        monsters = { { id = "d", kind = "adult_red_dragon", col = 7, row = 4 } } }
    RH.activate("hero")
    RH.constant(10)
    local turns = require("turns")
    local used
    for _ = 1, 40 do
        for _, e in ipairs(ecs.get_resource("battle.feed") or {}) do
            if e.name == "legendary_action" then used = e end
        end
        if used then break end
        turns.tick()
    end
    RH.restore()
    t.ok(used ~= nil, "the dragon never used a legendary action")
    t.eq(used.payload.who, "d")
end


return T

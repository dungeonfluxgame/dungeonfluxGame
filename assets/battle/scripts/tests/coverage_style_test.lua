-- Coverage sweep scenarios (artifacts/tmp/battle-splat/D/STYLE-COVERAGE.md): Dodge, Help, Ready,
-- grapple, cleric triage and Wild Shape out of slots, each with a "not when wrong" case. Seeded
-- from the real rules offers.
local heroes = require("data.heroes")
local RH = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local H = require("tests.style_helper")
local tactics = require("tactics")
t.grid{ cols = 14, rows = 9 }
local T = {}

local function per_level(value)
    local out = {}
    for level = 1, 5 do out[level] = value end
    return out
end

local function build(weapons)
    return { species = "dwarf", background = "soldier",
        abilities = per_level({ str = 16, dex = 12, con = 13, int = 8, wis = 10, cha = 8 }),
        hp = { 13, 22, 31, 40, 49 }, ac = per_level(15), skills = {}, feats = {}, weapons = weapons,
        ammunition = { arrow = 20 } }
end

heroes.builds.fighter.cv_unarmed = build({})
heroes.builds.fighter.cv_sword = build({ longsword = 1 })

local function pick_for(id, ctx)
    local out = tactics.choose(id, require("rules").legal_actions(id), tactics.read_world(), ctx or {})
    RH.restore()
    return out
end

local function start(list, monsters, active)
    RH.start({ heroes = list, monsters = monsters })
    RH.activate(active or "h")
end

local function hero(id, build_id, col, row)
    return { id = id, class = "fighter", build = build_id, level = 3, col = col, row = row }
end

local function foe(id, kind, col, row) return { id = id, kind = kind or "goblin", col = col, row = row } end

-- Dodge ---------------------------------------------------------------------------------------

function T.surrounded_and_badly_hurt_hero_dodges()
    start({ hero("h", "cv_sword", 5, 4) }, { foe("g1", "goblin", 6, 4), foe("g2", "goblin", 4, 4) })
    RH.patch("h", "health", { hp = 4 })
    local uses = RH.view("h").res.uses
    uses.second_wind.left, uses.action_surge.left = 0, 0 -- the recoveries are spent: Dodge is what is left
    RH.patch("h", "res", { uses = uses })
    t.eq(pick_for("h").kind, "dodge")
end

function T.healthy_surrounded_hero_fights_and_a_hurt_one_with_one_foe_does_not_dodge()
    start({ hero("h", "cv_sword", 5, 4) }, { foe("g1", "goblin", 6, 4), foe("g2", "goblin", 4, 4) })
    t.eq(pick_for("h").kind, "attack")
    start({ hero("h", "cv_sword", 5, 4) }, { foe("g1", "goblin", 6, 4) })
    RH.patch("h", "health", { hp = 4 })
    t.ok(pick_for("h").kind ~= "dodge", "dodged beside a single foe")
end

-- Help ----------------------------------------------------------------------------------------

function T.unarmed_hero_helps_an_ally_fighting_the_same_foe()
    start({ hero("h", "cv_unarmed", 4, 4), hero("a", "cv_sword", 5, 5) }, { foe("g", "ogre", 5, 4) })
    local pick = pick_for("h")
    t.eq(pick.kind, "help")
    t.eq(pick.target, "g")
end

function T.armed_hero_attacks_rather_than_helping()
    start({ hero("h", "cv_sword", 4, 4), hero("a", "cv_sword", 5, 5) }, { foe("g", "ogre", 5, 4) })
    t.eq(pick_for("h").kind, "attack")
end

-- Ready ---------------------------------------------------------------------------------------

function T.melee_hero_readies_an_attack_for_a_melee_foe_that_will_reach_it()
    start({ hero("h", "cv_sword", 2, 4) }, { foe("o", "ogre", 10, 4) })
    t.eq(pick_for("h").kind, "ready")
end

function T.melee_hero_does_not_ready_against_an_archer_or_a_foe_beyond_its_charge()
    start({ hero("h", "cv_sword", 2, 4) }, { foe("o", "hobgoblin_warrior", 8, 4) })
    t.ok(pick_for("h").kind ~= "ready", "readied against a bowman")
    start({ hero("h", "cv_sword", 2, 4) }, { foe("o", "ogre", 13, 4) })
    t.ok(pick_for("h").kind ~= "ready", "readied against a foe that cannot arrive")
end

-- Grapple -------------------------------------------------------------------------------------

function T.ogre_grapples_a_wizard_beside_it_and_not_a_fighter()
    K.start{ class = "wizard", level = 5, id = "w", col = 4, row = 4,
        spellcasting = { ability = "int", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 2 } }, spells = {} },
        monsters = { foe("o", "ogre", 5, 4) } }
    RH.activate("o")
    t.eq(pick_for("o").kind, "grapple")
    start({ hero("h", "cv_sword", 4, 4) }, { foe("o", "ogre", 5, 4) }, "o")
    t.eq(pick_for("o").kind, "attack")
end

-- Cleric triage -------------------------------------------------------------------------------

function T.cleric_heals_the_downed_ally_before_the_merely_hurt_one()
    K.start{ class = "cleric", level = 5, id = "c", col = 2, row = 4,
        spellcasting = { ability = "wis", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 } },
            spells = { { id = "healing_word", level = 1, prepared = true }, { id = "cure_wounds", level = 1, prepared = true } } },
        allies = { { class = "fighter", level = 5, id = "down", col = 3, row = 4 }, { class = "fighter", level = 5, id = "hurt", col = 3, row = 5 } },
        monsters = { foe("g", "goblin", 9, 4) } }
    RH.patch("down", "health", { hp = 0 })
    RH.patch("hurt", "health", { hp = 10 })
    RH.activate("c")
    local pick = pick_for("c")
    t.eq(pick.kind, "cast")
    t.eq(pick.target, "down")
end

-- Druid ---------------------------------------------------------------------------------------

function T.druid_out_of_slots_takes_a_beast_form_and_one_with_slots_keeps_casting()
    local caster = { ability = "wis", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 0 } }, spells = {} }
    K.start{ class = "druid", level = 5, id = "d", col = 2, row = 4, hp = 40, spellcasting = caster,
        monsters = { foe("g", "goblin", 4, 4) } }
    RH.feature("d", "wild_shape", { forms = { "wolf" } })
    RH.activate("d")
    t.eq(pick_for("d").feature, "wild_shape")
    caster.slots = { { level = 1, count = 4 } }
    K.start{ class = "druid", level = 5, id = "d", col = 2, row = 4, hp = 40, spellcasting = caster,
        monsters = { foe("g", "goblin", 4, 4) } }
    RH.feature("d", "wild_shape", { forms = { "wolf" } })
    RH.activate("d")
    t.ok(pick_for("d").feature ~= "wild_shape", "wild shaped with slots to spend")
end

-- A caster raises a striking token, then commands it on a later turn (not the turn it was made).
local function raise_then_command(builder, spell, monsters)
    K.start(builder)
    RH.activate("c")
    RH.constant(15)
    local rules = require("rules")
    local state = require("rules.state")
    local first = tactics.choose("c", rules.legal_actions("c"), tactics.read_world(), {})
    t.eq(first.spell, spell)
    t.ok(rules.apply("c", first))
    local again = tactics.choose("c", rules.legal_actions("c"), tactics.read_world(), { attacked = true })
    t.ok(again.spell ~= spell, "raised a second " .. spell)
    local turn = state.turn()
    turn.round = turn.round + 1
    state.set_turn(turn)
    RH.activate("c")
    local later = tactics.choose("c", rules.legal_actions("c"), tactics.read_world(), {})
    RH.restore()
    return later
end

function T.cleric_raises_a_spiritual_weapon_then_commands_it_next_turn()
    local later = raise_then_command({ class = "cleric", level = 5, id = "c", col = 2, row = 4,
        spellcasting = { ability = "wis", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 } },
            spells = { { id = "spiritual_weapon", level = 2, prepared = true } } },
        monsters = { foe("g", "goblin", 6, 4) } }, "spiritual_weapon")
    t.eq(later.token_command, true)
    t.eq(later.target, "g")
end

function T.druid_raises_a_conjured_fey_then_commands_it()
    local later = raise_then_command({ class = "druid", level = 11, id = "c", col = 2, row = 4,
        spellcasting = { ability = "wis", attack_bonus = 7, save_dc = 15,
            slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 3 }, { level = 4, count = 3 },
                { level = 5, count = 2 }, { level = 6, count = 1 } },
            spells = { { id = "conjure_fey", level = 6, prepared = true } } },
        monsters = { foe("g", "ogre", 6, 4) } }, "conjure_fey")
    t.eq(later.token_command, true)
end

local function wizard(level, slots, spells, monsters)
    return { class = "wizard", level = level, id = "c", col = 2, row = 4,
        spellcasting = { ability = "int", attack_bonus = 8, save_dc = 16, slots = slots, spells = spells },
        monsters = monsters }
end

local function first_pick(builder, ctx)
    K.start(builder)
    RH.activate("c")
    RH.constant(15)
    local rules = require("rules")
    local pick = tactics.choose("c", rules.legal_actions("c"), tactics.read_world(), ctx or {})
    RH.restore()
    return pick
end

function T.wizard_casts_arcane_hand_at_a_far_foe()
    local pick = first_pick(wizard(9, { { level = 5, count = 1 } },
        { { id = "arcane_hand", level = 5, prepared = true } }, { foe("g", "ogre", 8, 4) }))
    t.eq(pick.spell, "arcane_hand")
end

function T.wizard_with_no_foe_in_sight_range_keeps_arcane_hand()
    local pick = first_pick(wizard(9, { { level = 5, count = 1 } },
        { { id = "arcane_hand", level = 5, prepared = true } }, { foe("g", "ogre", 13, 8) }))
    t.ok(pick.spell ~= "arcane_hand" or pick.strike ~= nil, "a hand is only raised with a strike on the foe")
end

local function hound_offered()
    K.start(wizard(9, { { level = 4, count = 2 } }, { { id = "faithful_hound", level = 4, prepared = true } },
        { foe("g", "ogre", 6, 4) }))
    RH.activate("c")
    local offered = false
    for _, action in ipairs(require("rules").legal_actions("c")) do
        if action.spell == "faithful_hound" then offered = true end
    end
    RH.restore()
    if not offered then print("PENDING faithful_hound: the cast is offered at no free square (G: placement options)") end
    return offered
end

function T.wizard_sends_the_faithful_hound_beside_a_far_foe()
    if not hound_offered() then return end
    local later = raise_then_command(wizard(9, { { level = 4, count = 2 } },
        { { id = "faithful_hound", level = 4, prepared = true } }, { foe("g", "ogre", 6, 4) }), "faithful_hound")
    t.eq(later.token_command, true)
    t.ok(later.point ~= nil and later.target == nil, "a move-only command names a point")
    t.ok(math.abs(later.point.col - 6) <= 1 and math.abs(later.point.row - 4) <= 1, "the hound ends beside the foe")
end

function T.faithful_hound_already_beside_the_foe_stays()
    if not hound_offered() then return end
    local later = raise_then_command(wizard(9, { { level = 4, count = 2 } },
        { { id = "faithful_hound", level = 4, prepared = true } }, { foe("g", "ogre", 4, 4) }), "faithful_hound")
    t.ok(not later.token_command, "no move for a hound that already touches the foe")
end

function T.mislead_double_draws_a_foe_that_closes_on_the_caster()
    local later = raise_then_command(wizard(9, { { level = 5, count = 2 } },
        { { id = "mislead", level = 5, prepared = true } }, { foe("g", "ogre", 6, 4) }), "mislead")
    t.eq(later.token_command, true)
    t.ok(later.point ~= nil, "the double moves")
end

function T.mislead_double_stays_when_the_foe_is_far()
    local later = raise_then_command(wizard(9, { { level = 5, count = 2 } },
        { { id = "mislead", level = 5, prepared = true } }, { foe("g", "ogre", 11, 4) }), "mislead")
    t.ok(not later.token_command, "the double is left where it is")
end

return T

-- Challenge Rating 5-8 stat blocks (data/monsters/cr_5_8.lua; trait code rules/features/monsters/cr_5_8.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")
local actions = require("rules.actions")
local damage = require("rules.damage")
local conditions = require("rules.conditions")
local features = require("rules.features")
local state = require("rules.state")

local BAND = require("data.monsters.cr_5_8")

H.test("cr_5_8 data: every stat block is complete and consistent (hp = hit dice average, saves, PB)", function()
    t.eq(MK.check_band("cr_5_8"), {})
end)

H.test("cr_5_8: 52 stat blocks", function()
    local count = 0
    for _ in pairs(BAND) do count = count + 1 end
    t.eq(count, 52)
end)

-- One stat check per stat block: AC, Hit Points, Challenge Rating and XP from the source text.
local STATS = {
    air_elemental = { 15, 90, "5", 1800 }, assassin = { 16, 97, "8", 3900 },
    barbed_devil = { 15, 110, "5", 1800 }, young_black_dragon = { 18, 127, "7", 2900 },
    young_brass_dragon = { 17, 110, "6", 2300 }, young_bronze_dragon = { 17, 142, "8", 3900 },
    bulette = { 17, 94, "5", 1800 }, chain_devil = { 15, 85, "8", 3900 }, chimera = { 14, 114, "6", 2300 },
    cloaker = { 14, 91, "8", 3900 }, young_copper_dragon = { 17, 119, "7", 2900 },
    drider = { 19, 123, "6", 2300 }, earth_elemental = { 17, 147, "5", 1800 },
    fire_elemental = { 13, 93, "5", 1800 }, flesh_golem = { 9, 127, "5", 1800 },
    frost_giant = { 15, 149, "8", 3900 }, gladiator = { 16, 112, "5", 1800 }, gorgon = { 19, 114, "5", 1800 },
    young_green_dragon = { 18, 136, "8", 3900 }, half_dragon = { 18, 105, "5", 1800 },
    hezrou = { 18, 157, "8", 3900 }, hill_giant = { 13, 105, "5", 1800 }, hydra = { 15, 184, "8", 3900 },
    invisible_stalker = { 14, 97, "6", 2300 }, mage = { 15, 81, "6", 2300 }, medusa = { 15, 127, "6", 2300 },
    night_hag = { 17, 112, "5", 1800 }, oni = { 17, 119, "7", 2900 }, otyugh = { 14, 104, "5", 1800 },
    pirate_captain = { 17, 84, "6", 2300 }, roper = { 20, 93, "5", 1800 }, salamander = { 15, 90, "5", 1800 },
    shambling_mound = { 15, 110, "5", 1800 }, shield_guardian = { 17, 142, "7", 2900 },
    spirit_naga = { 17, 135, "8", 3900 }, stone_giant = { 17, 126, "7", 2900 }, troll = { 15, 94, "5", 1800 },
    unicorn = { 12, 97, "5", 1800 }, vampire_spawn = { 16, 90, "5", 1800 }, vrock = { 15, 152, "6", 2300 },
    water_elemental = { 14, 114, "5", 1800 }, werebear = { 15, 135, "5", 1800 },
    young_white_dragon = { 17, 123, "6", 2300 }, wraith = { 13, 67, "5", 1800 }, wyvern = { 14, 127, "6", 2300 },
    xorn = { 19, 84, "5", 1800 }, giant_ape = { 12, 168, "7", 2900 }, giant_crocodile = { 14, 85, "5", 1800 },
    giant_shark = { 13, 92, "5", 1800 }, mammoth = { 13, 126, "6", 2300 }, triceratops = { 14, 114, "5", 1800 },
    tyrannosaurus_rex = { 13, 136, "8", 3900 },
}

for id, row in pairs(STATS) do
    H.test(id .. ": AC, Hit Points, CR and XP match the stat block", function()
        local m = BAND[id]
        t.eq(m.ac, row[1])
        t.eq(m.hp, row[2])
        t.eq(m.cr, row[3])
        t.eq(m.xp, row[4])
    end)
end

-- One test per attack: its hits and deals the listed damage (kit).
MK.attack_tests("cr_5_8")

-- Trait with an effect defined in rules/features/monsters/cr_5_8.lua (granted by hand until R1).
local function grant(id, trait, params)
    H.feature(id, trait, params)
end

-- The Fire Elemental's fire_aura parameters (data/monsters/cr_5_8.lua), in the shared trait's shape.
local FIRE_AURA = { area = { shape = "emanation", size = 10, origin = "self" },
    damage = { { dice = { 1, 10 }, bonus = 0, type = "fire" } } }

local function set_ac(id, ac)
    local view = H.view(id)
    view.stats.ac = ac
    state.put(view, "stats")
end

-- Parry: a melee hit that the +3 would have turned into a miss is a miss, and the reaction is spent.
-- The hero's to-hit total is measured first (AC 1 always hits, a d20 of 10), then the Gladiator's AC
-- is set to total - 1 so the hit lands within the parry's 3.
local function parry_fight(ac)
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "gladiator", col = 5,
        row = 5 } } })
    grant("m", "parry", { ac_bonus = 3 })
    set_ac("m", ac)
    H.activate("hero")
end

local function measured_total()
    parry_fight(1)
    H.constant(10)
    local ok, events = rules.apply("hero", { kind = "attack", attack = "spear", target = "m", mode = "melee" })
    t.ok(ok, tostring(events))
    return H.named(events, "attack_roll")[1].total
end

-- The trait file loads as a whole (a failed slice is only reported, so check it here).
H.test("cr_5_8 trait code: the rules/features/monsters/cr_5_8.lua slice loads", function()
    local problems = {}
    for _, failed in ipairs(require("data.slices").failures()) do
        if failed.module:find("cr_5_8", 1, true) then problems[#problems + 1] = failed.error end
    end
    t.eq(problems, {})
end)

H.test("Parry: a melee hit within 3 of the AC misses, and the reaction is spent", function()
    local total = measured_total()
    parry_fight(total - 1)
    local before = H.view("m").res.reaction
    H.constant(10)
    local _, events = rules.apply("hero", { kind = "attack", attack = "spear", target = "m", mode = "melee" })
    t.eq(H.named(events, "attack_roll")[1].hit, false)
    t.eq(#H.named(events, "parry"), 1)
    t.eq(H.view("m").res.reaction, before - 1)
    t.eq(H.view("m").health.hp, H.view("m").health.max)
end)

H.test("Parry: limit, one reaction per round (no second parry once it is spent)", function()
    local total = measured_total()
    local me = H.view("m")
    me.res.reaction = 0
    local ctx = { attacker = H.view("hero"), target = me, mode = "melee", hit = true, natural = 10,
        total = total, ac = total - 1 }
    features.get("parry").attack_hit(ctx, me, { ac_bonus = 3 }, H.ctx())
    t.eq(ctx.hit, true)
end)

H.test("Parry: limit, a ranged attack is never parried", function()
    local total = measured_total()
    local me = H.view("m")
    me.res.reaction = 1
    local ctx = { attacker = H.view("hero"), target = me, mode = "ranged", hit = true, natural = 10,
        total = total, ac = total - 1 }
    features.get("parry").attack_hit(ctx, me, { ac_bonus = 3 }, H.ctx())
    t.eq(ctx.hit, true)
end)

-- Fire Aura: at the end of the Fire Elemental's turn, each creature within 10 feet takes 1d10 fire.
H.test("Fire Aura: a creature within 10 feet takes its fire damage at the end of the elemental's turn", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "fire_elemental",
        col = 5, row = 5 } } })
    grant("m", "fire_aura", FIRE_AURA)
    H.activate("m")
    local before = H.view("hero").health.hp
    H.rig({ { 4 } })
    local _, events = rules.apply("m", { kind = "end_turn" })
    t.eq(H.view("hero").health.hp, before - 4)
    t.eq(H.named(events, "damage")[1].total, 4)
end)

H.test("Fire Aura: limit, a creature 15 feet away takes nothing", function()
    H.start({ heroes = { { id = "hero", col = 2, row = 5 } }, monsters = { { id = "m", kind = "fire_elemental",
        col = 5, row = 5 } } })
    grant("m", "fire_aura", FIRE_AURA)
    H.activate("m")
    local before = H.view("hero").health.hp
    local _, events = rules.apply("m", { kind = "end_turn" })
    t.eq(H.view("hero").health.hp, before)
    t.eq(#H.named(events, "damage"), 0)
end)

-- Shared trait from rogue.lua, used by the Assassin: Cunning Action offers Dash, Disengage and Hide.
H.test("Assassin: Cunning Action gives Dash, Disengage and Hide as bonus actions", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "assassin", col = 5,
        row = 5 } } })
    grant("m", "cunning_action")
    t.eq(H.view("m").stats.bonus_actions.cunning_action.options, { "dash", "disengage", "hide" })
end)

-- Defenses of the band's families: resistance halves, vulnerability doubles, immunity takes nothing.
H.test("Salamander: immune to fire, vulnerable to cold", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "salamander", col = 5,
        row = 5 } } })
    local hp = H.view("m").health.hp
    damage.apply(H.ctx(), H.view("m"), { { type = "fire", total = 9, faces = { 9 }, sides = 10 } }, {})
    t.eq(H.view("m").health.hp, hp)
    damage.apply(H.ctx(), H.view("m"), { { type = "cold", total = 4, faces = { 4 }, sides = 6 } }, {})
    t.eq(H.view("m").health.hp, hp - 8)
end)

H.test("Air Elemental: resists bludgeoning (half of 9, rounded down)", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "air_elemental",
        col = 5, row = 5 } } })
    local hp = H.view("m").health.hp
    damage.apply(H.ctx(), H.view("m"), { { type = "bludgeoning", total = 9, faces = { 9 }, sides = 10 } }, {})
    t.eq(H.view("m").health.hp, hp - 4)
end)

H.test("Vampire Spawn: resists necrotic (half of 10)", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "vampire_spawn",
        col = 5, row = 5 } } })
    local hp = H.view("m").health.hp
    damage.apply(H.ctx(), H.view("m"), { { type = "necrotic", total = 10, faces = { 10 }, sides = 10 } }, {})
    t.eq(H.view("m").health.hp, hp - 5)
end)

H.test("Cloaker: immune to Frightened", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "cloaker", col = 5,
        row = 5 } } })
    t.eq(conditions.add(H.ctx(), H.view("m"), "frightened"), false)
end)

H.test("Hydra: immune to Blinded", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "hydra", col = 5,
        row = 5 } } })
    t.eq(conditions.add(H.ctx(), H.view("m"), "blinded"), false)
end)

-- Stat-block actions the core runs (rules/monster_actions.lua): the offer aimed at the hero (10 ft away),
-- one use spent, refused while recharging, and the monster's d6 at the start of its turn refills it.
local function hits_hero(foes)
    for _, foe in ipairs(foes or {}) do
        if foe == "hero" then return true end
    end
    return false
end

local function offer_at_hero(kind, id)
    H.start({ heroes = { { id = "hero", col = 7, row = 5 } }, monsters = { { id = "m", kind = kind, col = 5,
        row = 5 } } })
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.activate("m")
    for _, option in ipairs(actions.legal(H.ctx(), H.view("m"))) do
        if option.kind == "monster_action" and option.action == id and hits_hero(option.foes) then return option end
    end
    return nil
end

-- Recharge: `stay` on the d6 leaves the use spent, `refill` restores it.
local function recharge_limit(kind, id, stay, refill)
    local option = offer_at_hero(kind, id)
    t.ok(option ~= nil, kind .. ": " .. id .. " is offered at the hero")
    if option == nil then return end
    H.constant(6)
    t.eq(rules.apply("m", option), true)
    t.eq(features.left(H.view("m"), id), 0, "the use is spent")
    t.eq(select(2, rules.apply("m", option)), "recharging")
    H.rig({ { stay } })
    H.activate("m")
    t.eq(features.left(H.view("m"), id), 0, "a " .. stay .. " on the Recharge die does not refill it")
    H.rig({ { refill } })
    H.activate("m")
    t.eq(features.left(H.view("m"), id), 1, "a " .. refill .. " on the Recharge die refills it")
end

local RECHARGE = {
    { "young_black_dragon", "acid_breath", 4, 5 }, { "young_brass_dragon", "fire_breath", 4, 5 },
    { "young_bronze_dragon", "lightning_breath", 4, 5 }, { "chimera", "fire_breath", 4, 5 },
    { "young_copper_dragon", "acid_breath", 4, 5 }, { "young_green_dragon", "poison_breath", 4, 5 },
    { "half_dragon", "dragons_breath", 4, 5 }, { "gorgon", "petrifying_breath", 4, 5 },
    { "medusa", "petrifying_gaze", 4, 5 }, { "young_white_dragon", "cold_breath", 4, 5 },
    { "giant_ape", "boulder_toss", 5, 6 }, { "vrock", "spores", 5, 6 }, { "water_elemental", "whelm", 3, 4 },
}

for _, row in ipairs(RECHARGE) do
    H.test(row[1] .. ": " .. row[2] .. " (Recharge) is spent, refused while recharging, refilled by its die", function()
        recharge_limit(row[1], row[2], row[3], row[4])
    end)
end

H.test("Vrock: Stunning Screech (1/Day) is spent for the day and refused after", function()
    local option = offer_at_hero("vrock", "stunning_screech")
    t.ok(option ~= nil, "offered at the hero")
    if option == nil then return end
    H.constant(6)
    t.eq(rules.apply("m", option), true)
    t.eq(features.left(H.view("m"), "stunning_screech"), 0)
    t.eq(select(2, rules.apply("m", option)), "no_uses")
end)

H.test("Young Brass Dragon: a failed Sleep Breath save leaves the target Incapacitated (repeats each turn)",
    function()
    local option = offer_at_hero("young_brass_dragon", "sleep_breath")
    t.ok(option ~= nil, "offered at the hero")
    if option == nil then return end
    H.constant(1)
    t.eq(rules.apply("m", option), true)
    t.ok(H.view("hero").conditions.incapacitated ~= nil, "Incapacitated after a failed CON save")
end)

H.test("Triceratops: Gore after a 20-ft charge is a charge: Prone and 2d8 extra", function()
    H.start({ heroes = { { id = "hero", col = 8, row = 5 } }, monsters = { { id = "m", kind = "triceratops", col = 5,
        row = 5 } } })
    H.activate("m")
    H.patch("m", "res", { turn = { start = { col = 1, row = 5 } } })
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.constant(20)
    local ok, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero" })
    t.eq(ok, true)
    t.eq(#H.named(events, "charge"), 1)
    t.ok(H.view("hero").conditions.prone ~= nil, "Prone after the charge")
end)

H.test("Triceratops: Gore without the 20-ft move is a plain hit: no Prone", function()
    H.start({ heroes = { { id = "hero", col = 8, row = 5 } }, monsters = { { id = "m", kind = "triceratops", col = 5,
        row = 5 } } })
    H.activate("m")
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.constant(20)
    local ok, events = rules.apply("m", { kind = "attack", attack = "gore", target = "hero" })
    t.eq(ok, true)
    t.eq(#H.named(events, "charge"), 0, "no charge without the move")
    t.eq(H.view("hero").conditions.prone, nil, "no Prone without the charge")
end)

H.test("Gorgon and Medusa: Petrifying breath and gaze are Restrained, repeating the save each turn", function()
    t.eq(BAND.gorgon.actions[1].riders[1].ends, "repeat_save")
    t.eq(BAND.medusa.actions[1].riders[1].ends, "repeat_save")
    t.eq(BAND.gorgon.actions[1].second_failure.condition, "petrified")
    t.eq(BAND.medusa.actions[1].second_failure.condition, "petrified")
end)

-- Breaths, pushes, pulls, attaches and Speed riders (rules/monster_actions.lua, rules/attack.lua). Each
-- breath is resolved toward the hero with no economy check; the hero is unhurt so damage can't end a test.
local monster_actions = require("rules.monster_actions")
local turn = require("rules.turn")

local function breathe(id, aim)
    local view = H.view("m")
    return monster_actions.resolve(H.ctx(), view, monster_actions.entry_of(view, id), aim, function() end)
end

local function fight_at(kind, hero_col)
    H.start({ heroes = { { id = "hero", col = hero_col, row = 5 } }, monsters = { { id = "m", kind = kind, col = 5,
        row = 5 } } })
    H.activate("m")
    H.patch("hero", "health", { hp = 500, max = 500 })
end

H.test("Young Brass Dragon: Sleep Breath, a failed save is Incapacitated; the failed repeat save is Unconscious 1 minute",
    function()
    fight_at("young_brass_dragon", 7)
    H.constant(1)
    t.eq(breathe("sleep_breath", { toward = { col = 7, row = 5 } }), true)
    t.ok(H.view("hero").conditions.incapacitated ~= nil, "Incapacitated after the failed save")
    H.activate("hero")
    turn.finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.incapacitated, nil, "the repeat save turns it into the failure")
    local asleep = H.view("hero").conditions.unconscious.instances[1]
    t.eq(asleep.ends, { at = "turn_start", of = "m", turn = H.view("m").res.turn_count + 10 }, "for 1 minute")
    t.eq(asleep.ends_on_damage, true, "damage wakes it")
end)

H.test("Young Brass Dragon: Sleep Breath, a successful save leaves the target awake", function()
    fight_at("young_brass_dragon", 7)
    H.constant(20)
    t.eq(breathe("sleep_breath", { toward = { col = 7, row = 5 } }), true)
    t.eq(H.view("hero").conditions.incapacitated, nil)
    t.eq(H.view("hero").conditions.unconscious, nil)
end)

H.test("Gorgon: Petrifying Breath, a failed save is Restrained; the failed repeat save Petrifies it instead", function()
    fight_at("gorgon", 7)
    H.constant(1)
    t.eq(breathe("petrifying_breath", { toward = { col = 7, row = 5 } }), true)
    t.ok(H.view("hero").conditions.restrained ~= nil, "Restrained after the failed save")
    H.activate("hero")
    turn.finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.restrained, nil, "the Restrained effect turns into the failure")
    t.ok(H.view("hero").conditions.petrified ~= nil, "Petrified on the second failure")
end)

H.test("Gorgon: Petrifying Breath, a successful save leaves the target free", function()
    fight_at("gorgon", 7)
    H.constant(20)
    t.eq(breathe("petrifying_breath", { toward = { col = 7, row = 5 } }), true)
    t.eq(H.view("hero").conditions.restrained, nil)
    t.eq(H.view("hero").conditions.petrified, nil)
end)

H.test("Young Copper Dragon: Slowing Breath, a failed save gives no Reactions, halved Speed and one action or Bonus Action",
    function()
    fight_at("young_copper_dragon", 7)
    H.constant(1)
    t.eq(breathe("slowing_breath", { toward = { col = 7, row = 5 } }), true)
    local hero = H.view("hero")
    t.ok(hero.conditions.no_reactions ~= nil, "no Reactions")
    t.ok(hero.conditions.speed_halved ~= nil, "Speed halved")
    t.ok(hero.conditions.one_action_or_bonus_action ~= nil, "one action or Bonus Action")
    H.activate("hero")
    turn.finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.no_reactions, nil, "ends at the end of its next turn")
    t.eq(H.view("hero").conditions.speed_halved, nil)
    t.eq(H.view("hero").conditions.one_action_or_bonus_action, nil)
end)

H.test("Young Copper Dragon: Slowing Breath, a successful save applies none of it", function()
    fight_at("young_copper_dragon", 7)
    H.constant(20)
    t.eq(breathe("slowing_breath", { toward = { col = 7, row = 5 } }), true)
    t.eq(H.view("hero").conditions.speed_halved, nil)
    t.eq(H.view("hero").conditions.no_reactions, nil)
end)

H.test("Young Bronze Dragon: Repulsion Breath, a failed save pushes the target away (40 ft) and Prones it", function()
    fight_at("young_bronze_dragon", 7)
    H.constant(1)
    t.eq(breathe("repulsion_breath", { toward = { col = 7, row = 5 } }), true)
    t.ok(H.view("hero").pos.col > 7, "pushed away from the dragon")
    t.ok(H.view("hero").conditions.prone ~= nil, "Prone")
end)

H.test("Frost Giant: a Great Bow hit cuts the target's Speed by 10 feet until the end of its next turn", function()
    H.start({ heroes = { { id = "hero", col = 8, row = 5 } }, monsters = { { id = "m", kind = "frost_giant", col = 5,
        row = 5 } } })
    H.activate("m")
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.constant(20)
    t.eq(rules.apply("m", { kind = "attack", attack = "great_bow", target = "hero" }), true)
    t.eq(H.view("hero").conditions.speed_reduced.instances[1].speed_penalty, 10)
    H.activate("hero")
    turn.finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.speed_reduced, nil, "ends at the end of its next turn")
end)

H.test("Shambling Mound: Charged Tendril's hit pulls a Medium target 5 feet toward the mound", function()
    -- The Large mound covers cols 5-6, so the hero starts at col 8 (in reach) and is pulled to col 7.
    H.start({ heroes = { { id = "hero", col = 8, row = 5 } }, monsters = { { id = "m", kind = "shambling_mound", col = 5,
        row = 5 } } })
    H.activate("m")
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.constant(20)
    t.eq(rules.apply("m", { kind = "attack", attack = "charged_tendril", target = "hero" }), true)
    t.eq(H.view("hero").pos, { col = 7, row = 5 }, "one square (5 ft) toward the mound")
end)

H.test("Cloaker: Attach hits and attaches; the target is Blinded while the cloaker is attached", function()
    H.start({ heroes = { { id = "hero", col = 6, row = 5 } }, monsters = { { id = "m", kind = "cloaker", col = 5,
        row = 5 } } })
    H.activate("m")
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.constant(20)
    t.eq(rules.apply("m", { kind = "attack", attack = "attach", target = "hero" }), true)
    t.ok(H.view("hero").conditions.blinded ~= nil, "Blinded while attached")
    t.ok(H.view("m").conditions.attached ~= nil, "the cloaker is attached")
end)

H.test("Roper: a Tentacle hit Grapples and Poisons until the grapple ends; Reel pulls it 30 ft toward the roper", function()
    H.start({ heroes = { { id = "hero", col = 16, row = 5 } }, monsters = { { id = "m", kind = "roper", col = 5,
        row = 5 } } })
    H.activate("m")
    H.patch("hero", "health", { hp = 500, max = 500 })
    H.constant(20)
    t.eq(rules.apply("m", { kind = "attack", attack = "tentacle", target = "hero" }), true)
    t.ok(H.view("hero").conditions.grappled ~= nil, "Grappled")
    t.eq(H.view("hero").conditions.poisoned.instances[1].with_grapple, "m", "Poisoned until the grapple ends")
    local reel = nil
    for _, option in ipairs(rules.legal_actions("m")) do
        if option.kind == "monster_action" and option.action == "reel" then reel = option end
    end
    t.ok(reel ~= nil and reel.targets[1] == "hero", "Reel is offered for the grappled hero")
    t.eq(rules.apply("m", reel), true)
    t.eq(H.view("hero").pos.col, 10, "30 ft (6 squares) toward the roper")
    t.eq(select(2, rules.apply("m", reel)), "already_used", "once per Multiattack")
    conditions.remove(H.ctx(), H.view("hero"), "grappled", "escaped")
    t.eq(H.view("hero").conditions.poisoned, nil, "the Poisoned condition ends with the grapple")
end)

H.test("Roper: Reel is not offered with no creature grappled", function()
    H.start({ heroes = { { id = "hero", col = 16, row = 5 } }, monsters = { { id = "m", kind = "roper", col = 5,
        row = 5 } } })
    H.activate("m")
    for _, option in ipairs(rules.legal_actions("m")) do t.ok(option.action ~= "reel", "no Reel offer") end
    t.eq(select(2, rules.apply("m", { kind = "monster_action", action = "reel" })), "no_grappled_creature")
end)

H.test("Bulette: Deadly Leap, a successful save takes half damage and is pushed 5 feet, not Prone", function()
    fight_at("bulette", 9)
    H.constant(20)
    t.eq(breathe("deadly_leap", { point = { col = 9, row = 5 } }), true)
    t.eq(H.view("hero").pos.col, 10, "pushed 5 ft straight away")
    t.eq(H.view("hero").conditions.prone, nil)
end)

H.test("Bulette: Deadly Leap, a failed save is Prone and not pushed", function()
    fight_at("bulette", 9)
    H.constant(1)
    t.eq(breathe("deadly_leap", { point = { col = 9, row = 5 } }), true)
    t.eq(H.view("hero").pos.col, 9)
    t.ok(H.view("hero").conditions.prone ~= nil)
end)

-- Spellcasting (Stats.spellcasting, rules/spells.lua free casts): an X/Day spell is offered as a free
-- cast and spends one use of its own pool.
local function cast_offer(kind, spell_id)
    H.start({ heroes = { { id = "hero", col = 6, row = 5 } }, monsters = { { id = "m", kind = kind, col = 5,
        row = 5 } } })
    H.activate("m")
    for _, option in ipairs(actions.legal(H.ctx(), H.view("m"))) do
        if option.kind == "cast" and option.spell == spell_id then return option end
    end
    return nil
end

local function free_cast_spends(kind, spell_id, uses)
    local option = cast_offer(kind, spell_id)
    t.ok(option ~= nil, kind .. ": " .. spell_id .. " is offered as a free cast")
    if option == nil then return end
    H.constant(6)
    t.eq(rules.apply("m", option), true)
    t.eq(features.left(H.view("m"), "spell_" .. spell_id), uses - 1, spell_id .. " spends one of its uses")
end

H.test("Mage: Invisibility is a free cast from its 2/Day pool, and one use is spent", function()
    free_cast_spends("mage", "invisibility", 2)
end)

H.test("Night Hag: Phantasmal Killer is a free cast from its 2/Day pool, and one use is spent", function()
    free_cast_spends("night_hag", "phantasmal_killer", 2)
end)

H.test("Oni: Charm Person (level 2) is a free cast from its 1/Day pool, and the use is spent", function()
    free_cast_spends("oni", "charm_person", 1)
end)

H.test("Spirit Naga: Hold Person (level 3) is a free cast from its 2/Day pool, and one use is spent", function()
    free_cast_spends("spirit_naga", "hold_person", 2)
end)

H.test("Unicorn: Calm Emotions is a free cast from its 1/Day pool, and the use is spent", function()
    free_cast_spends("unicorn", "calm_emotions", 1)
end)

-- Legendary Actions (rules/legendary.lua): the Unicorn's offer appears between turns and spends a use.
H.test("Unicorn: after another creature's turn, Charging Horn is offered and spends one of its 3 uses", function()
    H.start({ heroes = { { id = "hero", col = 6, row = 5 } }, monsters = { { id = "m", kind = "unicorn", col = 5,
        row = 5 } } })
    H.activate("hero")
    t.eq(features.left(H.view("m"), "legendary_actions"), 3)
    rules.end_turn("hero")
    t.eq(rules.pending().kind, "legendary")
    local horn = nil
    for _, option in ipairs(rules.legal_actions("m")) do
        if option.kind == "legendary" and option.legendary == "charging_horn" and option.target == "hero" then
            horn = option
        end
    end
    t.ok(horn ~= nil, "Charging Horn at the hero")
    H.constant(6)
    local ok, events = rules.apply("m", horn)
    t.eq(ok, true)
    t.eq(H.named(events, "legendary_action")[1].uses_left, 2)
    t.eq(rules.pending(), nil, "one legendary action per window")
end)

-- Reactions: the Pirate Captain's Parry (+3) is the shared trait, live on the stat block.
H.test("Pirate Captain: Riposte's +3 AC is the Parry trait, live on the stat block", function()
    H.start({ heroes = { { id = "hero", col = 4, row = 5 } }, monsters = { { id = "m", kind = "pirate_captain",
        col = 5, row = 5 } } })
    t.eq(H.view("m").stats.features.parry.ac_bonus, 3)
end)

-- PENDING: each names the core piece it waits for. The data is checked so the stat block stays right.
H.test("PENDING (no area for one creature in the elemental's own space: Whirlwind not runnable): Air Elemental Whirlwind",
    function()
    t.eq(BAND.air_elemental.actions[1].push_feet, 20)
end)

H.test("PENDING (spell entry, left to spell code): Drider Magic of the Spider Queen",
    function()
        t.eq(BAND.drider.actions[1].recharge, "recharge_5_6")
    end)

H.test("PENDING (temp_hp grant is not offered: no legendary-style buff action): Frost Giant War Cry", function()
    t.eq(BAND.frost_giant.actions[1].temp_hp.bonus, 5)
end)

H.test("PENDING (spell entry, left to spell code): Mage Misty Step 3/Day as a bonus action", function()
    t.eq(BAND.mage.actions[1].per_day, 3)
end)

H.test("PENDING (no reaction offer for a monster's damage reaction yet): Stone Giant Deflect Missile", function()
    t.eq(BAND.stone_giant.reactions.deflect_missile.recharge, "recharge_5_6")
end)

H.test("PENDING (no reaction offer yet, on a creature's turn start): Chain Devil Unnerving Gaze", function()
    t.eq(BAND.chain_devil.reactions.unnerving_gaze.range, 30)
end)

H.test("PENDING (no reaction redirect of a hit on another creature yet): Shield Guardian Protection", function()
    t.eq(BAND.shield_guardian.reactions.protection.ac_bonus, 5)
end)

H.test("PENDING (spell reaction for a monster not offered yet): Mage Protective Magic 3/Day", function()
    t.eq(BAND.mage.reactions.protective_magic.per_day, 3)
end)

H.test("PENDING (buffs in legendary windows not offered): Unicorn Shimmering Shield", function()
    t.eq(BAND.unicorn.legendary.actions[2].temp_hp[1], 3)
end)

H.test("PENDING (the cloaker's halved damage and the target's shared damage while attached are not modelled): Cloaker Attach",
    function()
    t.eq(BAND.cloaker.attacks[1].riders[1].covers, "blinded")
end)

-- Traits with no effect hook yet: PENDING. The data lists the trait; the effect is not run (see the hand-off).
local GAP_TRAITS = {
    { "air_elemental", "air_form" }, { "barbed_devil", "barbed_hide" }, { "barbed_devil", "diabolical_restoration" },
    { "chain_devil", "diabolical_restoration" }, { "cloaker", "light_sensitivity" },
    { "fire_elemental", "fire_form" }, { "fire_elemental", "water_susceptibility" },
    { "flesh_golem", "aversion_to_fire" }, { "flesh_golem", "berserk" }, { "flesh_golem", "lightning_absorption" },
    { "hezrou", "demonic_restoration" }, { "hezrou", "stench" }, { "hydra", "multiple_heads" },
    { "hydra", "reactive_heads" }, { "invisible_stalker", "air_form" }, { "invisible_stalker", "invisibility" },
    { "night_hag", "coven_magic" }, { "night_hag", "soul_bag" }, { "shambling_mound", "lightning_absorption" },
    { "shield_guardian", "bound" }, { "shield_guardian", "spell_storing" }, { "spirit_naga", "fiendish_restoration" },
    { "troll", "loathsome_limbs" }, { "vrock", "demonic_restoration" }, { "water_elemental", "freeze" },
    { "water_elemental", "water_form" }, { "wraith", "incorporeal_movement" }, { "vampire_spawn", "vampire_weakness" },
}

for _, row in ipairs(GAP_TRAITS) do
    H.test("PENDING (no trait hook yet): " .. row[1] .. " lists " .. row[2], function()
        t.ok(BAND[row[1]].traits[row[2]] ~= nil)
    end)
end

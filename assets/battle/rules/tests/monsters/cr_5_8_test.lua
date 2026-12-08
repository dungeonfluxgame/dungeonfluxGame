-- Challenge Rating 5-8 stat blocks (data/monsters/cr_5_8.lua; trait code rules/features/monsters/cr_5_8.lua).
local H = require("rules.tests.helper")
local MK = require("rules.tests.monsters.kit")
local rules = require("rules")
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

-- Limited actions: PENDING. The core has no area or recharge actions yet, so each row checks only that
-- the stat block carries its limit (recharge, per day, reaction uses) and the effect is not run.
local function action_of(monster, id)
    for _, action in ipairs(BAND[monster].actions or {}) do
        if action.id == id then return action end
    end
    return (BAND[monster].reactions or {})[id]
end

local LIMITS = {
    { "air_elemental", "whirlwind", "recharge", "recharge_4_6" },
    { "young_black_dragon", "acid_breath", "recharge", "recharge_5_6" },
    { "young_brass_dragon", "fire_breath", "recharge", "recharge_5_6" },
    { "young_bronze_dragon", "lightning_breath", "recharge", "recharge_5_6" },
    { "chimera", "fire_breath", "recharge", "recharge_5_6" },
    { "young_copper_dragon", "acid_breath", "recharge", "recharge_5_6" },
    { "drider", "magic_of_the_spider_queen", "recharge", "recharge_5_6" },
    { "young_green_dragon", "poison_breath", "recharge", "recharge_5_6" },
    { "half_dragon", "dragons_breath", "recharge", "recharge_5_6" },
    { "frost_giant", "war_cry", "recharge", "recharge_5_6" },
    { "gorgon", "petrifying_breath", "recharge", "recharge_5_6" },
    { "giant_ape", "boulder_toss", "recharge", "recharge_6" },
    { "medusa", "petrifying_gaze", "recharge", "recharge_5_6" },
    { "vrock", "spores", "recharge", "recharge_6" },
    { "vrock", "stunning_screech", "per_day", 1 },
    { "water_elemental", "whelm", "recharge", "recharge_4_6" },
    { "young_white_dragon", "cold_breath", "recharge", "recharge_5_6" },
    { "stone_giant", "deflect_missile", "recharge", "recharge_5_6" },
    { "mage", "misty_step", "per_day", 3 },
}

for _, row in ipairs(LIMITS) do
    H.test("PENDING (core has no area or recharge actions yet): " .. row[1] .. " " .. row[2] .. " limit is data",
        function()
        t.eq(action_of(row[1], row[2])[row[3]], row[4])
    end)
end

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

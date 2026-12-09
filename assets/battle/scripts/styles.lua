-- Play styles: how each class feature, subclass feature and monster trait is best used.
-- A style is a score function over one `kind = "feature"` offer from `rules.legal_actions`
-- (or one reaction offer). A positive score means "take this now"; the highest wins and beats
-- a plain attack when it scores 50 or more. Styles read the offer and the world only; they
-- never compute a rules outcome. Keyed by `offer.feature`, or `feature:option` when the offer
-- carries an `option` (Cunning Action's hide, Step of the Wind's dash, ...).
--
-- `c` (the context every style gets):
--   me, world, foes (standing opponents), allies (standing, not me), offer, ctx (turn flags),
--   adjacent (foes within 5 ft), nearest (feet to the nearest foe), hp_frac, hurt, surrounded.

local M = {}

local function foes_within(c, feet)
    local n = 0
    for _, foe in ipairs(c.foes) do
        local d = math.max(math.abs(foe.col - c.me.col), math.abs(foe.row - c.me.row)) * 5
        if d <= feet then n = n + 1 end
    end
    return n
end

local function caster(unit) return unit.stats and unit.stats.spellcasting ~= nil end

local function target_of(c) return c.offer.target and c.world.by_id[c.offer.target] end

local function lowest_ally(c, fraction)
    local best
    for _, ally in ipairs(c.world.list) do
        if ally.side == c.me.side and ally.hp > 0 and ally.hp <= ally.max * fraction then
            if best == nil or ally.hp / ally.max < best.hp / best.max then best = ally end
        end
    end
    return best
end

local STYLES = {}
M.STYLES = STYLES

-- Barbarian: rage as the fight starts, Reckless Attack while healthy, never when nearly dead.
STYLES.rage = function(c)
    if c.offer.option == "extend" then return 0 end
    return foes_within(c, 40) > 0 and 100 or 0
end
STYLES.reckless_attack = function(c) return (c.hp_frac > 0.4 and c.nearest and c.nearest <= 30) and 60 or 0 end

-- Rogue: hide with Cunning Action, then Sneak Attack from hiding; disengage or dash with it too.
STYLES["cunning_action:hide"] = function(c)
    return (not c.ctx.hid and c.adjacent == 0 and c.nearest and c.nearest <= 60) and 60 or 0
end
STYLES["cunning_action:disengage"] = function(c) return (c.adjacent > 0 and c.hurt) and 70 or 0 end
STYLES["cunning_action:dash"] = function(c) return (c.nearest and c.nearest > 40) and 55 or 0 end

-- Steady Aim: Advantage on the next attack (Sneak Attack needs it) when no ally flanks a foe and
-- the Rogue has not moved; it costs the move, so only when it stands where it can shoot.
STYLES.steady_aim = function(c)
    if not (c.me.stats.features and c.me.stats.features.sneak_attack) or c.ctx.moved or c.adjacent > 0 then return 0 end
    for _, foe in ipairs(c.foes) do
        for _, ally in ipairs(c.allies) do
            if math.max(math.abs(ally.col - foe.col), math.abs(ally.row - foe.row)) <= 1 then return 0 end
        end
    end
    return (c.nearest and c.nearest <= 60) and 65 or 0
end

-- Monk: Flurry after the Attack action, Stunning Strike on a caster or a big foe, Patient
-- Defense when surrounded, Step of the Wind to leave or to close.
STYLES.flurry_of_blows = function(c) return (c.ctx.attacked and c.adjacent > 0) and 80 or 0 end
STYLES.stunning_strike = function(c)
    local t = target_of(c)
    if not t or (t.conditions and t.conditions.stunned) then return 0 end
    if (t.conditions and t.conditions.concentrating) or t.max >= 60 then return 92 end
    return (caster(t) or t.max >= 30) and 75 or 0
end
STYLES["patient_defense:dodge"] = function(c) return c.surrounded and 90 or 0 end
STYLES["patient_defense:disengage"] = function(c) return (c.adjacent > 0 and c.hurt) and 70 or 0 end
STYLES["step_of_the_wind:dash"] = function(c) return (c.nearest and c.nearest > 30) and 55 or 0 end
STYLES["step_of_the_wind:dash_disengage"] = function(c) return (c.adjacent > 0 and c.hurt) and 60 or 0 end
STYLES.martial_arts = function(c) return (c.ctx.attacked and c.adjacent > 0 and not c.ctx.flurried) and 50 or 0 end
STYLES.innate_sorcery = function(c) return (c.me.stats.spellcasting and foes_within(c, 60) > 0) and 70 or 0 end

-- Paladin: Smite after a critical hit, on a stunned/paralyzed setup, or on a fresh big foe.
STYLES.divine_smite = function(c)
    local t = target_of(c)
    if c.ctx.last_critical then return 98 end
    if t and t.conditions and (t.conditions.stunned or t.conditions.paralyzed) then return 96 end
    -- Slots are for dangerous foes (a big creature still standing well), not for trash.
    return (t and t.max >= 30 and t.hp >= t.max * 0.5 and c.ctx.attacked) and 70 or 0
end
STYLES.lay_on_hands = function(c)
    local t = target_of(c)
    if t and t.hp == 0 then return 100 end
    return (t and t.hp <= t.max * 0.3) and 85 or 0
end

-- Ranger and Warlock: the mark or curse goes up first, on the foe about to be fought.
STYLES.hunters_mark = function(c) return (not c.ctx.marked) and 70 or 0 end
STYLES.hex = STYLES.hunters_mark

-- Cleric: Spiritual Weapon goes up once a foe is within 60 ft (its attack each turn is a plain offer).
-- Any striking token spell (Spiritual Weapon, Arcane Sword ...): put it out once a foe is within 60 ft
-- and none of that spell is already in play; a concentrating caster keeps its other spell.
local function token_spell(c)
    local prefix = c.me.id .. "/" .. tostring(c.offer.spell)
    for id in pairs(c.world.tokens or {}) do
        if id:sub(1, #prefix) == prefix then return 0 end
    end
    local data = require("data.spells")[c.offer.spell] or {}
    if data.concentration and c.me.conditions.concentrating then return 0 end
    return (c.nearest and c.nearest <= 60) and 72 or 0
end

-- Cleric: Spirit Guardians once two or more foes are close; Turn Undead when undead are near.
STYLES.spirit_guardians = function(c)
    if c.me.conditions.concentrating then return 0 end
    return foes_within(c, 15) >= 2 and 90 or 0
end
STYLES.turn_undead = function(c)
    local n = 0
    for _, foe in ipairs(c.foes) do
        if foe.stats and foe.stats.creature_type == "undead" then n = n + 1 end
    end
    return n >= 2 and 65 or 0
end

-- Druid: Wild Shape when hurt (a second pool of hit points).
STYLES.wild_shape = function(c)
    if c.offer.option == "end" then return 0 end
    if c.me.wild_shaped then return 0 end
    if c.hp_frac <= 0.5 then return 80 end
    -- Out of spell slots with a foe close: the beast form fights better than a cantrip.
    local slots = c.me.resources and c.me.resources.slots
    local left = 0
    for _, count in pairs(type(slots) == "table" and slots or {}) do left = left + (type(count) == "number" and count or 0) end
    return (type(slots) == "table" and left == 0 and c.nearest and c.nearest <= 30) and 60 or 0
end

-- Bard: Bardic Inspiration on an ally who is about to fight; Cutting Words is a reaction.
STYLES.bardic_inspiration = function(c)
    local t = target_of(c)
    return (t and t.id ~= c.me.id and t.side == c.me.side and not c.ctx.inspired) and 55 or 0
end

-- Sorcerer Metamagic is not a feature offer: tactics.lua fills `metamagic` into the chosen cast.

-- Fighter extras the core already offers (kept here so one table lists every style).
STYLES.indomitable = function() return 0 end

-- Monsters: breath weapons when recharged, and when two or more creatures stand in it.
STYLES.breath_weapon = function(c)
    return foes_within(c, 60) >= 2 and 100 or (foes_within(c, 60) >= 1 and 70 or 0)
end
STYLES.frightful_presence = function(c) return (not c.ctx.frightened) and foes_within(c, 120) >= 2 and 85 or 0 end

--- Score for one offer: 0 when no style knows it.
function M.score(c)
    local offer = c.offer
    local key = offer.feature or (offer.kind == "cast" and offer.spell) or nil
    if key == nil then return 0 end
    local style = (offer.option and STYLES[key .. ":" .. offer.option]) or STYLES[key]
    if style == nil and offer.kind == "cast" then
        local token = (require("data.spells")[offer.spell] or {}).token
        if token and token.cost ~= "none" then style = token_spell end
    end
    return style and style(c) or 0
end

-- Reactions: accept when the feature protects its owner or an ally from a real loss.
local REACTIONS = {
    shield = function(c) return c.me.hp > 0 and 80 or 0 end,
    -- Counter a foe's levelled spell that matters; let a cantrip pass, and a 1st-level spell when
    -- the Counterspell slots are down to one.
    counterspell = function(c)
        local caster = c.world.by_id[c.offer.target]
        local against = c.offer.against or {}
        if not caster or caster.side == c.me.side or (against.level or 0) < 1 then return 0 end
        if (against.level or 0) >= 2 then return 90 end
        local slots = c.me.resources and c.me.resources.slots
        local left = type(slots) == "table" and slots[c.offer.level or 3] or 0
        return (type(left) == "number" and left >= 2) and 85 or 0
    end,
    uncanny_dodge = function(c) return 85 end,
    cutting_words = function(c) return 70 end,
    deflect_attacks = function(c) return 85 end,
    hellish_rebuke = function(c) return 60 end,
    sentinel = function(c) return 60 end,
    parry = function(c) return 70 end,
}
M.REACTIONS = REACTIONS

--- Score a reaction offer; reactions listed above are taken, others declined.
function M.react_score(c)
    local key = c.offer.feature or c.offer.spell
    if key == nil then return 0 end
    key = tostring(key):gsub("-", "_")
    local style = REACTIONS[key]
    return style and style(c) or 0
end

return M

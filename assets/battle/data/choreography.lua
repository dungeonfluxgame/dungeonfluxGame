-- Data-driven Action-Reaction Choreography Table.
-- Hot-reloads live in df-battle with zero Rust compilation.
--
-- Pairs `(action_kind, outcome, defender_profile)` with prioritized reaction kinds,
-- timing offsets (`lead_offset_ms`), and paired SFX/VFX metadata so animation,
-- sound, and impact feedback stay aligned across every character and weapon class.

local M = {}

--- Classify a defender generically from its stats/equipment (no hardcoded combatant IDs).
--- Returns one of: "shield", "heavy", "agile", "default".
function M.profile(view)
    if not view or not view.stats then return "default" end
    local s = view.stats
    local cls = s.class
    if s.shield or cls == "paladin" then
        return "shield"
    end
    if cls == "rogue" or cls == "monk" or cls == "ranger" or cls == "bard" then
        return "agile"
    end
    if cls == "fighter" or cls == "barbarian" or (s.ac or 10) >= 16 then
        return "heavy"
    end
    return "default"
end

-- Declarative pairing rules:
--   RULES[action_kind][outcome][defender_profile] = {
--       { kind = "parry"|"dodge"|"hit", lead_offset_ms = <int>, sfx = <id>, vfx = <id> },
--       ...
--   }
M.RULES = {
    melee = {
        miss = {
            -- Sword-and-shield fighters strongly prefer crisp parries/blocks; only fall back to
            -- dodge if no parry clip answers the incoming attack line.
            shield = {
                { kind = "parry", lead_offset_ms = 0, sfx = "weapon_parry", vfx = "parry_sparks" },
                { kind = "dodge", lead_offset_ms = 0, sfx = "blade_whoosh", vfx = "none" },
            },
            -- Heavy armored / two-handed fighters favor parrying and blade deflections.
            heavy = {
                { kind = "parry", lead_offset_ms = 0, sfx = "weapon_parry", vfx = "parry_sparks" },
                { kind = "dodge", lead_offset_ms = 0, sfx = "blade_whoosh", vfx = "none" },
            },
            -- Light/nimble fighters duck and sidestep first, parrying only if no dodge fits.
            agile = {
                { kind = "dodge", lead_offset_ms = 0, sfx = "blade_whoosh", vfx = "none" },
                { kind = "parry", lead_offset_ms = 0, sfx = "weapon_parry", vfx = "parry_sparks" },
            },
            default = {
                { kind = "parry", lead_offset_ms = 0, sfx = "weapon_parry", vfx = "parry_sparks" },
                { kind = "dodge", lead_offset_ms = 0, sfx = "blade_whoosh", vfx = "none" },
            },
        },
        hit = {
            default = {
                { kind = "stagger", min_hp_share = 0.22, sfx = "heavy_hit", vfx = "blood_burst" },
                { kind = "flinch", min_hp_share = 0.0, sfx = "blade_hit", vfx = "hit_flash" },
            },
        },
        critical = {
            default = {
                { kind = "stagger", min_hp_share = 0.0, sfx = "critical_hit", vfx = "crit_burst" },
            },
        },
    },
    ranged = {
        miss = {
            shield = {
                { kind = "parry", lead_offset_ms = 0, sfx = "shield_deflect", vfx = "parry_sparks" },
                { kind = "dodge", lead_offset_ms = -40, sfx = "arrow_miss", vfx = "none" },
            },
            default = {
                { kind = "dodge", lead_offset_ms = -40, sfx = "arrow_miss", vfx = "none" },
                { kind = "parry", lead_offset_ms = 0, sfx = "weapon_parry", vfx = "parry_sparks" },
            },
        },
    },
    spell = {
        miss = {
            default = {
                { kind = "dodge", lead_offset_ms = -40, sfx = "spell_miss", vfx = "none" },
                { kind = "parry", lead_offset_ms = 0, sfx = "spell_deflect", vfx = "parry_sparks" },
            },
        },
    },
    grapple = {
        miss = {
            default = {
                { kind = "dodge", lead_offset_ms = -20, sfx = "blade_whoosh", vfx = "none" },
                { kind = "parry", lead_offset_ms = 0, sfx = "weapon_parry", vfx = "none" },
            },
        },
        hit = {
            default = {
                { kind = "flinch", move = "flinch", direction = "front", sfx = "blunt_hit", vfx = "hit_flash" },
            },
        },
    },
    shove = {
        miss = {
            default = {
                { kind = "dodge", lead_offset_ms = -20, sfx = "blade_whoosh", vfx = "none" },
                { kind = "parry", lead_offset_ms = 0, sfx = "weapon_parry", vfx = "none" },
            },
        },
        hit = {
            default = {
                { kind = "stagger", move = "stagger", direction = "front", sfx = "blunt_hit", vfx = "hit_flash" },
            },
        },
    },
}

local function rule_list(action_kind, outcome, profile)
    local by_action = M.RULES[action_kind] or M.RULES.melee
    local by_outcome = by_action and by_action[outcome]
    if not by_outcome then return {} end
    return by_outcome[profile] or by_outcome.default or {}
end

--- Resolve prioritized defence choices for a missed action using the choreography table,
--- matched against live `host.motion.answers` (with guaranteed `host.motion.moves` fallback).
function M.resolve_defence(seq, action_kind, blow, defender_view, defender_class, ranged)
    local kind_key = action_kind or (ranged and "ranged" or "melee")
    local profile = M.profile(defender_view)
    local rules = rule_list(kind_key, "miss", profile)
    local pick = (seq * 7919 + math.floor(seq / 7) * 101 + (blow and blow.variation or 0)) % 65521
    -- For the balanced default profile in melee, occasionally lead with evasion (25%) so
    -- repeated melee misses showcase both parries and dodges.
    if kind_key == "melee" and profile == "default" and not ranged and pick % 4 == 0 and #rules >= 2 then
        rules = { rules[2], rules[1] }
    end
    local answers = blow and host.motion.answers(defender_class, blow.weapon_class, blow.move, pick) or {}
    local choices = {}

    for priority, rule in ipairs(rules) do
        local group = {}
        for _, answer in ipairs(answers) do
            if answer.kind == rule.kind and answer.release_ms then
                local base_delay = blow and blow.release_ms and (blow.release_ms - answer.release_ms) or 0
                local delay = math.max(0, base_delay + (rule.lead_offset_ms or 0))
                group[#group + 1] = {
                    move = answer.move,
                    priority = priority,
                    variation = pick % answer.takes,
                    delay_ms = delay,
                    sfx = rule.sfx,
                    vfx = rule.vfx,
                }
            end
        end
        for i = 0, #group - 1 do
            choices[#choices + 1] = group[(math.floor(pick / 13) + i) % #group + 1]
        end
    end

    -- Guaranteed fallback: never leave a miss without a defender block or dodge.
    if #choices == 0 then
        for priority, rule in ipairs(rules) do
            local moves = host.motion.moves(defender_class, rule.kind) or {}
            for i = 0, #moves - 1 do
                local move = moves[(math.floor(pick / 13) + i) % #moves + 1]
                choices[#choices + 1] = {
                    move = move,
                    priority = priority,
                    delay_ms = 0,
                    sfx = rule.sfx,
                    vfx = rule.vfx,
                }
            end
        end
    end

    return choices
end

-- Finishing blows that physically blast a target backward onto its back.
local HEAVY_KNOCKBACK_MOVES = {
    strike_down = true,
    overhead_strike = true,
    thrust = true,
    charge = true,
    sweep_low = true,
    shove = true,
}

--- Resolve varied down/fainting fall clips (`death_collapse` v0..v4 + `knockdown` v0..v2)
--- based on the finishing blow's force, direction, and outcome so downs and faints rotate
--- across all 8 fall takes instead of repeating a single clip.
function M.resolve_drop(seq, payload, blow_move, defender_view)
    local total = (payload and payload.total) or 0
    local max_hp = math.max(1, (payload and payload.max) or (defender_view and defender_view.health and defender_view.health.max) or total)
    local share = total / max_hp
    local heavy_blow = (payload and payload.critical)
        or HEAVY_KNOCKBACK_MOVES[blow_move or ""]
        or share >= 0.35
    local pick = (seq * 7919 + math.floor(seq / 3) * 131) % 65521

    -- Mix both families with contextual priority so heavy blows favor blown-back knockdowns
    -- while slashes/exhaustion/faints favor kneeling crumple collapses, while still rotating
    -- through all 8 variants across repeated downs.
    local prefer_knockback = heavy_blow and (pick % 4 ~= 0) or (not heavy_blow and pick % 4 == 0)
    if prefer_knockback then
        return {
            { move = "knockdown", priority = 1, sfx = "body_fall_heavy", vfx = "dust_puff" },
            { move = "death_collapse", priority = 2, sfx = "body_fall_crumple", vfx = "dust_puff" },
        }
    end
    return {
        { move = "death_collapse", priority = 1, sfx = "body_fall_crumple", vfx = "dust_puff" },
        { move = "knockdown", priority = 2, sfx = "body_fall_heavy", vfx = "dust_puff" },
    }
end

--- Resolve a faint/prone collapse when a standing creature receives `prone` or `unconscious`
--- (e.g. shoved prone, tripped, put to sleep, or fainted without a direct damage blow).
function M.resolve_condition_drop(seq, condition)
    if condition == "unconscious" then
        return {
            { move = "death_collapse", priority = 1, sfx = "body_fall_crumple", vfx = "dust_puff" },
            { move = "knockdown", priority = 2, sfx = "body_fall_heavy", vfx = "dust_puff" },
        }
    end
    if condition == "prone" then
        local pick = (seq * 7919) % 2
        if pick == 0 then
            return {
                { move = "knockdown", priority = 1, sfx = "body_fall_heavy", vfx = "dust_puff" },
                { move = "death_collapse", priority = 2, sfx = "body_fall_crumple", vfx = "dust_puff" },
            }
        end
        return {
            { move = "death_collapse", priority = 1, sfx = "body_fall_crumple", vfx = "dust_puff" },
            { move = "knockdown", priority = 2, sfx = "body_fall_heavy", vfx = "dust_puff" },
        }
    end
    return {}
end

return M

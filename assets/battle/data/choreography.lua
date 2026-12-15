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
-- Rule schema:
--   M.RULES[action_kind][outcome][profile] = {
--       { kind = "parry"|"dodge"|"hit", lead_offset_ms = <int> },
--       ...
--   }
-- Sound and VFX cues live in `assets/battle/audio/manifest.json` and `assets/battle/vfx/manifest.json`
-- (single authoritative surfaces; choreography owns motion pairing and timing only).
M.RULES = {
    melee = {
        miss = {
            -- Sword-and-shield fighters strongly prefer crisp parries/blocks; only fall back to
            -- dodge if no parry clip answers the incoming attack line.
            shield = {
                { kind = "parry", lead_offset_ms = 0 },
                { kind = "dodge", lead_offset_ms = 0 },
            },
            -- Heavy armored / two-handed fighters favor parrying and blade deflections.
            heavy = {
                { kind = "parry", lead_offset_ms = 0 },
                { kind = "dodge", lead_offset_ms = 0 },
            },
            -- Light/nimble fighters duck and sidestep first, parrying only if no dodge fits.
            agile = {
                { kind = "dodge", lead_offset_ms = 0 },
                { kind = "parry", lead_offset_ms = 0 },
            },
            default = {
                { kind = "parry", lead_offset_ms = 0 },
                { kind = "dodge", lead_offset_ms = 0 },
            },
        },
        hit = {
            default = {
                { kind = "stagger", min_hp_share = 0.22 },
                { kind = "flinch", min_hp_share = 0.0 },
            },
        },
        critical = {
            default = {
                { kind = "stagger", min_hp_share = 0.0 },
            },
        },
    },
    ranged = {
        miss = {
            shield = {
                { kind = "parry", lead_offset_ms = 0 },
                { kind = "dodge", lead_offset_ms = -40 },
            },
            default = {
                { kind = "dodge", lead_offset_ms = -40 },
                { kind = "parry", lead_offset_ms = 0 },
            },
        },
    },
    spell = {
        miss = {
            default = {
                { kind = "dodge", lead_offset_ms = -40 },
                { kind = "parry", lead_offset_ms = 0 },
            },
        },
    },
    grapple = {
        miss = {
            default = {
                { kind = "dodge", lead_offset_ms = -20 },
                { kind = "parry", lead_offset_ms = 0 },
            },
        },
        hit = {
            default = {
                { kind = "flinch", move = "flinch", direction = "front" },
            },
        },
    },
    shove = {
        miss = {
            default = {
                { kind = "dodge", lead_offset_ms = -20 },
                { kind = "parry", lead_offset_ms = 0 },
            },
        },
        hit = {
            default = {
                { kind = "stagger", move = "stagger", direction = "front" },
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
                }
            end
        end
        for i = 0, #group - 1 do
            choices[#choices + 1] = group[(math.floor(pick / 13) + i) % #group + 1]
        end
    end

    -- Guaranteed fallback: never leave a miss without a defender block or dodge.
    -- `host.motion.moves` takes MotionKind ("defense"), not answer.kind ("parry"/"dodge").
    if #choices == 0 then
        local moves = host.motion.moves(defender_class, "defense") or {}
        for i = 0, #moves - 1 do
            local move = moves[(math.floor(pick / 13) + i) % #moves + 1]
            choices[#choices + 1] = {
                move = move,
                priority = 1,
                delay_ms = 0,
            }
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
            { move = "knockdown", priority = 1 },
            { move = "death_collapse", priority = 2 },
        }
    end
    return {
        { move = "death_collapse", priority = 1 },
        { move = "knockdown", priority = 2 },
    }
end

--- Resolve a condition pose/reaction when a standing creature receives a major condition
--- (`prone`, `unconscious`, `paralyzed`, `stunned`, `petrified`, `restrained`, `frightened`).
--- Immobilising conditions (`paralyzed`, `stunned`, `petrified`) loop until `condition_removed`.
function M.resolve_condition_drop(seq, condition)
    if condition == "unconscious" then
        return {
            { move = "death_collapse", priority = 1 },
            { move = "knockdown", priority = 2 },
        }
    end
    if condition == "prone" then
        -- Living prone fighters use knockdown (never death_collapse, which reads as dead).
        return {
            { move = "knockdown", priority = 1 },
        }
    end
    if condition == "paralyzed" or condition == "petrified" then
        return {
            { move = "restrained", priority = 1, loop = true },
            { move = "stunned", priority = 2, loop = true },
            { move = "stagger_front", priority = 3, loop = true },
        }
    end
    if condition == "stunned" then
        return {
            { move = "stunned", priority = 1, loop = true },
            { move = "stagger_front", priority = 2, loop = true },
        }
    end
    if condition == "restrained" then
        return {
            { move = "restrained", priority = 1, loop = true },
            { move = "flinch_front", priority = 2 },
        }
    end
    if condition == "frightened" then
        return {
            { move = "cower", priority = 1 },
            { move = "flinch_front", priority = 2 },
        }
    end
    return {}
end

return M

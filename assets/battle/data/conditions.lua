-- The 15 conditions of the Rules Glossary (SRD 5.2.1 pp. 177-191), as data the rules read.
-- attacks_against / attacks_made name how attack rolls change (enums below);
-- auto_fail_saves lists abilities whose saving throws fail automatically.
--
-- attacks_against: "advantage" | "advantage_within_5_else_disadvantage" | "disadvantage_unless_seen"
-- attacks_made:    "advantage_unless_seen" | "disadvantage" | "disadvantage_if_source_visible" |
--                  "disadvantage_unless_target_is_source"

local M = {}

M.conditions = {
    blinded = { page = 177, cant_see = true, attacks_against = "advantage", attacks_made = "disadvantage" },
    charmed = { page = 178, cant_attack_source = true },
    deafened = { page = 180 },
    exhaustion = { page = 181, leveled = true, d20_penalty_per_level = 2, speed_penalty_per_level = 5, dies_at = 6 },
    frightened = { page = 182, attacks_made = "disadvantage_if_source_visible", checks = "disadvantage_if_source_visible",
                   cant_approach_source = true },
    grappled = { page = 182, speed_zero = true, attacks_made = "disadvantage_unless_target_is_source" },
    incapacitated = { page = 183, no_actions = true, breaks_concentration = true, initiative = "disadvantage" },
    invisible = { page = 184, initiative = "advantage", attacks_against = "disadvantage_unless_seen",
                  attacks_made = "advantage_unless_seen" },
    paralyzed = { page = 185, implies = { "incapacitated" }, speed_zero = true, auto_fail_saves = { "str", "dex" },
                  attacks_against = "advantage", auto_critical_within = 5 },
    petrified = { page = 186, implies = { "incapacitated" }, speed_zero = true, attacks_against = "advantage",
                  auto_fail_saves = { "str", "dex" }, resist_all_damage = true, condition_immunities = { "poisoned" } },
    poisoned = { page = 186, attacks_made = "disadvantage", checks = "disadvantage" },
    prone = { page = 186, attacks_made = "disadvantage", attacks_against = "advantage_within_5_else_disadvantage",
              crawls = true },
    restrained = { page = 187, speed_zero = true, attacks_against = "advantage", attacks_made = "disadvantage",
                   dex_saves = "disadvantage" },
    stunned = { page = 189, implies = { "incapacitated" }, auto_fail_saves = { "str", "dex" },
                attacks_against = "advantage" },
    unconscious = { page = 190, implies = { "incapacitated", "prone" }, speed_zero = true,
                    attacks_against = "advantage", auto_fail_saves = { "str", "dex" }, auto_critical_within = 5,
                    drops_held = true },
}

-- Other states kept in the Conditions component so the page can show them. They are not SRD
-- conditions; each names the rule that creates it.
M.statuses = {
    dead = "Dropping to 0 Hit Points (p. 17)",
    stable = "Stabilizing a Character (p. 18)",
    dodging = "Dodge action (p. 181)",
    hidden = "Hide action (p. 183): hidden creatures also have the Invisible condition",
    readied = "Ready action (p. 186)",
    slowed = "Slow mastery (p. 90)",
    sapped = "Sap mastery (p. 90)",
    vexed = "Vex mastery (p. 90), on the marked target",
    helped = "Help action (p. 182), on the distracted enemy",
    guided = "Guiding Bolt (p. 138), on the target",
    chilled = "Ray of Frost (p. 157)",
    blessed = "Bless (p. 113)",
    shield_of_faith = "Shield of Faith (p. 162)",
    shielded = "Shield (p. 161)",
    aided = "Aid (p. 107)",
    concentrating = "Concentration (p. 179), on the caster",
    spirit_guardians = "Spirit Guardians (p. 164), on the caster",
    spiritual_weapon = "Spiritual Weapon (p. 165), on the caster",
    knocked_out = "Knocking Out a Creature (p. 17)",
    baned = "Bane (p. 112)",
    commanded = "Command (p. 116), the word it follows on its next turn",
    fog_cloud = "Fog Cloud (p. 133), on the caster: the Sphere of fog",
    guidance = "Guidance (p. 138)",
    hunters_mark = "Hunter's Mark (p. 141), on the marked creature",
    resisting = "Resistance (p. 158)",
    sanctuary = "Sanctuary (p. 159), on the warded creature",
    shillelagh = "Shillelagh (p. 162), on the caster",
    dazed = "Cunning Strike Daze (p. 63): with `one_thing = true`, only one of move, action, Bonus Action",
}

return M

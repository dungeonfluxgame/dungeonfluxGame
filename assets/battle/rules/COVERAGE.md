# Battle rules coverage (SRD 5.2.1)

Every SRD item with its page, the module that runs it, its tests and its status. An item is `done`
only when its tests pass (`development/battle-lua-test.sh`); `pending` means its tests are
placeholders; `needs core: <request>` names the missing core support. Owners keep their own
section current (planning/battle-lua.md, "Testing").

## General rules (C)

| Item | SRD page | Module | Tests | Status |
|---|---|---|---|---|
| Ability checks, saving throws, Advantage/Disadvantage, d20 tests; D20 Test penalties | pp. 6-8 | rules/dice.lua, rules/saves.lua, rules/attack.lua | attack_test.lua, conditions_test.lua | done |
| Initiative, surprise, turn order, rounds; hook after the order is set | p. 13, p. 189 | rules/initiative.lua, rules/turn.lua | turn_test.lua (15), features_test.lua | done |
| Actions: Attack, Dash, Disengage, Dodge, Help, Hide, Ready, Search, Magic, Utilize, Influence, Study | pp. 180-187 | rules/actions.lua | actions_test.lua (11), reaction_test.lua (12) | done |
| Bonus Actions, Reactions, one Reaction per round | pp. 9-10, 15 | rules/turn.lua, rules/reactions.lua | reaction_test.lua (12) | done |
| Movement, difficult terrain, squeezing, heights and falling | pp. 14-15, 181 | rules/movement.lua, data/movement.lua | movement_test.lua (19), terrain_test.lua (10), level_grid_test.lua (2) | done |
| Fly Speed, Swim Speed and swimming (water from the encounter until the host reports it) | pp. 14, 189 | rules/movement.lua, rules/grid.lua | movement_test.lua | done |
| Grappled: dragging the grappled creature (extra foot per foot), escape, release | pp. 181-182 | rules/movement.lua, rules/actions.lua | movement_test.lua, actions_test.lua | done |
| Forced movement (Push, Pull, Shove), falls from forced movement | pp. 90, 181, 186 | rules/movement.lua | terrain_test.lua, weapons/mastery_test.lua, attack_test.lua | done |
| Opportunity Attacks; Disengage; agile and flyby traits; moved without its own movement | p. 15 | rules/reactions.lua | reaction_test.lua (12), movement_test.lua | done |
| Attack rolls, cover, range, unseen targets, line of sight; senses; zones that block sight or give cover | pp. 15-16, 177 | rules/attack.lua, rules/sight.lua, rules/grid.lua | attack_test.lua (37), sight_test.lua (6), weapons/ranged_test.lua | done |
| Armor Class: worn armor, base AC from statuses (Mage Armor), AC floor (Barkskin), AC penalties | p. 177 | rules/attack.lua, rules/sheet.lua, data/armor.lua | attack_test.lua, sheet_test.lua | done |
| Damage, critical hits, Resistance, Vulnerability, Immunity, Temporary Hit Points | pp. 16-18 | rules/damage.lua | damage_test.lua (16) | done |
| Dropping to 0 HP, Death Saving Throws, stabilizing, knocking out, death | pp. 17-18 | rules/damage.lua, rules/death.lua | death_test.lua (7), features_test.lua | done |
| Healing; no-healing statuses | p. 18 | rules/damage.lua | damage_test.lua | done |
| Conditions (all 15) and status instances with durations; ends when the source is Incapacitated or dies | pp. 177-191 | rules/conditions.lua, data/conditions.lua | conditions_test.lua (14), features_test.lua | done |
| Vision and light: dim light, darkness, darkvision, heavily obscured areas | pp. 12, 183 | rules/sight.lua | sight_test.lua (6), zones_test.lua | done |
| Areas of effect (Cone, Cube, Cylinder, Emanation, Line, Sphere) | p. 9 | rules/area.lua | area_test.lua (13) | done |
| Concentration; a feature keeping it through damage | p. 179 | rules/concentration.lua | spells_test.lua, features_test.lua | done |
| Spellcasting engine: slots, one slot per turn, components, ranges, saves, attacks | pp. 104-106 | rules/spells.lua (G) | spells_test.lua (42) | done |
| Feature hook dispatcher, statuses that carry hooks, limited uses, recharge and rests | p. 186 | rules/features/init.lua | features_test.lua (44) | done |
| Where the core calls spell code (smite window, damage and fall reactions, spell reaction offers, death round, spawn, Time Stop) | - | rules/attack.lua, rules/damage.lua, rules/movement.lua, rules/reactions.lua, rules/init.lua | spell_hooks_test.lua | done |
| Hero stats from builds, levels 1-20; character sheets | pp. 46-80 | rules/stats.lua, rules/sheet.lua | stats_test.lua (16), sheet_test.lua | done |
| Stat-block saving-throw actions, Recharge, X/Day; push, second failure, automatic success, excluded types; pull (Reel), Multiattack `also` / `replace_one` / uses, sequences, each enemy, trait and target-condition needs, kill threshold, drain, teleport; `needs` data left unrun (Create Whirlwind, Toxic Ink) | p. 254 | rules/monster_actions.lua | monster_actions_test.lua (19), monsters/cr_5_8_test.lua, monsters/cr_9_plus_test.lua | done |
| Legendary Actions, lair uses | p. 255 | rules/legendary.lua | legendary_test.lua (4) | done |
| Monster Spellcasting (at will, X/Day each) | p. 254 | rules/stats.lua | stats_test.lua | done |
| Riders on hits and failed saves (conditions, repeat saves, max HP reduction, attach, push/pull, exhaustion, status riders) | p. 254 | rules/attack.lua | attack_test.lua, monster_actions_test.lua | done |
| Spell tokens: no space, not targetable, not in the fight | - | rules/grid.lua, rules/area.lua, rules/attack.lua, rules/outcome.lua | attack_test.lua | done |
| Underwater combat (Impeded Weapons) | p. 16 | - | - | not modelled |

## Weapons (C)

| Item | SRD page | Module | Tests | Status |
|---|---|---|---|---|
| Weapon properties: Ammunition, Finesse, Heavy, Light, Loading, Range, Reach, Thrown, Two-Handed, Versatile | p. 89 | rules/attack.lua, rules/stats.lua, data/weapons.lua | weapons/melee_test.lua (25), weapons/ranged_test.lua (39) | done |
| Weapon proficiency by class | pp. 46-80 | rules/stats.lua, data/training.lua | weapons/melee_test.lua, stats_test.lua | done |
| Weapon Mastery: Cleave, Graze, Nick, Push, Sap, Slow, Topple, Vex | p. 90 | rules/attack.lua, rules/actions.lua | weapons/mastery_test.lua (35) | done |
| Unarmed Strike (damage, grapple, shove) | p. 191 | rules/stats.lua, rules/actions.lua | actions_test.lua, terrain_test.lua | done |

## Classes, species and feats (E)

E merges one row per feature here (artifacts/tmp/battle-splat/PATTERN-classes.md, "COVERAGE rows").

## Spells (F)

230 spells: done 165, pending 41, untested 24.

| Spell | SRD page | Data | Tests | Status |
|---|---|---|---|---|
| Acid Splash | p. 107 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Chill Touch | p. 115 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Eldritch Blast | p. 127 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Fire Bolt | p. 132 | `data/spells/level0.lua` | 1 tests in `rules/tests/spells/level0_test.lua` | done |
| Guidance | p. 138 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Poison Spray | p. 153 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Produce Flame | p. 156 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Ray of Frost | p. 157 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Resistance | p. 158 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Sacred Flame | p. 159 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Shillelagh | p. 162 | `data/spells/level0.lua` | 3 tests in `rules/tests/spells/level0_test.lua` | done |
| Shocking Grasp | p. 162 | `data/spells/level0.lua` | 1 tests in `rules/tests/spells/level0_test.lua` | done |
| Sorcerous Burst | p. 163 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Spare the Dying | p. 163 | `data/spells/level0.lua` | 1 tests in `rules/tests/spells/level0_test.lua` | done |
| Starry Wisp | p. 165 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| True Strike | p. 171 | `data/spells/level0.lua` | 2 tests in `rules/tests/spells/level0_test.lua` | done |
| Vicious Mockery | p. 171 | `data/spells/level0.lua` | 3 tests in `rules/tests/spells/level0_test.lua` | done |
| Animal Friendship | p. 107 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Bane | p. 112 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Bless | p. 113 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Burning Hands | p. 114 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Charm Person | p. 115 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Chromatic Orb | p. 115 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Color Spray | p. 116 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Command | p. 116 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Cure Wounds | p. 121 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Dissonant Whispers | p. 124 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Divine Favor | p. 125 | `data/spells/level1_a_l.lua` | 1 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Divine Smite | p. 125 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Ensnaring Strike | p. 128 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Entangle | p. 128 | `data/spells/level1_a_l.lua` | 1 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Expeditious Retreat | p. 129 | `data/spells/level1_a_l.lua` | 0 tests in `rules/tests/spells/level1_a_l_test.lua` | untested |
| Faerie Fire | p. 129 | `data/spells/level1_a_l.lua` | 1 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| False Life | p. 129 | `data/spells/level1_a_l.lua` | 1 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Feather Fall | p. 130 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Fog Cloud | p. 133 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Grease | p. 137 | `data/spells/level1_a_l.lua` | 1 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Guiding Bolt | p. 138 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Healing Word | p. 139 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Hellish Rebuke | p. 140 | `data/spells/level1_a_l.lua` | 4 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Heroism | p. 140 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | pending |
| Hex | p. 140 | `data/spells/level1_a_l.lua` | 1 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Hideous Laughter | p. 140 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Hunter's Mark | p. 141 | `data/spells/level1_a_l.lua` | 1 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Ice Knife | p. 141 | `data/spells/level1_a_l.lua` | 3 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Inflict Wounds | p. 143 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | done |
| Jump | p. 143 | `data/spells/level1_a_l.lua` | 0 tests in `rules/tests/spells/level1_a_l_test.lua` | untested |
| Longstrider | p. 145 | `data/spells/level1_a_l.lua` | 2 tests in `rules/tests/spells/level1_a_l_test.lua` | pending |
| Mage Armor | p. 145 | `data/spells/level1_m_z.lua` | 2 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Magic Missile | p. 146 | `data/spells/level1_m_z.lua` | 5 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Protection from Evil and Good | p. 157 | `data/spells/level1_m_z.lua` | 3 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Ray of Sickness | p. 158 | `data/spells/level1_m_z.lua` | 3 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Sanctuary | p. 159 | `data/spells/level1_m_z.lua` | 3 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Searing Smite | p. 160 | `data/spells/level1_m_z.lua` | 3 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Shield | p. 161 | `data/spells/level1_m_z.lua` | 4 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Shield of Faith | p. 162 | `data/spells/level1_m_z.lua` | 2 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Sleep | p. 163 | `data/spells/level1_m_z.lua` | 3 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Thunderwave | p. 169 | `data/spells/level1_m_z.lua` | 2 tests in `rules/tests/spells/level1_m_z_test.lua` | done |
| Acid Arrow | p. 107 | `data/spells/level2_a_l.lua` | 5 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Aid | p. 107 | `data/spells/level2_a_l.lua` | 3 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Alter Self | p. 107 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | pending |
| Barkskin | p. 112 | `data/spells/level2_a_l.lua` | 3 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Blindness/Deafness | p. 113 | `data/spells/level2_a_l.lua` | 3 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Blur | p. 114 | `data/spells/level2_a_l.lua` | 3 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Calm Emotions | p. 114 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | pending |
| Darkness | p. 122 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Dragon's Breath | p. 126 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | pending |
| Enhance Ability | p. 127 | `data/spells/level2_a_l.lua` | 3 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Enlarge/Reduce | p. 127 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | pending |
| Find Steed | p. 130 | `data/spells/level2_a_l.lua` | 0 tests in `rules/tests/spells/level2_a_l_test.lua` | untested |
| Flame Blade | p. 132 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | pending |
| Flaming Sphere | p. 132 | `data/spells/level2_a_l.lua` | 6 tests in `rules/tests/spells/level2_a_l_test.lua` | pending |
| Gust of Wind | p. 138 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Heat Metal | p. 139 | `data/spells/level2_a_l.lua` | 3 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Hold Person | p. 141 | `data/spells/level2_a_l.lua` | 3 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Invisibility | p. 143 | `data/spells/level2_a_l.lua` | 3 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Lesser Restoration | p. 144 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | done |
| Levitate | p. 144 | `data/spells/level2_a_l.lua` | 2 tests in `rules/tests/spells/level2_a_l_test.lua` | pending |
| Misty Step | p. 150 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | done |
| Magic Weapon | p. 146 | `data/spells/level2_m_z.lua` | 5 tests in `rules/tests/spells/level2_m_z_test.lua` | done |
| Mind Spike | p. 149 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Mirror Image | p. 150 | `data/spells/level2_m_z.lua` | 6 tests in `rules/tests/spells/level2_m_z_test.lua` | done |
| Moonbeam | p. 150 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Pass without Trace | p. 151 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Phantasmal Force | p. 151 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Protection from Poison | p. 157 | `data/spells/level2_m_z.lua` | 5 tests in `rules/tests/spells/level2_m_z_test.lua` | done |
| Ray of Enfeeblement | p. 157 | `data/spells/level2_m_z.lua` | 3 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Scorching Ray | p. 159 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | done |
| See Invisibility | p. 160 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Shatter | p. 161 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Shining Smite | p. 162 | `data/spells/level2_m_z.lua` | 3 tests in `rules/tests/spells/level2_m_z_test.lua` | done |
| Silence | p. 162 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Spider Climb | p. 164 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Spike Growth | p. 164 | `data/spells/level2_m_z.lua` | 3 tests in `rules/tests/spells/level2_m_z_test.lua` | done |
| Spiritual Weapon | p. 165 | `data/spells/level2_m_z.lua` | 10 tests in `rules/tests/spells/level2_m_z_test.lua` | done |
| Suggestion | p. 166 | `data/spells/level2_m_z.lua` | 2 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Warding Bond | p. 173 | `data/spells/level2_m_z.lua` | 5 tests in `rules/tests/spells/level2_m_z_test.lua` | pending |
| Web | p. 174 | `data/spells/level2_m_z.lua` | 0 tests in `rules/tests/spells/level2_m_z_test.lua` | untested |
| Beacon of Hope | p. 112 | `data/spells/level3_a_l.lua` | 3 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Bestow Curse | p. 112 | `data/spells/level3_a_l.lua` | 5 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Blink | p. 113 | `data/spells/level3_a_l.lua` | 2 tests in `rules/tests/spells/level3_a_l_test.lua` | pending |
| Call Lightning | p. 114 | `data/spells/level3_a_l.lua` | 3 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Conjure Animals | p. 117 | `data/spells/level3_a_l.lua` | 3 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Counterspell | p. 120 | `data/spells/level3_a_l.lua` | 3 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Dispel Magic | p. 124 | `data/spells/level3_a_l.lua` | 3 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Fear | p. 130 | `data/spells/level3_a_l.lua` | 6 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Fireball | p. 131 | `data/spells/level3_a_l.lua` | 4 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Fly | p. 133 | `data/spells/level3_a_l.lua` | 3 tests in `rules/tests/spells/level3_a_l_test.lua` | pending |
| Gaseous Form | p. 134 | `data/spells/level3_a_l.lua` | 4 tests in `rules/tests/spells/level3_a_l_test.lua` | pending |
| Haste | p. 139 | `data/spells/level3_a_l.lua` | 4 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Hypnotic Pattern | p. 141 | `data/spells/level3_a_l.lua` | 3 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Lightning Bolt | p. 144 | `data/spells/level3_a_l.lua` | 3 tests in `rules/tests/spells/level3_a_l_test.lua` | done |
| Mass Healing Word | p. 148 | `data/spells/level3_m_z.lua` | 3 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Revivify | p. 159 | `data/spells/level3_m_z.lua` | 3 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Slow | p. 163 | `data/spells/level3_m_z.lua` | 4 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Sleet Storm | p. 163 | `data/spells/level3_m_z.lua` | 3 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Spirit Guardians | p. 164 | `data/spells/level3_m_z.lua` | 4 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Stinking Cloud | p. 165 | `data/spells/level3_m_z.lua` | 3 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Vampiric Touch | p. 171 | `data/spells/level3_m_z.lua` | 4 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Wind Wall | p. 174 | `data/spells/level3_m_z.lua` | 3 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Protection from Energy | p. 157 | `data/spells/level3_m_z.lua` | 2 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Plant Growth | p. 153 | `data/spells/level3_m_z.lua` | 2 tests in `rules/tests/spells/level3_m_z_test.lua` | done |
| Aura of Life | p. 111 | `data/spells/level4.lua` | 1 tests in `rules/tests/spells/level4_test.lua` | pending |
| Banishment | p. 112 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Black Tentacles | p. 113 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Blight | p. 113 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Charm Monster | p. 114 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Compulsion | p. 117 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Confusion | p. 117 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Conjure Minor Elementals | p. 118 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Conjure Woodland Beings | p. 118 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Control Water | p. 119 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | pending |
| Death Ward | p. 122 | `data/spells/level4.lua` | 3 tests in `rules/tests/spells/level4_test.lua` | done |
| Dimension Door | p. 123 | `data/spells/level4.lua` | 1 tests in `rules/tests/spells/level4_test.lua` | done |
| Dominate Beast | p. 125 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Faithful Hound | p. 129 | `data/spells/level4.lua` | 10 tests in `rules/tests/spells/level4_test.lua` | done |
| Fire Shield | p. 132 | `data/spells/level4.lua` | 3 tests in `rules/tests/spells/level4_test.lua` | done |
| Freedom of Movement | p. 134 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Giant Insect | p. 135 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | pending |
| Greater Invisibility | p. 137 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Guardian of Faith | p. 137 | `data/spells/level4.lua` | 4 tests in `rules/tests/spells/level4_test.lua` | done |
| Ice Storm | p. 141 | `data/spells/level4.lua` | 2 tests in `rules/tests/spells/level4_test.lua` | done |
| Phantasmal Killer | p. 152 | `data/spells/level4.lua` | 3 tests in `rules/tests/spells/level4_test.lua` | done |
| Polymorph | p. 153 | `data/spells/level4.lua` | 4 tests in `rules/tests/spells/level4_test.lua` | done |
| Resilient Sphere | p. 158 | `data/spells/level4.lua` | 1 tests in `rules/tests/spells/level4_test.lua` | done |
| Stoneskin | p. 165 | `data/spells/level4.lua` | 3 tests in `rules/tests/spells/level4_test.lua` | done |
| Vitriolic Sphere | p. 172 | `data/spells/level4.lua` | 3 tests in `rules/tests/spells/level4_test.lua` | done |
| Wall of Fire | p. 172 | `data/spells/level4.lua` | 5 tests in `rules/tests/spells/level4_test.lua` | done |
| Animate Objects | p. 108 | `data/spells/level5.lua` | 0 tests in `rules/tests/spells/level5_test.lua` | untested |
| Antilife Shell | p. 109 | `data/spells/level5.lua` | 1 tests in `rules/tests/spells/level5_test.lua` | pending |
| Arcane Hand | p. 110 | `data/spells/level5.lua` | 13 tests in `rules/tests/spells/level5_test.lua` | done |
| Cloudkill | p. 116 | `data/spells/level5.lua` | 3 tests in `rules/tests/spells/level5_test.lua` | done |
| Cone of Cold | p. 117 | `data/spells/level5.lua` | 2 tests in `rules/tests/spells/level5_test.lua` | done |
| Conjure Elemental | p. 118 | `data/spells/level5.lua` | 7 tests in `rules/tests/spells/level5_test.lua` | done |
| Contagion | p. 119 | `data/spells/level5.lua` | 2 tests in `rules/tests/spells/level5_test.lua` | done |
| Dispel Evil and Good | p. 124 | `data/spells/level5.lua` | 1 tests in `rules/tests/spells/level5_test.lua` | pending |
| Dominate Person | p. 126 | `data/spells/level5.lua` | 3 tests in `rules/tests/spells/level5_test.lua` | done |
| Flame Strike | p. 132 | `data/spells/level5.lua` | 1 tests in `rules/tests/spells/level5_test.lua` | pending |
| Greater Restoration | p. 137 | `data/spells/level5.lua` | 2 tests in `rules/tests/spells/level5_test.lua` | done |
| Hold Monster | p. 140 | `data/spells/level5.lua` | 3 tests in `rules/tests/spells/level5_test.lua` | done |
| Insect Plague | p. 143 | `data/spells/level5.lua` | 3 tests in `rules/tests/spells/level5_test.lua` | done |
| Mass Cure Wounds | p. 147 | `data/spells/level5.lua` | 2 tests in `rules/tests/spells/level5_test.lua` | done |
| Mislead | p. 150 | `data/spells/level5.lua` | 6 tests in `rules/tests/spells/level5_test.lua` | done |
| Modify Memory | p. 150 | `data/spells/level5.lua` | 2 tests in `rules/tests/spells/level5_test.lua` | done |
| Summon Dragon | p. 166 | `data/spells/level5.lua` | 0 tests in `rules/tests/spells/level5_test.lua` | untested |
| Telekinesis | p. 167 | `data/spells/level5.lua` | 3 tests in `rules/tests/spells/level5_test.lua` | done |
| Wall of Force | p. 172 | `data/spells/level5.lua` | 2 tests in `rules/tests/spells/level5_test.lua` | done |
| Wall of Stone | p. 173 | `data/spells/level5.lua` | 2 tests in `rules/tests/spells/level5_test.lua` | done |
| Blade Barrier | p. 113 | `data/spells/level6.lua` | 3 tests in `rules/tests/spells/level6_test.lua` | pending |
| Chain Lightning | p. 114 | `data/spells/level6.lua` | 4 tests in `rules/tests/spells/level6_test.lua` | done |
| Circle of Death | p. 115 | `data/spells/level6.lua` | 3 tests in `rules/tests/spells/level6_test.lua` | done |
| Conjure Fey | p. 118 | `data/spells/level6.lua` | 6 tests in `rules/tests/spells/level6_test.lua` | done |
| Contingency | p. 119 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Create Undead | p. 121 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Disintegrate | p. 124 | `data/spells/level6.lua` | 2 tests in `rules/tests/spells/level6_test.lua` | done |
| Eyebite | p. 129 | `data/spells/level6.lua` | 2 tests in `rules/tests/spells/level6_test.lua` | pending |
| Flesh to Stone | p. 133 | `data/spells/level6.lua` | 2 tests in `rules/tests/spells/level6_test.lua` | pending |
| Forbiddance | p. 133 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Freezing Sphere | p. 134 | `data/spells/level6.lua` | 2 tests in `rules/tests/spells/level6_test.lua` | pending |
| Globe of Invulnerability | p. 136 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Harm | p. 139 | `data/spells/level6.lua` | 3 tests in `rules/tests/spells/level6_test.lua` | done |
| Heal | p. 139 | `data/spells/level6.lua` | 2 tests in `rules/tests/spells/level6_test.lua` | done |
| Irresistible Dance | p. 143 | `data/spells/level6.lua` | 2 tests in `rules/tests/spells/level6_test.lua` | done |
| Magic Jar | p. 146 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Mass Suggestion | p. 148 | `data/spells/level6.lua` | 2 tests in `rules/tests/spells/level6_test.lua` | done |
| Move Earth | p. 151 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Planar Ally | p. 152 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Programmed Illusion | p. 156 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Sunbeam | p. 166 | `data/spells/level6.lua` | 2 tests in `rules/tests/spells/level6_test.lua` | done |
| True Seeing | p. 171 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Wall of Ice | p. 172 | `data/spells/level6.lua` | 3 tests in `rules/tests/spells/level6_test.lua` | pending |
| Wall of Thorns | p. 173 | `data/spells/level6.lua` | 3 tests in `rules/tests/spells/level6_test.lua` | pending |
| Wind Walk | p. 174 | `data/spells/level6.lua` | 0 tests in `rules/tests/spells/level6_test.lua` | untested |
| Arcane Sword | p. 110 | `data/spells/level7.lua` | 9 tests in `rules/tests/spells/level7_test.lua` | done |
| Conjure Celestial | p. 118 | `data/spells/level7.lua` | 3 tests in `rules/tests/spells/level7_test.lua` | done |
| Delayed Blast Fireball | p. 122 | `data/spells/level7.lua` | 4 tests in `rules/tests/spells/level7_test.lua` | done |
| Divine Word | p. 125 | `data/spells/level7.lua` | 7 tests in `rules/tests/spells/level7_test.lua` | done |
| Etherealness | p. 128 | `data/spells/level7.lua` | 0 tests in `rules/tests/spells/level7_test.lua` | untested |
| Finger of Death | p. 131 | `data/spells/level7.lua` | 7 tests in `rules/tests/spells/level7_test.lua` | done |
| Fire Storm | p. 132 | `data/spells/level7.lua` | 4 tests in `rules/tests/spells/level7_test.lua` | done |
| Forcecage | p. 134 | `data/spells/level7.lua` | 0 tests in `rules/tests/spells/level7_test.lua` | untested |
| Plane Shift | p. 153 | `data/spells/level7.lua` | 0 tests in `rules/tests/spells/level7_test.lua` | untested |
| Prismatic Spray | p. 154 | `data/spells/level7.lua` | 0 tests in `rules/tests/spells/level7_test.lua` | untested |
| Project Image | p. 156 | `data/spells/level7.lua` | 0 tests in `rules/tests/spells/level7_test.lua` | untested |
| Reverse Gravity | p. 159 | `data/spells/level7.lua` | 0 tests in `rules/tests/spells/level7_test.lua` | untested |
| Symbol | p. 167 | `data/spells/level7.lua` | 0 tests in `rules/tests/spells/level7_test.lua` | untested |
| Teleport | p. 168 | `data/spells/level7.lua` | 0 tests in `rules/tests/spells/level7_test.lua` | untested |
| Animal Shapes | p. 108 | `data/spells/level8.lua` | 3 tests in `rules/tests/spells/level8_test.lua` | done |
| Antimagic Field | p. 109 | `data/spells/level8.lua` | 3 tests in `rules/tests/spells/level8_test.lua` | done |
| Befuddlement | p. 112 | `data/spells/level8.lua` | 2 tests in `rules/tests/spells/level8_test.lua` | done |
| Dominate Monster | p. 125 | `data/spells/level8.lua` | 2 tests in `rules/tests/spells/level8_test.lua` | done |
| Earthquake | p. 127 | `data/spells/level8.lua` | 2 tests in `rules/tests/spells/level8_test.lua` | done |
| Holy Aura | p. 141 | `data/spells/level8.lua` | 2 tests in `rules/tests/spells/level8_test.lua` | pending |
| Incendiary Cloud | p. 142 | `data/spells/level8.lua` | 2 tests in `rules/tests/spells/level8_test.lua` | done |
| Maze | p. 148 | `data/spells/level8.lua` | 4 tests in `rules/tests/spells/level8_test.lua` | done |
| Mind Blank | p. 149 | `data/spells/level8.lua` | 2 tests in `rules/tests/spells/level8_test.lua` | done |
| Power Word Stun | p. 154 | `data/spells/level8.lua` | 4 tests in `rules/tests/spells/level8_test.lua` | done |
| Sunburst | p. 167 | `data/spells/level8.lua` | 2 tests in `rules/tests/spells/level8_test.lua` | done |
| Gate | p. 135 | `data/spells/level9.lua` | 1 tests in `rules/tests/spells/level9_test.lua` | pending |
| Meteor Swarm | p. 149 | `data/spells/level9.lua` | 2 tests in `rules/tests/spells/level9_test.lua` | done |
| Mass Heal | p. 147 | `data/spells/level9.lua` | 2 tests in `rules/tests/spells/level9_test.lua` | done |
| Power Word Heal | p. 154 | `data/spells/level9.lua` | 2 tests in `rules/tests/spells/level9_test.lua` | done |
| Power Word Kill | p. 154 | `data/spells/level9.lua` | 3 tests in `rules/tests/spells/level9_test.lua` | done |
| Prismatic Wall | p. 155 | `data/spells/level9.lua` | 1 tests in `rules/tests/spells/level9_test.lua` | pending |
| Shapechange | p. 161 | `data/spells/level9.lua` | 3 tests in `rules/tests/spells/level9_test.lua` | done |
| Storm of Vengeance | p. 165 | `data/spells/level9.lua` | 3 tests in `rules/tests/spells/level9_test.lua` | done |
| Time Stop | p. 169 | `data/spells/level9.lua` | 2 tests in `rules/tests/spells/level9_test.lua` | pending |
| True Polymorph | p. 170 | `data/spells/level9.lua` | 3 tests in `rules/tests/spells/level9_test.lua` | pending |
| Weird | p. 174 | `data/spells/level9.lua` | 3 tests in `rules/tests/spells/level9_test.lua` | done |
| Wish | p. 175 | `data/spells/level9.lua` | 2 tests in `rules/tests/spells/level9_test.lua` | pending |

## Monsters (F)

330 stat blocks: done 275, pending 55.

| Monster | SRD page | Data | Tests | Status |
|---|---|---|---|---|
| Awakened Shrub | p. 260 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Commoner | p. 275 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Shrieker Fungus | p. 286 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Homunculus | p. 299 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Lemure | p. 304 | `data/monsters/cr_0.lua` | 2 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Baboon | p. 345 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Badger | p. 345 | `data/monsters/cr_0.lua` | 2 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Bat | p. 345 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Cat | p. 346 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Crab | p. 347 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Deer | p. 347 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Eagle | p. 348 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Frog | p. 348 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Giant Fire Beetle | p. 351 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Goat | p. 355 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Hawk | p. 355 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Hyena | p. 356 | `data/monsters/cr_0.lua` | 3 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Jackal | p. 356 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Lizard | p. 357 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Octopus | p. 357 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Owl | p. 358 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Piranha | p. 358 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Rat | p. 359 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Raven | p. 359 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Scorpion | p. 360 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Seahorse | p. 361 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Spider | p. 361 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | pending |
| Vulture | p. 363 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Weasel | p. 364 | `data/monsters/cr_0.lua` | 1 tests in `rules/tests/monsters/cr_0_test.lua` | done |
| Bandit | p. 261 | `data/monsters/cr_1_8.lua` | 3 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Cultist | p. 278 | `data/monsters/cr_1_8.lua` | 2 tests in `rules/tests/monsters/cr_1_8_test.lua` | pending |
| Goblin Minion | p. 290 | `data/monsters/cr_1_8.lua` | 4 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Guard | p. 296 | `data/monsters/cr_1_8.lua` | 2 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Kobold Warrior | p. 302 | `data/monsters/cr_1_8.lua` | 6 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Giant Rat | p. 353 | `data/monsters/cr_1_8.lua` | 4 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Giant Weasel | p. 355 | `data/monsters/cr_1_8.lua` | 2 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Mastiff | p. 357 | `data/monsters/cr_1_8.lua` | 4 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Merfolk Skirmisher | p. 308 | `data/monsters/cr_1_8.lua` | 5 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Noble | p. 312 | `data/monsters/cr_1_8.lua` | 6 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Stirge | p. 329 | `data/monsters/cr_1_8.lua` | 7 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Warrior Infantry | p. 336 | `data/monsters/cr_1_8.lua` | 4 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Blood Hawk | p. 345 | `data/monsters/cr_1_8.lua` | 7 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Camel | p. 346 | `data/monsters/cr_1_8.lua` | 2 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Flying Snake | p. 348 | `data/monsters/cr_1_8.lua` | 7 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Giant Crab | p. 350 | `data/monsters/cr_1_8.lua` | 5 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Mule | p. 357 | `data/monsters/cr_1_8.lua` | 2 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Pony | p. 359 | `data/monsters/cr_1_8.lua` | 2 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Venomous Snake | p. 363 | `data/monsters/cr_1_8.lua` | 3 tests in `rules/tests/monsters/cr_1_8_test.lua` | done |
| Animated Flying Sword | p. 259 | `data/monsters/cr_1_4.lua` | 3 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Axe Beak | p. 260 | `data/monsters/cr_1_4.lua` | 2 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Blink Dog | p. 266 | `data/monsters/cr_1_4.lua` | 4 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Dretch | p. 281 | `data/monsters/cr_1_4.lua` | 4 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Violet Fungus | p. 286 | `data/monsters/cr_1_4.lua` | 4 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Goblin Warrior | p. 290 | `data/monsters/cr_1_4.lua` | 6 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Grimlock | p. 296 | `data/monsters/cr_1_4.lua` | 2 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Steam Mephit | p. 308 | `data/monsters/cr_1_4.lua` | 10 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Priest Acolyte | p. 316 | `data/monsters/cr_1_4.lua` | 6 tests in `rules/tests/monsters/cr_1_4_test.lua` | pending |
| Pseudodragon | p. 316 | `data/monsters/cr_1_4.lua` | 7 tests in `rules/tests/monsters/cr_1_4_test.lua` | pending |
| Skeleton | p. 325 | `data/monsters/cr_1_4.lua` | 4 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Sprite | p. 329 | `data/monsters/cr_1_4.lua` | 4 tests in `rules/tests/monsters/cr_1_4_test.lua` | pending |
| Zombie | p. 343 | `data/monsters/cr_1_4.lua` | 4 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Boar | p. 346 | `data/monsters/cr_1_4.lua` | 6 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Constrictor Snake | p. 346 | `data/monsters/cr_1_4.lua` | 7 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Draft Horse | p. 347 | `data/monsters/cr_1_4.lua` | 2 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Elk | p. 348 | `data/monsters/cr_1_4.lua` | 3 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Giant Badger | p. 349 | `data/monsters/cr_1_4.lua` | 4 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Giant Bat | p. 349 | `data/monsters/cr_1_4.lua` | 2 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Giant Centipede | p. 349 | `data/monsters/cr_1_4.lua` | 4 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Giant Frog | p. 351 | `data/monsters/cr_1_4.lua` | 3 tests in `rules/tests/monsters/cr_1_4_test.lua` | pending |
| Giant Lizard | p. 352 | `data/monsters/cr_1_4.lua` | 2 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Giant Owl | p. 352 | `data/monsters/cr_1_4.lua` | 5 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Giant Venomous Snake | p. 354 | `data/monsters/cr_1_4.lua` | 3 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Giant Wolf Spider | p. 355 | `data/monsters/cr_1_4.lua` | 2 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Panther | p. 358 | `data/monsters/cr_1_4.lua` | 3 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Pteranodon | p. 359 | `data/monsters/cr_1_4.lua` | 2 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Riding Horse | p. 360 | `data/monsters/cr_1_4.lua` | 2 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Swarm of Bats | p. 361 | `data/monsters/cr_1_4.lua` | 3 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Swarm of Rats | p. 362 | `data/monsters/cr_1_4.lua` | 3 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Swarm of Ravens | p. 362 | `data/monsters/cr_1_4.lua` | 3 tests in `rules/tests/monsters/cr_1_4_test.lua` | pending |
| Wolf | p. 364 | `data/monsters/cr_1_4.lua` | 6 tests in `rules/tests/monsters/cr_1_4_test.lua` | done |
| Cockatrice | p. 275 | `data/monsters/cr_1_2.lua` | 6 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Darkmantle | p. 278 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Gnoll Warrior | p. 289 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Gray Ooze | p. 293 | `data/monsters/cr_1_2.lua` | 4 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Hobgoblin Warrior | p. 298 | `data/monsters/cr_1_2.lua` | 6 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Magmin | p. 305 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Dust Mephit | p. 307 | `data/monsters/cr_1_2.lua` | 7 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Ice Mephit | p. 307 | `data/monsters/cr_1_2.lua` | 4 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Magma Mephit | p. 307 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Rust Monster | p. 320 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Sahuagin Warrior | p. 321 | `data/monsters/cr_1_2.lua` | 5 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Satyr | p. 321 | `data/monsters/cr_1_2.lua` | 7 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Scout | p. 322 | `data/monsters/cr_1_2.lua` | 4 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Shadow | p. 322 | `data/monsters/cr_1_2.lua` | 5 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Warhorse Skeleton | p. 326 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Tough | p. 332 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Troll Limb | p. 333 | `data/monsters/cr_1_2.lua` | 5 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Worg | p. 342 | `data/monsters/cr_1_2.lua` | 4 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Ape | p. 344 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Black Bear | p. 345 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Crocodile | p. 347 | `data/monsters/cr_1_2.lua` | 4 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Giant Goat | p. 351 | `data/monsters/cr_1_2.lua` | 4 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Giant Seahorse | p. 353 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Giant Wasp | p. 354 | `data/monsters/cr_1_2.lua` | 5 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Reef Shark | p. 360 | `data/monsters/cr_1_2.lua` | 2 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Swarm of Insects | p. 361 | `data/monsters/cr_1_2.lua` | 3 tests in `rules/tests/monsters/cr_1_2_test.lua` | pending |
| Warhorse | p. 364 | `data/monsters/cr_1_2.lua` | 4 tests in `rules/tests/monsters/cr_1_2_test.lua` | done |
| Animated Armor | p. 259 | `data/monsters/cr_1.lua` | 4 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Brass Dragon Wyrmling | p. 268 | `data/monsters/cr_1.lua` | 8 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Bugbear Warrior | p. 272 | `data/monsters/cr_1.lua` | 7 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Copper Dragon Wyrmling | p. 275 | `data/monsters/cr_1.lua` | 6 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Death Dog | p. 279 | `data/monsters/cr_1.lua` | 2 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Dryad | p. 282 | `data/monsters/cr_1.lua` | 8 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Ghoul | p. 288 | `data/monsters/cr_1.lua` | 7 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Goblin Boss | p. 290 | `data/monsters/cr_1.lua` | 8 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Harpy | p. 297 | `data/monsters/cr_1.lua` | 2 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Hippogriff | p. 298 | `data/monsters/cr_1.lua` | 3 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Imp | p. 300 | `data/monsters/cr_1.lua` | 5 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Pirate | p. 314 | `data/monsters/cr_1.lua` | 5 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Quasit | p. 317 | `data/monsters/cr_1.lua` | 9 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Specter | p. 327 | `data/monsters/cr_1.lua` | 6 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Sphinx of Wonder | p. 327 | `data/monsters/cr_1.lua` | 5 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Spy | p. 329 | `data/monsters/cr_1.lua` | 6 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Brown Bear | p. 346 | `data/monsters/cr_1.lua` | 5 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Dire Wolf | p. 347 | `data/monsters/cr_1.lua` | 6 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Giant Eagle | p. 350 | `data/monsters/cr_1.lua` | 3 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Giant Hyena | p. 352 | `data/monsters/cr_1.lua` | 2 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Giant Octopus | p. 352 | `data/monsters/cr_1.lua` | 4 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Giant Spider | p. 353 | `data/monsters/cr_1.lua` | 3 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Giant Toad | p. 354 | `data/monsters/cr_1.lua` | 4 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Giant Vulture | p. 354 | `data/monsters/cr_1.lua` | 6 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Lion | p. 356 | `data/monsters/cr_1.lua` | 5 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Swarm of Piranhas | p. 362 | `data/monsters/cr_1.lua` | 4 tests in `rules/tests/monsters/cr_1_test.lua` | pending |
| Tiger | p. 363 | `data/monsters/cr_1.lua` | 5 tests in `rules/tests/monsters/cr_1_test.lua` | done |
| Ogre | p. 312 | `data/monsters/cr_2.lua` | 5 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Allosaurus | p. 344 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Ankheg | p. 259 | `data/monsters/cr_2.lua` | 5 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Animated Rug of Smothering | p. 259 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Awakened Tree | p. 260 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Azer Sentinel | p. 261 | `data/monsters/cr_2.lua` | 5 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Bandit Captain | p. 261 | `data/monsters/cr_2.lua` | 5 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Berserker | p. 263 | `data/monsters/cr_2.lua` | 6 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Black Dragon Wyrmling | p. 263 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Bronze Dragon Wyrmling | p. 269 | `data/monsters/cr_2.lua` | 5 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Centaur Trooper | p. 272 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Cultist Fanatic | p. 278 | `data/monsters/cr_2.lua` | 4 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Druid | p. 282 | `data/monsters/cr_2.lua` | 4 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Ettercap | p. 284 | `data/monsters/cr_2.lua` | 6 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Gargoyle | p. 286 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Gelatinous Cube | p. 286 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Ghast | p. 287 | `data/monsters/cr_2.lua` | 5 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Gibbering Mouther | p. 288 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Green Dragon Wyrmling | p. 293 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Griffon | p. 295 | `data/monsters/cr_2.lua` | 6 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Grick | p. 295 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Hunter Shark | p. 356 | `data/monsters/cr_2.lua` | 4 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Merrow | p. 308 | `data/monsters/cr_2.lua` | 7 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Mimic | p. 308 | `data/monsters/cr_2.lua` | 5 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Ochre Jelly | p. 312 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Ogre Zombie | p. 344 | `data/monsters/cr_2.lua` | 4 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Pegasus | p. 313 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Polar Bear | p. 359 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Priest | p. 316 | `data/monsters/cr_2.lua` | 4 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Sea Hag | p. 322 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Silver Dragon Wyrmling | p. 324 | `data/monsters/cr_2.lua` | 6 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Minotaur Skeleton | p. 326 | `data/monsters/cr_2.lua` | 4 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Swarm of Venomous Snakes | p. 362 | `data/monsters/cr_2.lua` | 4 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Wererat | p. 338 | `data/monsters/cr_2.lua` | 4 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| White Dragon Wyrmling | p. 339 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Will-o'-Wisp | p. 341 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | pending |
| Giant Boar | p. 349 | `data/monsters/cr_2.lua` | 6 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Giant Constrictor Snake | p. 350 | `data/monsters/cr_2.lua` | 6 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Giant Elk | p. 351 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Plesiosaurus | p. 358 | `data/monsters/cr_2.lua` | 2 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Rhinoceros | p. 360 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Saber-Toothed Tiger | p. 360 | `data/monsters/cr_2.lua` | 3 tests in `rules/tests/monsters/cr_2_test.lua` | done |
| Basilisk | p. 262 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Bearded Devil | p. 262 | `data/monsters/cr_3_4.lua` | 6 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Black Pudding | p. 265 | `data/monsters/cr_3_4.lua` | 5 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Blue Dragon Wyrmling | p. 266 | `data/monsters/cr_3_4.lua` | 6 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Bugbear Stalker | p. 271 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Chuul | p. 273 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Couatl | p. 277 | `data/monsters/cr_3_4.lua` | 5 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Swarm of Crawling Claws | p. 278 | `data/monsters/cr_3_4.lua` | 3 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Doppelganger | p. 280 | `data/monsters/cr_3_4.lua` | 5 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Ettin | p. 284 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Ghost | p. 287 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Gold Dragon Wyrmling | p. 290 | `data/monsters/cr_3_4.lua` | 7 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Green Hag | p. 295 | `data/monsters/cr_3_4.lua` | 3 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Guard Captain | p. 296 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Hell Hound | p. 297 | `data/monsters/cr_3_4.lua` | 7 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Hobgoblin Captain | p. 299 | `data/monsters/cr_3_4.lua` | 9 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Incubus | p. 301 | `data/monsters/cr_3_4.lua` | 3 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Knight | p. 302 | `data/monsters/cr_3_4.lua` | 7 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Lamia | p. 303 | `data/monsters/cr_3_4.lua` | 5 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Manticore | p. 306 | `data/monsters/cr_3_4.lua` | 3 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Minotaur of Baphomet | p. 309 | `data/monsters/cr_3_4.lua` | 5 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Mummy | p. 309 | `data/monsters/cr_3_4.lua` | 3 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Nightmare | p. 311 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Owlbear | p. 313 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Phase Spider | p. 313 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Red Dragon Wyrmling | p. 318 | `data/monsters/cr_3_4.lua` | 5 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Succubus | p. 331 | `data/monsters/cr_3_4.lua` | 3 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Tough Boss | p. 332 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Vampire Familiar | p. 334 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Warrior Veteran | p. 337 | `data/monsters/cr_3_4.lua` | 3 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Wereboar | p. 338 | `data/monsters/cr_3_4.lua` | 5 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Weretiger | p. 339 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Werewolf | p. 339 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Wight | p. 341 | `data/monsters/cr_3_4.lua` | 6 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Winter Wolf | p. 342 | `data/monsters/cr_3_4.lua` | 6 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Ankylosaurus | p. 344 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Archelon | p. 344 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Elephant | p. 348 | `data/monsters/cr_3_4.lua` | 3 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Giant Scorpion | p. 353 | `data/monsters/cr_3_4.lua` | 4 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Hippopotamus | p. 355 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Killer Whale | p. 356 | `data/monsters/cr_3_4.lua` | 2 tests in `rules/tests/monsters/cr_3_4_test.lua` | done |
| Air Elemental | p. 258 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Assassin | p. 260 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Barbed Devil | p. 262 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Young Black Dragon | p. 264 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Young Brass Dragon | p. 268 | `data/monsters/cr_5_8.lua` | 6 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Young Bronze Dragon | p. 270 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Bulette | p. 272 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Chain Devil | p. 272 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Chimera | p. 273 | `data/monsters/cr_5_8.lua` | 5 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Cloaker | p. 274 | `data/monsters/cr_5_8.lua` | 5 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Young Copper Dragon | p. 276 | `data/monsters/cr_5_8.lua` | 5 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Drider | p. 281 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Earth Elemental | p. 282 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Fire Elemental | p. 284 | `data/monsters/cr_5_8.lua` | 2 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Flesh Golem | p. 285 | `data/monsters/cr_5_8.lua` | 2 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Frost Giant | p. 285 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Gladiator | p. 289 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Gorgon | p. 292 | `data/monsters/cr_5_8.lua` | 6 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Young Green Dragon | p. 293 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Half-Dragon | p. 297 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Hezrou | p. 298 | `data/monsters/cr_5_8.lua` | 2 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Hill Giant | p. 298 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Hydra | p. 300 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Invisible Stalker | p. 301 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Mage | p. 305 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Medusa | p. 306 | `data/monsters/cr_5_8.lua` | 5 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Night Hag | p. 311 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Oni | p. 312 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Otyugh | p. 313 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Pirate Captain | p. 314 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Roper | p. 320 | `data/monsters/cr_5_8.lua` | 5 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Salamander | p. 321 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Shambling Mound | p. 323 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Shield Guardian | p. 323 | `data/monsters/cr_5_8.lua` | 2 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Spirit Naga | p. 329 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Stone Giant | p. 330 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Troll | p. 333 | `data/monsters/cr_5_8.lua` | 2 tests in `rules/tests/monsters/cr_5_8_test.lua` | pending |
| Unicorn | p. 334 | `data/monsters/cr_5_8.lua` | 5 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Vampire Spawn | p. 334 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Vrock | p. 336 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Water Elemental | p. 337 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Werebear | p. 337 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Young White Dragon | p. 340 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Wraith | p. 342 | `data/monsters/cr_5_8.lua` | 2 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Wyvern | p. 343 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Xorn | p. 343 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Giant Ape | p. 349 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Giant Crocodile | p. 350 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Giant Shark | p. 353 | `data/monsters/cr_5_8.lua` | 2 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Mammoth | p. 357 | `data/monsters/cr_5_8.lua` | 2 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Triceratops | p. 363 | `data/monsters/cr_5_8.lua` | 4 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Tyrannosaurus Rex | p. 363 | `data/monsters/cr_5_8.lua` | 3 tests in `rules/tests/monsters/cr_5_8_test.lua` | done |
| Aboleth | p. 258 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Balor | p. 261 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Behir | p. 263 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Adult Black Dragon | p. 264 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Black Dragon | p. 265 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Young Blue Dragon | p. 266 | `data/monsters/cr_9_plus.lua` | 2 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult Blue Dragon | p. 266 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Blue Dragon | p. 267 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Bone Devil | p. 267 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult Brass Dragon | p. 268 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Brass Dragon | p. 269 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult Bronze Dragon | p. 270 | `data/monsters/cr_9_plus.lua` | 8 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Bronze Dragon | p. 271 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Clay Golem | p. 274 | `data/monsters/cr_9_plus.lua` | 2 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Cloud Giant | p. 275 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult Copper Dragon | p. 276 | `data/monsters/cr_9_plus.lua` | 8 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Copper Dragon | p. 277 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Deva | p. 279 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Djinni | p. 280 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Dragon Turtle | p. 281 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Efreeti | p. 283 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Erinyes | p. 283 | `data/monsters/cr_9_plus.lua` | 7 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Fire Giant | p. 285 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Glabrezu | p. 289 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Young Gold Dragon | p. 291 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult Gold Dragon | p. 291 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Gold Dragon | p. 292 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult Green Dragon | p. 294 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Green Dragon | p. 294 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Guardian Naga | p. 296 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Horned Devil | p. 299 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Ice Devil | p. 300 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Iron Golem | p. 302 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Kraken | p. 303 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Lich | p. 304 | `data/monsters/cr_9_plus.lua` | 8 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Archmage | p. 305 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Marilith | p. 306 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Mummy Lord | p. 309 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Nalfeshnee | p. 310 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Pit Fiend | p. 314 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Planetar | p. 315 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Purple Worm | p. 316 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Rakshasa | p. 317 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Young Red Dragon | p. 318 | `data/monsters/cr_9_plus.lua` | 2 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult Red Dragon | p. 318 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Red Dragon | p. 319 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Remorhaz | p. 319 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Roc | p. 320 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Young Silver Dragon | p. 324 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult Silver Dragon | p. 324 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient Silver Dragon | p. 325 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Solar | p. 326 | `data/monsters/cr_9_plus.lua` | 9 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Sphinx of Lore | p. 327 | `data/monsters/cr_9_plus.lua` | 8 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Sphinx of Valor | p. 328 | `data/monsters/cr_9_plus.lua` | 7 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Stone Golem | p. 330 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Storm Giant | p. 330 | `data/monsters/cr_9_plus.lua` | 5 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Tarrasque | p. 331 | `data/monsters/cr_9_plus.lua` | 8 tests in `rules/tests/monsters/cr_9_plus_test.lua` | pending |
| Treant | p. 333 | `data/monsters/cr_9_plus.lua` | 3 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Vampire | p. 335 | `data/monsters/cr_9_plus.lua` | 6 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Adult White Dragon | p. 340 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |
| Ancient White Dragon | p. 341 | `data/monsters/cr_9_plus.lua` | 4 tests in `rules/tests/monsters/cr_9_plus_test.lua` | done |

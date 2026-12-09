//! Pure-Rust combat-to-narrative integration bridge for multi-wave gauntlets and tactical battles.
//!
//! Translates typed combat feed events from the battle runtime into structured
//! [`CombatNarrativeBeat`]s, detects multi-step tactical combos, drives mid-fight
//! [`StorySurprise`](crate::StorySurprise) triggers, and updates
//! [`PlotSteeringState`](crate::PlotSteeringState) without depending on Lua or ECS internals.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::story_blueprint::{PlotSteeringState, StorySurprise};

/// One wave in a narrative-driven combat gauntlet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GauntletWave {
    /// Zero-based index in the gauntlet order.
    pub wave_index: usize,
    /// Story scene id anchored to this wave.
    pub scene_id: String,
    /// Encounter preset id in `assets/battle/scripts/encounter.lua`.
    pub preset_id: String,
    /// Human-readable wave title.
    pub title: String,
    /// Narrative opening line set before initiative is rolled.
    pub opening_beat: String,
    /// Primary boss or lieutenant name for dramatic focus.
    pub boss_name: String,
    /// In-character boss taunt delivered as the wave opens.
    pub boss_taunt: String,
    /// Optional round number on which a foreshadowed mid-fight surprise springs.
    #[serde(default)]
    pub mid_fight_twist_round: Option<u32>,
    /// Optional `StorySurprise::id` sprung on `mid_fight_twist_round`.
    #[serde(default)]
    pub mid_fight_surprise_id: Option<String>,
    /// Narrative beat spoken when the heroes clear this wave.
    pub victory_beat: String,
    /// Narrative beat spoken if the heroes fall in this wave.
    pub defeat_beat: String,
    /// Whether the heroes catch a brief breather (short rest) after clearing this wave.
    #[serde(default)]
    pub short_rest_after: bool,
}

/// Typed summary of one feed event emitted by the battle runtime.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CombatFeedEvent {
    pub seq: u64,
    pub round: u32,
    pub kind: String,
    pub actor: Option<String>,
    pub target: Option<String>,
    pub ability: Option<String>,
    pub condition: Option<String>,
    pub damage: i32,
    pub healed: i32,
    pub critical: bool,
    pub winner: Option<String>,
    pub reason: Option<String>,
}

/// Dramatic category of a narrative beat extracted from live combat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombatMomentKind {
    WaveOpening,
    CriticalHit,
    ComboTriggered,
    BossSignature,
    HeroDown,
    AllyRescued,
    Kill,
    MidFightTwist,
    WaveCleared,
    Tpk,
}

/// A structured narrative beat derived from tactical combat events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CombatNarrativeBeat {
    pub wave_index: usize,
    pub round: u32,
    pub kind: CombatMomentKind,
    pub actor: Option<String>,
    pub target: Option<String>,
    pub combo_name: Option<String>,
    pub headline: String,
    pub tactical_note: String,
    pub tension_delta: u8,
}

/// Per-wave digest state that tracks active setup conditions, focus-fire attackers, and combos.
#[derive(Debug, Clone, Default)]
pub struct CombatEventDigest {
    wave_index: usize,
    current_round: u32,
    /// Conditions recently applied to targets (`target_id -> set of condition names`).
    primed_conditions: BTreeMap<String, BTreeSet<String>>,
    /// Distinct attackers who damaged each target in the current round.
    round_attackers: BTreeMap<String, BTreeSet<String>>,
    /// Targets currently downed (`hp == 0`), so a heal on them counts as a clutch rescue.
    downed_units: BTreeSet<String>,
    /// Whether the wave's mid-fight surprise has already fired.
    twist_fired: bool,
}

impl CombatEventDigest {
    /// Starts a fresh digest for `wave_index`.
    pub fn new(wave_index: usize) -> Self {
        Self {
            wave_index,
            current_round: 1,
            ..Self::default()
        }
    }

    /// Ingests one typed [`CombatFeedEvent`], updating `steering` and returning any narrative beats
    /// triggered by that event (combos, crits, boss signatures, rescues, kills, mid-fight twists).
    pub fn ingest(
        &mut self,
        event: &CombatFeedEvent,
        wave: &GauntletWave,
        surprises: &[StorySurprise],
        steering: &mut PlotSteeringState,
    ) -> Vec<CombatNarrativeBeat> {
        let mut beats = Vec::new();
        if event.round > self.current_round {
            self.current_round = event.round;
            self.round_attackers.clear();
        }

        // Check mid-fight foreshadowed surprise trigger once we reach its round.
        if !self.twist_fired
            && let (Some(twist_round), Some(surprise_id)) = (
                wave.mid_fight_twist_round,
                wave.mid_fight_surprise_id.as_deref(),
            )
            && self.current_round >= twist_round
            && !steering.is_surprise_sprung(surprise_id)
        {
            self.twist_fired = true;
            steering.mark_surprise_sprung(surprise_id);
            steering.bump_tension(20);
            let truth_shift = surprises
                .iter()
                .find(|s| s.id == surprise_id)
                .map_or("The battlefield shifts unexpectedly!", |s| {
                    s.truth_shift.as_str()
                });
            beats.push(CombatNarrativeBeat {
                wave_index: self.wave_index,
                round: self.current_round,
                kind: CombatMomentKind::MidFightTwist,
                actor: Some(wave.boss_name.clone()),
                target: None,
                combo_name: None,
                headline: format!("Mid-fight twist in {}: {}", wave.title, truth_shift),
                tactical_note: format!(
                    "Surprise '{surprise_id}' sprung on round {}",
                    self.current_round
                ),
                tension_delta: 20,
            });
        }

        let actor = event.actor.as_deref();
        let target = event.target.as_deref();
        let ability = event.ability.as_deref();

        // Track conditions added and removed (setup for Stun/Paralyze/Prone/Grapple combos).
        if event.kind == "condition_removed" {
            if let (Some(tgt), Some(cond)) = (target, event.condition.as_deref())
                && let Some(entry) = self.primed_conditions.get_mut(tgt)
            {
                entry.remove(cond);
            }
        } else if let (Some(tgt), Some(cond)) = (target, event.condition.as_deref()) {
            let entry = match self.primed_conditions.get_mut(tgt) {
                Some(entry) => entry,
                None => self.primed_conditions.entry(tgt.to_owned()).or_default(),
            };
            if !entry.contains(cond) {
                entry.insert(cond.to_owned());
            }
            if matches!(cond, "stunned" | "paralyzed" | "grappled" | "prone") {
                steering.bump_tension(5);
            }
        }

        // Counterspell duel detection.
        if ability == Some("counterspell") || event.kind == "counterspell" {
            steering.bump_tension(10);
            beats.push(CombatNarrativeBeat {
                wave_index: self.wave_index,
                round: self.current_round,
                kind: CombatMomentKind::ComboTriggered,
                actor: event.actor.clone(),
                target: event.target.clone(),
                combo_name: Some("Arcane Counter-Duel".to_owned()),
                headline: format!(
                    "{} snaps a Counterspell across the weave!",
                    actor.unwrap_or("A caster")
                ),
                tactical_note: "Denied an enemy levelled spell with a reaction.".to_owned(),
                tension_delta: 10,
            });
        }

        // Boss signature abilities (breath weapons, fire aura, whirlwinds, death throes).
        if let Some(ab) = ability
            && is_boss_signature(ab)
            && event.actor.is_some()
        {
            steering.bump_tension(12);
            beats.push(CombatNarrativeBeat {
                wave_index: self.wave_index,
                round: self.current_round,
                kind: CombatMomentKind::BossSignature,
                actor: event.actor.clone(),
                target: event.target.clone(),
                combo_name: None,
                headline: format!(
                    "{} unleashes {}!",
                    actor.unwrap_or(&wave.boss_name),
                    humanize_id(ab)
                ),
                tactical_note: format!("High-CR signature ability '{ab}' fired."),
                tension_delta: 12,
            });
        }

        // Combo & Critical Hit detection on damage/attack/spell/feature hits.
        if event.damage > 0 {
            if let (Some(act), Some(tgt)) = (actor, target) {
                let attackers = match self.round_attackers.get_mut(tgt) {
                    Some(attackers) => attackers,
                    None => self.round_attackers.entry(tgt.to_owned()).or_default(),
                };
                if !attackers.contains(act) {
                    attackers.insert(act.to_owned());
                }

                let primed = self.primed_conditions.get(tgt);
                let stunned_or_paralyzed =
                    primed.is_some_and(|set| set.contains("stunned") || set.contains("paralyzed"));
                let prone = primed.is_some_and(|set| set.contains("prone"));
                let grappled = primed.is_some_and(|set| set.contains("grappled"));

                if ability == Some("divine_smite") && (stunned_or_paralyzed || event.critical) {
                    steering.bump_tension(12);
                    beats.push(CombatNarrativeBeat {
                        wave_index: self.wave_index,
                        round: self.current_round,
                        kind: CombatMomentKind::ComboTriggered,
                        actor: Some(act.to_owned()),
                        target: Some(tgt.to_owned()),
                        combo_name: Some("Execution Smite".to_owned()),
                        headline: format!(
                            "{act} punishes {tgt} with a devastating Execution Smite ({} dmg)!",
                            event.damage
                        ),
                        tactical_note: "Capitalized on Stun/Paralyze/Crit with Divine Smite."
                            .to_owned(),
                        tension_delta: 12,
                    });
                } else if stunned_or_paralyzed && event.damage >= 20 {
                    steering.bump_tension(8);
                    beats.push(CombatNarrativeBeat {
                        wave_index: self.wave_index,
                        round: self.current_round,
                        kind: CombatMomentKind::ComboTriggered,
                        actor: Some(act.to_owned()),
                        target: Some(tgt.to_owned()),
                        combo_name: Some("Lockdown Punish".to_owned()),
                        headline: format!(
                            "{act} hammers the stunned {tgt} for {} damage!",
                            event.damage
                        ),
                        tactical_note: "Ally capitalized on Stunned/Paralyzed setup.".to_owned(),
                        tension_delta: 8,
                    });
                } else if grappled
                    && ability.is_some_and(|a| a.contains("bite") || a.contains("swallow"))
                {
                    steering.bump_tension(10);
                    beats.push(CombatNarrativeBeat {
                        wave_index: self.wave_index,
                        round: self.current_round,
                        kind: CombatMomentKind::ComboTriggered,
                        actor: Some(act.to_owned()),
                        target: Some(tgt.to_owned()),
                        combo_name: Some("Predator's Vice".to_owned()),
                        headline: format!(
                            "{act} locks {tgt} in a grapple and sinks in {} ({} dmg)!",
                            ability.map(humanize_id).unwrap_or_default(),
                            event.damage
                        ),
                        tactical_note: "Enemy executed Grapple -> Bite/Swallow combo.".to_owned(),
                        tension_delta: 10,
                    });
                } else if prone && event.damage >= 25 {
                    steering.bump_tension(6);
                    beats.push(CombatNarrativeBeat {
                        wave_index: self.wave_index,
                        round: self.current_round,
                        kind: CombatMomentKind::ComboTriggered,
                        actor: Some(act.to_owned()),
                        target: Some(tgt.to_owned()),
                        combo_name: Some("Topple & Pummel".to_owned()),
                        headline: format!(
                            "{act} drives into the prone {tgt} for {} damage!",
                            event.damage
                        ),
                        tactical_note: "Melee advantage punish on a knocked-prone target."
                            .to_owned(),
                        tension_delta: 6,
                    });
                }
            }

            if event.critical {
                steering.bump_tension(8);
                beats.push(CombatNarrativeBeat {
                    wave_index: self.wave_index,
                    round: self.current_round,
                    kind: CombatMomentKind::CriticalHit,
                    actor: event.actor.clone(),
                    target: event.target.clone(),
                    combo_name: None,
                    headline: format!(
                        "CRITICAL HIT! {} crushes {} for {} damage!",
                        actor.unwrap_or("A combatant"),
                        target.unwrap_or("their foe"),
                        event.damage
                    ),
                    tactical_note: "Natural 20 or auto-crit landed.".to_owned(),
                    tension_delta: 8,
                });
            }
        }

        // Down / Kill / Rescue tracking.
        if event.kind == "down" || event.kind == "unconscious" {
            if let Some(tgt) = target.or(actor) {
                if !self.downed_units.contains(tgt) {
                    self.downed_units.insert(tgt.to_owned());
                }
                steering.bump_tension(15);
                beats.push(CombatNarrativeBeat {
                    wave_index: self.wave_index,
                    round: self.current_round,
                    kind: CombatMomentKind::HeroDown,
                    actor: event.actor.clone(),
                    target: Some(tgt.to_owned()),
                    combo_name: None,
                    headline: format!("{tgt} hits the stone, bleeding out!"),
                    tactical_note: "Combatant dropped to 0 HP; immediate rescue needed.".to_owned(),
                    tension_delta: 15,
                });
            }
        } else if event.kind == "heal" && event.healed > 0 {
            if let Some(tgt) = target
                && self.downed_units.remove(tgt)
            {
                steering.bump_tension(6);
                beats.push(CombatNarrativeBeat {
                    wave_index: self.wave_index,
                    round: self.current_round,
                    kind: CombatMomentKind::AllyRescued,
                    actor: event.actor.clone(),
                    target: Some(tgt.to_owned()),
                    combo_name: Some("Clutch Rescue".to_owned()),
                    headline: format!(
                        "{} pulls {} back from death's door (+{} HP)!",
                        actor.unwrap_or("A healer"),
                        tgt,
                        event.healed
                    ),
                    tactical_note: "Emergency revive kept the squad in the fight.".to_owned(),
                    tension_delta: 6,
                });
            }
        } else if event.kind == "death" || event.kind == "defeated" || event.kind == "kill" {
            if let Some(tgt) = target.or(actor) {
                self.downed_units.remove(tgt);
                self.primed_conditions.remove(tgt);
                let focus_fire = self
                    .round_attackers
                    .get(tgt)
                    .is_some_and(|set| set.len() >= 2);
                let combo_name = focus_fire.then(|| "Focus-Fire Takedown".to_owned());
                steering.bump_tension(8);
                beats.push(CombatNarrativeBeat {
                    wave_index: self.wave_index,
                    round: self.current_round,
                    kind: CombatMomentKind::Kill,
                    actor: event.actor.clone(),
                    target: Some(tgt.to_owned()),
                    combo_name,
                    headline: if focus_fire {
                        format!("Combined assault brings down {tgt}!")
                    } else {
                        format!("{tgt} falls!")
                    },
                    tactical_note: if focus_fire {
                        "Two or more allies coordinated to eliminate the threat.".to_owned()
                    } else {
                        "Threat removed from the battlefield.".to_owned()
                    },
                    tension_delta: 8,
                });
            }
        } else if event.kind == "battle_end" {
            let heroes_won = event.winner.as_deref() == Some("heroes");
            if heroes_won {
                steering.mark_encounter_resolved(&wave.preset_id);
                beats.push(CombatNarrativeBeat {
                    wave_index: self.wave_index,
                    round: self.current_round,
                    kind: CombatMomentKind::WaveCleared,
                    actor: None,
                    target: None,
                    combo_name: None,
                    headline: format!("Wave {} cleared: {}", self.wave_index + 1, wave.title),
                    tactical_note: wave.victory_beat.clone(),
                    tension_delta: 0,
                });
            } else {
                beats.push(CombatNarrativeBeat {
                    wave_index: self.wave_index,
                    round: self.current_round,
                    kind: CombatMomentKind::Tpk,
                    actor: Some(wave.boss_name.clone()),
                    target: None,
                    combo_name: None,
                    headline: format!("The party falls in {}: {}", wave.title, wave.defeat_beat),
                    tactical_note: event
                        .reason
                        .clone()
                        .unwrap_or_else(|| "heroes_defeated".to_owned()),
                    tension_delta: 25,
                });
            }
        }

        beats
    }
}

/// Cumulative record of a multi-wave combat gauntlet for narrative epilogues and telemetry.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GauntletSummary {
    pub waves_attempted: usize,
    pub waves_cleared: usize,
    pub total_rounds: u32,
    pub total_combos: usize,
    pub combo_counts: BTreeMap<String, usize>,
    pub critical_hits: usize,
    pub hero_downs: usize,
    pub clutch_rescues: usize,
    pub kills: usize,
    pub twists_sprung: usize,
    pub survived_all: bool,
    pub final_tension: u8,
}

impl GauntletSummary {
    /// Accumulates a wave's beats and round count into the gauntlet summary.
    pub fn record_wave(
        &mut self,
        rounds: u32,
        cleared: bool,
        beats: &[CombatNarrativeBeat],
        steering: &PlotSteeringState,
    ) {
        self.waves_attempted += 1;
        if cleared {
            self.waves_cleared += 1;
        }
        self.total_rounds += rounds;
        for beat in beats {
            if let Some(combo) = &beat.combo_name {
                self.total_combos += 1;
                if let Some(count) = self.combo_counts.get_mut(combo.as_str()) {
                    *count += 1;
                } else {
                    self.combo_counts.insert(combo.clone(), 1);
                }
            }
            match beat.kind {
                CombatMomentKind::CriticalHit => self.critical_hits += 1,
                CombatMomentKind::HeroDown => self.hero_downs += 1,
                CombatMomentKind::AllyRescued => self.clutch_rescues += 1,
                CombatMomentKind::Kill => self.kills += 1,
                CombatMomentKind::MidFightTwist => self.twists_sprung += 1,
                _ => {}
            }
        }
        self.final_tension = steering.tension;
    }
}

fn is_boss_signature(ability: &str) -> bool {
    matches!(
        ability,
        "acid_breath"
            | "cold_breath"
            | "lightning_breath"
            | "fire_breath"
            | "breath_weapon"
            | "whirlwind"
            | "fire_aura"
            | "death_throes"
            | "frightful_presence"
            | "flame_whip"
            | "lightning_blade"
            | "constrict"
            | "swallow"
            | "spirit_guardians"
            | "fireball"
            | "cone_of_cold"
            | "chain_lightning"
    )
}

fn humanize_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for part in id.split('_').filter(|part| !part.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::story_blueprint::SurpriseKind;

    fn sample_wave() -> GauntletWave {
        GauntletWave {
            wave_index: 0,
            scene_id: "sanctum".to_owned(),
            preset_id: "gauntlet_w1_ambush".to_owned(),
            title: "The Velvet Ambush".to_owned(),
            opening_beat: "Crossbow bolts hiss from the rafters.".to_owned(),
            boss_name: "Lord Cassian".to_owned(),
            boss_taunt: "Bleed for the Ashen Crown!".to_owned(),
            mid_fight_twist_round: Some(2),
            mid_fight_surprise_id: Some("poisoned_pact".to_owned()),
            victory_beat: "The assassins collapse; the inner doors groan open.".to_owned(),
            defeat_beat: "The silence of the sanctum claims the party.".to_owned(),
            short_rest_after: true,
        }
    }

    #[test]
    fn detects_stun_into_smite_combo_clutch_rescue_and_mid_fight_twist() {
        let wave = sample_wave();
        let surprises = vec![StorySurprise {
            id: "poisoned_pact".to_owned(),
            kind: SurpriseKind::Betrayal,
            setup_scene: "sanctum".to_owned(),
            foreshadowing: "A crimson wax seal glints on the assassin's collar.".to_owned(),
            reveal_scene: "sanctum".to_owned(),
            trigger_condition: "Round 2 begins.".to_owned(),
            truth_shift: "The ambushers were hired by the party's own patron!".to_owned(),
            affected_characters: vec!["patron".to_owned()],
        }];
        let mut steering = PlotSteeringState::default();
        let mut digest = CombatEventDigest::new(0);

        // Round 1: Monk applies Stunned -> Paladin lands Divine Smite -> Execution Smite combo!
        let stun = CombatFeedEvent {
            seq: 1,
            round: 1,
            kind: "condition".to_owned(),
            actor: Some("master_kuro".to_owned()),
            target: Some("assassin_1".to_owned()),
            ability: Some("stunning_strike".to_owned()),
            condition: Some("stunned".to_owned()),
            ..Default::default()
        };
        digest.ingest(&stun, &wave, &surprises, &mut steering);

        let smite = CombatFeedEvent {
            seq: 2,
            round: 1,
            kind: "damage".to_owned(),
            actor: Some("ser_veyra".to_owned()),
            target: Some("assassin_1".to_owned()),
            ability: Some("divine_smite".to_owned()),
            damage: 48,
            critical: true,
            ..Default::default()
        };
        let beats = digest.ingest(&smite, &wave, &surprises, &mut steering);
        assert!(
            beats
                .iter()
                .any(|b| b.combo_name.as_deref() == Some("Execution Smite"))
        );
        assert!(
            beats
                .iter()
                .any(|b| b.kind == CombatMomentKind::CriticalHit)
        );

        // Round 2: Hero goes down -> Cleric heals -> Clutch Rescue + Mid-fight Twist!
        let down = CombatFeedEvent {
            seq: 3,
            round: 2,
            kind: "down".to_owned(),
            actor: Some("assassin_2".to_owned()),
            target: Some("archmage_orion".to_owned()),
            ..Default::default()
        };
        let beats_r2 = digest.ingest(&down, &wave, &surprises, &mut steering);
        assert!(
            beats_r2
                .iter()
                .any(|b| b.kind == CombatMomentKind::MidFightTwist)
        );
        assert!(
            beats_r2
                .iter()
                .any(|b| b.kind == CombatMomentKind::HeroDown)
        );
        assert!(steering.is_surprise_sprung("poisoned_pact"));

        let heal = CombatFeedEvent {
            seq: 4,
            round: 2,
            kind: "heal".to_owned(),
            actor: Some("high_priestess_lyra".to_owned()),
            target: Some("archmage_orion".to_owned()),
            ability: Some("healing_word".to_owned()),
            healed: 22,
            ..Default::default()
        };
        let rescue_beats = digest.ingest(&heal, &wave, &surprises, &mut steering);
        assert!(
            rescue_beats
                .iter()
                .any(|b| b.kind == CombatMomentKind::AllyRescued)
        );
        assert!(
            rescue_beats
                .iter()
                .any(|b| b.combo_name.as_deref() == Some("Clutch Rescue"))
        );
    }
}

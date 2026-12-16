use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::local_journey::HeroSpecies;
use crate::tactical::{Cell, RuleError, Weapon};

use super::{CombatantSpec, Side};

/// What a combatant has spent this turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub action_used: bool,
    pub bonus_action_used: bool,
    pub reaction_used: bool,
    pub object_interaction_used: bool,
    pub movement_spent_ft: u16,
    pub dash: bool,
    pub disengaged: bool,
    pub dodging: bool,
}

/// A combatant's hit points, conditions and death saving throws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Health {
    pub hit_points: u16,
    pub maximum: u16,
    pub prone: bool,
    pub unconscious: bool,
    pub knocked_out: bool,
    pub dead: bool,
    pub stable: bool,
    pub death_successes: u8,
    pub death_failures: u8,
}

impl Health {
    /// Whether the combatant cannot act: Unconscious or dead.
    pub fn incapacitated(self) -> bool {
        self.unconscious || self.dead
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Effect {
    pub origin: u32,
    pub expires_turn: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HelpEffect {
    pub helper: u32,
    pub helper_turn_count: u32,
    pub ally: u32,
    pub target: u32,
}

/// One combatant in a battle: its spec, position, health and turn state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Combatant {
    pub(crate) spec: CombatantSpec,
    pub(crate) health: Health,
    pub(crate) budget: Budget,
    pub(crate) turn_count: u32,
    pub(crate) slow: Vec<Effect>,
    #[serde(default)]
    pub(crate) frost_chill: Vec<Effect>,
    #[serde(default)]
    pub(crate) species_uses_spent: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) regeneration_inhibited: bool,
    pub(crate) sap: Vec<Effect>,
    pub(crate) vex: Vec<(u32, u32)>,
    pub(crate) light_first: Option<Weapon>,
    pub(crate) light_used: bool,
    pub(crate) savage_used: bool,
    pub(crate) extra_attacks: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) action_surge_spent: bool,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub(crate) additional_actions: u8,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub(crate) feature_movement_ft: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) additional_dash: bool,
    pub(crate) ammunition_used: u16,
    pub(crate) recovered: bool,
    pub(crate) bolts_used: u16,
    pub(crate) weapon_counts: BTreeMap<Weapon, u16>,
    pub(crate) dropped: Vec<(Weapon, Cell)>,
    pub(crate) held: Vec<Weapon>,
    pub(crate) shield_equipped: bool,
}

fn is_zero_u8(value: &u8) -> bool {
    *value == 0
}

fn is_zero_u16(value: &u16) -> bool {
    *value == 0
}

impl Combatant {
    /// Dragonborn Breath Weapon / Goliath ancestry: PB uses per Long Rest (SRD pp.84-86).
    pub fn species_uses_remaining(&self) -> u8 {
        if matches!(
            self.spec.species,
            Some(HeroSpecies::Dragonborn | HeroSpecies::Goliath)
        ) {
            self.spec
                .fighter_level()
                .map_or(0, |level| level.proficiency_bonus())
                .saturating_sub(self.species_uses_spent)
        } else {
            0
        }
    }

    pub fn action_surge_available(&self) -> bool {
        self.spec
            .fighter_level()
            .is_some_and(|progression| progression.level() >= 2)
            && !self.action_surge_spent
    }

    pub fn additional_actions(&self) -> u8 {
        self.additional_actions
    }

    pub fn feature_movement_ft(&self) -> u16 {
        self.feature_movement_ft
    }

    pub(crate) fn spend_action(&mut self) -> Result<(), RuleError> {
        if !self.budget.action_used {
            self.budget.action_used = true;
        } else if self.additional_actions > 0 {
            self.additional_actions -= 1;
        } else {
            return Err(RuleError::ActionSpent);
        }
        Ok(())
    }

    pub fn id(&self) -> u32 {
        self.spec.id
    }

    pub fn side(&self) -> Side {
        self.spec.side
    }

    pub fn distance_to(&self, other: &Self) -> u32 {
        self.spec
            .distance_from(self.cell(), &other.spec, other.cell())
    }

    pub fn cell(&self) -> Cell {
        self.spec.cell
    }

    pub fn spec(&self) -> &CombatantSpec {
        &self.spec
    }

    /// Public conditions, without equipment or private combat statistics.
    pub fn conditions(&self) -> Vec<&'static str> {
        let mut result = Vec::new();
        for (present, name) in [
            (self.health.prone, "prone"),
            (self.health.unconscious, "unconscious"),
            (self.health.dead, "dead"),
            (self.health.stable, "stable"),
            (self.budget.dodging, "dodging"),
            (self.budget.disengaged, "disengaged"),
            (!self.slow.is_empty(), "slowed"),
            (!self.sap.is_empty(), "sapped"),
        ] {
            if present {
                result.push(name);
            }
        }
        result
    }

    pub fn health(&self) -> Health {
        self.health
    }

    pub fn budget(&self) -> Budget {
        self.budget
    }

    pub fn arrows(&self) -> u16 {
        self.spec.arrows
    }

    pub fn ammunition_used(&self) -> u16 {
        self.ammunition_used
    }

    pub fn speed_ft(&self) -> u16 {
        if self.health.incapacitated() {
            return 0;
        }
        self.spec
            .speed_ft
            .saturating_sub(if self.slow.is_empty() { 0 } else { 10 })
            .saturating_sub(if self.frost_chill.is_empty() { 0 } else { 10 })
    }

    pub fn movement_remaining_ft(&self) -> u16 {
        (self.speed_ft() * (1 + u16::from(self.budget.dash) + u16::from(self.additional_dash)))
            .saturating_sub(self.budget.movement_spent_ft)
            + self.feature_movement_ft
    }

    pub fn extra_attacks_available(&self) -> bool {
        self.extra_attacks > 0
    }

    pub fn bolts(&self) -> u16 {
        self.spec.bolts
    }

    pub fn dropped_weapons(&self) -> &[(Weapon, Cell)] {
        &self.dropped
    }

    pub fn weapon_count(&self, weapon: Weapon) -> u16 {
        self.weapon_counts.get(&weapon).copied().unwrap_or(0)
    }

    pub fn held_weapons(&self) -> &[Weapon] {
        &self.held
    }

    pub fn shield_equipped(&self) -> bool {
        self.shield_equipped
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PendingMove {
    pub actor: u32,
    pub path: Vec<Cell>,
    pub next: usize,
    pub eligible: Vec<u32>,
}

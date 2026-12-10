//! A hero's live vitals: current and temporary Hit Points, Hit Point Dice left, the uses of the
//! limited features in play and the spell slots left (SRD 5.2.1 pp. 17-18, 23, 28, 47, 71, 78,
//! 104, 186-187).
//!
//! Owns `HeroVitals` (made whole from a derived sheet) and `HeroVitals::apply`, which checks one
//! `VitalsChange` and answers the vitals after it: damage takes Temporary Hit Points first and
//! leaves Hit Points at 0 at the least; healing stops at the maximum; Temporary Hit Points do not
//! add up, the higher stands; a Hit Point Die spent heals its face plus the Constitution modifier
//! (at least 1); a Short Rest gives back one Second Wind or Rage use and every Pact Magic slot
//! (pp. 28, 47, 71); a spell slot spent is gone until a Long Rest (p. 104) or Arcane Recovery
//! (p. 78); a Long Rest gives back every Hit Point, every
//! Hit Point Die, every use and every slot, and ends Temporary Hit Points. Never does: roll a
//! die (a face arrives in the change), track death saves or conditions, or heal by a feature's
//! own dice (a feature use and its healing are two changes). Fails with a typed `VitalsError`.
use std::fmt;

use serde::{Deserialize, Serialize};

use super::sheet::HeroSheet;
use crate::roll::DieSize;

/// The feature id of the Fighter's Second Wind.
pub const SECOND_WIND: &str = "second_wind";
/// The feature id of the Barbarian's Rage.
const RAGE: &str = "rage";
/// The limited features that give one use back on a Short Rest: Second Wind (Fighter, SRD p. 47)
/// and Rage (Barbarian, p. 28).
const SHORT_REST_FEATURES: [&str; 2] = [SECOND_WIND, RAGE];
/// The feature id of the Wizard's Arcane Recovery: once, then not again until a Long Rest (p. 78).
pub const ARCANE_RECOVERY: &str = "arcane_recovery";
/// Arcane Recovery recovers no slot of this level or higher (SRD p. 78).
const ARCANE_RECOVERY_LEVEL_LIMIT: u8 = 6;
/// Minimum elapsed game seconds between two Long Rests: 24 hours (SRD 5.2.1 p. 185).
pub const LONG_REST_COOLDOWN_SECS: u64 = 24 * 60 * 60;
/// Maximum SRD 5.2.1 Exhaustion level; reaching 6 kills the creature (SRD 5.2.1 p. 181).
pub const MAX_EXHAUSTION: u8 = 6;

/// Closed set of SRD 5.2.1 conditions tracked on a hero's vitals (SRD 5.2.1 pp. 177-190).
/// Exhaustion is tracked separately as a numeric level `0..=6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    Blinded,
    Charmed,
    Deafened,
    Frightened,
    Grappled,
    Incapacitated,
    Invisible,
    Paralyzed,
    Petrified,
    Poisoned,
    Prone,
    Restrained,
    Stunned,
    Unconscious,
}

impl Condition {
    pub const ALL: [Self; 14] = [
        Self::Blinded,
        Self::Charmed,
        Self::Deafened,
        Self::Frightened,
        Self::Grappled,
        Self::Incapacitated,
        Self::Invisible,
        Self::Paralyzed,
        Self::Petrified,
        Self::Poisoned,
        Self::Prone,
        Self::Restrained,
        Self::Stunned,
        Self::Unconscious,
    ];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Blinded => "blinded",
            Self::Charmed => "charmed",
            Self::Deafened => "deafened",
            Self::Frightened => "frightened",
            Self::Grappled => "grappled",
            Self::Incapacitated => "incapacitated",
            Self::Invisible => "invisible",
            Self::Paralyzed => "paralyzed",
            Self::Petrified => "petrified",
            Self::Poisoned => "poisoned",
            Self::Prone => "prone",
            Self::Restrained => "restrained",
            Self::Stunned => "stunned",
            Self::Unconscious => "unconscious",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cond| cond.key() == key)
    }

    /// Whether this condition renders the creature Incapacitated (breaking Concentration, SRD
    /// 5.2.1 pp. 178, 184).
    #[must_use]
    pub fn incapacitates(self) -> bool {
        matches!(
            self,
            Self::Incapacitated
                | Self::Paralyzed
                | Self::Petrified
                | Self::Stunned
                | Self::Unconscious
        )
    }
}

fn is_zero_u8(value: &u8) -> bool {
    *value == 0
}

/// The spell slots of one level: how many are left and how many at most.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpellSlots {
    pub level: u8,
    pub left: u8,
    pub maximum: u8,
}

/// One limited feature: its id, its uses left and its uses at most.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureUses {
    pub feature: String,
    pub left: u8,
    pub maximum: u8,
}

/// A hero's live vitals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroVitals {
    pub max_hp: u32,
    pub current_hp: u32,
    pub temp_hp: u32,
    pub hit_die: DieSize,
    pub hit_dice_max: u8,
    pub hit_dice_left: u8,
    /// The Constitution modifier a Hit Point Die adds.
    pub constitution: i8,
    pub features: Vec<FeatureUses>,
    /// The spell slots by level; empty for a hero who casts no spells with slots.
    #[serde(default)]
    pub spell_slots: Vec<SpellSlots>,
    /// The combined slot levels Arcane Recovery may recover: half the Wizard level, rounded up
    /// (SRD p. 78); 0 for a hero without it.
    #[serde(default)]
    pub recovery_levels: u8,
    /// Whether the slots are Pact Magic slots, which a Short Rest gives back too (SRD p. 71).
    #[serde(default)]
    pub pact_magic: bool,
    /// The Concentration spell currently maintained, if any (SRD 5.2.1 pp. 105, 178).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concentrating_on: Option<String>,
    /// Current SRD 5.2.1 Exhaustion level (`0..=6`): `-2 * level` on all D20 Tests, `-5 * level`
    /// feet Speed, death at 6 (SRD 5.2.1 p. 181).
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub exhaustion: u8,
    /// Active SRD 5.2.1 conditions on the hero.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Game-clock seconds when the hero last finished a Long Rest (enforces 24h cooldown, SRD
    /// 5.2.1 p. 185).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_long_rest_game_secs: Option<u64>,
}

/// One change to a hero's vitals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case", deny_unknown_fields)]
pub enum VitalsChange {
    Damage {
        amount: u32,
    },
    Heal {
        amount: u32,
    },
    /// Temporary Hit Points granted; the higher of these and those held stands.
    GainTemporary {
        amount: u32,
    },
    /// One Hit Point Die spent (on a Short Rest), with the face the host rolled for it.
    SpendHitDie {
        face: u16,
    },
    /// One use of a limited feature (`SECOND_WIND`).
    UseFeature {
        feature: String,
    },
    /// One spell slot of `level` spent on a spell.
    SpendSpellSlot {
        level: u8,
    },
    /// Arcane Recovery, on finishing a Short Rest: one expended slot back for each level listed.
    ArcaneRecovery {
        levels: Vec<u8>,
    },
    ShortRest,
    LongRest,
    /// Long Rest at an explicit game-clock timestamp (`game_secs`), enforcing the SRD 5.2.1 24h
    /// cooldown between Long Rests (p. 185).
    LongRestAt {
        game_secs: u64,
    },
    /// Begins concentrating on `spell`, ending any prior Concentration spell (SRD p. 105).
    StartConcentration {
        spell: String,
    },
    /// Ends the current Concentration spell, if any.
    DropConcentration,
    /// Increases Exhaustion by `levels`, capped at 6 (death at level 6, SRD p. 181).
    AddExhaustion {
        levels: u8,
    },
    /// Reduces Exhaustion by `levels`, floored at 0.
    ReduceExhaustion {
        levels: u8,
    },
    /// Applies a condition; incapacitating conditions immediately end Concentration (SRD p. 178).
    AddCondition {
        condition: Condition,
    },
    /// Clears an active condition.
    RemoveCondition {
        condition: Condition,
    },
}

impl VitalsChange {
    /// The change's key, as the log names it.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Damage { .. } => "damage",
            Self::Heal { .. } => "heal",
            Self::GainTemporary { .. } => "gain_temporary",
            Self::SpendHitDie { .. } => "spend_hit_die",
            Self::UseFeature { .. } => "use_feature",
            Self::SpendSpellSlot { .. } => "spend_spell_slot",
            Self::ArcaneRecovery { .. } => "arcane_recovery",
            Self::ShortRest => "short_rest",
            Self::LongRest => "long_rest",
            Self::LongRestAt { .. } => "long_rest_at",
            Self::StartConcentration { .. } => "start_concentration",
            Self::DropConcentration => "drop_concentration",
            Self::AddExhaustion { .. } => "add_exhaustion",
            Self::ReduceExhaustion { .. } => "reduce_exhaustion",
            Self::AddCondition { .. } => "add_condition",
            Self::RemoveCondition { .. } => "remove_condition",
        }
    }
}

/// Why a change was refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum VitalsError {
    /// A damage, healing or grant of 0.
    ZeroAmount,
    NoHitDiceLeft,
    /// The face is not one of the hero's Hit Point Die.
    InvalidFace {
        face: u16,
        sides: u16,
    },
    /// The hero has no such limited feature.
    UnknownFeature {
        feature: String,
    },
    NoUsesLeft {
        feature: String,
    },
    /// The hero has no spell slot of the level left (or none of that level at all).
    NoSpellSlot {
        level: u8,
    },
    /// Arcane Recovery was asked for no slot.
    NothingToRecover,
    /// Arcane Recovery recovers no slot of level 6 or higher.
    RecoveryLevelTooHigh {
        level: u8,
    },
    /// The slots asked for add up to more levels than Arcane Recovery allows.
    RecoveryOverBudget {
        levels: u16,
        budget: u8,
    },
    /// No slot of the level is expended, so none can be recovered.
    SlotNotExpended {
        level: u8,
    },
    /// A Long Rest cannot finish within 24 hours of the previous Long Rest (SRD 5.2.1 p. 185).
    LongRestCooldown {
        remaining_secs: u64,
    },
    /// A creature at 0 Hit Points cannot benefit from a Long Rest (SRD 5.2.1 p. 185).
    CannotLongRestAtZeroHp,
    /// Exhaustion level 6 kills the creature (SRD 5.2.1 p. 181).
    ExhaustionDead,
    /// An Incapacitated creature cannot take actions or cast spells (SRD 5.2.1 p. 184).
    Incapacitated,
    /// Wearing armor without training prevents casting spells (SRD 5.2.1 p. 92).
    NonProficientArmorSpellLockout {
        armor: String,
    },
    /// Casting a spell with a costly Material component requires holding that component
    /// (SRD 5.2.1 p. 105).
    MissingMaterialComponent {
        spell: String,
        required_cp: u64,
    },
    /// An Incapacitated creature cannot maintain Concentration (SRD 5.2.1 p. 178).
    IncapacitatedForConcentration,
}

impl VitalsError {
    pub fn key(&self) -> &'static str {
        match self {
            Self::ZeroAmount => "zero_amount",
            Self::NoHitDiceLeft => "no_hit_dice_left",
            Self::InvalidFace { .. } => "invalid_face",
            Self::UnknownFeature { .. } => "unknown_feature",
            Self::NoUsesLeft { .. } => "no_uses_left",
            Self::NoSpellSlot { .. } => "no_spell_slot",
            Self::NothingToRecover => "nothing_to_recover",
            Self::RecoveryLevelTooHigh { .. } => "recovery_level_too_high",
            Self::RecoveryOverBudget { .. } => "recovery_over_budget",
            Self::SlotNotExpended { .. } => "slot_not_expended",
            Self::LongRestCooldown { .. } => "long_rest_cooldown",
            Self::CannotLongRestAtZeroHp => "cannot_long_rest_at_zero_hp",
            Self::ExhaustionDead => "exhaustion_dead",
            Self::Incapacitated => "incapacitated",
            Self::NonProficientArmorSpellLockout { .. } => "non_proficient_armor_spell_lockout",
            Self::MissingMaterialComponent { .. } => "missing_material_component",
            Self::IncapacitatedForConcentration => "incapacitated_for_concentration",
        }
    }
}

impl fmt::Display for VitalsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroAmount => formatter.write_str("the amount is 0"),
            Self::NoHitDiceLeft => formatter.write_str("no Hit Point Die is left to spend"),
            Self::InvalidFace { face, sides } => {
                write!(formatter, "{face} is not a face of a d{sides}")
            }
            Self::UnknownFeature { feature } => {
                write!(formatter, "the hero has no limited feature {feature}")
            }
            Self::NoUsesLeft { feature } => write!(formatter, "{feature} has no use left"),
            Self::NoSpellSlot { level } => write!(formatter, "no level {level} spell slot is left"),
            Self::NothingToRecover => formatter.write_str("no spell slot was named to recover"),
            Self::RecoveryLevelTooHigh { level } => write!(
                formatter,
                "Arcane Recovery recovers no slot of level {level} (level 6 or higher)"
            ),
            Self::RecoveryOverBudget { levels, budget } => write!(
                formatter,
                "the slots add up to {levels} levels; Arcane Recovery recovers {budget}"
            ),
            Self::SlotNotExpended { level } => {
                write!(formatter, "no level {level} spell slot is expended")
            }
            Self::LongRestCooldown { remaining_secs } => write!(
                formatter,
                "a Long Rest requires 24 hours since the last one ({remaining_secs}s remaining)"
            ),
            Self::CannotLongRestAtZeroHp => {
                formatter.write_str("a Long Rest requires at least 1 Hit Point (SRD 5.2.1 p. 185)")
            }
            Self::ExhaustionDead => formatter.write_str(
                "the hero has reached Exhaustion level 6 and cannot act (SRD 5.2.1 p. 181)",
            ),
            Self::Incapacitated => {
                formatter.write_str("an incapacitated hero cannot cast spells or take actions")
            }
            Self::NonProficientArmorSpellLockout { armor } => write!(
                formatter,
                "wearing non-proficient armor '{armor}' prevents spellcasting (SRD 5.2.1 p. 92)"
            ),
            Self::MissingMaterialComponent { spell, required_cp } => write!(
                formatter,
                "casting '{spell}' requires a material component worth at least {required_cp} cp"
            ),
            Self::IncapacitatedForConcentration => {
                formatter.write_str("an incapacitated hero cannot maintain concentration")
            }
        }
    }
}

impl std::error::Error for VitalsError {}

fn nonzero(amount: u32) -> Result<u32, VitalsError> {
    if amount == 0 {
        return Err(VitalsError::ZeroAmount);
    }
    Ok(amount)
}

impl HeroVitals {
    /// The vitals of a hero fresh from its sheet: every Hit Point, every Hit Point Die (one per
    /// level, p. 23) and every use of its limited features in play.
    pub fn fresh(sheet: &HeroSheet) -> Self {
        let features = sheet
            .limited_uses
            .iter()
            .map(|uses| FeatureUses {
                feature: uses.feature.to_owned(),
                left: uses.maximum,
                maximum: uses.maximum,
            })
            .collect();
        let has_recovery = sheet.class_features.contains_key(ARCANE_RECOVERY);
        let spell_slots = sheet
            .spellcasting
            .iter()
            .flat_map(|casting| casting.slots.iter())
            .map(|slots| SpellSlots {
                level: slots.level,
                left: slots.count,
                maximum: slots.count,
            })
            .collect();
        let hit_die = sheet.hit_die_size;
        Self {
            max_hp: sheet.hit_points.maximum,
            current_hp: sheet.hit_points.maximum,
            temp_hp: 0,
            hit_die,
            hit_dice_max: sheet.level,
            hit_dice_left: sheet.level,
            constitution: sheet.ability_modifiers.constitution,
            features,
            spell_slots,
            recovery_levels: if has_recovery {
                sheet.level.div_ceil(2)
            } else {
                0
            },
            pact_magic: sheet.class_features.contains_key("pact_magic"),
            concentrating_on: None,
            exhaustion: 0,
            conditions: Vec::new(),
            last_long_rest_game_secs: None,
        }
    }

    /// SRD 5.2.1 Exhaustion penalty applied to all D20 Tests (`-2 * level`, p. 181).
    #[must_use]
    pub fn exhaustion_d20_penalty(&self) -> i16 {
        -2_i16 * i16::from(self.exhaustion.min(MAX_EXHAUSTION))
    }

    /// SRD 5.2.1 Exhaustion Speed penalty in feet (`5 * level`, p. 181).
    #[must_use]
    pub fn exhaustion_speed_penalty_feet(&self) -> u16 {
        5_u16 * u16::from(self.exhaustion.min(MAX_EXHAUSTION))
    }

    /// Whether Exhaustion has reached level 6 (death, SRD 5.2.1 p. 181).
    #[must_use]
    pub fn is_exhaustion_dead(&self) -> bool {
        self.exhaustion >= MAX_EXHAUSTION
    }

    /// Whether `condition` is currently active on the hero.
    #[must_use]
    pub fn has_condition(&self, condition: Condition) -> bool {
        self.conditions.contains(&condition)
    }

    /// Whether the hero is incapacitated (cannot take actions, reactions, or maintain
    /// Concentration, SRD 5.2.1 pp. 178, 184).
    #[must_use]
    pub fn is_incapacitated(&self) -> bool {
        self.current_hp == 0
            || self.is_exhaustion_dead()
            || self
                .conditions
                .iter()
                .copied()
                .any(Condition::incapacitates)
    }

    /// Remaining cooldown seconds before another Long Rest can finish at `now_game_secs` (SRD
    /// 5.2.1 p. 185); `0` when eligible.
    #[must_use]
    pub fn long_rest_remaining_secs(&self, now_game_secs: u64) -> u64 {
        match self.last_long_rest_game_secs {
            Some(last) => {
                LONG_REST_COOLDOWN_SECS.saturating_sub(now_game_secs.saturating_sub(last))
            }
            None => 0,
        }
    }

    /// Whether a Long Rest may finish at `now_game_secs`.
    #[must_use]
    pub fn can_long_rest_at(&self, now_game_secs: u64) -> bool {
        self.current_hp > 0
            && !self.is_exhaustion_dead()
            && self.long_rest_remaining_secs(now_game_secs) == 0
    }

    /// Whether these vitals belong to a build of the same shape as `whole` (the vitals fresh from
    /// a sheet): the same maxima of Hit Points, Hit Point Dice, feature uses and spell slots.
    pub fn fits(&self, whole: &HeroVitals) -> bool {
        let uses = |vitals: &HeroVitals| {
            vitals
                .features
                .iter()
                .map(|uses| (uses.feature.clone(), uses.maximum))
                .collect::<Vec<_>>()
        };
        let slots = |vitals: &HeroVitals| {
            vitals
                .spell_slots
                .iter()
                .map(|slots| (slots.level, slots.maximum))
                .collect::<Vec<_>>()
        };
        self.max_hp == whole.max_hp
            && self.hit_die == whole.hit_die
            && self.hit_dice_max == whole.hit_dice_max
            && self.recovery_levels == whole.recovery_levels
            && self.pact_magic == whole.pact_magic
            && uses(self) == uses(whole)
            && slots(self) == slots(whole)
    }

    /// The spell slots of `level` left; 0 for a level the hero has no slot of.
    pub fn slots_left(&self, level: u8) -> u8 {
        self.spell_slots
            .iter()
            .find(|slots| slots.level == level)
            .map_or(0, |slots| slots.left)
    }

    fn use_feature(&mut self, feature: &str) -> Result<(), VitalsError> {
        let uses = self
            .features
            .iter_mut()
            .find(|uses| uses.feature == feature)
            .ok_or_else(|| VitalsError::UnknownFeature {
                feature: feature.to_owned(),
            })?;
        if uses.left == 0 {
            return Err(VitalsError::NoUsesLeft {
                feature: feature.to_owned(),
            });
        }
        uses.left -= 1;
        Ok(())
    }

    /// Arcane Recovery (SRD p. 78): one use, slots below level 6, combined levels within the
    /// budget, each slot recovered one that was expended.
    fn recover_slots(&mut self, levels: &[u8]) -> Result<(), VitalsError> {
        if levels.is_empty() {
            return Err(VitalsError::NothingToRecover);
        }
        if let Some(level) = levels
            .iter()
            .find(|level| **level >= ARCANE_RECOVERY_LEVEL_LIMIT)
        {
            return Err(VitalsError::RecoveryLevelTooHigh { level: *level });
        }
        let total: u16 = levels.iter().map(|level| u16::from(*level)).sum();
        if total > u16::from(self.recovery_levels) {
            return Err(VitalsError::RecoveryOverBudget {
                levels: total,
                budget: self.recovery_levels,
            });
        }
        self.use_feature(ARCANE_RECOVERY)?;
        for level in levels {
            let slots = self
                .spell_slots
                .iter_mut()
                .find(|slots| slots.level == *level && slots.left < slots.maximum)
                .ok_or(VitalsError::SlotNotExpended { level: *level })?;
            slots.left += 1;
        }
        Ok(())
    }

    /// The vitals after `change`, or why it is refused (and nothing changed).
    pub fn apply(&self, change: &VitalsChange) -> Result<Self, VitalsError> {
        let mut after = self.clone();
        match change {
            VitalsChange::Damage { amount } => {
                let amount = nonzero(*amount)?;
                let absorbed = amount.min(after.temp_hp);
                after.temp_hp -= absorbed;
                after.current_hp = after.current_hp.saturating_sub(amount - absorbed);
                // Dropping to 0 HP makes the hero Unconscious / Incapacitated, ending
                // Concentration (SRD 5.2.1 p. 178).
                if after.current_hp == 0 {
                    after.concentrating_on = None;
                }
            }
            VitalsChange::Heal { amount } => {
                let amount = nonzero(*amount)?;
                after.current_hp = after.current_hp.saturating_add(amount).min(after.max_hp);
            }
            VitalsChange::GainTemporary { amount } => {
                after.temp_hp = after.temp_hp.max(nonzero(*amount)?);
            }
            VitalsChange::SpendHitDie { face } => {
                let sides = after.hit_die.sides();
                if !(1..=sides).contains(face) {
                    return Err(VitalsError::InvalidFace { face: *face, sides });
                }
                if after.hit_dice_left == 0 {
                    return Err(VitalsError::NoHitDiceLeft);
                }
                after.hit_dice_left -= 1;
                let healed = (i32::from(*face) + i32::from(after.constitution)).max(1);
                let healed = u32::try_from(healed).unwrap_or(1);
                after.current_hp = after.current_hp.saturating_add(healed).min(after.max_hp);
            }
            VitalsChange::UseFeature { feature } => after.use_feature(feature)?,
            VitalsChange::SpendSpellSlot { level } => {
                let slots = after
                    .spell_slots
                    .iter_mut()
                    .find(|slots| slots.level == *level && slots.left > 0)
                    .ok_or(VitalsError::NoSpellSlot { level: *level })?;
                slots.left -= 1;
            }
            VitalsChange::ArcaneRecovery { levels } => after.recover_slots(levels)?,
            VitalsChange::ShortRest => {
                // Second Wind and Rage: one expended use back on a Short Rest (SRD pp. 28, 47).
                for uses in &mut after.features {
                    if SHORT_REST_FEATURES.contains(&uses.feature.as_str()) {
                        uses.left = (uses.left + 1).min(uses.maximum);
                    }
                }
                // Pact Magic slots return on a Short Rest (SRD p. 71).
                if after.pact_magic {
                    for slots in &mut after.spell_slots {
                        slots.left = slots.maximum;
                    }
                }
            }
            VitalsChange::LongRest => {
                after.check_long_rest_eligible()?;
                if after.last_long_rest_game_secs.is_some() {
                    return Err(VitalsError::LongRestCooldown {
                        remaining_secs: LONG_REST_COOLDOWN_SECS,
                    });
                }
                after.finish_long_rest(None);
            }
            VitalsChange::LongRestAt { game_secs } => {
                after.check_long_rest_eligible()?;
                let remaining = after.long_rest_remaining_secs(*game_secs);
                if remaining > 0 {
                    return Err(VitalsError::LongRestCooldown {
                        remaining_secs: remaining,
                    });
                }
                after.finish_long_rest(Some(*game_secs));
            }
            VitalsChange::StartConcentration { spell } => {
                if after.is_incapacitated() {
                    return Err(VitalsError::IncapacitatedForConcentration);
                }
                after.concentrating_on = Some(spell.clone());
            }
            VitalsChange::DropConcentration => {
                after.concentrating_on = None;
            }
            VitalsChange::AddExhaustion { levels } => {
                if *levels == 0 {
                    return Err(VitalsError::ZeroAmount);
                }
                after.exhaustion = after.exhaustion.saturating_add(*levels).min(MAX_EXHAUSTION);
                if after.is_exhaustion_dead() {
                    after.current_hp = 0;
                    after.concentrating_on = None;
                }
            }
            VitalsChange::ReduceExhaustion { levels } => {
                if *levels == 0 {
                    return Err(VitalsError::ZeroAmount);
                }
                after.exhaustion = after.exhaustion.saturating_sub(*levels);
            }
            VitalsChange::AddCondition { condition } => {
                if !after.conditions.contains(condition) {
                    after.conditions.push(*condition);
                }
                if condition.incapacitates() {
                    after.concentrating_on = None;
                }
            }
            VitalsChange::RemoveCondition { condition } => {
                after.conditions.retain(|active| active != condition);
            }
        }
        Ok(after)
    }

    fn check_long_rest_eligible(&self) -> Result<(), VitalsError> {
        if self.is_exhaustion_dead() {
            return Err(VitalsError::ExhaustionDead);
        }
        if self.current_hp == 0 {
            return Err(VitalsError::CannotLongRestAtZeroHp);
        }
        Ok(())
    }

    fn finish_long_rest(&mut self, game_secs: Option<u64>) {
        self.current_hp = self.max_hp;
        self.temp_hp = 0;
        self.hit_dice_left = self.hit_dice_max;
        for uses in &mut self.features {
            uses.left = uses.maximum;
        }
        // Finishing a Long Rest restores every expended spell slot (SRD p. 104).
        for slots in &mut self.spell_slots {
            slots.left = slots.maximum;
        }
        // Finishing a Long Rest reduces Exhaustion by 1 (SRD 5.2.1 pp. 181, 185).
        self.exhaustion = self.exhaustion.saturating_sub(1);
        if let Some(secs) = game_secs {
            self.last_long_rest_game_secs = Some(secs);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::hero::{derive_hero, surprise_build};

    fn wizard_vitals() -> HeroVitals {
        let seed = BTreeMap::from([
            ("species".to_owned(), "human".to_owned()),
            ("class".to_owned(), "wizard".to_owned()),
        ]);
        let picks = surprise_build(&seed, &mut |_| 0);
        let sheet = derive_hero("wizard-1", "Alden", &picks).expect("sheet");
        HeroVitals::fresh(&sheet)
    }

    #[test]
    fn long_rest_enforces_24_hour_cooldown_and_reduces_exhaustion() {
        let mut vitals = wizard_vitals();
        vitals = vitals
            .apply(&VitalsChange::AddExhaustion { levels: 2 })
            .expect("exhaustion");
        assert_eq!(vitals.exhaustion, 2);
        assert_eq!(vitals.exhaustion_d20_penalty(), -4);
        assert_eq!(vitals.exhaustion_speed_penalty_feet(), 10);

        vitals = vitals
            .apply(&VitalsChange::LongRestAt { game_secs: 10_000 })
            .expect("first long rest");
        assert_eq!(vitals.exhaustion, 1);
        assert_eq!(vitals.last_long_rest_game_secs, Some(10_000));

        // Spamming Long Rest 1 hour later is refused with remaining cooldown.
        let refused = vitals.apply(&VitalsChange::LongRestAt { game_secs: 13_600 });
        assert_eq!(
            refused,
            Err(VitalsError::LongRestCooldown {
                remaining_secs: LONG_REST_COOLDOWN_SECS - 3_600
            })
        );

        // After a full 24 hours (86,400 game seconds), Long Rest succeeds again.
        vitals = vitals
            .apply(&VitalsChange::LongRestAt {
                game_secs: 10_000 + LONG_REST_COOLDOWN_SECS,
            })
            .expect("second long rest after 24h");
        assert_eq!(vitals.exhaustion, 0);
    }

    #[test]
    fn concentration_replaces_prior_and_drops_on_incapacitation_or_zero_hp() {
        let mut vitals = wizard_vitals();
        vitals = vitals
            .apply(&VitalsChange::StartConcentration {
                spell: "detect-magic".to_owned(),
            })
            .expect("concentrate");
        assert_eq!(vitals.concentrating_on.as_deref(), Some("detect-magic"));

        vitals = vitals
            .apply(&VitalsChange::StartConcentration {
                spell: "fog-cloud".to_owned(),
            })
            .expect("replace");
        assert_eq!(vitals.concentrating_on.as_deref(), Some("fog-cloud"));

        vitals = vitals
            .apply(&VitalsChange::AddCondition {
                condition: Condition::Stunned,
            })
            .expect("stunned");
        assert_eq!(vitals.concentrating_on, None);
        assert_eq!(
            vitals.apply(&VitalsChange::StartConcentration {
                spell: "detect-magic".to_owned(),
            }),
            Err(VitalsError::IncapacitatedForConcentration)
        );
    }

    #[test]
    fn exhaustion_level_six_kills_and_drops_concentration() {
        let mut vitals = wizard_vitals();
        vitals = vitals
            .apply(&VitalsChange::StartConcentration {
                spell: "detect-magic".to_owned(),
            })
            .expect("concentrate");
        vitals = vitals
            .apply(&VitalsChange::AddExhaustion { levels: 6 })
            .expect("exhaustion 6");
        assert!(vitals.is_exhaustion_dead());
        assert_eq!(vitals.current_hp, 0);
        assert_eq!(vitals.concentrating_on, None);
        assert_eq!(vitals.exhaustion_d20_penalty(), -12);
    }

    #[test]
    fn long_rest_rejects_zero_hp_exhaustion_six_and_untimestamped_cooldown_bypass() {
        let mut vitals = wizard_vitals();
        let max_hp = vitals.max_hp;

        // Dropping to 0 HP blocks both LongRest and LongRestAt (SRD 5.2.1 p. 185).
        let downed = vitals
            .apply(&VitalsChange::Damage { amount: max_hp })
            .expect("drops to 0 HP");
        assert_eq!(downed.current_hp, 0);
        assert!(!downed.can_long_rest_at(100_000));
        assert_eq!(
            downed.apply(&VitalsChange::LongRest),
            Err(VitalsError::CannotLongRestAtZeroHp)
        );
        assert_eq!(
            downed.apply(&VitalsChange::LongRestAt { game_secs: 100_000 }),
            Err(VitalsError::CannotLongRestAtZeroHp)
        );

        // Exhaustion level 6 (death) blocks LongRest and LongRestAt even with elapsed time.
        let dead = vitals
            .apply(&VitalsChange::AddExhaustion { levels: 6 })
            .expect("exhaustion 6");
        assert!(!dead.can_long_rest_at(200_000));
        assert_eq!(
            dead.apply(&VitalsChange::LongRest),
            Err(VitalsError::ExhaustionDead)
        );
        assert_eq!(
            dead.apply(&VitalsChange::LongRestAt { game_secs: 200_000 }),
            Err(VitalsError::ExhaustionDead)
        );

        // After a timestamped LongRestAt, un-timestamped LongRest cannot bypass the 24h cooldown.
        vitals = vitals
            .apply(&VitalsChange::LongRestAt { game_secs: 10_000 })
            .expect("first long rest");
        assert_eq!(
            vitals.apply(&VitalsChange::LongRest),
            Err(VitalsError::LongRestCooldown {
                remaining_secs: LONG_REST_COOLDOWN_SECS,
            })
        );
    }
}

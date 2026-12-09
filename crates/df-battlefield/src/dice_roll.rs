//! The rolls the dice tray shows, as the host sends them ([`crate::wire::BattleView::dice_rolls`]):
//! who rolls what and why, what is needed, the modifiers, the outcome, and the server's thrown
//! dice (`df_battle_dice`). The host words everything; the page only draws it.
use serde::{Deserialize, Serialize};

use df_battle_dice::wire::DiceThrowView;

/// What a roll is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollKind {
    Attack,
    Damage,
    SavingThrow,
    AbilityCheck,
    DeathSave,
    Initiative,
}

impl RollKind {
    pub const ALL: [Self; 6] = [
        Self::Attack,
        Self::Damage,
        Self::SavingThrow,
        Self::AbilityCheck,
        Self::DeathSave,
        Self::Initiative,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Attack => "attack",
            Self::Damage => "damage",
            Self::SavingThrow => "saving_throw",
            Self::AbilityCheck => "ability_check",
            Self::DeathSave => "death_save",
            Self::Initiative => "initiative",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// How a d20 test was rolled (SRD 5.2.1 p. 7): two dice keep the higher with Advantage, the
/// lower with Disadvantage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollMode {
    #[default]
    Normal,
    Advantage,
    Disadvantage,
}

/// How a roll ended, as the tray stamps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollOutcome {
    Hit,
    CriticalHit,
    Miss,
    Saved,
    Failed,
    Success,
    Failure,
    /// A death save of 20: the hero is back on its feet with 1 Hit Point.
    Revived,
    /// The third death save success.
    Stabilised,
    /// The third death save failure.
    Died,
}

impl RollOutcome {
    /// The words the tray stamps, which the phone shows too.
    pub fn words(self) -> &'static str {
        match self {
            Self::Hit => "Hit!",
            Self::CriticalHit => "Critical hit!",
            Self::Miss => "Miss",
            Self::Saved => "Saved!",
            Self::Failed => "Failed",
            Self::Success => "Success!",
            Self::Failure => "Failure",
            Self::Revived => "Back on their feet!",
            Self::Stabilised => "Stable",
            Self::Died => "Dies",
        }
    }

    /// Whether it is good for the roller.
    pub fn favours_roller(self) -> bool {
        matches!(
            self,
            Self::Hit
                | Self::CriticalHit
                | Self::Saved
                | Self::Success
                | Self::Revived
                | Self::Stabilised
        )
    }
}

/// A d20 that came up 20 or 1, which the rules treat apart (SRD 5.2.1 pp. 7, 16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NaturalRoll {
    Twenty,
    One,
}

/// Whether a chip adds, takes away or only explains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChipTone {
    Bonus,
    Penalty,
    Note,
}

/// One modifier or reason, as a chip beside the dice ("+5 Shortbow", "Bless +3", "Half cover:
/// +2 AC").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollChip {
    pub text: String,
    pub tone: ChipTone,
    /// What it adds to the total, when it adds to the roll itself (not to the number needed).
    pub amount: Option<i64>,
}

/// The number a roll must reach and why ("15 to hit: Goblin 2's AC").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollNeed {
    pub number: i64,
    /// What reaching it does: "to hit", "to save", "to succeed".
    pub reaching: String,
    /// Where the number comes from: "Goblin 2's AC", "Fireball's DC".
    pub from: String,
}

/// One rolled die: the number it shows and, for an initiative throw, whose it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RolledDie {
    pub sides: u32,
    pub value: u32,
    /// Whether it counts: with Advantage or Disadvantage one of two d20s is set aside.
    pub kept: bool,
    /// The combatant it is rolled for, when a throw holds several rollers (initiative).
    pub roller: Option<String>,
    /// The roller's bonus and total, when a throw holds several rollers.
    pub bonus: Option<i64>,
    pub total: Option<i64>,
    /// Its physical dice in [`RollView::throw`] (two for a d100); empty when it is not thrown
    /// (a die with no solid, or past the tray's dice).
    pub tracks: Vec<usize>,
}

/// A target's Hit Points before and after a roll's damage, for the tray's bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthChange {
    pub name: String,
    pub before: i64,
    pub after: i64,
    pub maximum: i64,
}

/// One roll of the battle as the dice tray shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollView {
    /// The feed event it is (the first one, for an initiative throw of several events).
    pub seq: u64,
    pub kind: RollKind,
    /// The combatant rolling, when one is.
    pub roller: Option<String>,
    pub target: Option<String>,
    /// Who rolls what, in words: "Vex attacks Goblin 2".
    pub headline: String,
    /// What with or why: "with a Shortbow", "Dexterity save against Fireball".
    pub detail: Option<String>,
    pub need: Option<RollNeed>,
    pub mode: RollMode,
    pub dice: Vec<RolledDie>,
    /// The modifiers and reasons, in the order they apply.
    pub chips: Vec<RollChip>,
    pub total: i64,
    pub natural: Option<NaturalRoll>,
    pub outcome: Option<RollOutcome>,
    /// The total less the number needed, when one is needed (0: reached exactly).
    pub margin: Option<i64>,
    pub health: Option<HealthChange>,
    /// The thrown dice; `None` when none could be thrown (the tray shows the numbers only).
    pub throw: Option<DiceThrowView>,
    /// Milliseconds from the throw until the last die rests (0 without a throw).
    pub settle_ms: u32,
    /// Milliseconds the page's moment for it lasts, from the tray's arrival to its leaving, at
    /// its kind's usual pace (`crate::dice_moment::moment_ms`).
    pub moment_ms: u32,
}

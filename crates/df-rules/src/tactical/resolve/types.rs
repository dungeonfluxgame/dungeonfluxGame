use df_model::checkpoint::{ActualDraw, ResolutionId, RuleReference, WindowId};
use df_types::OperationId;

use crate::tactical::{
    Battle, BreathDirection, BreathShape, Cell, Cover, DamageType, Mastery, RuleError,
    SavingThrowSummary, Weapon,
};

use super::draws::Draws;

/// Bind actual supplied records to their caller-owned durable pending operation/window.
#[derive(Clone, Copy)]
pub struct DrawBinding<'a> {
    pub operation: OperationId,
    pub resolution: ResolutionId,
    pub window: WindowId,
    pub source: &'a RuleReference,
    pub next_ordinal: u32,
}

/// What an attack spends from the attacker's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackSpend {
    Action,
    LightBonus,
    Nick,
    Multiattack,
}

/// Explicit wielding choice: Finesse may select Dexterity, Versatile may use two hands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttackUse {
    pub weapon: Weapon,
    pub ranged: bool,
    pub hands: u8,
    pub finesse_dexterity: bool,
    pub knockout: bool,
    pub savage_attacker: bool,
    /// Opt in to the available unlocked property for this attack. False declines it;
    /// this never grants an unchosen mastery. Nick spend also requires this opt-in.
    pub use_mastery: bool,
}

/// What a Help action aids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpPurpose {
    Attack { ally: u32, target: u32 },
    Stabilize { target: u32 },
}

/// How a dying creature was stabilised: a Medicine check or a Healer's Kit use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StabilizationOutcome {
    Medicine {
        die: u32,
        modifier: i16,
        total: i16,
        success: bool,
    },
    HealersKit {
        uses_remaining: u8,
    },
}

/// A resolved stabilisation attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StabilizationSummary {
    pub helper: u32,
    pub target: u32,
    pub outcome: StabilizationOutcome,
}

/// A resolved Help action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpSummary {
    pub helper: u32,
    pub ally: u32,
    pub target: u32,
}

/// The kind of d20 Test a reroll applied to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum D20Test {
    Attack,
    DeathSave,
    AbilityCheck,
    Initiative,
    SavingThrow,
}

/// One Halfling Luck reroll: who rerolled which test, the discarded face and the new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct D20Reroll {
    pub actor: u32,
    pub test: D20Test,
    pub original: u32,
    pub replacement: u32,
}

/// One action a combatant takes on its turn or as a reaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Move(Vec<Cell>),
    Stand,
    DropProne,
    Dash,
    Disengage,
    Dodge,
    Help {
        purpose: HelpPurpose,
    },
    UtilizeHealersKit {
        target: u32,
    },
    NimbleDisengage,
    Attack {
        target: u32,
        weapon: AttackUse,
        spend: AttackSpend,
    },
    /// Only offered pending reactors may choose; None explicitly declines without spending.
    Opportunity {
        attack: Option<AttackUse>,
    },
    SecondWind,
    /// Fighter 2: one additional non-Magic action, once per Short or Long Rest (p.48).
    ActionSurge,
    /// Full Long Rest admission stays with the caller; eight uninterrupted hours (p.183).
    LongRest {
        elapsed_seconds: u32,
    },
    EndTurn,
    DeathSave,
    /// SRD Short Rest: this slice spends no Hit Dice; Fighters starting with at least 1 HP recharge
    /// one use.
    ShortRest {
        elapsed_seconds: u32,
    },
    RecoverAmmunition {
        elapsed_seconds: u32,
    },
    /// SRD 5.2.1 p18: a Stable creature that is not healed regains 1 Hit Point after 1d4 hours.
    /// The one recorded d4 is the number of hours that pass; the caller advances its clock.
    StableRecovery,
    /// Shield don/doff takes the Utilize action (SRD armor); changing gear is explicit.
    DoffShield,
    PickUpWeapon(Weapon),
}

/// A source of Advantage or Disadvantage carried on an attack outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackReason {
    LongRange,
    HostileNearby,
    Heavy,
    ProneAttacker,
    ProneTarget,
    UnconsciousTarget,
    Dodge,
    PackTactics,
    /// Kobold Warrior in sunlight (SRD 5.2.1 p302): Disadvantage on attack rolls.
    SunlightSensitivity,
    /// SRD 5.2.1 p16: an attacker that cannot see its target attacks with Disadvantage.
    UnseenTarget,
    /// SRD 5.2.1 p16: attacks against an unseen attacker have Advantage.
    UnseenAttacker,
    Help,
    Vex,
    Sap,
}

/// Reasons combine by presence, never by counting; both signs cancel even with unequal counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttackSummary {
    pub actor: u32,
    pub target: u32,
    pub weapon: Weapon,
    pub ranged: bool,
    pub distance_ft: u32,
    pub cover: Cover,
    pub armor_class: u16,
    pub modifier: i16,
    pub advantage: Vec<AttackReason>,
    pub disadvantage: Vec<AttackReason>,
    /// -1 disadvantage, 0 normal, +1 advantage; faces are post-reroll, and Resolution.rerolls
    /// records Halfling Luck draws.
    pub roll_mode: i8,
    pub faces: Vec<u32>,
    pub selected: u32,
    pub hit: bool,
    pub critical: bool,
    pub damage_faces: Vec<u32>,
    /// Die size of each `damage_faces` entry, in the same order.
    pub damage_sides: Vec<u32>,
    pub damage_modifier: i16,
    /// `damage` and `necrotic_damage` before the target's Resistance, Vulnerability and Immunity
    /// (SRD 5.2.1 p. 17).
    pub damage_before_defenses: u16,
    pub necrotic_before_defenses: u16,
    pub damage: u16,
    pub damage_type: DamageType,
    pub necrotic_damage: u16,
    pub ancestry_damage: u16,
    pub ancestry_damage_type: Option<DamageType>,
    pub graze: bool,
    pub knocked_out: bool,
    pub killed: bool,
    pub mastery: Option<Mastery>,
}

/// Squares a mover actually entered in one resolution, in order, and what they cost in feet
/// (SRD p13-14: every square 5 ft, Difficult Terrain and crawling add 5 ft each). A move that
/// pauses for an Opportunity Attack offer reports only the squares entered before the pause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveSummary {
    pub actor: u32,
    pub from: Cell,
    pub path: Vec<Cell>,
    pub cost_ft: u16,
    /// Movement left this turn after the squares above (Speed, Dash and Slow already applied).
    pub remaining_ft: u16,
}

/// How a Death Saving Throw changed the dying hero (SRD p17-18).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeathSaveResult {
    Success,
    Failure,
    /// Natural 1: two failures.
    CriticalFailure,
    /// Third success: stable at 0 Hit Points.
    Stabilised,
    /// Third failure: dead.
    Died,
    /// Natural 20: back to 1 Hit Point.
    Revived,
}

/// One Death Saving Throw: the d20 face and the running counts after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeathSaveSummary {
    pub actor: u32,
    pub die: u32,
    pub successes: u8,
    pub failures: u8,
    pub result: DeathSaveResult,
}

/// A Stable hero back on 1 Hit Point after the hours the d4 gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoverySummary {
    pub actor: u32,
    pub hours: u32,
}

/// A staged successor and exact consumed records. Caller commits state and draws together.
/// Any rejection leaves caller state and supplied immutable draws unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub battle: Battle,
    pub draws: Vec<ActualDraw>,
    pub attacks: Vec<AttackSummary>,
    pub moves: Vec<MoveSummary>,
    pub death_saves: Vec<DeathSaveSummary>,
    pub recoveries: Vec<RecoverySummary>,
    pub helps: Vec<HelpSummary>,
    pub stabilizations: Vec<StabilizationSummary>,
    pub rerolls: Vec<D20Reroll>,
    pub saving_throws: Vec<SavingThrowSummary>,
}

/// Source-specific actions remain separate from the existing weapon/movement protocol.
/// The session owner offers and authorizes these typed decisions, then commits this successor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeciesAction {
    BreathWeapon {
        shape: BreathShape,
        direction: BreathDirection,
        spend: AttackSpend,
    },
    AncestryAttack {
        target: u32,
        weapon: AttackUse,
        spend: AttackSpend,
    },
    /// The ancestry trigger also applies to damaging opportunity attack hits (SRD p.85).
    AncestryOpportunity {
        attack: AttackUse,
    },
    Reaction {
        use_trait: bool,
    },
}

/// Accumulates resolved events before finalizing a [`Resolution`] with consumed draws.
#[derive(Default)]
pub(super) struct ResolutionParts {
    pub(super) attacks: Vec<AttackSummary>,
    pub(super) moves: Vec<MoveSummary>,
    pub(super) death_saves: Vec<DeathSaveSummary>,
    pub(super) recoveries: Vec<RecoverySummary>,
    pub(super) helps: Vec<HelpSummary>,
    pub(super) stabilizations: Vec<StabilizationSummary>,
    pub(super) rerolls: Vec<D20Reroll>,
    pub(super) saving_throws: Vec<SavingThrowSummary>,
}

impl ResolutionParts {
    pub(super) fn finish(self, battle: Battle, draws: Draws<'_>) -> Result<Resolution, RuleError> {
        Ok(Resolution {
            battle,
            draws: draws.finish()?,
            attacks: self.attacks,
            moves: self.moves,
            death_saves: self.death_saves,
            recoveries: self.recoveries,
            helps: self.helps,
            stabilizations: self.stabilizations,
            rerolls: self.rerolls,
            saving_throws: self.saving_throws,
        })
    }
}

//! The combat move catalog: every move a figure plays in a fight (the SRD actions' attacks,
//! spells, defences, reactions, states and utilities), each as a [`MotionAction`] ready for the
//! [`MotionMachine`](crate::MotionMachine).
//!
//! [`CombatMove`] is the closed set. A move's rules are fixed here, whatever clip plays it:
//!
//! * its **tier** ([`CombatMove::tier`]), the machine's priority: an action (a strike, a spell,
//!   a utility) gives way to a defence, a defence to a reaction (a flinch, a stagger, a state
//!   forced on the figure), and everything to going down (a knockdown, a death, lying, getting
//!   up);
//! * its **body share** ([`CombatMove::body`]): the upper body over a walk or run, the whole
//!   body, or off the feet;
//! * whether it **holds** its last pose (a fall) or **loops** (a state) until let go;
//! * where the body **starts and ends** ([`CombatMove::starts`], [`CombatMove::ends`]): on its
//!   feet in the weapon-aware guard, or lying face down or face up, so any move that ends where
//!   the next starts chains without a pop, and [`CombatMove::recovery`] names the get-up from a
//!   lying end.
//!
//! [`CombatCatalog`] holds one clip a move. It starts fully synthesized for a weapon, a main
//! hand and a weight ([`CombatCatalog::synthesized`]); the caller replaces any move with an
//! imported clip it resolved from its asset manifest ([`CombatCatalog::set_imported`]), and the
//! move keeps its rules.
//!
//! The machine plays one action at a time. A state (stunned, prone, concentrating) is such an
//! action: after a move that interrupted it ends, the caller, which owns the figure's
//! conditions, asks for the state again. The caller also asks a move only of a body resting as
//! the move starts: a get-up or a lying state of a body on the ground that way up, anything
//! else of a body on its feet (the falls take a body from any motion on its feet). The
//! machine blends whatever it is asked, but a strike asked of a lying body would stand it up
//! in the blend.
use std::sync::Arc;

use df_rig::{StandardClip, WeaponClass};

use crate::error::AnimError;
use crate::retime::WeightClass;
use crate::state_machine::{ActionBody, MotionAction};
use crate::synth::{
    AnimKind, AttackStyle, ConditionStyle, DefenseStyle, Handedness, SpellStyle, SynthRequest,
    UtilityStyle, synthesize,
};

/// Where a blow comes from, in the figure's own frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HitDirection {
    Front,
    Back,
    Left,
    Right,
}

impl HitDirection {
    pub const ALL: [Self; 4] = [Self::Front, Self::Back, Self::Left, Self::Right];

    /// The way the blow pushes the body: the figure's x (its left) and z (its front).
    pub fn push_xz(self) -> [f32; 2] {
        match self {
            Self::Front => [0.0, -1.0],
            Self::Back => [0.0, 1.0],
            Self::Left => [-1.0, 0.0],
            Self::Right => [1.0, 0.0],
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Back => "back",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// What a move is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CombatGroup {
    Attack,
    Spell,
    Defense,
    /// A flinch or stagger from a blow, and the states forced on a figure.
    Reaction,
    /// Going down, lying and getting up.
    Down,
    Utility,
}

impl CombatGroup {
    pub const ALL: [Self; 6] = [
        Self::Attack,
        Self::Spell,
        Self::Defense,
        Self::Reaction,
        Self::Down,
        Self::Utility,
    ];

    /// Its name in previews and logs.
    pub fn id(self) -> &'static str {
        match self {
            Self::Attack => "attack",
            Self::Spell => "spell",
            Self::Defense => "defense",
            Self::Reaction => "reaction",
            Self::Down => "down",
            Self::Utility => "utility",
        }
    }
}

/// How the body rests at a move's start or end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BodyRest {
    /// On its feet in the guard.
    Guard,
    /// Lying face down, head toward the figure's front.
    FaceDown,
    /// Lying face up, head toward the figure's rear.
    FaceUp,
}

/// A move of the catalog (see the module).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CombatMove {
    // Attacks.
    Slash,
    OverheadStrike,
    Thrust,
    TwoHandedSwing,
    DualWieldStrike,
    ShieldBash,
    UnarmedStrike,
    Kick,
    Grapple,
    Shove,
    BowShot,
    CrossbowShot,
    ThrownWeapon,
    /// The quick strike of an opportunity attack.
    OpportunityStrike,
    // Spells.
    SpellBolt,
    Smite,
    AuraChannel,
    Heal,
    Inspire,
    TouchSpell,
    ConeSpell,
    /// A spell held by concentration (loops).
    Concentrate,
    /// The snapped off-hand gesture of a reaction spell.
    CounterGesture,
    // Defences.
    Parry,
    TwoHandParry,
    ShieldBlock,
    Sidestep,
    Duck,
    /// The step back of a Disengage.
    Backstep,
    RollDodge,
    /// The Dodge action's stance (loops).
    DodgeGuard,
    Brace,
    // Reactions and forced states.
    /// A light hit.
    Flinch(HitDirection),
    /// A heavy hit: a reel and a catching step.
    Stagger(HitDirection),
    /// Dazed on the feet (loops).
    Stunned,
    /// Frightened (loops).
    Cower,
    /// Held fast (loops).
    Restrained,
    // Down.
    /// A fall onto the back (holds, lying face up).
    Knockdown,
    /// A dying fall onto the face (holds, lying face down).
    DeathCollapse,
    /// Lying face down (loops).
    ProneHold,
    /// Lying face up (loops).
    SupineHold,
    /// Crawling face down (loops).
    ProneCrawl,
    GetUpFromFront,
    GetUpFromBack,
    // Utilities.
    /// First aid on one knee.
    Stabilize,
    DrinkPotion,
    PickUp,
    Interact,
    /// The Help action: a pointed warning.
    Help,
    Search,
    Taunt,
    Victory,
}

/// The machine priority of a strike, spell or utility.
const TIER_ACTION: u8 = 1;
/// The machine priority of a defence: it interrupts the figure's own action.
const TIER_DEFENSE: u8 = 2;
/// The machine priority of a reaction to a blow, and of a state forced on the figure.
const TIER_REACTION: u8 = 3;
/// The machine priority of going down, lying and getting up: it interrupts everything.
const TIER_DOWN: u8 = 4;

impl CombatMove {
    /// Every move, grouped as [`CombatGroup::ALL`] is ordered.
    pub const ALL: [Self; 58] = [
        Self::Slash,
        Self::OverheadStrike,
        Self::Thrust,
        Self::TwoHandedSwing,
        Self::DualWieldStrike,
        Self::ShieldBash,
        Self::UnarmedStrike,
        Self::Kick,
        Self::Grapple,
        Self::Shove,
        Self::BowShot,
        Self::CrossbowShot,
        Self::ThrownWeapon,
        Self::OpportunityStrike,
        Self::SpellBolt,
        Self::Smite,
        Self::AuraChannel,
        Self::Heal,
        Self::Inspire,
        Self::TouchSpell,
        Self::ConeSpell,
        Self::Concentrate,
        Self::CounterGesture,
        Self::Parry,
        Self::TwoHandParry,
        Self::ShieldBlock,
        Self::Sidestep,
        Self::Duck,
        Self::Backstep,
        Self::RollDodge,
        Self::DodgeGuard,
        Self::Brace,
        Self::Flinch(HitDirection::Front),
        Self::Flinch(HitDirection::Back),
        Self::Flinch(HitDirection::Left),
        Self::Flinch(HitDirection::Right),
        Self::Stagger(HitDirection::Front),
        Self::Stagger(HitDirection::Back),
        Self::Stagger(HitDirection::Left),
        Self::Stagger(HitDirection::Right),
        Self::Stunned,
        Self::Cower,
        Self::Restrained,
        Self::Knockdown,
        Self::DeathCollapse,
        Self::ProneHold,
        Self::SupineHold,
        Self::ProneCrawl,
        Self::GetUpFromFront,
        Self::GetUpFromBack,
        Self::Stabilize,
        Self::DrinkPotion,
        Self::PickUp,
        Self::Interact,
        Self::Help,
        Self::Search,
        Self::Taunt,
        Self::Victory,
    ];

    /// Its stable name in events, logs and preview requests.
    pub fn id(self) -> String {
        let name = match self {
            Self::Slash => "slash",
            Self::OverheadStrike => "overhead_strike",
            Self::Thrust => "thrust",
            Self::TwoHandedSwing => "two_handed_swing",
            Self::DualWieldStrike => "dual_wield_strike",
            Self::ShieldBash => "shield_bash",
            Self::UnarmedStrike => "unarmed_strike",
            Self::Kick => "kick",
            Self::Grapple => "grapple",
            Self::Shove => "shove",
            Self::BowShot => "bow_shot",
            Self::CrossbowShot => "crossbow_shot",
            Self::ThrownWeapon => "thrown_weapon",
            Self::OpportunityStrike => "opportunity_strike",
            Self::SpellBolt => "spell_bolt",
            Self::Smite => "smite",
            Self::AuraChannel => "aura_channel",
            Self::Heal => "heal",
            Self::Inspire => "inspire",
            Self::TouchSpell => "touch_spell",
            Self::ConeSpell => "cone_spell",
            Self::Concentrate => "concentrate",
            Self::CounterGesture => "counter_gesture",
            Self::Parry => "parry",
            Self::TwoHandParry => "two_hand_parry",
            Self::ShieldBlock => "shield_block",
            Self::Sidestep => "sidestep",
            Self::Duck => "duck",
            Self::Backstep => "backstep",
            Self::RollDodge => "roll_dodge",
            Self::DodgeGuard => "dodge_guard",
            Self::Brace => "brace",
            Self::Flinch(from) => return format!("flinch_{}", from.id()),
            Self::Stagger(from) => return format!("stagger_{}", from.id()),
            Self::Stunned => "stunned",
            Self::Cower => "cower",
            Self::Restrained => "restrained",
            Self::Knockdown => "knockdown",
            Self::DeathCollapse => "death_collapse",
            Self::ProneHold => "prone_hold",
            Self::SupineHold => "supine_hold",
            Self::ProneCrawl => "prone_crawl",
            Self::GetUpFromFront => "get_up_from_front",
            Self::GetUpFromBack => "get_up_from_back",
            Self::Stabilize => "stabilize",
            Self::DrinkPotion => "drink_potion",
            Self::PickUp => "pick_up",
            Self::Interact => "interact",
            Self::Help => "help",
            Self::Search => "search",
            Self::Taunt => "taunt",
            Self::Victory => "victory",
        };
        name.to_owned()
    }

    /// The move named `id` ([`CombatMove::id`]).
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|combat_move| combat_move.id() == id)
    }

    pub fn group(self) -> CombatGroup {
        match self {
            Self::Slash
            | Self::OverheadStrike
            | Self::Thrust
            | Self::TwoHandedSwing
            | Self::DualWieldStrike
            | Self::ShieldBash
            | Self::UnarmedStrike
            | Self::Kick
            | Self::Grapple
            | Self::Shove
            | Self::BowShot
            | Self::CrossbowShot
            | Self::ThrownWeapon
            | Self::OpportunityStrike => CombatGroup::Attack,
            Self::SpellBolt
            | Self::Smite
            | Self::AuraChannel
            | Self::Heal
            | Self::Inspire
            | Self::TouchSpell
            | Self::ConeSpell
            | Self::Concentrate
            | Self::CounterGesture => CombatGroup::Spell,
            Self::Parry
            | Self::TwoHandParry
            | Self::ShieldBlock
            | Self::Sidestep
            | Self::Duck
            | Self::Backstep
            | Self::RollDodge
            | Self::DodgeGuard
            | Self::Brace => CombatGroup::Defense,
            Self::Flinch(_) | Self::Stagger(_) | Self::Stunned | Self::Cower | Self::Restrained => {
                CombatGroup::Reaction
            }
            Self::Knockdown
            | Self::DeathCollapse
            | Self::ProneHold
            | Self::SupineHold
            | Self::ProneCrawl
            | Self::GetUpFromFront
            | Self::GetUpFromBack => CombatGroup::Down,
            Self::Stabilize
            | Self::DrinkPotion
            | Self::PickUp
            | Self::Interact
            | Self::Help
            | Self::Search
            | Self::Taunt
            | Self::Victory => CombatGroup::Utility,
        }
    }

    /// Its machine priority (see the module): 1 an action, 2 a defence, 3 a reaction, 4 down.
    /// A roll ranks with the reactions: once begun, only going down cuts it short before it
    /// is back on its feet.
    pub fn tier(self) -> u8 {
        if self == Self::RollDodge {
            return TIER_REACTION;
        }
        match self.group() {
            CombatGroup::Attack | CombatGroup::Spell | CombatGroup::Utility => TIER_ACTION,
            CombatGroup::Defense => TIER_DEFENSE,
            CombatGroup::Reaction => TIER_REACTION,
            CombatGroup::Down => TIER_DOWN,
        }
    }

    /// How much of the body it takes.
    pub fn body(self) -> ActionBody {
        match self {
            Self::RollDodge
            | Self::Knockdown
            | Self::DeathCollapse
            | Self::ProneHold
            | Self::SupineHold
            | Self::ProneCrawl
            | Self::GetUpFromFront
            | Self::GetUpFromBack => ActionBody::OffFeet,
            Self::Kick
            | Self::Sidestep
            | Self::Duck
            | Self::Backstep
            | Self::DodgeGuard
            | Self::Brace
            | Self::Stagger(_)
            | Self::Stunned
            | Self::Cower
            | Self::Restrained
            | Self::Stabilize
            | Self::PickUp => ActionBody::WholeBody,
            _ => ActionBody::UpperBodyWhenMoving,
        }
    }

    /// Whether it loops until let go: a state.
    pub fn loops(self) -> bool {
        matches!(
            self,
            Self::Concentrate
                | Self::DodgeGuard
                | Self::Stunned
                | Self::Cower
                | Self::Restrained
                | Self::ProneHold
                | Self::SupineHold
                | Self::ProneCrawl
        )
    }

    /// Whether it keeps its last pose until let go: a fall.
    pub fn holds(self) -> bool {
        matches!(self, Self::Knockdown | Self::DeathCollapse)
    }

    /// How the body rests as it starts.
    pub fn starts(self) -> BodyRest {
        match self {
            Self::ProneHold | Self::ProneCrawl | Self::GetUpFromFront => BodyRest::FaceDown,
            Self::SupineHold | Self::GetUpFromBack => BodyRest::FaceUp,
            _ => BodyRest::Guard,
        }
    }

    /// How the body rests as it ends (a state: while it lasts).
    pub fn ends(self) -> BodyRest {
        match self {
            Self::DeathCollapse | Self::ProneHold | Self::ProneCrawl => BodyRest::FaceDown,
            Self::Knockdown | Self::SupineHold => BodyRest::FaceUp,
            _ => BodyRest::Guard,
        }
    }

    /// The get-up from where it ends; `None` when it ends on its feet.
    pub fn recovery(self) -> Option<Self> {
        match self.ends() {
            BodyRest::Guard => None,
            BodyRest::FaceDown => Some(Self::GetUpFromFront),
            BodyRest::FaceUp => Some(Self::GetUpFromBack),
        }
    }

    /// Its place in [`CombatMove::ALL`].
    fn index(self) -> usize {
        match self {
            Self::Slash => 0,
            Self::OverheadStrike => 1,
            Self::Thrust => 2,
            Self::TwoHandedSwing => 3,
            Self::DualWieldStrike => 4,
            Self::ShieldBash => 5,
            Self::UnarmedStrike => 6,
            Self::Kick => 7,
            Self::Grapple => 8,
            Self::Shove => 9,
            Self::BowShot => 10,
            Self::CrossbowShot => 11,
            Self::ThrownWeapon => 12,
            Self::OpportunityStrike => 13,
            Self::SpellBolt => 14,
            Self::Smite => 15,
            Self::AuraChannel => 16,
            Self::Heal => 17,
            Self::Inspire => 18,
            Self::TouchSpell => 19,
            Self::ConeSpell => 20,
            Self::Concentrate => 21,
            Self::CounterGesture => 22,
            Self::Parry => 23,
            Self::TwoHandParry => 24,
            Self::ShieldBlock => 25,
            Self::Sidestep => 26,
            Self::Duck => 27,
            Self::Backstep => 28,
            Self::RollDodge => 29,
            Self::DodgeGuard => 30,
            Self::Brace => 31,
            Self::Flinch(HitDirection::Front) => 32,
            Self::Flinch(HitDirection::Back) => 33,
            Self::Flinch(HitDirection::Left) => 34,
            Self::Flinch(HitDirection::Right) => 35,
            Self::Stagger(HitDirection::Front) => 36,
            Self::Stagger(HitDirection::Back) => 37,
            Self::Stagger(HitDirection::Left) => 38,
            Self::Stagger(HitDirection::Right) => 39,
            Self::Stunned => 40,
            Self::Cower => 41,
            Self::Restrained => 42,
            Self::Knockdown => 43,
            Self::DeathCollapse => 44,
            Self::ProneHold => 45,
            Self::SupineHold => 46,
            Self::ProneCrawl => 47,
            Self::GetUpFromFront => 48,
            Self::GetUpFromBack => 49,
            Self::Stabilize => 50,
            Self::DrinkPotion => 51,
            Self::PickUp => 52,
            Self::Interact => 53,
            Self::Help => 54,
            Self::Search => 55,
            Self::Taunt => 56,
            Self::Victory => 57,
        }
    }

    /// What the synthesizer makes for it.
    fn kind(self) -> AnimKind {
        match self {
            Self::Slash => AnimKind::Attack(AttackStyle::HorizontalSlash),
            Self::OverheadStrike => AnimKind::Attack(AttackStyle::OverheadCleave),
            Self::Thrust => AnimKind::Attack(AttackStyle::LungingThrust),
            Self::TwoHandedSwing => AnimKind::Attack(AttackStyle::TwoHandedSwing),
            Self::DualWieldStrike => AnimKind::Attack(AttackStyle::DualFlurry),
            Self::ShieldBash => AnimKind::Attack(AttackStyle::ShieldBash),
            Self::UnarmedStrike => AnimKind::Attack(AttackStyle::UnarmedStrike),
            Self::Kick => AnimKind::Attack(AttackStyle::Kick),
            Self::Grapple => AnimKind::Attack(AttackStyle::Grapple),
            Self::Shove => AnimKind::Attack(AttackStyle::Shove),
            Self::BowShot => AnimKind::Attack(AttackStyle::BowDrawLoose),
            Self::CrossbowShot => AnimKind::Attack(AttackStyle::CrossbowAimFire),
            Self::ThrownWeapon => AnimKind::Attack(AttackStyle::ThrowWeapon),
            Self::OpportunityStrike => AnimKind::Attack(AttackStyle::OpportunityStrike),
            Self::SpellBolt => AnimKind::SpellCast(SpellStyle::ArcaneBolt),
            Self::Smite => AnimKind::SpellCast(SpellStyle::DivineSmite),
            Self::AuraChannel => AnimKind::SpellCast(SpellStyle::ChannelAura),
            Self::Heal => AnimKind::SpellCast(SpellStyle::HealHands),
            Self::Inspire => AnimKind::SpellCast(SpellStyle::BardInspire),
            Self::TouchSpell => AnimKind::SpellCast(SpellStyle::TouchSpell),
            Self::ConeSpell => AnimKind::SpellCast(SpellStyle::ConeSweep),
            Self::Concentrate => AnimKind::Condition(ConditionStyle::ConcentrationHold),
            Self::CounterGesture => AnimKind::SpellCast(SpellStyle::CounterGesture),
            Self::Parry => AnimKind::DefenseAndReaction(DefenseStyle::Parry),
            Self::TwoHandParry => AnimKind::DefenseAndReaction(DefenseStyle::TwoHandParry),
            Self::ShieldBlock => AnimKind::DefenseAndReaction(DefenseStyle::ShieldBlock),
            Self::Sidestep => AnimKind::DefenseAndReaction(DefenseStyle::SidestepDodge),
            Self::Duck => AnimKind::DefenseAndReaction(DefenseStyle::Duck),
            Self::Backstep => AnimKind::DefenseAndReaction(DefenseStyle::Backstep),
            Self::RollDodge => AnimKind::DefenseAndReaction(DefenseStyle::RollDodge),
            Self::DodgeGuard => AnimKind::Condition(ConditionStyle::DodgeGuard),
            Self::Brace => AnimKind::DefenseAndReaction(DefenseStyle::Brace),
            Self::Flinch(from) => AnimKind::DefenseAndReaction(DefenseStyle::DirectionalFlinch {
                dir_xz: from.push_xz(),
            }),
            Self::Stagger(from) => AnimKind::DefenseAndReaction(DefenseStyle::HeavyStagger {
                dir_xz: from.push_xz(),
            }),
            Self::Stunned => AnimKind::Condition(ConditionStyle::StunnedSway),
            Self::Cower => AnimKind::Condition(ConditionStyle::Cower),
            Self::Restrained => AnimKind::Condition(ConditionStyle::RestrainedStruggle),
            Self::Knockdown => AnimKind::DefenseAndReaction(DefenseStyle::Knockdown),
            Self::DeathCollapse => AnimKind::DefenseAndReaction(DefenseStyle::Collapse),
            Self::ProneHold => AnimKind::Condition(ConditionStyle::ProneHold),
            Self::SupineHold => AnimKind::Condition(ConditionStyle::SupineHold),
            Self::ProneCrawl => AnimKind::Condition(ConditionStyle::ProneCrawl),
            Self::GetUpFromFront => AnimKind::DefenseAndReaction(DefenseStyle::GetUpFromProne),
            Self::GetUpFromBack => AnimKind::DefenseAndReaction(DefenseStyle::GetUpFromBack),
            Self::Stabilize => AnimKind::Utility(UtilityStyle::Stabilize),
            Self::DrinkPotion => AnimKind::Utility(UtilityStyle::DrinkPotion),
            Self::PickUp => AnimKind::Utility(UtilityStyle::PickUp),
            Self::Interact => AnimKind::Utility(UtilityStyle::Interact),
            Self::Help => AnimKind::Utility(UtilityStyle::HelpPoint),
            Self::Search => AnimKind::Utility(UtilityStyle::Search),
            Self::Taunt => AnimKind::Utility(UtilityStyle::Taunt),
            Self::Victory => AnimKind::DefenseAndReaction(DefenseStyle::VictoryCelebrate),
        }
    }

    /// Whether another move of its tier must wait for its key moment (a blow landing, a spell
    /// leaving, a parry meeting the blow, the body reaching the ground) before cutting it
    /// short. Reactions, states, get-ups and utilities can be cut short at once.
    fn releases_at_impact(self) -> bool {
        match self.group() {
            CombatGroup::Attack | CombatGroup::Spell | CombatGroup::Defense => !self.loops(),
            CombatGroup::Down => self.holds(),
            CombatGroup::Reaction | CombatGroup::Utility => false,
        }
    }

    /// How long the move takes to ease in from the pose and the speed the body has as it
    /// starts, in seconds: the one table of entry blends ([`MotionAction::blend_s`]; a move
    /// cut short, or ended, eases out over the same time). What is forced on a figure is
    /// quick, what it chooses unhurried, and a move entered from far off (a state, a move
    /// that starts on the ground) slow.
    ///
    /// | move | seconds |
    /// |---|---|
    /// | a state (looping), or a move that starts lying | 0.4 |
    /// | a reaction: flinch, stagger | 0.1 |
    /// | going down: knockdown, collapse | 0.2 |
    /// | a defence: parry, block, dodge | 0.15 |
    /// | an attack or a spell | 0.2 |
    /// | a utility, taunt or dance | 0.25 |
    pub fn entry_blend_s(self) -> f32 {
        if self.loops() || self.starts() != BodyRest::Guard {
            return 0.4;
        }
        match self.group() {
            CombatGroup::Reaction => 0.1,
            CombatGroup::Defense => 0.15,
            CombatGroup::Down | CombatGroup::Attack | CombatGroup::Spell => 0.2,
            CombatGroup::Utility => 0.25,
        }
    }

    /// The machine action that plays `clip` as this move, by the move's own rules;
    /// `release_s` is the clip's key moment, if it has one.
    pub(crate) fn action(
        self,
        clip: impl Into<Arc<StandardClip>>,
        release_s: Option<f32>,
    ) -> MotionAction {
        let mut action = MotionAction::new(&self.id(), clip)
            .with_priority(self.tier())
            .with_body(self.body());
        if let Some(release_s) = release_s.filter(|_| self.releases_at_impact()) {
            action = action.with_release_s(release_s);
        }
        action = action.with_blend_s(self.entry_blend_s());
        if self.loops() {
            action.looping()
        } else if self.holds() {
            action.held()
        } else {
            action
        }
    }
}

/// One clip a combat move for one figure (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct CombatCatalog {
    stand: Arc<StandardClip>,
    actions: Vec<MotionAction>,
}

impl CombatCatalog {
    /// Every move synthesized for a figure holding `weapon` in its `handedness` hand, moving
    /// with `weight`.
    pub fn synthesized(
        weapon: WeaponClass,
        handedness: Handedness,
        weight: WeightClass,
    ) -> Result<Self, AnimError> {
        let request = |kind| SynthRequest {
            weapon,
            handedness,
            weight,
            ..SynthRequest::new(kind)
        };
        let stand = Arc::new(synthesize(&request(AnimKind::IdleGuard))?.clip);
        let actions = CombatMove::ALL
            .into_iter()
            .map(|combat_move| {
                let synth = synthesize(&request(combat_move.kind()))?;
                Ok(combat_move.action(synth.clip, synth.impact_s))
            })
            .collect::<Result<Vec<_>, AnimError>>()?;
        Ok(Self { stand, actions })
    }

    /// The looping guard every standing move starts and ends in: the machine's stance.
    pub fn stand(&self) -> &StandardClip {
        &self.stand
    }

    /// The machine action of `combat_move`: hand a copy to
    /// [`MotionMachine::act`](crate::MotionMachine::act).
    pub fn action(&self, combat_move: CombatMove) -> &MotionAction {
        &self.actions[combat_move.index()]
    }

    /// Plays `combat_move` with `clip`, an imported clip the caller resolved from its asset
    /// manifest, in place of the synthesized one. `release_s` is the clip's key moment (its
    /// blow landing), in seconds. The move keeps its tier, body share, hold and loop. An
    /// imported clip should start and end where the move does ([`CombatMove::starts`],
    /// [`CombatMove::ends`]); the machine's blends hide what difference is left.
    pub fn set_imported(
        &mut self,
        combat_move: CombatMove,
        clip: impl Into<Arc<StandardClip>>,
        release_s: Option<f32>,
    ) {
        self.actions[combat_move.index()] = combat_move.action(clip, release_s);
    }

    /// Stands in `clip`, an imported looping guard the caller resolved from its asset
    /// manifest, in place of the synthesized one: the guard the imported moves start and end
    /// in.
    pub fn set_imported_stand(&mut self, clip: impl Into<Arc<StandardClip>>) {
        self.stand = clip.into();
    }
}

//! What a motion database's clips are: the closed sets its index is keyed by. A clip is one of
//! the combat catalog's moves ([`CombatMove`]), a move a weapon class adds to those
//! ([`WeaponMove`]), a walk or run ([`GaitMove`]), a dance ([`DanceMove`]), a taunt
//! ([`TauntMove`]), a way of casting ([`SpellMove`]) or standing at ease. Every key is fixed here;
//! the index and callers name moves by these types, and a string is only ever a key read from
//! or written to a file or a request.
use df_rig::{StandardBone, StandardPose, Vec3, WeaponClass};

use crate::body::BodyProportions;
use crate::combat::{CombatGroup, CombatMove, HitDirection};

/// What a clip is for: how the database files it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionKind {
    /// A looping stance: a guard, standing at ease.
    Stance,
    /// A walk or run, as one looping cycle in place.
    Locomotion,
    Attack,
    Defense,
    /// A flinch or stagger from a blow, and the states forced on a figure.
    Reaction,
    /// Going down, lying and getting up.
    Down,
    Spell,
    Utility,
    /// A dance: an emote that may loop.
    Dance,
    /// A taunt or a cheer: a one-shot emote.
    Taunt,
}

impl MotionKind {
    pub const ALL: [Self; 10] = [
        Self::Stance,
        Self::Locomotion,
        Self::Attack,
        Self::Defense,
        Self::Reaction,
        Self::Down,
        Self::Spell,
        Self::Utility,
        Self::Dance,
        Self::Taunt,
    ];

    /// Its key in the index.
    pub fn key(self) -> &'static str {
        match self {
            Self::Stance => "stance",
            Self::Locomotion => "locomotion",
            Self::Attack => "attack",
            Self::Defense => "defense",
            Self::Reaction => "reaction",
            Self::Down => "down",
            Self::Spell => "spell",
            Self::Utility => "utility",
            Self::Dance => "dance",
            Self::Taunt => "taunt",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }

    fn of_group(group: CombatGroup) -> Self {
        match group {
            CombatGroup::Attack => Self::Attack,
            CombatGroup::Spell => Self::Spell,
            CombatGroup::Defense => Self::Defense,
            CombatGroup::Reaction => Self::Reaction,
            CombatGroup::Down => Self::Down,
            CombatGroup::Utility => Self::Utility,
        }
    }
}

/// A walk or run of the database, slowest to fastest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GaitMove {
    Walk,
    WalkBrisk,
    Jog,
    Run,
    Sprint,
}

impl GaitMove {
    pub const ALL: [Self; 5] = [
        Self::Walk,
        Self::WalkBrisk,
        Self::Jog,
        Self::Run,
        Self::Sprint,
    ];

    /// Its key in the index.
    pub fn key(self) -> &'static str {
        match self {
            Self::Walk => "walk",
            Self::WalkBrisk => "walk_brisk",
            Self::Jog => "jog",
            Self::Run => "run",
            Self::Sprint => "sprint",
        }
    }
}

/// The way a weapon's cut travels, seen from the figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StrikeDirection {
    LeftToRight,
    RightToLeft,
    Down,
    Up,
}

impl StrikeDirection {
    pub const ALL: [Self; 4] = [Self::LeftToRight, Self::RightToLeft, Self::Down, Self::Up];
}

/// The line a block covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockLine {
    High,
    Front,
    Low,
}

impl BlockLine {
    pub const ALL: [Self; 3] = [Self::High, Self::Front, Self::Low];
}

/// A move a weapon class has beyond the combat catalog's: its guard, its directed strikes and
/// blocks, and what only that kind of weapon does. A weapon class's own thrust and parry are
/// the catalog's ([`CombatMove::Thrust`], [`CombatMove::Parry`]).
///
/// The bare-handed moves are here too. As in the catalog, where an unarmed strike is a move
/// any figure makes whatever it holds, "unarmed" is no weapon class: its moves are filed for
/// any weapon, and its guard, parry and heavy blow have their own keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WeaponMove {
    /// The class's looping guard: the stance its moves start and end in.
    Guard,
    Strike(StrikeDirection),
    /// A committed, full-weight blow.
    Heavy,
    /// A short approach into contact. The grid still owns root travel.
    Charge,
    SweepLow,
    Block(BlockLine),
    /// A blow with the shield.
    Bash,
    /// A weapon strike from behind the shield.
    StrikeFromCover,
    NockAndDraw,
    Loose,
    /// Aiming, held (loops).
    AimHold,
    AimAndFire,
    Reload,
    /// Bring a carried item into guard. The key moment is palm contact.
    Equip,
    /// Return an item to its sling or belt. The key moment is letting go.
    Stow,
    FlickForward,
    CircleCast,
    OverheadCast,
    /// A wand pointed and held on a target (loops).
    PointAndHold,
    /// A staff planted and channelled through (loops).
    PlantAndChannel,
    OverhandThrow,
    SidearmThrow,
    UnderhandToss,
    Jab,
    Cross,
    Hook,
    Uppercut,
    KickFront,
    KickRound,
    /// The bare-handed guard (loops).
    UnarmedGuard,
    UnarmedParry,
    UnarmedHeavy,
}

impl WeaponMove {
    pub const ALL: [Self; 37] = [
        Self::Guard,
        Self::Strike(StrikeDirection::LeftToRight),
        Self::Strike(StrikeDirection::RightToLeft),
        Self::Strike(StrikeDirection::Down),
        Self::Strike(StrikeDirection::Up),
        Self::Heavy,
        Self::Charge,
        Self::SweepLow,
        Self::Block(BlockLine::High),
        Self::Block(BlockLine::Front),
        Self::Block(BlockLine::Low),
        Self::Bash,
        Self::StrikeFromCover,
        Self::NockAndDraw,
        Self::Loose,
        Self::AimHold,
        Self::AimAndFire,
        Self::Reload,
        Self::Equip,
        Self::Stow,
        Self::FlickForward,
        Self::CircleCast,
        Self::OverheadCast,
        Self::PointAndHold,
        Self::PlantAndChannel,
        Self::OverhandThrow,
        Self::SidearmThrow,
        Self::UnderhandToss,
        Self::Jab,
        Self::Cross,
        Self::Hook,
        Self::Uppercut,
        Self::KickFront,
        Self::KickRound,
        Self::UnarmedGuard,
        Self::UnarmedParry,
        Self::UnarmedHeavy,
    ];

    /// Its key in the index, in events and in preview requests.
    pub fn key(self) -> &'static str {
        match self {
            Self::Guard => "guard",
            Self::Strike(StrikeDirection::LeftToRight) => "strike_left_to_right",
            Self::Strike(StrikeDirection::RightToLeft) => "strike_right_to_left",
            Self::Strike(StrikeDirection::Down) => "strike_down",
            Self::Strike(StrikeDirection::Up) => "strike_up",
            Self::Heavy => "heavy",
            Self::Charge => "charge",
            Self::SweepLow => "sweep_low",
            Self::Block(BlockLine::High) => "block_high",
            Self::Block(BlockLine::Front) => "block_front",
            Self::Block(BlockLine::Low) => "block_low",
            Self::Bash => "bash",
            Self::StrikeFromCover => "strike_from_cover",
            Self::NockAndDraw => "nock_and_draw",
            Self::Loose => "loose",
            Self::AimHold => "aim_hold",
            Self::AimAndFire => "aim_and_fire",
            Self::Reload => "reload",
            Self::Equip => "equip",
            Self::Stow => "stow",
            Self::FlickForward => "flick_forward",
            Self::CircleCast => "circle_cast",
            Self::OverheadCast => "overhead_cast",
            Self::PointAndHold => "point_and_hold",
            Self::PlantAndChannel => "plant_and_channel",
            Self::OverhandThrow => "overhand_throw",
            Self::SidearmThrow => "sidearm_throw",
            Self::UnderhandToss => "underhand_toss",
            Self::Jab => "jab",
            Self::Cross => "cross",
            Self::Hook => "hook",
            Self::Uppercut => "uppercut",
            Self::KickFront => "kick_front",
            Self::KickRound => "kick_round",
            Self::UnarmedGuard => "unarmed_guard",
            Self::UnarmedParry => "unarmed_parry",
            Self::UnarmedHeavy => "unarmed_heavy",
        }
    }

    pub fn kind(self) -> MotionKind {
        match self {
            Self::Guard | Self::UnarmedGuard => MotionKind::Stance,
            Self::Block(_) | Self::UnarmedParry => MotionKind::Defense,
            Self::FlickForward
            | Self::CircleCast
            | Self::OverheadCast
            | Self::PointAndHold
            | Self::PlantAndChannel => MotionKind::Spell,
            Self::Reload | Self::Equip | Self::Stow => MotionKind::Utility,
            _ => MotionKind::Attack,
        }
    }

    /// The catalog move whose machine rules it plays by (its tier, how much of the body it
    /// takes, whether it loops or holds, where the body starts and ends): a weapon move adds
    /// a clip, never a rule. `None` for a guard, which is a stance and not an action.
    pub fn plays_as(self) -> Option<CombatMove> {
        Some(match self {
            Self::Guard | Self::UnarmedGuard => return None,
            Self::Strike(_) | Self::SweepLow | Self::StrikeFromCover => CombatMove::Slash,
            Self::Heavy | Self::Charge => CombatMove::TwoHandedSwing,
            Self::Block(_) => CombatMove::ShieldBlock,
            Self::Bash => CombatMove::ShieldBash,
            Self::NockAndDraw | Self::Loose => CombatMove::BowShot,
            Self::AimAndFire => CombatMove::CrossbowShot,
            // The looping holds play by the one looping upper-body action of the catalog.
            Self::AimHold | Self::PointAndHold | Self::PlantAndChannel => CombatMove::Concentrate,
            Self::Reload | Self::Equip | Self::Stow => CombatMove::Interact,
            Self::FlickForward | Self::CircleCast | Self::OverheadCast => CombatMove::SpellBolt,
            Self::OverhandThrow | Self::SidearmThrow | Self::UnderhandToss => {
                CombatMove::ThrownWeapon
            }
            Self::Jab | Self::Cross | Self::Hook | Self::Uppercut | Self::UnarmedHeavy => {
                CombatMove::UnarmedStrike
            }
            Self::KickFront | Self::KickRound => CombatMove::Kick,
            Self::UnarmedParry => CombatMove::Parry,
        })
    }

    /// The weapon move that plays catalog move `combat_move` for a weapon class that has it:
    /// a class's own cut for the catalog's slash, its shot for the catalog's, and so on.
    /// `None` for a catalog move no weapon move stands for.
    pub fn standing_for(combat_move: CombatMove) -> Option<Self> {
        Some(match combat_move {
            CombatMove::Slash => Self::Strike(StrikeDirection::RightToLeft),
            CombatMove::OverheadStrike => Self::Strike(StrikeDirection::Down),
            CombatMove::TwoHandedSwing => Self::Heavy,
            CombatMove::ShieldBash => Self::Bash,
            CombatMove::ShieldBlock => Self::Block(BlockLine::Front),
            CombatMove::BowShot => Self::Loose,
            CombatMove::CrossbowShot => Self::AimAndFire,
            CombatMove::ThrownWeapon => Self::OverhandThrow,
            CombatMove::SpellBolt => Self::FlickForward,
            _ => return None,
        })
    }
}

/// Which way a directed move goes, for naming one by its family and direction
/// ([`MotionMove::directed`]): a strike's cut, a block's line, where a blow comes from, a kick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionDirection {
    LeftToRight,
    RightToLeft,
    Down,
    Up,
    High,
    Front,
    Low,
    Back,
    Left,
    Right,
    Round,
}

impl MotionDirection {
    pub const ALL: [Self; 11] = [
        Self::LeftToRight,
        Self::RightToLeft,
        Self::Down,
        Self::Up,
        Self::High,
        Self::Front,
        Self::Low,
        Self::Back,
        Self::Left,
        Self::Right,
        Self::Round,
    ];

    /// Its key in a preview request, and the end of a directed move's key.
    pub fn key(self) -> &'static str {
        match self {
            Self::LeftToRight => "left_to_right",
            Self::RightToLeft => "right_to_left",
            Self::Down => "down",
            Self::Up => "up",
            Self::High => "high",
            Self::Front => "front",
            Self::Low => "low",
            Self::Back => "back",
            Self::Left => "left",
            Self::Right => "right",
            Self::Round => "round",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|direction| direction.key() == key)
    }
}

/// A family of moves told apart by a direction ([`MotionMove::directed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionFamily {
    /// A weapon's cut: left to right, right to left, down or up.
    Strike,
    /// A block's line: high, front or low.
    Block,
    /// A light hit from the front, back, left or right.
    Flinch,
    /// A heavy hit, likewise.
    Stagger,
    /// A kick to the front or round.
    Kick,
}

impl MotionFamily {
    pub const ALL: [Self; 5] = [
        Self::Strike,
        Self::Block,
        Self::Flinch,
        Self::Stagger,
        Self::Kick,
    ];

    /// Its key in a preview request, and the start of a directed move's key.
    pub fn key(self) -> &'static str {
        match self {
            Self::Strike => "strike",
            Self::Block => "block",
            Self::Flinch => "flinch",
            Self::Stagger => "stagger",
            Self::Kick => "kick",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|family| family.key() == key)
    }
}

/// How a defence answers an attack ([`crate::MotionDatabase::answers_to`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefenceKind {
    /// The body leaves the blow's way: a sidestep, a duck, a step back, a roll.
    Dodge,
    /// A weapon, shield or hand meets the blow: a parry or a block.
    Parry,
}

impl DefenceKind {
    pub const ALL: [Self; 2] = [Self::Dodge, Self::Parry];

    /// Its key in a preview request.
    pub fn key(self) -> &'static str {
        match self {
            Self::Dodge => "dodge",
            Self::Parry => "parry",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// How a defence takes the body out of a blow's way: what its evasion is measured by
/// ([`Evasion::measure`]) and so when it peaks ([`crate::MotionAnswer::evasion_peak_s`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Evasion {
    /// The head drops under the blow (a duck).
    Under,
    /// The hips move to a side (a sidestep).
    Aside,
    /// The hips move back (a step back).
    Back,
    /// The hips leave their place any way across the ground (a roll).
    Away,
    /// A hand carries the weapon or the shield into the blow's way (a parry, a block).
    Block,
}

impl Evasion {
    /// How far a body of proportions `body` in `pose` has evaded this way since it stood in
    /// `start`, in metres: the head's drop, the hips' way aside, back or across the ground,
    /// or the further-moved hand's way from where the hips carry it.
    pub fn measure(self, body: &BodyProportions, start: &StandardPose, pose: &StandardPose) -> f32 {
        let (from, to) = (body.joint_positions(start), body.joint_positions(pose));
        let moved = |bone: StandardBone| to[bone.index()] - from[bone.index()];
        let hips = moved(StandardBone::Hips);
        match self {
            Self::Under => -moved(StandardBone::Head).y,
            Self::Aside => hips.x.abs(),
            Self::Back => -hips.z,
            Self::Away => Vec3::new(hips.x, 0.0, hips.z).length(),
            Self::Block => [StandardBone::LeftHand, StandardBone::RightHand]
                .into_iter()
                .map(|hand| (moved(hand) - hips).length())
                .fold(0.0, f32::max),
        }
    }
}

/// The line an attack comes in on: what decides which defences answer it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttackLine {
    /// A cut across the body at trunk or head height.
    Across,
    /// A blow coming down on the body or rising into it.
    Vertical,
    /// A sweep at the legs.
    Low,
    /// A blow straight in: a thrust, a punch, a push.
    Straight,
    /// A shot, a throw or a spell crossing the distance.
    Missile,
}

impl AttackLine {
    pub const ALL: [Self; 5] = [
        Self::Across,
        Self::Vertical,
        Self::Low,
        Self::Straight,
        Self::Missile,
    ];

    /// Its key for a caller that names lines (a rules script).
    pub fn key(self) -> &'static str {
        match self {
            Self::Across => "across",
            Self::Vertical => "vertical",
            Self::Low => "low",
            Self::Straight => "straight",
            Self::Missile => "missile",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|line| line.key() == key)
    }
}

/// What a defender must hold for a defence to be its to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wield {
    Anything,
    /// A weapon held in both hands (one with a second grip).
    TwoHanded,
    Shield,
    /// No weapon class at all.
    Nothing,
}

impl Wield {
    fn held_by(self, weapon: Option<WeaponClass>) -> bool {
        match self {
            Self::Anything => true,
            Self::TwoHanded => {
                weapon.is_some_and(|class| class.default_secondary_grip_m().is_some())
            }
            Self::Shield => weapon == Some(WeaponClass::Shield),
            Self::Nothing => weapon.is_none(),
        }
    }
}

use AttackLine::{Across, Low, Missile, Straight, Vertical};

/// Every defence, how it answers and evades, the lines it answers and what the defender must
/// hold: the one table [`MotionMove::defences`] reads, dodges first.
const DEFENCES: [(MotionMove, DefenceKind, Evasion, &[AttackLine], Wield); 11] = [
    (
        MotionMove::Combat(CombatMove::Sidestep),
        DefenceKind::Dodge,
        Evasion::Aside,
        &[Vertical, Straight, Missile],
        Wield::Anything,
    ),
    (
        MotionMove::Combat(CombatMove::Duck),
        DefenceKind::Dodge,
        Evasion::Under,
        &[Across, Missile],
        Wield::Anything,
    ),
    (
        MotionMove::Combat(CombatMove::Backstep),
        DefenceKind::Dodge,
        Evasion::Back,
        &[Across, Vertical, Low, Straight],
        Wield::Anything,
    ),
    (
        MotionMove::Combat(CombatMove::RollDodge),
        DefenceKind::Dodge,
        Evasion::Away,
        &[Across, Vertical, Low, Straight, Missile],
        Wield::Anything,
    ),
    (
        MotionMove::Combat(CombatMove::Parry),
        DefenceKind::Parry,
        Evasion::Block,
        &[Across, Vertical, Straight],
        Wield::Anything,
    ),
    (
        MotionMove::Combat(CombatMove::TwoHandParry),
        DefenceKind::Parry,
        Evasion::Block,
        &[Across, Vertical],
        Wield::TwoHanded,
    ),
    (
        MotionMove::Weapon(WeaponMove::UnarmedParry),
        DefenceKind::Parry,
        Evasion::Block,
        &[Across, Straight],
        Wield::Nothing,
    ),
    (
        MotionMove::Combat(CombatMove::ShieldBlock),
        DefenceKind::Parry,
        Evasion::Block,
        &[Across, Vertical, Straight, Missile],
        Wield::Shield,
    ),
    (
        MotionMove::Weapon(WeaponMove::Block(BlockLine::High)),
        DefenceKind::Parry,
        Evasion::Block,
        &[Vertical],
        Wield::Shield,
    ),
    (
        MotionMove::Weapon(WeaponMove::Block(BlockLine::Front)),
        DefenceKind::Parry,
        Evasion::Block,
        &[Across, Straight, Missile],
        Wield::Shield,
    ),
    (
        MotionMove::Weapon(WeaponMove::Block(BlockLine::Low)),
        DefenceKind::Parry,
        Evasion::Block,
        &[Low],
        Wield::Shield,
    ),
];

/// A closed set of moves keyed by name: the enum, every member in order (`ALL`), each one's
/// key in the index, in events and in preview requests (`key`), and the member a key names
/// (`from_key`).
macro_rules! keyed {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $member:ident => $key:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$doc])* $member,)+
        }

        impl $name {
            pub const ALL: [Self; [$($key),+].len()] = [$(Self::$member),+];

            /// Its key in the index, in events and in preview requests.
            pub fn key(self) -> &'static str {
                match self {
                    $(Self::$member => $key,)+
                }
            }

            pub fn from_key(key: &str) -> Option<Self> {
                Self::ALL.into_iter().find(|member| member.key() == key)
            }
        }
    };
}

keyed! {
    /// A dance: a whole-body emote a figure does where it stands, once or looped until let
    /// go ([`crate::MotionFit::Loop`]). Generic body movement only.
    DanceMove {
        ArmLinkSwing => "dance_arm_link_swing",
        ArmWaveSway => "dance_arm_wave_sway",
        ClapSidestep => "dance_clap_sidestep",
        CourtlyBowStep => "dance_courtly_bow_step",
        DrunkenStagger => "dance_drunken_stagger",
        HeadBobTwoStep => "dance_head_bob_two_step",
        HeelToeHop => "dance_heel_toe_hop",
        KneeSlapJig => "dance_knee_slap_jig",
        RitualCircle => "dance_ritual_circle",
        ShoulderShimmy => "dance_shoulder_shimmy",
        SpinningReel => "dance_spinning_reel",
        SquatKick => "dance_squat_kick",
        StompingJig => "dance_stomping_jig",
        TwirlFlourish => "dance_twirl_flourish",
        VictoryJumps => "dance_victory_jumps",
        WarriorStomp => "dance_warrior_stomp",
    }
}

keyed! {
    /// A taunt: a one-shot gesture made at someone, that ends where and facing as it began.
    /// The catalog's own taunt and victory cheer ([`CombatMove::Taunt`],
    /// [`CombatMove::Victory`]) are filed with these ([`MotionKind::Taunt`]).
    TauntMove {
        ArmsWide => "taunt_arms_wide",
        BackWaveOff => "taunt_back_wave_off",
        BeckonBothHands => "taunt_beckon_both_hands",
        BeckonOneHand => "taunt_beckon_one_hand",
        ChestThump => "taunt_chest_thump",
        DustShoulder => "taunt_dust_shoulder",
        FingerWag => "taunt_finger_wag",
        FlexArms => "taunt_flex_arms",
        HeadBackLaugh => "taunt_head_back_laugh",
        MockingBow => "taunt_mocking_bow",
        PointLaugh => "taunt_point_laugh",
        Shrug => "taunt_shrug",
        SlowClap => "taunt_slow_clap",
        StompRoar => "taunt_stomp_roar",
        YawnStretch => "taunt_yawn_stretch",
    }
}

keyed! {
    /// A way of casting a spell beyond the catalog's and the wand's and staff's own: a body
    /// shape for any spell, chosen by what it looks like ([`SpellShape`],
    /// [`crate::MotionDatabase::spells`]). What the spell does is the rules' to say.
    SpellMove {
        Backlash => "spell_backlash",
        CircleThrust => "spell_circle_thrust",
        ClapSpread => "spell_clap_spread",
        CrossShieldPush => "spell_cross_shield_push",
        FingerFlick => "spell_finger_flick",
        FistToSky => "spell_fist_to_sky",
        GatherThrowDown => "spell_gather_throw_down",
        GroundSlam => "spell_ground_slam",
        LiftPalms => "spell_lift_palms",
        LongChannel => "spell_long_channel",
        Chant => "spell_chant",
        OverarmThrow => "spell_overarm_throw",
        PrayerOpen => "spell_prayer_open",
        PullToChest => "spell_pull_to_chest",
        PushOneHand => "spell_push_one_hand",
        PushTwoHands => "spell_push_two_hands",
        SpinThrust => "spell_spin_thrust",
        SummonFromGround => "spell_summon_from_ground",
        SweepArc => "spell_sweep_arc",
        TwoFingerPoint => "spell_two_finger_point",
        WardCircle => "spell_ward_circle",
        WhisperRelease => "spell_whisper_release",
    }
}

keyed! {
    /// How many hands a spell is cast with.
    SpellHands {
        One => "one",
        Two => "two",
    }
}

keyed! {
    /// Where a spell is sent as it leaves: where the casting hands are at the release.
    SpellDirection {
        /// Out ahead of the caster.
        Forward => "forward",
        /// Over the caster's head.
        Up => "up",
        /// At the ground.
        Down => "down",
        /// Swept round the caster.
        Around => "around",
        /// At the caster's own body.
        Inward => "inward",
    }
}

keyed! {
    /// How long a spell takes to leave: its effort.
    SpellEffort {
        /// Released within [`SpellShape::QUICK_S`] seconds.
        Quick => "quick",
        Standard => "standard",
        /// Released after [`SpellShape::CHANNEL_S`] seconds, or a looping hold.
        Channel => "channel",
    }
}

/// What casting a spell looks like, measured from its clip when the database was built
/// ([`crate::spell_shape`]) and kept in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpellShape {
    pub hands: SpellHands,
    pub direction: SpellDirection,
    pub effort: SpellEffort,
    /// Whether the cast needs an empty hand: it is made with both hands or with the off
    /// hand. A cast made by the main hand alone works with a wand or a staff in that hand.
    pub needs_free_hand: bool,
}

impl SpellShape {
    /// The latest a quick spell leaves and the earliest a channelled one does, in seconds.
    pub const QUICK_S: f32 = 0.9;
    pub const CHANNEL_S: f32 = 2.2;
}

/// Which spells to list ([`crate::MotionDatabase::spells`]): each `Some` must be the spell's
/// own; the default asks for every spell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpellQuery {
    pub hands: Option<SpellHands>,
    pub direction: Option<SpellDirection>,
    pub effort: Option<SpellEffort>,
    pub needs_free_hand: Option<bool>,
}

impl SpellQuery {
    /// Whether `shape` is one the query asks for.
    pub fn admits(&self, shape: &SpellShape) -> bool {
        self.hands.is_none_or(|hands| hands == shape.hands)
            && self
                .direction
                .is_none_or(|direction| direction == shape.direction)
            && self.effort.is_none_or(|effort| effort == shape.effort)
            && self
                .needs_free_hand
                .is_none_or(|needs| needs == shape.needs_free_hand)
    }
}

/// Anything a database clip can be (see the module).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionMove {
    Combat(CombatMove),
    Weapon(WeaponMove),
    Gait(GaitMove),
    Dance(DanceMove),
    Taunt(TauntMove),
    Spell(SpellMove),
    /// Standing at ease, no guard (loops).
    Idle,
    /// Wounded stance, layered onto the active guard while at rest.
    PainedIdle,
}

impl MotionMove {
    /// Its key in the index, in events and in preview requests: a combat move's id, or the
    /// weapon move's, gait's, dance's, taunt's, spell's or idle's own key.
    pub fn key(self) -> String {
        match self {
            Self::Combat(combat_move) => combat_move.id(),
            Self::Weapon(weapon_move) => weapon_move.key().to_owned(),
            Self::Gait(gait) => gait.key().to_owned(),
            Self::Dance(dance) => dance.key().to_owned(),
            Self::Taunt(taunt) => taunt.key().to_owned(),
            Self::Spell(spell) => spell.key().to_owned(),
            Self::Idle => "idle".to_owned(),
            Self::PainedIdle => "pained_idle".to_owned(),
        }
    }

    /// The move keyed `key`. A key the catalog has is the catalog's move (a weapon class's
    /// `thrust` is [`CombatMove::Thrust`] for that class).
    pub fn from_key(key: &str) -> Option<Self> {
        if let Some(combat_move) = CombatMove::from_id(key) {
            return Some(Self::Combat(combat_move));
        }
        let weapon = WeaponMove::ALL.into_iter().map(Self::Weapon);
        let gaits = GaitMove::ALL.into_iter().map(Self::Gait);
        let dances = DanceMove::ALL.into_iter().map(Self::Dance);
        let taunts = TauntMove::ALL.into_iter().map(Self::Taunt);
        let spells = SpellMove::ALL.into_iter().map(Self::Spell);
        weapon
            .chain(gaits)
            .chain(dances)
            .chain(taunts)
            .chain(spells)
            .chain([Self::Idle, Self::PainedIdle])
            .find(|motion| motion.key() == key)
    }

    /// The move of `family` that goes `direction`: a strike going
    /// [`MotionDirection::LeftToRight`], a block going `High`, a flinch or stagger from the
    /// `Front`, a kick going `Round`. `None` when the family has no such move.
    pub fn directed(family: MotionFamily, direction: MotionDirection) -> Option<Self> {
        use MotionDirection as D;
        let hit = |direction| {
            Some(match direction {
                D::Front => HitDirection::Front,
                D::Back => HitDirection::Back,
                D::Left => HitDirection::Left,
                D::Right => HitDirection::Right,
                _ => return None,
            })
        };
        Some(match (family, direction) {
            (MotionFamily::Strike, D::LeftToRight) => {
                Self::Weapon(WeaponMove::Strike(StrikeDirection::LeftToRight))
            }
            (MotionFamily::Strike, D::RightToLeft) => {
                Self::Weapon(WeaponMove::Strike(StrikeDirection::RightToLeft))
            }
            (MotionFamily::Strike, D::Down) => {
                Self::Weapon(WeaponMove::Strike(StrikeDirection::Down))
            }
            (MotionFamily::Strike, D::Up) => Self::Weapon(WeaponMove::Strike(StrikeDirection::Up)),
            (MotionFamily::Block, D::High) => Self::Weapon(WeaponMove::Block(BlockLine::High)),
            (MotionFamily::Block, D::Front) => Self::Weapon(WeaponMove::Block(BlockLine::Front)),
            (MotionFamily::Block, D::Low) => Self::Weapon(WeaponMove::Block(BlockLine::Low)),
            (MotionFamily::Flinch, from) => Self::Combat(CombatMove::Flinch(hit(from)?)),
            (MotionFamily::Stagger, from) => Self::Combat(CombatMove::Stagger(hit(from)?)),
            (MotionFamily::Kick, D::Front) => Self::Weapon(WeaponMove::KickFront),
            (MotionFamily::Kick, D::Round) => Self::Weapon(WeaponMove::KickRound),
            _ => return None,
        })
    }

    /// The line this attack comes in on; `None` for a move that is not an attack on someone
    /// (a defence, a stance, a spell cast on oneself or an ally, a looping hold).
    pub fn attack_line(self) -> Option<AttackLine> {
        use CombatMove as C;
        use WeaponMove as W;
        Some(match self {
            Self::Combat(combat_move) => match combat_move {
                C::Slash | C::TwoHandedSwing | C::DualWieldStrike | C::OpportunityStrike => Across,
                C::OverheadStrike | C::Smite => Vertical,
                C::Thrust
                | C::ShieldBash
                | C::UnarmedStrike
                | C::Kick
                | C::Grapple
                | C::Shove
                | C::TouchSpell => Straight,
                C::BowShot | C::CrossbowShot | C::ThrownWeapon | C::SpellBolt | C::ConeSpell => {
                    Missile
                }
                _ => return None,
            },
            Self::Weapon(weapon_move) => match weapon_move {
                W::Strike(StrikeDirection::LeftToRight | StrikeDirection::RightToLeft)
                | W::Heavy
                | W::Charge
                | W::Hook
                | W::KickRound => Across,
                W::Strike(StrikeDirection::Down | StrikeDirection::Up)
                | W::Uppercut
                | W::UnarmedHeavy => Vertical,
                W::SweepLow => Low,
                W::Bash | W::StrikeFromCover | W::Jab | W::Cross | W::KickFront => Straight,
                W::Loose
                | W::AimAndFire
                | W::FlickForward
                | W::CircleCast
                | W::OverheadCast
                | W::OverhandThrow
                | W::SidearmThrow
                | W::UnderhandToss => Missile,
                _ => return None,
            },
            // A way of casting is not an attack by itself: what its spell does is the
            // rules' to say.
            Self::Gait(_)
            | Self::Dance(_)
            | Self::Taunt(_)
            | Self::Spell(_)
            | Self::Idle
            | Self::PainedIdle => {
                return None;
            }
        })
    }

    /// How this move defends: a dodge or a parry; `None` for a move that answers no attack.
    pub fn defence_kind(self) -> Option<DefenceKind> {
        DEFENCES
            .iter()
            .find(|(defence, ..)| *defence == self)
            .map(|(_, kind, ..)| *kind)
    }

    /// The lines of attack this defence answers ([`MotionMove::defences`], read the other
    /// way); none for a move that is no defence. What the defender must hold for it is
    /// [`MotionMove::defences`]'s to say.
    pub fn answers(self) -> &'static [AttackLine] {
        DEFENCES
            .iter()
            .find(|(defence, ..)| *defence == self)
            .map_or(&[], |(.., lines, _)| *lines)
    }

    /// How this defence takes the body out of a blow's way; `None` for a move that answers no
    /// attack.
    pub fn evasion(self) -> Option<Evasion> {
        DEFENCES
            .iter()
            .find(|(defence, ..)| *defence == self)
            .map(|(_, _, evasion, ..)| *evasion)
    }

    /// The defences that answer an attack coming in on `line`, for a defender holding
    /// `weapon` (`None`: nothing), dodges first: each with how it answers. Which of them a
    /// database has clips for is [`crate::MotionDatabase::answers_to`]'s to say.
    pub fn defences(
        line: AttackLine,
        weapon: Option<WeaponClass>,
    ) -> impl Iterator<Item = (Self, DefenceKind)> {
        DEFENCES
            .iter()
            .filter(move |(.., lines, wield)| lines.contains(&line) && wield.held_by(weapon))
            .map(|(defence, kind, ..)| (*defence, *kind))
    }

    /// How the database files it. The catalog's taunt and victory cheer are filed with the
    /// taunts, not with its other utility moves: an emote has one home.
    pub fn kind(self) -> MotionKind {
        match self {
            Self::Combat(CombatMove::Taunt | CombatMove::Victory) | Self::Taunt(_) => {
                MotionKind::Taunt
            }
            Self::Combat(combat_move) => MotionKind::of_group(combat_move.group()),
            Self::Weapon(weapon_move) => weapon_move.kind(),
            Self::Gait(_) => MotionKind::Locomotion,
            Self::Dance(_) => MotionKind::Dance,
            Self::Spell(_) => MotionKind::Spell,
            Self::Idle | Self::PainedIdle => MotionKind::Stance,
        }
    }

    /// The catalog move whose machine rules it plays by; `None` for a stance or a gait, which
    /// the machine travels by and does not play as an action.
    pub fn plays_as(self) -> Option<CombatMove> {
        match self {
            Self::Combat(combat_move) => Some(combat_move),
            Self::Weapon(weapon_move) => weapon_move.plays_as(),
            // A dance takes the whole body, as the catalog's one whole-body utility move
            // does; a taunt and a cast keep walking legs.
            Self::Dance(_) => Some(CombatMove::PickUp),
            Self::Taunt(_) => Some(CombatMove::Taunt),
            Self::Spell(_) => Some(CombatMove::SpellBolt),
            Self::Gait(_) | Self::Idle | Self::PainedIdle => None,
        }
    }
}

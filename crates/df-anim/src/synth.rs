//! The parametric motion synthesizer: full standard-skeleton pose streams and exportable
//! [`StandardClip`]s made on the fly from a compact [`SynthRequest`] (an [`AnimKind`] plus
//! weapon, handedness, posture, tempo, weight, fatigue and a seed), deterministic for equal
//! requests.
//!
//! Every motion is written as a run of body parameters (hip drop and turn, spine and head
//! angles, each arm's and leg's joint angles; see `synth/params.rs`): looping motions as
//! periodic functions of their phase, so their seams are C1, and one-shot actions as keyed
//! poses joined by a clamped cardinal spline. The pose builder clamps knees and elbows to
//! forward folds within 148 degrees and collarbones within 10 degrees, and lowers the hips by
//! the legs' own reach, so every synthesized pose keeps the feet near the ground and passes
//! [`df_rig::enforce_humanoid_limits`] unchanged. Motions are written right-handed and mirrored
//! for a left-handed figure.
mod motions;
mod params;
mod procedural_gait;

pub use procedural_gait::{
    GaitCycle, GaitFootstep, PaceCue, PaceLevel, PacePlan, ProceduralGait, ProceduralGaitFrame,
    ProceduralGaitSpec,
};

pub(crate) use motions::{protective_pose, writhe_pose};

use df_rig::{StandardBone, StandardClip, StandardPose, Vec3, WeaponClass};

use crate::clip_io::clip_from_poses;
use crate::error::AnimError;
use crate::foot_placement::FootPhases;
use crate::retime::WeightClass;

/// The default frame rate of synthesized clips.
pub const SYNTH_DEFAULT_FPS: f32 = 30.0;

/// Which hand holds the main weapon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Handedness {
    #[default]
    Right,
    Left,
}

/// How low the body is carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Posture {
    #[default]
    Standing,
    Crouched,
    Sneaking,
    Prone,
}

/// A looping gait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocomotionStyle {
    Walk,
    Jog,
    Sprint,
    Sneak,
    HeavyStride,
    WoundedLimp,
    CrouchWalk,
}

/// A weapon attack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackStyle {
    HorizontalSlash,
    OverheadCleave,
    LungingThrust,
    DualFlurry,
    ShieldBash,
    BowDrawLoose,
    CrossbowAimFire,
    ThrowWeapon,
    /// A wide swing with both hands on the weapon, whatever the weapon.
    TwoHandedSwing,
    /// A jab with the off hand, then a cross with the main hand.
    UnarmedStrike,
    /// A front kick with the rear leg.
    Kick,
    /// A lunge with both arms to seize a foe.
    Grapple,
    /// A push with both hands.
    Shove,
    /// A quick cut with a short wind-up, for a foe leaving reach.
    OpportunityStrike,
}

/// A spell's casting motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpellStyle {
    ArcaneBolt,
    DivineSmite,
    ChannelAura,
    HealHands,
    BardInspire,
    /// A step in and a palm laid on the target.
    TouchSpell,
    /// Both hands swept across a cone ahead.
    ConeSweep,
    /// A snapped warding gesture with the off hand, as a reaction.
    CounterGesture,
}

/// A defensive move or a reaction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DefenseStyle {
    Parry,
    ShieldBlock,
    SidestepDodge,
    /// A flinch away from a hit pushing the body along `dir_xz` (the figure's x and z).
    DirectionalFlinch {
        dir_xz: [f32; 2],
    },
    /// A fall forward onto the face (it ends lying face down).
    Collapse,
    /// Up from lying face down, to the guard.
    GetUpFromProne,
    VictoryCelebrate,
    /// A two-handed weapon raised across the body to catch a blow.
    TwoHandParry,
    /// A quick drop under a blow.
    Duck,
    /// A step back out of reach and a return to the guard (the caller moves the figure).
    Backstep,
    /// A tumble over the shoulders back onto the feet.
    RollDodge,
    /// Feet set wide and the body lowered behind the forearms.
    Brace,
    /// A heavy blow pushing the body along `dir_xz`: it reels, catches itself on a step and
    /// recovers.
    HeavyStagger {
        dir_xz: [f32; 2],
    },
    /// A fall backwards onto the back (it ends lying face up).
    Knockdown,
    /// Up from lying face up, to the guard.
    GetUpFromBack,
}

/// A state the body stays in (looping).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionStyle {
    /// A spell held: the off hand raised and steady, the body still.
    ConcentrationHold,
    /// The Dodge action's stance: low, light on the feet, guard up, weight shifting.
    DodgeGuard,
    /// Lying face down, breathing.
    ProneHold,
    /// Lying face up, breathing.
    SupineHold,
    /// Crawling face down on elbows and knees.
    ProneCrawl,
    /// Dazed: swaying on the feet, head lolling, arms slack.
    StunnedSway,
    /// Frightened: shrunk back behind raised arms, trembling.
    Cower,
    /// Held fast: arms pinned to the sides, straining against it.
    RestrainedStruggle,
}

/// Something done with the hands or the voice that is neither a strike nor a spell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtilityStyle {
    /// Down on one knee to tend a fallen creature, and up again.
    Stabilize,
    /// A flask taken from the belt and drunk.
    DrinkPotion,
    /// A crouch to take something from the ground.
    PickUp,
    /// A reach to a handle and a pull.
    Interact,
    /// A pointed warning to an ally (the Help action).
    HelpPoint,
    /// A slow look around.
    Search,
    /// A battle cry: chest out, arms wide.
    Taunt,
}

/// What to synthesize.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnimKind {
    /// A weapon-aware calm guard: breathing, a weight shift and a slow head scan (looping).
    IdleGuard,
    Locomotion(LocomotionStyle),
    /// A held posture, made to merge as a layer with any locomotion or action (looping).
    PostureBias(Posture),
    Attack(AttackStyle),
    SpellCast(SpellStyle),
    DefenseAndReaction(DefenseStyle),
    /// A held state (looping).
    Condition(ConditionStyle),
    Utility(UtilityStyle),
    /// The head, neck and a little of the upper chest turned toward `target_dir_local` (the
    /// figure's frame), as a layer (looping).
    LookAt {
        target_dir_local: Vec3,
    },
}

/// A synthesis request (see the module).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthRequest {
    pub kind: AnimKind,
    pub weapon: WeaponClass,
    pub handedness: Handedness,
    /// Biases the idle guard and locomotion (a prone body does not walk: its locomotion keeps
    /// the gait's own posture).
    pub posture: Posture,
    /// Speed multiplier, clamped to `0.5..=1.6`.
    pub tempo: f32,
    pub weight: WeightClass,
    /// Tiredness, `0..=1`: lower arms, a heavier lean and slower cycles.
    pub fatigue: f32,
    pub seed: u64,
    pub fps: f32,
}

impl SynthRequest {
    /// `kind` with a one-handed blade, right-handed, standing, normal tempo, medium weight,
    /// fresh, seed 0, at [`SYNTH_DEFAULT_FPS`].
    pub fn new(kind: AnimKind) -> Self {
        Self {
            kind,
            weapon: WeaponClass::OneHandedBlade,
            handedness: Handedness::Right,
            posture: Posture::Standing,
            tempo: 1.0,
            weight: WeightClass::Medium,
            fatigue: 0.0,
            seed: 0,
            fps: SYNTH_DEFAULT_FPS,
        }
    }
}

/// A synthesized clip and what callers need to play it.
#[derive(Debug, Clone, PartialEq)]
pub struct SynthClip {
    pub clip: StandardClip,
    /// Whether the clip loops (its last frame is its first).
    pub looping: bool,
    /// Each frame's foot phases (locomotion and idle; empty for actions).
    pub foot_phases: Vec<FootPhases>,
    /// When the strike, loose or release lands, in seconds (actions only).
    pub impact_s: Option<f32>,
}

/// The pose of `request` at `time_s` (wrapped for looping kinds, held at the ends otherwise).
pub fn synth_pose(request: &SynthRequest, time_s: f32) -> StandardPose {
    let motion = motions::Motion::for_request(request);
    let duration_s = motion.duration_s();
    let share = if motion.looping() {
        (time_s / duration_s).rem_euclid(1.0)
    } else {
        (time_s / duration_s).clamp(0.0, 1.0)
    };
    finish(request, motion.pose_at(share))
}

/// The whole clip of `request`.
pub fn synthesize(request: &SynthRequest) -> Result<SynthClip, AnimError> {
    let motion = motions::Motion::for_request(request);
    let fps = if request.fps.is_finite() && request.fps >= 1.0 {
        request.fps.min(240.0)
    } else {
        SYNTH_DEFAULT_FPS
    };
    let duration_s = motion.duration_s();
    let count = (duration_s * fps).round().max(1.0) as usize;
    let shares: Vec<f32> = (0..=count)
        .map(|frame| frame as f32 / count as f32)
        .collect();
    let poses: Vec<StandardPose> = shares
        .iter()
        .map(|share| finish(request, motion.pose_at(*share)))
        .collect();
    let foot_phases = shares
        .iter()
        .filter_map(|share| motion.foot_phases(*share))
        .collect();
    // The clip spans `count` frames of `frame_s`; stretch the frame time so it lasts exactly
    // the motion's duration and a loop's last frame is its first.
    let clip = clip_from_poses(
        motion.id(),
        duration_s / count as f32,
        &poses,
        motion.planted_speed(),
    )?;
    Ok(SynthClip {
        clip,
        looping: motion.looping(),
        foot_phases,
        impact_s: motion.impact_share().map(|share| share * duration_s),
    })
}

/// Mirrors the pose for a left-handed figure.
fn finish(request: &SynthRequest, pose: StandardPose) -> StandardPose {
    match request.handedness {
        Handedness::Right => pose,
        Handedness::Left => mirror(&pose),
    }
}

/// `pose` reflected across the figure's midline: left and right bones swapped, each turn
/// mirrored (pitch kept, yaw and roll reversed) and the hips' sideways travel reversed.
pub(crate) fn mirror(pose: &StandardPose) -> StandardPose {
    let mut out = StandardPose::REST;
    for bone in StandardBone::ALL {
        let turn = pose.rotation(bone);
        let mirrored = df_rig::Quat {
            x: turn.x,
            y: -turn.y,
            z: -turn.z,
            w: turn.w,
        };
        out.set_rotation(opposite(bone), mirrored);
    }
    let travel = pose.hips_travel();
    out.set_hips_travel(Vec3::new(-travel.x, travel.y, travel.z));
    out
}

fn opposite(bone: StandardBone) -> StandardBone {
    use StandardBone as B;
    match bone {
        B::LeftShoulder => B::RightShoulder,
        B::LeftUpperArm => B::RightUpperArm,
        B::LeftLowerArm => B::RightLowerArm,
        B::LeftHand => B::RightHand,
        B::RightShoulder => B::LeftShoulder,
        B::RightUpperArm => B::LeftUpperArm,
        B::RightLowerArm => B::LeftLowerArm,
        B::RightHand => B::LeftHand,
        B::LeftUpperLeg => B::RightUpperLeg,
        B::LeftLowerLeg => B::RightLowerLeg,
        B::LeftFoot => B::RightFoot,
        B::LeftToes => B::RightToes,
        B::RightUpperLeg => B::LeftUpperLeg,
        B::RightLowerLeg => B::LeftLowerLeg,
        B::RightFoot => B::LeftFoot,
        B::RightToes => B::LeftToes,
        other => other,
    }
}

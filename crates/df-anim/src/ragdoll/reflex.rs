//! Protective reflexes for an active ragdoll, after NaturalMotion's Euphoria: the body stays
//! fully physical, and muscles (joint motors) drive it toward protective poses chosen from what
//! it senses. Struck, it holds its shape with muscle tone for a reaction time, then covers its
//! head while it is thrown; a moment before it lands it throws its arms out toward the ground it
//! is falling to, tucking its chin when it falls backwards; once down it covers up for the way
//! it lies (a fetal ball on its side, knees half up and forearms over its face on its back,
//! legs long and hands over its head face down), and tires as it lies there. Each new action
//! blends in from the body's current shape, and the muscles tense over a moment rather than
//! snapping on. A backend senses its bodies into a [`BodySense`] each fixed step and applies
//! the [`MusclePull`] that comes back (none while the muscles are slack).
use df_rig::{Quat, StandardPose, Vec3};

use super::{RAGDOLL_BODY_COUNT, RagdollBody};
use crate::body::BodyProportions;
use crate::rotation::smoothstep;
use crate::synth::{protective_pose, writhe_pose};

/// Which protective reflexes a ragdoll's muscles play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RagdollReflex {
    /// No muscles: the body goes where it is thrown (knocked out).
    #[default]
    Off,
    /// The full sequence: stunned, guard, brace while falling, then `once_down` on the ground.
    Defend { once_down: DownReaction },
    /// Cover the head throughout.
    Guard,
    /// Reach toward the ground throughout.
    Brace,
    /// Curl up throughout.
    Curl,
}

/// What a defending body does once it is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DownReaction {
    /// Cover up for the way it lies (see [`ReflexAction::Curl`]).
    #[default]
    CoverUp,
    /// Writhe in pain: arms clutch the belly and cover the head by turns, legs draw up and push
    /// out, the head rolls and the back arches, each on its own uneven rhythm.
    Writhe,
    /// Black out: the muscles let go over half a second and the body slumps.
    BlackOut,
}

/// What a ragdoll's muscles are doing now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReflexAction {
    /// No reflexes run.
    Limp,
    /// The reaction time after the blow: muscle tone holds the body's shape, nothing more.
    Stunned,
    /// Forearms up before the face, chin tucked, knees soft.
    Guard,
    /// Arms thrown toward the ground it falls to.
    Brace,
    /// Down: covering up for the way it lies (see [`ProtectivePose`]).
    Curl,
    /// Down and writhing in pain.
    Writhe,
    /// Down and out cold: the muscles let go.
    BlackedOut,
}

/// The poses the muscles reach for. A down body's curl depends on how it lies: a fetal ball on
/// its side, knees half up on its back, legs long with its hands over its head face down
/// (drawing the knees in face down would only prop it up into a kneel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProtectivePose {
    /// Every joint at ease, as an unconscious body's tissue holds it.
    Relaxed,
    Guard,
    Brace,
    CurlSide,
    CurlBack,
    CurlFront,
}

impl ReflexAction {
    /// The action's name in requests and reports.
    pub fn label(self) -> &'static str {
        match self {
            Self::Limp => "limp",
            Self::Stunned => "stunned",
            Self::Guard => "guard",
            Self::Brace => "brace",
            Self::Curl => "curl",
            Self::Writhe => "writhe",
            Self::BlackedOut => "out",
        }
    }
}

/// How long the muscles take to answer a blow (a startle reflex).
const REACTION_S: f32 = 0.06;
/// How long a new action takes to blend in from the body's current shape.
const BLEND_S: f32 = 0.12;
/// How long the muscles take to tense fully once they answer.
const TENSE_S: f32 = 0.08;
/// The share of full strength the stunned body's tone holds its shape with, so it is thrown
/// as a body rather than folding like a cloth.
const STUN_TONE: f32 = 0.4;
/// How long before it would reach the ground a falling body throws its arms out.
const BRACE_LEAD_S: f32 = 0.45;
/// The chest height, in standing hip heights, under which a falling body braces whatever its
/// speed.
const BRACE_CHEST_SHARE: f32 = 1.0;
/// How long a curled body holds full strength before it starts to tire.
const CURL_FRESH_S: f32 = 2.5;
/// How long it takes to tire, and the strength it keeps.
const CURL_TIRE_S: f32 = 2.0;
const CURL_TIRED_SHARE: f32 = 0.45;
/// The chest tilt from upright, and the chest's drop speed in standing hip heights a second,
/// past which the body counts as falling.
const FALL_TILT_RAD: f32 = 0.6;
const FALL_DROP_PER_S: f32 = 1.3;
/// The chest's height above the ground, in standing hip heights, under which the body is down.
const DOWN_CHEST_SHARE: f32 = 0.42;
/// How far the chest must face up or down (the cosine from level) to lie fully on the back or
/// front; between that and level the curl blends toward the fetal ball on the side.
const LYING_FLAT_SHARE: f32 = 0.75;
/// How long a body that blacks out takes to let go, and the share of full strength it lets go
/// from.
const BLACK_OUT_S: f32 = 0.5;
const BLACK_OUT_TONE: f32 = 0.6;
/// A writhing body's strength (loose enough for the ground to push it about), and how far it
/// weakens over `WRITHE_TIRE_S`.
const WRITHE_STRENGTH: f32 = 0.75;
const WRITHE_TIRE_S: f32 = 10.0;
const WRITHE_TIRED_SHARE: f32 = 0.6;
/// Horizontal chest speed (m/s at a 0.95 m hip height) above which it sets the fall's heading.
const HEADING_SPEED: f32 = 0.4;

/// What the body senses in one step.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BodySense {
    /// Each body's bone's standard world turn.
    pub frames: [Quat; RAGDOLL_BODY_COUNT],
    pub chest_velocity: Vec3,
    /// The chest point's height above the ground under it, in metres.
    pub chest_height_m: f32,
}

/// The muscles' pull this step: each joint toward its goal (the child body's turn relative to
/// its parent's) with a torque of `stiffness_nm` newton metres a radian, damped by
/// `damping_nms` newton metre seconds a radian.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MusclePull {
    pub goals: [Quat; RAGDOLL_BODY_COUNT],
    pub stiffness_nm: [f32; RAGDOLL_BODY_COUNT],
    pub damping_nms: [f32; RAGDOLL_BODY_COUNT],
}

/// Each muscle's full stiffness and damping at a 0.95 m hip height: sized to the limb chain it
/// moves (the spine carries the chest, head and arms; the hip the whole leg), and damped near
/// critically for that chain's inertia.
fn muscle_gains(body: RagdollBody) -> (f32, f32) {
    match body {
        RagdollBody::Hips => (0.0, 0.0),
        RagdollBody::Spine => (900.0, 110.0),
        RagdollBody::Chest => (700.0, 80.0),
        RagdollBody::Head => (120.0, 6.0),
        RagdollBody::LeftUpperArm | RagdollBody::RightUpperArm => (260.0, 18.0),
        RagdollBody::LeftLowerArm | RagdollBody::RightLowerArm => (110.0, 5.0),
        RagdollBody::LeftHand | RagdollBody::RightHand => (10.0, 0.5),
        RagdollBody::LeftUpperLeg | RagdollBody::RightUpperLeg => (700.0, 70.0),
        RagdollBody::LeftLowerLeg | RagdollBody::RightLowerLeg => (300.0, 20.0),
        RagdollBody::LeftFoot | RagdollBody::RightFoot => (30.0, 1.0),
    }
}

/// The share of full muscle stiffness, and of its damping, that an unconscious body's tissue
/// keeps: enough that a limp body slumps and settles like a person rather than folding every
/// joint to its stop.
const TISSUE_SHARE: f32 = 0.012;
const TISSUE_DAMPING_SHARE: f32 = 0.35;

/// The passive tone of a figure of standing world hip height `hip_height_m`: a faint pull of
/// every joint toward a relaxed body's.
pub(crate) fn tissue_tone(hip_height_m: f32) -> MusclePull {
    let size = (hip_height_m.max(0.05) / 0.95).powi(2);
    let gains = RagdollBody::ALL.map(muscle_gains);
    MusclePull {
        goals: relative_turns(&protective_pose(ProtectivePose::Relaxed)),
        stiffness_nm: gains.map(|(stiffness, _)| stiffness * TISSUE_SHARE * size),
        damping_nms: gains.map(|(_, damping)| damping * TISSUE_DAMPING_SHARE * size),
    }
}

/// Each joint's relative turn in standard pose `pose`.
fn relative_turns(pose: &StandardPose) -> [Quat; RAGDOLL_BODY_COUNT] {
    let world = BodyProportions::world_turns(pose);
    RagdollBody::ALL.map(|body| match body.parent() {
        Some(parent) => {
            (world[parent.bone().index()].inverse() * world[body.bone().index()]).normalized()
        }
        None => Quat::IDENTITY,
    })
}

/// Each joint's relative turn in body frames `frames`.
fn current_turns(frames: &[Quat; RAGDOLL_BODY_COUNT]) -> [Quat; RAGDOLL_BODY_COUNT] {
    RagdollBody::ALL.map(|body| match body.parent() {
        Some(parent) => (frames[parent.index()].inverse() * frames[body.index()]).normalized(),
        None => Quat::IDENTITY,
    })
}

/// The reflex sequencer (see the module).
#[derive(Debug, Clone)]
pub(crate) struct ReflexController {
    reflex: RagdollReflex,
    /// The figure's standing hip height in the world, in metres.
    hip_height_m: f32,
    elapsed_s: f32,
    action: ReflexAction,
    action_since_s: f32,
    /// Each joint's turn when the current action began, which the action blends from.
    blend_from: [Quat; RAGDOLL_BODY_COUNT],
    /// Each joint's turn at the blow, which the stunned body's tone holds.
    struck_shape: Option<[Quat; RAGDOLL_BODY_COUNT]>,
    guard: [Quat; RAGDOLL_BODY_COUNT],
    brace: [Quat; RAGDOLL_BODY_COUNT],
    curl_side: [Quat; RAGDOLL_BODY_COUNT],
    curl_back: [Quat; RAGDOLL_BODY_COUNT],
    curl_front: [Quat; RAGDOLL_BODY_COUNT],
    /// The fall's last horizontal heading, kept while the body is too slow to show one.
    heading: Vec3,
}

impl ReflexController {
    /// A controller playing `reflex` for a figure of standing world hip height `hip_height_m`;
    /// `None` when `reflex` is off.
    pub(crate) fn new(reflex: RagdollReflex, hip_height_m: f32) -> Option<Self> {
        if reflex == RagdollReflex::Off {
            return None;
        }
        Some(Self {
            reflex,
            hip_height_m: hip_height_m.max(0.05),
            elapsed_s: 0.0,
            action: ReflexAction::Stunned,
            action_since_s: 0.0,
            blend_from: [Quat::IDENTITY; RAGDOLL_BODY_COUNT],
            struck_shape: None,
            guard: relative_turns(&protective_pose(ProtectivePose::Guard)),
            brace: relative_turns(&protective_pose(ProtectivePose::Brace)),
            curl_side: relative_turns(&protective_pose(ProtectivePose::CurlSide)),
            curl_back: relative_turns(&protective_pose(ProtectivePose::CurlBack)),
            curl_front: relative_turns(&protective_pose(ProtectivePose::CurlFront)),
            heading: Vec3::ZERO,
        })
    }

    pub(crate) fn action(&self) -> ReflexAction {
        self.action
    }

    /// Advances `dt_s` with the body sensing `sense`, and returns the muscles' pull (`None`
    /// while they are slack).
    pub(crate) fn update(&mut self, sense: &BodySense, dt_s: f32) -> Option<MusclePull> {
        self.elapsed_s += dt_s;
        let struck = *self
            .struck_shape
            .get_or_insert_with(|| current_turns(&sense.frames));
        let chest_up = sense.frames[RagdollBody::Chest.index()].rotate(Vec3::UP);
        self.track_heading(sense, chest_up);
        let next = self.choose(sense, chest_up);
        if next != self.action {
            self.action = next;
            self.action_since_s = self.elapsed_s;
            self.blend_from = current_turns(&sense.frames);
        }
        self.command(sense, chest_up, &struck)
    }

    /// The horizontal way the body is falling: the chest's motion, or its lean when slow.
    fn track_heading(&mut self, sense: &BodySense, chest_up: Vec3) {
        let level = |value: Vec3| Vec3::new(value.x, 0.0, value.z);
        let moving = level(sense.chest_velocity);
        let lean = level(chest_up);
        let speed_floor = HEADING_SPEED * self.hip_height_m / 0.95;
        let heading = if moving.length() > speed_floor {
            moving.normalized()
        } else {
            lean.normalized().filter(|_| lean.length() > 0.2)
        };
        if let Some(heading) = heading {
            self.heading = heading;
        }
    }

    fn choose(&self, sense: &BodySense, chest_up: Vec3) -> ReflexAction {
        if self.elapsed_s < REACTION_S {
            return ReflexAction::Stunned;
        }
        let height = sense.chest_height_m;
        let down = height < DOWN_CHEST_SHARE * self.hip_height_m;
        let falling = chest_up.dot(Vec3::UP) < FALL_TILT_RAD.cos()
            || sense.chest_velocity.y < -FALL_DROP_PER_S * self.hip_height_m;
        // Arms go out when the ground is about to arrive, not as soon as the body tips.
        let landing = falling
            && (height < BRACE_CHEST_SHARE * self.hip_height_m
                || height < BRACE_LEAD_S * (-sense.chest_velocity.y).max(0.0));
        match self.reflex {
            RagdollReflex::Off => ReflexAction::Limp,
            RagdollReflex::Guard => ReflexAction::Guard,
            RagdollReflex::Brace => ReflexAction::Brace,
            RagdollReflex::Curl => ReflexAction::Curl,
            // Each step of the sequence only moves forward: a body that has gone down stays
            // down, and one about to land keeps bracing until it is down.
            RagdollReflex::Defend { once_down } => match self.action {
                lying @ (ReflexAction::Curl | ReflexAction::Writhe | ReflexAction::BlackedOut) => {
                    lying
                }
                _ if down => match once_down {
                    DownReaction::CoverUp => ReflexAction::Curl,
                    DownReaction::Writhe => ReflexAction::Writhe,
                    DownReaction::BlackOut => ReflexAction::BlackedOut,
                },
                ReflexAction::Brace => ReflexAction::Brace,
                _ if landing => ReflexAction::Brace,
                _ => ReflexAction::Guard,
            },
        }
    }

    fn command(
        &self,
        sense: &BodySense,
        chest_up: Vec3,
        struck: &[Quat; RAGDOLL_BODY_COUNT],
    ) -> Option<MusclePull> {
        let in_action_s = self.elapsed_s - self.action_since_s;
        let mut goals = match self.action {
            ReflexAction::Limp => return None,
            ReflexAction::Stunned => *struck,
            ReflexAction::Guard => self.guard,
            ReflexAction::Brace => self.brace_goals(sense, chest_up),
            ReflexAction::Curl => self.curl_goals(sense),
            ReflexAction::Writhe => {
                relative_turns(&writhe_pose(in_action_s, self.face_down_share(sense)))
            }
            // Holding the shape it landed in while the tone drains away.
            ReflexAction::BlackedOut if in_action_s < BLACK_OUT_S => self.blend_from,
            ReflexAction::BlackedOut => return None,
        };
        let blend = smoothstep((in_action_s / BLEND_S).min(1.0));
        for (goal, from) in goals.iter_mut().zip(self.blend_from) {
            *goal = from.slerp(*goal, blend).normalized();
        }
        let tense = STUN_TONE
            + (1.0 - STUN_TONE)
                * smoothstep(((self.elapsed_s - REACTION_S) / TENSE_S).clamp(0.0, 1.0));
        let tired = match self.action {
            ReflexAction::Curl => {
                let tiring = ((in_action_s - CURL_FRESH_S) / CURL_TIRE_S).clamp(0.0, 1.0);
                1.0 - (1.0 - CURL_TIRED_SHARE) * smoothstep(tiring)
            }
            ReflexAction::Writhe => {
                let tiring = (in_action_s / WRITHE_TIRE_S).clamp(0.0, 1.0);
                WRITHE_STRENGTH * (1.0 - (1.0 - WRITHE_TIRED_SHARE) * smoothstep(tiring))
            }
            ReflexAction::BlackedOut => {
                BLACK_OUT_TONE * (1.0 - smoothstep((in_action_s / BLACK_OUT_S).min(1.0)))
            }
            _ => 1.0,
        };
        // Torque grows with the chain's inertia, which grows as the square of its size.
        let size = self.hip_height_m / 0.95;
        let strength = tense * tired * size * size;
        let gains = RagdollBody::ALL.map(muscle_gains);
        Some(MusclePull {
            goals,
            stiffness_nm: gains.map(|(stiffness, _)| stiffness * strength),
            damping_nms: gains.map(|(_, damping)| damping * strength.max(0.3)),
        })
    }

    /// How fully the body lies face down, from 0 (on its side or back) to 1.
    fn face_down_share(&self, sense: &BodySense) -> f32 {
        let chest = sense.frames[RagdollBody::Chest.index()];
        let facing_up = chest.rotate(Vec3::new(0.0, 0.0, 1.0)).dot(Vec3::UP);
        smoothstep((-facing_up / LYING_FLAT_SHARE).clamp(0.0, 1.0))
    }

    /// The curl for the way the body lies, blended by how far its chest faces up or down.
    fn curl_goals(&self, sense: &BodySense) -> [Quat; RAGDOLL_BODY_COUNT] {
        let chest = sense.frames[RagdollBody::Chest.index()];
        let facing_up = chest.rotate(Vec3::new(0.0, 0.0, 1.0)).dot(Vec3::UP);
        let (lying, share) = if facing_up < 0.0 {
            (&self.curl_front, -facing_up)
        } else {
            (&self.curl_back, facing_up)
        };
        let share = smoothstep((share / LYING_FLAT_SHARE).min(1.0));
        std::array::from_fn(|index| {
            self.curl_side[index]
                .slerp(lying[index], share)
                .normalized()
        })
    }

    /// The brace pose with each upper arm aimed down and ahead along the fall, a little out to
    /// its side, and the chin tucked when falling backwards.
    fn brace_goals(&self, sense: &BodySense, chest_up: Vec3) -> [Quat; RAGDOLL_BODY_COUNT] {
        let mut goals = self.brace;
        let chest = sense.frames[RagdollBody::Chest.index()];
        let front = chest.rotate(Vec3::new(0.0, 0.0, 1.0));
        let backwards = self.heading.dot(front) < -0.3;
        if backwards {
            goals[RagdollBody::Head.index()] = self.guard[RagdollBody::Head.index()];
        }
        let ahead = if self.heading.length() > 0.5 {
            self.heading
        } else {
            front
        };
        for (arm, side) in [
            (RagdollBody::LeftUpperArm, 1.0),
            (RagdollBody::RightUpperArm, -1.0),
        ] {
            let out = chest.rotate(Vec3::new(side, 0.0, 0.0));
            let Some(reach) =
                (ahead * 0.75 - Vec3::UP * 0.6 + out * 0.3 - chest_up * 0.1).normalized()
            else {
                continue;
            };
            let frame = sense.frames[arm.index()];
            let along = frame.rotate(arm.bone().rest_direction());
            let aimed = (Quat::from_to(along, reach) * frame).normalized();
            goals[arm.index()] = (chest.inverse() * aimed).normalized();
        }
        goals
    }
}

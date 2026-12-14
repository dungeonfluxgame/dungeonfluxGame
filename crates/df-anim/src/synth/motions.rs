//! The synthesizer's motions: the weapon-aware guard, the idle loop, the gaits, held postures
//! and head tracking, and the keyed one-shot actions, each as body parameters over its phase.
use std::f32::consts::{PI, TAU};

use df_rig::{Quat, StandardBone, StandardPose, WeaponClass};

use super::params::{
    Arm, FOOT_FLATTEN, HEAD_PITCH, HEAD_ROLL, HEAD_YAW, HIPS_DROP, HIPS_FORWARD, HIPS_PITCH,
    HIPS_ROLL, HIPS_SIDE, HIPS_YAW, Leg, Params, SIDES, SPINE_PITCH, SPINE_ROLL, SPINE_YAW, Side,
    keyed,
};
use super::{
    AnimKind, AttackStyle, ConditionStyle, DefenseStyle, LocomotionStyle, Posture, SpellStyle,
    SynthRequest, UtilityStyle,
};
use crate::body::BodyProportions;
use crate::foot_placement::{FootPhase, FootPhases};
use crate::ragdoll::ProtectivePose;
use crate::retime::WeightClass;
use crate::rotation::smoothstep;

const L: Side = Side::Left;
const R: Side = Side::Right;

/// A motion ready to sample (see the module).
pub(super) struct Motion {
    id: &'static str,
    duration_s: f32,
    looping: bool,
    shape: Shape,
    impact_share: Option<f32>,
    planted_speed: Option<f32>,
}

enum Shape {
    Idle(Idle),
    Gait(Gait),
    Keys(Vec<(f32, Params)>),
    Held(Params),
}

impl Motion {
    pub(super) fn for_request(request: &SynthRequest) -> Self {
        let tempo = if request.tempo.is_finite() {
            request.tempo.clamp(0.5, 1.6)
        } else {
            1.0
        };
        let fatigue = if request.fatigue.is_finite() {
            request.fatigue.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut jitter = Jitter::new(request.seed);
        let guard = guard(request.weapon, request.weight);
        match request.kind {
            AnimKind::IdleGuard => {
                let base = guard.plus(&posture_delta(request.posture));
                Self::looped(
                    "synth.idle_guard",
                    (4.0 / tempo) * (1.0 + 0.3 * fatigue),
                    Shape::Idle(Idle::new(base, fatigue, &mut jitter)),
                )
            }
            AnimKind::Locomotion(style) => {
                let gait = Gait::new(style, request, fatigue, &mut jitter);
                let duration_s = gait.cycle_s / tempo;
                let planted = gait.planted_speed(duration_s);
                Self {
                    planted_speed: Some(planted),
                    ..Self::looped(gait_id(style), duration_s, Shape::Gait(gait))
                }
            }
            AnimKind::PostureBias(posture) => Self::looped(
                "synth.posture_bias",
                1.0,
                Shape::Held(relaxed().plus(&posture_delta(posture))),
            ),
            AnimKind::LookAt { target_dir_local } => {
                let mut held = relaxed();
                let horizontal = target_dir_local.x.hypot(target_dir_local.z);
                let yaw = target_dir_local.x.atan2(target_dir_local.z).to_degrees();
                let pitch = (-target_dir_local.y).atan2(horizontal).to_degrees();
                let (yaw, pitch) = if target_dir_local.length() > 1e-6 {
                    (yaw.clamp(-80.0, 80.0), pitch.clamp(-40.0, 40.0))
                } else {
                    (0.0, 0.0)
                };
                held.set(HEAD_YAW, yaw * 0.8);
                held.set(HEAD_PITCH, pitch);
                held.set(SPINE_YAW, yaw * 0.2);
                Self::looped("synth.look_at", 1.0, Shape::Held(held))
            }
            AnimKind::Attack(style) => {
                let (keys, impact, seconds) = attack(style, request.weapon, &guard);
                Self::action(
                    attack_id(style),
                    keys,
                    impact,
                    seconds,
                    request.weight,
                    tempo,
                )
            }
            AnimKind::SpellCast(style) => {
                let (keys, impact, seconds) = spell(style, &guard);
                Self::action(
                    spell_id(style),
                    keys,
                    impact,
                    seconds,
                    request.weight,
                    tempo,
                )
            }
            AnimKind::DefenseAndReaction(style) => {
                let (keys, impact, seconds) = defense(style, &guard);
                Self::action(
                    defense_id(style),
                    keys,
                    impact,
                    seconds,
                    request.weight,
                    tempo,
                )
            }
            AnimKind::Condition(style) => {
                let (keys, seconds) = condition(style, &guard);
                Self {
                    planted_speed: (style == ConditionStyle::ProneCrawl)
                        .then_some(PRONE_CRAWL_HIP_HEIGHTS_PER_S * tempo),
                    ..Self::looped(
                        condition_id(style),
                        (seconds / tempo) * (1.0 + 0.3 * fatigue),
                        Shape::Keys(keys),
                    )
                }
            }
            AnimKind::Utility(style) => {
                let (keys, impact, seconds) = utility(style, &guard);
                Self::action(
                    utility_id(style),
                    keys,
                    impact,
                    seconds,
                    request.weight,
                    tempo,
                )
            }
        }
    }

    fn looped(id: &'static str, duration_s: f32, shape: Shape) -> Self {
        Self {
            id,
            duration_s,
            looping: true,
            shape,
            impact_share: None,
            planted_speed: None,
        }
    }

    fn action(
        id: &'static str,
        keys: Vec<(f32, Params)>,
        impact_share: f32,
        seconds: f32,
        weight: WeightClass,
        tempo: f32,
    ) -> Self {
        let heft = match weight {
            WeightClass::Light => 0.85,
            WeightClass::Medium => 1.0,
            WeightClass::Heavy => 1.25,
        };
        Self {
            id,
            duration_s: seconds * heft / tempo,
            looping: false,
            shape: Shape::Keys(keys),
            impact_share: Some(impact_share),
            planted_speed: None,
        }
    }

    pub(super) fn id(&self) -> &'static str {
        self.id
    }

    pub(super) fn duration_s(&self) -> f32 {
        self.duration_s
    }

    pub(super) fn looping(&self) -> bool {
        self.looping
    }

    pub(super) fn impact_share(&self) -> Option<f32> {
        self.impact_share
    }

    pub(super) fn planted_speed(&self) -> Option<f32> {
        self.planted_speed
    }

    fn params_at(&self, share: f32) -> Params {
        match &self.shape {
            Shape::Idle(idle) => idle.at(share),
            Shape::Gait(gait) => gait.at(share),
            Shape::Keys(keys) => keyed(keys, share),
            Shape::Held(params) => *params,
        }
    }

    pub(super) fn pose_at(&self, share: f32) -> StandardPose {
        let params = self.params_at(share);
        let mut pose = params.build();
        self.steady_grip(share, &params, &mut pose);
        pose
    }

    /// Steadies the off arm of a two-handed grip in `pose` (the motion at `share`): its turns
    /// are averaged over the moments around, so an arm that follows a fast main hand over the
    /// weapon's length takes a few frames over what the grip alone would ask of one.
    /// Correct the wrist spacing after filtering the turns.
    fn steady_grip(&self, share: f32, params: &Params, pose: &mut StandardPose) {
        // The furthest moment around, as a share of the motion: as far as the grip holds the
        // arm, and none at a motion's own ends, which stay exactly as keyed.
        let most = params.grip() * GRIP_STEADY_S / self.duration_s.max(1e-3);
        let reach = if self.looping {
            most
        } else {
            most.min(share).min(1.0 - share)
        };
        if reach <= 0.0 {
            return;
        }
        let around = [(-1.0, 1.0), (-0.5, 4.0), (0.5, 4.0), (1.0, 1.0)].map(|(offset, weight)| {
            let at = share + offset * reach;
            let at = if self.looping { at.rem_euclid(1.0) } else { at };
            (weight, self.params_at(at).build())
        });
        for bone in [StandardBone::LeftUpperArm, StandardBone::LeftLowerArm] {
            let own = pose.rotation(bone);
            let mut sum = own.to_array().map(|part| part * 6.0);
            for (weight, other) in &around {
                let turn = other.rotation(bone);
                // The same turn has two signs: take the one on the pose's own side.
                let side = if turn.dot(own) < 0.0 {
                    -weight
                } else {
                    *weight
                };
                for (total, part) in sum.iter_mut().zip(turn.to_array()) {
                    *total += part * side;
                }
            }
            pose.set_rotation(bone, Quat::from_array(sum).normalized());
        }
        // Filtering rotations can shorten the space between wrists during a
        // fast turn. Restore the spacing on the sphere of the smoothed arm's
        // reach, keeping the elbow fold and the direction around the shaft.
        let body = BodyProportions::standard(1.);
        let joints = body.joint_positions(pose);
        let upper = StandardBone::LeftUpperArm;
        let shoulder = joints[upper.index()];
        let main = joints[StandardBone::RightHand.index()] - shoulder;
        let wrist = joints[StandardBone::LeftHand.index()] - shoulder;
        let (Some(axis), Some(from)) = (main.normalized(), wrist.normalized()) else {
            return;
        };
        let Some(across) = (from - axis * axis.dot(from)).normalized() else {
            return;
        };
        let spacing = params.grip_spacing();
        let cosine = ((main.dot(main) + wrist.dot(wrist) - spacing * spacing)
            / (2. * main.length() * wrist.length()))
        .clamp(-1., 1.);
        let to = axis * cosine + across * (1. - cosine * cosine).sqrt();
        let turns = BodyProportions::world_turns(pose);
        let parent = turns[StandardBone::LeftShoulder.index()];
        let swing = Quat::IDENTITY.slerp(Quat::from_to(from, to), params.grip());
        pose.set_rotation(
            upper,
            (parent.inverse() * swing * turns[upper.index()]).normalized(),
        );
    }

    pub(super) fn foot_phases(&self, share: f32) -> Option<FootPhases> {
        match &self.shape {
            Shape::Gait(gait) => Some(gait.phases(share)),
            Shape::Idle(_) => Some(FootPhases {
                left: FootPhase::Stance { progress: share },
                right: FootPhase::Stance { progress: share },
            }),
            Shape::Keys(_) | Shape::Held(_) => None,
        }
    }
}

/// A small deterministic generator (SplitMix64) for per-seed variation.
struct Jitter(u64);

impl Jitter {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A factor within `1 +- spread`.
    fn around_one(&mut self, spread: f32) -> f32 {
        1.0 + spread * (2.0 * self.next_unit() - 1.0)
    }

    /// A phase offset in radians.
    fn phase(&mut self) -> f32 {
        TAU * self.next_unit()
    }
}

/// Arms hanging relaxed at the sides, feet level: the neutral pose postures and looks are
/// measured from.
fn relaxed() -> Params {
    let mut params = Params::default();
    for side in SIDES {
        params.set_arm(side, Arm::Down, 76.0);
        params.set_arm(side, Arm::Forward, 4.0);
        params.set_arm(side, Arm::Elbow, 12.0);
        params.set_leg(side, Leg::Abduct, 4.0);
        params.set_leg(side, Leg::Knee, 4.0);
        params.set_leg(side, Leg::Thigh, 2.0);
    }
    params
}

fn two_handed(weapon: WeaponClass) -> bool {
    matches!(
        weapon,
        WeaponClass::TwoHandedBlade
            | WeaponClass::TwoHandedHafted
            | WeaponClass::Polearm
            | WeaponClass::Staff
            | WeaponClass::Crossbow
    )
}

/// Sets `side`'s arm: lowered, forward, across, elbow. An off (left) arm set so lets go of a
/// two-handed grip.
fn arm(params: &mut Params, side: Side, down: f32, forward: f32, across: f32, elbow: f32) {
    if side == L {
        params.release_grip();
    }
    params.set_arm(side, Arm::Down, down);
    params.set_arm(side, Arm::Forward, forward);
    params.set_arm(side, Arm::Across, across);
    params.set_arm(side, Arm::Elbow, elbow);
}

/// How far apart the wrists hold a weapon with no grip spacing of its own gripped in both
/// hands, in hip heights.
const DEFAULT_GRIP_SPACING: f32 = 0.19;
/// The hip height a weapon's grip spacing in metres is turned into hip heights by.
const GRIP_HIP_HEIGHT_M: f32 = 0.95;

/// Brings the off (left) hand onto a two-handed grip below the main hand.
fn couple_off_hand(params: &mut Params) {
    if params.grip_spacing() <= 0.0 {
        params.set_grip_spacing(DEFAULT_GRIP_SPACING);
    }
    params.hold_grip();
    for field in [
        Arm::Down,
        Arm::Forward,
        Arm::Twist,
        Arm::Wrist,
        Arm::Deviate,
    ] {
        params.set_arm(L, field, params.arm_value(R, field));
    }
    params.set_arm(L, Arm::Across, 24.0 - params.arm_value(R, Arm::Across));
    params.set_arm(L, Arm::Elbow, params.arm_value(R, Arm::Elbow) + 8.0);
}

/// How far a guard tips its weapon hand toward the little finger, in degrees: the blade or
/// haft points forward and up at the foe rather than straight up.
const GUARD_DEVIATE_DEG: f32 = 30.0;

/// The weapon-aware ready stance every action starts and ends in: broad shoulders, chest up,
/// knees soft, lead foot forward.
fn guard(weapon: WeaponClass, weight: WeightClass) -> Params {
    let mut params = Params::default();
    let width = if weight == WeightClass::Heavy {
        9.0
    } else {
        7.0
    };
    params.set_leg(L, Leg::Thigh, 12.0);
    params.set_leg(L, Leg::Knee, 18.0);
    params.set_leg(R, Leg::Thigh, 0.0);
    params.set_leg(R, Leg::Knee, 12.0);
    for side in SIDES {
        params.set_leg(side, Leg::Abduct, width);
    }
    params.set(SPINE_PITCH, 3.0);
    params.set(HEAD_PITCH, -3.0);
    params.set(HIPS_YAW, 10.0);
    params.set(SPINE_YAW, -6.0);
    params.set(HEAD_YAW, -4.0);
    arm(&mut params, L, 75.0, 8.0, 0.0, 18.0);
    arm(&mut params, R, 75.0, 8.0, 0.0, 18.0);
    params.set_grip_cant(weapon.grip_cant_deg());
    match weapon {
        WeaponClass::OneHandedBlade
        | WeaponClass::OneHandedHafted
        | WeaponClass::Dagger
        | WeaponClass::Thrown => {
            arm(&mut params, R, 70.0, 30.0, 10.0, 62.0);
            arm(&mut params, L, 72.0, 20.0, 10.0, 45.0);
            params.set_arm(R, Arm::Wrist, 10.0);
            params.set_arm(R, Arm::Deviate, GUARD_DEVIATE_DEG);
        }
        WeaponClass::Shield => {
            arm(&mut params, L, 65.0, 45.0, 25.0, 95.0);
            arm(&mut params, R, 70.0, 25.0, 5.0, 60.0);
        }
        WeaponClass::Bow => {
            arm(&mut params, L, 70.0, 20.0, 5.0, 15.0);
            arm(&mut params, R, 74.0, 12.0, 0.0, 35.0);
        }
        WeaponClass::Wand => {
            arm(&mut params, R, 68.0, 30.0, 10.0, 60.0);
            arm(&mut params, L, 76.0, 10.0, 0.0, 25.0);
        }
        WeaponClass::TwoHandedBlade
        | WeaponClass::TwoHandedHafted
        | WeaponClass::Polearm
        | WeaponClass::Staff => {
            arm(&mut params, R, 62.0, 34.0, 16.0, 66.0);
            params.set_arm(R, Arm::Deviate, GUARD_DEVIATE_DEG);
            if let Some(spacing_m) = weapon.default_secondary_grip_m() {
                params.set_grip_spacing(spacing_m.abs() / GRIP_HIP_HEIGHT_M);
            }
            couple_off_hand(&mut params);
        }
        WeaponClass::Crossbow => {
            arm(&mut params, R, 66.0, 42.0, 20.0, 92.0);
            couple_off_hand(&mut params);
        }
    }
    params
}

/// The change a posture makes to a standing body.
fn posture_delta(posture: Posture) -> Params {
    let mut delta = Params::zero();
    match posture {
        Posture::Standing => {}
        Posture::Crouched => {
            for side in SIDES {
                delta.set_leg(side, Leg::Thigh, 50.0);
                delta.set_leg(side, Leg::Knee, 90.0);
            }
            delta.set(SPINE_PITCH, 14.0);
            delta.set(HEAD_PITCH, -10.0);
        }
        Posture::Sneaking => {
            for side in SIDES {
                delta.set_leg(side, Leg::Thigh, 32.0);
                delta.set_leg(side, Leg::Knee, 55.0);
                delta.set_arm(side, Arm::Forward, 10.0);
            }
            delta.set(SPINE_PITCH, 22.0);
            delta.set(HEAD_PITCH, -18.0);
        }
        Posture::Prone => {
            delta.set(HIPS_PITCH, 88.0);
            delta.set(FOOT_FLATTEN, -1.0);
            delta.set(HEAD_PITCH, -50.0);
            delta.set(HIPS_FORWARD, 0.2);
            for side in SIDES {
                delta.set_arm(side, Arm::Forward, 140.0);
                delta.set_arm(side, Arm::Elbow, 20.0);
                delta.set_leg(side, Leg::Foot, 30.0);
            }
        }
    }
    delta
}

/// The idle loop: the guard breathing, shifting its weight and scanning.
struct Idle {
    base: Params,
    breath_deg: f32,
    scan_deg: f32,
    sway_deg: f32,
    phases: [f32; 4],
}

impl Idle {
    fn new(base: Params, fatigue: f32, jitter: &mut Jitter) -> Self {
        Self {
            base,
            breath_deg: 1.2 * jitter.around_one(0.1) * (1.0 + fatigue),
            scan_deg: 6.0 * jitter.around_one(0.15),
            sway_deg: 2.0 * jitter.around_one(0.1),
            phases: [
                jitter.phase(),
                jitter.phase(),
                jitter.phase(),
                jitter.phase(),
            ],
        }
    }

    fn at(&self, share: f32) -> Params {
        let angle = TAU * share;
        let [shift, scan, scan_fast, arms] = self.phases;
        let breath = angle.sin();
        let mut params = self.base;
        params.add(SPINE_PITCH, -self.breath_deg * breath);
        for side in SIDES {
            params.add_arm(side, Arm::ClavicleRaise, breath);
            params.add_arm(side, Arm::Down, self.sway_deg * (angle + arms).sin());
            params.add_arm(
                side,
                Arm::Forward,
                0.75 * self.sway_deg * (angle + arms).cos(),
            );
        }
        let weight_shift = (angle + shift).sin();
        params.add(HIPS_SIDE, 0.012 * weight_shift);
        params.add(HIPS_ROLL, 1.2 * weight_shift);
        params.add_leg(L, Leg::Knee, 2.0 * weight_shift);
        params.add_leg(R, Leg::Knee, -2.0 * weight_shift);
        params.add(
            HEAD_YAW,
            self.scan_deg * (angle + scan).sin() + 2.0 * (2.0 * angle + scan_fast).sin(),
        );
        params.add(HEAD_PITCH, 1.5 * (2.0 * angle + scan_fast).cos());
        params
    }
}

/// A gait's numbers: cycle time, the thighs' swing and bias, the knees' base, swing and stance
/// folds, the feet's lift and push, arm swing, the elbows' carry and the pelvis's motion
/// (degrees; hip offsets in hip heights).
struct Gait {
    cycle_s: f32,
    thigh_amp: [f32; 2],
    thigh_bias: f32,
    knee_base: f32,
    knee_swing: [f32; 2],
    knee_stance: f32,
    toe_up: f32,
    push_off: f32,
    arm_amp: f32,
    elbow: f32,
    bob: f32,
    sway: f32,
    pelvis_yaw: f32,
    pelvis_roll: f32,
    upper: Params,
}

/// A gait's table row: cycle s, thigh amplitude, thigh bias, knee base, knee swing, knee
/// stance, arm amplitude, elbow carry, lean, bob, sway.
type GaitRow = (f32, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32);

fn gait_row(style: LocomotionStyle) -> GaitRow {
    match style {
        LocomotionStyle::Walk => (1.1, 22.0, 0.0, 4.0, 55.0, 10.0, 14.0, 15.0, 3.0, 0.01, 0.02),
        LocomotionStyle::Jog => (
            0.76, 30.0, 4.0, 8.0, 78.0, 16.0, 24.0, 62.0, 9.0, 0.02, 0.015,
        ),
        LocomotionStyle::Sprint => (
            0.72, 40.0, 8.0, 12.0, 80.0, 20.0, 36.0, 82.0, 16.0, 0.02, 0.01,
        ),
        LocomotionStyle::Sneak => (
            1.4, 18.0, 30.0, 50.0, 40.0, 12.0, 8.0, 45.0, 22.0, 0.005, 0.02,
        ),
        LocomotionStyle::HeavyStride => (
            1.3, 24.0, 0.0, 6.0, 50.0, 12.0, 10.0, 22.0, 4.0, 0.02, 0.035,
        ),
        LocomotionStyle::WoundedLimp => {
            (1.4, 22.0, 2.0, 6.0, 55.0, 8.0, 8.0, 25.0, 10.0, 0.01, 0.03)
        }
        LocomotionStyle::CrouchWalk => (
            1.2, 20.0, 45.0, 80.0, 45.0, 10.0, 6.0, 40.0, 14.0, 0.005, 0.015,
        ),
    }
}

fn gait_id(style: LocomotionStyle) -> &'static str {
    match style {
        LocomotionStyle::Walk => "synth.walk",
        LocomotionStyle::Jog => "synth.jog",
        LocomotionStyle::Sprint => "synth.sprint",
        LocomotionStyle::Sneak => "synth.sneak",
        LocomotionStyle::HeavyStride => "synth.heavy_stride",
        LocomotionStyle::WoundedLimp => "synth.wounded_limp",
        LocomotionStyle::CrouchWalk => "synth.crouch_walk",
    }
}

impl Gait {
    fn new(
        style: LocomotionStyle,
        request: &SynthRequest,
        fatigue: f32,
        jitter: &mut Jitter,
    ) -> Self {
        let (cycle_s, amp, bias, base, swing, stance, arm_amp, elbow, lean, bob, sway) =
            gait_row(style);
        let vary = jitter.around_one(0.05);
        let tired = 1.0 - 0.3 * fatigue;
        let limp = style == LocomotionStyle::WoundedLimp;
        let held = two_handed(request.weapon);
        let mut upper = Params::zero();
        upper.set(SPINE_PITCH, lean + 8.0 * fatigue);
        upper.set(HEAD_PITCH, -0.6 * lean + 6.0 * fatigue);
        for side in SIDES {
            upper.set_arm(side, Arm::Down, 76.0);
            upper.set_arm(side, Arm::Across, 4.0);
            upper.set_leg(side, Leg::Abduct, 3.0);
        }
        if held {
            arm(&mut upper, R, 64.0, 34.0, 16.0, 78.0 - elbow);
            couple_off_hand(&mut upper);
        }
        let posture = match request.posture {
            Posture::Crouched | Posture::Sneaking => posture_delta(request.posture),
            Posture::Standing | Posture::Prone => Params::zero(),
        };
        Self {
            cycle_s: cycle_s * (1.0 + 0.25 * fatigue) * vary,
            thigh_amp: if limp {
                [amp * tired, amp * 0.45 * tired]
            } else {
                [amp * tired; 2]
            },
            thigh_bias: bias,
            knee_base: base,
            knee_swing: if limp {
                [swing, swing * 0.4]
            } else {
                [swing * tired; 2]
            },
            knee_stance: stance,
            toe_up: 10.0,
            push_off: if limp { 6.0 } else { 14.0 },
            arm_amp: if held { arm_amp * 0.2 } else { arm_amp * tired },
            elbow,
            bob,
            sway,
            pelvis_yaw: 0.25 * amp,
            pelvis_roll: if limp { 5.0 } else { 3.0 },
            upper: upper.plus(&posture),
        }
    }

    /// Hip heights the planted foot slides back each second at cycle time `duration_s`.
    fn planted_speed(&self, duration_s: f32) -> f32 {
        let reach = 0.853;
        let amp = (self.thigh_amp[0] + self.thigh_amp[1]) * 0.5;
        let stride = reach
            * ((self.thigh_bias + amp).to_radians().sin()
                - (self.thigh_bias - amp).to_radians().sin());
        stride / (duration_s * 0.5)
    }

    /// A leg's own phase (0 to 1, swing first): the right half a cycle after the left.
    fn leg_phase(share: f32, side: Side) -> f32 {
        let offset = match side {
            Side::Left => 0.25,
            Side::Right => 0.75,
        };
        (share + offset).rem_euclid(1.0)
    }

    fn phases(&self, share: f32) -> FootPhases {
        let phase = |side| {
            let psi = Self::leg_phase(share, side);
            if psi < 0.5 {
                FootPhase::Swing {
                    progress: psi / 0.5,
                }
            } else {
                FootPhase::Stance {
                    progress: (psi - 0.5) / 0.5,
                }
            }
        };
        FootPhases {
            left: phase(L),
            right: phase(R),
        }
    }

    fn at(&self, share: f32) -> Params {
        let mut params = self.upper;
        params.set(FOOT_FLATTEN, 1.0);
        for (index, side) in SIDES.into_iter().enumerate() {
            let psi = Self::leg_phase(share, side);
            let swing_angle = TAU * psi;
            params.add_leg(
                side,
                Leg::Thigh,
                self.thigh_bias - self.thigh_amp[index] * swing_angle.cos(),
            );
            let (knee, foot) = if psi < 0.5 {
                let bump = (PI * psi / 0.5).sin().powi(2);
                (self.knee_swing[index] * bump, -self.toe_up * bump)
            } else {
                let s = (psi - 0.5) / 0.5;
                let bump = (PI * s).sin().powi(2);
                let push = if s > 0.7 {
                    (PI * (s - 0.7) / 0.3).sin().powi(2)
                } else {
                    0.0
                };
                (self.knee_stance * bump, self.push_off * push)
            };
            params.add_leg(side, Leg::Knee, self.knee_base + knee);
            params.add_leg(side, Leg::Foot, foot);
            // The arm swings with the opposite leg: forward while this thigh is back.
            let swing = swing_angle.cos();
            params.add_arm(side, Arm::Forward, 6.0 + self.arm_amp * swing);
            params.add_arm(side, Arm::Elbow, self.elbow + 10.0 * (1.0 + swing) * 0.5);
        }
        let left = TAU * Self::leg_phase(share, L);
        let left_forward = -left.cos();
        params.add(HIPS_YAW, -self.pelvis_yaw * left_forward);
        params.add(SPINE_YAW, 1.6 * self.pelvis_yaw * left_forward);
        params.add(HEAD_YAW, -0.6 * self.pelvis_yaw * left_forward);
        params.add(HIPS_SIDE, self.sway * (left - PI).sin());
        params.add(HIPS_DROP, self.bob * (2.0 * left).cos());
        params.add(HIPS_ROLL, -self.pelvis_roll * left.sin());
        params.add(SPINE_ROLL, 0.5 * self.pelvis_roll * left.sin());
        params
    }
}

fn attack_id(style: AttackStyle) -> &'static str {
    match style {
        AttackStyle::HorizontalSlash => "synth.horizontal_slash",
        AttackStyle::OverheadCleave => "synth.overhead_cleave",
        AttackStyle::LungingThrust => "synth.lunging_thrust",
        AttackStyle::DualFlurry => "synth.dual_flurry",
        AttackStyle::ShieldBash => "synth.shield_bash",
        AttackStyle::BowDrawLoose => "synth.bow_draw_loose",
        AttackStyle::CrossbowAimFire => "synth.crossbow_aim_fire",
        AttackStyle::ThrowWeapon => "synth.throw_weapon",
        AttackStyle::TwoHandedSwing => "synth.two_handed_swing",
        AttackStyle::UnarmedStrike => "synth.unarmed_strike",
        AttackStyle::Kick => "synth.kick",
        AttackStyle::Grapple => "synth.grapple",
        AttackStyle::Shove => "synth.shove",
        AttackStyle::OpportunityStrike => "synth.opportunity_strike",
    }
}

fn spell_id(style: SpellStyle) -> &'static str {
    match style {
        SpellStyle::ArcaneBolt => "synth.arcane_bolt",
        SpellStyle::DivineSmite => "synth.divine_smite",
        SpellStyle::ChannelAura => "synth.channel_aura",
        SpellStyle::HealHands => "synth.heal_hands",
        SpellStyle::BardInspire => "synth.bard_inspire",
        SpellStyle::TouchSpell => "synth.touch_spell",
        SpellStyle::ConeSweep => "synth.cone_sweep",
        SpellStyle::CounterGesture => "synth.counter_gesture",
    }
}

fn defense_id(style: DefenseStyle) -> &'static str {
    match style {
        DefenseStyle::Parry => "synth.parry",
        DefenseStyle::ShieldBlock => "synth.shield_block",
        DefenseStyle::SidestepDodge => "synth.sidestep_dodge",
        DefenseStyle::DirectionalFlinch { .. } => "synth.directional_flinch",
        DefenseStyle::Collapse => "synth.collapse",
        DefenseStyle::GetUpFromProne => "synth.get_up_from_prone",
        DefenseStyle::VictoryCelebrate => "synth.victory_celebrate",
        DefenseStyle::TwoHandParry => "synth.two_hand_parry",
        DefenseStyle::Duck => "synth.duck",
        DefenseStyle::Backstep => "synth.backstep",
        DefenseStyle::RollDodge => "synth.roll_dodge",
        DefenseStyle::Brace => "synth.brace",
        DefenseStyle::HeavyStagger { .. } => "synth.heavy_stagger",
        DefenseStyle::Knockdown => "synth.knockdown",
        DefenseStyle::GetUpFromBack => "synth.get_up_from_back",
    }
}

fn condition_id(style: ConditionStyle) -> &'static str {
    match style {
        ConditionStyle::ConcentrationHold => "synth.concentration_hold",
        ConditionStyle::DodgeGuard => "synth.dodge_guard",
        ConditionStyle::ProneHold => "synth.prone_hold",
        ConditionStyle::SupineHold => "synth.supine_hold",
        ConditionStyle::ProneCrawl => "synth.prone_crawl",
        ConditionStyle::StunnedSway => "synth.stunned_sway",
        ConditionStyle::Cower => "synth.cower",
        ConditionStyle::RestrainedStruggle => "synth.restrained_struggle",
    }
}

fn utility_id(style: UtilityStyle) -> &'static str {
    match style {
        UtilityStyle::Stabilize => "synth.stabilize",
        UtilityStyle::DrinkPotion => "synth.drink_potion",
        UtilityStyle::PickUp => "synth.pick_up",
        UtilityStyle::Interact => "synth.interact",
        UtilityStyle::HelpPoint => "synth.help_point",
        UtilityStyle::Search => "synth.search",
        UtilityStyle::Taunt => "synth.taunt",
    }
}

/// How fast a prone crawl covers ground, in hip heights a second.
const PRONE_CRAWL_HIP_HEIGHTS_PER_S: f32 = 0.3;
/// How high the hips' joint lies over the ground in a body lying flat, in hip heights.
const LYING_HIPS_HEIGHT: f32 = 0.13;

/// Lifts `side`'s foot clear of the ground, as it is mid-step: a moved foot must leave the
/// ground on its way, or it reads as planted and drags.
fn lift_foot(params: &mut Params, side: Side) {
    params.add_leg(side, Leg::Thigh, 30.0);
    params.add_leg(side, Leg::Knee, 62.0);
}

/// Shifts the hips by `side_hh` to the figure's left and `forward_hh` to its front (hip
/// heights) over `planted`'s foot, which stays where it is: that leg leans the other way.
fn shift_over(params: &mut Params, planted: Side, side_hh: f32, forward_hh: f32) {
    params.add(HIPS_SIDE, side_hh);
    params.add(HIPS_FORWARD, forward_hh);
    let outward = if planted == L { -side_hh } else { side_hh };
    params.add_leg(
        planted,
        Leg::Abduct,
        (outward / LEG_HIP_HEIGHTS).asin().to_degrees(),
    );
    params.add_leg(
        planted,
        Leg::Thigh,
        -(forward_hh / LEG_HIP_HEIGHTS).asin().to_degrees(),
    );
}

/// How far around a moment a two-handed grip's off arm is steadied, in seconds.
const GRIP_STEADY_S: f32 = 0.09;

/// A leg's length, in hip heights.
const LEG_HIP_HEIGHTS: f32 = 0.85;

/// A step onto the lead (left) foot: `depth` from 0 (none) to 1 (a full lunge).
fn lead_step(params: &mut Params, depth: f32) {
    params.add_leg(L, Leg::Thigh, 28.0 * depth);
    params.add_leg(L, Leg::Knee, 40.0 * depth);
    params.add_leg(R, Leg::Thigh, -14.0 * depth);
    params.add_leg(R, Leg::Knee, -6.0 * depth);
    params.add(HIPS_FORWARD, 0.12 * depth);
}

/// Turns the weapon hand of each of `keys` palm up: a blade it holds lies flat, out to the
/// hand's side, and sweeps level as the arm crosses the body.
fn lay_flat<const N: usize>(keys: [&mut Params; N]) {
    for params in keys {
        params.set_arm(R, Arm::Turn, 90.0);
    }
}

/// Keys for guard, wind-up, impact, follow-through and back to guard, the impact at 0.56.
fn strike_keys(guard: &Params, wind: Params, impact: Params, follow: Params) -> Vec<(f32, Params)> {
    vec![
        (0.0, *guard),
        (0.38, wind),
        (0.56, impact),
        (0.72, follow),
        (1.0, *guard),
    ]
}

type Keys = (Vec<(f32, Params)>, f32, f32);

/// An attack's keys, impact share and duration in seconds at medium weight.
fn attack(style: AttackStyle, weapon: WeaponClass, guard: &Params) -> Keys {
    let both = two_handed(weapon);
    let grip = |mut params: Params| {
        if both {
            couple_off_hand(&mut params);
        }
        params
    };
    let (mut wind, mut impact, mut follow) = (*guard, *guard, *guard);
    match style {
        AttackStyle::HorizontalSlash => {
            wind.set(SPINE_YAW, -30.0);
            wind.set(HIPS_YAW, -5.0);
            arm(&mut wind, R, 85.0, 70.0, -45.0, 70.0);
            impact.set(SPINE_YAW, 18.0);
            impact.set(HIPS_YAW, 15.0);
            arm(&mut impact, R, 88.0, 88.0, 35.0, 18.0);
            lead_step(&mut impact, 0.5);
            follow.set(SPINE_YAW, 28.0);
            follow.set(HIPS_YAW, 18.0);
            arm(&mut follow, R, 85.0, 80.0, 62.0, 35.0);
            lead_step(&mut follow, 0.4);
            lay_flat([&mut wind, &mut impact, &mut follow]);
            let keys = strike_keys(guard, grip(wind), grip(impact), grip(follow));
            (keys, 0.56, 1.1)
        }
        AttackStyle::OverheadCleave => {
            wind.set(SPINE_PITCH, -10.0);
            arm(&mut wind, R, 88.0, 165.0, 10.0, 95.0);
            impact.set(SPINE_PITCH, 24.0);
            arm(&mut impact, R, 85.0, 70.0, 15.0, 12.0);
            lead_step(&mut impact, 0.6);
            follow.set(SPINE_PITCH, 28.0);
            arm(&mut follow, R, 82.0, 45.0, 15.0, 20.0);
            lead_step(&mut follow, 0.6);
            let keys = strike_keys(guard, grip(wind), grip(impact), grip(follow));
            (keys, 0.56, 1.25)
        }
        AttackStyle::LungingThrust => {
            wind.set(SPINE_YAW, -22.0);
            // Drawn back to the ribs, the point already on its line.
            arm(&mut wind, R, 80.0, -25.0, -8.0, 95.0);
            wind.set_arm(R, Arm::Deviate, 35.0);
            lead_step(&mut wind, -0.2);
            impact.set(SPINE_YAW, 14.0);
            impact.set(SPINE_PITCH, 12.0);
            // The arm reaches down and forward, so the blade (which stands up off the
            // forearm) lies level along the line of the thrust.
            arm(&mut impact, R, 90.0, 55.0, -14.0, 8.0);
            impact.set_arm(R, Arm::Deviate, 35.0);
            lead_step(&mut impact, 1.0);
            follow.set(SPINE_YAW, 10.0);
            arm(&mut follow, R, 88.0, 58.0, -12.0, 22.0);
            follow.set_arm(R, Arm::Deviate, 35.0);
            lead_step(&mut follow, 0.8);
            let keys = strike_keys(guard, grip(wind), grip(impact), grip(follow));
            (keys, 0.56, 1.0)
        }
        AttackStyle::DualFlurry => {
            let mut right = *guard;
            right.set(SPINE_YAW, 15.0);
            arm(&mut right, R, 86.0, 85.0, 40.0, 25.0);
            arm(&mut right, L, 75.0, 30.0, -10.0, 70.0);
            lead_step(&mut right, 0.3);
            let mut left = *guard;
            left.set(SPINE_YAW, -15.0);
            arm(&mut left, L, 86.0, 85.0, 40.0, 25.0);
            arm(&mut left, R, 75.0, 30.0, -10.0, 70.0);
            lead_step(&mut left, 0.4);
            wind.set(SPINE_YAW, -12.0);
            arm(&mut wind, R, 80.0, 60.0, -20.0, 80.0);
            let keys = vec![
                (0.0, *guard),
                (0.2, wind),
                (0.36, right),
                (0.52, left),
                (0.68, right),
                (1.0, *guard),
            ];
            (keys, 0.36, 1.5)
        }
        AttackStyle::ShieldBash => {
            wind.set(SPINE_YAW, 18.0);
            arm(&mut wind, L, 70.0, 40.0, 10.0, 105.0);
            lead_step(&mut wind, -0.2);
            impact.set(SPINE_YAW, -10.0);
            impact.set(SPINE_PITCH, 10.0);
            arm(&mut impact, L, 70.0, 75.0, 30.0, 70.0);
            lead_step(&mut impact, 0.9);
            follow.set(SPINE_YAW, -6.0);
            arm(&mut follow, L, 68.0, 65.0, 28.0, 80.0);
            lead_step(&mut follow, 0.6);
            (strike_keys(guard, wind, impact, follow), 0.56, 1.0)
        }
        AttackStyle::BowDrawLoose => {
            let mut nock = *guard;
            nock.set(HIPS_YAW, 40.0);
            nock.set(SPINE_YAW, -30.0);
            nock.set(HEAD_YAW, -15.0);
            arm(&mut nock, L, 88.0, 85.0, 5.0, 6.0);
            arm(&mut nock, R, 85.0, 80.0, 25.0, 100.0);
            let mut draw = nock;
            arm(&mut draw, R, 88.0, 88.0, -25.0, 140.0);
            let mut loose = draw;
            arm(&mut loose, R, 86.0, 86.0, -38.0, 120.0);
            let keys = vec![
                (0.0, *guard),
                (0.25, nock),
                (0.6, draw),
                (0.66, loose),
                (0.82, loose),
                (1.0, *guard),
            ];
            (keys, 0.66, 1.8)
        }
        AttackStyle::CrossbowAimFire => {
            let mut aim = *guard;
            arm(&mut aim, R, 85.0, 85.0, 18.0, 70.0);
            couple_off_hand(&mut aim);
            aim.set(HEAD_PITCH, 6.0);
            let mut recoil = aim;
            recoil.set(SPINE_PITCH, -6.0);
            recoil.add_arm(R, Arm::Forward, 8.0);
            recoil.add_arm(L, Arm::Forward, 8.0);
            let keys = vec![
                (0.0, *guard),
                (0.35, aim),
                (0.6, aim),
                (0.68, recoil),
                (1.0, *guard),
            ];
            (keys, 0.62, 1.4)
        }
        AttackStyle::ThrowWeapon => {
            wind.set(SPINE_YAW, -28.0);
            wind.set(SPINE_PITCH, -6.0);
            arm(&mut wind, R, 88.0, 155.0, -35.0, 100.0);
            impact.set(SPINE_YAW, 22.0);
            impact.set(SPINE_PITCH, 14.0);
            arm(&mut impact, R, 86.0, 85.0, 20.0, 10.0);
            lead_step(&mut impact, 0.7);
            follow.set(SPINE_YAW, 26.0);
            arm(&mut follow, R, 80.0, 50.0, 40.0, 25.0);
            lead_step(&mut follow, 0.6);
            // A throw is one hand's: the off hand lets go of a weapon held in both.
            for params in [&mut wind, &mut impact, &mut follow] {
                params.release_grip();
            }
            (strike_keys(guard, wind, impact, follow), 0.56, 1.1)
        }
        AttackStyle::TwoHandedSwing => {
            wind.set(SPINE_YAW, -38.0);
            wind.set(HIPS_YAW, -8.0);
            arm(&mut wind, R, 84.0, 82.0, -48.0, 85.0);
            lead_step(&mut wind, -0.2);
            impact.set(SPINE_YAW, 24.0);
            impact.set(HIPS_YAW, 20.0);
            impact.set(SPINE_PITCH, 8.0);
            arm(&mut impact, R, 88.0, 84.0, 28.0, 24.0);
            lead_step(&mut impact, 0.6);
            follow.set(SPINE_YAW, 36.0);
            follow.set(HIPS_YAW, 22.0);
            arm(&mut follow, R, 85.0, 74.0, 58.0, 48.0);
            lead_step(&mut follow, 0.5);
            for params in [&mut wind, &mut impact, &mut follow] {
                couple_off_hand(params);
            }
            (strike_keys(guard, wind, impact, follow), 0.56, 1.3)
        }
        AttackStyle::UnarmedStrike => {
            let mut fists = *guard;
            arm(&mut fists, R, 60.0, 45.0, 20.0, 120.0);
            arm(&mut fists, L, 62.0, 50.0, 20.0, 115.0);
            let mut jab = fists;
            jab.set(SPINE_YAW, -14.0);
            arm(&mut jab, L, 86.0, 86.0, 10.0, 8.0);
            lead_step(&mut jab, 0.3);
            let mut cock = fists;
            cock.set(SPINE_YAW, -18.0);
            lead_step(&mut cock, 0.2);
            let mut cross = fists;
            cross.set(SPINE_YAW, 24.0);
            cross.set(HIPS_YAW, 20.0);
            cross.set(SPINE_PITCH, 8.0);
            arm(&mut cross, R, 87.0, 88.0, 14.0, 6.0);
            lead_step(&mut cross, 0.5);
            let mut recover = fists;
            lead_step(&mut recover, 0.2);
            let keys = vec![
                (0.0, *guard),
                (0.16, fists),
                (0.3, jab),
                (0.44, cock),
                (0.58, cross),
                (0.76, recover),
                (1.0, *guard),
            ];
            (keys, 0.58, 1.1)
        }
        AttackStyle::Kick => {
            let mut chamber = *guard;
            chamber.set(SPINE_PITCH, -4.0);
            chamber.set_leg(R, Leg::Thigh, 72.0);
            chamber.set_leg(R, Leg::Knee, 105.0);
            chamber.set_leg(L, Leg::Thigh, 4.0);
            chamber.set_leg(L, Leg::Knee, 10.0);
            arm(&mut chamber, R, 62.0, 40.0, 18.0, 110.0);
            arm(&mut chamber, L, 62.0, 45.0, 18.0, 110.0);
            let mut snap = chamber;
            snap.set(SPINE_PITCH, -14.0);
            snap.set(HIPS_FORWARD, 0.05);
            snap.set_leg(R, Leg::Thigh, 82.0);
            snap.set_leg(R, Leg::Knee, 8.0);
            snap.set_leg(R, Leg::Foot, -10.0);
            let mut back = chamber;
            back.set_leg(R, Leg::Thigh, 55.0);
            back.set_leg(R, Leg::Knee, 85.0);
            let keys = vec![
                (0.0, *guard),
                (0.3, chamber),
                (0.48, snap),
                (0.66, back),
                (1.0, *guard),
            ];
            (keys, 0.48, 1.0)
        }
        AttackStyle::Grapple => {
            wind.set(SPINE_PITCH, -2.0);
            arm(&mut wind, R, 70.0, 60.0, -25.0, 55.0);
            arm(&mut wind, L, 70.0, 60.0, -25.0, 55.0);
            impact.set(SPINE_PITCH, 16.0);
            arm(&mut impact, R, 84.0, 82.0, 26.0, 38.0);
            arm(&mut impact, L, 84.0, 82.0, 26.0, 38.0);
            lead_step(&mut impact, 0.8);
            follow.set(SPINE_PITCH, 6.0);
            arm(&mut follow, R, 68.0, 52.0, 34.0, 112.0);
            arm(&mut follow, L, 68.0, 52.0, 34.0, 112.0);
            lead_step(&mut follow, 0.4);
            (strike_keys(guard, wind, impact, follow), 0.56, 1.2)
        }
        AttackStyle::Shove => {
            wind.set(SPINE_PITCH, -4.0);
            arm(&mut wind, R, 60.0, 40.0, 20.0, 128.0);
            arm(&mut wind, L, 60.0, 40.0, 20.0, 128.0);
            lead_step(&mut wind, -0.15);
            impact.set(SPINE_PITCH, 18.0);
            arm(&mut impact, R, 86.0, 84.0, 8.0, 8.0);
            arm(&mut impact, L, 86.0, 84.0, 8.0, 8.0);
            impact.set_arm(R, Arm::Wrist, -30.0);
            impact.set_arm(L, Arm::Wrist, -30.0);
            lead_step(&mut impact, 0.8);
            follow.set(SPINE_PITCH, 12.0);
            arm(&mut follow, R, 84.0, 76.0, 8.0, 24.0);
            arm(&mut follow, L, 84.0, 76.0, 8.0, 24.0);
            lead_step(&mut follow, 0.6);
            (strike_keys(guard, wind, impact, follow), 0.56, 0.95)
        }
        AttackStyle::OpportunityStrike => {
            wind.set(SPINE_YAW, -14.0);
            arm(&mut wind, R, 82.0, 62.0, -22.0, 88.0);
            impact.set(SPINE_YAW, 16.0);
            impact.set(HIPS_YAW, 14.0);
            arm(&mut impact, R, 88.0, 86.0, 32.0, 16.0);
            lead_step(&mut impact, 0.25);
            follow.set(SPINE_YAW, 22.0);
            arm(&mut follow, R, 84.0, 76.0, 52.0, 40.0);
            lead_step(&mut follow, 0.15);
            let keys = vec![
                (0.0, *guard),
                (0.2, grip(wind)),
                (0.4, grip(impact)),
                (0.6, grip(follow)),
                (1.0, *guard),
            ];
            (keys, 0.4, 0.7)
        }
    }
}

/// A spell's keys, release share and duration in seconds at medium weight.
fn spell(style: SpellStyle, guard: &Params) -> Keys {
    let (mut gather, mut release) = (*guard, *guard);
    match style {
        SpellStyle::ArcaneBolt => {
            gather.set(SPINE_YAW, -12.0);
            arm(&mut gather, R, 80.0, 50.0, 30.0, 120.0);
            arm(&mut gather, L, 80.0, 50.0, 30.0, 120.0);
            release.set(SPINE_YAW, 12.0);
            arm(&mut release, R, 88.0, 88.0, 10.0, 5.0);
            arm(&mut release, L, 72.0, 30.0, -10.0, 60.0);
            lead_step(&mut release, 0.4);
            let mut hold = release;
            hold.add_arm(R, Arm::Elbow, 15.0);
            (strike_keys(guard, gather, release, hold), 0.56, 1.2)
        }
        SpellStyle::DivineSmite => {
            gather.set(SPINE_PITCH, -10.0);
            gather.set(HEAD_PITCH, -20.0);
            arm(&mut gather, R, 88.0, 160.0, 15.0, 30.0);
            arm(&mut gather, L, 88.0, 160.0, 15.0, 30.0);
            release.set(SPINE_PITCH, 25.0);
            arm(&mut release, R, 85.0, 60.0, 20.0, 15.0);
            arm(&mut release, L, 85.0, 60.0, 20.0, 15.0);
            lead_step(&mut release, 0.7);
            let mut hold = release;
            hold.add(SPINE_PITCH, 4.0);
            (strike_keys(guard, gather, release, hold), 0.56, 1.4)
        }
        SpellStyle::ChannelAura => {
            arm(&mut gather, R, 70.0, 50.0, 30.0, 110.0);
            arm(&mut gather, L, 70.0, 50.0, 30.0, 110.0);
            release.set(HEAD_PITCH, -15.0);
            release.set(SPINE_PITCH, -6.0);
            arm(&mut release, R, 30.0, 25.0, 0.0, 20.0);
            arm(&mut release, L, 30.0, 25.0, 0.0, 20.0);
            let mut hold = release;
            hold.add_arm(R, Arm::Down, -6.0);
            hold.add_arm(L, Arm::Down, -6.0);
            let keys = vec![
                (0.0, *guard),
                (0.25, gather),
                (0.45, release),
                (0.8, hold),
                (1.0, *guard),
            ];
            (keys, 0.45, 2.0)
        }
        SpellStyle::HealHands => {
            gather.set(HEAD_PITCH, 15.0);
            arm(&mut gather, R, 75.0, 60.0, 25.0, 60.0);
            arm(&mut gather, L, 75.0, 60.0, 25.0, 60.0);
            release = gather;
            release.set(SPINE_PITCH, 12.0);
            arm(&mut release, R, 80.0, 72.0, 22.0, 35.0);
            arm(&mut release, L, 80.0, 72.0, 22.0, 35.0);
            for side in SIDES {
                release.add_leg(side, Leg::Thigh, 12.0);
                release.add_leg(side, Leg::Knee, 22.0);
            }
            let keys = vec![
                (0.0, *guard),
                (0.3, gather),
                (0.5, release),
                (0.8, release),
                (1.0, *guard),
            ];
            (keys, 0.5, 1.6)
        }
        SpellStyle::BardInspire => {
            gather.set(SPINE_PITCH, -6.0);
            arm(&mut gather, R, 80.0, 70.0, 20.0, 60.0);
            release.set(SPINE_PITCH, -10.0);
            release.set(HEAD_PITCH, -15.0);
            arm(&mut release, R, 88.0, 130.0, -20.0, 30.0);
            arm(&mut release, L, 40.0, 20.0, 0.0, 20.0);
            let mut hold = release;
            hold.add_arm(R, Arm::Forward, 10.0);
            (strike_keys(guard, gather, release, hold), 0.56, 1.5)
        }
        SpellStyle::TouchSpell => {
            gather.set(SPINE_YAW, -10.0);
            arm(&mut gather, R, 68.0, 45.0, 26.0, 118.0);
            release.set(SPINE_YAW, 12.0);
            release.set(SPINE_PITCH, 8.0);
            arm(&mut release, R, 86.0, 80.0, 10.0, 14.0);
            release.set_arm(R, Arm::Wrist, -35.0);
            lead_step(&mut release, 0.6);
            let mut hold = release;
            hold.add_arm(R, Arm::Elbow, 10.0);
            lead_step(&mut hold, -0.1);
            (strike_keys(guard, gather, release, hold), 0.56, 1.1)
        }
        SpellStyle::ConeSweep => {
            gather.set(SPINE_YAW, -24.0);
            arm(&mut gather, R, 75.0, 32.0, -8.0, 92.0);
            arm(&mut gather, L, 80.0, 52.0, 44.0, 100.0);
            release.set(SPINE_YAW, -6.0);
            release.set(SPINE_PITCH, 8.0);
            arm(&mut release, R, 86.0, 85.0, -16.0, 10.0);
            arm(&mut release, L, 86.0, 85.0, 30.0, 14.0);
            lead_step(&mut release, 0.4);
            let mut sweep = release;
            sweep.set(SPINE_YAW, 28.0);
            arm(&mut sweep, R, 86.0, 84.0, 30.0, 16.0);
            arm(&mut sweep, L, 86.0, 82.0, -30.0, 14.0);
            let keys = vec![
                (0.0, *guard),
                (0.3, gather),
                (0.5, release),
                (0.76, sweep),
                (1.0, *guard),
            ];
            (keys, 0.5, 1.5)
        }
        SpellStyle::CounterGesture => {
            gather.set(SPINE_YAW, -8.0);
            arm(&mut gather, L, 72.0, 60.0, 22.0, 110.0);
            release.set(SPINE_YAW, -12.0);
            release.set(HEAD_PITCH, -6.0);
            arm(&mut release, L, 82.0, 96.0, 6.0, 32.0);
            release.set_arm(L, Arm::Wrist, -35.0);
            let mut close = release;
            arm(&mut close, L, 72.0, 62.0, 20.0, 100.0);
            let keys = vec![
                (0.0, *guard),
                (0.2, gather),
                (0.36, release),
                (0.62, close),
                (1.0, *guard),
            ];
            (keys, 0.36, 0.75)
        }
    }
}

/// A defense's or reaction's keys, key-moment share and duration in seconds at medium weight.
fn defense(style: DefenseStyle, guard: &Params) -> Keys {
    match style {
        DefenseStyle::Parry => {
            let mut parry = *guard;
            parry.set(SPINE_YAW, 14.0);
            arm(&mut parry, R, 82.0, 72.0, 32.0, 70.0);
            let mut beat = parry;
            beat.add_arm(R, Arm::Across, 8.0);
            let keys = vec![(0.0, *guard), (0.35, parry), (0.55, beat), (1.0, *guard)];
            (keys, 0.35, 0.8)
        }
        DefenseStyle::ShieldBlock => {
            let mut block = *guard;
            block.set(SPINE_PITCH, 8.0);
            arm(&mut block, L, 72.0, 78.0, 30.0, 100.0);
            for side in SIDES {
                block.add_leg(side, Leg::Thigh, 10.0);
                block.add_leg(side, Leg::Knee, 18.0);
            }
            let mut braced = block;
            braced.add(SPINE_PITCH, 3.0);
            let keys = vec![(0.0, *guard), (0.3, block), (0.7, braced), (1.0, *guard)];
            (keys, 0.3, 1.0)
        }
        DefenseStyle::SidestepDodge => {
            // The lead foot steps out to the side and the body goes over it; the rear foot
            // stays planted, and the lead foot steps back in.
            let mut dodge = *guard;
            shift_over(&mut dodge, R, 0.25, 0.0);
            dodge.set(SPINE_ROLL, -10.0);
            dodge.add_leg(L, Leg::Abduct, 4.0);
            dodge.add_leg(L, Leg::Knee, 25.0);
            dodge.add_leg(L, Leg::Thigh, 12.0);
            let stepping = |share: f32| {
                let mut params = guard.lerp(&dodge, share);
                lift_foot(&mut params, L);
                params
            };
            let keys = vec![
                (0.0, *guard),
                (0.16, stepping(0.4)),
                (0.35, dodge),
                (0.6, dodge),
                (0.8, stepping(0.45)),
                (1.0, *guard),
            ];
            (keys, 0.35, 0.9)
        }
        DefenseStyle::DirectionalFlinch { dir_xz } => {
            let [x, z] = dir_xz;
            let length = x.hypot(z);
            let (x, z) = if length > 1e-6 {
                (x / length, z / length)
            } else {
                (0.0, -1.0)
            };
            let mut flinch = *guard;
            flinch.add(SPINE_PITCH, 18.0 * z);
            flinch.add(SPINE_ROLL, -18.0 * x);
            flinch.add(HEAD_PITCH, 14.0 * z);
            flinch.add(HEAD_ROLL, -14.0 * x);
            flinch.add(HIPS_SIDE, 0.05 * x);
            flinch.add(HIPS_FORWARD, 0.05 * z);
            for side in SIDES {
                flinch.add_arm(side, Arm::Elbow, 20.0);
                flinch.add_arm(side, Arm::Down, -8.0);
            }
            let mut recoil = *guard;
            recoil.add(SPINE_PITCH, 6.0 * z);
            recoil.add(SPINE_ROLL, -6.0 * x);
            let keys = vec![(0.0, *guard), (0.18, flinch), (0.5, recoil), (1.0, *guard)];
            (keys, 0.18, 0.7)
        }
        DefenseStyle::Collapse => {
            let (kneel, fall, prone) = collapse_keys(guard);
            let keys = vec![(0.0, *guard), (0.3, kneel), (0.62, fall), (1.0, prone)];
            (keys, 0.9, 1.6)
        }
        DefenseStyle::GetUpFromProne => {
            let (kneel, _, prone) = collapse_keys(guard);
            let mut push = prone;
            push.set(HIPS_PITCH, 55.0);
            push.set(SPINE_PITCH, 18.0);
            push.set(HEAD_PITCH, -10.0);
            push.set(FOOT_FLATTEN, 0.5);
            for side in SIDES {
                push.set_leg(side, Leg::Thigh, 70.0);
                push.set_leg(side, Leg::Knee, 100.0);
                push.set_leg(side, Leg::Foot, 0.0);
                arm(&mut push, side, 85.0, 80.0, 0.0, 10.0);
            }
            let mut rise = kneel;
            rise.set_leg(L, Leg::Thigh, 75.0);
            rise.set_leg(L, Leg::Knee, 90.0);
            let keys = vec![(0.0, prone), (0.3, push), (0.62, rise), (1.0, *guard)];
            (keys, 0.62, 2.0)
        }
        DefenseStyle::VictoryCelebrate => {
            let mut raise = *guard;
            raise.set(SPINE_PITCH, -8.0);
            raise.set(HEAD_PITCH, -15.0);
            raise.set(HIPS_YAW, 0.0);
            raise.set(SPINE_YAW, 0.0);
            arm(&mut raise, R, 88.0, 160.0, -10.0, 20.0);
            arm(&mut raise, L, 60.0, 50.0, 10.0, 110.0);
            let mut pump = raise;
            pump.add_arm(R, Arm::Elbow, 30.0);
            pump.add_arm(R, Arm::Forward, -12.0);
            pump.add(SPINE_PITCH, 4.0);
            let keys = vec![
                (0.0, *guard),
                (0.25, raise),
                (0.45, pump),
                (0.65, raise),
                (1.0, *guard),
            ];
            (keys, 0.25, 2.0)
        }
        DefenseStyle::TwoHandParry => {
            let mut parry = *guard;
            parry.set(SPINE_PITCH, -4.0);
            parry.set(SPINE_YAW, 8.0);
            arm(&mut parry, R, 80.0, 108.0, 18.0, 88.0);
            couple_off_hand(&mut parry);
            for side in SIDES {
                parry.add_leg(side, Leg::Thigh, 8.0);
                parry.add_leg(side, Leg::Knee, 14.0);
            }
            let mut beat = parry;
            beat.add(SPINE_PITCH, 5.0);
            beat.add_arm(R, Arm::Forward, -8.0);
            beat.add_arm(L, Arm::Forward, -8.0);
            let keys = vec![(0.0, *guard), (0.32, parry), (0.54, beat), (1.0, *guard)];
            (keys, 0.32, 0.85)
        }
        DefenseStyle::Duck => {
            let mut duck = *guard;
            duck.set(SPINE_PITCH, 30.0);
            duck.set(HEAD_PITCH, 18.0);
            for side in SIDES {
                duck.add_leg(side, Leg::Thigh, 55.0);
                duck.add_leg(side, Leg::Knee, 95.0);
                arm(&mut duck, side, 52.0, 78.0, 28.0, 128.0);
            }
            let mut low = duck;
            low.add(SPINE_PITCH, 4.0);
            let keys = vec![(0.0, *guard), (0.3, duck), (0.55, low), (1.0, *guard)];
            (keys, 0.3, 0.9)
        }
        DefenseStyle::Backstep => {
            // The rear foot steps back and the body goes back over it; the lead foot stays
            // planted, and the rear foot steps in again.
            let mut back = *guard;
            shift_over(&mut back, L, 0.0, -0.2);
            back.set(SPINE_PITCH, -6.0);
            back.set_leg(R, Leg::Thigh, -24.0);
            back.set_leg(R, Leg::Knee, 10.0);
            arm(&mut back, R, 64.0, 48.0, 16.0, 98.0);
            if !guard.holds_grip() {
                arm(&mut back, L, 64.0, 50.0, 18.0, 102.0);
            }
            let mut set = back;
            set.set(SPINE_PITCH, 2.0);
            set.set_leg(R, Leg::Knee, 26.0);
            let stepping = |share: f32| {
                let mut params = guard.lerp(&back, share);
                lift_foot(&mut params, R);
                params
            };
            let keys = vec![
                (0.0, *guard),
                (0.15, stepping(0.45)),
                (0.3, back),
                (0.55, set),
                (0.8, stepping(0.5)),
                (1.0, *guard),
            ];
            (keys, 0.3, 0.95)
        }
        DefenseStyle::RollDodge => {
            // A tight roll forward over the shoulders, landing low and springing back to the
            // guard. The hips turn once all the way round. It is played nearly in place: the
            // caller carries the figure over the ground it covers.
            let mut dive = *guard;
            dive.set(HIPS_YAW, 0.0);
            dive.set(SPINE_YAW, 0.0);
            dive.set(HIPS_PITCH, 50.0);
            dive.set(HIPS_FORWARD, 0.1);
            dive.set(SPINE_PITCH, 30.0);
            dive.set(HEAD_PITCH, 30.0);
            dive.set(FOOT_FLATTEN, 0.5);
            for side in SIDES {
                dive.set_leg(side, Leg::Thigh, 100.0);
                dive.set_leg(side, Leg::Knee, 120.0);
                arm(&mut dive, side, 80.0, 110.0, 10.0, 40.0);
            }
            // Hands down and head tucked as the hips come over.
            let mut tuck = dive;
            tuck.set(HIPS_PITCH, 112.0);
            tuck.set(HIPS_FORWARD, 0.15);
            tuck.set(SPINE_PITCH, 44.0);
            tuck.set(HEAD_PITCH, 40.0);
            for side in SIDES {
                arm(&mut tuck, side, 70.0, 60.0, 20.0, 110.0);
            }
            tuck.set_hips_height(0.62);
            let mut over = dive;
            over.set(HIPS_PITCH, 180.0);
            over.set(HIPS_FORWARD, 0.2);
            over.set(SPINE_PITCH, 50.0);
            over.set(HEAD_PITCH, 40.0);
            over.set(FOOT_FLATTEN, 0.0);
            for side in SIDES {
                over.set_leg(side, Leg::Thigh, 115.0);
                over.set_leg(side, Leg::Knee, 130.0);
                arm(&mut over, side, 70.0, 60.0, 20.0, 110.0);
            }
            over.set_hips_height(0.5);
            // Round onto the seat, the feet coming down under the knees.
            let mut round = over;
            round.set(HIPS_PITCH, 290.0);
            round.set(HIPS_FORWARD, 0.2);
            round.set(SPINE_PITCH, 40.0);
            round.set(FOOT_FLATTEN, 1.0);
            for side in SIDES {
                round.set_leg(side, Leg::Thigh, 80.0);
                round.set_leg(side, Leg::Knee, 130.0);
            }
            round.stand_on_feet();
            let mut land = *guard;
            land.set(HIPS_YAW, 0.0);
            land.set(SPINE_YAW, 0.0);
            land.set(HIPS_PITCH, 378.0);
            land.set(HIPS_FORWARD, 0.14);
            land.set(SPINE_PITCH, 24.0);
            for side in SIDES {
                land.set_leg(side, Leg::Thigh, 100.0);
                land.set_leg(side, Leg::Knee, 125.0);
                arm(&mut land, side, 70.0, 55.0, 12.0, 60.0);
            }
            let mut rise = *guard;
            rise.set(HIPS_PITCH, 366.0);
            rise.set(HIPS_FORWARD, 0.06);
            rise.set(SPINE_PITCH, 12.0);
            for side in SIDES {
                rise.add_leg(side, Leg::Thigh, 30.0);
                rise.add_leg(side, Leg::Knee, 50.0);
            }
            let mut end = *guard;
            end.set(HIPS_PITCH, 360.0);
            let keys = vec![
                (0.0, *guard),
                (0.14, dive),
                (0.24, tuck),
                (0.34, over),
                (0.48, round),
                (0.6, land),
                (0.8, rise),
                (1.0, end),
            ];
            // Its key moment is the landing: back on the feet.
            (keys, 0.6, 1.6)
        }
        DefenseStyle::Brace => {
            let mut brace = *guard;
            brace.set(SPINE_PITCH, 14.0);
            brace.set(HEAD_PITCH, 4.0);
            for side in SIDES {
                brace.add_leg(side, Leg::Thigh, 16.0);
                brace.add_leg(side, Leg::Knee, 32.0);
                brace.add_leg(side, Leg::Abduct, 6.0);
            }
            arm(&mut brace, R, 68.0, 52.0, 20.0, 98.0);
            // A weapon held in both hands stays there, across the body.
            if !guard.holds_grip() {
                arm(&mut brace, L, 66.0, 56.0, 24.0, 102.0);
            }
            let mut hit = brace;
            hit.add(SPINE_PITCH, -6.0);
            hit.add(HIPS_FORWARD, -0.03);
            let keys = vec![
                (0.0, *guard),
                (0.28, brace),
                (0.5, hit),
                (0.68, brace),
                (1.0, *guard),
            ];
            (keys, 0.5, 1.2)
        }
        DefenseStyle::HeavyStagger { dir_xz } => {
            let [x, z] = dir_xz;
            let length = x.hypot(z);
            let (x, z) = if length > 1e-6 {
                (x / length, z / length)
            } else {
                (0.0, -1.0)
            };
            // The foot on the side the body is pushed to catches it; the other stays planted.
            let catching = if x + z > 0.0 { L } else { R };
            let planted = if catching == L { R } else { L };
            let outward = if catching == L { x } else { -x };
            // The blow folds the body away from it...
            let mut reel = *guard;
            reel.add(SPINE_PITCH, 30.0 * z);
            reel.add(SPINE_ROLL, -28.0 * x);
            reel.add(HEAD_PITCH, 22.0 * z);
            reel.add(HEAD_ROLL, -20.0 * x);
            shift_over(&mut reel, planted, 0.05 * x, 0.05 * z);
            for side in SIDES {
                reel.add_arm(side, Arm::Down, -22.0);
                reel.add_arm(side, Arm::Elbow, -12.0);
                reel.add_leg(side, Leg::Knee, 14.0);
                reel.add_leg(side, Leg::Thigh, 7.0);
            }
            // ...it catches itself on a step that way...
            let mut catch = *guard;
            shift_over(&mut catch, planted, 0.17 * x, 0.17 * z);
            catch.add(SPINE_PITCH, 12.0 * z + 8.0);
            catch.add(SPINE_ROLL, -10.0 * x);
            catch.add(HEAD_PITCH, 12.0);
            catch.add_leg(catching, Leg::Thigh, 16.0 * z + 10.0);
            catch.add_leg(catching, Leg::Abduct, 14.0 * outward);
            catch.add_leg(catching, Leg::Knee, 28.0);
            catch.add_leg(planted, Leg::Knee, 10.0);
            for side in SIDES {
                catch.add_arm(side, Arm::Down, -12.0);
            }
            // ...and comes back over its feet.
            let mut gather = *guard;
            shift_over(&mut gather, planted, 0.08 * x, 0.08 * z);
            gather.add(SPINE_PITCH, 8.0);
            gather.add_leg(catching, Leg::Thigh, 8.0 * z);
            gather.add_leg(catching, Leg::Abduct, 7.0 * outward);
            lift_foot(&mut gather, catching);
            let mut stepping = reel.lerp(&catch, 0.5);
            lift_foot(&mut stepping, catching);
            let keys = vec![
                (0.0, *guard),
                (0.14, reel),
                (0.26, stepping),
                (0.42, catch),
                (0.62, catch),
                (0.8, gather),
                (1.0, *guard),
            ];
            (keys, 0.14, 1.3)
        }
        DefenseStyle::Knockdown => {
            let mut reel = *guard;
            reel.set(SPINE_PITCH, -18.0);
            reel.set(HEAD_PITCH, -10.0);
            reel.set(HIPS_FORWARD, -0.08);
            for side in SIDES {
                reel.add_leg(side, Leg::Knee, 16.0);
                arm(&mut reel, side, 60.0, 55.0, -10.0, 40.0);
            }
            // The knees give way under the body going back...
            let mut buckle = reel;
            buckle.set(HIPS_YAW, 0.0);
            buckle.set(SPINE_YAW, 0.0);
            buckle.set(HIPS_PITCH, -12.0);
            buckle.set(HIPS_FORWARD, -0.2);
            buckle.set(SPINE_PITCH, 6.0);
            buckle.set(HEAD_PITCH, 10.0);
            for side in SIDES {
                buckle.set_leg(side, Leg::Thigh, 80.0);
                buckle.set_leg(side, Leg::Knee, 110.0);
                arm(&mut buckle, side, 62.0, 20.0, -10.0, 30.0);
            }
            let rest = supine();
            // ...it sits down hard, the hands thrown back to break the fall...
            let mut sit = rest;
            sit.stand_on_feet();
            sit.set(HIPS_PITCH, -40.0);
            sit.set(HIPS_FORWARD, -0.36);
            sit.set(SPINE_PITCH, 22.0);
            sit.set(HEAD_PITCH, 20.0);
            sit.set(FOOT_FLATTEN, 1.0);
            for side in SIDES {
                sit.set_leg(side, Leg::Thigh, 115.0);
                sit.set_leg(side, Leg::Knee, 146.0);
                sit.set_leg(side, Leg::Foot, 0.0);
                arm(&mut sit, side, 62.0, -32.0, 0.0, 18.0);
            }
            // ...and the back comes down as the feet kick up.
            let mut land = rest;
            land.set(HIPS_PITCH, -80.0);
            land.set(SPINE_PITCH, 8.0);
            land.set(HEAD_PITCH, 12.0);
            for side in SIDES {
                land.set_leg(side, Leg::Thigh, 25.0);
                land.set_leg(side, Leg::Knee, 35.0);
                arm(&mut land, side, 50.0, -8.0, 0.0, 25.0);
            }
            land.set_hips_height(LYING_HIPS_HEIGHT);
            let keys = vec![
                (0.0, *guard),
                (0.14, reel),
                (0.32, buckle),
                (0.5, sit),
                (0.74, land),
                (1.0, rest),
            ];
            (keys, 0.74, 1.5)
        }
        DefenseStyle::GetUpFromBack => {
            let rest = supine();
            // Sitting up, the feet drawn in under the knees, the hands on the ground behind.
            let mut sit = rest;
            sit.stand_on_feet();
            sit.set(HIPS_PITCH, -35.0);
            sit.set(SPINE_PITCH, 28.0);
            sit.set(HEAD_PITCH, 14.0);
            sit.set(FOOT_FLATTEN, 1.0);
            for side in SIDES {
                sit.set_leg(side, Leg::Thigh, 115.0);
                sit.set_leg(side, Leg::Knee, 146.0);
                sit.set_leg(side, Leg::Foot, 0.0);
                arm(&mut sit, side, 75.0, -30.0, 0.0, 15.0);
            }
            // Rocked forward onto the feet in a deep squat.
            let mut squat = *guard;
            squat.set(HIPS_YAW, 0.0);
            squat.set(SPINE_YAW, 0.0);
            squat.set(HIPS_PITCH, 15.0);
            squat.set(HIPS_FORWARD, -0.12);
            squat.set(SPINE_PITCH, 25.0);
            for side in SIDES {
                squat.set_leg(side, Leg::Thigh, 110.0);
                squat.set_leg(side, Leg::Knee, 135.0);
                arm(&mut squat, side, 70.0, 50.0, 6.0, 30.0);
            }
            let mut rise = *guard;
            rise.set(HIPS_PITCH, 8.0);
            rise.set(HIPS_FORWARD, -0.04);
            rise.set(SPINE_PITCH, 16.0);
            for side in SIDES {
                rise.add_leg(side, Leg::Thigh, 45.0);
                rise.add_leg(side, Leg::Knee, 70.0);
            }
            let keys = vec![
                (0.0, rest),
                (0.26, sit),
                (0.52, squat),
                (0.76, rise),
                (1.0, *guard),
            ];
            (keys, 0.52, 2.2)
        }
    }
}

/// A body lying flat on its back: head toward the figure's rear, legs toward its front, arms
/// a little out from its sides.
fn supine() -> Params {
    let mut params = relaxed();
    params.set(HIPS_PITCH, -88.0);
    params.set(HIPS_FORWARD, -0.5);
    params.set(FOOT_FLATTEN, 0.0);
    for side in SIDES {
        params.set_leg(side, Leg::Thigh, 4.0);
        params.set_leg(side, Leg::Knee, 12.0);
        params.set_leg(side, Leg::Abduct, 8.0);
        params.set_leg(side, Leg::Foot, 20.0);
        arm(&mut params, side, 55.0, 0.0, 0.0, 15.0);
    }
    params.set_hips_height(LYING_HIPS_HEIGHT);
    params
}

/// A held state's keys (a loop: the last key is the first) and its duration in seconds.
fn condition(style: ConditionStyle, guard: &Params) -> (Vec<(f32, Params)>, f32) {
    // Two poses traded back and forth.
    let pair = |one: Params, other: Params| vec![(0.0, one), (0.5, other), (1.0, one)];
    match style {
        ConditionStyle::ConcentrationHold => {
            let mut held = *guard;
            held.set(HEAD_PITCH, 4.0);
            arm(&mut held, L, 60.0, 70.0, 15.0, 95.0);
            held.set_arm(L, Arm::Wrist, -20.0);
            let mut breath = held;
            breath.add(SPINE_PITCH, -1.5);
            breath.add_arm(L, Arm::Forward, 4.0);
            breath.add_arm(L, Arm::Down, -3.0);
            (pair(held, breath), 3.0)
        }
        ConditionStyle::DodgeGuard => {
            let mut low = *guard;
            low.set(SPINE_PITCH, 10.0);
            for side in SIDES {
                low.add_leg(side, Leg::Thigh, 14.0);
                low.add_leg(side, Leg::Knee, 28.0);
            }
            arm(&mut low, R, 62.0, 45.0, 18.0, 100.0);
            arm(&mut low, L, 62.0, 50.0, 20.0, 105.0);
            let (mut left, mut right) = (low, low);
            left.add(HIPS_SIDE, 0.05);
            left.add(HIPS_ROLL, 2.0);
            left.add_leg(L, Leg::Knee, 8.0);
            left.add(HEAD_YAW, 5.0);
            right.add(HIPS_SIDE, -0.05);
            right.add(HIPS_ROLL, -2.0);
            right.add_leg(R, Leg::Knee, 8.0);
            right.add(HEAD_YAW, -5.0);
            (pair(left, right), 1.3)
        }
        ConditionStyle::ProneHold => {
            let (_, _, rest) = collapse_keys(guard);
            let mut breath = rest;
            breath.add(SPINE_PITCH, -2.0);
            breath.add(HEAD_PITCH, 2.0);
            (pair(rest, breath), 4.0)
        }
        ConditionStyle::SupineHold => {
            let rest = supine();
            let mut breath = rest;
            breath.add(SPINE_PITCH, -2.0);
            for side in SIDES {
                breath.add_arm(side, Arm::Down, -2.0);
            }
            (pair(rest, breath), 4.0)
        }
        ConditionStyle::ProneCrawl => {
            let (_, _, mut base) = collapse_keys(guard);
            base.set(HEAD_PITCH, -40.0);
            // One arm reaches while the other has pulled, the opposite knee drawn up.
            let reach = |lead: Side, trail: Side| {
                let mut params = base;
                // Both arms lie on the ground: the leading one reaches past the head, the
                // other has pulled back with its elbow out and its hand by the shoulder. The
                // upper arms are turned so the elbows fold along the ground.
                for (side, lowered, elbow) in [(lead, -62.0, 28.0), (trail, -8.0, 118.0)] {
                    arm(&mut params, side, lowered, 0.0, 0.0, elbow);
                    params.set_arm(side, Arm::Twist, -90.0);
                }
                params.set_leg(trail, Leg::Thigh, 4.0);
                params.set_leg(trail, Leg::Knee, 8.0);
                // The drawn-up knee goes out to the side along the ground, not under the body.
                let turn = if lead == L { 1.0 } else { -1.0 };
                params.set_leg(lead, Leg::Thigh, 0.0);
                params.set_leg(lead, Leg::Abduct, 45.0);
                params.set_leg(lead, Leg::Twist, 85.0 * turn);
                params.set_leg(lead, Leg::Knee, 80.0);
                params.set(SPINE_ROLL, 6.0 * turn);
                params.set(HIPS_YAW, -6.0 * turn);
                params.set(HEAD_YAW, 8.0 * turn);
                params.set_hips_height(LYING_HIPS_HEIGHT + 0.03);
                params
            };
            (pair(reach(L, R), reach(R, L)), 1.6)
        }
        ConditionStyle::StunnedSway => {
            let mut dazed = *guard;
            dazed.set(HIPS_YAW, 0.0);
            dazed.set(SPINE_YAW, 0.0);
            dazed.set(SPINE_PITCH, 10.0);
            dazed.set(HEAD_PITCH, 22.0);
            for side in SIDES {
                arm(&mut dazed, side, 78.0, 6.0, 0.0, 14.0);
            }
            let sway = |side_m: f32, forward_m: f32, roll: f32, pitch: f32| {
                let mut params = dazed;
                params.add(HIPS_SIDE, side_m);
                params.add(HIPS_FORWARD, forward_m);
                params.add(SPINE_ROLL, roll);
                params.add(HEAD_ROLL, 1.6 * roll);
                params.add(HEAD_YAW, roll);
                params.add(SPINE_PITCH, pitch);
                params.add(HEAD_PITCH, pitch);
                params.add_leg(L, Leg::Knee, 6.0 + roll.max(0.0));
                params.add_leg(R, Leg::Knee, 6.0 + (-roll).max(0.0));
                params
            };
            let first = sway(0.04, 0.0, 6.0, 0.0);
            let keys = vec![
                (0.0, first),
                (0.25, sway(0.0, 0.03, 1.0, 6.0)),
                (0.5, sway(-0.04, 0.0, -7.0, 1.0)),
                (0.75, sway(0.0, -0.03, -1.0, -5.0)),
                (1.0, first),
            ];
            (keys, 3.2)
        }
        ConditionStyle::Cower => {
            let mut shrunk = *guard;
            shrunk.set(SPINE_PITCH, 26.0);
            shrunk.set(SPINE_YAW, 14.0);
            shrunk.set(HEAD_PITCH, 18.0);
            shrunk.set(HEAD_YAW, 25.0);
            shrunk.set(HIPS_FORWARD, -0.06);
            for side in SIDES {
                shrunk.add_leg(side, Leg::Thigh, 30.0);
                shrunk.add_leg(side, Leg::Knee, 55.0);
            }
            arm(&mut shrunk, R, 45.0, 80.0, 30.0, 125.0);
            arm(&mut shrunk, L, 50.0, 85.0, 34.0, 130.0);
            let mut tremble = shrunk;
            tremble.add(SPINE_PITCH, 2.0);
            tremble.add(HEAD_YAW, 3.0);
            for side in SIDES {
                tremble.add_arm(side, Arm::Down, 3.0);
                tremble.add_leg(side, Leg::Knee, 3.0);
            }
            (pair(shrunk, tremble), 0.5)
        }
        ConditionStyle::RestrainedStruggle => {
            let mut bound = *guard;
            bound.set(HIPS_YAW, 0.0);
            bound.set(SPINE_PITCH, 4.0);
            for side in SIDES {
                arm(&mut bound, side, 84.0, -6.0, 0.0, 8.0);
            }
            let strain = |turn: f32| {
                let mut params = bound;
                params.set(SPINE_YAW, 16.0 * turn);
                params.set(SPINE_ROLL, 6.0 * turn);
                params.set(HEAD_YAW, -20.0 * turn);
                params.set(HEAD_PITCH, -4.0 - 6.0 * turn);
                params.add(HIPS_SIDE, 0.02 * turn);
                params.add_arm(L, Arm::ClavicleRaise, 6.0 * turn.max(0.0));
                params.add_arm(R, Arm::ClavicleRaise, 6.0 * (-turn).max(0.0));
                params.add_leg(L, Leg::Knee, 6.0 * turn.max(0.0));
                params.add_leg(R, Leg::Knee, 6.0 * (-turn).max(0.0));
                params
            };
            (pair(strain(1.0), strain(-1.0)), 1.4)
        }
    }
}

/// A utility move's keys, key-moment share and duration in seconds at medium weight.
fn utility(style: UtilityStyle, guard: &Params) -> Keys {
    match style {
        UtilityStyle::Stabilize => {
            // Down on the rear knee, the lead foot planted.
            let mut kneel = *guard;
            kneel.set(HIPS_YAW, 0.0);
            kneel.set(SPINE_YAW, 0.0);
            kneel.set(SPINE_PITCH, 24.0);
            kneel.set(HEAD_PITCH, 22.0);
            kneel.set_leg(L, Leg::Thigh, 95.0);
            kneel.set_leg(L, Leg::Knee, 115.0);
            kneel.set_leg(R, Leg::Thigh, -8.0);
            kneel.set_leg(R, Leg::Knee, 115.0);
            kneel.set_leg(R, Leg::Foot, 30.0);
            arm(&mut kneel, R, 80.0, 55.0, 15.0, 25.0);
            arm(&mut kneel, L, 80.0, 50.0, 15.0, 30.0);
            let mut tend = kneel;
            tend.add(SPINE_PITCH, 5.0);
            tend.add_arm(R, Arm::Forward, 10.0);
            tend.add_arm(R, Arm::Elbow, 22.0);
            tend.add_arm(L, Arm::Elbow, -12.0);
            let keys = vec![
                (0.0, *guard),
                (0.22, kneel),
                (0.4, tend),
                (0.56, kneel),
                (0.72, tend),
                (1.0, *guard),
            ];
            (keys, 0.4, 2.8)
        }
        UtilityStyle::DrinkPotion => {
            let mut belt = *guard;
            belt.set(HEAD_PITCH, 12.0);
            arm(&mut belt, L, 78.0, 10.0, 20.0, 62.0);
            let mut drink = *guard;
            drink.set(SPINE_PITCH, -6.0);
            drink.set(HEAD_PITCH, -22.0);
            arm(&mut drink, L, 50.0, 70.0, 35.0, 140.0);
            let mut drain = drink;
            drain.add(HEAD_PITCH, -8.0);
            drain.add_arm(L, Arm::Forward, 10.0);
            let mut lower = *guard;
            arm(&mut lower, L, 70.0, 40.0, 20.0, 80.0);
            let keys = vec![
                (0.0, *guard),
                (0.2, belt),
                (0.44, drink),
                (0.64, drain),
                (0.82, lower),
                (1.0, *guard),
            ];
            (keys, 0.44, 1.9)
        }
        UtilityStyle::PickUp => {
            let mut crouch = *guard;
            crouch.set(SPINE_PITCH, 36.0);
            crouch.set(HEAD_PITCH, 10.0);
            crouch.set_leg(L, Leg::Thigh, 88.0);
            crouch.set_leg(L, Leg::Knee, 112.0);
            crouch.set_leg(R, Leg::Thigh, 62.0);
            crouch.set_leg(R, Leg::Knee, 118.0);
            arm(&mut crouch, R, 86.0, 46.0, 5.0, 8.0);
            arm(&mut crouch, L, 70.0, 40.0, 10.0, 60.0);
            let mut take = crouch;
            take.add_arm(R, Arm::Elbow, 26.0);
            take.add(SPINE_PITCH, -6.0);
            let keys = vec![(0.0, *guard), (0.38, crouch), (0.54, take), (1.0, *guard)];
            (keys, 0.38, 1.4)
        }
        UtilityStyle::Interact => {
            let mut reach = *guard;
            reach.set(SPINE_YAW, -12.0);
            arm(&mut reach, L, 84.0, 80.0, 5.0, 20.0);
            lead_step(&mut reach, 0.3);
            let mut pull = *guard;
            pull.set(SPINE_YAW, 4.0);
            arm(&mut pull, L, 72.0, 45.0, 10.0, 96.0);
            lead_step(&mut pull, 0.1);
            let keys = vec![(0.0, *guard), (0.34, reach), (0.6, pull), (1.0, *guard)];
            (keys, 0.34, 1.1)
        }
        UtilityStyle::HelpPoint => {
            let mut point = *guard;
            point.set(SPINE_YAW, -8.0);
            point.set(HEAD_YAW, -38.0);
            arm(&mut point, L, 88.0, 88.0, 0.0, 4.0);
            let mut mark = point;
            mark.set(HEAD_YAW, 0.0);
            mark.add_arm(L, Arm::Forward, 6.0);
            let mut nod = mark;
            nod.set(HEAD_PITCH, 10.0);
            nod.set(HEAD_YAW, -20.0);
            let keys = vec![
                (0.0, *guard),
                (0.28, point),
                (0.5, mark),
                (0.72, nod),
                (1.0, *guard),
            ];
            (keys, 0.28, 1.5)
        }
        UtilityStyle::Search => {
            let mut left = *guard;
            left.set(SPINE_YAW, 20.0);
            left.set(SPINE_PITCH, 8.0);
            left.set(HEAD_YAW, 55.0);
            let mut left_low = left;
            left_low.set(HEAD_PITCH, 16.0);
            left_low.add(SPINE_PITCH, 6.0);
            let mut right = *guard;
            right.set(SPINE_YAW, -24.0);
            right.set(SPINE_PITCH, 12.0);
            right.set(HEAD_YAW, -52.0);
            right.set(HEAD_PITCH, 14.0);
            let mut right_far = right;
            right_far.set(HEAD_PITCH, -6.0);
            right_far.add(HEAD_YAW, -8.0);
            let keys = vec![
                (0.0, *guard),
                (0.22, left),
                (0.42, left_low),
                (0.66, right),
                (0.84, right_far),
                (1.0, *guard),
            ];
            (keys, 0.42, 2.8)
        }
        UtilityStyle::Taunt => {
            let mut breath = *guard;
            breath.set(SPINE_PITCH, 10.0);
            arm(&mut breath, R, 65.0, 30.0, 15.0, 100.0);
            arm(&mut breath, L, 65.0, 30.0, 15.0, 100.0);
            let mut roar = *guard;
            roar.set(HIPS_YAW, 0.0);
            roar.set(SPINE_YAW, 0.0);
            roar.set(SPINE_PITCH, -14.0);
            roar.set(HEAD_PITCH, -18.0);
            arm(&mut roar, R, 50.0, 40.0, -30.0, 60.0);
            arm(&mut roar, L, 50.0, 40.0, -30.0, 60.0);
            for side in SIDES {
                roar.add_leg(side, Leg::Abduct, 6.0);
                roar.add_leg(side, Leg::Knee, 14.0);
                roar.add_leg(side, Leg::Thigh, 7.0);
            }
            let mut shake = roar;
            shake.set(SPINE_YAW, 8.0);
            shake.add(HEAD_PITCH, 4.0);
            let keys = vec![
                (0.0, *guard),
                (0.22, breath),
                (0.42, roar),
                (0.58, shake),
                (0.74, roar),
                (1.0, *guard),
            ];
            (keys, 0.42, 1.8)
        }
    }
}

/// The kneel, the forward fall and the prone rest of a collapse.
fn collapse_keys(guard: &Params) -> (Params, Params, Params) {
    let mut kneel = *guard;
    kneel.set(SPINE_PITCH, 22.0);
    kneel.set(HEAD_PITCH, 20.0);
    kneel.set(HIPS_YAW, 0.0);
    kneel.set(SPINE_YAW, 0.0);
    kneel.set(FOOT_FLATTEN, 0.6);
    for side in SIDES {
        kneel.set_leg(side, Leg::Thigh, 10.0);
        kneel.set_leg(side, Leg::Knee, 110.0);
        arm(&mut kneel, side, 80.0, 10.0, 0.0, 20.0);
    }
    let mut fall = kneel;
    fall.set(HIPS_PITCH, 50.0);
    fall.set(HIPS_FORWARD, 0.2);
    fall.set(SPINE_PITCH, 10.0);
    fall.set(FOOT_FLATTEN, 0.3);
    for side in SIDES {
        fall.set_leg(side, Leg::Thigh, 30.0);
        fall.set_leg(side, Leg::Knee, 70.0);
        arm(&mut fall, side, 85.0, 100.0, 10.0, 30.0);
    }
    let mut prone = relaxed().plus(&posture_delta(Posture::Prone));
    prone.set(HIPS_FORWARD, 0.45);
    for side in SIDES {
        prone.set_leg(side, Leg::Knee, 10.0);
    }
    (kneel, fall, prone)
}

/// The protective pose a ragdoll's muscles reach for (see `ragdoll/reflex.rs`). Only the joints
/// between bodies matter: the hips' own turn and travel are the physics'.
pub(crate) fn protective_pose(pose: ProtectivePose) -> StandardPose {
    let mut params = relaxed();
    match pose {
        ProtectivePose::Relaxed => {}
        // Forearms up before the face, chin tucked, knees soft.
        ProtectivePose::Guard => {
            params.set(SPINE_PITCH, 22.0);
            params.set(HEAD_PITCH, 24.0);
            for side in SIDES {
                params.set_leg(side, Leg::Thigh, 18.0);
                params.set_leg(side, Leg::Knee, 30.0);
                arm(&mut params, side, 40.0, 75.0, 34.0, 140.0);
            }
        }
        // Arms out ahead with the wrists back, head up, knees soft to take the landing.
        ProtectivePose::Brace => {
            params.set(SPINE_PITCH, 10.0);
            params.set(HEAD_PITCH, -18.0);
            for side in SIDES {
                params.set_leg(side, Leg::Thigh, 28.0);
                params.set_leg(side, Leg::Knee, 40.0);
                arm(&mut params, side, 50.0, 70.0, 0.0, 18.0);
                params.set_arm(side, Arm::Wrist, -35.0);
            }
        }
        // Lying on a side: a fetal ball, knees to the chest, forearms over the head.
        ProtectivePose::CurlSide => {
            params.set(SPINE_PITCH, 40.0);
            params.set(HEAD_PITCH, 36.0);
            for side in SIDES {
                params.set_leg(side, Leg::Thigh, 105.0);
                params.set_leg(side, Leg::Knee, 128.0);
                arm(&mut params, side, 45.0, 95.0, 38.0, 145.0);
            }
        }
        // Lying on the back: knees drawn half up, forearms crossed over the face, chin tucked.
        ProtectivePose::CurlBack => {
            params.set(SPINE_PITCH, 20.0);
            params.set(HEAD_PITCH, 28.0);
            params.set_leg(L, Leg::Thigh, 70.0);
            params.set_leg(L, Leg::Knee, 95.0);
            params.set_leg(R, Leg::Thigh, 45.0);
            params.set_leg(R, Leg::Knee, 70.0);
            for side in SIDES {
                params.set_leg(side, Leg::Abduct, 8.0);
                arm(&mut params, side, 45.0, 95.0, 40.0, 140.0);
            }
        }
        // Face down: legs long with one knee drawn a little out to the side, elbows out beside
        // the head and hands over it (never under the chest, where they would prop it up), face
        // turned aside off the ground.
        ProtectivePose::CurlFront => {
            params.set(SPINE_PITCH, 4.0);
            params.set(HEAD_PITCH, -12.0);
            params.set(HEAD_YAW, 50.0);
            params.set_leg(L, Leg::Thigh, 30.0);
            params.set_leg(L, Leg::Abduct, 22.0);
            params.set_leg(L, Leg::Knee, 50.0);
            params.set_leg(R, Leg::Thigh, 2.0);
            params.set_leg(R, Leg::Abduct, 6.0);
            params.set_leg(R, Leg::Knee, 8.0);
            for side in SIDES {
                arm(&mut params, side, 15.0, 20.0, 10.0, 140.0);
            }
        }
    }
    params.build()
}

/// A body writhing in pain on the ground, `time_s` into it, `face_down` being how fully it lies
/// on its front, from none to all. Each arm turns between clutching the belly and covering the
/// head, each leg between drawn up and pushed out, and the back, head and hips arch, roll and
/// turn, every part on its own pair of unrelated slow rhythms so the motion never visibly
/// repeats. The writhing builds over its first 0.8 s; face down the legs move less and the trunk
/// twists, so the body tends to roll onto its side rather than push itself up onto its knees.
pub(crate) fn writhe_pose(time_s: f32, face_down: f32) -> StandardPose {
    // A value from 0 to 1 following two sine rhythms (in hertz) from `phase`.
    let wave = |slow: f32, fast: f32, phase: f32| {
        let mixed =
            (TAU * slow * time_s + phase).sin() + 0.6 * (TAU * fast * time_s + 1.7 * phase).sin();
        0.5 + 0.5 * mixed / 1.6
    };
    let swing = |slow: f32, fast: f32, phase: f32| 2.0 * wave(slow, fast, phase) - 1.0;
    let lerp = |from: f32, to: f32, share: f32| from + (to - from) * share;
    let face_down = face_down.clamp(0.0, 1.0);
    let rest = relaxed();
    let mut params = rest;
    params.set(SPINE_PITCH, lerp(4.0, 34.0, wave(0.35, 0.83, 0.0)));
    params.set(SPINE_ROLL, 18.0 * swing(0.27, 0.61, 1.1) + 25.0 * face_down);
    params.set(SPINE_YAW, 12.0 * swing(0.31, 0.73, 2.3));
    params.set(HEAD_PITCH, lerp(-15.0, 30.0, wave(0.5, 1.1, 0.4)));
    params.set(HEAD_YAW, 35.0 * swing(0.22, 0.57, 3.0));
    params.set(HEAD_ROLL, 15.0 * swing(0.4, 0.9, 1.9));
    for (side, arm_phase, leg_phase) in [(L, 0.0, 0.7), (R, 2.4, 3.6)] {
        // From clutching the belly (0) to covering the head (1).
        let reach = wave(0.45, 1.05, arm_phase);
        arm(
            &mut params,
            side,
            lerp(70.0, 40.0, reach),
            lerp(45.0, 100.0, reach),
            lerp(55.0, 30.0, reach),
            lerp(115.0, 145.0, reach),
        );
        params.set_arm(side, Arm::Wrist, 25.0 * swing(0.9, 1.7, arm_phase));
        // From pushed out (0) to drawn up (1); face down the legs only stir.
        let draw = wave(0.38, 0.95, leg_phase) * (1.0 - 0.7 * face_down);
        params.set_leg(side, Leg::Thigh, lerp(8.0, 85.0, draw));
        params.set_leg(side, Leg::Knee, lerp(12.0, 120.0, draw));
        params.set_leg(
            side,
            Leg::Abduct,
            6.0 + 10.0 * wave(0.29, 0.7, leg_phase + 1.0),
        );
        params.set_leg(side, Leg::Foot, 20.0 * swing(0.8, 1.6, leg_phase));
    }
    let build = smoothstep((time_s / 0.8).clamp(0.0, 1.0));
    Params::weighted(&[(&rest, 1.0 - build), (&params, build)]).build()
}

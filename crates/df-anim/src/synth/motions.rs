//! The synthesizer's motions: the weapon-aware guard, the idle loop, the gaits, held postures
//! and head tracking, and the keyed one-shot actions, each as body parameters over its phase.
mod attack;
mod condition;
mod defense;
mod gait;
mod idle;
mod ragdoll;
mod spell;
mod stance;
mod utility;

pub(crate) use ragdoll::{protective_pose, writhe_pose};

use df_rig::{Quat, StandardBone, StandardPose};

use self::attack::{attack, attack_id};
use self::condition::{condition, condition_id};
use self::defense::{defense, defense_id};
use self::gait::{Gait, gait_id};
use self::idle::Idle;
use self::spell::{spell, spell_id};
use self::stance::{
    GRIP_STEADY_S, Jitter, PRONE_CRAWL_HIP_HEIGHTS_PER_S, guard, posture_delta, relaxed,
};
use self::utility::{utility, utility_id};
use super::params::{HEAD_PITCH, HEAD_YAW, Params, SPINE_YAW, keyed};
use super::{AnimKind, ConditionStyle, SynthRequest};
use crate::body::BodyProportions;
use crate::foot_placement::{FootPhase, FootPhases};
use crate::retime::WeightClass;

/// A motion ready to sample (see the module).
pub(in crate::synth) struct Motion {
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
    pub(in crate::synth) fn for_request(request: &SynthRequest) -> Self {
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

    pub(in crate::synth) fn id(&self) -> &'static str {
        self.id
    }

    pub(in crate::synth) fn duration_s(&self) -> f32 {
        self.duration_s
    }

    pub(in crate::synth) fn looping(&self) -> bool {
        self.looping
    }

    pub(in crate::synth) fn impact_share(&self) -> Option<f32> {
        self.impact_share
    }

    pub(in crate::synth) fn planted_speed(&self) -> Option<f32> {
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

    pub(in crate::synth) fn pose_at(&self, share: f32) -> StandardPose {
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

    pub(in crate::synth) fn foot_phases(&self, share: f32) -> Option<FootPhases> {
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

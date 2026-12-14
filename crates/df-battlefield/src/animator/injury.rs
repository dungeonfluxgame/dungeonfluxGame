//! Additive fatigue on the standard rig before retargeting and grounding.
use super::{X, Z, about, ease};
use crate::hud_format::{CRITICAL_SHARE, WOUNDED_SHARE};
use crate::motion_driver::{MotionFetch, MotionLibrary};
use df_anim::{FootPhase, FootPhases};
use df_rig::{Quat, StandardBone, StandardClip, StandardPose};
use std::f32::consts::TAU;
use std::sync::Arc;

const TORSO: [StandardBone; 3] = [
    StandardBone::Spine,
    StandardBone::Chest,
    StandardBone::UpperChest,
];
const TAKE_MS: f64 = 5200.;

fn hp_share((hp, maximum): (i64, i64)) -> f64 {
    if hp > 0 && maximum > 0 {
        hp as f64 / maximum as f64
    } else {
        1.
    }
}

/// Only the movement relative to the first frame. Keep both shoulders on
/// the same frame and discard root, legs, grip and head direction.
fn torso_motion(clip: &StandardClip, progress: f32) -> [Quat; 3] {
    let rest = &clip.poses()[0];
    let sample = clip.sample(progress * clip.duration_s(), false);
    // Each take may end in a different posture. Ease back to the guard
    // at both ends, with at most 4.5 degrees of change across the spine.
    let envelope = ease(5. * progress.min(1. - progress));
    TORSO.map(|bone| {
        let delta = sample.rotation(bone) * rest.rotation(bone).inverse();
        let angle = Quat::IDENTITY.angle_to(delta);
        let share = (1.5_f32.to_radians() / angle.max(0.001)).min(0.7);
        Quat::IDENTITY.slerp(delta, envelope * share)
    })
}

#[derive(Default)]
pub(crate) struct Injury {
    last_ms: Option<(f64, f64)>,
    strain: f32,
    phase: f32,
    load: f32,
    idle: Option<(u64, Option<Arc<StandardClip>>)>,
    target_torso: [Quat; 3],
    torso: [Quat; 3],
}

impl Injury {
    /// Called only at rest, before apply. Select by actor and breath clock,
    /// so frame rate and file arrival order never decide which take plays.
    pub(crate) fn prepare_idle(
        &mut self,
        vitals: (i64, i64),
        offset_ms: f64,
        clock_ms: f64,
        library: &MotionLibrary,
        requests: &mut Vec<MotionFetch>,
    ) {
        if hp_share(vitals) > WOUNDED_SHARE {
            return;
        }
        let cycle = (clock_ms + offset_ms).max(0.) / TAKE_MS;
        let variation = (offset_ms as u64).wrapping_add(cycle as u64);
        if self.idle.as_ref().is_none_or(|(id, _)| *id != variation) {
            match library.pained_idle(variation) {
                Ok(clip) => self.idle = Some((variation, clip)),
                Err(request) => {
                    requests.push(request);
                    return;
                }
            }
        }
        if let Some((_, Some(clip))) = &self.idle {
            self.target_torso = torso_motion(clip, cycle.fract() as f32);
        }
    }

    pub(crate) fn apply(
        &mut self,
        pose: &mut StandardPose,
        vitals: (i64, i64),
        free: bool,
        gait: Option<FootPhases>,
        offset_ms: f64,
        (now_ms, breath_ms): (f64, f64),
    ) {
        let previous = self.last_ms.replace((now_ms, breath_ms));
        let dt = match previous {
            Some((was, breath)) if now_ms >= was => {
                // Pausing freezes a step or attack. Only idle breathing runs on.
                let extra = if free && gait.is_none() {
                    breath_ms - breath
                } else {
                    0.
                };
                ((now_ms - was + extra) * 0.001).clamp(0., 0.1) as f32
            }
            _ => {
                self.strain = 0.;
                self.load = 0.;
                self.torso = [Quat::IDENTITY; 3];
                self.phase = (offset_ms * 0.003) as f32;
                0.
            }
        };
        let share = hp_share(vitals);
        let target = if share > WOUNDED_SHARE {
            0.
        } else {
            let depth = ((WOUNDED_SHARE - share) / (WOUNDED_SHARE - CRITICAL_SHARE)) as f32;
            0.34 + 0.66 * ease(depth)
        };
        if free {
            self.strain += (target - self.strain) * (1. - (-dt * 6.).exp());
        } else {
            // Fade out during the wind-up. Let the authored pose own contact.
            self.strain = (self.strain - dt / 0.12).max(0.);
        }
        let target_torso = std::mem::take(&mut self.target_torso);
        if self.strain < 0.001 {
            self.load = 0.;
            self.torso = [Quat::IDENTITY; 3];
            return;
        }
        let side = if offset_ms as u64 & 1 == 0 { 1. } else { -1. };
        let support = gait.map(|feet| if side > 0. { feet.left } else { feet.right });
        let weight = match support {
            Some(FootPhase::Stance { progress }) => (progress * std::f32::consts::PI).sin(),
            _ => 0.,
        };
        self.load += (weight - self.load) * (1. - (-dt * 26.).exp());
        self.phase = (self.phase + TAU * dt * (0.37 + 0.34 * self.strain)) % TAU;
        let breath = self.phase.sin() + 0.24 * (2. * self.phase).sin();
        let limp = self.load * ease((self.strain - 0.44) / 0.56);
        let lean = self.strain * (0.19 - 0.056 * breath) + 0.054 * limp;
        let roll = side * (0.053 * self.strain + 0.14 * limp);
        use StandardBone::{Chest, Head, Neck, Spine};
        pose.turn(Spine, about(Z, roll * 0.62) * about(X, lean * 0.56));
        pose.turn(Chest, about(Z, roll * 0.38) * about(X, lean * 0.44));
        pose.turn(Neck, about(Z, -roll * 0.61) * about(X, -lean * 0.48));
        pose.turn(
            Head,
            about(X, 0.032 * self.strain * (self.phase - 0.41).sin()),
        );
        // Fade a late arrival in and an interrupted take out. The existing
        // strain envelope also removes it before a blow makes contact.
        let mix = 1. - (-dt * 12.).exp();
        for (i, bone) in TORSO.into_iter().enumerate() {
            if self.torso[i] != Quat::IDENTITY || target_torso[i] != Quat::IDENTITY {
                self.torso[i] = self.torso[i].slerp(target_torso[i], mix);
                pose.turn(bone, Quat::IDENTITY.slerp(self.torso[i], self.strain));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use StandardBone::{Chest, LeftFoot, LeftHand, RightFoot, RightHand, Spine};

    fn library(takes: usize) -> MotionLibrary {
        let clips: Vec<_> = (0..takes)
            .map(|variant| {
                serde_json::json!({
                    "id": format!("pain{variant}"), "file": format!("pain{variant}.json"),
                    "kind": "stance", "move": "pained_idle", "variant": variant,
                    "fit": {"trunk_pitch_deg": 0.0},
                    "source": {"model":"test", "prompt":"test", "seed":0, "licence":"test"}
                })
            })
            .collect();
        let index = serde_json::json!({"format": df_anim::MOTION_DATABASE_FORMAT, "clips": clips});
        MotionLibrary::from_index(index.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn wounded_idle_requests_only_one_take_by_actor_and_clock() {
        let mut layer = Injury::default();
        let mut requests = Vec::new();
        let db = library(3);
        assert!(db.missing_for_figure(None).is_empty());
        for vitals in [(0, 80), (40, 0), (41, 80)] {
            layer.prepare_idle(vitals, 0., 0., &db, &mut requests);
        }
        assert!(requests.is_empty());
        for (offset, time, id) in [
            (0., 0., "pain0"),
            (0., TAKE_MS, "pain1"),
            (1., TAKE_MS, "pain2"),
        ] {
            layer.prepare_idle((40, 80), offset, time, &db, &mut requests);
            assert_eq!(requests.len(), 1);
            assert_eq!(requests.pop().unwrap().id, id);
        }
        assert!(library(0).pained_idle(0).unwrap().is_none());
    }

    #[test]
    fn relative_take_preserves_contacts_and_fades_out_for_actions() {
        let mut db = library(1);
        let mut first = StandardPose::REST;
        first.turn(Spine, about(X, 0.4));
        let mut end = first.clone();
        for bone in StandardBone::ALL {
            end.turn(bone, about(Z, 1.));
        }
        end.set_hips_travel(X);
        // The database closes stances onto the first frame. Put the
        // strain at the midpoint, with a full return to the initial pose.
        let clip =
            StandardClip::from_poses("pain0", 0.5, vec![first.clone(), end, first], None).unwrap();
        assert_eq!(torso_motion(&clip, 1.), [Quat::IDENTITY; 3]);
        db.insert("pain0", clip.to_json().as_bytes()).unwrap();
        let mut requests = Vec::new();
        let mut layer = Injury::default();
        let mut plain = Injury::default();
        for n in 0..=30 {
            let now = f64::from(n) * 100.;
            let idle = n <= 26;
            if idle {
                layer.prepare_idle((1, 80), 0., now, &db, &mut requests);
            }
            let mut pose = StandardPose::REST;
            let mut base = StandardPose::REST;
            layer.apply(&mut pose, (1, 80), idle, None, 0., (now, 0.));
            plain.apply(&mut base, (1, 80), idle, None, 0., (now, 0.));
            assert_eq!(pose.hips_travel(), base.hips_travel());
            for bone in StandardBone::ALL {
                if !TORSO.contains(&bone) {
                    assert_eq!(pose.rotation(bone), base.rotation(bone));
                } else if n == 26 {
                    let change = pose
                        .rotation(bone)
                        .angle_to(base.rotation(bone))
                        .to_degrees();
                    assert!((1.4..1.51).contains(&change), "{bone:?}: {change}");
                }
            }
            if n >= 28 {
                assert_eq!(pose, StandardPose::REST);
            }
        }
        assert!(requests.is_empty());
    }

    fn sample(hp: i64, gait: Option<FootPhases>) -> StandardPose {
        let mut layer = Injury::default();
        let mut pose = StandardPose::REST;
        for n in 0..=60 {
            pose = StandardPose::REST;
            layer.apply(
                &mut pose,
                (hp, 80),
                true,
                gait,
                0.,
                (f64::from(n) * 1000. / 30., 0.),
            );
        }
        pose
    }

    #[test]
    fn hp_cutoffs_change_the_guard_without_moving_the_contacts() {
        let fresh = sample(41, None);
        let wounded = sample(40, None);
        let critical = sample(20, None);
        assert_eq!(fresh, StandardPose::REST);
        let angle = |pose: &StandardPose| pose.rotation(Spine).angle_to(Quat::IDENTITY);
        assert!(angle(&wounded) > 0.02);
        assert!(angle(&critical) > angle(&wounded) * 1.5);
        assert_eq!(critical.hips_travel(), fresh.hips_travel());
        for bone in [LeftFoot, RightFoot, LeftHand, RightHand] {
            assert_eq!(critical.rotation(bone), fresh.rotation(bone));
        }
    }

    #[test]
    fn critical_limp_biases_only_one_support_beat() {
        let stance = FootPhase::Stance { progress: 0.5 };
        let swing = FootPhase::Swing { progress: 0.5 };
        let left = sample(
            8,
            Some(FootPhases {
                left: stance,
                right: swing,
            }),
        );
        let right = sample(
            8,
            Some(FootPhases {
                left: swing,
                right: stance,
            }),
        );
        assert!(left.rotation(Spine).angle_to(right.rotation(Spine)) > 0.075);
        assert_eq!(sample(8, None), right);
    }

    #[test]
    fn an_injured_chest_breathes_and_yields_to_action_then_healing() {
        let mut layer = Injury::default();
        let mut pose = StandardPose::REST;
        let mut last = Quat::IDENTITY;
        let mut motion = 0.;
        for n in 0..=120 {
            pose = StandardPose::REST;
            layer.apply(
                &mut pose,
                (1, 80),
                true,
                None,
                385.,
                (f64::from(n) * 1000. / 30., 0.),
            );
            let chest = pose.rotation(Chest);
            if n > 60 {
                motion += chest.angle_to(last);
            }
            last = chest;
        }
        assert!(motion > 0.075);
        let mut action = StandardPose::REST;
        layer.apply(&mut action, (1, 80), false, None, 385., (4030., 0.));
        let angle = |p: &StandardPose| p.rotation(Spine).angle_to(Quat::IDENTITY);
        assert!(angle(&action) > 0. && angle(&action) < angle(&pose));
        let mut paused = StandardPose::REST;
        layer.apply(&mut paused, (1, 80), false, None, 385., (4030., 800.));
        assert_eq!(action, paused);
        let mut release = StandardPose::REST;
        layer.apply(&mut release, (1, 80), false, None, 385., (4130., 800.));
        assert_eq!(release, StandardPose::REST);
        for n in 1..=75 {
            pose = StandardPose::REST;
            layer.apply(
                &mut pose,
                (if n < 20 { 1 } else { 80 }, 80),
                true,
                None,
                385.,
                (4130. + f64::from(n) * 1000. / 30., 800.),
            );
        }
        assert_eq!(pose, StandardPose::REST);
    }
}

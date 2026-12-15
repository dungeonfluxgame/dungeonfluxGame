//! Stance and landing state for one rendered combatant. The machine supplies
//! foot phases, the grid supplies terrain, and only the final skinned sole
//! touching the floor can emit a boot sound or a puff.
use crate::{animator::Footing, motion::Travel};
use df_anim::{FootPhase, FootPhases, FootPlacementEngine, FootPlacementFrame};
use df_rig::{IkPose, IkSolver, Mat4, StandardBone, Transform, Vec3};

const FEET: [StandardBone; 2] = [StandardBone::LeftFoot, StandardBone::RightFoot];

#[derive(Clone, Copy, Debug)]
pub struct Plant {
    pub at: [f32; 3],
    pub right: bool,
    pub running: bool,
}

#[derive(Default)]
pub struct Stride {
    engine: Option<FootPlacementEngine>,
    last: Option<(f64, f64, Vec3)>,
    planted: [bool; 2],
    pending: [bool; 2],
    last_step: Option<(f64, usize, Vec3)>,
    previous: [Option<Vec3>; 2],
    orientation: [Option<df_rig::Quat>; 2],
    toes: [Option<df_rig::Quat>; 2],
    contact: [Option<(usize, Vec3)>; 2],
    ended_at: Option<f64>,
}

fn ankles(frame: &FootPlacementFrame<'_>, worlds: &[Mat4]) -> [Option<Vec3>; 2] {
    FEET.map(|b| {
        frame
            .profile
            .node(b)
            .and_then(|node| worlds.get(node))
            .map(|w| frame.figure_placed.transform_point(w.translation()))
    })
}

impl Stride {
    /// Until a motion database has streamed in, infer support from the
    /// retargeted clip. A low ankle still travelling forward is in swing.
    pub fn phases(
        &mut self,
        frame: FootPlacementFrame<'_>,
        worlds: &[Mat4],
        height: f32,
    ) -> FootPhases {
        let points = ankles(&frame, worlds);
        let low = points
            .iter()
            .flatten()
            .map(|p| p.y)
            .fold(f32::INFINITY, f32::min);
        let front = frame
            .figure_placed
            .transform_vector(Vec3::new(0., 0., 1.))
            .normalized()
            .unwrap_or(Vec3::UP);
        let [left, right] = std::array::from_fn(|i| {
            let Some(point) = points[i] else {
                return FootPhase::Swing { progress: 0.5 };
            };
            let forward = self.previous[i]
                .is_some_and(|last| (point - last).dot(front) > frame.dt_s * height * 0.65);
            if !forward && point.y - low < height * 0.038 {
                FootPhase::Stance { progress: 0.5 }
            } else {
                FootPhase::Swing { progress: 0.5 }
            }
        });
        self.previous = points;
        FootPhases { left, right }
    }

    #[allow(clippy::too_many_arguments, reason = "borrows pose and contacts")]
    pub fn solve(
        &mut self,
        mut frame: FootPlacementFrame<'_>,
        now_ms: f64,
        travel: Travel,
        locals: &mut Vec<Transform>,
        worlds: &mut Vec<Mat4>,
        ik: &dyn IkSolver,
        footing: &Footing,
        height: f32,
        ground: Vec3,
    ) -> (Mat4, Option<Plant>) {
        let restart = self.last.is_none_or(|(start, at, p)| {
            start != travel.started_ms
                || now_ms < at
                || now_ms - at > 200.
                || (ground - p).length() > height.max(1.)
        });
        let dt = self.last.map_or(0., |(_, at, _)| {
            ((now_ms - at) * 0.001).clamp(0., 0.1) as f32
        });
        if restart {
            self.engine = Some(FootPlacementEngine::new(Default::default()));
            self.pending = [false; 2];
            self.planted = [true; 2];
            self.last_step = None;
            self.orientation = [None; 2];
            self.toes = [None; 2];
            self.contact = [None; 2];
            self.ended_at = None;
        }
        let settle_s = if travel.ended {
            let since = *self.ended_at.get_or_insert(now_ms);
            let t = ((now_ms - since) / 260.0).clamp(0.0, 1.0) as f32;
            t * t * (3.0 - 2.0 * t)
        } else {
            self.ended_at = None;
            0.0
        };
        // Snapshot the raw (pre-stride) ankle world positions so stopping smoothly eases out
        // of the stride lock into the grounded idle stance with zero handoff jolt.
        let raw_ankles = ankles(&frame, worlds);
        self.last = Some((travel.started_ms, now_ms, ground));
        frame.dt_s = dt;
        // A gait blend can briefly reclassify a newly grounded sole as
        // swinging. Keep its contact through that first weight transfer,
        // unless the root has already travelled out of the support zone.
        if let Some((time, side, start)) = self.last_step
            && self.planted[side]
            && !travel.ended
            && now_ms - time < 75.
            && (ground - start).length() < height * 0.13
        {
            let phase = if side == 0 {
                &mut frame.phases.left
            } else {
                &mut frame.phases.right
            };
            if !phase.is_stance() {
                *phase = FootPhase::Stance { progress: 0.5 };
            }
        }
        let report = self
            .engine
            .get_or_insert_with(|| FootPlacementEngine::new(Default::default()))
            .solve(frame, locals, worlds);
        // Retargeted ankle and toe heights can differ from the actual boot
        // by several centimetres. Apply the existing hull correction last.
        // During support preserve the ankle's world rotation as well as
        // position, or the foot pivots about the ankle and the heel slides.
        let mut changed = false;
        let root = frame.figure_placed.rotation_quat();
        let mut settled_rot = [None; 2];
        for (i, foot) in [report.left, report.right].into_iter().enumerate() {
            let Some(node) = frame.profile.node(FEET[i]) else {
                continue;
            };
            let Some(parent) = frame.rig.parent(node) else {
                continue;
            };
            let current = (root * worlds[node].rotation_quat()).normalized();
            if foot.planted {
                let held = self.orientation[i].get_or_insert(current);
                let target_rot = if settle_s > 0.0 {
                    // Blend smoothly toward the floor-aligned idle ankle rotation so the handoff
                    // to `sole_contact::fit` at the end of settling has zero rotation jump.
                    let ankle_world = frame
                        .figure_placed
                        .transform_point(worlds[node].translation());
                    let sample = frame.terrain.sample(ankle_world.x, ankle_world.z);
                    let normal = sample.normal.normalized().unwrap_or(Vec3::UP);
                    let idle_rot = if normal.y < 0.9999 && normal.y > 0.5 {
                        (df_rig::Quat::from_to(Vec3::UP, normal) * current).normalized()
                    } else {
                        current
                    };
                    let blended = (*held).slerp(idle_rot, settle_s);
                    settled_rot[i] = Some(blended);
                    blended
                } else {
                    *held
                };
                locals[node].rotation =
                    ((root * worlds[parent].rotation_quat()).inverse() * target_rot).normalized();
                // Keep the toe joint from curling against the held sole.
                let toe = [StandardBone::LeftToes, StandardBone::RightToes][i];
                if let Some(joint) = frame.profile.node(toe) {
                    let raw_toe = locals[joint].rotation;
                    let held_toe = *self.toes[i].get_or_insert(raw_toe);
                    locals[joint].rotation = if settle_s > 0.0 {
                        held_toe.slerp(raw_toe, settle_s)
                    } else {
                        held_toe
                    };
                }
                changed = true;
            } else {
                self.contact[i] = None;
                self.toes[i] = None;
                self.orientation[i] = None;
            }
        }
        if changed {
            frame.rig.world_matrices(locals, worlds);
        }
        let mut pose = IkPose {
            rig: frame.rig,
            profile: frame.profile,
            locals,
            worlds,
            placed: frame.figure_placed,
        };
        // Measure each boot independently, rejecting discontinuities in
        // scanned terrain. The free leg must never pull the planted one
        // down, and during a run both boots can legitimately leave the floor.
        let gaps = |pose: &IkPose<'_>| {
            let mut gaps = [f32::INFINITY; 2];
            for probe in footing.support.iter().take_while(|p| p.leg.is_some()) {
                let p = pose.placed.transform_point(probe.position(pose.worlds));
                let i = usize::from(probe.leg == Some(df_rig::LegSide::Right));
                let floor = frame.terrain.sample(p.x, p.z).height_y_m;
                let floor = if (floor - ground.y).abs() < height * 0.29 {
                    floor
                } else {
                    ground.y
                };
                gaps[i] = gaps[i].min(p.y - floor);
            }
            gaps
        };
        let gap = gaps(&pose);
        let mut targets = [None; 2];
        let mut drop = 0f32;
        for (i, foot) in [report.left, report.right].into_iter().enumerate() {
            let Some(node) = pose.profile.node(FEET[i]) else {
                continue;
            };
            if !gap[i].is_finite() {
                continue;
            }
            let ankle = pose.placed.transform_point(pose.worlds[node].translation());
            let target = if foot.planted {
                let (tx, tz) = if settle_s > 0.0
                    && let Some(raw) = raw_ankles[i]
                {
                    (
                        foot.target_ankle.x + (raw.x - foot.target_ankle.x) * settle_s,
                        foot.target_ankle.z + (raw.z - foot.target_ankle.z) * settle_s,
                    )
                } else {
                    (foot.target_ankle.x, foot.target_ankle.z)
                };
                Vec3::new(tx, ankle.y + 0.004 * (1.0 - settle_s) - gap[i], tz)
            } else {
                ankle + Vec3::UP * (height * 0.022 - gap[i]).max(0.)
            };
            targets[i] = Some(target);
            if !foot.planted {
                continue;
            }
            let (upper, lower) = if i == 0 {
                (StandardBone::LeftUpperLeg, StandardBone::LeftLowerLeg)
            } else {
                (StandardBone::RightUpperLeg, StandardBone::RightLowerLeg)
            };
            let (Some(hip), Some(knee)) = (pose.profile.node(upper), pose.profile.node(lower))
            else {
                continue;
            };
            let hip = pose.placed.transform_point(pose.worlds[hip].translation());
            let knee = pose.placed.transform_point(pose.worlds[knee].translation());
            let reach = ((hip - knee).length() + (knee - ankle).length()) * 0.985;
            let delta = hip - target;
            let allowed = (reach * reach - delta.x * delta.x - delta.z * delta.z)
                .max(0.)
                .sqrt();
            drop = drop.min(allowed - delta.y);
        }
        pose.placed.0[13] += drop.max(-height * 0.09);
        for (i, target) in targets.into_iter().enumerate() {
            let Some(target) = target else {
                continue;
            };
            let side = if i == 0 {
                df_rig::LegSide::Left
            } else {
                df_rig::LegSide::Right
            };
            let pole = pose
                .placed
                .transform_vector(Vec3::new(0., 0., 1.))
                .normalized()
                .unwrap_or(Vec3::UP);
            ik.solve_leg(
                &mut pose,
                target,
                pole,
                df_rig::LegIkConfig {
                    side,
                    ..Default::default()
                },
            );
            // Re-apply the blended floor-aligned world foot rotation after leg IK during settle
            // so `solve_leg` shin rotation does not pop the boot angle back before handoff.
            if let Some(want_rot) = settled_rot[i]
                && let Some(node) = pose.profile.node(FEET[i])
                && let Some(parent) = pose.rig.parent(node)
            {
                let parent_world = (root * pose.worlds[parent].rotation_quat()).normalized();
                pose.locals[node].rotation = (parent_world.inverse() * want_rot).normalized();
                pose.worlds[node] = pose.worlds[parent] * pose.locals[node].matrix();
                let toe = [StandardBone::LeftToes, StandardBone::RightToes][i];
                if let Some(joint) = pose.profile.node(toe)
                    && pose.rig.parent(joint) == Some(node)
                {
                    pose.worlds[joint] = pose.worlds[node] * pose.locals[joint].matrix();
                }
            }
        }
        // A sole may cross a contour as the ankle moves laterally.
        // Recheck the skin after the turn and lift only a buried foot.
        let gap = gaps(&pose);
        for (i, &clearance) in gap.iter().enumerate() {
            if clearance >= -0.0005 {
                continue;
            }
            let Some(node) = pose.profile.node(FEET[i]) else {
                continue;
            };
            let ankle = pose.placed.transform_point(pose.worlds[node].translation());
            let side = if i == 0 {
                df_rig::LegSide::Left
            } else {
                df_rig::LegSide::Right
            };
            let pole = pose.placed.rotation_quat().rotate(Vec3::new(0., 0., 1.));
            let correction = (0.003 - clearance).min(height * 0.06);
            ik.solve_leg(
                &mut pose,
                ankle + Vec3::UP * correction,
                pole,
                df_rig::LegIkConfig {
                    side,
                    ..Default::default()
                },
            );
        }
        // Some soles blend weights from the shin. Even a stationary ankle
        // can then drag the lowest part of the boot as the knee bends.
        for (i, foot) in [report.left, report.right].into_iter().enumerate() {
            if !foot.planted || settle_s > 0.0 {
                if settle_s > 0.0 {
                    self.contact[i] = None;
                }
                continue;
            }
            let side = if i == 0 {
                df_rig::LegSide::Left
            } else {
                df_rig::LegSide::Right
            };
            let sample = |index: usize| {
                pose.placed
                    .transform_point(footing.support[index].position(pose.worlds))
            };
            if let Some((index, anchor)) = self.contact[i] {
                let Some(node) = pose.profile.node(FEET[i]) else {
                    continue;
                };
                // Re-measure the same weighted skin point after solving.
                // Shin influence leaves a residual on large rigs. Stop at
                // submillimetre error or if the knee is already at its limit.
                // Allow a re-acquired ankle goal on a tight turn to
                // recover the original contact before the next toe-off.
                let mut previous = height * 0.06;
                for _ in 0..2 {
                    let skin = pose
                        .placed
                        .transform_point(footing.support[index].position(pose.worlds));
                    let delta = anchor - skin;
                    let correction = Vec3::new(delta.x, 0., delta.z);
                    let error = correction.length();
                    if error < 0.00018 || error >= previous {
                        break;
                    }
                    previous = error;
                    let ankle = pose.placed.transform_point(pose.worlds[node].translation());
                    let pole = pose
                        .placed
                        .transform_vector(Vec3::new(0., 0., 1.))
                        .normalized()
                        .unwrap_or(Vec3::UP);
                    ik.solve_leg(
                        &mut pose,
                        ankle + correction,
                        pole,
                        df_rig::LegIkConfig {
                            side,
                            ..Default::default()
                        },
                    );
                }
            } else {
                self.contact[i] = footing
                    .support
                    .iter()
                    .take_while(|s| s.leg.is_some())
                    .enumerate()
                    .filter(|(_, s)| s.leg == Some(side))
                    .map(|(index, _)| (index, sample(index)))
                    .min_by(|(_, a), (_, b)| a.y.total_cmp(&b.y));
            }
        }
        let gap = gaps(&pose);
        frame.figure_placed = pose.placed;
        let points = ankles(&frame, pose.worlds);
        let mut step = None;
        for (i, foot) in [report.left, report.right].into_iter().enumerate() {
            let was = std::mem::replace(&mut self.planted[i], foot.planted);
            if !foot.planted {
                self.pending[i] = false;
                continue;
            }
            self.pending[i] |= !was;
            if !self.pending[i] || gap[i] > 0.022 || restart {
                continue;
            }
            self.pending[i] = false;
            if self
                .last_step
                .is_some_and(|(last, side, _)| now_ms - last < if side == i { 175. } else { 84. })
            {
                continue;
            }
            let Some(point) = points[i] else {
                continue;
            };
            let floor = frame.terrain.sample(point.x, point.z).height_y_m;
            step = Some(Plant {
                at: [point.x, floor, point.z],
                right: i == 1,
                running: travel.speed_m_s > 2.5,
            });
            self.last_step = Some((now_ms, i, ground));
        }
        (pose.placed, step)
    }
}

#[cfg(test)]
#[test]
fn shipped_boot_hulls_hold_position_and_emit_only_grounded_contacts() {
    use crate::animator::{figure_matrix, footing};
    use crate::motion_driver_tests::{FRAME_MS, Fixture, input};
    use crate::{animator::Pace, figures::Pose, models::AnimState};
    use df_rig::{IkBackend, Vec3, WeaponClass};
    for name in [
        "wren",
        "lyra",
        "goblin",
        "berserker",
        "ogre",
        "knight",
        "bram",
        "bandit_captain",
    ] {
        let mut f = Fixture::for_character(Some(name));
        for backend in [IkBackend::Native, IkBackend::Keel] {
            for (state, speed) in [(AnimState::Walk, 1.4f32), (AnimState::Run, 2.85f32)] {
                let mut anim = f.driven(Some(WeaponClass::TwoHandedBlade));
                let p = &f.profile;
                let rig = &f.model.rig;
                let h = f.height_m;
                let feet = footing(&f.model, p);
                let scale = h / feet.height;
                let (mut locals, mut worlds) = (vec![], vec![]);
                let mut old: Vec<Vec3> = Vec::new();
                let mut metrics = Vec::new();

                let mut stride = Stride::default();
                let mut steps = 0;
                let mut max_lock = 0_f32;
                for i in 0..150 {
                    let now = i as f64 * FRAME_MS;
                    let moving = i >= 30;
                    let travel = (i - 30).max(0) as f32 / 30. * speed;
                    let pace = moving.then_some(Pace {
                        state,
                        step_ms: 1524. / speed as f64,
                        rate: 1.,
                    });
                    anim.update(&f.manifest, &f.clips, &input(Pose::Standing, pace), now);
                    let pose = anim.pose(&f.clips, &f.bind, now);
                    p.pose_locals(rig, &pose, &mut locals);
                    rig.world_matrices(&locals, &mut worlds);
                    let base = Vec3::new(0., 0., travel);
                    let placed = figure_matrix(base.to_array(), 0., scale, &feet, 0.);
                    let frame = FootPlacementFrame {
                        rig,
                        profile: p,
                        pose: &pose,
                        figure_placed: placed,
                        terrain: &df_anim::FlatSurface { height_y_m: 0. },
                        phases: anim.gait_phases().unwrap_or(FootPhases::STANDING),
                        dt_s: 1. / 30.,
                        stride_scale: 1.,
                        off_feet: false,
                    };
                    let t = Travel {
                        started_ms: 1000.,
                        distance_m: travel,
                        speed_m_s: speed,
                        ended: false,
                    };
                    let (placed, step) = if moving {
                        stride.solve(
                            frame,
                            now,
                            t,
                            &mut locals,
                            &mut worlds,
                            backend.solver(),
                            &feet,
                            h,
                            base,
                        )
                    } else {
                        (placed, None)
                    };
                    for (index, anchor) in stride.contact.into_iter().flatten() {
                        let v = placed.transform_point(feet.support[index].position(&worlds));
                        max_lock = max_lock.max((v.x - anchor.x).hypot(v.z - anchor.z));
                    }
                    if let Some(step) = step {
                        steps += 1;
                        assert_eq!(step.running, state == AnimState::Run);
                        assert_eq!(step.at[1], 0.);
                        let boot = feet
                            .support
                            .iter()
                            .filter(|s| {
                                s.leg
                                    == Some(if step.right {
                                        df_rig::LegSide::Right
                                    } else {
                                        df_rig::LegSide::Left
                                    })
                            })
                            .map(|s| placed.transform_point(s.position(&worlds)).y)
                            .fold(f32::INFINITY, f32::min);
                        assert!(boot.abs() < 0.023, "{name} {state:?} landing {boot}");
                    }
                    let points = feet
                        .support
                        .iter()
                        .take_while(|s| s.leg.is_some())
                        .map(|s| placed.transform_point(s.position(&worlds)))
                        .collect::<Vec<_>>();
                    if moving && i >= 32 {
                        let (index, low) = points
                            .iter()
                            .enumerate()
                            .min_by(|(a, x), (b, y)| {
                                (x.y + old[*a].y).total_cmp(&(y.y + old[*b].y))
                            })
                            .unwrap();
                        let rise = low.y.max(old[index].y);
                        let delta = *low - old[index];
                        let drag = delta.x.hypot(delta.z) * 1000.;

                        if rise < 0.016 && low.y.min(old[index].y) > -0.012 {
                            metrics.push(drag);
                        }
                    }
                    old = points;
                }
                assert!(
                    steps >= 5 && metrics.len() >= 28,
                    "{name} {state:?} lacked contacts"
                );
                metrics.sort_by(f32::total_cmp);
                let median = metrics[metrics.len() / 2];
                let p90 = metrics[metrics.len() * 9 / 10];
                assert!(
                    max_lock < 0.0006,
                    "{name} {state:?} sole lock drifted {max_lock} m"
                );
                assert!(
                    median < 1.5 && p90 < 4.5,
                    "{name} {state:?} {backend:?} slid {median}/{p90} mm"
                );
            }
        }
    }
}

#[cfg(test)]
#[test]
fn diagonal_ramp_turn_braking_and_teleport_preserve_step_timing() {
    use crate::{
        animator::{Pace, figure_matrix, footing},
        figures::Pose,
        models::AnimState,
        motion::Walk,
        motion_driver_tests::{FRAME_MS, Fixture, input},
    };
    use df_anim::{RampSurface, TerrainSurface};
    use df_rig::{IkBackend, WeaponClass};

    for (name, slope_rad, yaw_rad, backend) in [
        ("lyra", 0.07, 0., IkBackend::Native),
        ("wren", 0.18, -0.85, IkBackend::Keel),
        ("ogre", 0.22, 0.37, IkBackend::Keel),
        ("berserker", -0.21, 1.24, IkBackend::Keel),
    ] {
        let mut f = Fixture::for_character(Some(name));
        let terrain = RampSurface { slope_rad, yaw_rad };
        let mut lowest = 0_f32;
        let mut slide = 0_f32;
        let ground = |x: f32, z: f32| [x, terrain.sample(x, z).height_y_m, z];
        let route = Walk::along(
            ground(0., 0.),
            &[
                ground(0., 1.5),
                ground(1.5, 3.),
                ground(3., 3.),
                ground(4.5, 3.),
            ],
            1000.,
        )
        .travel_on_grid(450., 1.5);
        let mut anim = f.driven(Some(WeaponClass::TwoHandedBlade));
        let mut stride = Stride::default();
        let (rig, p) = (&f.model.rig, &f.profile);
        let hull = footing(&f.model, p);
        let height = f.height_m;
        let scale = height / hull.height;
        let mut landings: Vec<f64> = vec![];
        let mut speeds = Vec::new();
        let (mut locals, mut worlds) = (vec![], vec![]);
        for i in 0..=(route.finished_ms() / FRAME_MS).ceil() as usize {
            let now = FRAME_MS * i as f64;
            let travel = route.travel_frame(now - FRAME_MS, now);
            let moving = route.moving(now).then_some(Pace {
                state: AnimState::Run,
                step_ms: 450.,
                rate: 1.,
            });
            let mut state = input(Pose::Standing, moving);
            state.heading = route.heading(now).unwrap();
            anim.update_travel(&f.manifest, &f.clips, &state, now, travel.map(|t| (t, 1.5)));
            let Some(t) = travel else {
                continue;
            };
            speeds.push(anim.engine_speed_m_s());
            assert!((t.speed_m_s - anim.engine_speed_m_s()).abs() < 0.01);
            let pose = anim.pose(&f.clips, &f.bind, now);
            p.pose_locals(rig, &pose, &mut locals);
            rig.world_matrices(&locals, &mut worlds);
            let base = route.at(now);
            let placed = figure_matrix(base, anim.heading().unwrap(), scale, &hull, 0.);
            let mut frame = FootPlacementFrame {
                rig,
                profile: p,
                pose: &pose,
                figure_placed: placed,
                terrain: &terrain,
                phases: FootPhases::STANDING,
                dt_s: 1. / 30.,
                stride_scale: 1.,
                off_feet: false,
            };
            frame.phases = anim
                .gait_phases()
                .unwrap_or_else(|| stride.phases(frame, &worlds, height));
            let (solved, step) = stride.solve(
                frame,
                now,
                t,
                &mut locals,
                &mut worlds,
                backend.solver(),
                &hull,
                height,
                Vec3::from_array(base),
            );
            for probe in hull.support.iter().take_while(|p| p.leg.is_some()) {
                let v = solved.transform_point(probe.position(&worlds));
                lowest = lowest.min(v.y - terrain.sample(v.x, v.z).height_y_m);
            }
            for (index, anchor) in stride.contact.into_iter().flatten() {
                let v = solved.transform_point(hull.support[index].position(&worlds));
                let drift = (v.x - anchor.x).hypot(v.z - anchor.z);
                slide = slide.max(drift);
            }
            if let Some(step) = step {
                assert!(landings.last().is_none_or(|last| now - last >= 84.));
                landings.push(now);
                let side = if step.right {
                    df_rig::LegSide::Right
                } else {
                    df_rig::LegSide::Left
                };
                let gap = hull
                    .support
                    .iter()
                    .filter(|probe| probe.leg == Some(side))
                    .map(|probe| {
                        let v = solved.transform_point(probe.position(&worlds));
                        v.y - terrain.sample(v.x, v.z).height_y_m
                    })
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    gap.abs() <= 0.023,
                    "contact at {now} ms off terrain by {gap} m"
                );
            }
            if t.ended {
                let jump = Vec3::from_array(ground(12., 0.));
                frame.figure_placed = figure_matrix(jump.to_array(), 0., scale, &hull, 0.);
                let (solved, step) = stride.solve(
                    frame,
                    now + FRAME_MS,
                    t,
                    &mut locals,
                    &mut worlds,
                    backend.solver(),
                    &hull,
                    height,
                    jump,
                );
                assert!(step.is_none());
                assert!(FEET.iter().all(|&bone| {
                    (solved.transform_point(worlds[p.node(bone).unwrap()].translation()) - jump)
                        .length()
                        < 1.
                }));
            }
        }
        assert!(
            slide < 0.0006,
            "{name} skidded {slide} m during the ramp turn"
        );
        assert!(
            lowest > -0.0015 * height,
            "{name} penetrated slope by {} m",
            -lowest
        );
        assert!(landings.len() >= 5, "{landings:?}");
        assert!(speeds[0] < 0.1 && *speeds.last().unwrap() < 0.1);
        assert!(speeds.iter().any(|&v| (1.1..1.6).contains(&v)));
        assert!(speeds.iter().any(|&v| (1.9..2.4).contains(&v)));
        assert!(speeds.iter().any(|&v| v > 2.9));
    }
}

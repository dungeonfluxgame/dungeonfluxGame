use super::*;
use crate::{
    animator::{Role, figure_matrix, footing, ground_lift, plant_standing_feet},
    figures::Pose,
    models::AnimState,
    motion_driver::CueMoment,
    motion_driver_tests::{Fixture, cue, input},
};
use df_rig::{IkBackend, WeaponClass};

#[test]
fn attack_clips_do_not_drag_the_skinned_supporting_boot() {
    check_boot_contact(0.);
}

#[test]
fn a_trailing_boot_clears_a_cross_slope_during_the_attack_and_return() {
    check_boot_contact(0.13);
    check_boot_contact(-0.13);
}

fn check_boot_contact(slope: f32) {
    use WeaponClass::*;
    for (name, class, key, motion, state, distance) in [
        (
            "ogre",
            Some(TwoHandedHafted),
            Some("two_handed_hafted"),
            "heavy",
            AnimState::MeleeHeavy,
            0.30,
        ),
        (
            "goblin",
            Some(Dagger),
            Some("dagger"),
            "thrust",
            AnimState::Melee,
            1.45,
        ),
        (
            "berserker",
            Some(OneHandedBlade),
            Some("one_handed_blade"),
            "strike_right_to_left",
            AnimState::Melee,
            0.44,
        ),
        (
            "wren",
            Some(Polearm),
            Some("polearm"),
            "thrust",
            AnimState::MeleeHeavy,
            1.61,
        ),
        (
            "wren",
            Some(Bow),
            Some("bow"),
            "loose",
            AnimState::Ranged,
            0.,
        ),
        (
            "goblin",
            Some(Thrown),
            Some("thrown"),
            "overhand_throw",
            AnimState::Thrown,
            0.,
        ),
        (
            "berserker",
            Some(Staff),
            Some("staff"),
            "counter_gesture",
            AnimState::Cast,
            0.,
        ),
        ("ogre", None, None, "jab", AnimState::Melee, 0.19),
    ] {
        if slope != 0. && distance == 0. {
            continue;
        }
        let floor = |x: f32, _: f32| slope * (x - 2.);
        let mut f = Fixture::for_character(Some(name));
        f.model.repair_skin(&f.profile);
        let sole = footing(&f.model, &f.profile);
        let h = f.height_m;
        let scale = h / sole.height;
        for backend in [IkBackend::Native, IkBackend::Keel] {
            let ik = backend.solver();
            let mut animator = f.driven(class);
            let (mut locals, mut worlds) = (vec![], vec![]);
            let mut figure = input(Pose::Standing, None);
            figure.heading = 0.5;
            let mut feet = AttackFeet::default();
            let mut checks = Contacts::default();
            let mut lost_lift = 0f32;
            let mut support_error = 0f32;
            let mut swing_samples = 0;
            let mut observed = false;
            let mut released = false;
            for frame in -30..=176 {
                let now = 1000. + f64::from(frame) * 1000. / 30.;
                if frame == 0 {
                    let moment = CueMoment {
                        at_ms: now,
                        now_ms: now,
                        role: Some(Role::Actor),
                        fallback: Some((state, 1)),
                        act_release_ms: Some(700.),
                    };
                    animator.cue(f.fitted(&cue(1, motion, key), &moment));
                }
                animator.update(&f.manifest, &f.clips, &figure, now);
                let pose = animator.pose(&f.clips, &f.bind, now);
                if frame < 0 {
                    continue;
                }
                let rig = &f.model.rig;
                f.profile.pose_locals(rig, &pose, &mut locals);
                rig.world_matrices(&locals, &mut worlds);
                plant_standing_feet(ik, rig, &f.profile, &mut locals, &mut worlds, &sole);
                let delta = frame as f32 / 30. - 0.70;
                let direction = Vec3::new(0.5f32.sin(), 0., 0.5f32.cos());
                observed |= animator.cued_move() == Some(motion);
                let attacking = distance > 0. && delta < Advance::return_s(class);
                let step = if attacking {
                    Advance::attack(delta, direction * (distance * h), h, class)
                } else {
                    Advance::default()
                };
                let air = step.offsets.map(|offset| offset.y > 0.0001);
                let ground = Vec3::new(2., 0., -3.) + step.root;
                let base =
                    ground + Vec3::UP * (ground_lift(&f.profile, &worlds, &sole, false) * scale);
                let placed = figure_matrix(base.to_array(), figure.heading, scale, &sole, 0.);
                let mut legs = IkPose {
                    rig,
                    profile: &f.profile,
                    locals: &mut locals,
                    worlds: &mut worlds,
                    placed,
                };
                let home = ground - step.root;
                let active = feet.engaged(
                    now,
                    home,
                    h,
                    animator.state(),
                    attacking || animator.waiting_draw(&f.manifest, now).is_some(),
                    animator.cued_move().is_some(),
                );
                if !active && slope != 0. && swing_samples > 0 {
                    break;
                }
                if !active && checks.planted > 0 {
                    fit(ik, &mut legs, &sole, h, ground.y, |_, _| 0., [0.; 2]);
                    let ankles = SIDES.map(|(_, bone, _)| {
                        legs.placed.transform_point(
                            legs.worlds[legs.profile.node(bone).unwrap()].translation(),
                        )
                    });
                    for (at, previous) in ankles.into_iter().zip(checks.ankles) {
                        let jump = (at - previous).length();
                        assert!(jump < 0.008, "{name} {motion} idle handoff jumped {jump} m");
                    }
                    released = true;
                    break;
                }
                if !active {
                    continue;
                }
                let arc = feet.plant(ik, &mut legs, &sole, h, &step, &floor);
                fit(ik, &mut legs, &sole, h, ground.y, floor, arc);
                if slope != 0. {
                    for (i, (_, rise)) in probes(&legs, &sole, ground.y, h, &floor)
                        .into_iter()
                        .enumerate()
                    {
                        let arc = step.offsets[i].y;
                        if arc > 0.005 {
                            swing_samples += 1;
                            lost_lift = lost_lift.max(arc + rise);
                        } else if arc == 0. && attacking {
                            support_error = support_error.max(rise.abs());
                        }
                    }
                    continue;
                }
                let air = std::array::from_fn(|i| {
                    air[i] || feet.settling[i] > 0. && feet.settling[i] < 1.
                });
                checks.measure(&legs, &sole, air, h);
            }
            if slope != 0. {
                eprintln!(
                    "SWING {name} {motion} {backend:?} slope={slope} samples={swing_samples} \
                     lost={lost_lift:.5}m support={support_error:.5}m"
                );
                assert!(swing_samples >= 12 && lost_lift < 0.004);
                assert!(support_error < 0.003, "support gap {support_error} m");
                continue;
            }
            eprintln!(
                "{name} {motion} {backend:?} h={h:.2} planted={} slide={:.5}m cumulative={:.5}m \
                 gap={:.5}m",
                checks.planted, checks.worst, checks.drift, checks.gap
            );
            assert!(observed, "did not play {motion}");
            assert!(released, "{motion} never returned to guard");
            assert!(
                checks.planted >= 30 && checks.tracked > checks.planted / 2,
                "{name} {motion} missing contacts"
            );
            assert!(
                checks.gap < 0.003,
                "{name} {motion} floor error {} m",
                checks.gap
            );
            assert!(
                checks.worst < 0.005 && checks.drift < 0.008,
                "{name} {motion} slip {} m, drift {} m",
                checks.worst,
                checks.drift
            );
        }
    }
}

#[test]
fn a_stalled_impact_keeps_the_same_boot_until_release() {
    for h in [1.1, 1.85, 3.55] {
        let mut feet = AttackFeet::default();
        let home = Vec3::new(-2.3, -0.15, 3.9);
        assert!(feet.engaged(8170., home, h, AnimState::MeleeHeavy, true, true));
        feet.boots[0] = Some(Boot {
            ankle: home,
            contact: (24, Vec3::ZERO),
            rotation: df_rig::Quat::IDENTITY,
            toe: None,
        });
        assert!(feet.engaged(8403.7, home, h, AnimState::MeleeHeavy, true, true));
        assert_eq!(feet.boots[0].unwrap().contact.0, 24);
        assert!(feet.engaged(8900., home, h, AnimState::MeleeHeavy, true, true));
        assert!(feet.boots[0].is_none());
    }
}

#[test]
fn returning_to_guard_drops_old_anchors_after_a_seek_move_or_fall() {
    use AnimState::*;
    let home = Vec3::ZERO;
    for (time, offset, state) in [
        (960., 0., Idle),
        (1400., 0., Idle),
        (1033., 1.5, Idle),
        (1033., 0., Down),
        (1033., 0., Walk),
    ] {
        let mut feet = AttackFeet::default();
        assert!(feet.engaged(1000., home, 1.8, Melee, false, true));
        assert!(!feet.engaged(time, Vec3::new(offset, 0., 0.), 1.8, state, false, false));
        assert!(feet.last.is_none());
    }
}

#[derive(Default)]
struct Contacts {
    previous: Vec<Option<(Vec3, Vec3)>>,
    worst: f32,
    drift: f32,
    gap: f32,
    planted: usize,
    ankles: [Vec3; 2],
    tracked: usize,
}

impl Contacts {
    fn measure(&mut self, legs: &IkPose<'_>, sole: &Footing, air: [bool; 2], height: f32) {
        assert!(!air[0] || !air[1]);
        self.ankles = SIDES.map(|(_, bone, _)| {
            legs.placed
                .transform_point(legs.worlds[legs.profile.node(bone).unwrap()].translation())
        });
        self.previous.resize(sole.support.len(), None);
        for (index, p) in sole
            .support
            .iter()
            .take_while(|p| p.leg.is_some())
            .enumerate()
        {
            let side = usize::from(p.leg == Some(LegSide::Right));
            let v = legs.placed.transform_point(p.position(legs.worlds));
            // Track the same weighted skin vertex while it stays in
            // contact, within 4 mm of the 4 mm sole clearance.
            if air[side] || v.y > 0.008 {
                self.previous[index] = None;
                continue;
            }
            if self.previous[index].is_some() {
                self.tracked += 1;
            }
            let (first, prev) = self.previous[index].get_or_insert((v, v));
            let horizontal = |d: Vec3| d.x.hypot(d.z);
            self.worst = self.worst.max(horizontal(v - *prev));
            self.drift = self.drift.max(horizontal(v - *first));
            *prev = v;
        }
        for (i, (y, _)) in probes(legs, sole, 0., height, &|_, _| 0.)
            .into_iter()
            .enumerate()
        {
            if !air[i] {
                self.planted += 1;
                self.gap = self.gap.max((y - 0.004).abs());
            }
        }
    }
}

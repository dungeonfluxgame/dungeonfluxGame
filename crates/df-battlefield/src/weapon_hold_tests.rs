use df_rig::{
    ArmSide, Mat4, RiggedModel, StandardBone, Transform, Vec3, WeaponClass, WeaponSocket,
};

use crate::animator::{Animator, FigureInput, Pace, Role, figure_matrix, footing};
use crate::figures::Pose;
use crate::models::AnimState;
use crate::motion_driver::CueMoment;
use crate::motion_driver_tests::{FRAME_MS, Fixture, cue, input, models_folder};
use crate::weapon_hold::{
    FigureHands, FigureHolds, HeldPose, HoldRequest, PosedRig, closed_skin, finger_closing,
    held_bow_string,
};
use crate::weapons::{ResolvedWeapon, WeaponManifest, WeaponSlotKind};

/// How long the hand-over from the manifest's clips to the machine is given, in milliseconds.
const HANDED_OVER_MS: f64 = 400.0;

/// A shipped figure as the page draws it, with the shipped weapons: what the hold is given.
struct Body {
    fixture: Fixture,
    /// The model with its skin repaired, as the page skins it.
    model: RiggedModel,
    hands: FigureHands,
    weapons: WeaponManifest,
    locals: Vec<Transform>,
    worlds: Vec<Mat4>,
    placed: Mat4,
    watch: Option<[f32; 3]>,
    rest_phase: Option<f64>,
}

impl Body {
    fn new() -> Self {
        Self::from_fixture(Fixture::new())
    }

    fn from_fixture(fixture: Fixture) -> Self {
        let mut model = fixture.model.clone();
        model.repair_skin(&fixture.profile);
        let footing = footing(&model, &fixture.profile);
        let scale = fixture.height_m / footing.height;
        let hands = FigureHands::measure(&model, &fixture.profile, &fixture.convention, scale);
        assert!(
            hands.of(ArmSide::Right).is_some() && hands.of(ArmSide::Left).is_some(),
            "both hands of the shipped figure are measured"
        );
        let weapons: WeaponManifest = serde_json::from_slice(
            &std::fs::read(models_folder().join("../weapons/manifest.json")).expect("the weapons"),
        )
        .expect("the weapons manifest parses");
        Self {
            placed: figure_matrix([0.0; 3], 0.0, scale, &footing, 0.0),
            fixture,
            model,
            hands,
            weapons,
            locals: Vec::new(),
            worlds: Vec::new(),
            watch: None,
            rest_phase: None,
        }
    }

    fn weapon(&self, id: &str) -> ResolvedWeapon<'_> {
        self.weapons.resolve(id).expect("a shipped weapon")
    }

    /// One frame as the page poses it: the animator's pose, then the hold of `wanted`.
    fn frame(
        &mut self,
        animator: &mut Animator,
        figure: &FigureInput,
        holds: &mut FigureHolds,
        wanted: &[HoldRequest<'_>],
        now_ms: f64,
    ) -> Vec<HeldPose> {
        let fixture = &self.fixture;
        animator.update(&fixture.manifest, &fixture.clips, figure, now_ms);
        let mut pose = animator.pose(&fixture.clips, &fixture.bind, now_ms);
        let paired = wanted.iter().any(|p| p.meta.class == WeaponClass::Shield)
            && wanted
                .iter()
                .any(|p| p.meta.class == WeaponClass::OneHandedBlade);
        let staff = wanted
            .iter()
            .any(|p| p.both_hands && p.meta.class == WeaponClass::Staff);
        if !paired
            && !staff
            && let Some(offset) = self.watch
        {
            animator.track(&mut pose, &fixture.bind, Some(offset), false, now_ms);
        }
        if paired || staff {
            animator.shield_guard(&mut pose, paired, now_ms);
            animator.track(&mut pose, &fixture.bind, Some([0., 0., 2.]), false, now_ms);
            animator.carry_arms(
                &mut pose,
                staff,
                paired,
                animator
                    .action_clip_time_s(now_ms)
                    .zip(animator.playing_clip())
                    .and_then(|(time, clip)| Some((time - clip.release_s?) / clip.speed)),
                now_ms,
            );
        }
        if let Some(phase) = self.rest_phase {
            animator.idle_balance(
                &mut pose,
                phase,
                now_ms,
                !animator.is_acting(now_ms) && figure.moving.is_none(),
            );
        }
        let rig = &self.model.rig;
        fixture.profile.pose_locals(rig, &pose, &mut self.locals);
        rig.world_matrices(&self.locals, &mut self.worlds);
        holds.carry = animator.carry_weights();
        holds.guard = animator.guard_share();
        holds.resting = animator.resting_grip(now_ms) && figure.moving.is_none();
        holds.pose(
            &self.hands,
            wanted,
            fixture.height_m,
            &mut PosedRig {
                rig,
                profile: &fixture.profile,
                locals: &mut self.locals,
                worlds: &mut self.worlds,
                placed: &self.placed,
            },
            now_ms,
        )
    }

    /// Where `bone` is in the world on the frame just posed.
    fn at(&self, bone: StandardBone) -> Vec3 {
        let node = self.fixture.profile.node(bone).expect("the bone");
        self.placed.transform_point(self.worlds[node].translation())
    }

    fn hand_length_m(&self, side: ArmSide) -> f32 {
        self.hands.of(side).expect("a measured hand").length_m()
    }

    /// A cue of `motion` for `class`, released `release_ms` after `at_ms`, given to `animator`.
    fn act(&mut self, animator: &mut Animator, motion: &str, class: &str, at_ms: f64) {
        let moment = CueMoment {
            at_ms,
            now_ms: at_ms,
            role: Some(Role::Actor),
            fallback: None,
            act_release_ms: None,
        };
        let fitted = self.fixture.fitted(&cue(1, motion, Some(class)), &moment);
        animator.cue(fitted);
    }
}

fn request<'a>(
    resolved: &'a ResolvedWeapon<'a>,
    id: &'a str,
    socket: WeaponSocket,
    both_hands: bool,
    height_m: f32,
) -> HoldRequest<'a> {
    HoldRequest {
        slot: WeaponSlotKind::MainHand,
        weapon_id: id,
        meta: &resolved.meta,
        scale: resolved.drawn_scale(height_m),
        socket,
        both_hands,
    }
}

fn hand_bone(side: ArmSide) -> StandardBone {
    match side {
        ArmSide::Right => StandardBone::RightHand,
        ArmSide::Left => StandardBone::LeftHand,
    }
}

#[test]
fn every_registered_rig_carries_casts_and_draws_with_measured_hands() {
    let manifest: crate::models::ModelManifest =
        serde_json::from_slice(&std::fs::read(models_folder().join("manifest.json")).unwrap())
            .unwrap();
    assert!(!manifest.characters.is_empty());
    for name in manifest.characters.keys() {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        check_reversed_elbows(name, &mut body);
        check_resting_arms(name, &mut body);
        check_draw(&mut body);
    }
}

#[test]
fn a_resting_shield_and_staff_clear_the_face_across_the_cast() {
    use StandardBone::*;
    let manifest: crate::models::ModelManifest =
        serde_json::from_slice(&std::fs::read(models_folder().join("manifest.json")).unwrap())
            .unwrap();
    for name in manifest.characters.keys() {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let weapons = body.weapons.clone();
        let h = body.fixture.height_m;
        let staff = weapons.resolve("quarterstaff").unwrap();
        let shield = weapons.resolve("shield").unwrap();
        for phase in [0., 1000., 2000., 3000.] {
            body.rest_phase = Some(phase);
            let mut animator = body.fixture.driven(Some(WeaponClass::Staff));
            animator.settle_loaded_guard();
            let mut strap = request(&shield, "shield", WeaponSocket::LeftForearm, false, h);
            strap.slot = WeaponSlotKind::OffHand;
            let wanted = [request(
                &staff,
                "quarterstaff",
                WeaponSocket::RightHand,
                true,
                h,
            )];
            let mut holds = FigureHolds::default();
            let standing = input(Pose::Standing, None);
            let held = body.frame(&mut animator, &standing, &mut holds, &wanted, 0.);
            let distance = off_line(body.at(Head), held[0].frame.origin, held[0].frame.basis().1);
            assert!(distance > 0.07 * h, "{name} staff at {phase}: {distance}");
            let sword = weapons.resolve("longsword").unwrap();
            let mut animator = body.fixture.driven(Some(WeaponClass::OneHandedBlade));
            animator.settle_loaded_guard();
            let mut holds = FigureHolds::default();
            let wanted = [
                request(&sword, "longsword", WeaponSocket::RightHand, false, h),
                strap,
            ];
            let held = body.frame(&mut animator, &standing, &mut holds, &wanted, 0.);
            let drop = (body.at(Head).y - held[1].frame.origin.y) / h;
            assert!(drop > 0.10, "{name} shield at {phase}: {drop}");
        }
    }
}

fn check_reversed_elbows(name: &str, body: &mut Body) {
    use StandardBone::*;
    let mut guard = df_rig::ElbowGuard::default();
    let rig = &body.model.rig;
    let profile = &body.fixture.profile;
    let mut prev = [None::<Vec3>; 2];
    for (i, deg) in [
        65., 20., 1., 0., -1., -15., -80., -150., -171., 173., 120., 30.,
    ]
    .into_iter()
    .enumerate()
    {
        let mut pose = df_rig::StandardPose::REST;
        for (arm, sign) in [(RightLowerArm, 1.), (LeftLowerArm, -1.)] {
            pose.set_rotation(
                arm,
                df_rig::Quat::from_axis_angle(Vec3::UP, (deg * sign as f32).to_radians()),
            );
        }
        profile.pose_locals(rig, &pose, &mut body.locals);
        rig.world_matrices(&body.locals, &mut body.worlds);
        let before = body.worlds.clone();
        guard.apply(
            &mut df_rig::IkPose {
                rig,
                profile,
                locals: &mut body.locals,
                worlds: &mut body.worlds,
                placed: body.placed,
            },
            i as f64 * FRAME_MS,
        );
        for (last, [a, b, c]) in prev.iter_mut().zip([
            [RightUpperArm, RightLowerArm, RightHand],
            [LeftUpperArm, LeftLowerArm, LeftHand],
        ]) {
            let [s, e, w] =
                [a, b, c].map(|bone| body.worlds[profile.node(bone).unwrap()].translation());
            let u = (e - s).normalized().unwrap();
            let v = (w - e).normalized().unwrap();
            let forward = profile.bone_front(a, &body.worlds).unwrap();
            assert!(
                forward.dot(v - u * u.dot(v)) >= -0.001,
                "{name} {a:?} reversed at {deg}"
            );
            assert!(
                u.dot(v) >= df_rig::ELBOW_MAX_FLEXION_DEG.to_radians().cos() - 0.001,
                "{name} overfold at {deg}"
            );
            let node = profile.node(c).unwrap();
            if deg.abs() < 148. {
                assert!(
                    (before[node].translation() - w).length() < 0.001 * (w - s).length(),
                    "{name} {a:?} grip moved at {deg}"
                );
            }
            assert!(
                before[node]
                    .rotation_quat()
                    .angle_to(body.worlds[node].rotation_quat())
                    < 0.002,
                "{name} wrist turned"
            );
            let axis = (w - s).normalized().unwrap();
            let pole = u - axis * u.dot(axis);
            if pole.length() > 0.05 {
                let unit = pole.normalized().unwrap();
                if let Some(old) = last
                    && deg.abs() <= 80.
                    && i < 7
                {
                    assert!(old.dot(unit) > 0., "{name} pole flipped {deg}");
                }
                *last = Some(unit);
            }
        }
    }
}

fn guard_frame(body: &mut Body, guard: &mut df_rig::ElbowGuard, now: f64) {
    guarded_grip(body, guard, now, None);
}
fn guarded_grip(
    body: &mut Body,
    guard: &mut df_rig::ElbowGuard,
    now: f64,
    support: Option<ArmSide>,
) {
    let profile = &body.fixture.profile;
    guard.apply_grips(
        &mut df_rig::IkPose {
            rig: &body.model.rig,
            profile,
            locals: &mut body.locals,
            worlds: &mut body.worlds,
            placed: body.placed,
        },
        now,
        [support.is_some(), support.is_some()],
    );
    check_hinges(body, now);
}

fn check_hinges(body: &Body, now: f64) {
    use StandardBone::*;
    let profile = &body.fixture.profile;
    for [a, b, c] in [
        [RightUpperArm, RightLowerArm, RightHand],
        [LeftUpperArm, LeftLowerArm, LeftHand],
    ] {
        let [s, e, w] =
            [a, b, c].map(|bone| body.worlds[profile.node(bone).unwrap()].translation());
        let u = (e - s).normalized().unwrap();
        let v = (w - e).normalized().unwrap();
        let forward = profile.bone_front(a, &body.worlds).unwrap();
        assert!(
            forward.dot(v - u * u.dot(v)) >= -0.001,
            "{a:?} inverted at {now}"
        );
        assert!(
            u.dot(v) >= df_rig::ELBOW_MAX_FLEXION_DEG.to_radians().cos() - 0.001,
            "{a:?} overfold at {now}"
        );
    }
}

/// Measure final local flexion relative to each rig's own forearm,
/// after both palm fitting and the elbow continuity pass.
fn wrist_turn(body: &Body, side: ArmSide) -> (df_rig::Quat, f32, f32) {
    let joint = body.fixture.profile.node(hand_bone(side)).unwrap();
    let bind = body.model.rig.rest(joint);
    let delta = (body.locals[joint].rotation * bind.rotation.inverse()).normalized();
    let axis = bind.translation.normalized().unwrap();
    let bend = axis
        .dot(delta.rotate(axis))
        .clamp(-1., 1.)
        .acos()
        .to_degrees();
    let twist = 2.
        * Vec3::new(delta.x, delta.y, delta.z)
            .dot(axis)
            .abs()
            .atan2(delta.w.abs())
            .to_degrees();
    (delta, bend, twist)
}

fn check_resting_arms(name: &str, body: &mut Body) {
    use StandardBone::*;
    for (class, id, both) in [
        (WeaponClass::OneHandedBlade, "longsword", false),
        (WeaponClass::Staff, "quarterstaff", true),
    ] {
        let mut animator = body.fixture.driven(Some(class));
        let weapons = body.weapons.clone();
        let primary = weapons.resolve(id).unwrap();
        let shield = weapons.resolve("shield").unwrap();
        let h = body.fixture.height_m;
        let mut wanted = vec![request(&primary, id, WeaponSocket::RightHand, both, h)];
        if !both {
            let mut strap = request(&shield, "shield", WeaponSocket::LeftForearm, false, h);
            strap.slot = WeaponSlotKind::OffHand;
            wanted.push(strap);
        }
        let mut holds = FigureHolds::default();
        let mut guard = df_rig::ElbowGuard::default();
        let mut peak_lift = 0_f32;
        let mut checked_release = false;
        for i in 0..100 {
            let now = f64::from(i) * FRAME_MS;
            if i == 43 && both {
                animator.act(AnimState::Cast, now);
                body.act(&mut animator, "counter_gesture", "staff", now);
            }
            let figure = if (20..40).contains(&i) {
                walking()
            } else {
                input(Pose::Standing, None)
            };
            let held = body.frame(&mut animator, &figure, &mut holds, &wanted, now);
            if now < HANDED_OVER_MS {
                continue;
            }
            peak_lift = peak_lift.max(animator.carry_weights().1);
            guard_frame(body, &mut guard, now);
            // A sound grip before the elbow pass used to hide up to 118 degrees
            // of wrist bend after the upper arm crossed the hinge plane.
            for side in [ArmSide::Right, ArmSide::Left] {
                let (_, bend, twist) = wrist_turn(body, side);
                assert!(
                    bend <= 30. && twist <= 30.,
                    "{name} {id} {side:?} at {i}: bend {bend}, twist {twist}"
                );
            }
            let [s, e, r, l, sl] = [
                RightUpperArm,
                RightLowerArm,
                RightHand,
                LeftHand,
                LeftUpperArm,
            ]
            .map(|b| body.at(b));
            let across = (sl - s).normalized().unwrap();
            let gap = (l - r).dot(across) / h;
            if both && animator.carry_weights().1 > 0.995 {
                let axis = held[0].frame.basis().1;
                let crown = body.at(Head);
                assert!(
                    off_line(crown, held[0].frame.origin, axis) > 0.075 * h,
                    "{name} cast crosses the face at {i}"
                );
                if animator
                    .action_clip_time_s(now)
                    .zip(animator.playing_clip())
                    .and_then(|(t, clip)| Some(((t - clip.release_s?) / clip.speed).abs()))
                    .is_some_and(|s| s <= FRAME_MS as f32 * 0.00051)
                {
                    checked_release = true;
                    assert!(axis.z > 0.10, "{name} cast points backwards {axis:?}");
                }
            }
            let drop = (s.y - e.y) / h;
            let lift = (r.y - e.y) / h;
            assert!(
                lift > -0.065,
                "{name} forearm folded down at frame {i}: {lift}"
            );
            assert!(drop > 0.075, "{name} elbow {i} {drop}");
            if both {
                assert!(gap > 0.085, "{name} staff crossed at {i}: {gap}");
                assert!(
                    held[0].off_hand.unwrap().weight > 0.7,
                    "{name} weight {} at {i}",
                    held[0].off_hand.unwrap().weight
                );
                assert!(
                    off_line(l, held[0].frame.origin, held[0].frame.basis().1)
                        <= body.hand_length_m(ArmSide::Left)
                );
            } else {
                assert!(
                    held[0].frame.basis().1.y > 0.,
                    "{name} blade dips at frame {i}"
                );
            }
        }
        if both {
            assert!(checked_release, "missed {name} staff release");
            assert!(peak_lift > 0.95, "missed the cast {peak_lift}");
        }
    }
}

#[test]
fn final_arm_angles_follow_the_performance_on_every_rig() {
    use StandardBone::*;
    let manifest: crate::models::ModelManifest =
        serde_json::from_slice(&std::fs::read(models_folder().join("manifest.json")).unwrap())
            .unwrap();
    for name in manifest.characters.keys() {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let weapons = body.weapons.clone();
        let height = body.fixture.height_m;
        for (class, id, motion, key, both) in [
            (
                WeaponClass::TwoHandedBlade,
                "greatsword",
                "strike_right_to_left",
                "two_handed_blade",
                true,
            ),
            (WeaponClass::Polearm, "halberd", "thrust", "polearm", true),
            (WeaponClass::Staff, "quarterstaff", "thrust", "staff", true),
            (
                WeaponClass::TwoHandedHafted,
                "greatclub",
                "heavy",
                "two_handed_hafted",
                true,
            ),
            (
                WeaponClass::OneHandedBlade,
                "longsword",
                "strike_right_to_left",
                "one_handed_blade",
                false,
            ),
            (
                WeaponClass::OneHandedHafted,
                "mace",
                "strike_right_to_left",
                "one_handed_hafted",
                false,
            ),
            (
                WeaponClass::TwoHandedHafted,
                "greataxe",
                "heavy",
                "two_handed_hafted",
                true,
            ),
            (
                WeaponClass::TwoHandedHafted,
                "battleaxe",
                "heavy",
                "two_handed_hafted",
                true,
            ),
            (
                WeaponClass::TwoHandedHafted,
                "warhammer",
                "heavy",
                "two_handed_hafted",
                true,
            ),
            (
                WeaponClass::TwoHandedBlade,
                "longsword",
                "strike_right_to_left",
                "two_handed_blade",
                true,
            ),
            (
                WeaponClass::OneHandedHafted,
                "handaxe",
                "strike_right_to_left",
                "one_handed_hafted",
                false,
            ),
            (WeaponClass::Dagger, "dagger", "thrust", "dagger", false),
            (WeaponClass::Bow, "longbow", "loose", "bow", false),
        ] {
            let mut animator = body.fixture.driven(Some(class));
            let weapon = weapons.resolve(id).unwrap();
            assert_eq!(crate::weapons::grip_class(weapon.meta.class, both), class);
            let left = class == WeaponClass::Bow;
            let socket = if left {
                WeaponSocket::LeftHand
            } else {
                WeaponSocket::RightHand
            };
            let wanted = [request(&weapon, id, socket, both, height)];
            let mut holds = FigureHolds::default();
            let mut guard = df_rig::ElbowGuard::default();
            let mut maxima = [[0_f32; 4]; 2];
            let mut least = 1_f32;
            let mut gap = 0_f32;
            let mut history = [None; 2];
            for i in 0..108 {
                let now = f64::from(i) * FRAME_MS;
                if i == 42 {
                    body.act(&mut animator, motion, key, now);
                }
                let input = if (16..32).contains(&i) {
                    walking()
                } else {
                    input(Pose::Standing, None)
                };
                body.watch = Some([
                    0.,
                    1.2 - height * 0.73,
                    3.95 - (i as f32 / 35.).min(1.) * 2.45,
                ]);
                let held = body.frame(&mut animator, &input, &mut holds, &wanted, now);
                let mut ik = df_rig::IkPose {
                    rig: &body.model.rig,
                    profile: &body.fixture.profile,
                    locals: &mut body.locals,
                    worlds: &mut body.worlds,
                    placed: body.placed,
                };
                let gripping = HeldPose::gripping(&held);
                if !left {
                    assert_eq!(gripping, [true, both], "{name} {id} {i}");
                }
                if let Some(pivots) = held[0].haft_pivots {
                    guard.apply_measured_grips(&mut ik, now, pivots);
                } else {
                    guard.apply_weapon_grips(&mut ik, now, gripping, Some(class));
                }
                if both {
                    let prop = &held[0];
                    least = least.min(prop.off_hand.unwrap().weight);
                    gap = gap.max(
                        off_line(body.at(LeftHand), prop.frame.origin, prop.frame.basis().1)
                            / body.hand_length_m(ArmSide::Left),
                    );
                }
                check_hinges(&body, now);
                for (j, (side, a, b)) in [
                    (ArmSide::Right, RightUpperArm, RightLowerArm),
                    (ArmSide::Left, LeftUpperArm, LeftLowerArm),
                ]
                .into_iter()
                .enumerate()
                {
                    let (q, bend, twist) = wrist_turn(&body, side);
                    let u = (body.at(b) - body.at(a)).normalized().unwrap();
                    let v = (body.at(hand_bone(side)) - body.at(b))
                        .normalized()
                        .unwrap();
                    let step = history[j].map_or(0., |old| q.angle_to(old).to_degrees());
                    history[j] = Some(q);
                    let flex = u.dot(v).clamp(-1., 1.).acos().to_degrees();
                    for (peak, val) in maxima[j].iter_mut().zip([bend, twist, step, flex]) {
                        *peak = peak.max(val);
                    }
                }
            }
            let label = if both && id == "longsword" {
                "longsword_pair"
            } else {
                id
            };
            println!("ARMS {name} {label} {maxima:?}");
            if both {
                println!("GRIP {name} {label} {least} {gap}");
                // 0.7 is the solver's fully closed finger threshold.
                assert!(
                    least >= 0.7 && gap < 1.,
                    "{name} {label} weight {least}, wrist gap {gap} hands"
                );
            }
            for (arm, [bend, twist, step, _]) in maxima.into_iter().enumerate() {
                let grips = !left && (arm == 0 || both);
                if grips {
                    assert!(
                        bend < 30. && twist < 30. && step < 12.,
                        "{name} {id} arm {arm} {maxima:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn preview_support_palm_tracks_the_carried_prop() {
    let manifest: crate::models::ModelManifest =
        serde_json::from_slice(&std::fs::read(models_folder().join("manifest.json")).unwrap())
            .unwrap();
    for name in manifest.characters.keys() {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let h = body.fixture.height_m;
        let profile = &body.fixture.profile;
        let rig = &body.model.rig;
        let weapons = body.weapons.clone();
        for id in weapons.aliases.keys() {
            let item = weapons.resolve(id).unwrap();
            let (socket, mode) = item.preview_grip();
            if mode != crate::weapons::WeaponUseMode::TwoHanded
                || item.meta.class == WeaponClass::Crossbow
            {
                continue;
            }
            let request = request(&item, id, socket, true, h);
            for clip_id in ["combat_idle", "walk", "run"] {
                let clip = &body.fixture.clips[clip_id];
                let mut holds = FigureHolds::default();
                let mut worst = 0_f32;
                let mut front = 1_f32;
                let mut least = 1_f32;
                for frame in 0..24 {
                    let t = frame as f32 * clip.duration_s() / 24.;
                    let mut pose = clip.sample(t, true);
                    holds.carry =
                        crate::weapon_hold::preview_carry(&mut pose, item.meta.class, clip_id, t);
                    df_rig::IkBackend::default()
                        .solver()
                        .enforce_limits(&mut pose);
                    profile.pose_locals(rig, &pose, &mut body.locals);
                    rig.world_matrices(&body.locals, &mut body.worlds);
                    let held = holds.preview_pose(
                        &body.hands,
                        request,
                        h,
                        &mut PosedRig {
                            rig,
                            profile,
                            locals: &mut body.locals,
                            worlds: &mut body.worlds,
                            placed: &body.placed,
                        },
                        f64::from(t) * 1000.,
                    );
                    let prop = &held[0];
                    let hand = body.hands.of(ArmSide::Left).unwrap();
                    let center = hand.handle_middle_m(prop.off_closing_radius_m.unwrap())
                        * (1. / hand.bone_unit_m());
                    let wrist = body.worlds[profile.node(StandardBone::LeftHand).unwrap()];
                    let at = body.placed.transform_point(wrist.transform_point(center));
                    let left = body.at(StandardBone::LeftUpperArm);
                    let right = body.at(StandardBone::RightUpperArm);
                    let forward = (left - right).cross(Vec3::UP).normalized().unwrap();
                    let chest = (left + right) * 0.5;
                    let right_hand = body.hands.of(ArmSide::Right).unwrap();
                    let primary = right_hand.handle_middle_m(prop.closing_radius_m)
                        * (1. / right_hand.bone_unit_m());
                    let wrist_r = body.worlds[profile.node(StandardBone::RightHand).unwrap()];
                    let main = body
                        .placed
                        .transform_point(wrist_r.transform_point(primary));
                    for palm in [at, main] {
                        front = front.min((palm - chest).dot(forward) / h);
                    }
                    let gap = off_line(at, prop.frame.origin, prop.frame.basis().1);
                    worst = worst.max(gap / hand.length_m());
                    least = least.min(prop.off_hand.unwrap().closed_share);
                }
                // Measure the actual palm after the wrist pass. A solver
                // weight of one alone cannot rule out a floating hand.
                assert!(
                    least >= 0.99 && worst < 0.125,
                    "{name} {id} {clip_id}: gap {worst} hand lengths, closure {least}"
                );
                println!("SHOWCASE {name} {id} {clip_id} {worst} {least}");
                assert!(
                    front > 0.04,
                    "{name} {id} {clip_id} crosses the torso at {front}"
                );
                println!("DEPTH {name} {id} {clip_id} {front}");
            }
        }
    }
}

#[test]
fn single_prop_preview_uses_the_battle_loadout() {
    use crate::weapons::WeaponUseMode::*;
    use WeaponSocket::*;
    let weapons: WeaponManifest = serde_json::from_slice(
        &std::fs::read(models_folder().join("../weapons/manifest.json")).unwrap(),
    )
    .unwrap();
    for (id, socket, mode) in [
        ("quarterstaff", RightHand, TwoHanded),
        ("longsword", RightHand, TwoHanded),
        ("dagger", RightHand, OneHanded),
        ("longbow", LeftHand, Bow),
        ("light_crossbow", RightHand, TwoHanded),
        ("shield", LeftForearm, Shield),
        ("spellbook", LeftHand, OneHanded),
        ("druidic_focus_sprig_of_mistletoe", LeftHand, OneHanded),
    ] {
        assert_eq!(
            weapons.resolve(id).unwrap().preview_grip(),
            (socket, mode),
            "{id}"
        );
    }
}

/// Include aliases, since a different length or cant changes the reach
/// even on one mesh. Check offhand slots independently of the main hand.
#[test]
fn catalog_fit_is_stable_on_rescaled_and_sparse_hands() {
    use crate::weapon_hold::curve_nocks;
    let root = models_folder();
    let manifest: crate::models::ModelManifest =
        serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap()).unwrap();
    let weapons: WeaponManifest =
        serde_json::from_slice(&std::fs::read(root.join("../weapons/manifest.json")).unwrap())
            .unwrap();
    let ids: std::collections::BTreeSet<_> = weapons
        .meshes
        .keys()
        .chain(weapons.aliases.keys())
        .collect();
    let conventions =
        df_rig::Conventions::from_json(&std::fs::read(root.join(&manifest.skeletons)).unwrap())
            .unwrap();
    let mut rigs: Vec<_> = manifest
        .characters
        .iter()
        .map(|(name, entry)| {
            (
                name.clone(),
                root.join(&entry.model),
                entry.convention.clone(),
                entry.height_m(),
            )
        })
        .collect();
    // Include local player GLBs without adding their files to the manifest.
    if let Some(paths) = std::env::var_os("DF_FIT_GLBS") {
        for path in std::env::split_paths(&paths) {
            rigs.push((path.display().to_string(), path, "mixamo".to_owned(), None));
        }
    }
    let count = rigs.len();
    let mut checked = 0;
    for (name, path, convention, height_m) in rigs {
        let mut model = RiggedModel::from_glb(&std::fs::read(path).unwrap()).unwrap();
        let convention = conventions.get(&convention).unwrap();
        let profile = &df_rig::RigProfile::new(&model.rig, convention).unwrap();
        model.repair_skin(profile);
        let foot = footing(&model, profile);
        let height_m = height_m.unwrap_or_else(|| {
            let medium = crate::wire::CreatureSize::Medium;
            crate::models::custom_model_height_m(
                None,
                medium,
                crate::figures::heights().size_m(medium),
                foot.height,
            )
        });
        for (factor, arms, sparse) in [
            (1., 1., false),
            (0.72, 1.22, false),
            (1.38, 0.78, false),
            (1., 1., true),
        ] {
            let height = height_m * factor;
            let scale = height / foot.height;
            let placed = figure_matrix([0.4, 0.1, -0.7], 0.71, scale, &foot, 0.);
            // Last case retains the skeleton, but no vertices assigned
            // to the hand. Neither palm may silently lose the grip solver.
            if sparse {
                // Keep a valid skinned mesh. Transfer just the hand and
                // finger influences to their own forearm, retaining weights.
                for (wrist, elbow) in [
                    (StandardBone::LeftHand, StandardBone::LeftLowerArm),
                    (StandardBone::RightHand, StandardBone::RightLowerArm),
                ] {
                    let wrist = profile.node(wrist).unwrap();
                    let elbow = profile.node(elbow).unwrap();
                    let lower = model.skin.joints.iter().position(|&j| j == elbow).unwrap();
                    let remap: Vec<_> = model
                        .skin
                        .joints
                        .iter()
                        .enumerate()
                        .map(|(i, &j)| {
                            let in_hand = std::iter::successors(Some(j), |&n| model.rig.parent(n))
                                .any(|n| n == wrist);
                            u16::try_from(if in_hand { lower } else { i }).unwrap()
                        })
                        .collect();
                    for joints in &mut model.mesh.joints {
                        *joints = joints.map(|j| remap[usize::from(j)]);
                    }
                }
            }
            let hands = FigureHands::measure(&model, profile, convention, scale);
            for side in [ArmSide::Right, ArmSide::Left] {
                let hand = hands.of(side).unwrap();
                assert_eq!(hand.finger_places() == 0, sparse, "{name} {side:?}");
            }
            let mut locals = Vec::new();
            let mut worlds = Vec::new();
            for id in &ids {
                let mut item = weapons.resolve(id).unwrap();
                let socket = item.meta.default_active_socket;
                if let Some(spec) = crate::weapons::srd_weapon_spec(id)
                    && (spec.is_light || spec.offhand_focus)
                    && item.meta.class != WeaponClass::Shield
                {
                    let slot = if spec.offhand_focus {
                        WeaponSlotKind::Focus
                    } else {
                        WeaponSlotKind::OffHand
                    };
                    let mut left = item.clone();
                    let mut stowed = item.clone();
                    hands.fit_mesh(&mut left, height, slot, WeaponSocket::LeftHand);
                    hands.fit_mesh(&mut stowed, height, slot, item.meta.default_stow_socket);
                    assert_eq!(left.girth, stowed.girth, "{name} {id} left stow");
                    let hold = df_rig::WeaponHold::new(
                        hands.of(ArmSide::Left).unwrap(),
                        &item.meta,
                        item.drawn_scale(height),
                        height,
                    )
                    .unwrap();
                    assert_eq!(left.girth, [hold.girth; 2], "{name} {id} left grip");
                }
                let both = crate::weapons::srd_weapon_spec(id)
                    .is_some_and(|s| s.is_two_handed && s.class != WeaponClass::Bow);
                let mut stored = item.clone();
                hands.fit_mesh(
                    &mut stored,
                    height,
                    WeaponSlotKind::MainHand,
                    item.meta.default_stow_socket,
                );
                curve_nocks(&mut item);
                hands.fit_mesh(&mut item, height, WeaponSlotKind::MainHand, socket);
                let req = request(&item, id, socket, both, height);
                assert_eq!(stored.girth, item.girth, "{name} {id} resized on stow");
                profile.pose_locals(&model.rig, profile.bind_pose(), &mut locals);
                for bone in [
                    StandardBone::LeftLowerArm,
                    StandardBone::RightLowerArm,
                    StandardBone::LeftHand,
                    StandardBone::RightHand,
                ] {
                    let n = profile.node(bone).unwrap();
                    locals[n].translation = locals[n].translation * arms;
                }
                model.rig.world_matrices(&locals, &mut worlds);
                let held = FigureHolds::default().pose(
                    &hands,
                    &[req],
                    height,
                    &mut PosedRig {
                        rig: &model.rig,
                        profile,
                        locals: &mut locals,
                        worlds: &mut worlds,
                        placed: &placed,
                    },
                    0.,
                );
                assert_eq!(
                    held.len(),
                    1,
                    "{name} {id} {socket:?} {factor} sparse={sparse}"
                );
                let grip = held[0];
                assert!(grip.frame.origin.length().is_finite());
                if let Some(girth) = grip.girth {
                    assert_eq!([girth; 2], item.girth, "{name} {id} mesh fit");
                }
                if item.meta.class != WeaponClass::Shield {
                    let hand = hands.of(grip.side).unwrap();
                    let node = profile.node(hand_bone(grip.side)).unwrap();
                    let center =
                        hand.handle_middle_m(grip.closing_radius_m) * (1. / hand.bone_unit_m());
                    let target = placed.transform_point(worlds[node].transform_point(center));
                    let mut expected = grip.frame.origin;
                    if both
                        && item.meta.class == WeaponClass::TwoHandedHafted
                        && let (Some([rear, _]), Some(s)) =
                            (item.meta.handle_run_m, item.meta.secondary_grip_m)
                        && s < 0.
                    {
                        let margin = height * 0.033 / req.scale;
                        let shift = (item.meta.length_m * 0.55 - item.meta.tip_offset_m[1])
                            .max(0.)
                            .min((rear + s - margin).max(0.));
                        assert!(shift - s <= rear, "{name} {id} rear palm leaves handle");
                        expected = expected - grip.frame.basis().1 * (shift * req.scale);
                    }
                    let error = (target - expected).length();
                    assert!(error < 0.0001, "{name} {id} palm gap {error}");
                    if let Some([a, b]) = stored.meta.primary_handle_half_m {
                        let radius = (a * item.girth[0] + b * item.girth[1]) * req.scale * 0.5;
                        assert!(
                            (grip.closing_radius_m - radius).abs() < 1e-5,
                            "{name} {id} handle radius"
                        );
                    }
                }
                if sparse {
                    assert!(closed_skin(&model.mesh, &hands, &finger_closing(&held)).is_none());
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, count * ids.len() * 4);
    println!(
        "Catalog fit checked {checked} combinations on {} rigs with {} props",
        count,
        ids.len()
    );
}

#[test]
fn every_manifest_grip_keeps_both_elbows_on_their_hinges() {
    use WeaponClass::*;
    let manifest: crate::models::ModelManifest =
        serde_json::from_slice(&std::fs::read(models_folder().join("manifest.json")).unwrap())
            .unwrap();
    for name in manifest.characters.keys() {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let weapons = body.weapons.clone();
        let ids: std::collections::BTreeSet<_> = weapons
            .meshes
            .keys()
            .chain(weapons.aliases.keys())
            .collect();
        for id in ids {
            let mut weapon = weapons.resolve(id).unwrap();
            crate::weapon_hold::curve_nocks(&mut weapon);
            let spec = crate::weapons::srd_weapon_spec(id);
            let socket = weapon.meta.default_active_socket;
            let mut modes = vec![(
                socket,
                spec.is_some_and(|s| s.is_two_handed && s.class != Bow),
            )];
            if spec.is_some_and(|s| s.is_versatile) {
                modes.push((socket, true));
            }
            if spec.is_some_and(|s| s.is_light || s.offhand_focus)
                && socket == WeaponSocket::RightHand
            {
                modes.push((WeaponSocket::LeftHand, false));
            }
            for (socket, both) in modes {
                let class = crate::weapons::grip_class(weapon.meta.class, both);
                let motion = match class {
                    Bow => "loose",
                    Crossbow => "aim_and_fire",
                    Thrown => "overhand_throw",
                    Shield => "block_front",
                    Wand => "flick_forward",
                    Staff | Polearm | Dagger => "thrust",
                    TwoHandedHafted => "heavy",
                    _ => "strike_right_to_left",
                };
                let mut animator = body.fixture.driven(Some(class));
                let mut holds = FigureHolds::default();
                let mut guard = df_rig::ElbowGuard::default();
                let mut item = request(&weapon, id, socket, both, body.fixture.height_m);
                if socket != WeaponSocket::RightHand && class != Bow {
                    item.slot = WeaponSlotKind::OffHand;
                }
                let mut peaks = [[0_f32; 3]; 2];
                let mut prev = [None; 2];
                let mut contact = 1_f32;
                for frame in 0..78 {
                    let now = f64::from(frame) * FRAME_MS;
                    if frame == 25 {
                        body.act(&mut animator, motion, class.key(), now);
                    }
                    let input = if (10..20).contains(&frame) {
                        walking()
                    } else {
                        input(Pose::Standing, None)
                    };
                    body.watch = Some([0.3, -0.25, 1.7]);
                    let held = body.frame(&mut animator, &input, &mut holds, &[item], now);
                    assert_eq!(held.len(), 1, "{name} {id} {socket:?} frame {frame}");
                    if both {
                        let support = held[0]
                            .off_hand
                            .unwrap_or_else(|| panic!("{name} {id} missing support"));
                        contact = contact.min(support.weight);
                    }
                    let mut ik = df_rig::IkPose {
                        rig: &body.model.rig,
                        profile: &body.fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: body.placed,
                    };
                    if let Some(pivots) = held[0].haft_pivots {
                        guard.apply_measured_grips(&mut ik, now, pivots);
                    } else {
                        guard.apply_weapon_grips(
                            &mut ik,
                            now,
                            HeldPose::gripping(&held),
                            Some(class),
                        );
                    }
                    guard.settle_free_wrist(&mut ik, now, HeldPose::free_hand(&held));
                    check_hinges(&body, now);
                    for (j, side) in [ArmSide::Right, ArmSide::Left].into_iter().enumerate() {
                        let (q, bend, twist) = wrist_turn(&body, side);
                        let step = prev[j].map_or(0., |old| q.angle_to(old).to_degrees());
                        prev[j] = Some(q);
                        for (peak, value) in peaks[j].iter_mut().zip([bend, twist, step]) {
                            assert!(value.is_finite(), "{name} {id} {side:?} {frame}");
                            *peak = peak.max(value);
                        }
                    }
                }
                // A drawn bow preserves the authored wrist turns. A shield
                // straps to the lower arm and leaves the wrist free.
                for (j, [bend, twist, step]) in peaks.into_iter().enumerate() {
                    let primary = j == usize::from(socket == WeaponSocket::LeftHand);
                    if !matches!(class, Bow | Shield) && !primary && !both {
                        assert!(
                            bend <= 44.1 && twist <= 44.1 && step < 12.,
                            "{name} {id} {socket:?} empty wrist {j} {peaks:?}"
                        );
                    }
                    if !matches!(class, Bow | Shield) && (primary || both) {
                        assert!(
                            bend < 30. && twist < 30. && step < 12.,
                            "{name} {id} {socket:?} wrist {j} {peaks:?}"
                        );
                    }
                }
                // A resting palm under a stock is allowed to release.
                if both && class != Crossbow {
                    assert!(contact >= 0.7, "{name} {id} lost grip at {contact}");
                }
                println!("CATALOG {name} {id} {socket:?} {both} {contact} {peaks:?}");
            }
        }
    }
}

#[test]
fn elbow_roll_on_held_short_hafts() {
    use StandardBone::*;
    let mut failures = Vec::new();
    for name in [
        "knight",
        "ogre",
        "berserker",
        "kaelen",
        "assassin",
        "bandit_captain",
        "goblin",
    ] {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let weapons = body.weapons.clone();
        for (id, both) in [
            ("warhammer", true),
            ("battleaxe", true),
            ("war_pick", true),
            ("greataxe", true),
            ("warhammer", false),
        ] {
            let w = weapons.resolve(id).unwrap();
            let class = crate::weapons::grip_class(w.meta.class, both);
            let mut animator = body.fixture.driven(Some(class));
            let wanted = [request(
                &w,
                id,
                WeaponSocket::RightHand,
                both,
                body.fixture.height_m,
            )];
            let mut holds = FigureHolds::default();
            let mut guard = df_rig::ElbowGuard::default();

            let mut closest = [f32::INFINITY; 2];
            let mut times = [(0, 0); 2];
            let mut previous = [None; 2];
            let mut jumps = [0f32; 2];
            let mut peaks = [0_f32; 2];
            for frame in 0..155 {
                let now = f64::from(frame) * FRAME_MS;
                if frame == 85 {
                    body.act(&mut animator, "strike_left_to_right", class.key(), now);
                }
                body.watch = Some([0., 0., (5.5 - frame as f32 * 0.06).max(1.6)]);
                let pose = if (37..67).contains(&frame) {
                    walking()
                } else {
                    input(Pose::Standing, None)
                };
                let held = body.frame(&mut animator, &pose, &mut holds, &wanted, now);
                guard.apply_weapon_grips(
                    &mut df_rig::IkPose {
                        rig: &body.model.rig,
                        profile: &body.fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: body.placed,
                    },
                    now,
                    HeldPose::gripping(&held),
                    Some(class),
                );
                check_hinges(&body, now);
                for (side, (a, b, c)) in [
                    (RightUpperArm, RightLowerArm, RightHand),
                    (LeftUpperArm, LeftLowerArm, LeftHand),
                ]
                .into_iter()
                .enumerate()
                {
                    let [s, e, w] = [a, b, c].map(|b| body.at(b));
                    let u = (e - s).normalized().unwrap();
                    let v = (w - e).normalized().unwrap();
                    let n = body.fixture.profile.node(b).unwrap();
                    let q = (body.locals[n].rotation * body.model.rig.rest(n).rotation.inverse())
                        .normalized();
                    let axis = body
                        .model
                        .rig
                        .rest(body.fixture.profile.node(c).unwrap())
                        .translation
                        .normalized()
                        .unwrap();
                    let roll = 2.
                        * Vec3::new(q.x, q.y, q.z)
                            .dot(axis)
                            .abs()
                            .atan2(q.w.abs())
                            .to_degrees();
                    let relative = q.angle_to(df_rig::Quat::IDENTITY).to_degrees();
                    let flex = u.dot(v).clamp(-1., 1.).acos().to_degrees();
                    // Compare the inside of each arm to the rib cage in
                    // shoulder widths, independent of world yaw and body size.
                    let left = body.at(LeftUpperArm);
                    let right = body.at(RightUpperArm);
                    let chest = (left + right) * 0.5;
                    let trunk = body.at(Hips) - chest;
                    for (j, point) in [e, e.lerp(w, 0.45)].into_iter().enumerate() {
                        let t = ((point - chest).dot(trunk) / trunk.dot(trunk)).clamp(0., 1.);
                        let clearance =
                            (point - chest - trunk * t).length() / (left - right).length();
                        if clearance < closest[j] {
                            times[j] = (side, frame);
                        }
                        closest[j] = closest[j].min(clearance);
                    }
                    let point = (w - s) * (1. / ((s - e).length() + (w - e).length()));
                    if let Some(p) = previous[side] {
                        jumps[side] = jumps[side].max((point - p).length());
                    }
                    previous[side] = Some(point);
                    let context = || format!("{name} {id} both={both} arm={side} frame={frame}");
                    assert!(flex < 151., "{} bend {flex}", context());
                    if both || side == 0 {
                        peaks[0] = peaks[0].max(roll);
                        if frame < 37 {
                            peaks[1] = peaks[1].max(relative);
                        }
                    }
                }
            }
            if peaks[0] >= 90. || peaks[1] >= 126. {
                failures.push(format!("{name} {id} {both} twist & guard {peaks:?}"));
            }
            assert!(
                closest[0] > 0.38 && closest[1] > 0.38,
                "{name} {id} arm crossed the torso {closest:?} at {times:?}"
            );
            assert!(
                jumps[0] < 0.4 && (!both || jumps[1] < 0.4),
                "{name} {id} grip jumped in one frame {jumps:?}"
            );
            eprintln!("JUMP {name} {id} {both} {jumps:?}");
            eprintln!("RIBS {name} {id} {both} {} {}", closest[0], closest[1]);
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn wrist_motion_on_shipped_figures() {
    use df_rig::Quat;
    for (name, class, id, motion, key, both) in [
        (
            "wren",
            WeaponClass::TwoHandedBlade,
            "greatsword",
            "strike_right_to_left",
            "two_handed_blade",
            true,
        ),
        (
            "wren",
            WeaponClass::OneHandedBlade,
            "longsword",
            "strike_right_to_left",
            "one_handed_blade",
            false,
        ),
        (
            "goblin",
            WeaponClass::OneHandedBlade,
            "scimitar",
            "strike_right_to_left",
            "one_handed_blade",
            false,
        ),
        ("lyra", WeaponClass::Bow, "longbow", "loose", "bow", false),
        (
            "bram",
            WeaponClass::Staff,
            "quarterstaff",
            "thrust",
            "staff",
            true,
        ),
        (
            "berserker",
            WeaponClass::Polearm,
            "halberd",
            "thrust",
            "polearm",
            true,
        ),
    ] {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let mut animator = body.fixture.driven(Some(class));
        let weapons = body.weapons.clone();
        let weapon = weapons.resolve(id).unwrap();
        let socket = if class == WeaponClass::Bow {
            WeaponSocket::LeftHand
        } else {
            WeaponSocket::RightHand
        };
        let wanted = [request(&weapon, id, socket, both, body.fixture.height_m)];
        let mut holds = FigureHolds::default();
        // Measure from this model's bind orientation, about the actual
        // forearm axis. Euler angles are not comparable between rigs.
        let mut prev = [Quat::IDENTITY; 2];
        let mut acted = false;
        for i in 0..135 {
            let now = f64::from(i) * FRAME_MS;
            if i == 55 {
                body.act(&mut animator, motion, key, now + 350.);
            }
            let held = body.frame(
                &mut animator,
                &input(Pose::Standing, None),
                &mut holds,
                &wanted,
                now,
            );
            assert_eq!(held.len(), 1);
            acted |= animator.cued_move().is_some();
            if id == "greatsword" {
                use StandardBone::*;
                let shoulder = body.at(LeftUpperArm);
                let opposite = body.at(RightUpperArm);
                let centre = shoulder.lerp(opposite, 0.5);
                let out = (shoulder - opposite).normalized().unwrap();
                let up = (centre - body.at(Hips)).normalized().unwrap();
                let front = out.cross(up).normalized().unwrap();
                let elbow = body.at(LeftLowerArm) - centre;
                let wrist = body.at(LeftHand) - centre;
                let lead = body.at(RightLowerArm) - centre;
                let joint = body.fixture.profile.node(LeftHand).unwrap();
                let local_axis = body.hands.of(ArmSide::Left).unwrap().grip_axis();
                let hand_axis = body
                    .placed
                    .rotation_quat()
                    .rotate(body.worlds[joint].rotation_quat().rotate(local_axis));
                let along = held[0].frame.basis().1;
                let separation = (elbow - lead).dot(out);
                let angle = hand_axis.dot(along).clamp(-1., 1.).acos().to_degrees();
                // After blending in, both elbows must frame the torso
                // and the lower hand must wrap along the hilt in guard.
                assert!(
                    separation > (shoulder - opposite).length(),
                    "elbows crossed on frame {i}"
                );
                if now >= HANDED_OVER_MS && i < 55 {
                    assert!(
                        angle < 16.,
                        "support hand {angle} degrees off the hilt on frame {i}"
                    );
                }
                // Previously the elbow crossed the sternum while its
                // hand poked out below the other cuff.
                assert!(
                    elbow.dot(out) > 0.025,
                    "elbow folded into ribs on frame {i}"
                );
                assert!(
                    wrist.dot(front) > 0.035,
                    "support wrist behind chest on frame {i}"
                );
            }
            for (j, side) in [ArmSide::Right, ArmSide::Left].iter().copied().enumerate() {
                let (q, tilt, twist) = wrist_turn(&body, side);
                let step = q.angle_to(prev[j]).to_degrees();
                prev[j] = q;
                let carrying = class != WeaponClass::Bow && (both || side == ArmSide::Right);
                let (bend_limit, roll_limit, step_limit) = if carrying {
                    (30., 30., 12.)
                } else {
                    (45., 60., 18.)
                };
                assert!(
                    tilt <= bend_limit && twist <= roll_limit && (i == 0 || step <= step_limit),
                    "{name} {side:?} frame {i}: bend {tilt}, twist {twist}, change {step}"
                );
            }
        }
        assert!(acted, "{name} played {motion}");
    }
}

fn walking() -> FigureInput {
    input(
        Pose::Standing,
        Some(Pace {
            state: AnimState::Walk,
            step_ms: 1100.0,
            rate: 1.0,
        }),
    )
}

/// How far `point` is from the line through `from` along unit `along`.
fn off_line(point: Vec3, from: Vec3, along: Vec3) -> f32 {
    let to = point - from;
    (to - along * to.dot(along)).length()
}

#[test]
fn a_high_guard_opens_for_the_blow_without_losing_the_grip_or_footing() {
    use StandardBone::*;
    let mut lowered = 0;
    for name in ["knight", "bram", "bandit_captain", "ogre", "goblin"] {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let weapons = body.weapons.clone();
        let h = body.fixture.height_m;
        for (id, socket, arm, elbow, wrist) in [
            (
                "longsword",
                WeaponSocket::RightHand,
                RightUpperArm,
                RightLowerArm,
                RightHand,
            ),
            (
                "scimitar",
                WeaponSocket::LeftHand,
                LeftUpperArm,
                LeftLowerArm,
                LeftHand,
            ),
            (
                "handaxe",
                WeaponSocket::RightHand,
                RightUpperArm,
                RightLowerArm,
                RightHand,
            ),
        ] {
            let item = weapons.resolve(id).unwrap();
            let req = request(&item, id, socket, false, h);
            let mut animator = body.fixture.driven(Some(item.meta.class));
            let mut holds = FigureHolds::default();
            for i in 0..=45 {
                let now = f64::from(i) * FRAME_MS;
                let mut held = body.frame(
                    &mut animator,
                    &input(Pose::Standing, None),
                    &mut holds,
                    &[req],
                    now,
                );
                if i < 18 {
                    continue;
                }
                let prop = &mut held[0];
                let local =
                    crate::weapons::drawn_tip(req.meta, [prop.girth.unwrap_or(1.); 2]) * req.scale;
                // Some standby clips already point down or away. Exercise
                // an actual raised guard at contact on both sides of every
                // rig, keeping the natural clip on the other samples.
                if i == 28 {
                    let pivot = body.at(arm);
                    let dir = prop.frame.origin + prop.frame.rotation.rotate(local) - pivot;
                    let turn = df_rig::Quat::from_to(
                        dir.normalized().unwrap(),
                        Vec3::new(0., 0.24, 1.).normalized().unwrap(),
                    );
                    let joint = body.fixture.profile.node(arm).unwrap();
                    let parent = body.placed.rotation_quat()
                        * body.worlds[body.model.rig.parent(joint).unwrap()].rotation_quat();
                    body.locals[joint].rotation =
                        (parent.inverse() * turn * parent * body.locals[joint].rotation)
                            .normalized();
                    body.model
                        .rig
                        .world_matrices(&body.locals, &mut body.worlds);
                    prop.frame.origin = pivot + turn.rotate(prop.frame.origin - pivot);
                    prop.frame.rotation = (turn * prop.frame.rotation).normalized();
                }
                let old = prop.frame;
                let chain = [LeftFoot, RightFoot, Head, arm].map(|b| body.at(b));
                let hinge = |body: &Body| {
                    (body.at(elbow) - body.at(arm))
                        .normalized()
                        .unwrap()
                        .dot((body.at(elbow) - body.at(wrist)).normalized().unwrap())
                };
                let before = hinge(&body);
                let hand = old.rotation.inverse().rotate(body.at(wrist) - old.origin);
                let age = (i as f32 - 28.) / 30.;
                prop.open_guard(
                    &mut PosedRig {
                        rig: &body.model.rig,
                        profile: &body.fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: &body.placed,
                    },
                    &req,
                    Vec3::new(0., 0., h),
                    age,
                    0.,
                );
                let frame = prop.frame;
                let y = (old.origin + old.rotation.rotate(local)).y;
                let after = (frame.origin + frame.rotation.rotate(local)).y;
                assert!((hinge(&body) - before).abs() < 0.0001);
                assert_eq!(chain, [LeftFoot, RightFoot, Head, arm].map(|b| body.at(b)));
                assert!(
                    (body.at(wrist) - frame.origin - frame.rotation.rotate(hand)).length()
                        < h * 0.0001
                );
                if !(-0.235..0.435).contains(&age) {
                    assert_eq!(old, frame);
                }
                if i == 28 && y - after > 0.08 * h {
                    lowered += 1;
                }
                assert!(after >= y.min(0.) - 0.0001, "{id} {name} floor {after}");
            }
        }
    }
    assert_eq!(lowered, 15, "only {lowered} high guards opened");
}

#[test]
fn a_two_hand_guard_yields_without_peeling_either_wrist_away() {
    use StandardBone::*;
    let mut lowers = 0;
    for name in ["knight", "bram", "bandit_captain", "ogre", "goblin"] {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let weapons = body.weapons.clone();
        let item = weapons.resolve("greatsword").unwrap();
        let h = body.fixture.height_m;
        let req = request(&item, "greatsword", WeaponSocket::RightHand, true, h);
        let mut a = body.fixture.driven(Some(item.meta.class));
        let mut holds = FigureHolds::default();
        for i in 0..=45 {
            let now = f64::from(i) * FRAME_MS;
            let mut held = body.frame(
                &mut a,
                &input(Pose::Standing, None),
                &mut holds,
                &[req],
                now,
            );
            if i < 18 {
                continue;
            }
            let prop = &mut held[0];
            let old = prop.frame;
            let positions = |body: &Body| {
                [LeftUpperArm, RightUpperArm, LeftFoot, RightFoot, Head].map(|b| body.at(b))
            };
            let fixed = positions(&body);
            let distances = |body: &Body, frame: df_rig::SocketFrame| {
                [LeftHand, RightHand, LeftLowerArm, RightLowerArm]
                    .map(|b| frame.rotation.inverse().rotate(body.at(b) - frame.origin))
            };
            let before = distances(&body, old);
            let age = (i as f32 - 28.) / 30.;
            prop.open_guard(
                &mut PosedRig {
                    rig: &body.model.rig,
                    profile: &body.fixture.profile,
                    locals: &mut body.locals,
                    worlds: &mut body.worlds,
                    placed: &body.placed,
                },
                &req,
                Vec3::new(0., 0., h),
                age,
                0.,
            );
            assert_eq!(positions(&body), fixed);
            for (p, q) in before.into_iter().zip(distances(&body, prop.frame)) {
                assert!(
                    (p - q).length() < h * 0.0001,
                    "{name} moved an arm off the shaft at {age}"
                );
            }
            let local =
                crate::weapons::drawn_tip(req.meta, [prop.girth.unwrap_or(1.); 2]) * req.scale;
            let height = |f: df_rig::SocketFrame| (f.origin + f.rotation.rotate(local)).y;
            if i == 28 {
                let drop = height(old) - height(prop.frame);
                eprintln!("GUARD {name} drop={drop} height={h}");
                if drop > 0.08 * h {
                    lowers += 1;
                }
            }
            if !(-0.235..0.435).contains(&age) {
                assert_eq!(old, prop.frame);
            }
        }
    }
    assert_eq!(lowers, 5, "only {lowers} guards lowered");
}

#[test]
fn close_guard_clears_a_shorter_entrant() {
    let mut body = Body::from_fixture(Fixture::for_character(Some("ogre")));
    let mut animator = body.fixture.driven(Some(WeaponClass::TwoHandedHafted));
    let weapons = body.weapons.clone();
    let weapon = weapons.resolve("greatclub").unwrap();
    let wanted = [request(
        &weapon,
        "greatclub",
        WeaponSocket::RightHand,
        true,
        body.fixture.height_m,
    )];
    let mut holds = FigureHolds::default();
    let mut guard = Default::default();
    for frame in 0..=48 {
        let now = frame as f64 * FRAME_MS;
        let fixture = &body.fixture;
        animator.update(
            &fixture.manifest,
            &fixture.clips,
            &input(Pose::Standing, None),
            now,
        );
        let mut pose = animator.pose(&fixture.clips, &fixture.bind, now);
        crate::animator::on_square(&mut pose);
        let range = 3.2 - 2.33 * ((frame as f32 - 16.) / 15.).clamp(0., 1.);
        animator.track(
            &mut pose,
            &fixture.bind,
            Some([0., -0.85, range]),
            false,
            now,
        );
        let rig = &body.model.rig;
        fixture.profile.pose_locals(rig, &pose, &mut body.locals);
        rig.world_matrices(&body.locals, &mut body.worlds);
        holds.guard = animator.guard_share();
        let held = holds.pose(
            &body.hands,
            &wanted,
            fixture.height_m,
            &mut PosedRig {
                rig,
                profile: &fixture.profile,
                locals: &mut body.locals,
                worlds: &mut body.worlds,
                placed: &body.placed,
            },
            now,
        );
        guarded_grip(&mut body, &mut guard, now, Some(ArmSide::Left));
        if frame >= 16 {
            let grip = &held[0];
            let [tip, base] = crate::weapons::weapon_ends(&weapon.meta)
                .map(|p| grip.frame.origin + grip.frame.rotation.rotate(p) * wanted[0].scale);
            let mut separation = f32::INFINITY;
            for i in 0..=20 {
                let point = tip.lerp(base, i as f32 / 20.);
                separation = separation.min(point.x.hypot(point.z - range));
            }
            assert!(
                separation > 0.55,
                "frame {frame} cleared the entrant by only {separation} m"
            );
        }
    }
}

#[test]
fn unarmed_contact_on_the_shipped_punches() {
    use crate::animator::{Punch, contact_share, on_square, sole_contact::Advance};
    use df_rig::{IkBackend, IkPose, Quat, TwoBoneIkConfig};
    let mut body = Body::from_fixture(Fixture::for_character(Some("assassin")));
    let height = body.fixture.height_m;
    let defender = 2.8;
    let gap = Vec3::new(0., 0., 1.524 * 1.5 * 2f32.sqrt());
    for (motion, ms, side) in [
        ("jab", 1000., ArmSide::Left),
        ("uppercut", 633., ArmSide::Right),
        ("hook", 500., ArmSide::Left),
    ] {
        let mut a = body.fixture.driven(None);
        let stand = input(Pose::Standing, None);
        let moment = CueMoment {
            at_ms: 500.,
            now_ms: 500.,
            role: Some(Role::Actor),
            fallback: Some((AnimState::Melee, 60)),
            act_release_ms: Some(ms),
        };
        let fitted = body.fixture.fitted(&cue(1, motion, None), &moment);
        let start = fitted.at_ms;
        a.cue(fitted);
        let take = Punch::new(motion, start + ms, defender).unwrap();
        assert_eq!(take.side, side);
        let socket = if side == ArmSide::Left {
            WeaponSocket::LeftHand
        } else {
            WeaponSocket::RightHand
        };
        let mut guard = Default::default();
        let mut contact = false;
        for frame in 0..=48 {
            let now = start + frame as f64 * FRAME_MS;
            let delta = ((now - take.at_ms) * 0.001) as f32;
            let root = Advance::sample(delta, take.distance(gap, height), height).root;
            let target = gap - root + Vec3::UP * (0.72 * defender);
            let fixture = &body.fixture;
            a.update(&fixture.manifest, &fixture.clips, &stand, now);
            let mut pose = a.pose(&fixture.clips, &fixture.bind, now);
            on_square(&mut pose);
            a.track(
                &mut pose,
                &fixture.bind,
                Some([0., 0.7, target.z]),
                false,
                now,
            );
            let rig = &body.model.rig;
            fixture.profile.pose_locals(rig, &pose, &mut body.locals);
            rig.world_matrices(&body.locals, &mut body.worlds);
            let palm = |body: &Body| {
                body.fixture
                    .profile
                    .socket_frames(&body.worlds, &body.placed, Quat::IDENTITY)[socket.index()]
                .unwrap()
                .origin
            };
            let goal = take.goal(body.at(StandardBone::UpperChest), target, height);
            let desired = palm(&body).lerp(goal, contact_share(delta));
            if contact_share(delta) > 0. {
                IkBackend::default().solver().solve_arm(
                    &mut IkPose {
                        rig,
                        profile: &fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: body.placed,
                    },
                    desired,
                    TwoBoneIkConfig {
                        side,
                        deadzone_m: 0.,
                        full_blend_m: 0.,
                        max_reach_share: 0.975,
                    },
                );
            }
            guard_frame(&mut body, &mut guard, now);
            if delta.abs() < 0.002 {
                assert_eq!(a.cued_move(), Some(motion));
                let error = (palm(&body) - goal).length();
                assert!(error < 0.03, "{motion} missed the torso by {error} m");
                assert!(wrist_turn(&body, side).1 < 30., "{motion} bent the wrist");
                contact = true;
            }
        }
        assert!(contact);
    }
}

#[test]
fn a_long_shaft_stays_in_both_hands_through_a_guard_walk_and_thrust() {
    for (id, class, key) in [
        ("halberd", WeaponClass::Polearm, "polearm"),
        ("quarterstaff", WeaponClass::Staff, "staff"),
    ] {
        let mut body = Body::new();
        let mut animator = body.fixture.driven(Some(class));
        let weapons = body.weapons.clone();
        let weapon = weapons.resolve(id).expect("a shipped weapon");
        let wanted = [request(
            &weapon,
            id,
            WeaponSocket::RightHand,
            true,
            body.fixture.height_m,
        )];
        let mut holds = FigureHolds::default();
        let mut thrust = false;
        for i in 0..210 {
            let figure = if (45..120).contains(&i) {
                walking()
            } else {
                input(Pose::Standing, None)
            };
            if i == 120 {
                body.act(&mut animator, "thrust", key, 4300.);
            }
            let now_ms = f64::from(i) * FRAME_MS;
            let held = body.frame(&mut animator, &figure, &mut holds, &wanted, now_ms);
            if now_ms < HANDED_OVER_MS {
                continue;
            }
            let off = held[0].off_hand.expect("a supporting hand");
            let wrist = body.at(StandardBone::LeftHand);
            let gap = off_line(wrist, held[0].frame.origin, held[0].frame.basis().1);
            thrust |= animator.cued_move().is_some();
            assert!(off.weight >= 0.7, "{id} at frame {i}: {off:?}");
            assert!(
                gap <= body.hand_length_m(ArmSide::Left),
                "{id} at frame {i}: {gap} m"
            );
        }
        assert!(thrust, "{id} played the thrust");
    }
}

#[test]
fn a_machine_driven_figure_keeps_both_hands_on_a_two_handed_weapon() {
    let mut body = Body::new();
    let mut animator = body.fixture.driven(Some(WeaponClass::TwoHandedBlade));
    let weapons = body.weapons.clone();
    let resolved = weapons.resolve("greatsword").expect("the greatsword");
    let wanted = [request(
        &resolved,
        "greatsword",
        WeaponSocket::RightHand,
        true,
        body.fixture.height_m,
    )];
    let mut holds = FigureHolds::default();
    let standing = input(Pose::Standing, None);
    // A guard, a walk, then a strike and the guard after it.
    let phases = [
        ("guard", standing, 0.0, 1500.0),
        ("walk", walking(), 1500.0, 4000.0),
        ("strike", standing, 4000.0, 7000.0),
    ];
    for (phase, figure, from_ms, to_ms) in phases {
        if phase == "strike" {
            body.act(
                &mut animator,
                "strike_right_to_left",
                "two_handed_blade",
                4300.0,
            );
        }
        let mut now_ms = from_ms;
        let mut struck = false;
        while now_ms < to_ms {
            let held = body.frame(&mut animator, &figure, &mut holds, &wanted, now_ms);
            struck |= animator.cued_move().is_some();
            if now_ms >= HANDED_OVER_MS {
                let label = format!("{phase} at {now_ms:.0} ms");
                assert!(
                    animator.arms_by_hold(),
                    "{label}: the hold poses the arms, not the page's corrections"
                );
                let [held] = held.as_slice() else {
                    panic!("{label}: one weapon is held, {held:?}");
                };
                assert_eq!(held.side, ArmSide::Right);
                // The weapon hand: the grip lies in the palm, within the hand's own length
                // of its wrist.
                let wrist = body.at(StandardBone::RightHand);
                let reach_m = (held.frame.origin - wrist).length();
                assert!(
                    reach_m <= body.hand_length_m(ArmSide::Right),
                    "{label}: the grip is {reach_m} m from the weapon hand's wrist"
                );
                // The off hand: wholly on the weapon (the library's own measure), its wrist
                // within its hand's length of the shaft, on the handle's side of the grip.
                let off = held.off_hand.expect("a second hand on the greatsword");
                assert_eq!(off.weight, 1.0, "{label}: {off:?}");
                assert_eq!(off.closed_share, 1.0, "{label}: {off:?}");
                let shaft = held.frame.rotation.rotate(Vec3::UP);
                let off_wrist = body.at(StandardBone::LeftHand);
                let aside_m = off_line(off_wrist, held.frame.origin, shaft);
                assert!(
                    aside_m <= body.hand_length_m(ArmSide::Left),
                    "{label}: the off wrist is {aside_m} m off the shaft"
                );
                let second_m = resolved.meta.secondary_grip_m.expect("a second grip")
                    * resolved.drawn_scale(body.fixture.height_m);
                let along_m = (off_wrist - held.frame.origin).dot(shaft);
                assert!(
                    (along_m - second_m).abs() <= body.hand_length_m(ArmSide::Left),
                    "{label}: the off wrist is {along_m} m along the shaft, its grip {second_m}"
                );
            }
            now_ms += FRAME_MS;
        }
        assert_eq!(struck, phase == "strike", "{phase}: the cued strike played");
    }
}

#[test]
fn a_one_handed_weapon_and_a_bow_are_in_the_grip_hand_by_the_hold_alone() {
    let cases = [
        (
            WeaponClass::OneHandedBlade,
            "longsword",
            WeaponSocket::RightHand,
            ArmSide::Right,
            ("strike_right_to_left", "one_handed_blade"),
        ),
        (
            WeaponClass::Bow,
            "shortbow",
            WeaponSocket::LeftHand,
            ArmSide::Left,
            ("loose", "bow"),
        ),
    ];
    for (class, id, socket, side, (motion, class_key)) in cases {
        let mut body = Body::new();
        let mut animator = body.fixture.driven(Some(class));
        let weapons = body.weapons.clone();
        let resolved = weapons.resolve(id).expect("a shipped weapon");
        let wanted = [request(&resolved, id, socket, false, body.fixture.height_m)];
        let mut holds = FigureHolds::default();
        let standing = input(Pose::Standing, None);
        body.act(&mut animator, motion, class_key, 1000.0);
        let mut now_ms = 0.0;
        let mut acted = false;
        while now_ms < 3500.0 {
            let before = (class == WeaponClass::Bow).then(|| {
                let fixture = &body.fixture;
                let mut animator = animator.clone();
                animator.update(&fixture.manifest, &fixture.clips, &standing, now_ms);
                let pose = animator.pose(&fixture.clips, &fixture.bind, now_ms);
                let mut locals = Vec::new();
                fixture
                    .profile
                    .pose_locals(&body.model.rig, &pose, &mut locals);
                locals
            });
            let held = body.frame(&mut animator, &standing, &mut holds, &wanted, now_ms);
            acted |= animator.cued_move().is_some();
            if now_ms >= HANDED_OVER_MS {
                let label = format!("{id} at {now_ms:.0} ms");
                assert!(animator.arms_by_hold(), "{label}: the hold poses the arms");
                let [held] = held.as_slice() else {
                    panic!("{label}: one weapon is held, {held:?}");
                };
                assert_eq!(held.side, side, "{label}");
                assert_eq!(held.off_hand, None, "{label}: one hand holds it");
                let reach_m = (held.frame.origin - body.at(hand_bone(side))).length();
                assert!(
                    reach_m <= body.hand_length_m(side),
                    "{label}: the grip is {reach_m} m from its hand's wrist"
                );
                if let Some(before) = before {
                    // A bow keeps the motion's own arms: nothing solves them toward a target.
                    assert_eq!(held.aimed_rad, 0.0, "{label}");
                    assert_eq!(body.locals, before, "{label}: the hold moved no bone");
                }
            }
            now_ms += FRAME_MS;
        }
        assert!(acted, "{id}: the cued move played");
    }
}

#[test]
fn a_figure_the_manifest_s_clips_pose_keeps_the_page_s_arm_corrections() {
    let fixture = Fixture::new();
    let mut plain = Animator::new(&fixture.manifest, 0.0);
    let standing = input(Pose::Standing, None);
    for frame in 0..30 {
        let now_ms = f64::from(frame) * FRAME_MS;
        plain.update(&fixture.manifest, &fixture.clips, &standing, now_ms);
        assert!(!plain.arms_by_hold(), "no machine, no hold");
    }
    // A machine-driven figure that falls is the page's again once the machine has let go.
    let mut fixture = fixture;
    let mut driven = fixture.driven(Some(WeaponClass::OneHandedBlade));
    let mut now_ms = 0.0;
    while now_ms < 1000.0 {
        driven.update(&fixture.manifest, &fixture.clips, &standing, now_ms);
        now_ms += FRAME_MS;
    }
    assert!(driven.arms_by_hold());
    let down = input(Pose::Down, None);
    while now_ms < 2500.0 {
        driven.update(&fixture.manifest, &fixture.clips, &down, now_ms);
        now_ms += FRAME_MS;
    }
    assert!(!driven.arms_by_hold(), "a figure on the floor is not held");
}

#[test]
fn a_hold_is_kept_while_the_weapon_stays_and_made_again_when_it_changes() {
    let mut body = Body::new();
    let mut animator = body.fixture.driven(Some(WeaponClass::OneHandedBlade));
    let weapons = body.weapons.clone();
    let sword = weapons.resolve("longsword").expect("the longsword");
    let axe = weapons.resolve("battleaxe").expect("the battleaxe");
    let height_m = body.fixture.height_m;
    let standing = input(Pose::Standing, None);
    let mut holds = FigureHolds::default();
    let with_sword = [request(
        &sword,
        "longsword",
        WeaponSocket::RightHand,
        false,
        height_m,
    )];
    body.frame(&mut animator, &standing, &mut holds, &with_sword, 0.0);
    let kept = holds.clone();
    body.frame(&mut animator, &standing, &mut holds, &with_sword, 0.0);
    assert_eq!(holds, kept, "the same weapon keeps its hold, aim and all");
    let with_axe = [request(
        &axe,
        "battleaxe",
        WeaponSocket::RightHand,
        false,
        height_m,
    )];
    let held = body.frame(&mut animator, &standing, &mut holds, &with_axe, FRAME_MS);
    assert_eq!(held.len(), 1);
    assert_ne!(holds, kept, "another weapon is another hold");
    // A weapon on the back or hip is in no hand: the hold leaves it to its socket.
    let stowed = [HoldRequest {
        socket: WeaponSocket::BackDiagonal,
        ..with_axe[0]
    }];
    let held = body.frame(
        &mut animator,
        &standing,
        &mut holds,
        &stowed,
        2.0 * FRAME_MS,
    );
    assert!(held.is_empty() && holds.is_empty());
}

#[test]
fn engine_reaction_moves_the_shoulder_before_the_attacker_recovers() {
    for name in ["berserker", "ogre", "knight", "wren"] {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let mut animator = body.fixture.driven(Some(WeaponClass::TwoHandedHafted));
        let h = body.fixture.height_m;
        let mut origin = None;
        for i in 0..=66 {
            let now = f64::from(i) * FRAME_MS;
            let mut figure = input(Pose::Standing, None);
            if i == 30 {
                figure.flash = 1.;
                let moment = CueMoment {
                    at_ms: now,
                    now_ms: now,
                    role: Some(Role::Target),
                    fallback: Some((AnimState::Hurt, 42)),
                    act_release_ms: None,
                };
                animator.cue(body.fixture.fitted(&cue(29, "flinch_front", None), &moment));
                animator.act_variant(AnimState::Hurt, now, 42);
            }
            let fixture = &body.fixture;
            animator.update(&fixture.manifest, &fixture.clips, &figure, now);
            let mut pose = animator.pose(&fixture.clips, &fixture.bind, now);
            animator.track(&mut pose, &fixture.bind, Some([0., 0., 2.]), false, now);
            let rig = &body.model.rig;
            fixture.profile.pose_locals(rig, &pose, &mut body.locals);
            rig.world_matrices(&body.locals, &mut body.worlds);
            let step = animator.stagger_step(now, h, 0.);
            if i == 38 {
                let catch = step.unwrap();
                assert!(
                    catch.root.z < -0.065 * h && catch.root.y < -0.025 * h,
                    "{name} {i}"
                );
            } else if i == 29 || i == 66 {
                assert!(step.is_none());
            }
            let head = body.at(StandardBone::Head);
            let chest = body.at(StandardBone::UpperChest);
            let shoulder = body.at(StandardBone::RightUpperArm);
            if i == 29 {
                origin = Some((head, chest, shoulder));
            }
            if i >= 30 {
                let (a, b, c) = origin.unwrap();
                // Measure in body heights. Read the contact, a visible
                // shoulder dip, then the release on the source take.
                let face = (head - a) * (1. / h);
                let ribs = (chest - b) * (1. / h);
                let turn = (shoulder - c).length() / h;
                assert!(
                    face.length() < 0.20,
                    "{name} excessive head travel {face:?}"
                );
                if i == 30 {
                    assert!(face.z < -0.012, "{name} no contact recoil {face:?}");
                }
                if i == 34 {
                    assert_eq!(animator.cued_move(), Some("flinch_front"));
                    assert!(
                        face.z < -0.075 && ribs.z < -0.035,
                        "{name}: {face:?} {ribs:?}"
                    );
                }
                if i == 44 {
                    assert!(face.y < -0.04 && turn > 0.075, "{name}: {face:?} {turn}");
                }
                if i == 66 {
                    assert!(
                        face.length() < 0.05 && turn < 0.055,
                        "{name} failed to recover"
                    );
                }
            }
        }
    }
}

#[test]
fn repeated_low_impacts_turn_a_large_guard_on_opposite_shoulders() {
    let mut body = Body::from_fixture(Fixture::for_character(Some("ogre")));
    let mut shoulder_line = |variant| {
        let fixture = &mut body.fixture;
        let mut animator = fixture.driven(Some(WeaponClass::TwoHandedHafted));
        for i in 0..=35 {
            let now = f64::from(i) * FRAME_MS;
            let mut figure = input(Pose::Standing, None);
            if i == 30 {
                figure.flash = 1.;
                let moment = CueMoment {
                    at_ms: now,
                    now_ms: now,
                    role: Some(Role::Target),
                    fallback: Some((AnimState::Hurt, variant)),
                    act_release_ms: None,
                };
                animator.cue(fixture.fitted(&cue(29, "flinch_front", None), &moment));
            }
            animator.update(&fixture.manifest, &fixture.clips, &figure, now);
            let mut pose = animator.pose(&fixture.clips, &fixture.bind, now);
            animator.track(&mut pose, &fixture.bind, Some([0., -1.35, 3.]), false, now);
            let rig = &body.model.rig;
            fixture.profile.pose_locals(rig, &pose, &mut body.locals);
            rig.world_matrices(&body.locals, &mut body.worlds);
        }
        assert_eq!(animator.cued_move(), Some("flinch_front"));
        (body.at(StandardBone::RightUpperArm) - body.at(StandardBone::LeftUpperArm))
            .normalized()
            .unwrap()
    };
    let a = shoulder_line(114);
    let b = shoulder_line(117);
    assert!((a - b).length() > 0.15, "{a:?} vs {b:?}");
}

#[test]
fn single_hand_cuts_keep_distinct_arcs_without_moving_feet_or_losing_the_grip() {
    use crate::weapon_hold::single_cut;
    for name in ["goblin", "knight", "ogre"] {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let h = body.fixture.height_m;
        let weapons = body.weapons.clone();
        let weapon = weapons.resolve("javelin").unwrap();
        let req = request(&weapon, "javelin", WeaponSocket::RightHand, false, h);
        let target = Vec3::new(0., 0.68 * h, 0.86 * h);
        let mut paths = Vec::new();
        for (key, variation) in [
            ("thrust", 1),
            ("slash", 2),
            ("overhead_strike", 3),
            ("opportunity_strike", 0),
        ] {
            let mut take = cue(1, key, Some("thrown"));
            take.variation = variation;
            let mut animator = body.fixture.driven(Some(WeaponClass::Thrown));
            let mut holds = FigureHolds::default();
            let standing = input(Pose::Standing, None);
            let mut path = Vec::new();
            for i in 0..=45 {
                let now = f64::from(i) * FRAME_MS;
                if i == 18 {
                    let moment = CueMoment {
                        at_ms: now,
                        now_ms: now,
                        role: Some(Role::Actor),
                        fallback: Some((AnimState::Melee, 71)),
                        act_release_ms: Some(700.),
                    };
                    animator.cue(body.fixture.fitted(&take, &moment));
                }
                let t = ((now - 1300.) * 0.001) as f32;
                animator.update(&body.fixture.manifest, &body.fixture.clips, &standing, now);
                let mut pose = animator.pose(&body.fixture.clips, &body.fixture.bind, now);
                if t.abs() > 0.20 {
                    continue;
                }
                let before = pose.clone();
                crate::animator::carry_cut(&mut pose, key, t);
                assert_eq!(pose.hips_travel(), before.hips_travel());
                for bone in [
                    StandardBone::LeftFoot,
                    StandardBone::RightFoot,
                    StandardBone::RightLowerArm,
                    StandardBone::RightHand,
                ] {
                    assert_eq!(pose.rotation(bone), before.rotation(bone));
                }
                let rig = &body.model.rig;
                body.fixture
                    .profile
                    .pose_locals(rig, &pose, &mut body.locals);
                rig.world_matrices(&body.locals, &mut body.worlds);
                let mut placed = PosedRig {
                    rig,
                    profile: &body.fixture.profile,
                    locals: &mut body.locals,
                    worlds: &mut body.worlds,
                    placed: &body.placed,
                };
                let mut held = holds.pose(&body.hands, &[req], h, &mut placed, now);
                let joint = placed.profile.node(StandardBone::RightHand).unwrap();
                let palm = |p: &PosedRig<'_>, held: HeldPose| {
                    let point = p.placed.transform_point(p.worlds[joint].translation());
                    held.frame
                        .rotation
                        .inverse()
                        .rotate(point - held.frame.origin)
                };
                let local = palm(&placed, held[0]);
                let goal = single_cut(key, target, 0., [h, h], t).unwrap();
                HeldPose::stage_contact(
                    &mut held,
                    &mut placed,
                    &req,
                    goal,
                    crate::animator::contact_share(t).powi(2),
                );
                assert!((palm(&placed, held[0]) - local).length() < 1e-5);
                let tip = crate::weapons::drawn_tip(req.meta, [held[0].girth.unwrap_or(1.); 2]);
                path.push(held[0].frame.origin + held[0].frame.rotation.rotate(tip) * req.scale);
            }
            assert!(path.len() >= 10);
            for old in &paths {
                let gap = path
                    .iter()
                    .zip(old)
                    .map(|(&a, &b): (&Vec3, &Vec3)| (a - b).length())
                    .fold(0., f32::max);
                assert!(
                    gap > 0.12 * h,
                    "{name} {key} shares the previous arc, gap {gap}"
                );
            }
            paths.push(path);
        }
    }
}

#[test]
fn dagger_tracks_the_near_surface_without_burying_the_grip() {
    use crate::animator::{contact_share, sole_contact::Advance};
    for name in ["assassin", "vex", "kaelen", "wren", "bram"] {
        for (motion, variant) in [
            ("strike_right_to_left", 0),
            ("thrust", 0),
            ("strike_up", 1),
            ("thrust", 3),
            ("strike_left_to_right", 2),
            ("strike_down", 2),
        ] {
            let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
            let height = body.fixture.height_m;
            let weapons = body.weapons.clone();
            let weapon = weapons.resolve("dagger").unwrap();
            let req = request(&weapon, "dagger", WeaponSocket::RightHand, false, height);
            let mut animator = body.fixture.driven(Some(WeaponClass::Dagger));
            let mut holds = FigureHolds::default();
            let mut guard = df_rig::ElbowGuard::default();
            let standing = input(Pose::Standing, None);
            let gap = Vec3::new(0., 0., 1.524_f32 * 2_f32.sqrt());
            let distance = Advance::distance(gap, height, Some(WeaponClass::Dagger));
            for i in 0..=47 {
                let now = f64::from(i) * FRAME_MS;
                if i == 18 {
                    let moment = CueMoment {
                        at_ms: now,
                        now_ms: now,
                        role: Some(Role::Actor),
                        fallback: Some((AnimState::Melee, 65)),
                        act_release_ms: Some(700.),
                    };
                    let mut attack = cue(13, motion, Some("dagger"));
                    attack.variation = variant;
                    animator.cue(body.fixture.fitted(&attack, &moment));
                }
                let delta = ((now - 1300.) * 0.001) as f32;
                let mut held = body.frame(&mut animator, &standing, &mut holds, &[req], now);
                if delta.abs() > 0.31 {
                    continue;
                }
                let chest = gap - Advance::sample(delta, distance, height).root
                    + Vec3::UP * (height * 0.70);
                let target = chest - Vec3::new(0., 0., height * 0.077);
                let before = body.at(StandardBone::RightHand);
                let local = held[0]
                    .frame
                    .rotation
                    .inverse()
                    .rotate(before - held[0].frame.origin);
                HeldPose::stage_contact(
                    &mut held,
                    &mut PosedRig {
                        rig: &body.model.rig,
                        profile: &body.fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: &body.placed,
                    },
                    &req,
                    target,
                    contact_share(delta),
                );
                let mut grip = held[0];
                let (side, pivot) = grip
                    .contact_pivot(
                        &PosedRig {
                            rig: &body.model.rig,
                            profile: &body.fixture.profile,
                            locals: &mut body.locals,
                            worlds: &mut body.worlds,
                            placed: &body.placed,
                        },
                        &req,
                        contact_share(delta),
                    )
                    .unwrap();
                let hand = |b: &Body| {
                    b.placed * b.worlds[b.fixture.profile.node(StandardBone::RightHand).unwrap()]
                };
                let old = hand(&body);
                crate::weapon_hold::guide_short_arm(
                    &mut PosedRig {
                        rig: &body.model.rig,
                        profile: &body.fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: &body.placed,
                    },
                    side,
                    pivot,
                );
                guard.apply_at_contact(
                    &mut df_rig::IkPose {
                        rig: &body.model.rig,
                        profile: &body.fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: body.placed,
                    },
                    now,
                    side,
                    pivot,
                );
                let shoulder = body.at(StandardBone::RightUpperArm);
                let upper = body.at(StandardBone::RightLowerArm) - shoulder;
                let axis = (pivot - shoulder).normalized().unwrap();
                let bend = upper - axis * axis.dot(upper);
                if axis.y.abs() < 0.65 && bend.length() > 0.025 * height {
                    assert!(
                        bend.y < 0.015 * height,
                        "{name} {motion} v{variant} t {delta:.3} elbow rolled above reach {bend:?}"
                    );
                }
                check_hinges(&body, now);
                let new = hand(&body);
                let turn = new.rotation_quat() * old.rotation_quat().inverse();
                grip.frame.origin =
                    new.translation() + turn.rotate(grip.frame.origin - old.translation());
                grip.frame.rotation = turn * grip.frame.rotation;
                let drift = (body.at(StandardBone::RightHand)
                    - grip.frame.origin
                    - grip.frame.rotation.rotate(local))
                .length();
                let tip = grip.frame.origin
                    + grip.frame.rotation.rotate(crate::weapons::drawn_tip(
                        &weapon.meta,
                        [grip.girth.unwrap(); 2],
                    )) * req.scale;
                let angle = wrist_turn(&body, ArmSide::Right).1;
                let err = (tip - target).length();
                let clear = target.z - grip.frame.origin.z;
                assert!(
                    angle < 36. && drift < 0.005,
                    "{name} {motion} t {delta:.3} angle {angle:.1} drift {drift:.3}"
                );
                if i == 39 {
                    // Keep the straight-on references at 15 cm. On the
                    // angled takes check clearance against the hand itself.
                    if variant == 0 {
                        assert!(clear > 0.15, "{name} {motion} clear {clear:.3}");
                    }
                    assert!(
                        err < 0.015 && clear > 0.5 * body.hand_length_m(side),
                        "{name} {motion} v{variant} err {err:.3} clear {clear:.3}"
                    );
                }
            }
        }
    }
}

#[test]
fn paired_polearms_cross_off_the_body_on_the_parry_frame() {
    use crate::animator::{Crossing, sole_contact::Advance};
    for (name, defender) in [
        ("knight", false),
        ("assassin", true),
        ("bram", false),
        ("kaelen", true),
    ] {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let h = body.fixture.height_m;
        let weapons = body.weapons.clone();
        let item = if defender { "glaive" } else { "halberd" };
        let w = weapons.resolve(item).unwrap();
        let req = request(&w, item, WeaponSocket::RightHand, true, h);
        let mut a = body.fixture.driven(Some(WeaponClass::Polearm));
        let mut holds = FigureHolds::default();
        let mut guard = Default::default();
        let gap = Vec3::new(0., 0., 1.524);
        let distance = Advance::distance(gap, h, Some(WeaponClass::Polearm));
        for i in 0..=54 {
            let now = i as f64 * FRAME_MS;
            if i == 18 {
                let (key, role, state, at_ms) = if defender {
                    ("parry", Role::Target, AnimState::Parry, 1300.)
                } else {
                    ("slash", Role::Actor, AnimState::MeleeHeavy, now)
                };
                let moment = CueMoment {
                    at_ms,
                    now_ms: now,
                    role: Some(role),
                    fallback: Some((state, 119)),
                    act_release_ms: (!defender).then_some(700.),
                };
                a.cue(body.fixture.fitted(&cue(31, key, Some("polearm")), &moment));
            }
            let mut held = body.frame(
                &mut a,
                &input(Pose::Standing, None),
                &mut holds,
                &[req],
                now,
            );
            let t = ((now - 1300.) * 0.001) as f32;
            let Some(pair) = Crossing::between((Vec3::default(), h), (gap, h), t) else {
                continue;
            };
            let mut bind = pair[usize::from(defender)];
            if i == 39 {
                assert_eq!(pair[0].point, pair[1].point);
            }
            if i == 47 {
                assert!((pair[0].point - pair[1].point).length() > h * 0.70);
            }
            bind.point = if defender {
                Vec3::new(-bind.point.x, bind.point.y, gap.z - bind.point.z)
            } else {
                bind.point - Advance::sample(t, distance, h).root
            };
            let feet = [StandardBone::LeftFoot, StandardBone::RightFoot].map(|b| body.at(b));
            HeldPose::stage_crossing(
                &mut held,
                &mut PosedRig {
                    rig: &body.model.rig,
                    profile: &body.fixture.profile,
                    locals: &mut body.locals,
                    worlds: &mut body.worlds,
                    placed: &body.placed,
                },
                &req,
                bind,
            );
            let grip = held[0];
            let before = body.at(StandardBone::RightHand);
            guarded_grip(&mut body, &mut guard, now, Some(ArmSide::Left));
            assert_eq!(
                feet,
                [StandardBone::LeftFoot, StandardBone::RightFoot].map(|b| body.at(b))
            );
            if (49..=54).contains(&i) {
                // Both tips must travel clear of the other torso, even
                // when the original solo clip would finish a full slash.
                let tip = grip.frame.origin
                    + grip
                        .frame
                        .rotation
                        .rotate(crate::weapons::drawn_tip(&w.meta, [grip.girth.unwrap(); 2]))
                        * req.scale;
                let other = gap - Advance::sample(t, distance, h).root;
                let chest = other + Vec3::UP * (0.67 * h);
                let edge = tip - grip.frame.origin;
                let u = ((chest - grip.frame.origin).dot(edge) / edge.dot(edge)).clamp(0., 1.);
                let clearance = (grip.frame.origin + edge * u - chest).length();
                assert!(
                    clearance > h * 0.20,
                    "{name} frame {i} clearance {clearance}"
                );
            }
            if i == 39 {
                let tip = grip
                    .frame
                    .rotation
                    .rotate(crate::weapons::drawn_tip(&w.meta, [grip.girth.unwrap(); 2]))
                    * req.scale;
                let meet = grip.frame.origin + tip * Crossing::EDGE_SHARE;
                let err = (meet - bind.point).length();
                let drift = (body.at(StandardBone::RightHand) - before).length();
                assert!(
                    err < 0.004 && drift < 0.005,
                    "{name} cross {err:.3}, drift {drift:.3} {meet:?} vs {:?}",
                    bind.point
                );
                assert!(meet.y > h && meet.x.abs() > h * 0.26);
            }
        }
    }
}

#[test]
fn paired_cut_meets_the_chest_surface_without_dragging_the_palms() {
    check_paired_cut("heavy", 0)
}

#[test]
fn paired_cut_carries_the_return_stroke_below_the_original_contact() {
    check_paired_cut("strike_right_to_left", 2)
}

#[test]
fn paired_cut_preserves_the_charge_follow_through() {
    check_paired_cut("charge", 0)
}

fn check_paired_cut(motion: &str, variation: u64) {
    use StandardBone::*;
    let class = WeaponClass::TwoHandedHafted;
    let manifest: crate::models::ModelManifest =
        serde_json::from_slice(&std::fs::read(models_folder().join("manifest.json")).unwrap())
            .unwrap();
    let mut crossed = Vec::new();
    for item in ["greataxe", "maul"] {
        let cast = manifest.characters.keys().map(|name| (name.as_str(), 1.));
        for (name, relative_height) in cast.chain([("bram", 0.84), ("berserker", 1.16)]) {
            let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
            let height = body.fixture.height_m;
            let weapons = body.weapons.clone();
            let mut axe = weapons.resolve(item).unwrap();
            let path = models_folder().join("../weapons").join(axe.file);
            let mesh = df_rig::RigidMesh::from_glb(&std::fs::read(path).unwrap()).unwrap();
            let edge = crate::weapons::haft_edge(&axe.meta, &mesh.positions).unwrap();
            assert!(mesh.positions.contains(&edge));
            axe.meta.tip_offset_m = edge;
            let req = request(&axe, item, WeaponSocket::RightHand, true, height);
            let mut animator = body.fixture.driven(Some(class));
            let mut holds = FigureHolds::default();
            let mut guard = df_rig::ElbowGuard::default();
            let standing = input(Pose::Standing, None);
            let defender_height = height * relative_height;
            let chest = Vec3::new(0., 0.62 * defender_height, 0.78 * height);
            let surface = chest - Vec3::new(0., 0., 0.08) * defender_height;
            let face = chest + Vec3::new(0., 0.08, -0.032) * defender_height;
            let mut closest_face = f32::INFINITY;
            let mut clearance = f32::INFINITY;
            let head = body.fixture.profile.node(Head).unwrap();
            let palms = |body: &Body, pose: &HeldPose| {
                pose.haft_palms(&body.fixture.profile, &body.worlds, &body.placed)
                    .unwrap()
            };
            let mut contact = None;
            let mut worst_drift = 0_f32;
            let mut max_curl_gap = [0_f32; 2];
            let mut facing = 0.;
            let mut previous: Option<Vec3> = None;
            let mut peak = 0_f32;
            let mut recovery = Vec::new();
            let bounds = crate::weapon_hold::HaftBounds::measure(&mesh.positions);
            let butt = mesh
                .positions
                .iter()
                .map(|v| v[1])
                .fold(f32::INFINITY, f32::min);
            for frame in 0..=54 {
                let now = f64::from(frame) * FRAME_MS;
                if frame == 18 {
                    let moment = CueMoment {
                        at_ms: now,
                        now_ms: now,
                        role: Some(Role::Actor),
                        fallback: Some((AnimState::MeleeHeavy, 116)),
                        act_release_ms: Some(700.),
                    };
                    let mut action = cue(43, motion, Some(class.key()));
                    action.variation = variation;
                    animator.cue(body.fixture.fitted(&action, &moment));
                }
                let mut held = body.frame(&mut animator, &standing, &mut holds, &[req], now);
                let delta = ((now - 1300.) * 0.001) as f32;
                if !(-0.31..=0.5).contains(&delta) {
                    continue;
                }
                let pivots = held[0].haft_pivots.unwrap();
                let offsets = palms(&body, &held[0]).map(|p| {
                    held[0]
                        .frame
                        .rotation
                        .inverse()
                        .rotate(p - held[0].frame.origin)
                });
                let feet = [LeftFoot, RightFoot].map(|b| body.at(b));
                let gaze = body.worlds[head].rotation_quat();
                HeldPose::stage_hafted_hit(
                    &mut held,
                    &mut PosedRig {
                        rig: &body.model.rig,
                        profile: &body.fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: &body.placed,
                    },
                    &req,
                    chest,
                    defender_height,
                    delta,
                    Some((bounds, 0.)),
                );
                let before = palms(&body, &held[0]);
                guard.apply_measured_grips(
                    &mut df_rig::IkPose {
                        rig: &body.model.rig,
                        profile: &body.fixture.profile,
                        locals: &mut body.locals,
                        worlds: &mut body.worlds,
                        placed: body.placed,
                    },
                    now,
                    pivots,
                );
                check_hinges(&body, now);
                let after = palms(&body, &held[0]);
                let mut grip = held[0];
                grip.frame.origin = grip.frame.origin + (after[0] - before[0]);
                for side in [ArmSide::Right, ArmSide::Left] {
                    let radius = if side == ArmSide::Right {
                        grip.closing_radius_m
                    } else {
                        grip.off_closing_radius_m.unwrap()
                    };
                    let hand = body.hands.of(side).unwrap();
                    let local = hand.handle_middle_m(radius) * (1. / hand.bone_unit_m());
                    let node = body.fixture.profile.node(hand_bone(side)).unwrap();
                    let point = body
                        .placed
                        .transform_point(body.worlds[node].transform_point(local));
                    let rel = grip
                        .frame
                        .rotation
                        .inverse()
                        .rotate(point - grip.frame.origin);
                    let error = rel.x.hypot(rel.z);
                    assert!(
                        error < radius * 0.1,
                        "{motion} {item} {name} {side:?} {delta} off shaft by {error} m"
                    );
                    let index = usize::from(side == ArmSide::Left);
                    max_curl_gap[index] = max_curl_gap[index].max(error);
                }
                let matrix = crate::weapons::weapon_matrix(
                    grip.frame,
                    req.scale,
                    [grip.girth.unwrap(); 2],
                    axe.meta.class,
                );
                let tip = matrix.transform_point(Vec3::from_array(axe.meta.tip_offset_m));
                let edge = Vec3::from_array(axe.meta.tip_offset_m);
                let blade = grip
                    .frame
                    .rotation
                    .rotate(Vec3::new(edge.x, 0., edge.z).normalized().unwrap());
                let handle = matrix.transform_point(Vec3::new(0., butt, 0.));
                let [l, r, hip] = [LeftUpperArm, RightUpperArm, Hips].map(|b| body.at(b));
                let collar = l.lerp(r, 0.5);
                let axis = hip - collar;
                let distance = (0..=32)
                    .map(|step| {
                        let d = handle.lerp(
                            matrix.transform_point(Vec3::new(0., edge.y, 0.)),
                            step as f32 / 32.,
                        ) - collar;
                        (d - axis * (d.dot(axis) / axis.dot(axis)).clamp(0., 1.)).length()
                    })
                    .fold(f32::INFINITY, f32::min)
                    / (l - r).length();
                let ground = mesh
                    .positions
                    .iter()
                    .map(|p| matrix.transform_point(Vec3::from_array(*p)).y)
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    ground >= 0.,
                    "{motion} {item} {name} through ground at {delta}: {ground}"
                );
                if (-0.28..crate::weapon_hold::HAFT_RECOVERY_S).contains(&delta) {
                    assert!(
                        distance > 0.35,
                        "{motion} {item} {name} handle crosses trunk at {delta}: {distance} spans"
                    );
                }
                eprintln!(
                    "MARGIN {motion} {item} {name} {relative_height} {delta:.3} {distance:.3} \
                     {ground:.3}"
                );
                // The contact must carry down through recoil even if the
                // retargeted clip is already lifting the hands for guard.
                if (0.09..0.17).contains(&delta) {
                    assert!(
                        tip.y < chest.y - height * 0.06,
                        "{motion} {item} {name} reversed early at {delta}: {tip:?}"
                    );
                }
                if delta > 0.01 {
                    recovery.push(((tip.y - chest.y) / height * 1000.).round() as i32);
                }
                if (-0.12..=0.12).contains(&delta) {
                    if let Some(pre) = previous {
                        peak = peak.max(pre.dot(blade).clamp(-1., 1.).acos().to_degrees());
                    }
                    previous = Some(blade);
                }
                if delta.abs() < 0.001 {
                    facing = blade.dot(Vec3::new(0.60, -0.80, 0.));
                    contact = Some((tip - surface).length());
                }
                if (-0.14..-0.045).contains(&delta) {
                    closest_face = closest_face.min((tip - face).length() / defender_height);
                }
                if (0.08..0.25).contains(&delta) {
                    let [l, r, hips] = [LeftUpperArm, RightUpperArm, Hips].map(|b| body.at(b));
                    let collar = l.lerp(r, 0.5);
                    let trunk = hips - collar;
                    for (elbow, hand) in [(RightLowerArm, RightHand), (LeftLowerArm, LeftHand)] {
                        let e = body.at(elbow);
                        for point in [e, e.lerp(body.at(hand), 0.45)] {
                            let v = point - collar;
                            let across =
                                v - trunk * (v.dot(trunk) / trunk.dot(trunk)).clamp(0., 1.);
                            clearance = clearance.min(across.length() / (l - r).length());
                        }
                    }
                }
                for (at, local) in after.into_iter().zip(offsets) {
                    let drift =
                        (at - grip.frame.origin - grip.frame.rotation.rotate(local)).length();
                    worst_drift = worst_drift.max(drift);
                }
                assert_eq!(feet, [LeftFoot, RightFoot].map(|b| body.at(b)));
                assert!(body.worlds[head].rotation_quat().angle_to(gaze) < 0.002);
                for side in [ArmSide::Right, ArmSide::Left] {
                    let (_, bend, twist) = wrist_turn(&body, side);
                    assert!(
                        bend < 30. && twist < 30.,
                        "{name} {side:?} at {delta}: {bend}, {twist}"
                    );
                }
            }
            let error = contact.unwrap();
            eprintln!("RECOVERY {motion} {item} {name} {relative_height} {recovery:?}");
            assert!(
                facing > 0.68,
                "{name} {item} leads with the flat, alignment {facing}"
            );
            assert!(
                peak < 45.,
                "{name} {item} edge rolls {peak} degrees per frame"
            );
            eprintln!(
                "CUT {item} {name} scale={relative_height} surface={error:.5}m \
                 drift={worst_drift:.5}m face={closest_face:.3}h ribs={clearance:.3} \
                 edge={facing:.3} peak={peak:.1} curl_m={max_curl_gap:?}"
            );
            assert!(
                closest_face > 0.075,
                "{name} early face contact {closest_face}"
            );
            if clearance <= 0.38 {
                crossed.push((item, name, relative_height, clearance));
            }
            assert!(
                error < height * 0.005,
                "{motion} {name} {item} contact error {error} m"
            );
            assert!(worst_drift < height * 0.005, "{name} drift {worst_drift} m");
        }
    }
    assert!(
        crossed.is_empty(),
        "{motion} recovery crosses ribs {crossed:?}"
    );
}

#[test]
fn polearm_meets_the_lower_ribs_at_the_heavy_cue() {
    use crate::animator::{contact_share, sole_contact::Advance};
    for name in ["knight", "kaelen", "bram", "wren", "bandit_captain"] {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let height = body.fixture.height_m;
        let weapons = body.weapons.clone();
        let weapon = weapons.resolve("halberd").unwrap();
        let req = request(&weapon, "halberd", WeaponSocket::RightHand, true, height);
        let mut a = body.fixture.driven(Some(WeaponClass::Polearm));
        let mut holds = FigureHolds::default();
        let mut guard = Default::default();
        let standing = input(Pose::Standing, None);
        let gap = Vec3::new(0., 0., 1.524 * 2.5_f32.hypot(0.5));
        let distance = Advance::distance(gap, height, Some(WeaponClass::Polearm));
        let mut at_contact = None;
        for i in 0..=47 {
            let now = f64::from(i) * FRAME_MS;
            if i == 18 {
                let moment = CueMoment {
                    at_ms: now,
                    now_ms: now,
                    role: Some(Role::Actor),
                    fallback: Some((AnimState::MeleeHeavy, 116)),
                    act_release_ms: Some(700.),
                };
                a.cue(
                    body.fixture
                        .fitted(&cue(43, "heavy", Some("polearm")), &moment),
                );
            }
            let delta = ((now - 1300.) * 0.001) as f32;
            let mut held = body.frame(&mut a, &standing, &mut holds, &[req], now);
            if delta.abs() > 0.29 {
                continue;
            }
            let target = gap
                - Advance::attack(delta, distance, height, Some(WeaponClass::Polearm)).root
                + Vec3::UP * 1.70;
            let offsets = |body: &Body, grip: HeldPose| {
                [WeaponSocket::RightHand, WeaponSocket::LeftHand].map(|socket| {
                    let palm = body
                        .fixture
                        .profile
                        .socket_frame(
                            socket,
                            &body.worlds,
                            &body.placed,
                            body.placed.rotation_quat(),
                        )
                        .unwrap()
                        .origin;
                    grip.frame
                        .rotation
                        .inverse()
                        .rotate(palm - grip.frame.origin)
                })
            };
            let grips = offsets(&body, held[0]);
            let before = [StandardBone::LeftFoot, StandardBone::RightFoot].map(|b| body.at(b));
            HeldPose::stage_contact(
                &mut held,
                &mut PosedRig {
                    rig: &body.model.rig,
                    profile: &body.fixture.profile,
                    locals: &mut body.locals,
                    worlds: &mut body.worlds,
                    placed: &body.placed,
                },
                &req,
                target,
                contact_share(delta),
            );
            let grip = held[0];
            let tip = grip.frame.origin
                + grip.frame.rotation.rotate(crate::weapons::drawn_tip(
                    &weapon.meta,
                    [grip.girth.unwrap(); 2],
                )) * req.scale;
            let error = (tip - target).length();
            if delta.abs() < 0.001 {
                at_contact = Some(error);
            }
            assert_eq!(
                before,
                [StandardBone::LeftFoot, StandardBone::RightFoot].map(|b| body.at(b))
            );
            guarded_grip(&mut body, &mut guard, now, Some(ArmSide::Left));
            let bends = [ArmSide::Right, ArmSide::Left].map(|side| wrist_turn(&body, side).1);
            let final_offsets = offsets(&body, grip);
            let gaps = [0, 1].map(|i: usize| (final_offsets[i] - grips[i]).length());
            assert!(
                bends.iter().all(|b| *b < 35.),
                "{name} {delta} wrist bends {bends:?}"
            );
            assert!(
                gaps.iter().all(|g| *g < 0.005),
                "{name} {delta} palm drift {gaps:?}"
            );
        }
        assert!(
            at_contact.is_some_and(|d| d < 0.02),
            "{name} contact error {at_contact:?}"
        );
    }
}

#[test]
fn an_aimed_strike_keeps_the_fitted_hand_and_both_feet() {
    let mut body = Body::new();
    let mut animator = body.fixture.driven(Some(WeaponClass::OneHandedBlade));
    let weapons = body.weapons.clone();
    let blade = weapons.resolve("scimitar").unwrap();
    let req = request(
        &blade,
        "scimitar",
        WeaponSocket::RightHand,
        false,
        body.fixture.height_m,
    );
    let mut holds = FigureHolds::default();
    let standing = input(Pose::Standing, None);
    let mut held = Vec::new();
    for i in 0..24 {
        held = body.frame(
            &mut animator,
            &standing,
            &mut holds,
            &[req],
            i as f64 * FRAME_MS,
        );
    }
    let shoulder = body.at(StandardBone::RightUpperArm);
    let feet = [StandardBone::RightFoot, StandardBone::LeftFoot];
    let plant = feet.map(|bone| body.at(bone));
    let tip = |grip: HeldPose| {
        grip.frame.origin
            + grip.frame.rotation.rotate(crate::weapons::drawn_tip(
                &blade.meta,
                [grip.girth.unwrap(); 2],
            )) * req.scale
    };
    let goal =
        shoulder + df_rig::Quat::from_axis_angle(Vec3::UP, 0.53).rotate(tip(held[0]) - shoulder);
    let offset = (body.at(StandardBone::RightHand) - held[0].frame.origin).length();
    HeldPose::stage_contact(
        &mut held,
        &mut PosedRig {
            rig: &body.model.rig,
            profile: &body.fixture.profile,
            locals: &mut body.locals,
            worlds: &mut body.worlds,
            placed: &body.placed,
        },
        &req,
        goal,
        1.,
    );
    assert!((tip(held[0]) - goal).length() < 0.001);
    assert!(
        ((body.at(StandardBone::RightHand) - held[0].frame.origin).length() - offset).abs() < 0.001
    );
    assert_eq!(plant, feet.map(|bone| body.at(bone)));
}

#[test]
fn presenting_the_draw_preserves_feet_and_head_orientation_on_either_side() {
    for side in [ArmSide::Left, ArmSide::Right] {
        let mut body = Body::new();
        let mut animator = body.fixture.driven(Some(WeaponClass::Bow));
        body.frame(
            &mut animator,
            &input(Pose::Standing, None),
            &mut FigureHolds::default(),
            &[],
            0.,
        );
        let feet = [StandardBone::LeftFoot, StandardBone::RightFoot].map(|bone| body.at(bone));
        let head = body.fixture.profile.node(StandardBone::Head).unwrap();
        let gaze = body.worlds[head].rotation_quat();
        let shoulder = if side == ArmSide::Left {
            StandardBone::LeftUpperArm
        } else {
            StandardBone::RightUpperArm
        };
        let start = body.at(shoulder);
        let mut posed = PosedRig {
            rig: &body.model.rig,
            profile: &body.fixture.profile,
            locals: &mut body.locals,
            worlds: &mut body.worlds,
            placed: &body.placed,
        };
        posed.present_draw(side, Vec3::new(0., 1., 9.), 1.);
        assert!(body.at(shoulder).z > start.z);
        assert_eq!(
            feet,
            [StandardBone::LeftFoot, StandardBone::RightFoot].map(|bone| body.at(bone))
        );
        assert!(body.worlds[head].rotation_quat().angle_to(gaze) < 0.002);
    }
}

fn check_draw(body: &mut Body) {
    let mut guard = df_rig::ElbowGuard::default();
    let mut animator = body.fixture.driven(Some(WeaponClass::Bow));
    let weapons = body.weapons.clone();
    let mut bow = weapons.resolve("longbow").expect("bow");
    crate::weapon_hold::curve_nocks(&mut bow);
    let wanted = request(
        &bow,
        "longbow",
        WeaponSocket::LeftHand,
        false,
        body.fixture.height_m,
    );
    let mut holds = FigureHolds::default();
    let standing = input(Pose::Standing, None);
    body.act(&mut animator, "loose", "bow", 1000.);
    for i in 0..=37 {
        let held = body.frame(
            &mut animator,
            &standing,
            &mut holds,
            &[wanted],
            i as f64 * FRAME_MS,
        );
        if i < 35 {
            continue;
        }
        let planted = body.at(StandardBone::LeftFoot);
        let mut grip = held[0];
        let to = Vec3::new(0.4, 0.72, 3.);
        grip.sight_bow(
            &mut PosedRig {
                rig: &body.model.rig,
                profile: &body.fixture.profile,
                locals: &mut body.locals,
                worlds: &mut body.worlds,
                placed: &body.placed,
            },
            &wanted,
            &body.hands,
            to,
            1.,
        );
        guard_frame(body, &mut guard, i as f64 * FRAME_MS);
        for side in [ArmSide::Left, ArmSide::Right] {
            let (_, bend, twist) = wrist_turn(body, side);
            assert!(
                bend <= 45. && twist <= 60.,
                "bow {side:?} {i}: bend {bend}, twist {twist}"
            );
        }
        let hand = body
            .hands
            .string_point(
                ArmSide::Right,
                &body.fixture.profile,
                &body.worlds,
                &body.placed,
            )
            .unwrap();
        let string = held_bow_string(grip.frame, &bow.meta, wanted.scale, Some(hand), true);
        assert_eq!(string.nock, hand);
        let open = finger_closing(&held);
        assert!(open[0].is_none());
        let mut curled = open;
        FigureHands::draw_fingers(&mut curled, ArmSide::Right);
        assert!(curled[0].unwrap().amount > 0.8);
        assert_eq!(curled[1], open[1]);
        let released = held_bow_string(grip.frame, &bow.meta, wanted.scale, Some(hand), false);
        assert!(!released.drawn);
        assert_eq!(released.nock, (released.top + released.bottom) * 0.5);
        let line = (to - string.nock).normalized().unwrap();
        assert!(
            string.arrow.dot(line) > 0.9999,
            "frame {i}: {string:?}, expected {line:?}"
        );
        assert_eq!(body.at(StandardBone::LeftFoot), planted);
        assert!(string.drawn, "frame {i}: {string:?}");
        let axis = (string.top - string.bottom).normalized().unwrap();
        assert!(axis.y > 0.80, "frame {i} bow turned sideways: {axis:?}");
    }
}

#[test]
fn shield_guard_changes_only_the_arm_with_the_strap() {
    let mut fixture = Fixture::new();
    let mut animator = fixture.driven(Some(WeaponClass::OneHandedBlade));
    let pose = animator.pose(&fixture.clips, &fixture.bind, 0.);
    let mut guarded = pose.clone();
    animator.shield_guard(&mut guarded, true, 0.);
    for bone in [
        StandardBone::Hips,
        StandardBone::RightHand,
        StandardBone::RightUpperArm,
        StandardBone::LeftFoot,
    ] {
        assert_eq!(guarded.rotation(bone), pose.rotation(bone));
    }
    let arm = StandardBone::LeftUpperArm;
    assert!(guarded.rotation(arm).angle_to(pose.rotation(arm)) > 0.12);
    let mut unarmed = pose.clone();
    animator.shield_guard(&mut unarmed, false, 100.);
    assert_eq!(unarmed, pose);
}

#[test]
fn a_bow_s_string_follows_the_string_hand_only_while_it_is_drawn() {
    let body = Body::new();
    let bow = body.weapon("shortbow");
    let scale = bow.drawn_scale(body.fixture.height_m);
    let frame = df_rig::SocketFrame {
        origin: Vec3::new(0.2, 1.4, 0.5),
        rotation: df_rig::Quat::IDENTITY,
    };
    let straight = held_bow_string(frame, &bow.meta, scale, None, true);
    assert!(!straight.drawn);
    assert_eq!(straight.nock, (straight.top + straight.bottom) * 0.5);
    let rest = frame
        .matrix(scale)
        .transform_point(Vec3::from_array(bow.meta.tip_offset_m));
    let back = (straight.nock - rest)
        .normalized()
        .expect("a string off the rest");
    let hand = straight.nock + back * (0.3 * bow.meta.length_m * scale);
    let drawn = held_bow_string(frame, &bow.meta, scale, Some(hand), true);
    assert!(drawn.drawn);
    assert_eq!(drawn.nock, hand);
    assert!(
        drawn.arrow.dot(back) < -0.99,
        "the arrow points off the string"
    );
    // Not drawing, a hand before the string, and a hand at the hip leave the string straight.
    let before = straight.nock - back * 0.1;
    let far = straight.nock + back * (2.0 * bow.meta.length_m * scale);
    for (hand, drawing) in [(hand, false), (before, true), (far, true)] {
        let string = held_bow_string(frame, &bow.meta, scale, Some(hand), drawing);
        assert_eq!(string, straight);
    }
}

#[test]
fn the_fingers_close_on_what_is_held_on_the_figure_s_own_skin() {
    let mut body = Body::new();
    let mut animator = body.fixture.driven(Some(WeaponClass::TwoHandedBlade));
    let weapons = body.weapons.clone();
    let resolved = weapons.resolve("greatsword").expect("the greatsword");
    let height_m = body.fixture.height_m;
    let both = [request(
        &resolved,
        "greatsword",
        WeaponSocket::RightHand,
        true,
        height_m,
    )];
    let standing = input(Pose::Standing, None);
    let mut holds = FigureHolds::default();
    let mut held = Vec::new();
    let mut now_ms = 0.0;
    while now_ms < 1000.0 {
        held = body.frame(&mut animator, &standing, &mut holds, &both, now_ms);
        now_ms += FRAME_MS;
    }
    let closing = finger_closing(&held);
    let [Some(right), Some(left)] = closing else {
        panic!("both hands close on the greatsword: {closing:?}");
    };
    assert_eq!((right.amount, left.amount), (1.0, 1.0));
    assert_eq!(right.radius_m, held[0].closing_radius_m);
    assert_eq!(Some(left.radius_m), held[0].off_closing_radius_m);
    let mesh = &body.model.mesh;
    let closed = closed_skin(mesh, &body.hands, &closing).expect("the fingers move");
    assert_eq!(closed.positions.len(), mesh.positions.len());
    assert_eq!(closed.normals.len(), mesh.normals.len());
    let moved = |positions: &[[f32; 3]]| {
        positions
            .iter()
            .zip(&mesh.positions)
            .filter(|(closed, open)| closed != open)
            .count()
    };
    let both_hands = moved(&closed.positions);
    assert!(both_hands > 0, "finger vertices moved");
    // One hand's fingers are fewer than two hands', and an open hand moves nothing.
    let one = closed_skin(mesh, &body.hands, &[closing[0], None]).expect("one hand closes");
    assert!(moved(&one.positions) > 0 && moved(&one.positions) < both_hands);
    assert_eq!(closed_skin(mesh, &body.hands, &[None; 2]), None);
    assert_eq!(finger_closing(&[]), [None; 2]);
}

/// Sample consecutive motion-engine frames with one persistent hold. The
/// fallback audit in weapons_tests poses each source frame in isolation.
#[test]
fn engine_idle_keeps_two_handed_equipment_steady() {
    let manifest: crate::models::ModelManifest =
        serde_json::from_slice(&std::fs::read(models_folder().join("manifest.json")).unwrap())
            .unwrap();
    let mut errors = Vec::new();
    for name in manifest.characters.keys() {
        let mut body = Body::from_fixture(Fixture::for_character(Some(name)));
        let weapons = body.weapons.clone();
        let h = body.fixture.height_m;
        for id in ["greataxe", "greatsword", "quarterstaff", "halberd"] {
            let item = weapons.resolve(id).unwrap();
            let class = crate::weapons::grip_class(item.meta.class, true);
            let req = request(&item, id, WeaponSocket::RightHand, true, h);
            let mut animator = body.fixture.driven(Some(class));
            let mut holds = FigureHolds::default();
            let mut guard = df_rig::ElbowGuard::default();
            let mut last: Option<df_rig::SocketFrame> = None;
            let standing = input(Pose::Standing, None);
            let mut turn = 0_f32;
            let mut shift = 0_f32;
            let (mut bend, mut twist, mut support) = (0_f32, 0_f32, 0_f32);
            for i in 0..160 {
                let now = f64::from(i) * FRAME_MS;
                let held = body.frame(&mut animator, &standing, &mut holds, &[req], now);
                let anchor = |body: &Body| {
                    held[0]
                        .haft_palms(&body.fixture.profile, &body.worlds, &body.placed)
                        .map_or_else(|| body.at(StandardBone::RightHand), |p| p[0])
                };
                let old = anchor(&body);
                let mut ik = df_rig::IkPose {
                    rig: &body.model.rig,
                    profile: &body.fixture.profile,
                    locals: &mut body.locals,
                    worlds: &mut body.worlds,
                    placed: body.placed,
                };
                if let Some(pivots) = held[0].haft_pivots {
                    guard.apply_measured_grips(&mut ik, now, pivots);
                } else {
                    guard.apply_weapon_grips(&mut ik, now, HeldPose::gripping(&held), Some(class));
                }
                if now < HANDED_OVER_MS {
                    continue;
                }
                assert!(animator.arms_by_hold());
                check_hinges(&body, now);
                let mut current = held[0].frame;
                current.origin = current.origin + (anchor(&body) - old);
                if let Some(previous) = last {
                    turn = turn.max(previous.rotation.angle_to(current.rotation).to_degrees());
                    shift = shift.max((current.origin - previous.origin).length() / h);
                }
                for side in [ArmSide::Right, ArmSide::Left] {
                    let (_, flex, roll) = wrist_turn(&body, side);
                    bend = bend.max(flex);
                    twist = twist.max(roll);
                }
                support = support.max(
                    off_line(
                        body.at(StandardBone::LeftHand),
                        current.origin,
                        current.basis().1,
                    ) / body.hand_length_m(ArmSide::Left),
                );
                last = Some(current);
            }
            eprintln!(
                "STEADY {name} {id} turn={turn:.3} shift={shift:.6} bend={bend:.3} \
                 twist={twist:.3} support={support:.4}"
            );
            if turn > 3. || shift > 0.01 / 1.75 || bend >= 30. || twist >= 30. || support > 1. {
                errors.push(format!(
                    "{name} {id} turn {turn:.3} deg shift {:.1} mm bend {bend:.2} twist \
                     {twist:.2} support {support:.3}",
                    shift * h * 1000.
                ));
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

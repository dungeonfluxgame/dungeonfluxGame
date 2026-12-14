use super::*;
use crate::{
    animator::{figure_matrix, footing, stand},
    models::ModelManifest,
    wire::GridSource,
};
use df_rig::{Conventions, RiggedModel};

#[test]
fn blast_contact_uses_radial_direction_and_the_caster_at_dead_centre() {
    for (x, expected) in [(-2., [-1., 0., 0.]), (2., [1., 0., 0.]), (0., [0., 0., 1.])] {
        let mut falls = Falls::default();
        falls.last.base = Vec3::new(x, 1., 0.);
        falls.blast([0., 0., 0.], Some([0., 1., -4.]), 790.);
        let impact = falls.impact.unwrap();
        assert_eq!(impact.direction.to_array(), expected);
        assert_eq!(impact.at_ms, 790.);
        assert!(impact.heavy);
    }
}

fn grid() -> GridView {
    GridView {
        cols: 1,
        rows: 1,
        square_m: 14.,
        origin_m: [-5., 1., -10.],
        heights: vec![Some(1.)],
        walls: vec![],
        drape_cm: (0..16).map(|i| (i % 4) * 4).collect(),
        source: GridSource::Voxels,
    }
}

fn model(id: &str) -> (RiggedModel, RigProfile, f32) {
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let manifest: ModelManifest =
        serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).unwrap()).unwrap();
    let entry = &manifest.characters[id];
    let conventions =
        Conventions::from_json(&std::fs::read(folder.join(manifest.skeletons)).unwrap()).unwrap();
    let model = RiggedModel::from_glb(&std::fs::read(folder.join(&entry.model)).unwrap()).unwrap();
    let profile = RigProfile::new(&model.rig, conventions.get(&entry.convention).unwrap()).unwrap();
    (model, profile, entry.height_m().unwrap())
}

#[test]
fn all_new_rigs_have_a_complete_physical_chain_at_battle_scale() {
    for id in [
        "goblin",
        "bandit",
        "skeleton",
        "ogre",
        "zombie",
        "cultist",
        "bandit_captain",
        "assassin",
        "berserker",
        "knight",
    ] {
        let (model, profile, height) = model(id);
        let footing = footing(&model, &profile);
        let base = [2., 1.06, -3.];
        let placed = figure_matrix(base, 0.75, height / footing.height, &footing, 0.);
        let mut locals = vec![];
        profile.pose_locals(&model.rig, &stand(profile.bind_pose()), &mut locals);
        let mut falls = Falls::default();
        falls.remember(&locals, placed, Vec3::from_array(base), 100.);
        let body = falls.last.body(&model.rig, &profile).expect(id);
        assert!(
            body.point(RagdollPoint::HeadTop).y - base[1] > 0.7 * height,
            "{id}"
        );
        for part in RagdollBody::ALL {
            let (a, b) = part.endpoints();
            let length = (body.point(a) - body.point(b)).length();
            assert!(
                length > 0.005 && length < height * 0.5,
                "{id} {part:?} {length}"
            );
        }
    }
}

#[test]
fn dead_rigs_settle_both_boot_hulls_against_the_local_floor() {
    let grid = grid();
    let library = crate::motion_driver_tests::Fixture::fall_library();
    for id in ["knight", "goblin", "ogre", "bram", "bandit_captain"] {
        let (mut model, profile, height) = model(id);
        model.repair_skin(&profile);
        let hull = footing(&model, &profile);
        let base = Vec3::new(2., 1.06, -3.);
        let mut frame = Frame {
            rig: &model.rig,
            profile: &profile,
            floor: Floor {
                grid: &grid,
                fallback: 1.06,
            },
            base,
            now_ms: 100.,
            condition: Pose::Dead,
            zero_hp: true,
            urgent: false,
            motions: Some(&library),
        };
        let mut falls = Falls::default();
        let (mut locals, mut worlds, mut contacts) = (vec![], vec![], vec![]);
        let pose = stand(profile.bind_pose());
        profile.pose_locals(&model.rig, &pose, &mut locals);
        let placed = figure_matrix(base.to_array(), 0.72, height / hull.height, &hull, 0.);
        falls.remember(&locals, placed, base, 100.);
        falls.impact([2., 1., -0.5], true, 100.);
        assert!(falls.cue("death_collapse", 1));
        let mut worst = 0.0_f32;
        for n in 0..=90 {
            frame.now_ms = 100. + f64::from(n) * 1000. / 30.;
            let mut physical = falls.update(&frame, &pose, placed).unwrap();
            profile.pose_locals(&model.rig, &physical.pose, &mut locals);
            model.rig.world_matrices(&locals, &mut worlds);
            contacts.clear();
            frame.ground_body(&mut physical.placed, &worlds, height, &mut contacts);
            falls.fit_fallen_boots(
                &frame.floor,
                df_rig::IkBackend::default().solver(),
                &mut df_rig::IkPose {
                    rig: &model.rig,
                    profile: &profile,
                    locals: &mut locals,
                    worlds: &mut worlds,
                    placed: physical.placed,
                },
                &hull,
                height,
                &mut contacts,
            );
            {
                let mut gaps = [f32::INFINITY; 2];
                for p in hull.support.iter().take_while(|p| p.leg.is_some()) {
                    let at = physical.placed.transform_point(p.position(&worlds));
                    let side = usize::from(p.leg == Some(df_rig::LegSide::Right));
                    gaps[side] = gaps[side].min(at.y - frame.floor.height(at.x, at.z));
                }
                assert!(gaps.iter().all(|v| v.is_finite()));
                worst = worst.min(gaps[0]).min(gaps[1]);
                if n == 90 {
                    assert!(
                        gaps.iter().all(|v| v.abs() < height * 0.01),
                        "{id} {gaps:?}"
                    );
                }
                if [18, 24, 30, 45, 60, 90].contains(&n) {
                    let pos = |b| {
                        physical
                            .placed
                            .transform_point(worlds[profile.node(b).unwrap()].translation())
                    };
                    let joint_gap = |b| {
                        let p = pos(b);
                        p.y - frame.floor.height(p.x, p.z)
                    };
                    if n == 90 {
                        let at = pos(StandardBone::Hips);
                        if joint_gap(StandardBone::Hips) < height * 0.125 {
                            assert!(
                                contacts.iter().any(|[x, y, z, r]| {
                                    (*x - at.x).hypot(*z - at.z) < 0.001
                                        && (*y - frame.floor.height(*x, *z)).abs() < 0.001
                                        && *r > 0.19 * height
                                }),
                                "{id} no hip shadow at rest {contacts:?}"
                            );
                        }
                    }
                    eprintln!(
                        "REST {id} {n} {height:.2} {:.4} {:.4} hip={:.3} chest={:.3} knees={:.3}/\
                         {:.3}",
                        gaps[0],
                        gaps[1],
                        joint_gap(StandardBone::Hips),
                        joint_gap(StandardBone::Chest),
                        joint_gap(StandardBone::LeftLowerLeg),
                        joint_gap(StandardBone::RightLowerLeg)
                    );
                }
            }
            falls.remember(&locals, physical.placed, base, frame.now_ms);
        }
        assert!(worst > -0.003 * height, "{id} penetrated by {} m", -worst);
        eprintln!("PENETRATION {id} {worst:.5}");
    }
}

#[test]
fn a_blast_fall_travels_through_intermediate_poses_on_the_shipped_skeleton() {
    let grid = grid();
    let library = crate::motion_driver_tests::Fixture::fall_library();
    let (model, profile, height) = model("skeleton");
    let footing = footing(&model, &profile);
    let base = Vec3::new(2., 1.06, -3.);
    let mut frame = Frame {
        rig: &model.rig,
        profile: &profile,
        floor: Floor {
            grid: &grid,
            fallback: 1.06,
        },
        base,
        now_ms: 100.,
        condition: Pose::Dead,
        zero_hp: true,
        urgent: false,
        motions: Some(&library),
    };
    let mut falls = Falls::default();
    let mut locals = vec![];
    let mut worlds = vec![];
    let mut contacts = vec![];
    let pose = stand(profile.bind_pose());
    profile.pose_locals(&model.rig, &pose, &mut locals);
    let placed = figure_matrix(base.to_array(), 0., height / footing.height, &footing, 0.);
    falls.remember(&locals, placed, base, 100.);
    falls.blast([2., 1., 2.], None, 100.);
    assert!(falls.cue("death_collapse", 1));
    let mut heads = vec![];
    for n in 0..=72 {
        frame.now_ms = 100. + f64::from(n) * 1000. / 30.;
        let mut physical = falls.update(&frame, &pose, placed).unwrap();
        profile.pose_locals(&model.rig, &physical.pose, &mut locals);
        model.rig.world_matrices(&locals, &mut worlds);
        contacts.clear();
        frame.ground_body(&mut physical.placed, &worlds, height, &mut contacts);
        falls.remember(&locals, physical.placed, base, frame.now_ms);
        let head = physical
            .placed
            .transform_point(worlds[profile.node(StandardBone::Head).unwrap()].translation());
        heads.push((head.y - frame.floor.height(head.x, head.z)) / height);
    }
    assert!(heads[0] > 0.75);
    assert!(heads[60..].iter().all(|h| (0.025..0.22).contains(h)));
    // At 30 Hz, preserve the intervening arc, even across the transition
    // from the motion clip to the independent rigid bodies.
    assert!(
        heads
            .windows(2)
            .all(|pair| (pair[0] - pair[1]).abs() < 0.12),
        "{heads:.3?}"
    );
    assert!(heads.iter().filter(|h| (0.25..0.72).contains(*h)).count() >= 8);
}

#[test]
fn prone_uses_real_velocity_then_sleeps_on_drape_and_recovers() {
    let grid = grid();
    let library = crate::motion_driver_tests::Fixture::fall_library();
    let (model, profile, height) = model("bandit");
    let footing = footing(&model, &profile);
    let base = Vec3::new(2., 1.06, -3.);
    let mut frame = Frame {
        rig: &model.rig,
        profile: &profile,
        floor: Floor {
            grid: &grid,
            fallback: 1.06,
        },
        base,
        now_ms: 100.,
        condition: Pose::Prone,
        zero_hp: false,
        urgent: false,
        motions: Some(&library),
    };
    let mut falls = Falls::default();
    let mut locals = vec![];
    let mut worlds = vec![];
    let mut contacts = vec![];
    let pose = stand(profile.bind_pose());
    profile.pose_locals(&model.rig, &pose, &mut locals);
    let placed = figure_matrix(base.to_array(), 0.55, height / footing.height, &footing, 0.);
    let mut previous = placed;
    previous.0[12] -= 0.03;
    falls.remember(&locals, previous, base, 70.);
    falls.remember(&locals, placed, base, 100.);
    falls.impact([2., 1., -5.], true, 100.);
    assert!(falls.cue("knockdown", 1));
    let start = falls
        .update(&frame, &pose, placed)
        .expect("begins on the rig");
    let fall = falls.fall.as_ref().unwrap();
    assert!(Arc::ptr_eq(
        fall.entering.as_ref().unwrap(),
        &library.fall_clip(CombatMove::Knockdown, 1).unwrap()
    ));
    let solver = fall.solver.as_ref().unwrap();
    assert_eq!(solver.backend(), RagdollBackend::Rapier);
    assert_eq!(solver.mode(), RagdollMode::Knockback);
    let v = solver.body_velocity(RagdollBody::Chest);
    assert!(
        v.x > 0.8 && v.z > 1.,
        "inherited travel and directional impact {v:?}"
    );
    assert_eq!(
        start.pose,
        falls.update(&frame, &pose, placed).unwrap().pose
    );
    for n in 1..=155 {
        frame.now_ms = 100. + f64::from(n) * 1000. / 30.;
        let mut physical = falls.update(&frame, &pose, placed).unwrap();
        profile.pose_locals(&model.rig, &physical.pose, &mut locals);
        model.rig.world_matrices(&locals, &mut worlds);
        contacts.clear();
        frame.ground_body(&mut physical.placed, &worlds, height, &mut contacts);
        falls.remember(&locals, physical.placed, base, frame.now_ms);
    }
    assert!(falls.fall.as_ref().unwrap().solver.is_none());
    let body = falls.last.body(frame.rig, &profile).unwrap();
    let chest = body.point(RagdollPoint::Chest);
    let gap = chest.y - frame.floor.height(chest.x, chest.z);
    assert!(
        (0.0..0.6).contains(&gap),
        "resting chest above terrain: {gap}"
    );
    assert!(!contacts.is_empty());
    // A deliberate relocation carries the fallen body once. Sharing its
    // destination or holding still there adds no further world travel.
    let original = falls.update(&frame, &pose, placed).unwrap();
    let drag = Vec3::new(0.45, 0., -0.76);
    frame.base = base + drag;
    frame.now_ms += 40.;
    let moved = falls.update(&frame, &pose, placed).unwrap();
    assert!((moved.placed.translation() - original.placed.translation() - drag).length() < 1e-5);
    assert_eq!(moved.pose, original.pose);
    for _ in 0..12 {
        frame.now_ms += 40.;
        let settled = falls.update(&frame, &pose, placed).unwrap();
        assert_eq!(settled.placed, moved.placed);
        assert_eq!(settled.pose, moved.pose);
    }
    frame.base = base;
    frame.now_ms += 40.;
    let returned = falls.update(&frame, &pose, placed).unwrap();
    assert!((returned.placed.translation() - original.placed.translation()).length() < 1e-5);
    assert!(falls.cue("get_up_from_front", 2));
    frame.condition = Pose::Standing;
    for n in 1..=46 {
        frame.now_ms += 1000. / 30.;
        if let Some(mut physical) = falls.update(&frame, &pose, placed) {
            let recovery = falls.fall.as_ref().unwrap().recovery.as_ref().unwrap();
            let expected = library.fall_clip(recovery.plan.get_up, 2).unwrap();
            assert!(Arc::ptr_eq(&recovery.clip, &expected));
            profile.pose_locals(&model.rig, &physical.pose, &mut locals);
            model.rig.world_matrices(&locals, &mut worlds);
            frame.ground_body(&mut physical.placed, &worlds, height, &mut contacts);
            falls.remember(&locals, physical.placed, base, frame.now_ms);
            if n == 1 {
                let now = falls
                    .last
                    .body(frame.rig, &profile)
                    .unwrap()
                    .point(RagdollPoint::Chest);
                assert!(
                    (chest - now).length() < 0.15,
                    "get-up starts at {chest:?}, got {now:?}"
                );
            }
        }
    }
    assert!(falls.fall.is_none());
}

#[test]
fn zero_hp_writhes_past_the_sleep_cap_until_healed_or_dead() {
    let grid = grid();
    let (model, profile, height) = model("bandit");
    let footing = footing(&model, &profile);
    let base = Vec3::new(2., 1.06, -3.);
    let mut frame = Frame {
        rig: &model.rig,
        profile: &profile,
        floor: Floor {
            grid: &grid,
            fallback: base.y,
        },
        base,
        now_ms: 100.,
        condition: Pose::Down,
        zero_hp: true,
        urgent: false,
        motions: None,
    };
    let mut falls = Falls::default();
    let mut locals = vec![];
    let pose = stand(profile.bind_pose());
    profile.pose_locals(&model.rig, &pose, &mut locals);
    let placed = figure_matrix(base.to_array(), 0.55, height / footing.height, &footing, 0.);
    falls.remember(&locals, placed, base, 100.);
    falls.impact([2., 1., -5.], true, 100.);
    let mut last = None;
    let mut motion = 0.;
    for n in 0..=210 {
        frame.now_ms = 100. + f64::from(n) * 1000. / 30.;
        let sample = falls.update(&frame, &pose, placed).unwrap();
        profile.pose_locals(&model.rig, &sample.pose, &mut locals);
        falls.remember(&locals, sample.placed, base, frame.now_ms);
        if n >= 150 {
            let solver = falls.fall.as_ref().unwrap().solver.as_ref().unwrap();
            assert_eq!(solver.reflex_action(), df_anim::ReflexAction::Writhe);
            let wrist = solver.point(RagdollPoint::RightWrist);
            if let Some(before) = last {
                motion += (wrist - before).length();
            }
            last = Some(wrist);
        }
    }
    assert!(motion > 0.04, "right wrist moved only {motion}m in 2s");
    let paused = falls.update(&frame, &pose, placed).unwrap();
    assert_eq!(
        paused.pose,
        falls.update(&frame, &pose, placed).unwrap().pose
    );
    frame.condition = Pose::Prone;
    frame.zero_hp = false;
    let healed = falls.update(&frame, &pose, placed).unwrap();
    assert!(healed.pose.hips_travel().x.is_finite());
    assert_eq!(
        falls.fall.as_ref().unwrap().reflex,
        RagdollReflex::Defend {
            once_down: DownReaction::CoverUp
        }
    );
    frame.condition = Pose::Dead;
    frame.zero_hp = true;
    falls.update(&frame, &pose, placed).unwrap();
    assert_eq!(falls.fall.as_ref().unwrap().reflex, RagdollReflex::Off);
}

#[test]
fn dying_mid_fall_releases_without_standing_or_replaying_the_blow() {
    let grid = grid();
    let (model, profile, height) = model("goblin");
    let footing = footing(&model, &profile);
    let base = Vec3::new(2., 1.06, -3.);
    let mut frame = Frame {
        rig: &model.rig,
        profile: &profile,
        floor: Floor {
            grid: &grid,
            fallback: 1.06,
        },
        base,
        now_ms: 100.,
        condition: Pose::Down,
        zero_hp: false,
        urgent: false,
        motions: None,
    };
    let mut falls = Falls::default();
    let mut locals = vec![];
    let pose = stand(profile.bind_pose());
    profile.pose_locals(&model.rig, &pose, &mut locals);
    let placed = figure_matrix(base.to_array(), 0.55, height / footing.height, &footing, 0.);
    falls.remember(&locals, placed, base, 100.);
    for _ in 0..9 {
        frame.now_ms += 50.;
        let physical = falls.update(&frame, &pose, placed).unwrap();
        profile.pose_locals(&model.rig, &physical.pose, &mut locals);
        falls.remember(&locals, physical.placed, base, frame.now_ms);
    }
    assert_eq!(
        falls.fall.as_ref().unwrap().reflex,
        RagdollReflex::Defend {
            once_down: DownReaction::BlackOut
        }
    );
    let last = falls
        .last
        .body(frame.rig, &profile)
        .unwrap()
        .point(RagdollPoint::Hips);
    frame.condition = Pose::Dead;
    let dead = falls.update(&frame, &pose, placed).unwrap();
    profile.pose_locals(&model.rig, &dead.pose, &mut locals);
    falls.remember(&locals, dead.placed, base, frame.now_ms);
    let hip = falls
        .last
        .body(frame.rig, &profile)
        .unwrap()
        .point(RagdollPoint::Hips);
    assert!((hip - last).length() < 0.01);
    assert_eq!(falls.fall.as_ref().unwrap().reflex, RagdollReflex::Off);
    frame.now_ms = 0.;
    assert!(falls.update(&frame, &pose, placed).is_none());
    assert!(falls.fall.is_none());
}

#[test]
fn tint_waits_for_ground_and_an_existing_corpse_is_dark_at_once() {
    let mut tint = FallTint::default();
    let dark = [0.22, 0.2, 0.2];
    let normal = [0.6, 0.9, 0.7];
    assert_eq!(tint.sample(Pose::Standing, normal, 0.), normal);
    assert_eq!(tint.sample(Pose::Dead, dark, 100.), normal);
    assert_eq!(tint.sample(Pose::Dead, dark, 540.), normal);
    let middle = tint.sample(Pose::Dead, dark, 900.);
    assert!(middle[0] > dark[0] && middle[0] < normal[0]);
    assert_eq!(tint.sample(Pose::Dead, dark, 1400.), dark);
    assert_eq!(FallTint::default().sample(Pose::Dead, dark, 5.), dark);

    let mut falls = Falls::default();
    falls.first_seen(Pose::Dead);
    assert!(falls.was_down);
}

#[test]
fn a_carried_prop_follows_the_grip_then_pivots_when_the_floor_intervenes() {
    let manifest: crate::weapons::WeaponManifest =
        serde_json::from_str(include_str!("../../../assets/battle/weapons/manifest.json")).unwrap();
    let sword = manifest.resolve("longsword").unwrap();
    let grid = grid();
    let floor = Floor {
        grid: &grid,
        fallback: 1.06,
    };
    let socket = SocketFrame {
        origin: Vec3::new(2., 2., -3.),
        rotation: Quat::IDENTITY,
    };
    let held = socket.with_grip_cant(8.);
    let offset = Carry::from_world(socket, held);
    assert!(
        offset
            .follow(socket, &sword.meta, 1., &floor)
            .rotation
            .angle_to(held.rotation)
            < 0.001
    );
    let hand = SocketFrame {
        origin: Vec3::new(2., 1.17, -3.),
        rotation: Quat::from_axis_angle(Vec3::new(1., 0., 0.), 3.0),
    };
    let at = offset.follow(hand, &sword.meta, 1., &floor);
    let tip = at.origin + at.rotation.rotate(Vec3::UP) * sword.meta.tip_offset_m[1];
    assert_eq!(at.origin, hand.origin);
    assert!(tip.y >= floor.height(tip.x, tip.z), "tip {tip:?}");
}

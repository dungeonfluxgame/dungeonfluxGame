use super::*;
use crate::wire::{GridSource, GridView};

fn terrain() -> GridView {
    GridView {
        cols: 1,
        rows: 1,
        square_m: 8.,
        origin_m: [-4., 0., -4.],
        heights: vec![Some(0.37)],
        walls: vec![],
        source: GridSource::Voxels,
        drape_cm: (0..16).map(|i| 3 * (i % 4)).collect(),
    }
}

fn shape() -> Shape {
    Shape::new(&[
        [-0.02, -0.15, 0.01],
        [0.02, -0.15, -0.01],
        [-0.015, 0.82, -0.01],
        [0.015, 0.82, 0.01],
        [0.12, 0., 0.],
        [-0.12, 0., 0.],
    ])
}

fn release<'a>(shape: &'a Shape, floor: &'a Floor<'a>) -> Release<'a> {
    Release {
        fallback: Transform {
            translation: Vec3::new(0.1, 1.42, 0.),
            rotation: Quat::from_axis_angle(Z, -0.42),
            scale: Vec3::new(1.2, 0.88, 0.92),
        }
        .matrix(),
        shape,
        material: Material::for_item("scimitar", WeaponClass::OneHandedBlade),
        floor,
        base: Vec3::new(0., 0.41, 0.),
        side: X,
        now_ms: 75.,
    }
}

#[test]
fn death_and_zero_hp_down_release_only_hand_slots() {
    for socket in WeaponSocket::ALL {
        for pose in [Pose::Standing, Pose::Down, Pose::Prone] {
            assert!(!Hands::Holding.next(pose, false, false).released(socket));
        }
        for pose in [Pose::Down, Pose::Dead] {
            assert_eq!(
                Hands::Holding.next(pose, true, true).released(socket),
                matches!(socket, WeaponSocket::LeftHand | WeaponSocket::RightHand)
            );
        }
    }
}

#[test]
fn a_zero_hp_drop_survives_death_and_recovery_without_another_impact() {
    let grid = terrain();
    let floor = Floor {
        grid: &grid,
        fallback: 0.37,
    };
    let shape = shape();
    let mut r = release(&shape, &floor);
    let mut slot = Slot::default();
    slot.hold(r.fallback, 50.);
    let mut hands = Hands::Holding.next(Pose::Down, true, true);
    for n in 0..150 {
        r.now_ms += 1000. / 30.;
        slot.drop_item(&r);
        assert_ne!(hands, Hands::Holding);
        if n == 80 {
            hands = hands.next(Pose::Dead, true, true);
        }
        assert!(!slot.reset_if_needed(hands == Hands::Holding, true, r.now_ms));
    }
    let last = slot.dropped.as_ref().unwrap().matrix();
    hands = hands.next(Pose::Standing, false, true);
    assert_eq!(hands, Hands::Empty);
    r.now_ms += 1000.;
    let (matrix, impact) = slot.drop_item(&r);
    assert_eq!(matrix, last);
    assert!(impact.is_none());
    hands = hands.next(Pose::Standing, false, false);
    assert_eq!(hands, Hands::Holding);
    assert!(slot.reset_if_needed(hands == Hands::Holding, true, r.now_ms));
}

#[test]
fn a_live_drop_inherits_motion_bounces_and_sleeps_then_clears_on_revival() {
    let grid = terrain();
    let floor = Floor {
        grid: &grid,
        fallback: 0.37,
    };
    let shape = shape();
    let mut r = release(&shape, &floor);
    let mut slot = Slot::default();
    let mut before = r.fallback;
    before.0[12] -= 0.025;
    slot.hold(before, 25.);
    slot.hold(r.fallback, 50.);
    let (start, hit) = slot.drop_item(&r);
    assert!(hit.is_none());
    let mut shadows = Vec::new();
    slot.contacts(&floor, &mut shadows);
    assert!(shadows.is_empty());
    for (a, b) in start.0.into_iter().zip(r.fallback.0) {
        assert!((a - b).abs() < 1e-5);
    }
    assert!(slot.dropped.as_ref().unwrap().velocity.x > 1.3);
    let (paused, hit) = slot.drop_item(&r);
    assert_eq!(paused, start);
    assert!(hit.is_none());
    let mut contacts = 0;
    let mut first_hit = None;
    let mut bounced = false;
    for n in 1..=150 {
        r.now_ms = 75. + f64::from(n) * 1000. / 30.;
        assert!(!slot.reset_if_needed(false, true, r.now_ms));
        let (pose, hit) = slot.drop_item(&r);
        assert!(pose.0.iter().all(|v| v.is_finite()));
        let body = slot.dropped.as_ref().unwrap();
        if n == 8 {
            assert!(pose.rotation_quat().angle_to(start.rotation_quat()) > 0.3);
            assert!(body.position.y < 1.55);
        }
        if let Some(hit) = hit {
            contacts += 1;
            first_hit.get_or_insert(n);
            assert!((hit.point.y - floor.height(hit.point.x, hit.point.z) - SKIN).abs() < 0.001);
            assert!(hit.speed > 0.);
        }
        if first_hit.is_some() && body.velocity.y > 0.15 {
            bounced = true;
        }
        for &p in &shape.points {
            let at = pose.transform_point(p);
            assert!(at.y >= floor.height(at.x, at.z) - 0.001);
        }
    }
    let body = slot.dropped.as_ref().unwrap();
    assert!(body.asleep && body.contact(&floor).0.abs() < 0.002);
    assert!((1..=3).contains(&contacts));
    assert!((7..=23).contains(&first_hit.unwrap()));
    assert!(bounced);
    slot.contacts(&floor, &mut shadows);
    assert!((1..=4).contains(&shadows.len()));
    for [x, y, z, radius] in shadows {
        assert!((y - floor.height(x, z)).abs() < 0.001);
        assert!(radius > 0. && radius <= 0.094);
    }
    let frozen = body.matrix();
    r.now_ms += 1000.;
    assert_eq!(slot.drop_item(&r).0, frozen);
    assert!(slot.reset_if_needed(true, true, r.now_ms));
    assert!(slot.dropped.is_none() && slot.last.is_none());
}

#[test]
fn slender_drops_tip_in_the_death_shot_even_after_a_dead_centre_landing() {
    let mut grid = terrain();
    grid.drape_cm.fill(0);
    let floor = Floor {
        grid: &grid,
        fallback: 0.37,
    };
    for (axis, width, length) in [(X, Z, 0.65), (Vec3::UP, X, 1.2), (Z, X, 1.8)] {
        let depth = axis.cross(width);
        let shape = Shape::new(&[
            (axis * 0.5).to_array(),
            (axis * -0.5).to_array(),
            (width * 0.03).to_array(),
            (width * -0.03).to_array(),
            (depth * 0.03).to_array(),
            (depth * -0.03).to_array(),
        ]);
        for cancelled in [false, true] {
            let mut r = release(&shape, &floor);
            r.fallback = Transform {
                translation: Vec3::UP * (floor.height(0., 0.) + 0.5 * length + 0.36),
                rotation: Quat::from_to(axis, Vec3::UP),
                scale: Vec3::splat(length),
            }
            .matrix();
            let mut slot = Slot::default();
            slot.hold(r.fallback, 50.);
            slot.drop_item(&r);
            let body = slot.dropped.as_mut().unwrap();
            if cancelled {
                // Worst case when inherited motion cancels the release.
                body.velocity = Vec3::ZERO;
                body.spin = Vec3::ZERO;
            }
            let mut impact = None;
            let mut steep_frames = 0;
            let mut worst = 0;
            for frame in 1..=135 {
                let cue = body.advance(r.now_ms + f64::from(frame) * 1000. / 30., &floor);
                if cue.is_some() {
                    impact.get_or_insert(frame);
                }
                if impact.is_some() && body.rotation.rotate(axis).y.abs() > 0.86 {
                    steep_frames += 1;
                    worst = worst.max(steep_frames);
                } else {
                    steep_frames = 0;
                }
            }
            eprintln!(
                "drop {length} m, cancelled={cancelled}, first impact frame {impact:?}, longest \
                 upright hold {worst} frames at 30 fps"
            );
            assert!(impact.is_some() && worst <= 12);
            assert!(body.asleep && body.rotation.rotate(axis).y.abs() < 0.2);
        }
    }
}

#[test]
fn flat_equipment_rolls_off_either_edge_and_spreads_its_contact_shadow() {
    let grid = terrain();
    let floor = Floor {
        grid: &grid,
        fallback: 0.37,
    };
    let shape = shape();
    for tilt in [-1.57, -1.3, 1.3, 1.57] {
        let mut r = release(&shape, &floor);
        r.fallback = Transform {
            translation: Vec3::new(0., 0.56, 0.),
            rotation: Quat::from_axis_angle(Z, 0.5 * std::f32::consts::PI)
                * Quat::from_axis_angle(Vec3::UP, tilt),
            scale: Vec3::new(1., 1., 1.),
        }
        .matrix();
        let mut slot = Slot::default();
        slot.hold(r.fallback, 42.);
        for n in 0..=36 {
            r.now_ms = 75. + f64::from(n) * 1000. / 30.;
            slot.drop_item(&r);
        }
        let body = slot.dropped.as_ref().unwrap();
        let normal = surface_normal(&floor, body.position);
        assert!(body.rotation.rotate(Z).dot(normal).abs() > 0.97, "{tilt}");
        assert!(body.contact(&floor).0.abs() < 0.002);
        let mut shadows = Vec::new();
        slot.contacts(&floor, &mut shadows);
        assert_eq!(shadows.len(), 4);
        assert!((shadows[3][0] - shadows[0][0]).abs() > 0.55);
    }
}

#[test]
fn first_snapshot_is_quiet_and_rewind_forgets_the_item() {
    let grid = terrain();
    let shape = shape();
    let floor = Floor {
        grid: &grid,
        fallback: 0.37,
    };
    let mut r = release(&shape, &floor);
    let mut slot = Slot::default();
    let (start, cue) = slot.drop_item(&r);
    assert!(cue.is_none());
    r.now_ms += 200.;
    let (again, cue) = slot.drop_item(&r);
    assert_eq!(start, again);
    assert!(cue.is_none());
    assert!(slot.dropped.as_ref().unwrap().contact(&floor).0.abs() < 0.001);
    assert!(slot.reset_if_needed(false, true, 0.));
    assert!(slot.dropped.is_none());
}

#[test]
fn contact_audio_is_grounded_and_energy_scaled() {
    use crate::audio_cues::Anchor;
    let mut waveforms = vec![];
    for material in [Material::Metal, Material::Wood, Material::Focus] {
        let mut hit = Impact {
            point: Vec3::new(1., 0.4, 2.),
            speed: 3.,
            material,
        };
        let play = hit.play(180.);
        assert_eq!(Material::from_sound(&play.sound), Some(material));
        assert_eq!(play.anchor, Anchor::Point(hit.point.to_array()));
        assert_eq!(play.at_ms, 180.);
        hit.speed = 0.9;
        assert!(play.gain_db > hit.play(200.).gain_db + 7.);
        let pcm = material.sample();
        assert!(pcm.iter().all(|s| s.is_finite() && s.abs() <= 0.9));
        assert!(pcm.iter().take(240).any(|s| s.abs() > 0.35));
        assert!(pcm.last().unwrap().abs() < 0.001);
        assert!(!waveforms.contains(&pcm));
        waveforms.push(pcm);
    }
}

#[test]
fn trapped_slings_roll_clear_on_either_shoulder_at_each_body_scale() {
    let grid = terrain();
    let floor = Floor {
        grid: &grid,
        fallback: 0.37,
    };
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/weapons");
    let manifest: crate::weapons::WeaponManifest =
        serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).unwrap()).unwrap();
    for id in [
        "light_crossbow",
        "heavy_crossbow",
        "longbow",
        "quarterstaff",
        "greatsword",
    ] {
        let item = manifest.resolve(id).unwrap();
        let mesh =
            df_rig::RigidMesh::from_glb(&std::fs::read(folder.join(item.file)).unwrap()).unwrap();
        let shape = Shape::new(&mesh.positions);
        let class = item.meta.class;
        for h in [1.08, 1.76, 2.75] {
            for sign in [-1., 1.] {
                let span = 0.115 * h;
                let chest = Vec3::UP * (floor.height(0., 0.) + 0.08 * h);
                let shoulder = chest + X * (sign * span);
                let scale = item.drawn_scale(h);
                let rotation = if class == WeaponClass::Crossbow {
                    Quat::IDENTITY
                } else {
                    Quat::from_to(Z, -Vec3::UP)
                };
                let start = df_rig::SocketFrame {
                    origin: chest - Vec3::UP * span,
                    rotation,
                };
                let settled = shape.rest_sling(
                    start,
                    class,
                    scale,
                    item.girth,
                    [chest, shoulder, chest + Z * span],
                    &floor,
                );
                let world = crate::weapons::weapon_matrix(settled, scale, item.girth, class);
                assert!((world.transform_point(shape.centre).x - shoulder.x) * sign > 0.5 * span);
                let gap = mesh
                    .positions
                    .iter()
                    .map(|&v| {
                        let p = world.transform_point(Vec3::from_array(v));
                        p.y - floor.height(p.x, p.z)
                    })
                    .fold(f32::INFINITY, f32::min);
                assert!((-0.01..0.012).contains(&gap), "{id} {h} {sign} gap {gap}");
                let clear = shape.rest_sling(
                    start,
                    class,
                    scale,
                    item.girth,
                    [
                        chest + Vec3::UP * h,
                        shoulder + Vec3::UP * h,
                        chest + Vec3::UP * h + Z * span,
                    ],
                    &floor,
                );
                assert_eq!(clear, start);
            }
        }
    }
}

#[test]
fn shipped_props_land_on_the_scan_at_their_drawn_scale() {
    let grid = terrain();
    let floor = Floor {
        grid: &grid,
        fallback: 0.37,
    };
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/weapons");
    let manifest: crate::weapons::WeaponManifest =
        serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).unwrap()).unwrap();
    for (id, height) in [
        ("scimitar", 1.10),
        ("greatsword", 1.75),
        ("longbow", 1.75),
        ("quarterstaff", 1.75),
        ("dagger", 1.75),
    ] {
        let item = manifest.resolve(id).unwrap();
        let mesh =
            df_rig::RigidMesh::from_glb(&std::fs::read(folder.join(item.file)).unwrap()).unwrap();
        let shape = Shape::new(&mesh.positions);
        let mut r = release(&shape, &floor);
        r.material = Material::for_item(id, item.meta.class);
        r.fallback = crate::weapons::weapon_matrix(
            df_rig::SocketFrame {
                origin: Vec3::new(-0.26, 0.41 + height * 0.61, 0.16),
                rotation: Quat::from_axis_angle(X, 0.27) * Quat::from_axis_angle(Z, 0.65),
            },
            item.drawn_scale(height),
            item.girth,
            item.meta.class,
        );
        let mut slot = Slot::default();
        slot.hold(r.fallback, 50.);
        let mut sounds = 0;
        for n in 0..=132 {
            r.now_ms = 75. + f64::from(n) * 1000. / 30.;
            if slot.drop_item(&r).1.is_some() {
                sounds += 1;
            }
        }
        let body = slot.dropped.as_ref().unwrap();
        let world = body.matrix();
        assert!(
            body.asleep && (1..=3).contains(&sounds),
            "{id}: {} contacts",
            sounds
        );
        let lowest = mesh
            .positions
            .iter()
            .map(|&p| {
                let v = world.transform_point(Vec3::from_array(p));
                v.y - floor.height(v.x, v.z)
            })
            .fold(f32::INFINITY, f32::min);
        assert!(
            (-0.01..0.012).contains(&lowest),
            "{id} floor gap {lowest} m"
        );
    }
}

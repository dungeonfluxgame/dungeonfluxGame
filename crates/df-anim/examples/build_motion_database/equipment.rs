//! Repeatable, in-place handoffs for the standard skeleton. One route for each
//! class, plus the back sling used by long thrown items. No captured data.
use super::*;
use df_rig::{Quat, StandardPose, Vec3, WeaponSocket};

fn arm(pose: &mut StandardPose, left: bool, upper: Vec3, fore: Vec3) {
    use StandardBone::*;
    let (a, b) = if left {
        (LeftUpperArm, LeftLowerArm)
    } else {
        (RightUpperArm, RightLowerArm)
    };
    let turn = Quat::from_to(a.rest_direction(), upper);
    pose.set_rotation(a, turn);
    pose.set_rotation(
        b,
        Quat::from_to(b.rest_direction(), turn.inverse().rotate(fore)),
    );
}

fn keys(class: WeaponClass, back: bool) -> [StandardPose; 4] {
    let left = matches!(class, WeaponClass::Bow | WeaponClass::Shield);
    let sign = if left { 1. } else { -1. };
    let mut relaxed = StandardPose::REST;
    for l in [true, false] {
        let s = if l { 1. } else { -1. };
        arm(
            &mut relaxed,
            l,
            Vec3::new(s * 0.22, -1., -0.12),
            Vec3::new(-s * 0.12, -1., 0.46),
        );
    }
    let mut touch = relaxed.clone();
    let mut clear = relaxed.clone();
    let mut guard = relaxed.clone();
    let long = class.default_length_m().min(2.) * 0.5;
    if back {
        // Open the elbow outward, then bring it forward clear of the head.
        arm(
            &mut touch,
            left,
            Vec3::new(sign * 0.65, 0.53, 0.75),
            Vec3::new(-sign * 0.55, 0.32, -0.92),
        );
        arm(
            &mut clear,
            left,
            Vec3::new(sign * 0.95, 0.18, 0.72),
            Vec3::new(-sign * 0.16, 1., 0.14 + 0.22 * long),
        );
    } else {
        let across = class.default_stow_socket() == WeaponSocket::LeftHip;
        let reach = if across { 0.96 } else { -0.08 };
        arm(
            &mut touch,
            left,
            Vec3::new(reach * 0.56, -1., 0.42),
            Vec3::new(reach, -0.58, -0.16),
        );
        arm(
            &mut clear,
            left,
            Vec3::new(-0.32, -0.91, 0.28),
            Vec3::new(0.27, 0.18 + long * 0.54, 0.88),
        );
    }
    arm(
        &mut guard,
        left,
        Vec3::new(sign * 0.28, -1., 0.40 + long * 0.2),
        Vec3::new(-sign * 0.36, 0.47, 1.),
    );
    if back && class != WeaponClass::Shield {
        arm(
            &mut guard,
            !left,
            Vec3::new(-sign * 0.12, -0.65, 0.65),
            Vec3::new(sign * 0.54, 0.36, 1.),
        );
    }
    [relaxed, touch, clear, guard]
}

fn takes() -> Result<Vec<(MotionRecord, StandardClip)>, String> {
    let mut out = Vec::new();
    for class in WeaponClass::ALL {
        for variant in 0..=usize::from(class == WeaponClass::Thrown) {
            let back = variant == 1
                || matches!(
                    class.default_stow_socket(),
                    WeaponSocket::BackCenter | WeaponSocket::BackDiagonal
                );
            let poses = keys(class, back);
            for movement in [WeaponMove::Equip, WeaponMove::Stow] {
                let equip = movement == WeaponMove::Equip;
                let last = if back { 30 } else { 24 };
                let contact = if back { 11 } else { 9 };
                let clear = last - 9;
                let points = if equip {
                    [0, contact, clear, last]
                } else {
                    [0, contact + 1, clear + 1, last]
                };
                let frames = (0..=last)
                    .map(|frame| {
                        let f = if equip { frame } else { last - frame };
                        let i = usize::from(f > points[1]) + usize::from(f > points[2]);
                        let u = (f - points[i]) as f32 / (points[i + 1] - points[i]) as f32;
                        poses[i].blend(&poses[i + 1], u * u * (3. - 2. * u))
                    })
                    .collect();
                let suffix = if variant == 0 { "" } else { "-v1" };
                let id = format!("{}__{}{suffix}", class.key(), movement.key());
                let clip = StandardClip::from_poses(&id, FRAME_S, frames, None)
                    .map_err(|e| e.to_string())?;
                let step = most_step_deg(&clip);
                if step > MOST_STEP_DEG {
                    return Err(format!("{id}: {step} deg per frame"));
                }
                let key = if equip { points[1] } else { last - points[1] };
                out.push((
                    MotionRecord {
                        file: format!("motions/{id}.clip.json"),
                        weapon_class: Some(class),
                        motion: MotionMove::Weapon(movement),
                        variant,
                        release_s: Some(key as f32 * FRAME_S),
                        fit: MotionImportFit {
                            trunk_pitch_deg: 0.,
                            cycle: None,
                            loop_cut: None,
                        },
                        spell: None,
                        source: MotionSource {
                            model: "DungeonFlux procedural".into(),
                            prompt: format!(
                                "{id} via {}",
                                if back { "back sling" } else { "belt" }
                            ),
                            seed: 0,
                            licence: "DungeonFlux original".into(),
                        },
                        id,
                    },
                    clip,
                ));
            }
        }
    }
    Ok(out)
}

pub(super) fn add(built: &mut Vec<(MotionRecord, StandardClip)>) -> Result<(), String> {
    for (record, clip) in takes()? {
        if !built.iter().any(|(r, _)| r.id == record.id) {
            built.push((record, clip));
        }
    }
    built.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    Ok(())
}

pub(super) fn refresh(root: &Path) -> Result<String, String> {
    let manifest = root.join("motions.json");
    let mut index = MotionIndex::from_json(&std::fs::read(&manifest).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut changed = 0;
    for (record, clip) in takes()? {
        if let Some(old) = index.clips.iter_mut().find(|r| r.id == record.id) {
            if old.source.model != record.source.model {
                return Err(format!("foreign clip {}", old.id));
            }
            *old = record.clone();
        } else {
            index.clips.push(record.clone());
        }
        changed += usize::from(write_if_changed(
            &root.join(record.file),
            clip.to_json().as_bytes(),
        )?);
    }
    index.clips.sort_by(|a, b| a.id.cmp(&b.id));
    let json = index.to_json();
    MotionDatabase::load(json.as_bytes(), |file| std::fs::read(root.join(file)).ok())
        .map_err(|e| e.to_string())?;
    write_if_changed(&manifest, json.as_bytes())?;
    Ok(format!("Updated {changed} equipment takes\n"))
}

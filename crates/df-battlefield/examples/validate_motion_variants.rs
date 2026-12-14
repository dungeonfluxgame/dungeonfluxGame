//! Check a staged motion database before a local TV preview.
//! `validate_motion_variants <models directory> [clip-id ... | @ids.txt]`
//! uses that directory's motions.json with the project's character manifest.
//! Each line of an ID file is a database record id. No filter checks every take.
//!
//! Every fitted skeleton plays at the figure's dimensions and at two altered
//! limb proportions. The synthetic cases vary skeletal offsets only.
//! This checks retargeting and the hinge guard. Weapon fitting, terrain,
//! contacts, cloth and the appearance of a move need their own playback tests.
#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use serde::Serialize;
use serde_json::json;

use df_anim::{MotionDatabase, MotionFit, MotionIndex};
use df_battlefield::animator::{figure_matrix, footing};
use df_battlefield::models::ModelManifest;
use df_rig::{
    Conventions, ELBOW_MAX_FLEXION_DEG, ElbowGuard, IkBackend, IkPose, KNEE_MAX_FLEXION_DEG, Mat4,
    Rig, RigProfile, RiggedModel, StandardBone, StandardClip, StandardPose, Transform, Vec3,
};

const USAGE: &str = "validate_motion_variants <models directory> [clip-id ... | @ids.txt]";
const TOLERANCE: f32 = 0.001;

struct Shape {
    label: &'static str,
    scale: f32,
    arms: [f32; 2],
    legs: [f32; 2],
}

const SHAPES: [Shape; 3] = [
    Shape {
        label: "manifest",
        scale: 1.,
        arms: [1., 1.],
        legs: [1., 1.],
    },
    Shape {
        label: "short_long_arms",
        scale: 0.72,
        arms: [1.12, 1.25],
        legs: [0.86, 0.92],
    },
    Shape {
        label: "tall_short_arms",
        scale: 1.38,
        arms: [0.86, 0.76],
        legs: [1.17, 1.10],
    },
];

struct Limb {
    root: StandardBone,
    nodes: [usize; 3],
    arm: bool,
}

struct Body {
    name: String,
    rig: Rig,
    profile: RigProfile,
    limbs: Vec<Limb>,
    placements: [Mat4; SHAPES.len()],
}

impl Body {
    fn load(root: &Path) -> Result<Vec<Self>, String> {
        let manifest: ModelManifest = serde_json::from_slice(&read(root, "manifest.json")?)
            .map_err(|error| error.to_string())?;
        let conventions = Conventions::from_json(&read(root, &manifest.skeletons)?)
            .map_err(|error| error.to_string())?;
        if manifest.characters.is_empty() {
            return Err("empty character manifest".to_owned());
        }
        let mut bodies = Vec::new();
        for (name, entry) in manifest.characters {
            let model = RiggedModel::from_glb(&read(root, &entry.model)?)
                .map_err(|error| format!("{name}: {error}"))?;
            let convention = conventions
                .get(&entry.convention)
                .map_err(|error| format!("{name}: {error}"))?;
            let profile = RigProfile::new(&model.rig, convention)
                .map_err(|error| format!("{name}: {error}"))?;
            let feet = footing(&model, &profile);
            let height_m = entry
                .height_m()
                .ok_or_else(|| format!("{name}: missing height"))?;
            let scale = height_m / feet.height;
            if !(scale.is_finite() && scale > 0.) {
                return Err(format!("{name}: invalid body scale"));
            }
            let placements = SHAPES
                .each_ref()
                .map(|s| figure_matrix([0.; 3], 0.63, scale * s.scale, &feet, 0.));
            use StandardBone::{
                LeftFoot, LeftHand, LeftLowerArm, LeftLowerLeg, LeftUpperArm, LeftUpperLeg,
                RightFoot, RightHand, RightLowerArm, RightLowerLeg, RightUpperArm, RightUpperLeg,
            };
            let mut limbs = Vec::new();
            for (arm, bones) in [
                (true, [LeftUpperArm, LeftLowerArm, LeftHand]),
                (true, [RightUpperArm, RightLowerArm, RightHand]),
                (false, [LeftUpperLeg, LeftLowerLeg, LeftFoot]),
                (false, [RightUpperLeg, RightLowerLeg, RightFoot]),
            ] {
                let [Some(a), Some(b), Some(c)] = bones.map(|bone| profile.node(bone)) else {
                    return Err(format!("{name}: incomplete {bones:?}"));
                };
                limbs.push(Limb {
                    root: bones[0],
                    nodes: [a, b, c],
                    arm,
                });
            }
            bodies.push(Self {
                name,
                rig: model.rig,
                profile,
                limbs,
                placements,
            });
        }
        Ok(bodies)
    }
}

fn read(root: &Path, file: &str) -> Result<Vec<u8>, String> {
    let path = root.join(file);
    fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
}

impl Limb {
    fn links(&self, worlds: &[Mat4], placed: Mat4) -> [Vec3; 2] {
        let [a, b, c] = self
            .nodes
            .map(|i| placed.transform_point(worlds[i].translation()));
        [b - a, c - b]
    }

    fn check(&self, pose: &IkPose<'_>, lengths: [f32; 2]) -> Result<(), String> {
        let links = self.links(pose.worlds, pose.placed);
        let front = pose
            .profile
            .bone_front(self.root, pose.worlds)
            .and_then(|axis| pose.placed.transform_vector(axis).normalized())
            .ok_or_else(|| format!("{} missing front", self.root.key()))?;
        self.check_links(links, lengths, front)
    }

    fn check_links(&self, links: [Vec3; 2], lengths: [f32; 2], front: Vec3) -> Result<(), String> {
        for (v, rest) in links.into_iter().zip(lengths) {
            let ratio = v.length() / rest;
            if !(ratio.is_finite() && (ratio - 1.).abs() <= TOLERANCE) {
                return Err(format!("{} length ratio {ratio}", self.root.key()));
            }
        }
        let [Some(u), Some(v)] = links.map(Vec3::normalized) else {
            return Err(format!("{} collapsed segment", self.root.key()));
        };
        let (sign, limit) = if self.arm {
            (1., ELBOW_MAX_FLEXION_DEG)
        } else {
            (-1., KNEE_MAX_FLEXION_DEG)
        };
        let fold = sign * front.dot(v - u * u.dot(v));
        if fold < -TOLERANCE {
            return Err(format!("{} reversed fold {fold}", self.root.key()));
        }
        if u.dot(v) < limit.to_radians().cos() - TOLERANCE {
            return Err(format!("{} exceeds {limit} degrees", self.root.key()));
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Failure {
    rig: String,
    shape: &'static str,
    fit: String,
    frame: usize,
    reason: String,
}

#[derive(Serialize)]
struct ResultRow {
    id: String,
    frames: usize,
    checks: usize,
    failures: Vec<Failure>,
}

fn vary(body: &Body, shape: &Shape, locals: &mut [Transform]) {
    for limb in &body.limbs {
        let [_, middle, tip] = limb.nodes;
        let factors = if limb.arm { shape.arms } else { shape.legs };
        for (node, factor) in [middle, tip].into_iter().zip(factors) {
            locals[node].translation = locals[node].translation * factor;
        }
    }
}

fn play(
    body: &Body,
    shape: &Shape,
    placed: Mat4,
    poses: &[StandardPose],
    frame_s: f32,
) -> Result<(), (usize, String)> {
    let mut locals = Vec::new();
    let mut worlds = Vec::new();
    body.profile
        .pose_locals(&body.rig, &StandardPose::REST, &mut locals);
    vary(body, shape, &mut locals);
    body.rig.world_matrices(&locals, &mut worlds);
    let lengths: Vec<_> = body
        .limbs
        .iter()
        .map(|limb| limb.links(&worlds, placed).map(Vec3::length))
        .collect();
    let mut guard = ElbowGuard::default();
    for (frame, standard) in poses.iter().enumerate() {
        body.profile.pose_locals(&body.rig, standard, &mut locals);
        vary(body, shape, &mut locals);
        body.rig.world_matrices(&locals, &mut worlds);
        let mut pose = IkPose {
            rig: &body.rig,
            profile: &body.profile,
            locals: &mut locals,
            worlds: &mut worlds,
            placed,
        };
        guard.apply(&mut pose, frame as f64 * f64::from(frame_s) * 1000.);
        if let Some(node) = pose
            .worlds
            .iter()
            .position(|world| !world.0.iter().all(|x| x.is_finite()))
        {
            return Err((
                frame,
                format!("{} nonfinite transform", body.rig.name(node)),
            ));
        }
        for (limb, &rest) in body.limbs.iter().zip(&lengths) {
            limb.check(&pose, rest).map_err(|why| (frame, why))?;
        }
    }
    Ok(())
}

fn check(row: &mut ResultRow, bodies: &[Body], fit: MotionFit, clip: &StandardClip) {
    let solver = IkBackend::default().solver();
    let mut poses = clip.poses().to_vec();
    for pose in &mut poses {
        solver.enforce_limits(pose);
    }
    for body in bodies {
        for (shape, placed) in SHAPES.iter().zip(body.placements) {
            row.checks += 1;
            match play(body, shape, placed, &poses, clip.frame_s()) {
                Ok(()) => row.frames += poses.len(),
                Err((frame, reason)) => {
                    row.frames += frame + 1;
                    row.failures.push(Failure {
                        rig: body.name.clone(),
                        shape: shape.label,
                        fit: format!("{fit:?}"),
                        frame,
                        reason,
                    });
                }
            }
        }
    }
}

fn validate(
    id: &str,
    db: &mut MotionDatabase,
    staged: &Path,
    bodies: &[Body],
) -> Result<ResultRow, String> {
    let record = db
        .records()
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("unknown clip {id}"))?;
    let missing: Vec<_> = db
        .missing_for_move(record.weapon_class, record.motion, record.variant as u64)
        .into_iter()
        .map(|f| (f.id.to_owned(), f.file.to_owned()))
        .collect();
    for (key, file) in missing {
        db.insert(&key, &read(staged, &file)?)
            .map_err(|error| format!("{key}: {error}"))?;
    }
    let entry = db
        .entries()
        .iter()
        .find(|e| e.record().id == id)
        .ok_or_else(|| format!("unfitted clip {id}"))?;
    let mut row = ResultRow {
        id: id.to_owned(),
        frames: 0,
        checks: 0,
        failures: Vec::new(),
    };
    let whole = entry.clip(MotionFit::WholeBody);
    check(&mut row, bodies, MotionFit::WholeBody, whole);
    for fit in [MotionFit::Overlay, MotionFit::Loop] {
        let clip = entry.clip(fit);
        if !Arc::ptr_eq(whole, clip) {
            check(&mut row, bodies, fit, clip);
        }
    }
    Ok(row)
}

fn run() -> Result<bool, String> {
    let mut args = env::args().skip(1);
    let directory = args.next().ok_or(USAGE)?;
    let staged = Path::new(&directory);
    let index = MotionIndex::from_json(&read(staged, "motions.json")?)
        .map_err(|error| error.to_string())?;
    let mut db = MotionDatabase::of_index(index);
    let mut ids = BTreeSet::new();
    let mut filtered = false;
    for arg in args {
        filtered = true;
        if let Some(path) = arg.strip_prefix('@') {
            let contents = fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
            ids.extend(
                contents
                    .trim_start_matches('\u{feff}')
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            );
        } else {
            ids.insert(arg);
        }
    }
    if !filtered {
        ids.extend(db.records().iter().map(|entry| entry.id.clone()));
    }
    if ids.is_empty() {
        return Err("no motion ids selected".to_owned());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let bodies = Body::load(&root)?;
    let mut rows = Vec::new();
    let mut failures = 0;
    for id in ids {
        match validate(&id, &mut db, staged, &bodies) {
            Ok(row) => {
                failures += usize::from(!row.failures.is_empty());
                rows.push(json!(row));
            }
            Err(error) => {
                failures += 1;
                rows.push(json!({"id":id,"frames":0,"checks":0,"failures":[{"reason":error}]}));
            }
        }
    }
    let rigs: Vec<_> = bodies.iter().map(|b| &b.name).collect();
    println!(
        "{}",
        json!({
            "rigs": rigs, "shapes": SHAPES.each_ref().map(|s| s.label),
            "failed_clips": failures, "clips": rows
        })
    );
    Ok(failures == 0)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            println!("{}", json!({"error":error}));
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knees_and_elbows_have_opposite_folds_at_every_scale() {
        let front = Vec3::new(0., 0., 1.);
        for shape in SHAPES {
            for (root, arm, direction) in [
                (StandardBone::LeftUpperLeg, false, -Vec3::UP),
                (StandardBone::RightUpperArm, true, Vec3::new(-1., 0., 0.)),
            ] {
                let limb = Limb {
                    root,
                    arm,
                    nodes: [0, 1, 2],
                };
                let lengths = if arm { shape.arms } else { shape.legs }.map(|k| k * shape.scale);
                let upper = direction * lengths[0];
                let lower = if arm { front } else { -front } * lengths[1];
                let check = |end| limb.check_links([upper, end], lengths, front);
                assert!(check(lower).is_ok());
                assert!(check(-lower).is_err());
                assert!(check(-direction * lengths[1]).is_err());
                assert!(check(lower * 1.2).is_err());
                assert!(check(Vec3::ZERO).is_err());
                assert!(check(Vec3::splat(f32::NAN)).is_err());
            }
        }
    }
}

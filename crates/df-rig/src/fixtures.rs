//! Shared test fixtures: Maren's rig and clips from `assets/battle/models/`, the convention
//! table, and a second rig built from Maren's skeleton with other bone names, proportions, rest
//! frames and arm rest pose, to prove clips transfer.
use std::path::PathBuf;

use crate::convention::Conventions;
use crate::math::{Mat4, Quat, Vec3};
use crate::rig::{Rig, RigClip, RiggedModel};
use crate::skeleton::{BONE_COUNT, StandardBone};

/// The test rig's convention name and its node name prefix in place of `mixamorig:`.
pub const TEST_CONVENTION: &str = "test_rig";
const TEST_PREFIX: &str = "tr.";
/// The test rig's legs and arms against Maren's.
pub const LEG_SCALE: f32 = 0.6;
pub const ARM_SCALE: f32 = 1.3;

fn models() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
}

pub fn read(file: &str) -> Vec<u8> {
    std::fs::read(models().join(file)).expect("the model file is in the assets")
}

pub fn maren() -> RiggedModel {
    RiggedModel::from_glb(&read("maren/maren-rigged.glb")).expect("Maren's rig reads")
}

pub fn clip(file: &str) -> RigClip {
    RigClip::from_glb(&read(file)).expect("the clip reads")
}

/// The asset table plus the test rig's convention: the mixamo row with renamed nodes.
pub fn conventions() -> Conventions {
    let table = String::from_utf8(read("skeletons.json")).expect("the table is UTF-8");
    let value: serde_json::Value = serde_json::from_str(&table).expect("the table is JSON");
    let mut renamed = value["conventions"]["mixamo"].clone();
    renamed["source"] = serde_json::Value::from("a test rig");
    let renamed: serde_json::Value =
        serde_json::from_str(&renamed.to_string().replace("mixamorig:", TEST_PREFIX))
            .expect("still JSON");
    let mut value = value;
    value["conventions"][TEST_CONVENTION] = renamed;
    Conventions::from_json(value.to_string().as_bytes()).expect("the table reads")
}

fn rename(rig: &mut Rig) {
    for name in &mut rig.names {
        *name = name.replace("mixamorig:", TEST_PREFIX);
    }
}

fn node(rig: &Rig, name: &str) -> usize {
    rig.find(&format!("{TEST_PREFIX}{name}"))
        .expect("the test rig has the node")
}

/// Turns node `name`'s rest frame by `turn` and its children's rest places the other way, so its
/// geometry stays where it was and only its frame differs.
fn turn_frame(rig: &mut Rig, name: &str, turn: Quat) {
    let node = node(rig, name);
    rig.rest[node].rotation = (rig.rest[node].rotation * turn).normalized();
    for child in 0..rig.len() {
        if rig.parents[child] == Some(node) {
            let rest = &mut rig.rest[child];
            rest.translation = turn.inverse().rotate(rest.translation);
            rest.rotation = (turn.inverse() * rest.rotation).normalized();
        }
    }
}

/// A second rig from Maren's skeleton: its nodes renamed (`tr.` for `mixamorig:`), its legs
/// `LEG_SCALE` and arms `ARM_SCALE` as long, several bones' rest frames turned, and its arms
/// raised 40 degrees in the rest pose, toward a T-pose.
pub fn second_rig() -> Rig {
    let mut rig = maren().rig;
    rename(&mut rig);
    for side in ["Left", "Right"] {
        for bone in ["UpLeg", "Leg", "Foot", "ToeBase", "Toe_End"] {
            let index = node(&rig, &format!("{side}{bone}"));
            rig.rest[index].translation = rig.rest[index].translation * LEG_SCALE;
        }
        for bone in ["ForeArm", "Hand", "HandMiddle4"] {
            let index = node(&rig, &format!("{side}{bone}"));
            rig.rest[index].translation = rig.rest[index].translation * ARM_SCALE;
        }
    }
    let odd = |degrees: f32| Quat::from_axis_angle(Vec3::new(0.3, -0.8, 0.5), degrees.to_radians());
    for (name, degrees) in [
        ("Spine1", 70.0),
        ("Neck", -45.0),
        ("LeftForeArm", 120.0),
        ("RightUpLeg", 35.0),
        ("LeftFoot", -60.0),
        ("Hips", 25.0),
    ] {
        turn_frame(&mut rig, name, odd(degrees));
    }
    for (name, side) in [("LeftArm", 1.0), ("RightArm", -1.0)] {
        let index = node(&rig, name);
        let raise = Quat::from_axis_angle(Vec3::new(0.0, 0.0, side), 40_f32.to_radians());
        rig.rest[index].rotation = (rig.rest[index].rotation * raise).normalized();
    }
    rig
}

/// The node each bone points at in `rig` under `convention` (its first present bone down the
/// chain, else its tip), as the profile picks it.
pub fn pointed_nodes(
    rig: &Rig,
    conventions: &Conventions,
    convention: &str,
) -> [Option<(usize, usize)>; BONE_COUNT] {
    let convention = conventions.get(convention).expect("the convention exists");
    let node_of = |bone: StandardBone| {
        convention
            .bone_names(bone)
            .iter()
            .find_map(|name| rig.find(name))
    };
    StandardBone::ALL.map(|bone| {
        let from = node_of(bone)?;
        let to = std::iter::successors(bone.tail(), |next| next.tail())
            .find_map(node_of)
            .or_else(|| {
                convention
                    .tip_names(bone)
                    .iter()
                    .find_map(|name| rig.find(name))
            })?;
        Some((from, to))
    })
}

/// The unit direction from node `from` to node `to` in `worlds`.
pub fn direction(worlds: &[Mat4], (from, to): (usize, usize)) -> Vec3 {
    (worlds[to].translation() - worlds[from].translation())
        .normalized()
        .expect("the nodes are apart")
}

/// The party's characters with their Meshy heights in metres; their files are
/// `<id>/<id>-rigged.glb`, `<id>-walking.glb` and `<id>-running.glb`.
pub const PARTY: [(&str, f32); 6] = [
    ("maren", 1.7),
    ("kaelen", 1.8),
    ("wren", 1.3),
    ("vex", 1.2),
    ("lyra", 1.7),
    ("bram", 1.9),
];

/// Core SRD 5.2.1 battle mobs with their Meshy heights in metres (`<id>/<id>-rigged.glb`).
pub const BATTLE_MOBS: [(&str, f32); 10] = [
    ("goblin", 1.10),
    ("skeleton", 1.75),
    ("zombie", 1.75),
    ("bandit", 1.75),
    ("ogre", 2.80),
    ("cultist", 1.75),
    ("bandit_captain", 1.75),
    ("assassin", 1.75),
    ("berserker", 1.75),
    ("knight", 1.75),
];

/// Whether `file` is in the models folder yet (rigs arrive one by one).
pub fn present(file: &str) -> bool {
    models().join(file).is_file()
}

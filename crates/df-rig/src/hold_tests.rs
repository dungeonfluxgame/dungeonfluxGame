//! The weapon in hand (`hold`): a hand built of blocks (a palm, four fingers, a thumb, a wrist
//! and a loose bracer on the same bone) measured, closed and fitted, and the six party rigs
//! holding every weapon of the starter pack as the Rig Explorer measured them. Where a held
//! weapon points is in `aim`; the off hand on it, and a strapped shield through a pose, are in
//! `arms`.
mod aim;
mod arms;

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::FRAC_PI_2;
use std::ops::Range;

use crate::convention::{Convention, Conventions};
use crate::error::{HoldCause, RigError};
use crate::fixtures::{conventions, read};
use crate::hold::{ClosedHand, HandMeasure, OffHandHold, ShieldStrap, WeaponHold};
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::profile::RigProfile;
use crate::rig::{Rig, RiggedModel, Skin, SkinnedMesh};
use crate::skeleton::StandardBone;
use crate::socket::WeaponSocket;
use crate::solver::ArmSide;
use crate::weapon::{WeaponClass, WeaponMeta};

/// The block hand's grid, and its parts in cells: along the fingers, back to palm, across.
const CELL_M: f32 = 0.004;
const KNUCKLE_CELL: i32 = 22;
const FINGERTIP_CELL: i32 = 42;
const FINGER_HALF_CELLS: i32 = 2;
/// Skin nearer the elbow than this belongs to the forearm.
const WRIST_CELL: i32 = -5;
/// The block figure's joints: the wrists stand this far out and this high.
const WRIST_X_M: f32 = 0.72;
const ARM_Y_M: f32 = 1.4;
const NODES: [(&str, Option<usize>, [f32; 3]); 17] = [
    ("hips", None, [0.0, 0.95, 0.0]),
    ("spine", Some(0), [0.0, 1.1, 0.0]),
    ("head", Some(1), [0.0, 1.55, 0.0]),
    ("left_upper_arm", Some(1), [0.18, ARM_Y_M, 0.0]),
    ("left_lower_arm", Some(3), [0.46, ARM_Y_M, 0.0]),
    ("left_hand", Some(4), [WRIST_X_M, ARM_Y_M, 0.0]),
    ("left_hand_tip", Some(5), [WRIST_X_M + 0.168, ARM_Y_M, 0.0]),
    ("right_upper_arm", Some(1), [-0.18, ARM_Y_M, 0.0]),
    ("right_lower_arm", Some(7), [-0.46, ARM_Y_M, 0.0]),
    ("right_hand", Some(8), [-WRIST_X_M, ARM_Y_M, 0.0]),
    (
        "right_hand_tip",
        Some(9),
        [-WRIST_X_M - 0.168, ARM_Y_M, 0.0],
    ),
    ("left_upper_leg", Some(0), [0.1, 0.9, 0.0]),
    ("left_lower_leg", Some(11), [0.1, 0.5, 0.0]),
    ("left_foot", Some(12), [0.1, 0.08, 0.0]),
    ("right_upper_leg", Some(0), [-0.1, 0.9, 0.0]),
    ("right_lower_leg", Some(14), [-0.1, 0.5, 0.0]),
    ("right_foot", Some(15), [-0.1, 0.08, 0.0]),
];
const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

fn node(name: &str) -> usize {
    NODES
        .iter()
        .position(|(node, _, _)| *node == name)
        .expect("the block figure has the node")
}

fn hand_node(side: ArmSide) -> usize {
    match side {
        ArmSide::Left => node("left_hand"),
        ArmSide::Right => node("right_hand"),
    }
}

fn fill(cells: &mut BTreeSet<[i32; 3]>, along: Range<i32>, depth: Range<i32>, across: Range<i32>) {
    for x in along {
        for y in depth.clone() {
            for z in across.clone() {
                cells.insert([x, y, z]);
            }
        }
    }
}

/// The block hand's cells: a forearm, a palm, four fingers with gaps between, a thumb on the
/// `+Z` side, and a bracer over the wrist that touches none of them.
fn hand_cells(thumb_depth: Range<i32>) -> BTreeSet<[i32; 3]> {
    let mut cells = BTreeSet::new();
    fill(&mut cells, -15..0, -3..3, -7..7);
    fill(&mut cells, 0..KNUCKLE_CELL, -3..3, -10..10);
    for first in [-10, -5, 0, 5] {
        let depth = -FINGER_HALF_CELLS..FINGER_HALF_CELLS;
        fill(
            &mut cells,
            KNUCKLE_CELL..FINGERTIP_CELL,
            depth,
            first..first + 4,
        );
    }
    fill(&mut cells, 12..17, thumb_depth, 10..24);
    fill(&mut cells, -8..-2, 5..7, -3..3);
    cells
}

/// The outer surface of `cells`: its grid points and its triangles, wound outward.
fn surface(cells: &BTreeSet<[i32; 3]>) -> (Vec<[i32; 3]>, Vec<u32>) {
    let mut points = Vec::new();
    let mut point_of = BTreeMap::new();
    let mut indices = Vec::new();
    for cell in cells {
        for axis in 0..3 {
            for outward in [false, true] {
                let mut beside = *cell;
                beside[axis] += if outward { 1 } else { -1 };
                if cells.contains(&beside) {
                    continue;
                }
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let mut corner = *cell;
                corner[axis] += i32::from(outward);
                let moved = |du: i32, dv: i32| {
                    let mut point = corner;
                    point[u] += du;
                    point[v] += dv;
                    point
                };
                let quad = if outward {
                    [moved(0, 0), moved(1, 0), moved(1, 1), moved(0, 1)]
                } else {
                    [moved(0, 0), moved(0, 1), moved(1, 1), moved(1, 0)]
                };
                let quad = quad.map(|point| {
                    *point_of.entry(point).or_insert_with(|| {
                        points.push(point);
                        u32::try_from(points.len() - 1).expect("a small mesh")
                    })
                });
                indices.extend([quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]);
            }
        }
    }
    (points, indices)
}

/// A grid point in the hand's own frame (fingers along `+X`, palm facing `-Y`, thumb at
/// `+Z`), in metres; the fingers bent `quarter_turns` toward the palm from knuckles to tips
/// (negative: backward).
fn in_hand(point: [i32; 3], quarter_turns: f32) -> Vec3 {
    let at = Vec3::new(point[0] as f32, point[1] as f32, point[2] as f32) * CELL_M;
    let knuckle_m = KNUCKLE_CELL as f32 * CELL_M;
    if quarter_turns == 0.0 || at.x <= knuckle_m {
        return at;
    }
    let bend = quarter_turns * FRAC_PI_2 / ((FINGERTIP_CELL - KNUCKLE_CELL) as f32 * CELL_M);
    let (sin, cos) = ((at.x - knuckle_m) * bend).sin_cos();
    Vec3::new(
        knuckle_m + sin / bend + at.y * sin,
        -(1.0 - cos) / bend + at.y * cos,
        at.z,
    )
}

/// The block figure: a T-pose skeleton whose bone frames are the standard ones, with a block
/// hand on each wrist.
struct Figure {
    model: RiggedModel,
    conventions: Conventions,
    profile: RigProfile,
}

impl Figure {
    /// Its fingers straight, or with `curl` bent a quarter turn toward the palm; its thumb
    /// level with the palm.
    fn new(curl: bool, marks_fingertips: bool) -> Self {
        let quarter_turns = if curl { 1.0 } else { 0.0 };
        Self::shaped(quarter_turns, -2..2, marks_fingertips)
    }

    /// Its fingers bent `quarter_turns` toward the palm, its thumb `thumb_depth` cells from
    /// the palm's side (negative) to the back of the hand.
    fn shaped(quarter_turns: f32, thumb_depth: Range<i32>, marks_fingertips: bool) -> Self {
        let world = |index: usize| Vec3::from_array(NODES[index].2);
        let rig = Rig {
            names: NODES
                .iter()
                .map(|(name, _, _)| (*name).to_owned())
                .collect(),
            parents: NODES.iter().map(|(_, parent, _)| *parent).collect(),
            rest: (0..NODES.len())
                .map(|index| Transform {
                    translation: world(index) - NODES[index].1.map_or(Vec3::ZERO, world),
                    ..Transform::IDENTITY
                })
                .collect(),
            order: (0..NODES.len()).collect(),
        };
        let skin = Skin {
            joints: (0..NODES.len()).collect(),
            inverse_binds: (0..NODES.len())
                .map(|index| {
                    Transform {
                        translation: -world(index),
                        ..Transform::IDENTITY
                    }
                    .matrix()
                })
                .collect(),
        };
        let (points, triangles) = surface(&hand_cells(thumb_depth));
        let mut mesh = empty_mesh();
        for side in [ArmSide::Left, ArmSide::Right] {
            let mirror = if side == ArmSide::Left { 1.0 } else { -1.0 };
            let (forearm, hand) = match side {
                ArmSide::Left => (node("left_lower_arm"), node("left_hand")),
                ArmSide::Right => (node("right_lower_arm"), node("right_hand")),
            };
            let first = u32::try_from(mesh.positions.len()).expect("a small mesh");
            for point in &points {
                let at = in_hand(*point, quarter_turns);
                let wrist = Vec3::new(mirror * WRIST_X_M, ARM_Y_M, 0.0);
                mesh.positions
                    .push((wrist + Vec3::new(mirror * at.x, at.y, at.z)).to_array());
                let owner = if point[0] < WRIST_CELL { forearm } else { hand };
                mesh.joints
                    .push([u16::try_from(owner).expect("few joints"), 0, 0, 0]);
                mesh.weights.push([1.0, 0.0, 0.0, 0.0]);
            }
            for triangle in triangles.as_chunks::<3>().0 {
                // Mirrored, a triangle is wound the other way.
                let corners = if side == ArmSide::Left {
                    [triangle[0], triangle[1], triangle[2]]
                } else {
                    [triangle[0], triangle[2], triangle[1]]
                };
                mesh.indices.extend(corners.map(|corner| first + corner));
            }
        }
        mesh.normals = vertex_normals(&mesh.positions, &mesh.indices);
        mesh.tangents = vec![[0.0, 0.0, 0.0, 1.0]; mesh.positions.len()];
        mesh.uvs = vec![[0.0; 2]; mesh.positions.len()];
        let bones: BTreeMap<&str, [&str; 1]> = NODES
            .iter()
            .filter(|(name, _, _)| !name.ends_with("_tip"))
            .map(|(name, _, _)| (*name, [*name]))
            .collect();
        let tips = if marks_fingertips {
            serde_json::json!({ "left_hand": ["left_hand_tip"], "right_hand": ["right_hand_tip"] })
        } else {
            serde_json::json!({})
        };
        let table = serde_json::json!({ "conventions": { "blocks": {
            "source": "a block figure", "bones": bones, "tips": tips,
        } } });
        let conventions =
            Conventions::from_json(table.to_string().as_bytes()).expect("the table reads");
        let profile = RigProfile::new(&rig, conventions.get("blocks").expect("blocks"))
            .expect("the block figure has every bone");
        Self {
            model: RiggedModel { rig, skin, mesh },
            conventions,
            profile,
        }
    }

    fn convention(&self) -> &Convention {
        self.conventions.get("blocks").expect("blocks")
    }

    fn measure(&self, side: ArmSide, rig_unit_m: f32) -> Result<HandMeasure, RigError> {
        HandMeasure::new(
            &self.model,
            &self.profile,
            self.convention(),
            side,
            rig_unit_m,
        )
    }

    fn hand(&self, side: ArmSide) -> HandMeasure {
        self.measure(side, 1.0).expect("the block hand measures")
    }
}

fn empty_mesh() -> SkinnedMesh {
    SkinnedMesh {
        positions: Vec::new(),
        normals: Vec::new(),
        tangents: Vec::new(),
        uvs: Vec::new(),
        joints: Vec::new(),
        weights: Vec::new(),
        indices: Vec::new(),
        base_colour: None,
        base_colour_factor: [1.0; 4],
        normal_map: None,
        metallic_roughness: None,
        metallic_factor: 1.0,
        roughness_factor: 1.0,
        normal_scale: 1.0,
        occlusion_map: None,
        occlusion_strength: 1.0,
        emissive_map: None,
        emissive_factor: [0.0; 3],
    }
}

fn vertex_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] =
            [0, 1, 2].map(|corner| Vec3::from_array(positions[triangle[corner] as usize]));
        let face = (b - a).cross(c - a);
        for corner in triangle {
            normals[*corner as usize] = normals[*corner as usize] + face;
        }
    }
    normals
        .into_iter()
        .map(|normal| normal.normalized().unwrap_or(Vec3::UP).to_array())
        .collect()
}

fn other(side: ArmSide) -> ArmSide {
    match side {
        ArmSide::Left => ArmSide::Right,
        ArmSide::Right => ArmSide::Left,
    }
}

/// A weapon's record with a handle `half_m` thick each way and an off-hand grip at
/// `secondary_grip_m`.
fn weapon(class: WeaponClass, half_m: f32, secondary_grip_m: Option<f32>) -> WeaponMeta {
    WeaponMeta {
        id: class.key().to_owned(),
        class,
        length_m: class.default_length_m(),
        primary_grip_m: [0.0; 3],
        secondary_grip_m,
        primary_handle_half_m: Some([half_m; 2]),
        secondary_handle_half_m: None,
        handle_run_m: None,
        tip_offset_m: [0.0, 1.0, 0.0],
        blade_base_m: None,
        bowstring_top_m: None,
        bowstring_bottom_m: None,
        bowstring_nock_m: None,
        grip_cant_deg: 0.0,
        clamp_offhand_ik: class.clamp_offhand_ik(),
        default_active_socket: class.default_active_socket(),
        default_stow_socket: class.default_stow_socket(),
    }
}

fn close_to(a: Vec3, b: Vec3, within: f32) -> bool {
    (a - b).length() <= within
}

fn hold_cause(result: Result<impl std::fmt::Debug, RigError>) -> HoldCause {
    match result {
        Err(RigError::InvalidHold { cause }) => cause,
        other => panic!("expected a hold error, got {other:?}"),
    }
}

#[test]
fn a_block_hand_measures_its_fingers_palm_and_thumb_on_either_arm() {
    for curl in [false, true] {
        let figure = Figure::new(curl, true);
        for (side, fingers_way) in [(ArmSide::Left, X), (ArmSide::Right, -X)] {
            let hand = figure.hand(side);
            let label = format!("{side:?} curl {curl}");
            assert!(
                hand.grip_axis().dot(Z) > 0.99,
                "{label}: the grip runs to the thumb"
            );
            assert!(
                hand.palm().dot(-Vec3::UP) > 0.9,
                "{label}: palm {:?}",
                hand.palm()
            );
            assert!(
                hand.knuckle_heading().dot(fingers_way) > 0.85,
                "{label}: the fingers head {:?}",
                hand.knuckle_heading()
            );
            let thickness_m = 2.0 * FINGER_HALF_CELLS as f32 * CELL_M;
            assert!(
                (hand.finger_thickness_m() - thickness_m).abs() <= 1.5 * CELL_M,
                "{label}: fingers {} m thick",
                hand.finger_thickness_m()
            );
            assert!(hand.thumb_places() >= 8, "{label}: a thumb");
            assert!(
                hand.finger_places() > 4 * hand.thumb_places(),
                "{label}: four fingers"
            );
            assert!(
                hand.hand_places() < hand.skin_places(),
                "{label}: the bracer is not the hand"
            );
        }
    }
}

#[test]
fn the_palm_is_on_the_thumbs_side_then_the_standard_frames_and_only_then_the_curls() {
    // Fingers that bend backward, as a splayed glove's do a little: the curl says the palm is
    // the back of the hand. With the thumb level, the standard frame says where it is.
    let splayed = Figure::shaped(-1.0, -2..2, true);
    for side in [ArmSide::Left, ArmSide::Right] {
        let hand = splayed.hand(side);
        let votes = hand.palm_votes();
        assert!(votes.curl < 0.0, "{side:?}: the curl disagrees ({votes:?})");
        assert!(
            votes.thumb_m.abs() <= 0.01 && votes.standard > 0.3,
            "{votes:?}"
        );
        assert!(
            hand.palm().dot(-Vec3::UP) > 0.9,
            "{side:?}: palm {:?}",
            hand.palm()
        );
        // The fingers close toward that palm: the handle lies under them.
        let closed = hand.close(0.018).expect("closes");
        assert!(
            closed.handle_middle.y < 0.0,
            "{side:?}: {:?}",
            closed.handle_middle
        );
    }
    // A thumb more than a centimetre to one side decides, against the standard frame and
    // the curl both: here it sits toward the back of the rig's standard hand.
    let turned = Figure::shaped(-1.0, 2..6, true);
    for side in [ArmSide::Left, ArmSide::Right] {
        let hand = turned.hand(side);
        let votes = hand.palm_votes();
        assert!(
            votes.thumb_m > 0.01 && votes.standard < -0.3,
            "{side:?}: {votes:?}"
        );
        assert!(
            hand.palm().dot(Vec3::UP) > 0.9,
            "{side:?}: palm {:?}",
            hand.palm()
        );
    }
    // With the thumb on the standard palm's side, all three agree on a curled hand.
    let votes = Figure::shaped(1.0, -6..-2, true)
        .hand(ArmSide::Right)
        .palm_votes();
    assert!(
        votes.thumb_m > 0.01 && votes.standard > 0.3 && votes.curl > 0.0,
        "{votes:?}"
    );
}

#[test]
fn a_hands_length_is_the_reach_to_its_fingertip_marker_and_follows_the_figures_size() {
    let figure = Figure::new(false, true);
    let hand = figure.hand(ArmSide::Right);
    let reach_m = FINGERTIP_CELL as f32 * CELL_M;
    assert!(
        (hand.length_m() - 1.08 * reach_m).abs() < 1e-4,
        "{}",
        hand.length_m()
    );
    let half = figure.measure(ArmSide::Right, 0.5).expect("measures");
    assert!((half.length_m() - 0.5 * hand.length_m()).abs() < 1e-4);
    assert!((half.finger_thickness_m() - 0.5 * hand.finger_thickness_m()).abs() < 1e-4);
    assert_eq!(half.finger_places(), hand.finger_places());
    assert!((half.bone_unit_m() - 0.5).abs() < 1e-6);
}

#[test]
fn a_hand_without_a_fingertip_marker_still_measures_with_its_length_from_the_walk() {
    let marked = Figure::new(false, true).hand(ArmSide::Left);
    let hand = Figure::new(false, false).hand(ArmSide::Left);
    assert!((hand.length_m() - 0.8 * hand.walk_length_m()).abs() < 1e-5);
    assert!((hand.walk_length_m() - marked.walk_length_m()).abs() < 1e-5);
    assert!(hand.thumb_places() >= 8, "the thumb is still told apart");
    assert!(hand.grip_axis().dot(Z) > 0.99 && hand.palm().dot(-Vec3::UP) > 0.9);
}

#[test]
fn skeletal_grips_keep_palm_axes_and_scale_with_or_without_tip_markers() {
    for marked in [false, true] {
        let figure = Figure::new(false, marked);
        for side in [ArmSide::Right, ArmSide::Left] {
            let derive =
                |scale| HandMeasure::from_skeleton(&figure.model.rig, &figure.profile, side, scale);
            for invalid in [0., -1., f32::NAN, f32::INFINITY] {
                assert!(derive(invalid).is_none());
            }
            let measured = figure.hand(side);
            let fallback = derive(1.).unwrap();
            assert_eq!(fallback.finger_places(), 0);
            assert!(fallback.grip_axis().dot(measured.grip_axis()) > 0.95);
            assert!(fallback.knuckle_heading().dot(measured.knuckle_heading()) > 0.95);
            assert!(fallback.palm().dot(measured.palm()) > 0.9);
            let center = fallback.handle_middle_m(0.016);
            assert!(center.dot(measured.knuckle_heading()) > 0.03);
            for scale in [0.42, 1.75] {
                let scaled = derive(scale).unwrap();
                assert!((scaled.length_m() - fallback.length_m() * scale).abs() < 1e-5);
                let actual = scaled.handle_middle_m(0.016 * scale);
                // Finger clearance stays at two millimetres in world space.
                let expected = center * scale + fallback.palm() * (0.002 * (1. - scale));
                assert!((actual - expected).length() < 1e-5);
            }
        }
    }
}

#[test]
fn a_hand_that_cannot_be_measured_is_a_typed_error() {
    let figure = Figure::new(false, true);
    for unit in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(
            hold_cause(figure.measure(ArmSide::Left, unit)),
            HoldCause::InvalidSize
        );
    }
    let forearm = u16::try_from(node("left_lower_arm")).expect("few joints");
    let hand = u16::try_from(node("left_hand")).expect("few joints");
    let mut skinless = Figure::new(false, true);
    for joints in &mut skinless.model.mesh.joints {
        if joints[0] == hand {
            joints[0] = forearm;
        }
    }
    assert_eq!(
        hold_cause(skinless.measure(ArmSide::Left, 1.0)),
        HoldCause::NoHandSkin
    );
    let mut severed = Figure::new(false, true);
    for joints in &mut severed.model.mesh.joints {
        if joints[0] == forearm {
            joints[0] = hand;
        }
    }
    assert_eq!(
        hold_cause(severed.measure(ArmSide::Left, 1.0)),
        HoldCause::NoWrist
    );
    let mut flat = Figure::new(false, true);
    let wrist = [WRIST_X_M, ARM_Y_M, 0.0];
    for (position, joints) in flat
        .model
        .mesh
        .positions
        .iter_mut()
        .zip(&flat.model.mesh.joints)
    {
        if joints[0] == hand {
            *position = wrist;
        }
    }
    assert!(matches!(
        hold_cause(flat.measure(ArmSide::Left, 1.0)),
        HoldCause::NoFingers | HoldCause::DegenerateHand
    ));
    let mut broken = Figure::new(false, true);
    broken.model.mesh.positions[0] = [f32::NAN; 3];
    broken.model.mesh.indices.truncate(7);
    assert!(
        broken.measure(ArmSide::Left, 1.0).is_err(),
        "no panic on a broken mesh"
    );
    assert!(broken.measure(ArmSide::Right, 1.0).is_err());
}

/// How far `point` (the hand bone's frame) is from the handle's line through `closed`'s
/// middle along `axis`.
fn off_handle(closed: &ClosedHand, axis: Vec3, point: Vec3) -> f32 {
    let from = point - closed.handle_middle;
    (from - axis * from.dot(axis)).length()
}

#[test]
fn closing_winds_the_fingers_onto_the_handle_and_leaves_the_rest_of_the_skin() {
    for curl in [false, true] {
        let figure = Figure::new(curl, true);
        for side in [ArmSide::Left, ArmSide::Right] {
            let hand = figure.hand(side);
            let radius_m = 0.018;
            let closed = hand.close(radius_m).expect("closes");
            assert_eq!(closed.side, side);
            assert!(!closed.vertices.is_empty());
            let wrist = Vec3::from_array(NODES[hand_node(side)].2);
            // The fingers' middle line is wound onto this circle about the handle; their skin
            // lies half a finger's thickness to either side of it (a cell more where the
            // fingers were measured bent, their slices being straight).
            let wound_m = radius_m + 0.002 + hand.finger_thickness_m() / 2.0;
            let within_m = hand.finger_thickness_m() / 2.0 + if curl { CELL_M } else { 5e-4 };
            let mut wound = 0;
            for vertex in &closed.vertices {
                let open = Vec3::from_array(vertex.open_position) - wrist;
                let at = Vec3::from_array(vertex.position) - wrist;
                assert!(
                    vertex
                        .position
                        .iter()
                        .chain(&vertex.normal)
                        .all(|v| v.is_finite())
                );
                let normal = Vec3::from_array(vertex.normal);
                assert!((normal.length() - 1.0).abs() < 1e-4);
                // A vertex well past the knuckles is wound; one at the knuckles keeps its
                // place beside the handle.
                let past_knuckles_m = open.x.abs() - KNUCKLE_CELL as f32 * CELL_M;
                if past_knuckles_m > 2.0 * CELL_M {
                    wound += 1;
                    let off_m = off_handle(&closed, hand.grip_axis(), at) - wound_m;
                    assert!(
                        off_m.abs() <= within_m,
                        "{side:?} curl {curl}: {open:?} went to {at:?}, {off_m} m off the circle"
                    );
                }
            }
            assert!(wound > closed.vertices.len() / 2);
            // The palm, the thumb, the wrist and the bracer are not in the edits.
            let knuckles_m = (KNUCKLE_CELL - 6) as f32 * CELL_M;
            assert!(closed.vertices.iter().all(|vertex| {
                (Vec3::from_array(vertex.open_position) - wrist).x.abs() > knuckles_m
            }));
        }
    }
}

#[test]
fn a_closed_hands_edits_apply_once_and_undo_exactly() {
    let figure = Figure::new(true, true);
    let closed = figure.hand(ArmSide::Right).close(0.02).expect("closes");
    let mut mesh = figure.model.mesh.clone();
    closed.apply(&mut mesh);
    let moved: BTreeSet<usize> = closed.vertices.iter().map(|v| v.index as usize).collect();
    let mut changed = 0;
    for index in 0..mesh.positions.len() {
        let same = mesh.positions[index] == figure.model.mesh.positions[index];
        assert!(
            same || moved.contains(&index),
            "vertex {index} is no finger's"
        );
        changed += usize::from(!same);
    }
    assert!(changed > moved.len() / 2);
    closed.undo(&mut mesh);
    assert_eq!(mesh, figure.model.mesh);
    // A mesh that is not the measured one is left alone where it lacks the vertex.
    let mut short = empty_mesh();
    closed.apply(&mut short);
    assert!(short.positions.is_empty());
    for radius in [0.0, -0.01, f32::NAN] {
        let refused = figure.hand(ArmSide::Right).close(radius);
        assert_eq!(hold_cause(refused), HoldCause::InvalidSize);
    }
}

#[test]
fn a_closed_hand_opens_by_degrees() {
    let figure = Figure::new(false, true);
    let closed = figure.hand(ArmSide::Left).close(0.02).expect("closes");
    let open = &figure.model.mesh;
    let mut shut = open.clone();
    closed.apply(&mut shut);
    let mut mesh = open.clone();
    for (amount, like) in [
        (1.0, &shut),
        (0.0, open),
        (1.5, &shut),
        (-0.5, open),
        (f32::NAN, open),
    ] {
        closed.apply_amount(&mut mesh, amount);
        assert_eq!(&mesh, like, "closed {amount} of the way");
    }
    closed.apply_amount(&mut mesh, 0.25);
    let mut moved = 0;
    for vertex in &closed.vertices {
        let index = vertex.index as usize;
        let (from, to) = (
            Vec3::from_array(open.positions[index]),
            Vec3::from_array(shut.positions[index]),
        );
        let at = Vec3::from_array(mesh.positions[index]);
        assert!(close_to(at, from.lerp(to, 0.25), 1e-6));
        assert_eq!(
            (mesh.positions[index], mesh.normals[index]),
            vertex.at(0.25)
        );
        let normal = Vec3::from_array(mesh.normals[index]);
        assert!((normal.length() - 1.0).abs() < 1e-4);
        moved += usize::from((to - from).length() > 1e-4);
    }
    assert!(moved > closed.vertices.len() / 2);
    closed.undo(&mut mesh);
    assert_eq!(&mesh, open);
}

#[test]
fn a_handle_is_slimmed_to_the_hand_never_fattened_at_the_scale_given() {
    let figure = Figure::new(false, true);
    let hand = figure.hand(ArmSide::Right);
    let fit = |meta: &WeaponMeta, scale: f32, height_m: f32| {
        WeaponHold::new(&hand, meta, scale, height_m).expect("fits")
    };
    let wanted_m = 0.19 * hand.length_m();
    for (half_m, scale) in [(0.02, 1.0), (0.03, 1.0), (0.02, 1.4)] {
        let hold = fit(
            &weapon(WeaponClass::OneHandedBlade, half_m, None),
            scale,
            1.75,
        );
        assert!((hold.girth - wanted_m / (2.0 * half_m * scale)).abs() < 1e-4);
        assert!(hold.girth < 1.0);
        assert!((2.0 * hold.handle_radius_m - wanted_m).abs() < 1e-5);
        assert_eq!((hold.size, hold.wielder_height_m), (scale, 1.75));
        let drawn = hold.in_hand.scale;
        assert!((drawn.y - scale).abs() < 1e-6 && (drawn.x - scale * hold.girth).abs() < 1e-6);
        assert_eq!(drawn.x, drawn.z);
    }
    // A handle thinner than the hand wants stays as thin as it is; a log is slimmed only so
    // far.
    for (class, half_m) in [
        (WeaponClass::Wand, 0.002),
        (WeaponClass::OneHandedBlade, 0.012),
    ] {
        let thin = fit(&weapon(class, half_m, None), 1.0, 1.75);
        assert_eq!(thin.girth, 1.0);
        assert!((thin.handle_radius_m - half_m).abs() < 1e-7);
    }
    assert_eq!(
        fit(&weapon(WeaponClass::Polearm, 0.08, None), 1.0, 1.75).girth,
        0.35
    );
    // The hand counts as between 0.09 and 0.13 of its owner's height: the same measured hand
    // on a giant or on a child does not make a log or a rod of the handle.
    let thick = weapon(WeaponClass::OneHandedBlade, 0.03, None);
    assert!(hand.length_m() > 0.13 * 1.0 && hand.length_m() < 0.09 * 3.0);
    assert!((fit(&thick, 1.0, 3.0).girth - 0.19 * 0.09 * 3.0 / 0.06).abs() < 1e-5);
    assert!((fit(&thick, 1.0, 1.0).girth - 0.19 * 0.13 * 1.0 / 0.06).abs() < 1e-5);
    // A crossbow keeps its own thickness, at one scale throughout.
    let crossbow = fit(&weapon(WeaponClass::Crossbow, 0.03, Some(0.22)), 0.8, 1.75);
    assert_eq!(crossbow.girth, 1.0);
    assert_eq!(crossbow.in_hand.scale, Vec3::splat(0.8));
    assert!((crossbow.handle_radius_m - 0.03 * 0.8).abs() < 1e-7);
    // A record without a measured handle takes the usual half thickness.
    let mut unmeasured = weapon(WeaponClass::OneHandedBlade, 0.018, None);
    let measured = fit(&unmeasured, 1.0, 1.75);
    unmeasured.primary_handle_half_m = None;
    assert_eq!(fit(&unmeasured, 1.0, 1.75), measured);
    for size in [0.0, -2.0, f32::NAN] {
        for (scale, height_m) in [(size, 1.75), (1.0, size)] {
            let refused = WeaponHold::new(&hand, &unmeasured, scale, height_m);
            assert_eq!(hold_cause(refused), HoldCause::InvalidSize);
        }
    }
    // In a figure drawn at half size the same weapon sits at the same place in the bone's own
    // units (but for the skin's gap to the handle, which is not scaled).
    let half = figure.measure(ArmSide::Right, 0.5).expect("measures");
    let small = WeaponHold::new(&half, &thick, 0.5, 0.875).expect("fits");
    let full = fit(&thick, 1.0, 1.75);
    assert!(close_to(
        small.in_hand.translation,
        full.in_hand.translation,
        2.5e-3
    ));
    assert!((small.in_hand.scale.y - full.in_hand.scale.y).abs() < 1e-5);
    assert!((small.girth - full.girth).abs() < 1e-4);
}

#[test]
fn a_held_weapon_runs_to_the_thumb_side_with_its_edge_the_way_the_knuckles_head() {
    for curl in [false, true] {
        let figure = Figure::new(curl, true);
        for side in [ArmSide::Left, ArmSide::Right] {
            let hand = figure.hand(side);
            let mut meta = weapon(WeaponClass::OneHandedBlade, 0.012, None);
            let hold = WeaponHold::new(&hand, &meta, 1.0, 1.75).expect("fits");
            let turn = hold.in_hand.rotation;
            let (flat, shaft, edge) = (turn.rotate(X), turn.rotate(Vec3::UP), turn.rotate(Z));
            assert!(
                shaft.dot(hand.grip_axis()) > 0.9999,
                "{side:?}: shaft {shaft:?}"
            );
            assert!(shaft.dot(Z) > 0.99, "{side:?}: toward the thumb");
            assert!(
                edge.dot(hand.knuckle_heading()) > 0.9999,
                "{side:?}: edge {edge:?}"
            );
            assert!(
                close_to(flat.cross(shaft), edge, 1e-5),
                "{side:?}: right-handed"
            );
            // The grip is where the closed fingers hold: palm side of the knuckles.
            let closed = hand.close(hold.handle_radius_m).expect("closes");
            assert!(close_to(
                hold.in_hand.translation,
                closed.handle_middle,
                1e-6
            ));
            assert!(closed.handle_middle.y < 0.0, "{side:?}: under the fingers");
            // The cant turns it about its own flat, and nothing else.
            meta.grip_cant_deg = 14.0;
            let canted = WeaponHold::new(&hand, &meta, 1.0, 1.75)
                .expect("fits")
                .in_hand
                .rotation;
            assert!(close_to(canted.rotate(X), flat, 1e-5));
            let tilt = canted.rotate(Vec3::UP).dot(shaft).clamp(-1.0, 1.0).acos();
            assert!(
                (tilt.to_degrees() - 14.0).abs() < 1e-2,
                "{side:?}: canted {tilt}"
            );
            assert!(
                canted.rotate(Vec3::UP).dot(edge) > 0.0,
                "{side:?}: toward the edge"
            );
        }
    }
}

#[test]
fn only_weapons_of_two_hands_ready_the_off_hand() {
    let figure = Figure::new(false, true);
    let (right, left) = (figure.hand(ArmSide::Right), figure.hand(ArmSide::Left));
    let ready = |meta: &WeaponMeta, off_hand: &HandMeasure| {
        let hold = WeaponHold::new(&right, meta, 1.2, 1.75).expect("fits");
        OffHandHold::new(&hold, off_hand, meta, None)
    };
    for class in WeaponClass::ALL {
        let meta = weapon(class, 0.015, class.default_secondary_grip_m());
        let off = ready(&meta, &left);
        let takes = class.default_secondary_grip_m().is_some();
        assert_eq!(off.is_some(), takes, "{}", class.key());
        if let Some(off) = off {
            assert_eq!(off.side(), ArmSide::Left);
            assert_eq!(
                off.closing_radius_m().is_none(),
                class == WeaponClass::Crossbow
            );
        }
    }
    let mut greataxe = weapon(WeaponClass::TwoHandedHafted, 0.025, Some(-0.36));
    let hold = WeaponHold::new(&right, &greataxe, 1.2, 1.75).expect("fits");
    assert!(hold.girth < 1.0);
    let same = ready(&greataxe, &left).expect("a second grip");
    assert_eq!(same.closing_radius_m(), Some(hold.handle_radius_m));
    // A handle thicker at the second grip is closed on as it is drawn there.
    greataxe.secondary_handle_half_m = Some([0.02, 0.022]);
    let thicker = ready(&greataxe, &left).expect("a second grip");
    let drawn_m = 0.021 * 1.2 * hold.girth;
    assert!((thicker.closing_radius_m().expect("it closes") - drawn_m).abs() < 1e-6);
    // No second grip in the record, or the weapon's own hand: none.
    assert!(ready(&weapon(WeaponClass::TwoHandedHafted, 0.015, None), &left).is_none());
    assert!(ready(&greataxe, &right).is_none());
    assert!(
        ready(
            &weapon(WeaponClass::OneHandedBlade, 0.015, Some(-0.2)),
            &left
        )
        .is_none()
    );
}

#[test]
fn a_shield_is_strapped_to_the_back_of_either_forearm_as_the_forearm_socket_places_it() {
    let figure = Figure::new(false, true);
    let rig = &figure.model.rig;
    let mut worlds = Vec::new();
    rig.world_matrices(&rig.rest, &mut worlds);
    let left = ShieldStrap::new(&figure.hand(ArmSide::Left), 0.8).expect("straps");
    let socket = figure
        .profile
        .socket_frame(
            WeaponSocket::LeftForearm,
            &worlds,
            &Mat4::IDENTITY,
            Quat::IDENTITY,
        )
        .expect("the forearm socket");
    let forearm = &worlds[node("left_lower_arm")];
    assert!(close_to(
        forearm.transform_point(left.on_forearm.translation),
        socket.origin,
        1e-5
    ));
    let turn = forearm.rotation_quat() * left.on_forearm.rotation;
    assert!(turn.angle_to(socket.rotation) < 1e-3);
    assert_eq!(left.on_forearm.scale, Vec3::splat(0.8));
    assert!((left.bar_radius_m - 0.016 * 0.8).abs() < 1e-6);
    // The right arm's is its mirror: midway along, off the back of the arm, face out, height
    // toward the wrist.
    let right = ShieldStrap::new(&figure.hand(ArmSide::Right), 0.8).expect("straps");
    let (at, mirrored) = (right.on_forearm.translation, left.on_forearm.translation);
    assert!(close_to(
        at,
        Vec3::new(-mirrored.x, mirrored.y, mirrored.z),
        1e-6
    ));
    assert!(at.y > 0.0, "off the back of the arm");
    let turn = right.on_forearm.rotation;
    assert!(
        close_to(turn.rotate(Z), Vec3::UP, 1e-5),
        "its face out of the back of the arm"
    );
    assert!(
        close_to(turn.rotate(Vec3::UP), -X, 1e-5),
        "its height toward the wrist"
    );
    assert!(close_to(
        turn.rotate(X).cross(turn.rotate(Vec3::UP)),
        turn.rotate(Z),
        1e-5
    ));
    // The fist closes on the grip bar.
    let closed = figure
        .hand(ArmSide::Right)
        .close(right.bar_radius_m)
        .expect("closes");
    assert!(!closed.vertices.is_empty());
    for scale in [0.0, f32::INFINITY] {
        let refused = ShieldStrap::new(&figure.hand(ArmSide::Left), scale);
        assert_eq!(hold_cause(refused), HoldCause::InvalidSize);
    }
    // In a figure drawn at half size a shield at the same scale is twice as big against the
    // bone.
    let half = figure.measure(ArmSide::Left, 0.5).expect("measures");
    let strap = ShieldStrap::new(&half, 0.8).expect("straps");
    assert_eq!(strap.on_forearm.scale, Vec3::splat(1.6));
    assert!(close_to(
        strap.on_forearm.translation,
        left.on_forearm.translation,
        1e-6
    ));
}

/// The six party rigs with the heights the Rig Explorer shows them at, and what it measured
/// of each right hand on the repaired skin: the hand's length and the fingers' thickness in
/// centimetres, then the finger, thumb and hand-bone skin places.
const VIEWER_HANDS: [(&str, f32, [f32; 2], [usize; 3]); 6] = [
    ("kaelen", 1.75, [20.9, 4.0], [404, 58, 1180]),
    ("vex", 1.1, [11.9, 1.9], [223, 39, 676]),
    ("bram", 1.9, [19.7, 3.6], [398, 64, 885]),
    ("wren", 1.35, [15.1, 3.0], [253, 43, 582]),
    ("maren", 1.75, [20.3, 3.3], [400, 43, 1033]),
    ("lyra", 1.75, [18.4, 3.1], [215, 43, 1234]),
];

/// A party rig as the game draws it (skin repaired), its profile, and the metres in one of
/// its units at `height_m`.
fn party_rig(id: &str, height_m: f32) -> (RiggedModel, RigProfile, f32) {
    let mut model = RiggedModel::from_glb(&read(&format!("{id}/{id}-rigged.glb")))
        .unwrap_or_else(|error| panic!("{id}: {error}"));
    let table = conventions();
    let profile = RigProfile::new(&model.rig, table.get("mixamo").expect("mixamo"))
        .unwrap_or_else(|error| panic!("{id}: {error}"));
    model.repair_skin(&profile);
    let heights = model.mesh.positions.iter().map(|position| position[1]);
    let (low, high) = heights.fold((f32::MAX, f32::MIN), |(low, high), y| {
        (low.min(y), high.max(y))
    });
    (model, profile, height_m / (high - low))
}

#[test]
fn every_party_right_hand_measures_as_the_rig_explorer_measured_it() {
    let table = conventions();
    let mixamo = table.get("mixamo").expect("mixamo");
    for (id, height_m, sizes_cm, places) in VIEWER_HANDS {
        let (model, profile, rig_unit_m) = party_rig(id, height_m);
        let hand = HandMeasure::new(&model, &profile, mixamo, ArmSide::Right, rig_unit_m)
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        let measured_cm = [hand.length_m() * 100.0, hand.finger_thickness_m() * 100.0];
        for (measured, viewer) in measured_cm.into_iter().zip(sizes_cm) {
            // The viewer's figures are rounded to a millimetre.
            assert!(
                (measured - viewer).abs() <= 0.05 * viewer + 0.05,
                "{id}: {measured} cm against the viewer's {viewer}"
            );
        }
        let counted = [
            hand.finger_places(),
            hand.thumb_places(),
            hand.skin_places(),
        ];
        for (counted, viewer) in counted.into_iter().zip(places) {
            assert!(
                counted.abs_diff(viewer) * 10 <= viewer,
                "{id}: {counted} places against the viewer's {viewer}"
            );
        }
    }
}

#[test]
fn every_party_hands_palm_is_on_its_thumbs_side_though_two_gloves_curl_backward() {
    let table = conventions();
    let mixamo = table.get("mixamo").expect("mixamo");
    let mut curls_backward = Vec::new();
    for (id, height_m, _, _) in VIEWER_HANDS {
        let (model, profile, rig_unit_m) = party_rig(id, height_m);
        for side in [ArmSide::Right, ArmSide::Left] {
            let hand = HandMeasure::new(&model, &profile, mixamo, side, rig_unit_m)
                .unwrap_or_else(|error| panic!("{id} {side:?}: {error}"));
            let votes = hand.palm_votes();
            assert!(
                votes.thumb_m > 0.01,
                "{id} {side:?}: the thumb decides ({votes:?})"
            );
            assert!(
                votes.standard > 0.3,
                "{id} {side:?}: the standard frame agrees ({votes:?})"
            );
            if votes.curl < 0.0 {
                curls_backward.push((id, side));
            }
        }
    }
    // The hands the curl alone closed away from the handle.
    assert_eq!(
        curls_backward,
        [("vex", ArmSide::Right), ("bram", ArmSide::Right)]
    );
}

/// The hand bone's own skin of `model` (every vertex weighted more than half to it and the
/// nodes below it), in the bone's frame: its least and greatest corner.
fn hand_bounds(model: &RiggedModel, hand: usize) -> (Vec3, Vec3) {
    let rig = &model.rig;
    let below =
        |node: usize| std::iter::successors(Some(node), |&n| rig.parent(n)).any(|n| n == hand);
    let joint = model
        .skin
        .joints
        .iter()
        .position(|joint| *joint == hand)
        .expect("a joint");
    let mut bounds = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for (index, position) in model.mesh.positions.iter().enumerate() {
        let owned: f32 = (0..4)
            .filter(|&slot| below(model.skin.joints[usize::from(model.mesh.joints[index][slot])]))
            .map(|slot| model.mesh.weights[index][slot])
            .sum();
        if owned > 0.5 {
            let at = model.skin.inverse_binds[joint].transform_point(Vec3::from_array(*position));
            bounds.0 = Vec3::new(
                bounds.0.x.min(at.x),
                bounds.0.y.min(at.y),
                bounds.0.z.min(at.z),
            );
            bounds.1 = Vec3::new(
                bounds.1.x.max(at.x),
                bounds.1.y.max(at.y),
                bounds.1.z.max(at.z),
            );
        }
    }
    bounds
}

#[test]
fn every_party_hand_holds_every_weapon_of_the_starter_pack() {
    let table = conventions();
    let mixamo = table.get("mixamo").expect("mixamo");
    let manifest: serde_json::Value =
        serde_json::from_slice(&read("../weapons/manifest.json")).expect("the manifest is JSON");
    let weapons: Vec<WeaponMeta> = manifest["meshes"]
        .as_object()
        .expect("the manifest lists meshes")
        .values()
        .map(|mesh| serde_json::from_value(mesh["meta"].clone()).expect("a weapon's record"))
        .collect();
    assert!(weapons.len() >= 40);
    let finite = |vector: Vec3| vector.to_array().iter().all(|value| value.is_finite());
    for (id, height_m, _, _) in VIEWER_HANDS {
        let (model, profile, rig_unit_m) = party_rig(id, height_m);
        let size = (height_m / 1.75).clamp(0.35, 4.0);
        for side in [ArmSide::Right, ArmSide::Left] {
            let measure = |side: ArmSide| {
                HandMeasure::new(&model, &profile, mixamo, side, rig_unit_m)
                    .unwrap_or_else(|error| panic!("{id} {side:?}: {error}"))
            };
            let (hand, off_hand) = (measure(side), measure(other(side)));
            let bone = match side {
                ArmSide::Left => StandardBone::LeftHand,
                ArmSide::Right => StandardBone::RightHand,
            };
            let (least, most) = hand_bounds(&model, profile.node(bone).expect("a hand"));
            let closes = |hand: &HandMeasure, radius_m: f32, label: &str| {
                let closed = hand
                    .close(radius_m)
                    .unwrap_or_else(|error| panic!("{label}: {error}"));
                assert!(closed.vertices.len() >= hand.finger_places(), "{label}");
                for vertex in &closed.vertices {
                    let numbers = vertex.position.iter().chain(&vertex.normal);
                    assert!(
                        numbers.clone().all(|value| value.is_finite()),
                        "{label}: not a number"
                    );
                }
                closed
            };
            for meta in &weapons {
                let label = format!("{id} {side:?} {}", meta.id);
                if meta.class == WeaponClass::Shield {
                    let strap = ShieldStrap::new(&hand, size).expect("straps");
                    assert!(finite(strap.on_forearm.translation), "{label}");
                    closes(&hand, strap.bar_radius_m, &label);
                    continue;
                }
                let hold = WeaponHold::new(&hand, meta, size, height_m).expect("fits");
                assert!(
                    (0.35..=1.0).contains(&hold.girth),
                    "{label}: girth {}",
                    hold.girth
                );
                assert!(
                    finite(hold.in_hand.translation) && finite(hold.in_hand.scale),
                    "{label}"
                );
                let closed = closes(&hand, hold.handle_radius_m, &label);
                // The handle's middle lies in the hand: within the box of the hand bone's own
                // skin, in the bone's frame.
                let middle = closed.handle_middle.to_array();
                for axis in 0..3 {
                    let (low, high) = (least.to_array()[axis], most.to_array()[axis]);
                    assert!(
                        (low..=high).contains(&middle[axis]),
                        "{label}: the handle's middle {middle:?} is outside {least:?}..{most:?}"
                    );
                }
                let off = OffHandHold::new(&hold, &off_hand, meta, None);
                assert_eq!(off.is_some(), meta.secondary_grip_m.is_some(), "{label}");
                if let Some(radius_m) = off.and_then(|off| off.closing_radius_m()) {
                    closes(&off_hand, radius_m, &label);
                }
            }
        }
    }
}

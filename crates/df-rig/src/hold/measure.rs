//! A hand measured from its skin in the bind pose ([`HandMeasure`]). The rigs have one hand
//! bone and no finger bones, so the hand's shape is read from the mesh: every vertex weighted
//! more than half to the hand bone and the bones below it, welded by place, walked along its
//! surface from the wrist. How far a vertex is along that walk is its place along the hand
//! however the fingers are curled. A sleeve, a bracer or a cloak hem the hand bone also carries
//! is a separate island of skin and is left out.
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use crate::convention::Convention;
use crate::error::{HoldCause, RigError};
use crate::math::{Mat4, Transform, Vec3};
use crate::profile::RigProfile;
use crate::rig::{Rig, RiggedModel, SkinnedMesh};
use crate::skeleton::StandardBone;
use crate::solver::{ArmSide, arm_bones};

use super::invalid;

/// Slices the fingers are cut into along the walk, knuckles to fingertips.
pub(super) const FINGER_BINS: usize = 10;
/// Welded places in a metre: vertices nearer than a hundredth of a millimetre are one place.
const WELD_PER_M: f32 = 1e5;
/// Where the fingers start along the walk from the wrist, as a share of the hand's walk, when
/// no thumb says otherwise.
const KNUCKLE_SHARE_OF_HAND: f32 = 0.5;
/// The places nearest the wrist joint whose middle walk distance is the wrist's level.
const WRIST_SAMPLE_PLACES: usize = 24;
/// The levels along the walk (shares of the hand's walk) at which a thumb is looked for.
const THUMB_FIRST_SHARE: f64 = 0.36;
const THUMB_LAST_SHARE: f64 = 0.6;
const THUMB_SHARE_STEP: f64 = 0.02;
/// Fewest places a branch has to be a thumb, and the share of the hand's walk it stops short
/// of (a branch that reaches further is a finger with a gap beside it).
const THUMB_LEAST_PLACES: usize = 8;
const THUMB_MOST_REACH_SHARE: f32 = 0.86;
/// How far past the level the thumb was found at the knuckles lie, as a share of the walk.
const KNUCKLES_PAST_THUMB_SHARE: f64 = 0.03;
/// How far to one side of the fingers the thumb has to lie, in metres, to say where the palm
/// is; and, without that, how squarely the rig's standard frame has to face a side to say it.
const THUMB_VOTE_LEAST_M: f32 = 0.01;
const STANDARD_VOTE_LEAST: f32 = 0.3;
/// Below this the standard frame's thumb side lies too near the fingers' own line to trust,
/// and the thumb found says which side it is on.
const THUMB_SIDE_LEAST: f32 = 0.3;
/// The hand's length against the straight distance from the wrist to the skin at the fingertip
/// marker (a relaxed hand's curl hides about a twelfth of it), and against the walk when the
/// rig marks no fingertip.
const TIP_SPAN_SHARE: f32 = 1.08;
const WALK_SPAN_SHARE: f32 = 0.8;
/// Sweeps of the Jacobi turns that find the way across the fingers.
const JACOBI_SWEEPS: usize = 12;
/// A place the walk has not reached, and a place in no branch.
const UNREACHED: f32 = f32::INFINITY;
const NO_BRANCH: u32 = u32::MAX;

/// One hand of a rigged model, measured once from its skin in the bind pose (see the module):
/// where its fingers are, which way they run, the way across them, the palm's side, the
/// thumb's side, and its size. Every direction is a unit vector in the hand bone's own frame,
/// so it rides the bone through any pose; lengths are metres at the figure's drawn size.
#[derive(Debug, Clone, PartialEq)]
pub struct HandMeasure {
    pub(super) side: ArmSide,
    /// Metres in one unit of the hand bone's frame, at the figure's drawn size.
    pub(super) bone_unit_m: f32,
    /// The mesh's bind space to the hand bone's frame in metres, and back.
    pub(super) to_bone: Mat4,
    pub(super) from_bone: Mat4,
    pub(super) line: FingerLine,
    pub(super) across: Vec3,
    pub(super) palm: Vec3,
    palm_votes: PalmVotes,
    /// 1 when the thumb lies toward `across`, -1 when away from it.
    pub(super) thumb_sign: f32,
    pub(super) finger_thickness_m: f32,
    /// Where the fingers' middle lies along `across`, against their slices' middles.
    pub(super) fingers_middle_m: f32,
    pub(super) length_m: f32,
    walk_length_m: f32,
    finger_places: usize,
    thumb_places: usize,
    hand_places: usize,
    skin_places: usize,
    pub(super) fingers: Vec<FingerVertex>,
    pub(super) forearm: Option<ForearmBack>,
}

/// What each sign of the palm's side said of the side [`HandMeasure::palm`] took: positive
/// agrees with it, negative says the other side. The thumb decides when it lies more than a
/// centimetre to a side, else the standard frame when it faces a side by more than 0.3, else
/// the curl.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PalmVotes {
    /// How far to the palm's side of the fingers' start the thumb's middle lies, in metres; 0
    /// when no thumb was found.
    pub thumb_m: f32,
    /// How squarely the rig's standard frame's palm side faces it (a cosine).
    pub standard: f32,
    /// How far the fingers' line turns toward it from the knuckles to the tips.
    pub curl: f32,
}

/// The fingers' middle line in the hand bone's frame, in metres: each slice's middle, its
/// heading, and how far along the line it is from the knuckles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FingerLine {
    pub(super) middle: [Vec3; FINGER_BINS],
    pub(super) heading: [Vec3; FINGER_BINS],
    pub(super) run_m: [f32; FINGER_BINS],
    /// A slice's length along the walk.
    pub(super) step_m: f32,
    /// The knuckles' distance along the walk.
    pub(super) knuckle_m: f32,
}

/// One mesh vertex of the fingers as the model has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FingerVertex {
    pub(super) index: u32,
    pub(super) walk_m: f32,
    pub(super) position: [f32; 3],
    pub(super) normal: [f32; 3],
}

/// The forearm above the hand, in the forearm bone's own frame: where the wrist is, the way
/// out of the back of the arm (square to the bone), and the metres in one of its units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ForearmBack {
    pub(super) wrist: Vec3,
    pub(super) out: Vec3,
    pub(super) unit_m: f32,
}

/// The hand's own skin: its welded places in the hand bone's frame (metres), the surface's
/// edges between them, the places that touch skin the hand does not own (the wrist's rim), and
/// each owned mesh vertex with its place.
struct HandSkin {
    places: Vec<Vec3>,
    edges: Vec<Vec<u32>>,
    on_rim: Vec<bool>,
    owned: Vec<(u32, u32)>,
}

/// The walk from the wrist over the fingertip's island of skin.
struct Walk {
    /// Each place's distance along the surface from the wrist's rim; [`UNREACHED`] off the
    /// island.
    far_m: Vec<f32>,
    /// The place at the rig's fingertip marker; without a marker, the farthest place along
    /// the walk.
    tip_at: usize,
    /// Whether the rig marks the fingertip.
    is_marked: bool,
    farthest_m: f32,
    /// The walk's distance at the wrist joint (the rim lies some way up the forearm).
    wrist_m: f32,
    /// From the wrist joint to the farthest fingertip, along the surface.
    length_m: f32,
}

fn scale_of(world: &Mat4) -> f32 {
    Vec3::new(world.0[0], world.0[1], world.0[2]).length()
}

fn is_finite(vector: Vec3) -> bool {
    vector.x.is_finite() && vector.y.is_finite() && vector.z.is_finite()
}

/// The value `share` of the way up `values` sorted; 0 for none.
fn share_of(values: &mut [f32], share: f64) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    let last = values.len() - 1;
    // A share of a count: the cast only drops the fraction `round` already removed.
    let at = (share * last as f64).round().max(0.0) as usize;
    values[at.min(last)]
}

/// The unit vector a symmetric 3x3 matrix stretches most, by Jacobi turns.
fn widest_way(spread: [[f64; 3]; 3]) -> Vec3 {
    let mut a = spread;
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..JACOBI_SWEEPS {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q].abs() < 1e-14 {
                continue;
            }
            let angle = 0.5 * (2.0 * a[p][q]).atan2(a[q][q] - a[p][p]);
            let (sin, cos) = angle.sin_cos();
            for row in &mut a {
                (row[p], row[q]) = (cos * row[p] - sin * row[q], sin * row[p] + cos * row[q]);
            }
            let (row_p, row_q) = (a[p], a[q]);
            a[p] = std::array::from_fn(|k| cos * row_p[k] - sin * row_q[k]);
            a[q] = std::array::from_fn(|k| sin * row_p[k] + cos * row_q[k]);
            for row in &mut v {
                (row[p], row[q]) = (cos * row[p] - sin * row[q], sin * row[p] + cos * row[q]);
            }
        }
    }
    let most = (1..3).fold(0, |most, k| if a[k][k] > a[most][most] { k } else { most });
    Vec3::new(v[0][most] as f32, v[1][most] as f32, v[2][most] as f32)
}

/// Which of the skin's joints are `hand` or a node below it.
fn joints_of_hand(rig: &Rig, joints: &[usize], hand: usize) -> Vec<bool> {
    joints
        .iter()
        .map(|&joint| {
            std::iter::successors(Some(joint), |&node| rig.parent(node)).any(|node| node == hand)
        })
        .collect()
}

impl HandSkin {
    /// Every vertex of `mesh` weighted more than half to the hand's joints, welded by place.
    fn of(mesh: &SkinnedMesh, of_hand: &[bool], to_bone: &Mat4) -> Self {
        let mut skin = Self {
            places: Vec::new(),
            edges: Vec::new(),
            on_rim: Vec::new(),
            owned: Vec::new(),
        };
        let mut weld: HashMap<[i64; 3], u32> = HashMap::new();
        let mut place_of = vec![NO_BRANCH; mesh.positions.len()];
        let vertices = mesh.positions.iter().zip(&mesh.joints).zip(&mesh.weights);
        for (index, ((position, joints), weights)) in vertices.enumerate() {
            let share: f32 = joints
                .iter()
                .zip(weights)
                .filter(|(joint, _)| of_hand.get(usize::from(**joint)) == Some(&true))
                .map(|(_, weight)| *weight)
                .sum();
            let at = to_bone.transform_point(Vec3::from_array(*position));
            let (Ok(index_u32), true) = (u32::try_from(index), share > 0.5 && is_finite(at)) else {
                continue;
            };
            // A grid cell of the weld: the cast keeps the whole number `round` left.
            let key = at
                .to_array()
                .map(|value| (value * WELD_PER_M).round() as i64);
            let next = u32::try_from(skin.places.len()).unwrap_or(NO_BRANCH);
            let place = *weld.entry(key).or_insert(next);
            if place == next {
                skin.places.push(at);
                skin.edges.push(Vec::new());
                skin.on_rim.push(false);
            }
            place_of[index] = place;
            skin.owned.push((index_u32, place));
        }
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let corners: [u32; 3] = std::array::from_fn(|corner| {
                place_of
                    .get(triangle[corner] as usize)
                    .copied()
                    .unwrap_or(NO_BRANCH)
            });
            if corners.contains(&NO_BRANCH) {
                // It touches skin the hand does not own: the wrist.
                for place in corners.into_iter().filter(|place| *place != NO_BRANCH) {
                    skin.on_rim[place as usize] = true;
                }
                continue;
            }
            for corner in 0..3 {
                let (from, to) = (corners[corner], corners[(corner + 1) % 3]);
                if from == to {
                    continue;
                }
                for (one, other) in [(from, to), (to, from)] {
                    if !skin.edges[one as usize].contains(&other) {
                        skin.edges[one as usize].push(other);
                    }
                }
            }
        }
        skin
    }

    /// Each place's island of connected skin, and every island's size.
    fn islands(&self) -> (Vec<u32>, Vec<usize>) {
        let mut island = vec![NO_BRANCH; self.places.len()];
        let mut sizes = Vec::new();
        let mut stack = Vec::new();
        for seed in 0..self.places.len() {
            if island[seed] != NO_BRANCH {
                continue;
            }
            let label = u32::try_from(sizes.len()).unwrap_or(NO_BRANCH - 1);
            island[seed] = label;
            stack.push(seed);
            let mut size = 0;
            while let Some(from) = stack.pop() {
                size += 1;
                for &to in &self.edges[from] {
                    if island[to as usize] == NO_BRANCH {
                        island[to as usize] = label;
                        stack.push(to as usize);
                    }
                }
            }
            sizes.push(size);
        }
        (island, sizes)
    }

    /// The branches of the skin further than `level_m` along the walk: each place's branch
    /// ([`NO_BRANCH`] for none), and how many there are.
    fn branches(&self, far_m: &[f32], level_m: f32) -> (Vec<u32>, usize) {
        let past = |place: usize| far_m[place] > level_m && far_m[place] != UNREACHED;
        let mut branch = vec![NO_BRANCH; self.places.len()];
        let mut found = 0_u32;
        let mut stack = Vec::new();
        for seed in 0..self.places.len() {
            if branch[seed] != NO_BRANCH || !past(seed) {
                continue;
            }
            branch[seed] = found;
            stack.push(seed);
            while let Some(from) = stack.pop() {
                for &to in &self.edges[from] {
                    if branch[to as usize] == NO_BRANCH && past(to as usize) {
                        branch[to as usize] = found;
                        stack.push(to as usize);
                    }
                }
            }
            found += 1;
        }
        (branch, found as usize)
    }
}

impl Walk {
    /// Walks `skin` from the wrist's rim over the island of skin the fingertip `tip` (in the
    /// hand bone's frame) is on; without a fingertip, over the biggest island.
    fn new(skin: &HandSkin, tip: Option<Vec3>) -> Result<Self, RigError> {
        let (island, sizes) = skin.islands();
        let distance = |place: usize, to: Vec3| (skin.places[place] - to).length();
        let anchor = (0..skin.places.len()).reduce(|best, place| {
            let nearer = match tip {
                Some(tip) => distance(place, tip) < distance(best, tip),
                None => sizes[island[place] as usize] > sizes[island[best] as usize],
            };
            if nearer { place } else { best }
        });
        let anchor = anchor.ok_or(invalid(HoldCause::NoHandSkin))?;
        let mut far_m = vec![UNREACHED; skin.places.len()];
        // Every distance here is finite and not negative, so its bits sort as it does.
        let mut nearest = BinaryHeap::new();
        for place in 0..skin.places.len() {
            if skin.on_rim[place] && island[place] == island[anchor] {
                far_m[place] = 0.0;
                nearest.push(Reverse((0_u32, place)));
            }
        }
        while let Some(Reverse((bits, from))) = nearest.pop() {
            if f32::from_bits(bits) > far_m[from] {
                continue;
            }
            for &to in &skin.edges[from] {
                let through = far_m[from] + distance(from, skin.places[to as usize]);
                if through < far_m[to as usize] {
                    far_m[to as usize] = through;
                    nearest.push(Reverse((through.to_bits(), to as usize)));
                }
            }
        }
        let reached = |place: &usize| far_m[*place] != UNREACHED;
        if !reached(&anchor) {
            return Err(invalid(HoldCause::NoWrist));
        }
        let farthest_at = (0..skin.places.len())
            .filter(reached)
            .reduce(|best, place| {
                if far_m[place] > far_m[best] {
                    place
                } else {
                    best
                }
            })
            .unwrap_or(anchor);
        let farthest_m = far_m[farthest_at];
        let mut near_wrist: Vec<(f32, f32)> = (0..skin.places.len())
            .filter(reached)
            .map(|place| (skin.places[place].dot(skin.places[place]), far_m[place]))
            .collect();
        near_wrist.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sample: Vec<f32> = near_wrist
            .iter()
            .take(WRIST_SAMPLE_PLACES)
            .map(|(_, far)| *far)
            .collect();
        let wrist_m = share_of(&mut sample, 0.5);
        Ok(Self {
            far_m,
            tip_at: if tip.is_some() { anchor } else { farthest_at },
            is_marked: tip.is_some(),
            farthest_m,
            wrist_m,
            length_m: (farthest_m - wrist_m).max(1e-3),
        })
    }

    fn level_m(&self, share: f64) -> f32 {
        self.wrist_m + share as f32 * self.length_m
    }
}

/// The thumb: the places of the first branch of some size, along the walk, that stands apart
/// from the fingers on `thumb_way`'s side and stops short of the fingertips, and the level the
/// knuckles then lie at. No place and the usual level when no such branch is found.
fn find_thumb(skin: &HandSkin, walk: &Walk, thumb_way: Vec3) -> (Vec<bool>, f32) {
    let mut is_thumb = vec![false; skin.places.len()];
    let mut knuckle_m = walk.level_m(f64::from(KNUCKLE_SHARE_OF_HAND));
    let tip_at = walk.tip_at;
    let mut share = THUMB_FIRST_SHARE;
    while share <= THUMB_LAST_SHARE {
        let (branch, count) = skin.branches(&walk.far_m, walk.level_m(share));
        let main = branch[tip_at];
        if main == NO_BRANCH {
            break;
        }
        let mut sizes = vec![0_usize; count];
        let mut reaches = vec![0.0_f32; count];
        let mut centres = vec![Vec3::ZERO; count];
        for (place, &of) in branch.iter().enumerate() {
            if of != NO_BRANCH {
                sizes[of as usize] += 1;
                reaches[of as usize] = reaches[of as usize].max(walk.far_m[place]);
                centres[of as usize] = centres[of as usize] + skin.places[place];
            }
        }
        let centre = |of: usize| centres[of] * (1.0 / sizes[of] as f32);
        let most_reach_m = walk.wrist_m + THUMB_MOST_REACH_SHARE * walk.length_m;
        let thumb = (0..count).find(|&of| {
            of != main as usize
                && sizes[of] >= THUMB_LEAST_PLACES
                && reaches[of] <= most_reach_m
                && (centre(of) - centre(main as usize)).dot(thumb_way) > 0.0
        });
        if let Some(thumb) = thumb {
            for (place, &of) in branch.iter().enumerate() {
                is_thumb[place] = of as usize == thumb;
            }
            knuckle_m = knuckle_m.max(walk.level_m(share + KNUCKLES_PAST_THUMB_SHARE));
            break;
        }
        share += THUMB_SHARE_STEP;
    }
    (is_thumb, knuckle_m)
}

/// What the fingers' slices say: their middle line, the way across them, and their size.
struct FingerShape {
    line: FingerLine,
    across: Vec3,
    palm: Vec3,
    votes: PalmVotes,
    thumb_sign: f32,
    thickness_m: f32,
    middle_m: f32,
}

/// The hand's standard frame in the hand bone's frame, and the thumb's places.
struct HandSides<'a> {
    thumb_way: Vec3,
    palm_way: Vec3,
    is_thumb: &'a [bool],
}

impl FingerShape {
    fn new(
        skin: &HandSkin,
        walk: &Walk,
        is_finger: &[bool],
        knuckle_m: f32,
        sides: &HandSides<'_>,
    ) -> Result<Self, RigError> {
        let step_m = (walk.farthest_m - knuckle_m) / FINGER_BINS as f32;
        if step_m.is_nan() || step_m <= 0.0 || !is_finger.contains(&true) {
            return Err(invalid(HoldCause::NoFingers));
        }
        // A slice of the walk: the cast drops the fraction of a number that is not negative.
        let slice = |place: usize| {
            (((walk.far_m[place] - knuckle_m) / step_m) as usize).min(FINGER_BINS - 1)
        };
        let fingers = || (0..skin.places.len()).filter(|place| is_finger[*place]);
        let mut middle = [Vec3::ZERO; FINGER_BINS];
        let mut held = [0_usize; FINGER_BINS];
        for place in fingers() {
            middle[slice(place)] = middle[slice(place)] + skin.places[place];
            held[slice(place)] += 1;
        }
        // An empty slice takes the one before it; empty slices at the knuckles the first held.
        let first_held = held.iter().position(|count| *count > 0).unwrap_or(0);
        for bin in 0..FINGER_BINS {
            middle[bin] = match held[bin] {
                0 if bin > first_held => middle[bin - 1],
                0 => middle[first_held] * (1.0 / held[first_held].max(1) as f32),
                count => middle[bin] * (1.0 / count as f32),
            };
        }
        // The way across the fingers: where they spread most about their slices' middles.
        let offs = fingers().map(|place| skin.places[place] - middle[slice(place)]);
        let across = widest_spread(offs).ok_or(invalid(HoldCause::DegenerateHand))?;
        // The middle line, kept in the plane across which the fingers lie side by side.
        let base = middle[0].dot(across);
        for point in &mut middle {
            *point = *point + across * (base - point.dot(across));
        }
        let heading = headings(&middle, across).ok_or(invalid(HoldCause::DegenerateHand))?;
        // The thumb's middle against the fingers' start, when a thumb was found.
        let thumbs = sides.is_thumb.iter().filter(|is| **is).count();
        let thumb_off = (thumbs > 0).then(|| {
            let sum = (0..skin.places.len())
                .filter(|place| sides.is_thumb[*place])
                .fold(Vec3::ZERO, |sum, place| sum + skin.places[place]);
            sum * (1.0 / thumbs as f32) - middle[0]
        });
        let (palm, votes) = palm_side(heading[0].cross(across), &heading, thumb_off, sides)
            .ok_or(invalid(HoldCause::DegenerateHand))?;
        let mut thumb_side = sides.thumb_way.dot(across);
        if let Some(off) = thumb_off.filter(|_| thumb_side.abs() < THUMB_SIDE_LEAST) {
            thumb_side = off.dot(across);
        }
        let mut run_m = [step_m / 2.0; FINGER_BINS];
        for bin in 1..FINGER_BINS {
            run_m[bin] = run_m[bin - 1] + (middle[bin] - middle[bin - 1]).length();
        }
        let (mut depths, mut offsets) = (Vec::new(), Vec::new());
        for place in fingers() {
            let bin = slice(place);
            let off = skin.places[place] - middle[bin];
            if bin < FINGER_BINS / 2 {
                depths.push(off.dot(palm_side_up(across, heading[bin], palm)));
            }
            offsets.push(off.dot(across));
        }
        Ok(Self {
            line: FingerLine {
                middle,
                heading,
                run_m,
                step_m,
                knuckle_m,
            },
            across,
            palm,
            votes,
            thumb_sign: if thumb_side < 0.0 { -1.0 } else { 1.0 },
            thickness_m: share_of(&mut depths, 0.9) - share_of(&mut depths, 0.1),
            middle_m: (share_of(&mut offsets, 0.05) + share_of(&mut offsets, 0.95)) / 2.0,
        })
    }
}

/// The palm's side, one way or the other along `square` (square to the fingers' start and to
/// the way across them): the side of the fingers the thumb lies on (`thumb_off` is its middle
/// from the fingers' start), else the standard frame's; only a hand with neither takes the
/// side its fingers curl to. The curl alone misleads: a splayed glove's fingers bend a little
/// backward. `None` when `square` has no length.
fn palm_side(
    square: Vec3,
    heading: &[Vec3; FINGER_BINS],
    thumb_off: Option<Vec3>,
    sides: &HandSides<'_>,
) -> Option<(Vec3, PalmVotes)> {
    let palm = square.normalized()?;
    let votes = PalmVotes {
        thumb_m: thumb_off.map_or(0.0, |off| off.dot(palm)),
        standard: palm.dot(sides.palm_way),
        curl: (heading[FINGER_BINS - 1] - heading[0]).dot(palm),
    };
    let side = if votes.thumb_m.abs() > THUMB_VOTE_LEAST_M {
        votes.thumb_m
    } else if votes.standard.abs() > STANDARD_VOTE_LEAST {
        votes.standard
    } else {
        votes.curl
    };
    if side >= 0.0 {
        return Some((palm, votes));
    }
    let turned = PalmVotes {
        thumb_m: -votes.thumb_m,
        standard: -votes.standard,
        curl: -votes.curl,
    };
    Some((-palm, turned))
}

/// The unit way `offs` spread most along; `None` when they have no spread.
fn widest_spread(offs: impl Iterator<Item = Vec3>) -> Option<Vec3> {
    let mut spread = [[0.0_f64; 3]; 3];
    for off in offs {
        let off = off.to_array();
        for (row, spread_row) in spread.iter_mut().enumerate() {
            for (column, sum) in spread_row.iter_mut().enumerate() {
                *sum += f64::from(off[row]) * f64::from(off[column]);
            }
        }
    }
    if spread[0][0] + spread[1][1] + spread[2][2] < 1e-12 {
        return None;
    }
    widest_way(spread).normalized()
}

/// Each slice's heading along the middle line, square to `across`; a slice with none takes the
/// one before it. `None` when the line has no heading anywhere.
fn headings(middle: &[Vec3; FINGER_BINS], across: Vec3) -> Option<[Vec3; FINGER_BINS]> {
    let heading_at = |bin: usize| {
        let way = middle[(bin + 1).min(FINGER_BINS - 1)] - middle[bin.saturating_sub(1)];
        let square = way - across * way.dot(across);
        (square.dot(square) > 1e-10)
            .then(|| square.normalized())
            .flatten()
    };
    let first = (0..FINGER_BINS).find_map(heading_at)?;
    let mut heading = [first; FINGER_BINS];
    for bin in 0..FINGER_BINS {
        heading[bin] = heading_at(bin).unwrap_or(if bin > 0 { heading[bin - 1] } else { first });
    }
    Some(heading)
}

/// The unit vector square to `across` and `heading` on the palm's side.
pub(super) fn palm_side_up(across: Vec3, heading: Vec3, palm: Vec3) -> Vec3 {
    let up = across.cross(heading).normalized().unwrap_or(palm);
    if up.dot(palm) < 0.0 { -up } else { up }
}

/// The mesh vertices at the finger places, each with how far along the walk it lies.
fn finger_vertices(
    mesh: &SkinnedMesh,
    skin: &HandSkin,
    walk: &Walk,
    is_finger: &[bool],
) -> Vec<FingerVertex> {
    skin.owned
        .iter()
        .filter(|(_, place)| is_finger[*place as usize])
        .filter_map(|&(index, place)| {
            Some(FingerVertex {
                index,
                walk_m: walk.far_m[place as usize],
                position: *mesh.positions.get(index as usize)?,
                normal: *mesh.normals.get(index as usize)?,
            })
        })
        .collect()
}

impl ForearmBack {
    /// The forearm bone at `forearm` (bind world) with its wrist at `hand`'s, `up` being the
    /// back of the arm in the forearm bone's frame. `None` for a forearm of no length.
    fn new(forearm: &Mat4, hand: &Mat4, up: Vec3, rig_unit_m: f32) -> Option<Self> {
        let wrist = forearm
            .inverse_affine()?
            .transform_point(hand.translation());
        let along = wrist.normalized()?;
        Some(Self {
            wrist,
            out: (up - along * up.dot(along)).normalized()?,
            unit_m: scale_of(forearm) * rig_unit_m,
        })
    }
}

impl HandMeasure {
    /// A rigid palm for a mapped hand without a usable finger surface. Keep
    /// the same hold, wrist and support-arm solvers. No mesh vertices are
    /// assigned to the fingers. Import diagnostics still use the strict
    /// measurement in `new`.
    #[must_use]
    pub fn from_skeleton(
        rig: &Rig,
        profile: &RigProfile,
        side: ArmSide,
        rig_unit_m: f32,
    ) -> Option<Self> {
        use crate::HandTipKind;
        let (_, lower, hand, _) = arm_bones(side);
        let mut worlds = Vec::new();
        rig.world_matrices(&rig.rest, &mut worlds);
        let wrist = worlds.get(profile.node(hand)?)?;
        let elbow = worlds.get(profile.node(lower)?)?;
        let bone_unit_m = scale_of(wrist) * rig_unit_m;
        let span = (wrist.translation() - elbow.translation()).length() * rig_unit_m;
        if ![bone_unit_m, span]
            .iter()
            .all(|v| v.is_finite() && *v > 1e-6)
        {
            return None;
        }
        let (metric, sign) = match side {
            ArmSide::Left => (profile.left_hand_metric(), 1.),
            ArmSide::Right => (profile.right_hand_metric(), -1.),
        };
        // The native palm offset already absorbs armature scale and roll.
        // Bound an erroneous tip marker by the actual elbow-wrist span.
        let basis = profile.aligned_rotation(hand).inverse();
        let heading = basis.rotate(Vec3::new(sign, 0., 0.));
        let across = basis.rotate(Vec3::new(0., 0., 1.));
        let palm = basis.rotate(Vec3::new(0., -1., 0.));
        let along = (metric.local_palm_offset * bone_unit_m).dot(heading);
        let length_m = match metric.tip_kind {
            HandTipKind::Knuckle => metric.span_rig_units * rig_unit_m * 1.85,
            HandTipKind::Fingertip => metric.span_rig_units * rig_unit_m,
            HandTipKind::ForearmFallback => span * 0.71,
        }
        .clamp(0.45 * span, 0.95 * span);
        if !along.is_finite() || !length_m.is_finite() {
            return None;
        }
        let knuckle_m = along.clamp(0.32 * length_m, 0.54 * length_m);
        let step_m = (length_m - knuckle_m) / FINGER_BINS as f32;
        let run_m = std::array::from_fn(|i| (i as f32 + 0.5) * step_m);
        let line = FingerLine {
            middle: run_m.map(|d| heading * (knuckle_m + d)),
            heading: [heading; FINGER_BINS],
            run_m,
            step_m,
            knuckle_m,
        };
        let forearm = ForearmBack::new(
            elbow,
            wrist,
            profile.aligned_rotation(lower).inverse().rotate(Vec3::UP),
            rig_unit_m,
        );
        Some(Self {
            side,
            bone_unit_m,
            line,
            across,
            palm,
            forearm,
            // No skin deformation on this path.
            to_bone: Mat4::IDENTITY,
            from_bone: Mat4::IDENTITY,
            palm_votes: PalmVotes {
                thumb_m: 0.,
                standard: 1.,
                curl: 0.,
            },
            thumb_sign: 1.,
            finger_thickness_m: length_m * 0.11,
            fingers_middle_m: 0.,
            length_m,
            walk_length_m: length_m,
            finger_places: 0,
            thumb_places: 0,
            hand_places: 0,
            skin_places: 0,
            fingers: Vec::new(),
        })
    }

    /// Measures `side`'s hand of `model` (the model as it is drawn: measure after
    /// [`RiggedModel::repair_skin`] when the skin is repaired), whose bones `profile` and
    /// `convention` name. `rig_unit_m` is the metres in one unit of the rig's space at the
    /// figure's drawn size (its height in metres over its bind height in rig units).
    ///
    /// The fingertip is the last of the convention's tip names for the hand that the rig has.
    /// Without one the hand is the biggest island of skin on the hand bone, the farthest place
    /// along the walk stands in for the fingertip when the thumb is told apart, and the hand's
    /// length comes from the walk alone.
    ///
    /// Errors: [`RigError::MissingBones`] when the rig has no such hand bone;
    /// [`RigError::InvalidHold`] with [`HoldCause::InvalidSize`] for a `rig_unit_m` that is
    /// not finite and positive, `NoHandSkin` when no vertex is the hand's, `NoWrist` when the
    /// hand's skin does not join the arm's, `NoFingers` when nothing lies past the knuckles
    /// and `DegenerateHand` when the fingers' skin has no extent.
    pub fn new(
        model: &RiggedModel,
        profile: &RigProfile,
        convention: &Convention,
        side: ArmSide,
        rig_unit_m: f32,
    ) -> Result<Self, RigError> {
        if !(rig_unit_m.is_finite() && rig_unit_m > 0.0) {
            return Err(invalid(HoldCause::InvalidSize));
        }
        let (_, lower_bone, hand_bone, _) = arm_bones(side);
        let rig = &model.rig;
        let node_of = |bone: StandardBone| profile.node(bone).filter(|node| *node < rig.len());
        let hand = node_of(hand_bone).ok_or(RigError::MissingBones {
            bones: vec![hand_bone],
        })?;
        let mut worlds = Vec::new();
        rig.world_matrices(&rig.rest, &mut worlds);
        let bone_unit_m = scale_of(&worlds[hand]) * rig_unit_m;
        let hand_joint = model.skin.joints.iter().position(|joint| *joint == hand);
        let inverse_bind = hand_joint
            .and_then(|joint| model.skin.inverse_binds.get(joint))
            .ok_or(invalid(HoldCause::NoHandSkin))?;
        let metres = Transform {
            scale: Vec3::splat(bone_unit_m),
            ..Transform::IDENTITY
        };
        let to_bone = metres.matrix() * *inverse_bind;
        let (Some(from_bone), Some(from_hand)) =
            (to_bone.inverse_affine(), worlds[hand].inverse_affine())
        else {
            return Err(invalid(HoldCause::DegenerateHand));
        };
        let of_hand = joints_of_hand(rig, &model.skin.joints, hand);
        let skin = HandSkin::of(&model.mesh, &of_hand, &to_bone);
        let tip = convention
            .tip_names(hand_bone)
            .iter()
            .rev()
            .find_map(|name| rig.find(name))
            .map(|node| from_hand.transform_point(worlds[node].translation()) * bone_unit_m);
        let walk = Walk::new(&skin, tip)?;
        let from_standard = profile.aligned_rotation(hand_bone).inverse();
        let thumb_way = from_standard.rotate(Vec3::new(0.0, 0.0, 1.0));
        let (is_thumb, knuckle_m) = find_thumb(&skin, &walk, thumb_way);
        let is_finger: Vec<bool> = (0..skin.places.len())
            .map(|place| walk.far_m[place].is_finite() && walk.far_m[place] > knuckle_m)
            .zip(&is_thumb)
            .map(|(past_knuckles, is_thumb)| past_knuckles && !is_thumb)
            .collect();
        let sides = HandSides {
            thumb_way,
            palm_way: from_standard.rotate(Vec3::new(0.0, -1.0, 0.0)),
            is_thumb: &is_thumb,
        };
        let shape = FingerShape::new(&skin, &walk, &is_finger, knuckle_m, &sides)?;
        // Straight from the wrist to the fingertip where the rig marks one, else from the walk.
        let length_m = if walk.is_marked {
            TIP_SPAN_SHARE * skin.places[walk.tip_at].length()
        } else {
            WALK_SPAN_SHARE * walk.length_m
        };
        let fingers = finger_vertices(&model.mesh, &skin, &walk, &is_finger);
        let forearm = node_of(lower_bone).and_then(|forearm| {
            let up = profile.aligned_rotation(lower_bone).inverse();
            ForearmBack::new(
                &worlds[forearm],
                &worlds[hand],
                up.rotate(Vec3::UP),
                rig_unit_m,
            )
        });
        let measure = Self {
            side,
            bone_unit_m,
            to_bone,
            from_bone,
            line: shape.line,
            across: shape.across,
            palm: shape.palm,
            palm_votes: shape.votes,
            thumb_sign: shape.thumb_sign,
            finger_thickness_m: shape.thickness_m,
            fingers_middle_m: shape.middle_m,
            length_m,
            walk_length_m: walk.length_m,
            finger_places: is_finger.iter().filter(|is| **is).count(),
            thumb_places: is_thumb.iter().filter(|is| **is).count(),
            hand_places: walk.far_m.iter().filter(|far| far.is_finite()).count(),
            skin_places: skin.places.len(),
            fingers,
            forearm,
        };
        let sized = [measure.length_m, measure.finger_thickness_m, bone_unit_m];
        if sized.iter().all(|size| size.is_finite() && *size > 0.0) {
            Ok(measure)
        } else {
            Err(invalid(HoldCause::DegenerateHand))
        }
    }

    /// Which hand this is.
    #[must_use]
    pub fn side(&self) -> ArmSide {
        self.side
    }

    /// The hand's length for fitting a handle, wrist to fingertips, in metres.
    #[must_use]
    pub fn length_m(&self) -> f32 {
        self.length_m
    }

    /// The walk along the skin from the wrist joint to the farthest fingertip, in metres.
    #[must_use]
    pub fn walk_length_m(&self) -> f32 {
        self.walk_length_m
    }

    /// How thick the fingers are, back to palm side, in metres.
    #[must_use]
    pub fn finger_thickness_m(&self) -> f32 {
        self.finger_thickness_m
    }

    /// Welded skin places of the fingers (past the knuckles, without the thumb).
    #[must_use]
    pub fn finger_places(&self) -> usize {
        self.finger_places
    }

    /// Welded skin places of the thumb; 0 when none was told apart.
    #[must_use]
    pub fn thumb_places(&self) -> usize {
        self.thumb_places
    }

    /// Welded skin places of the hand itself: the island of skin the fingertip is on.
    #[must_use]
    pub fn hand_places(&self) -> usize {
        self.hand_places
    }

    /// Every welded skin place the hand bone carries, sleeves and hems included.
    #[must_use]
    pub fn skin_places(&self) -> usize {
        self.skin_places
    }

    /// The way across the fingers, toward the thumb's side, in the hand bone's frame: the line
    /// a held handle lies along.
    #[must_use]
    pub fn grip_axis(&self) -> Vec3 {
        self.across * self.thumb_sign
    }

    /// The way the palm faces, in the hand bone's frame.
    #[must_use]
    pub fn palm(&self) -> Vec3 {
        self.palm
    }

    /// What the thumb, the standard frame and the fingers' curl each said of that side.
    #[must_use]
    pub fn palm_votes(&self) -> PalmVotes {
        self.palm_votes
    }

    /// The way the fingers leave the knuckles, in the hand bone's frame.
    #[must_use]
    pub fn knuckle_heading(&self) -> Vec3 {
        self.line.heading[0]
    }

    /// Metres in one unit of the hand bone's frame, at the figure's drawn size.
    #[must_use]
    pub fn bone_unit_m(&self) -> f32 {
        self.bone_unit_m
    }
}

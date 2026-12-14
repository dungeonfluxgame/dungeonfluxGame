//! Rig fit: a rigged model of any source fitted into the standard skeleton when it is made
//! (`planning/battle-weapon-rigging-architecture.md`, "Rig fit at hero creation").
//! [`fit_rig`] reads a rigged GLB and the height it is meant to stand, and answers with a
//! [`RigFit`]: which node plays each standard bone and how that was found ([`FitSource`]), the
//! file's up and facing axes, its rest pose, the measured body, its sockets, both hands, and a
//! [`FitReport`] of a closed list of checks ([`FitCheckId`]), each pass, warn or fail with its
//! numbers. A fit with no failed check ([`RigFit::passes`]) plays every standard clip.
//!
//! The bone map is tried from three sources, every one judged by the same checks: each naming
//! convention of the table (names are a hint, never trusted: a convention whose left arm hangs on
//! the figure's right fails [`FitCheckId::Sides`]), then the skeleton's own structure (its tree,
//! its joints' places, which joints carry skin; see `infer`), or, when the caller passes one, a
//! [`RigProposal`] alone. An advisor that reads a [`SkeletonOutline`] writes such a proposal; it
//! is only ever a candidate, and the fit of it says whether it holds.
//!
//! The fit itself goes by node index throughout, so names that nodes share cannot fail it. A
//! consumer reads [`conform_glb`]'s copy as the table's own convention (no fitted name is
//! shared in that copy), or, for a file whose fitted names are its own, loads the model as
//! `RigProfile::new(&model.rig, &fit.convention()?)` after [`RigFit::upright`]. The fit
//! reads no file but the bytes it is given, and never panics on them: an unreadable file is a
//! [`RigError`], an unfittable skeleton a fit that does not pass.
mod anatomy;
mod checks;
mod conform;
mod infer;
mod outline;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::convention::{Convention, Conventions};
use crate::error::{FitCause, HoldCause, RigError};
use crate::glb::Glb;
use crate::math::{Quat, Vec3};
use crate::rig::{Rig, RiggedModel};
use crate::skeleton::{BONE_COUNT, StandardBone};
use crate::socket::WeaponSocket;

use self::anatomy::Anatomy;
use self::checks::{Candidate, evaluate};

pub use self::conform::conform_glb;
pub use self::outline::{
    OutlineNode, ProposedBone, RigProposal, SkeletonOutline, skeleton_outline,
};

/// The `format` of a [`RigFit`] as JSON.
pub const RIG_FIT_FORMAT: &str = "df-rig rig fit 1";

/// A signed axis of a file's own space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    PosX,
    NegX,
    PosY,
    NegY,
    PosZ,
    NegZ,
}

impl Axis {
    /// Every axis.
    pub const ALL: [Self; 6] = [
        Self::PosX,
        Self::NegX,
        Self::PosY,
        Self::NegY,
        Self::PosZ,
        Self::NegZ,
    ];

    /// The axis's serde name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::PosX => "pos_x",
            Self::NegX => "neg_x",
            Self::PosY => "pos_y",
            Self::NegY => "neg_y",
            Self::PosZ => "pos_z",
            Self::NegZ => "neg_z",
        }
    }

    /// The axis whose [`Self::key`] is `key`.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|axis| axis.key() == key)
    }

    /// The axis as a unit vector.
    #[must_use]
    pub const fn unit(self) -> Vec3 {
        match self {
            Self::PosX => Vec3::new(1.0, 0.0, 0.0),
            Self::NegX => Vec3::new(-1.0, 0.0, 0.0),
            Self::PosY => Vec3::new(0.0, 1.0, 0.0),
            Self::NegY => Vec3::new(0.0, -1.0, 0.0),
            Self::PosZ => Vec3::new(0.0, 0.0, 1.0),
            Self::NegZ => Vec3::new(0.0, 0.0, -1.0),
        }
    }

    /// The axis `direction` lies within `least_cosine` of, when it lies that near one.
    pub(crate) fn nearest(direction: Vec3, least_cosine: f32) -> Option<Self> {
        let direction = direction.normalized()?;
        Self::ALL
            .into_iter()
            .map(|axis| (axis, axis.unit().dot(direction)))
            .filter(|(_, cosine)| *cosine >= least_cosine)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(axis, _)| axis)
    }
}

/// How a fit's bone map was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FitSource {
    /// The table's convention of this name names the bones, and the checks agree.
    Convention { name: String },
    /// Read from the skeleton's structure; its node names played no part.
    Inferred,
    /// A [`RigProposal`] the caller passed, held to the same checks.
    Advised,
}

/// A node of the fitted file: its index and its name there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FittedNode {
    pub node: usize,
    pub name: String,
}

/// The pose a rig rests in, by how far its upper arms hang below level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestPoseKind {
    /// Arms level, within 20 degrees.
    TPose,
    /// Arms 20 to 70 degrees below level.
    APose,
    /// Arms hanging lower, at the figure's sides.
    IPose,
    /// Arms raised, or one unlike the other.
    Other,
}

/// A fitted body's sizes, in metres at the height it is meant to stand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyMeasure {
    /// The height the caller stated.
    pub height_m: f32,
    /// Metres in one unit of the file's space: the stated height over the skin's bind height.
    /// It is `HandMeasure::new`'s `rig_unit_m`.
    pub unit_m: f32,
    /// The hips above the feet in the bind pose (`RigProfile::hip_height_m` in metres): what
    /// scales a standard clip's travel and df-anim's body proportions.
    pub hip_height_m: f32,
    /// Between the two upper arm joints.
    pub shoulder_width_m: f32,
    /// Between the two upper leg joints.
    pub hip_width_m: f32,
    /// Fingertip to fingertip along the arms: the shoulder width and both arms' bones.
    pub arm_span_m: f32,
    /// Each mapped bone's length, from its joint to the joint or tip it points at.
    pub bone_lengths_m: BTreeMap<StandardBone, f32>,
}

/// A socket's rigid frame in the bind pose, in the upright figure's space, in metres at the
/// height it is meant to stand.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FittedSocket {
    pub socket: WeaponSocket,
    pub origin_m: [f32; 3],
    /// A unit quaternion (x, y, z, w).
    pub rotation: [f32; 4],
}

/// What a hand's measure says (`HandMeasure`, taken on the repaired skin). Directions are unit
/// vectors in the hand bone's own frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandSummary {
    pub length_m: f32,
    pub walk_length_m: f32,
    pub finger_thickness_m: f32,
    pub finger_places: usize,
    pub thumb_places: usize,
    pub grip_axis: [f32; 3],
    pub palm: [f32; 3],
    pub knuckle_heading: [f32; 3],
    /// Whether the measured thumb side is the standard frame's (forward in the T-pose).
    pub thumb_side_agrees: bool,
    /// Whether the measured palm side is the standard frame's (down in the T-pose).
    pub palm_side_agrees: bool,
}

/// One hand of a fit: its measure, or why it has none (the weapon then takes the palm socket).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum FittedHand {
    Measured { measure: HandSummary },
    Unmeasured { cause: HoldCause },
}

/// What a fit measured once every required bone had a node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FitMeasures {
    pub rest_pose: RestPoseKind,
    /// How far the upper arms hang below level in the bind pose, in degrees (the two arms'
    /// mean; negative for raised arms).
    pub arm_drop_deg: f32,
    pub body: BodyMeasure,
    /// Every socket the rig has, in `WeaponSocket::ALL` order.
    pub sockets: Vec<FittedSocket>,
    pub left_hand: FittedHand,
    pub right_hand: FittedHand,
}

/// One check of a fit. A check that fails makes the fit fail; [`Self::Proportions`] and
/// [`Self::Hands`] only ever warn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitCheckId {
    /// The file holds one skin on one skinned mesh, its joints one tree.
    OneSkeleton,
    /// Every required standard bone has a node of its own that its name finds.
    BonesMapped,
    /// Each mapped bone's node lies below its standard parent's.
    ChainOrder,
    /// The up and facing axes can be told; a file not Y-up facing +Z warns.
    Axes,
    /// The bones mapped left lie on the figure's left.
    Sides,
    /// Left and right limb bones are as long as one another.
    Symmetry,
    /// The limbs suit the stated height; odd ones (short arms) are flagged, never refused.
    Proportions,
    /// After the skin repair every body part carries skin.
    SkinCoverage,
    /// Both hands measure, thumb and palm on the standard frame's sides.
    Hands,
    /// The feet are below the hips, level with one another and on the floor.
    Feet,
    /// Standard poses play: finite, no bone stretched, the skin with its limb, limbs where the
    /// pose sends them.
    MotionSmoke,
}

impl FitCheckId {
    /// Every check, in the order a report lists them.
    pub const ALL: [Self; 11] = [
        Self::OneSkeleton,
        Self::BonesMapped,
        Self::ChainOrder,
        Self::Axes,
        Self::Sides,
        Self::Symmetry,
        Self::Proportions,
        Self::SkinCoverage,
        Self::Hands,
        Self::Feet,
        Self::MotionSmoke,
    ];

    /// The check's serde name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::OneSkeleton => "one_skeleton",
            Self::BonesMapped => "bones_mapped",
            Self::ChainOrder => "chain_order",
            Self::Axes => "axes",
            Self::Sides => "sides",
            Self::Symmetry => "symmetry",
            Self::Proportions => "proportions",
            Self::SkinCoverage => "skin_coverage",
            Self::Hands => "hands",
            Self::Feet => "feet",
            Self::MotionSmoke => "motion_smoke",
        }
    }

    /// The check whose [`Self::key`] is `key`.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|check| check.key() == key)
    }
}

/// How a check came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitOutcome {
    Pass,
    /// Usable, with something a person may want to know.
    Warn,
    /// The fit does not pass.
    Fail,
}

/// One check's outcome and the numbers behind it, by name (lengths in metres, shares 0 to 1,
/// angles in degrees, counts as they are; a flag is 1 or 0).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FitCheck {
    pub id: FitCheckId,
    pub outcome: FitOutcome,
    pub numbers: BTreeMap<String, f32>,
}

/// A fit's checks, in [`FitCheckId::ALL`] order. A check that could not run because an earlier
/// one failed (no bone map, no axes) is left out.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FitReport {
    pub checks: Vec<FitCheck>,
}

impl FitReport {
    /// The check `id`, when it ran.
    #[must_use]
    pub fn check(&self, id: FitCheckId) -> Option<&FitCheck> {
        self.checks.iter().find(|check| check.id == id)
    }

    /// The checks that came out `outcome`.
    #[must_use]
    pub fn with_outcome(&self, outcome: FitOutcome) -> Vec<FitCheckId> {
        self.checks
            .iter()
            .filter(|check| check.outcome == outcome)
            .map(|check| check.id)
            .collect()
    }
}

/// A rigged model's fit into the standard skeleton (see the module).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigFit {
    /// [`RIG_FIT_FORMAT`].
    pub format: String,
    pub source: FitSource,
    /// The node of every standard bone that has one.
    pub bones: BTreeMap<StandardBone, FittedNode>,
    /// The tip nodes past an end bone (head top, knuckle then fingertip, toe tip).
    pub tips: BTreeMap<StandardBone, Vec<FittedNode>>,
    /// The file's axis that is the figure's up; `None` when it could not be told.
    pub up: Option<Axis>,
    /// The file's axis the figure faces.
    pub facing: Option<Axis>,
    /// `None` when a required bone has no node or the axes could not be told.
    pub measures: Option<FitMeasures>,
    pub report: FitReport,
}

impl RigFit {
    /// Whether no check failed: the model plays every standard clip as it is fitted.
    #[must_use]
    pub fn passes(&self) -> bool {
        self.measures.is_some() && self.report.with_outcome(FitOutcome::Fail).is_empty()
    }

    /// Whether the file already stands Y-up facing +Z, as every loader takes a rig to.
    #[must_use]
    pub fn is_upright(&self) -> bool {
        self.up == Some(Axis::PosY) && self.facing == Some(Axis::PosZ)
    }

    /// The turn taking the file's space to the standard one (Y up, facing +Z, left at +X).
    fn upright_turn(&self) -> Option<Quat> {
        anatomy::upright_turn(self.up?, self.facing?)
    }

    /// Turns `model` (read from the fitted file) upright in place, at its root nodes, so its
    /// skinned figure stands Y-up facing +Z. Nothing changes for a file that is upright already
    /// or whose axes the fit could not tell.
    pub fn upright(&self, model: &mut RiggedModel) {
        if let Some(turn) = self.upright_turn().filter(|_| !self.is_upright()) {
            anatomy::turn_model(model, turn);
        }
    }

    /// The fit's bone map as a naming convention of the fitted file: each bone and tip by its
    /// node's name there, for `RigProfile::new` and `HandMeasure::new`. Those find a node by
    /// its name, so a file in which a fitted node shares its name is read through
    /// [`conform_glb`]'s copy instead.
    ///
    /// Errors: [`RigError::InvalidFit`] with [`FitCause::Unmapped`] when a required bone has no
    /// node.
    pub fn convention(&self) -> Result<Convention, RigError> {
        if StandardBone::REQUIRED
            .iter()
            .any(|bone| !self.bones.contains_key(bone))
        {
            return Err(RigError::InvalidFit {
                cause: FitCause::Unmapped,
            });
        }
        let names = |nodes: &[FittedNode]| nodes.iter().map(|node| node.name.clone()).collect();
        Ok(Convention::from_node_names(
            self.bones
                .iter()
                .map(|(bone, node)| (*bone, names(std::slice::from_ref(node))))
                .collect(),
            self.tips
                .iter()
                .map(|(bone, nodes)| (*bone, names(nodes)))
                .collect(),
        ))
    }

    /// The fit as JSON.
    #[must_use]
    pub fn to_json(&self) -> String {
        // Strings, finite floats and maps keyed by unit variants always serialise.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The fit in `json`.
    ///
    /// Errors: [`RigError::InvalidFit`] with [`FitCause::UnreadableJson`] or
    /// [`FitCause::UnknownFormat`].
    pub fn from_json(json: &[u8]) -> Result<Self, RigError> {
        let fit: Self = serde_json::from_slice(json).map_err(|error| RigError::InvalidFit {
            cause: FitCause::UnreadableJson {
                line: error.line(),
                column: error.column(),
            },
        })?;
        if fit.format != RIG_FIT_FORMAT {
            return Err(RigError::InvalidFit {
                cause: FitCause::UnknownFormat,
            });
        }
        Ok(fit)
    }
}

/// A bone map under trial: each standard bone's node, and the tip nodes past the end bones
/// (most preferred first; a hand's knuckle before its fingertip).
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct BoneMap {
    pub(crate) nodes: [Option<usize>; BONE_COUNT],
    pub(crate) tips: [Vec<usize>; BONE_COUNT],
}

impl BoneMap {
    /// The map `convention` names in `rig`. A name is only a hint: of the nodes that share
    /// one, a joint of the skin is taken before a node that binds none, and the first of
    /// either. The checks then judge the map like any other.
    fn named(rig: &Rig, anatomy: &Anatomy, convention: &Convention) -> Self {
        let is_joint = |node: &usize| anatomy.is_joint.get(*node).copied().unwrap_or(false);
        let find = |names: &[String]| -> Vec<usize> {
            names
                .iter()
                .filter_map(|name| {
                    let sharing: Vec<usize> = (0..rig.len())
                        .filter(|node| rig.name(*node) == name)
                        .collect();
                    let joint = sharing.iter().copied().find(is_joint);
                    joint.or(sharing.first().copied())
                })
                .collect()
        };
        Self {
            nodes: StandardBone::ALL.map(|bone| find(convention.bone_names(bone)).first().copied()),
            tips: StandardBone::ALL.map(|bone| find(convention.tip_names(bone))),
        }
    }

    fn is_complete(&self) -> bool {
        StandardBone::REQUIRED
            .iter()
            .all(|bone| self.nodes[bone.index()].is_some())
    }
}

/// What a GLB says of its skeletons beyond the one model read from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SkinCounts {
    pub(crate) skins: usize,
    pub(crate) skinned_meshes: usize,
}

impl SkinCounts {
    fn of(glb: &[u8]) -> Result<Self, RigError> {
        let document = Glb::parse(glb)?.document;
        Ok(Self {
            skins: document.skins.len(),
            skinned_meshes: document
                .nodes
                .iter()
                .filter(|node| node.mesh.is_some() && node.skin.is_some())
                .count(),
        })
    }
}

/// Fits the rigged model in `glb`, meant to stand `height_m` metres, into the standard skeleton
/// (see the module): by a convention of `conventions` the checks agree with, else by its
/// structure; with `proposal`, by that proposal alone.
///
/// Errors: [`RigError::InvalidFit`] with [`FitCause::InvalidHeight`] for a height that is not
/// finite and positive; what [`RiggedModel::from_glb`] gives for a file it cannot read. A
/// skeleton that does not fit is not an error: its [`RigFit`] does not pass.
pub fn fit_rig(
    glb: &[u8],
    height_m: f32,
    conventions: &Conventions,
    proposal: Option<&RigProposal>,
) -> Result<RigFit, RigError> {
    let counts = SkinCounts::of(glb)?;
    let model = RiggedModel::from_glb(glb)?;
    fit_model(model, counts, height_m, conventions, proposal)
}

/// [`fit_rig`] of a model already read.
pub(crate) fn fit_model(
    mut model: RiggedModel,
    counts: SkinCounts,
    height_m: f32,
    conventions: &Conventions,
    proposal: Option<&RigProposal>,
) -> Result<RigFit, RigError> {
    if !(height_m.is_finite() && height_m > 0.0) {
        return Err(RigError::InvalidFit {
            cause: FitCause::InvalidHeight,
        });
    }
    // The fit copies the model once per candidate; its pictures play no part.
    let mesh = &mut model.mesh;
    mesh.base_colour = None;
    mesh.normal_map = None;
    mesh.metallic_roughness = None;
    mesh.occlusion_map = None;
    mesh.emissive_map = None;
    let anatomy = Anatomy::of(&model);
    let mut candidates = Vec::new();
    if let Some(proposal) = proposal {
        candidates.push(Candidate {
            source: FitSource::Advised,
            map: proposal.bone_map(&model.rig, &anatomy),
            up: proposal.up,
            facing: proposal.facing,
        });
    } else {
        for name in conventions.names() {
            let map = BoneMap::named(&model.rig, &anatomy, conventions.get(name)?);
            if map.is_complete() {
                candidates.push(Candidate {
                    source: FitSource::Convention {
                        name: name.to_owned(),
                    },
                    map,
                    up: None,
                    facing: None,
                });
            }
        }
        candidates.push(Candidate {
            source: FitSource::Inferred,
            map: infer::infer_bone_map(&model.rig, &anatomy).unwrap_or_default(),
            up: None,
            facing: None,
        });
    }
    let mut best: Option<(usize, RigFit)> = None;
    for candidate in candidates {
        let fit = evaluate(&model, &anatomy, counts, height_m, candidate);
        if fit.passes() {
            return Ok(fit);
        }
        // A fit that got further ran more checks: fewest failures among those that got
        // furthest, the first candidate on a tie.
        let rank = fit.report.checks.len() * FitCheckId::ALL.len()
            - fit.report.with_outcome(FitOutcome::Fail).len();
        if best.as_ref().is_none_or(|(held, _)| rank > *held) {
            best = Some((rank, fit));
        }
    }
    best.map(|(_, fit)| fit).ok_or(RigError::InvalidFit {
        cause: FitCause::Unmapped,
    })
}

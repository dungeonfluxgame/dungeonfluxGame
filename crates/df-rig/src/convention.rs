//! Bone naming conventions: which node names a rig made one way gives each standard bone, read
//! from the convention table (`assets/battle/models/skeletons.json`), so a new rig source is a
//! data entry, not code. Names match exactly; a bone may list several, the first present wins.
//!
//! A source whose files hold no reference pose and no unit (a BVH has joint offsets only, and
//! its zero pose need not be a standing figure) adds two optional parts: `unit_m`, the metres
//! in one unit of the file's lengths, and `rest`, by node name the node's `translation` (in
//! metres) and `rotation` (x, y, z, w) in its parent's frame in the source's reference pose: a
//! T-pose standing on the ground at the origin, facing +Z. A node or part left out keeps the
//! file's. The retarget reads each bone's turn from where the reference pose points it, so
//! `rest` also gives the source's upright figure the build of the game's rigs: where its own
//! joints stand off their lines (the joints of an upright back not plumb over the hips, a knee
//! behind its hip, a head with no tip to say where it points), `rest` puts them on those lines,
//! and the source's upright pose plays as a game rig's own bind posture instead of a lean.
//! Only the BVH reader ([`crate::RigClip::from_bvh`]) applies them; a GLB carries its
//! own rest pose in metres. The motion sources' conventions are a table of their own in the
//! same format (`assets/battle/models/motion-skeletons.json`), read only when clips are
//! imported.
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::{ConventionCause, RigError};
use crate::math::{Quat, Vec3};
use crate::skeleton::StandardBone;

/// The table: each convention by its name (`mixamo`).
#[derive(Debug, Clone, PartialEq)]
pub struct Conventions {
    conventions: BTreeMap<String, Convention>,
}

/// One convention: the node names of each standard bone, and of each chain end's tip (a node
/// past the end bone, such as `HeadTop_End`, that only says which way the end bone points).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Convention {
    bones: BTreeMap<StandardBone, Vec<String>>,
    tips: BTreeMap<StandardBone, Vec<String>>,
    /// The metres in one unit of a file without a unit; `None` is metres.
    unit_m: Option<f32>,
    /// The reference pose of a source whose files hold none, by node name.
    rest: BTreeMap<String, RestPlace>,
}

/// A node's place in its parent's frame in a convention's reference pose; a part left out
/// keeps the file's.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct RestPlace {
    /// In metres.
    pub(crate) translation: Option<Vec3>,
    pub(crate) rotation: Option<Quat>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TableRecord {
    conventions: BTreeMap<String, ConventionRecord>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConventionRecord {
    /// Where rigs of this convention come from; documentation only.
    #[serde(rename = "source")]
    _source: String,
    bones: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    tips: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    unit_m: Option<f32>,
    #[serde(default)]
    rest: BTreeMap<String, RestRecord>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestRecord {
    #[serde(default)]
    translation: Option<[f32; 3]>,
    #[serde(default)]
    rotation: Option<[f32; 4]>,
}

fn by_bone(
    convention: &str,
    names: BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<StandardBone, Vec<String>>, RigError> {
    names
        .into_iter()
        .map(|(key, names)| {
            let bone =
                StandardBone::from_key(&key).ok_or_else(|| RigError::InvalidConventions {
                    cause: ConventionCause::UnknownBone {
                        convention: convention.to_owned(),
                        bone: key,
                    },
                })?;
            Ok((bone, names))
        })
        .collect()
}

/// `rest` as the places of convention `convention`: every number finite, no rotation of no
/// length.
fn rest_places(
    convention: &str,
    rest: BTreeMap<String, RestRecord>,
) -> Result<BTreeMap<String, RestPlace>, RigError> {
    rest.into_iter()
        .map(|(node, record)| {
            let translation = record.translation.unwrap_or_default();
            let rotation = record.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let is_finite = translation
                .iter()
                .chain(&rotation)
                .all(|value| value.is_finite());
            if !is_finite || rotation.iter().all(|value| *value == 0.0) {
                return Err(RigError::InvalidConventions {
                    cause: ConventionCause::InvalidRest {
                        convention: convention.to_owned(),
                        node,
                    },
                });
            }
            let place = RestPlace {
                translation: record.translation.map(Vec3::from_array),
                rotation: record.rotation.map(Quat::from_array),
            };
            Ok((node, place))
        })
        .collect()
}

impl Conventions {
    /// The table in `json` (the `skeletons.json` format).
    pub fn from_json(json: &[u8]) -> Result<Self, RigError> {
        let record: TableRecord =
            serde_json::from_slice(json).map_err(|error| RigError::InvalidConventions {
                cause: ConventionCause::UnreadableJson {
                    line: error.line(),
                    column: error.column(),
                },
            })?;
        let conventions = record
            .conventions
            .into_iter()
            .map(|(name, convention)| {
                let bones = by_bone(&name, convention.bones)?;
                let tips = by_bone(&name, convention.tips)?;
                let unit_m = convention.unit_m;
                if unit_m.is_some_and(|unit_m| !unit_m.is_finite() || unit_m <= 0.0) {
                    return Err(RigError::InvalidConventions {
                        cause: ConventionCause::InvalidUnit { convention: name },
                    });
                }
                let rest = rest_places(&name, convention.rest)?;
                let convention = Convention {
                    bones,
                    tips,
                    unit_m,
                    rest,
                };
                Ok((name, convention))
            })
            .collect::<Result<_, RigError>>()?;
        Ok(Self { conventions })
    }

    /// The convention named `name`.
    pub fn get(&self, name: &str) -> Result<&Convention, RigError> {
        self.conventions
            .get(name)
            .ok_or_else(|| RigError::UnknownConvention {
                name: name.to_owned(),
            })
    }

    /// Every convention's name.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.conventions.keys().map(String::as_str)
    }
}

impl Convention {
    /// A convention of one file: each bone and tip by the node names a rig fit found for it
    /// (`crate::RigFit::convention`), in metres, with no reference pose of its own.
    pub(crate) fn from_node_names(
        bones: BTreeMap<StandardBone, Vec<String>>,
        tips: BTreeMap<StandardBone, Vec<String>>,
    ) -> Self {
        Self {
            bones,
            tips,
            unit_m: None,
            rest: BTreeMap::new(),
        }
    }

    /// The node names `bone` may have, most preferred first.
    pub fn bone_names(&self, bone: StandardBone) -> &[String] {
        self.bones.get(&bone).map_or(&[], Vec::as_slice)
    }

    /// The node names of the tip past end bone `bone`, most preferred first.
    pub fn tip_names(&self, bone: StandardBone) -> &[String] {
        self.tips.get(&bone).map_or(&[], Vec::as_slice)
    }

    /// The metres in one unit of length of a file of this convention that has no unit of its
    /// own (a BVH); 1 unless the convention says otherwise.
    pub(crate) fn unit_m(&self) -> f32 {
        self.unit_m.unwrap_or(1.0)
    }

    /// The place the convention's reference pose gives the node named `name`, when it gives
    /// one.
    pub(crate) fn rest_place(&self, name: &str) -> Option<RestPlace> {
        self.rest.get(name).copied()
    }
}

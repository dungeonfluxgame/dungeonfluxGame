//! Bone naming conventions: which node names a rig made one way gives each standard bone, read
//! from the convention table (`assets/battle/models/skeletons.json`), so a new rig source is a
//! data entry, not code. Names match exactly; a bone may list several, the first present wins.
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::{ConventionCause, RigError};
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
                Ok((name, Convention { bones, tips }))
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
    /// The node names `bone` may have, most preferred first.
    pub fn bone_names(&self, bone: StandardBone) -> &[String] {
        self.bones.get(&bone).map_or(&[], Vec::as_slice)
    }

    /// The node names of the tip past end bone `bone`, most preferred first.
    pub fn tip_names(&self, bone: StandardBone) -> &[String] {
        self.tips.get(&bone).map_or(&[], Vec::as_slice)
    }
}

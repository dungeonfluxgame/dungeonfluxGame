//! What the host reads from a level's manifest: its splat count and world bounds. The manifests are
//! parsed by the vendored `countersplat-assets`, whose types stay in this module.
use std::fmt;

use countersplat_assets::{lod::LodMeta, sog};
use df_battlefield::wire::LevelFormat;

/// A level's size, from its manifest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelFacts {
    /// Splats of the finest level of detail.
    pub splats: u64,
    /// The world box of the splat centres (single SOG) or of the level-of-detail tree (streamed).
    pub bounds_min_m: [f32; 3],
    pub bounds_max_m: [f32; 3],
}

/// Why a level manifest was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelError {
    /// The manifest does not parse as its format.
    InvalidManifest,
    /// The manifest has no splats or no finite bounds.
    EmptyLevel,
}

impl fmt::Display for LevelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidManifest => "the level manifest is invalid",
            Self::EmptyLevel => "the level has no splats or no bounds",
        })
    }
}

impl std::error::Error for LevelError {}

impl LevelFacts {
    /// Reads `manifest` (the bytes of `format.manifest_file()`); `rotate_z_180` turns splat space
    /// into world space as the page draws it.
    pub fn read(
        format: LevelFormat,
        manifest: &[u8],
        rotate_z_180: bool,
    ) -> Result<Self, LevelError> {
        let (splats, min, max) = match format {
            LevelFormat::SingleSog => {
                let meta =
                    sog::parse_meta_json(manifest).map_err(|_| LevelError::InvalidManifest)?;
                (
                    u64::from(meta.count),
                    meta.means_mins.map(sog::unlog),
                    meta.means_maxs.map(sog::unlog),
                )
            }
            LevelFormat::StreamedSog => {
                let meta = LodMeta::parse(manifest).map_err(|_| LevelError::InvalidManifest)?;
                let splats = meta.counts.first().copied().unwrap_or(0);
                let mut min = [f32::INFINITY; 3];
                let mut max = [f32::NEG_INFINITY; 3];
                for leaf in &meta.leaves {
                    for axis in 0..3 {
                        min[axis] = min[axis].min(leaf.min[axis]);
                        max[axis] = max[axis].max(leaf.max[axis]);
                    }
                }
                (splats, min, max)
            }
        };
        let finite = min.iter().chain(&max).all(|value| value.is_finite());
        if splats == 0 || !finite || (0..3).any(|axis| min[axis] > max[axis]) {
            return Err(LevelError::EmptyLevel);
        }
        let (bounds_min_m, bounds_max_m) = if rotate_z_180 {
            // (x, y, z) -> (-x, -y, z): the minimum of a negated axis is the negated maximum.
            ([-max[0], -max[1], min[2]], [-min[0], -min[1], max[2]])
        } else {
            (min, max)
        };
        Ok(Self {
            splats,
            bounds_min_m,
            bounds_max_m,
        })
    }
}

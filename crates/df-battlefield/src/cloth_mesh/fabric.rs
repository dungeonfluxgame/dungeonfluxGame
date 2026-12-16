//! Garment slots, fabric physics/shading presets, wardrobe specs, and colour conversions.

use super::wardrobe::Cut;

/// Wearable cloth garment types for the Character Creator.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum GarmentKind {
    Cape,
    Scarf,
    Mantle,
    Tabard,
    Sash,
}

impl GarmentKind {
    pub const ALL: [Self; 5] = [
        Self::Cape,
        Self::Scarf,
        Self::Mantle,
        Self::Tabard,
        Self::Sash,
    ];

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Cape => "cape",
            Self::Scarf => "scarf",
            Self::Mantle => "mantle",
            Self::Tabard => "tabard",
            Self::Sash => "sash",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Cape => "Hero Cape",
            Self::Scarf => "Flowing Scarf",
            Self::Mantle => "Shoulder Mantle",
            Self::Tabard => "Battle Tabard",
            Self::Sash => "Waist Sash",
        }
    }

    // Match the ordered contact layer slots in cloth_sim.wgsl.
    pub(super) fn contact_slot(self) -> usize {
        match self {
            Self::Tabard => 0,
            Self::Cape => 1,
            Self::Mantle => 2,
            Self::Sash => 3,
            Self::Scarf => 4,
        }
    }

    /// Physical shell clearance (metres) added on top of body collider capsules so layered
    /// garments (cape -> tabard -> sash -> mantle -> scarf) never interpenetrate or z-fight.
    #[must_use]
    pub fn layer_offset_m(self) -> f32 {
        match self {
            Self::Cape => 0.002,
            Self::Tabard => 0.001,
            Self::Sash => 0.002,
            Self::Mantle => 0.004,
            Self::Scarf => 0.003,
        }
    }

    /// Tiny millimeter render depth bias (metres toward the eye, added to `TOWARD_EYE_M`) for
    /// garment-on-garment ordering while keeping hardware Z-buffer occlusion against arms/weapons
    /// 100% physically accurate.
    #[must_use]
    pub fn depth_bias_m(self) -> f32 {
        match self {
            Self::Cape => 0.000,
            Self::Tabard => 0.001,
            Self::Sash => 0.002,
            Self::Mantle => 0.003,
            Self::Scarf => 0.004,
        }
    }
}

/// Physically-calibrated fabric material presets (both NeDO physics + PBR fabric shading).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FabricPreset {
    Velvet,
    Wool,
    Silk,
    Linen,
    Brocade,
    Leather,
}

impl FabricPreset {
    pub const ALL: [Self; 6] = [
        Self::Velvet,
        Self::Wool,
        Self::Silk,
        Self::Linen,
        Self::Brocade,
        Self::Leather,
    ];

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Velvet => "velvet",
            Self::Wool => "wool",
            Self::Silk => "silk",
            Self::Linen => "linen",
            Self::Brocade => "brocade",
            Self::Leather => "leather",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Velvet => "Royal Velvet",
            Self::Wool => "Adventurer's Wool",
            Self::Silk => "Elven Silk",
            Self::Linen => "Weathered Linen",
            Self::Brocade => "Gilded Brocade",
            Self::Leather => "Supple Leather",
        }
    }

    /// Physical NeDO cloth material constants: `(density, tri_ke, tri_ka, edge_ke, wind_scale)`.
    #[must_use]
    pub fn physics(self) -> FabricPhysics {
        match self {
            Self::Velvet => FabricPhysics {
                density: 0.22,
                tri_ke: 10.0,
                tri_ka: 20.0,
                edge_ke: 1.4e-3,
                wind_scale: 1.25,
            },
            Self::Wool => FabricPhysics {
                density: 0.26,
                tri_ke: 13.0,
                tri_ka: 24.0,
                edge_ke: 2.4e-3,
                wind_scale: 1.05,
            },
            Self::Silk => FabricPhysics {
                density: 0.11,
                tri_ke: 7.5,
                tri_ka: 15.0,
                edge_ke: 5.5e-4,
                wind_scale: 1.75,
            },
            Self::Linen => FabricPhysics {
                density: 0.17,
                tri_ke: 11.0,
                tri_ka: 21.0,
                edge_ke: 1.1e-3,
                wind_scale: 1.45,
            },
            Self::Brocade => FabricPhysics {
                density: 0.25,
                tri_ke: 14.0,
                tri_ka: 25.0,
                edge_ke: 2.1e-3,
                wind_scale: 1.10,
            },
            Self::Leather => FabricPhysics {
                density: 0.38,
                tri_ke: 22.0,
                tri_ka: 38.0,
                edge_ke: 4.8e-3,
                wind_scale: 0.65,
            },
        }
    }

    /// PBR shading parameters for `cloth_render.wgsl`.
    #[must_use]
    pub fn shading(self) -> FabricShading {
        match self {
            Self::Velvet => FabricShading {
                textile: 0,
                roughness: 0.82,
                metallic: 0.0,
                sheen_strength: 0.88,
                weave_freq: 46.0,
                weave_depth: 0.12,
                subsurface: 0.16,
                trim_width: 0.075,
            },
            Self::Wool => FabricShading {
                textile: 1,
                roughness: 0.92,
                metallic: 0.0,
                sheen_strength: 0.52,
                weave_freq: 34.0,
                weave_depth: 0.22,
                subsurface: 0.08,
                trim_width: 0.055,
            },
            Self::Silk => FabricShading {
                textile: 2,
                roughness: 0.37,
                metallic: 0.0,
                sheen_strength: 0.65,
                weave_freq: 72.0,
                weave_depth: 0.06,
                subsurface: 0.36,
                trim_width: 0.06,
            },
            Self::Linen => FabricShading {
                textile: 3,
                roughness: 0.86,
                metallic: 0.0,
                sheen_strength: 0.32,
                weave_freq: 42.0,
                weave_depth: 0.18,
                subsurface: 0.22,
                trim_width: 0.04,
            },
            Self::Brocade => FabricShading {
                textile: 4,
                roughness: 0.71,
                metallic: 0.02,
                sheen_strength: 0.58,
                weave_freq: 54.0,
                weave_depth: 0.20,
                subsurface: 0.05,
                trim_width: 0.11,
            },
            Self::Leather => FabricShading {
                textile: 5,
                roughness: 0.55,
                metallic: 0.0,
                sheen_strength: 0.14,
                weave_freq: 26.0,
                weave_depth: 0.14,
                subsurface: 0.02,
                trim_width: 0.035,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FabricPhysics {
    pub density: f32,
    pub tri_ke: f32,
    pub tri_ka: f32,
    pub edge_ke: f32,
    pub wind_scale: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct FabricShading {
    /// Stable shader branch ID, independent of rust enum order or roughness.
    pub textile: u8,
    pub roughness: f32,
    pub metallic: f32,
    pub sheen_strength: f32,
    pub weave_freq: f32,
    pub weave_depth: f32,
    pub subsurface: f32,
    pub trim_width: f32,
}

/// User configuration for one garment slot in the Character Creator.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GarmentSpec {
    pub kind: GarmentKind,
    pub cut: Cut,
    pub enabled: bool,
    pub fabric: FabricPreset,
    /// Linear RGB primary fabric colour.
    pub colour: [f32; 3],
    /// Linear RGB metallic trim / brocade accent colour.
    pub trim_colour: [f32; 3],
    /// Per-garment texture scale, relief, sheen and trim amount, in slider order.
    pub surface: [f32; 4],
    /// Scale multiplier for garment drape length (`0.6..1.4`).
    pub length_scale: f32,
    /// Scale multiplier for garment width / fullness (`0.7..1.35`).
    pub width_scale: f32,
}

impl GarmentSpec {
    #[must_use]
    pub fn default_wardrobe() -> [Self; 5] {
        [
            Self {
                kind: GarmentKind::Cape,
                cut: Cut::Classic,
                enabled: true,
                fabric: FabricPreset::Velvet,
                colour: srgb_to_linear([0.355, 0.119, 0.16]),
                trim_colour: srgb_to_linear([0.57, 0.415, 0.233]),
                surface: [1.0; 4],
                length_scale: 1.0,
                width_scale: 1.0,
            },
            Self {
                kind: GarmentKind::Scarf,
                cut: Cut::Classic,
                enabled: true,
                fabric: FabricPreset::Wool,
                colour: srgb_to_linear([0.16, 0.235, 0.29]),
                trim_colour: srgb_to_linear([0.53, 0.396, 0.238]),
                surface: [1.0; 4],
                length_scale: 1.0,
                width_scale: 1.0,
            },
            Self {
                kind: GarmentKind::Mantle,
                cut: Cut::Classic,
                enabled: false,
                fabric: FabricPreset::Brocade,
                colour: srgb_to_linear([0.11, 0.30, 0.22]),
                trim_colour: srgb_to_linear([0.88, 0.72, 0.32]),
                surface: [1.0; 4],
                length_scale: 1.0,
                width_scale: 1.0,
            },
            Self {
                kind: GarmentKind::Tabard,
                cut: Cut::Classic,
                enabled: false,
                fabric: FabricPreset::Linen,
                colour: srgb_to_linear([0.78, 0.73, 0.62]),
                trim_colour: srgb_to_linear([0.72, 0.56, 0.24]),
                surface: [1.0; 4],
                length_scale: 1.0,
                width_scale: 1.0,
            },
            Self {
                kind: GarmentKind::Sash,
                cut: Cut::Classic,
                enabled: true,
                fabric: FabricPreset::Silk,
                colour: srgb_to_linear([0.48, 0.315, 0.147]),
                trim_colour: srgb_to_linear([0.64, 0.466, 0.25]),
                surface: [1.0; 4],
                length_scale: 1.0,
                width_scale: 1.0,
            },
        ]
    }
}

/// Converts an sRGB `[0..1]` triplet to linear light RGB.
#[must_use]
pub fn srgb_to_linear(c: [f32; 3]) -> [f32; 3] {
    c.map(|v| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// Converts a `#rrggbb` hex string to linear RGB.
#[must_use]
pub fn hex_to_linear(hex: &str) -> Option<[f32; 3]> {
    let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&s[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&s[4..6], 16).ok()? as f32 / 255.0;
    Some(srgb_to_linear([r, g, b]))
}

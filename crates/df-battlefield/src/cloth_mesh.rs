//! Procedural character cloth garments and fitted outerwear,
//! NeDO rest-geometry / topology / CSR builder, analytical Mixamo bone capsule colliders, and
//! packed WebGPU NeDO weight loader.
//!
//! Compiles on both native (for full unit tests) and `wasm32`.

use std::collections::{BTreeMap, BTreeSet};

use df_rig::StandardBone;

mod pattern;
pub mod props;
pub mod wardrobe;
use pattern::{DressForm, Guide, build_cape, build_mantle, build_sash, build_scarf, build_tabard};
use wardrobe::Cut;

/// Base separation from the moving character surface, in metres.
pub const DEFAULT_CLEARANCE: f32 = 0.012;
/// Initial separation of the scarf and cape, in metres.
pub const DEFAULT_GAP: f32 = 0.018;

/// Header magic for `assets/battle/cloth/nedo-2026-12-08.bin`.
pub const NEDO_WEIGHT_MAGIC: [u8; 4] = *b"NEDO";
/// Expected binary format version.
pub const NEDO_WEIGHT_VERSION: u32 = 2;
/// Expected NeDO hidden width (`width = 96, depth = 1`).
pub const NEDO_WIDTH: u32 = 96;
/// Expected number of `u32` words in the coalesced GPU weight payload.
pub const NEDO_BODY_U32_COUNT: usize = 57_320;
/// Maximum analytical body capsules passed to `cloth_sim.wgsl`.
pub const MAX_BODY_CAPSULES: usize = 20;
/// Maximum simultaneous garment slots in `cloth_render.wgsl`'s uniform table.
pub const MAX_GARMENTS: usize = 8;
/// Ordered contact layers plus the current posed surface appended to the pin data.
pub const CONTACT_WORDS: usize = 5 + pattern::FORM_SIZE;

/// Validated NeDO WebGPU weight payload ready for direct upload into a `STORAGE` buffer.
#[derive(Debug, Clone)]
pub struct NedoWeights {
    pub width: u32,
    pub depth: u32,
    pub initial_scale: f32,
    pub norm_eps: f32,
    /// Raw little-endian byte slice of length `NEDO_BODY_U32_COUNT * 4`.
    pub gpu_bytes: Vec<u8>,
}

impl NedoWeights {
    /// Parses and validates a binary produced by `development/nedo-convert.py`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 32 {
            return Err("NeDO weights truncated before 32-byte header".to_owned());
        }
        if bytes[0..4] != NEDO_WEIGHT_MAGIC {
            return Err("NeDO weights missing NEDO magic header".to_owned());
        }
        let rd_u32 = |off: usize| -> u32 {
            u32::from_le_bytes(bytes[off..off + 4].try_into().expect("4 bytes"))
        };
        let rd_f32 = |off: usize| -> f32 { f32::from_bits(rd_u32(off)) };
        let version = rd_u32(4);
        let width = rd_u32(8);
        let depth = rd_u32(12);
        let initial_scale = rd_f32(16);
        let norm_eps = rd_f32(20);
        let body_u32 = rd_u32(24) as usize;
        if version != NEDO_WEIGHT_VERSION {
            return Err(format!("Unsupported NeDO weight version {version}"));
        }
        if width != NEDO_WIDTH || depth != 1 {
            return Err(format!(
                "Unsupported NeDO architecture width={width} depth={depth}"
            ));
        }
        if body_u32 != NEDO_BODY_U32_COUNT {
            return Err(format!(
                "Unexpected NeDO weight count: got {body_u32}, expected {NEDO_BODY_U32_COUNT}"
            ));
        }
        let expected_len = 32 + body_u32 * 4;
        if bytes.len() != expected_len {
            return Err(format!(
                "NeDO weights byte length mismatch: got {}, expected {expected_len}",
                bytes.len()
            ));
        }
        if !initial_scale.is_finite() || initial_scale <= 0.0 || !norm_eps.is_finite() {
            return Err("NeDO weights contain invalid header floats".to_owned());
        }
        Ok(Self {
            width,
            depth,
            initial_scale,
            norm_eps,
            gpu_bytes: bytes[32..].to_vec(),
        })
    }
}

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
    fn contact_slot(self) -> usize {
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

/// Character anatomical anchors in world space for building and pinning cloth garments.
#[derive(Debug, Clone, Copy)]
pub struct BodyRigFrame {
    form: DressForm,
    pub prop: props::PropContacts,
    pub hips: [f32; 3],
    pub spine: [f32; 3],
    pub chest: [f32; 3],
    pub neck: [f32; 3],
    pub head: [f32; 3],
    pub left_shoulder: [f32; 3],
    pub right_shoulder: [f32; 3],
    pub left_upper_arm: [f32; 3],
    pub left_lower_arm: [f32; 3],
    pub left_hand: [f32; 3],
    pub right_upper_arm: [f32; 3],
    pub right_lower_arm: [f32; 3],
    pub right_hand: [f32; 3],
    pub left_upper_leg: [f32; 3],
    pub left_lower_leg: [f32; 3],
    pub left_foot: [f32; 3],
    pub right_upper_leg: [f32; 3],
    pub right_lower_leg: [f32; 3],
    pub right_foot: [f32; 3],
    pub floor_y: f32,
    pub height_m: f32,
    /// Upper-torso forward & left-to-right axes derived from `LeftUpperArm - RightUpperArm`.
    pub forward: [f32; 3],
    pub right: [f32; 3],
    /// Pelvis forward & left-to-right axes derived from `LeftUpperLeg - RightUpperLeg`.
    pub hip_forward: [f32; 3],
    pub hip_right: [f32; 3],
}

impl BodyRigFrame {
    /// While falling, follow the actual shoulder line and spine, even face down.
    /// The ordinary upright gait retains its yaw-only frame.
    pub fn follow_fall(&mut self) {
        let upright = normalize_or(sub(self.neck, self.hips), [0., 1., 0.]);
        let axes = |span, fallback| {
            let forward = normalize_or(cross(span, upright), fallback);
            let right = normalize_or(cross(upright, forward), self.right);
            (right, normalize_or(cross(right, upright), forward))
        };
        let shoulders = axes(sub(self.left_upper_arm, self.right_upper_arm), self.forward);
        let pelvis = axes(sub(self.left_upper_leg, self.right_upper_leg), shoulders.1);
        (self.right, self.forward) = shoulders;
        (self.hip_right, self.hip_forward) = pelvis;
    }

    fn torso_up(&self) -> [f32; 3] {
        cross(self.forward, self.right)
    }

    /// Carry only the per-actor local contact field. Bone, pin, velocity and
    /// prop transforms continue updating on every rendered frame.
    pub fn reuse_surface(&mut self, old: &Self) {
        self.form = old.form;
    }

    /// Synthetic standing reference frame for unit tests or before a rig finishes loading.
    #[must_use]
    pub fn standing_default(base: [f32; 3], heading: f32, height_m: f32) -> Self {
        let f = [heading.sin(), 0.0, heading.cos()];
        let r = [heading.cos(), 0.0, -heading.sin()];
        let pt = |rx: f32, uy: f32, fz: f32| -> [f32; 3] {
            [
                base[0] + r[0] * rx * height_m + f[0] * fz * height_m,
                base[1] + uy * height_m,
                base[2] + r[2] * rx * height_m + f[2] * fz * height_m,
            ]
        };
        Self {
            form: DressForm::default(),
            prop: props::PropContacts::default(),
            hips: pt(0.0, 0.53, 0.0),
            spine: pt(0.0, 0.62, 0.0),
            chest: pt(0.0, 0.74, 0.0),
            neck: pt(0.0, 0.83, 0.0),
            head: pt(0.0, 0.91, 0.0),
            left_shoulder: pt(0.11, 0.80, 0.0),
            right_shoulder: pt(-0.11, 0.80, 0.0),
            left_upper_arm: pt(0.16, 0.78, 0.0),
            left_lower_arm: pt(0.20, 0.62, 0.02),
            left_hand: pt(0.22, 0.48, 0.05),
            right_upper_arm: pt(-0.16, 0.78, 0.0),
            right_lower_arm: pt(-0.20, 0.62, 0.02),
            right_hand: pt(-0.22, 0.48, 0.05),
            left_upper_leg: pt(0.07, 0.50, 0.0),
            left_lower_leg: pt(0.07, 0.27, 0.0),
            left_foot: pt(0.07, 0.05, 0.03),
            right_upper_leg: pt(-0.07, 0.50, 0.0),
            right_lower_leg: pt(-0.07, 0.27, 0.0),
            right_foot: pt(-0.07, 0.05, 0.03),
            floor_y: base[1],
            height_m,
            forward: f,
            right: r,
            hip_forward: f,
            hip_right: r,
        }
    }

    /// Builds a [`BodyRigFrame`] from posed `StandardBone` world coordinates, falling back to
    /// anatomical proportions for any bone absent on a custom rig.
    #[must_use]
    pub fn from_bones(
        bones: &[Option<[f32; 3]>; df_rig::BONE_COUNT],
        base: [f32; 3],
        heading: f32,
        height_m: f32,
    ) -> Self {
        let fallback = Self::standing_default(base, heading, height_m);
        let b = |bone: StandardBone, def: [f32; 3]| bones[bone.index()].unwrap_or(def);
        let chest = bones[StandardBone::UpperChest.index()]
            .or(bones[StandardBone::Chest.index()])
            .unwrap_or(fallback.chest);
        let left_shoulder = b(StandardBone::LeftShoulder, fallback.left_shoulder);
        let right_shoulder = b(StandardBone::RightShoulder, fallback.right_shoulder);
        let left_upper_arm = b(StandardBone::LeftUpperArm, fallback.left_upper_arm);
        let right_upper_arm = b(StandardBone::RightUpperArm, fallback.right_upper_arm);
        let left_upper_leg = b(StandardBone::LeftUpperLeg, fallback.left_upper_leg);
        let right_upper_leg = b(StandardBone::RightUpperLeg, fallback.right_upper_leg);

        // Use the wide LeftUpperArm -> RightUpperArm span (~34cm, NOT the 7cm inner clavicles)
        // for a rock-solid upper-torso orientation that never whips during combat animations.
        let arm_span = sub(left_upper_arm, right_upper_arm);
        let right_horiz = normalize_or([arm_span[0], 0.0, arm_span[2]], fallback.right);
        let forward_horiz = normalize_or(cross(right_horiz, [0.0, 1.0, 0.0]), fallback.forward);

        // Separate hip orientation from LeftUpperLeg -> RightUpperLeg (~16cm span) so waist
        // sashes and tabards stay glued to the hip belt even when the upper torso twists.
        let leg_span = sub(left_upper_leg, right_upper_leg);
        let hip_right = normalize_or([leg_span[0], 0.0, leg_span[2]], right_horiz);
        let hip_forward = normalize_or(cross(hip_right, [0.0, 1.0, 0.0]), forward_horiz);

        Self {
            form: DressForm::default(),
            prop: props::PropContacts::default(),
            hips: b(StandardBone::Hips, fallback.hips),
            spine: b(StandardBone::Spine, fallback.spine),
            chest,
            neck: b(StandardBone::Neck, fallback.neck),
            head: b(StandardBone::Head, fallback.head),
            left_shoulder,
            right_shoulder,
            left_upper_arm,
            left_lower_arm: b(StandardBone::LeftLowerArm, fallback.left_lower_arm),
            left_hand: b(StandardBone::LeftHand, fallback.left_hand),
            right_upper_arm,
            right_lower_arm: b(StandardBone::RightLowerArm, fallback.right_lower_arm),
            right_hand: b(StandardBone::RightHand, fallback.right_hand),
            left_upper_leg,
            left_lower_leg: b(StandardBone::LeftLowerLeg, fallback.left_lower_leg),
            left_foot: b(StandardBone::LeftFoot, fallback.left_foot),
            right_upper_leg,
            right_lower_leg: b(StandardBone::RightLowerLeg, fallback.right_lower_leg),
            right_foot: b(StandardBone::RightFoot, fallback.right_foot),
            floor_y: base[1],
            height_m,
            forward: forward_horiz,
            right: right_horiz,
            hip_forward,
            hip_right,
        }
    }
}

/// How one pinned vertex follows the character's animated skeleton.
#[derive(Debug, Clone, Copy)]
pub struct PinBinding {
    pub vertex_index: u32,
    pub anchor: PinAnchor,
    /// Offset in `(right, up, forward)` body-basis metres from the anchor bone.
    pub local_offset: [f32; 3],
}

#[derive(Debug, Clone, Copy)]
pub enum PinAnchor {
    Neck,
    Chest,
    LeftShoulder,
    RightShoulder,
    Hips,
    /// Linearly blends between left shoulder (`0.0`), neck (`0.5`), and right shoulder (`1.0`).
    CollarArc(f32),
}

impl PinAnchor {
    #[must_use]
    pub fn evaluate(self, rig: &BodyRigFrame) -> [f32; 3] {
        match self {
            Self::Neck => rig.neck,
            Self::Chest => rig.chest,
            Self::LeftShoulder => rig.left_shoulder,
            Self::RightShoulder => rig.right_shoulder,
            Self::Hips => rig.hips,
            Self::CollarArc(t) => {
                // Quadratic Bezier from shoulder to shoulder through the neck.
                let l = lerp3(rig.left_shoulder, rig.left_upper_arm, 0.55);
                let r = lerp3(rig.right_shoulder, rig.right_upper_arm, 0.55);
                let mid = rig.neck;
                let u = 1.0 - t;
                [
                    u * u * l[0] + 2.0 * u * t * mid[0] + t * t * r[0],
                    u * u * l[1] + 2.0 * u * t * mid[1] + t * t * r[1],
                    u * u * l[2] + 2.0 * u * t * mid[2] + t * t * r[2],
                ]
            }
        }
    }
}

/// Analytical bone capsule collider matching `CapsuleCollider` in `cloth_sim.wgsl`.
#[derive(Debug, Clone, Copy, Default)]
pub struct BodyCapsule {
    pub a_now: [f32; 3],
    pub radius: f32,
    pub b_now: [f32; 3],
    pub active: f32,
    pub a_prev: [f32; 3],
    pub b_prev: [f32; 3],
}

/// Derives analytical body capsules from the character's current and previous posed frames.
#[must_use]
pub fn build_body_colliders(
    now: &BodyRigFrame,
    prev: Option<&BodyRigFrame>,
) -> ([BodyCapsule; MAX_BODY_CAPSULES], u32) {
    let p = prev.unwrap_or(now);
    let h = now.height_m.max(0.5);
    let mut caps = [BodyCapsule::default(); MAX_BODY_CAPSULES];
    let mut count = 0usize;
    let mut push = |a_n: [f32; 3], b_n: [f32; 3], a_p: [f32; 3], b_p: [f32; 3], r_frac: f32| {
        if count < MAX_BODY_CAPSULES {
            caps[count] = BodyCapsule {
                a_now: a_n,
                radius: r_frac * h,
                b_now: b_n,
                active: 1.0,
                a_prev: a_p,
                b_prev: b_p,
            };
            count += 1;
        }
    };

    // Anatomical 18-capsule body collider hull using twin left/right torso capsules (wide
    // side-to-side, tight front-to-back) + hand spheres so arms, hands, chest, and robes
    // cleanly deflect cloth without bloated barrel gaps.
    let head_top_n = add(now.head, [0.0, 0.05 * h, 0.0]);
    let head_top_p = add(p.head, [0.0, 0.05 * h, 0.0]);
    push(now.head, head_top_n, p.head, head_top_p, 0.068);
    push(now.neck, now.head, p.neck, p.head, 0.044);

    // Twin Left & Right Upper Torso (Chest) capsules: +-0.050*h sideways, 0.088*h radius
    // -> spans +-0.138*h width and +-0.088*h front-to-back (matches real character mesh!).
    let chest_off_n = scale3(now.right, 0.050 * h);
    let chest_off_p = scale3(p.right, 0.050 * h);
    let upper_mid_n = lerp3(now.chest, now.neck, 0.45);
    let upper_mid_p = lerp3(p.chest, p.neck, 0.45);
    push(
        add(now.spine, chest_off_n),
        add(upper_mid_n, chest_off_n),
        add(p.spine, chest_off_p),
        add(upper_mid_p, chest_off_p),
        0.088,
    );
    push(
        sub(now.spine, chest_off_n),
        sub(upper_mid_n, chest_off_n),
        sub(p.spine, chest_off_p),
        sub(upper_mid_p, chest_off_p),
        0.088,
    );

    // Twin Left & Right Lower Torso / Hip-Belt capsules: +-0.054*h sideways, 0.095*h radius
    // -> spans +-0.149*h width and +-0.095*h front-to-back.
    let hip_off_n = scale3(now.hip_right, 0.054 * h);
    let hip_off_p = scale3(p.hip_right, 0.054 * h);
    push(
        add(now.hips, hip_off_n),
        add(now.spine, chest_off_n),
        add(p.hips, hip_off_p),
        add(p.spine, chest_off_p),
        0.095,
    );
    push(
        sub(now.hips, hip_off_n),
        sub(now.spine, chest_off_n),
        sub(p.hips, hip_off_p),
        sub(p.spine, chest_off_p),
        0.095,
    );

    // Shoulder bar & Pelvis/Skirt guard bar
    push(
        now.left_upper_arm,
        now.right_upper_arm,
        p.left_upper_arm,
        p.right_upper_arm,
        0.068,
    );
    let skirt_l_n = add(now.left_upper_leg, [0.0, -0.05 * h, 0.0]);
    let skirt_r_n = add(now.right_upper_leg, [0.0, -0.05 * h, 0.0]);
    let skirt_l_p = add(p.left_upper_leg, [0.0, -0.05 * h, 0.0]);
    let skirt_r_p = add(p.right_upper_leg, [0.0, -0.05 * h, 0.0]);
    push(skirt_l_n, skirt_r_n, skirt_l_p, skirt_r_p, 0.092);

    // Arms + Hand spheres (hands push cloth aside instead of poking through scarves/sashes!)
    push(
        now.left_upper_arm,
        now.left_lower_arm,
        p.left_upper_arm,
        p.left_lower_arm,
        0.054,
    );
    push(
        now.left_lower_arm,
        now.left_hand,
        p.left_lower_arm,
        p.left_hand,
        0.046,
    );
    push(
        now.left_hand,
        now.left_hand,
        p.left_hand,
        p.left_hand,
        0.050,
    );
    push(
        now.right_upper_arm,
        now.right_lower_arm,
        p.right_upper_arm,
        p.right_lower_arm,
        0.054,
    );
    push(
        now.right_lower_arm,
        now.right_hand,
        p.right_lower_arm,
        p.right_hand,
        0.046,
    );
    push(
        now.right_hand,
        now.right_hand,
        p.right_hand,
        p.right_hand,
        0.050,
    );

    // Legs (with tunic/boot clearance)
    push(
        now.left_upper_leg,
        now.left_lower_leg,
        p.left_upper_leg,
        p.left_lower_leg,
        0.078,
    );
    push(
        now.left_lower_leg,
        now.left_foot,
        p.left_lower_leg,
        p.left_foot,
        0.062,
    );
    push(
        now.right_upper_leg,
        now.right_lower_leg,
        p.right_upper_leg,
        p.right_lower_leg,
        0.078,
    );
    push(
        now.right_lower_leg,
        now.right_foot,
        p.right_lower_leg,
        p.right_foot,
        0.062,
    );

    (caps, count as u32)
}

/// Batched garments with precomputed NeDO rest geometry and GPU CSR tables.
#[derive(Debug, Clone)]
pub struct ClothSimMesh {
    guides: Vec<Guide>,
    layers: [[f32; 4]; 5],
    /// First cape vertex and count, both zero when the cape is absent.
    pub cape_range: [u32; 2],
    pub vertex_count: u32,
    pub face_count: u32,
    pub hinge_count: u32,
    pub initial_positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub pins: Vec<PinBinding>,
    /// Packed read-only topology buffer (`mesh_topo` in `cloth_sim.wgsl`).
    pub mesh_topo: Vec<u32>,
    /// Packed read-only geometry/material buffer (`mesh_geom` in `cloth_sim.wgsl`).
    pub mesh_geom: Vec<f32>,
    /// Word offsets inside `mesh_topo` and `mesh_geom` passed via `SimParams`.
    pub offsets: ClothBufferOffsets,
    /// Per-garment specs ordered by garment slot index (`0..garment_specs.len()`).
    pub garment_specs: Vec<GarmentSpec>,
}

#[derive(Debug, Clone, Copy)]
pub struct ClothBufferOffsets {
    pub tri_ptr_off: u32,
    pub tri_inc_off: u32,
    pub faces_off: u32,
    pub hinge_ptr_off: u32,
    pub hinge_inc_off: u32,
    pub hinges_off: u32,
    pub nbr_ptr_off: u32,
    pub nbr_ids_off: u32,
    pub pin_meta_off: u32,
    pub face_dm_off: u32,
    pub hinge_weight_off: u32,
    pub uv_mat_off: u32,
    pub garment_phys_off: u32,
}

impl ClothSimMesh {
    /// Builds one batched NeDO cloth mesh combining all enabled garments in `wardrobe`, fitted to
    /// `rig`. Returns `None` if no garments are enabled.
    #[must_use]
    pub fn build(wardrobe: &[GarmentSpec], rig: &BodyRigFrame) -> Option<Self> {
        let mut builder = MeshAssembler::default();
        let mut active_specs = Vec::new();

        for spec in wardrobe.iter().filter(|g| g.enabled) {
            if active_specs.len() >= MAX_GARMENTS {
                break;
            }
            let garment_slot = active_specs.len() as u32;
            active_specs.push(*spec);
            let first = builder.positions.len();
            match spec.kind {
                GarmentKind::Cape => build_cape(&mut builder, rig, *spec, garment_slot),
                GarmentKind::Scarf => build_scarf(&mut builder, rig, *spec, garment_slot),
                GarmentKind::Mantle => build_mantle(&mut builder, rig, *spec, garment_slot),
                GarmentKind::Tabard => build_tabard(&mut builder, rig, *spec, garment_slot),
                GarmentKind::Sash => build_sash(&mut builder, rig, *spec, garment_slot),
            }
            builder.layers[spec.kind.contact_slot()] =
                [first as f32, builder.positions.len() as f32, 0.0, 0.0];
        }

        if builder.positions.is_empty() || builder.faces.is_empty() {
            return None;
        }
        Some(builder.finalize(active_specs))
    }

    /// Exact targets on sewn seams and animated travel guides on free vertices.
    #[must_use]
    pub fn evaluate_pin_targets(
        &self,
        rig: &BodyRigFrame,
        clearance: f32,
        gap: f32,
    ) -> Vec<[f32; 4]> {
        self.guides
            .iter()
            .map(|guide| guide.target(rig, clearance, gap))
            .collect()
    }

    /// Single GPU update for attachment targets and the ordered contact layers.
    #[must_use]
    pub fn simulation_targets(
        &self,
        rig: &BodyRigFrame,
        clearance: f32,
        gap: f32,
    ) -> Vec<[f32; 4]> {
        let mut values = Vec::new();
        self.fill_targets(rig, clearance, gap, &mut values);
        values
    }

    pub fn fill_targets(
        &self,
        rig: &BodyRigFrame,
        clearance: f32,
        gap: f32,
        values: &mut Vec<[f32; 4]>,
    ) {
        values.clear();
        values.reserve(self.guides.len() + CONTACT_WORDS);
        values.extend(self.guides.iter().map(|g| g.target(rig, clearance, gap)));
        values.extend(self.layers);
        rig.append_surface(values);
        debug_assert_eq!(values.len(), self.guides.len() + CONTACT_WORDS);
    }

    /// Packs the per-garment PBR shading uniform (`768` bytes = `8 * 96` bytes) for
    /// `cloth_render.wgsl`.
    #[must_use]
    pub fn pack_material_uniform(&self) -> [u8; MAX_GARMENTS * 96] {
        let mut bytes = [0_u8; MAX_GARMENTS * 96];
        for (slot, spec) in self.garment_specs.iter().enumerate().take(MAX_GARMENTS) {
            let sh = spec.fabric.shading();
            // The panels all use normalized UVs. A nominal panel size keeps
            // yarn spacing close between broad capes and narrow ribbons.
            let (width, length) = match spec.kind {
                GarmentKind::Cape => match spec.cut {
                    Cut::Ranger => (0.57, 0.80),
                    Cut::Oracle => (0.89, 1.20),
                    _ => (0.64, 1.16),
                },
                GarmentKind::Scarf => (0.11, 0.67),
                GarmentKind::Mantle => (0.71, 0.51),
                GarmentKind::Sash => (0.067, 0.5),
                GarmentKind::Tabard => match spec.cut {
                    Cut::Scout => (0.90, 0.59),
                    Cut::Duelist | Cut::Warden => (0.98, 1.0),
                    _ => (0.27, 0.57),
                },
            };
            let sheen = [
                spec.colour[0] * 0.85 + 0.15,
                spec.colour[1] * 0.85 + 0.15,
                spec.colour[2] * 0.85 + 0.15,
            ];
            let vals = [
                spec.colour[0],
                spec.colour[1],
                spec.colour[2],
                sh.roughness,
                sheen[0],
                sheen[1],
                sheen[2],
                sh.sheen_strength,
                spec.trim_colour[0],
                spec.trim_colour[1],
                spec.trim_colour[2],
                sh.trim_width * 0.22,
                sh.metallic,
                sh.weave_freq,
                sh.weave_depth,
                sh.subsurface,
                f32::from(sh.textile),
                width * spec.width_scale,
                length * spec.length_scale,
                if spec.kind == GarmentKind::Tabard && spec.cut == Cut::Warden {
                    1.
                } else {
                    0.
                },
                spec.surface[0],
                spec.surface[1],
                spec.surface[2],
                spec.surface[3],
            ];
            let base = slot * 96;
            for (k, v) in vals.iter().enumerate() {
                bytes[base + k * 4..base + k * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        bytes
    }
}

#[derive(Default)]
struct MeshAssembler {
    layers: [[f32; 4]; 5],
    guides: Vec<Guide>,
    cape_range: [u32; 2],
    positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    garment_ids: Vec<u32>,
    pinned: Vec<bool>,
    pin_weights: Vec<f32>,
    pins: Vec<PinBinding>,
    faces: Vec<[u32; 3]>,
}

impl MeshAssembler {
    fn add_vertex(
        &mut self,
        pos: [f32; 3],
        uv: [f32; 2],
        garment_id: u32,
        pin: Option<(PinAnchor, [f32; 3])>,
        pin_weight: f32,
    ) -> u32 {
        let idx = self.positions.len() as u32;
        self.positions.push(pos);
        self.uvs.push(uv);
        self.garment_ids.push(garment_id);
        self.pin_weights.push(pin_weight);
        if let Some((anchor, local_offset)) = pin {
            self.pinned.push(true);
            self.pins.push(PinBinding {
                vertex_index: idx,
                anchor,
                local_offset,
            });
        } else {
            self.pinned.push(false);
        }
        idx
    }

    fn add_quad(&mut self, v00: u32, v10: u32, v01: u32, v11: u32, flip_diag: bool) {
        if flip_diag {
            self.faces.push([v00, v10, v11]);
            self.faces.push([v00, v11, v01]);
        } else {
            self.faces.push([v00, v10, v01]);
            self.faces.push([v10, v11, v01]);
        }
    }

    fn finalize(self, garment_specs: Vec<GarmentSpec>) -> ClothSimMesh {
        let n = self.positions.len();
        let f_count = self.faces.len();

        // 1. Precompute exact NeDO triangle rest geometry: dm_inverse, area, vertex_area.
        let mut face_dm_area = Vec::with_capacity(f_count * 5);
        let mut vertex_area = vec![0.0_f32; n];
        let mut vert_tris: Vec<Vec<u32>> = vec![Vec::new(); n];
        // Map undirected edge (lo, hi) -> list of (face_idx, opposite_vertex) for bending hinges.
        let mut edge_faces: BTreeMap<(u32, u32), Vec<(u32, u32)>> = BTreeMap::new();
        let mut adj: Vec<BTreeSet<u32>> = (0..n)
            .map(|i| {
                let mut set = BTreeSet::new();
                // NeDO MeshGraph always includes self-loop on every vertex!
                set.insert(i as u32);
                set
            })
            .collect();

        for (f_idx, &[i0, i1, i2]) in self.faces.iter().enumerate() {
            let p0 = self.positions[i0 as usize];
            let p1 = self.positions[i1 as usize];
            let p2 = self.positions[i2 as usize];
            let first = sub(p1, p0);
            let second = sub(p2, p0);
            let cr = cross(first, second);
            let area = (0.5 * length(cr)).max(1e-8);

            // Orthonormal 2D rest triangle frame matching vendor/nedo/nedo/model.py lines 85-87.
            let basis0 = normalize_or(first, [1.0, 0.0, 0.0]);
            let face_n = normalize_or(cr, [0.0, 0.0, 1.0]);
            let basis1 = normalize_or(cross(face_n, basis0), [0.0, 1.0, 0.0]);
            let dm00 = dot(basis0, first);
            let dm01 = dot(basis0, second);
            let dm10 = dot(basis1, first);
            let dm11 = dot(basis1, second);
            let det = (dm00 * dm11 - dm01 * dm10).max(1e-10);
            let inv00 = dm11 / det;
            let inv01 = -dm01 / det;
            let inv10 = -dm10 / det;
            let inv11 = dm00 / det;
            // Store in exact order read by stretching_grad_corner: (dm00, dm10, dm01, dm11, area).
            face_dm_area.extend_from_slice(&[inv00, inv10, inv01, inv11, area]);

            for (corner, &vid) in [i0, i1, i2].iter().enumerate() {
                vertex_area[vid as usize] += area / 3.0;
                vert_tris[vid as usize].push(((f_idx as u32) << 2) | (corner as u32));
            }
            for &(a, b, opp) in &[(i0, i1, i2), (i1, i2, i0), (i2, i0, i1)] {
                let key = if a < b { (a, b) } else { (b, a) };
                edge_faces.entry(key).or_default().push((f_idx as u32, opp));
                adj[a as usize].insert(b);
                adj[b as usize].insert(a);
            }
        }

        // 2. Build dihedral bending hinges [opp0, opp1, shared0, shared1] matching NeDO.
        let mut hinges: Vec<[u32; 4]> = Vec::new();
        let mut hinge_weight: Vec<f32> = Vec::new();
        let mut vert_hinges: Vec<Vec<u32>> = vec![Vec::new(); n];
        for ((e0, e1), owners) in &edge_faces {
            if owners.len() == 2 {
                let h_idx = hinges.len() as u32;
                let opp0 = owners[0].1;
                let opp1 = owners[1].1;
                let hinge = [opp0, opp1, *e0, *e1];
                let rest_len = length(sub(
                    self.positions[*e1 as usize],
                    self.positions[*e0 as usize],
                ));
                let g_id = self.garment_ids[*e0 as usize] as usize;
                let edge_ke = garment_specs
                    .get(g_id)
                    .map_or(1e-3, |s| s.fabric.physics().edge_ke);
                hinges.push(hinge);
                hinge_weight.push(edge_ke * rest_len);
                for (corner, &vid) in hinge.iter().enumerate() {
                    vert_hinges[vid as usize].push((h_idx << 2) | (corner as u32));
                }
            }
        }

        // 3. Pack CSR tables into single read-only `mesh_topo: Vec<u32>`.
        let mut mesh_topo: Vec<u32> = Vec::new();
        let tri_ptr_off = mesh_topo.len() as u32;
        let mut cur = 0u32;
        mesh_topo.push(0);
        for list in &vert_tris {
            cur += list.len() as u32;
            mesh_topo.push(cur);
        }
        let tri_inc_off = mesh_topo.len() as u32;
        for list in &vert_tris {
            mesh_topo.extend_from_slice(list);
        }
        let faces_off = mesh_topo.len() as u32;
        let mut indices = Vec::with_capacity(f_count * 3);
        for &[a, b, c] in &self.faces {
            mesh_topo.extend_from_slice(&[a, b, c]);
            indices.extend_from_slice(&[a, b, c]);
        }
        let hinge_ptr_off = mesh_topo.len() as u32;
        cur = 0;
        mesh_topo.push(0);
        for list in &vert_hinges {
            cur += list.len() as u32;
            mesh_topo.push(cur);
        }
        let hinge_inc_off = mesh_topo.len() as u32;
        for list in &vert_hinges {
            mesh_topo.extend_from_slice(list);
        }
        let hinges_off = mesh_topo.len() as u32;
        for h in &hinges {
            mesh_topo.extend_from_slice(h);
        }
        let nbr_ptr_off = mesh_topo.len() as u32;
        cur = 0;
        mesh_topo.push(0);
        for set in &adj {
            cur += set.len() as u32;
            mesh_topo.push(cur);
        }
        let nbr_ids_off = mesh_topo.len() as u32;
        for set in &adj {
            for &nbr in set {
                mesh_topo.push(nbr);
            }
        }
        let pin_meta_off = mesh_topo.len() as u32;
        for i in 0..n {
            let bit = u32::from(self.pinned[i]);
            mesh_topo.push(bit | self.guides[i].face_bits() | (self.garment_ids[i] << 8));
        }

        // 4. Pack read-only `mesh_geom: Vec<f32>`.
        let mut mesh_geom: Vec<f32> = Vec::new();
        // Vertex masses at offset 0..n
        for (i, area) in vertex_area.iter().enumerate() {
            let g_id = self.garment_ids[i] as usize;
            let density = garment_specs
                .get(g_id)
                .map_or(0.2, |s| s.fabric.physics().density);
            mesh_geom.push((area * density).max(1e-5));
        }
        let face_dm_off = mesh_geom.len() as u32;
        mesh_geom.extend_from_slice(&face_dm_area);
        let hinge_weight_off = mesh_geom.len() as u32;
        mesh_geom.extend_from_slice(&hinge_weight);
        let uv_mat_off = mesh_geom.len() as u32;
        for i in 0..n {
            mesh_geom.extend_from_slice(&[
                self.uvs[i][0],
                self.uvs[i][1],
                self.garment_ids[i] as f32,
                self.pin_weights[i],
            ]);
        }
        let garment_phys_off = mesh_geom.len() as u32;
        for spec in &garment_specs {
            let p = spec.fabric.physics();
            let bulk = p.tri_ka + p.tri_ke;
            // Exact NeDO C^1 extension slope at det = 1e-20
            // (vendor/nedo/nedo/energy/physical.py:39).
            let slope = (bulk * (1e-10 - 1.0) - p.tri_ke) / 2e-10;
            mesh_geom.extend_from_slice(&[
                p.tri_ke,
                bulk,
                slope,
                0.55,                       // bend_scale (supple thin fabric folds)
                spec.kind.layer_offset_m(), // physical shell offset above body colliders
                p.wind_scale,
                spec.kind.depth_bias_m(), // deterministic render depth layering bias
                0.0,
            ]);
        }

        ClothSimMesh {
            vertex_count: n as u32,
            face_count: f_count as u32,
            hinge_count: hinges.len() as u32,
            guides: self.guides,
            layers: self.layers,
            cape_range: self.cape_range,
            initial_positions: self.positions,
            indices,
            pins: self.pins,
            mesh_topo,
            mesh_geom,
            offsets: ClothBufferOffsets {
                tri_ptr_off,
                tri_inc_off,
                faces_off,
                hinge_ptr_off,
                hinge_inc_off,
                hinges_off,
                nbr_ptr_off,
                nbr_ids_off,
                pin_meta_off,
                face_dm_off,
                hinge_weight_off,
                uv_mat_off,
                garment_phys_off,
            },
            garment_specs,
        }
    }
}

// --- Vector math helpers ---

fn body_offset(origin: [f32; 3], rig: &BodyRigFrame, off: [f32; 3]) -> [f32; 3] {
    let up = rig.torso_up();
    std::array::from_fn(|i| {
        origin[i] + rig.right[i] * off[0] + up[i] * off[1] + rig.forward[i] * off[2]
    })
}

fn hip_offset(origin: [f32; 3], rig: &BodyRigFrame, off: [f32; 3]) -> [f32; 3] {
    let up = cross(rig.hip_forward, rig.hip_right);
    std::array::from_fn(|i| {
        origin[i] + rig.hip_right[i] * off[0] + up[i] * off[1] + rig.hip_forward[i] * off[2]
    })
}

fn scale3(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(v: [f32; 3]) -> f32 {
    dot(v, v).sqrt()
}

fn normalize_or(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let l = length(v);
    if l > 1e-6 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        fallback
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warden_border_is_bound_to_the_cut_and_keeps_the_selected_trim() {
        let rig = BodyRigFrame::standing_default([0.; 3], 0., 1.75);
        let mut wardrobe = wardrobe::Wardrobe::default();
        for item in &mut wardrobe.worn {
            item.enabled = false;
        }
        for cut in [Cut::Scout, Cut::Warden, Cut::Duelist, Cut::Classic] {
            wardrobe.equip(3, Some(cut));
            wardrobe.worn[3].surface[3] = 0.38;
            let mesh = ClothSimMesh::build(&wardrobe.worn, &rig).unwrap();
            let bytes = mesh.pack_material_uniform();
            let read = |i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
            assert_eq!(read(76), if cut == Cut::Warden { 1. } else { 0. });
            assert_eq!(read(92), 0.38);
        }
    }

    #[test]
    fn material_slots_keep_textile_ids_and_surface_controls_independent() {
        let rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        let mut mesh = ClothSimMesh::build(&GarmentSpec::default_wardrobe(), &rig).expect("mesh");
        let defaults = mesh.pack_material_uniform();
        let sliders = [0.55, 1.75, 0.15, 0.0];
        for (id, preset) in FabricPreset::ALL.into_iter().enumerate() {
            mesh.garment_specs[1].fabric = preset;
            mesh.garment_specs[1].surface = sliders;
            let bytes = mesh.pack_material_uniform();
            let read = |offset| {
                f32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("uniform word"))
            };
            assert_eq!(&defaults[..96], &bytes[..96]);
            assert_eq!(&defaults[192..], &bytes[192..]);
            assert_eq!(read(96 + 64), id as f32);
            for (i, expected) in sliders.into_iter().enumerate() {
                assert_eq!(read(96 + 80 + 4 * i), expected);
            }
        }
    }

    #[test]
    fn exported_nedo_weights_binary_parses_cleanly() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/battle/cloth/nedo-2026-12-08.bin"
        );
        let bytes = std::fs::read(path).expect("nedo-2026-12-08.bin exists");
        let weights = NedoWeights::from_bytes(&bytes).expect("valid NeDO binary");
        assert_eq!(weights.width, 96);
        assert_eq!(weights.depth, 1);
        assert_eq!(weights.gpu_bytes.len(), NEDO_BODY_U32_COUNT * 4);
    }

    #[test]
    fn all_five_garments_build_valid_nedo_rest_geometry_and_csr_graphs() {
        let rig = BodyRigFrame::standing_default([0.0, 0.0, 0.0], 0.0, 1.75);
        let mut wardrobe = GarmentSpec::default_wardrobe();
        for g in &mut wardrobe {
            g.enabled = true;
        }
        let mesh = ClothSimMesh::build(&wardrobe, &rig).expect("mesh built");
        assert!(mesh.vertex_count > 1600 && mesh.vertex_count < 2500);
        assert!(mesh.face_count > 1000);
        assert!(mesh.hinge_count > 1000);
        assert!(!mesh.pins.is_empty());
        assert!(mesh.mesh_geom.iter().all(|v| v.is_finite()));
        // Every vertex has at least 1 neighbor (its own self-loop).
        let n = mesh.vertex_count as usize;
        let ptr_off = mesh.offsets.nbr_ptr_off as usize;
        for i in 0..n {
            let start = mesh.mesh_topo[ptr_off + i];
            let end = mesh.mesh_topo[ptr_off + i + 1];
            assert!(end > start, "vertex {i} missing self-loop neighbor");
        }
        // Pin evaluation returns finite world coordinates.
        let pins = mesh.evaluate_pin_targets(&rig, DEFAULT_CLEARANCE, DEFAULT_GAP);
        assert_eq!(pins.len(), n);
        assert!(pins.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn body_colliders_build_non_empty_valid_capsules() {
        let rig = BodyRigFrame::standing_default([1.0, 0.2, 2.0], 0.5, 1.8);
        let (caps, count) = build_body_colliders(&rig, None);
        assert!(count >= 12 && (count as usize) <= MAX_BODY_CAPSULES);
        for c in &caps[..count as usize] {
            assert!(c.radius > 0.02 && c.radius < 0.5);
            assert!(c.active > 0.5);
        }
    }
}

//! The lasting looks on figures, kept free of the GPU so they are tested natively: one look per
//! condition or status the host lists on a combatant (bleeding drips, poison's miasma, flames,
//! frost, stunned stars, charmed hearts, chains, a concentration's rune ring, a blessing's halo,
//! a hunter's mark, ...), drawn as effect pieces round the figure (`vfx_shapes`, their motion in
//! `vfx.wgsl`), and what the look does to the figure's picture (a sickly tint, stone grey, an
//! invisible shimmer, a frightened tremble). The look's colour is its family's, from the effect
//! library's `conditions` table; this table only says its shape. Also the figures' dressing:
//! the soft contact shadow under every figure.
use serde::Deserialize;

use crate::sprites::FEET_LIFT_M;
use crate::vfx_shapes::{Mask, Paint, VfxVertex, billboard, ring, upright};

/// A look a modelled figure wears on its body, drawn by the model shader (`model.wgsl`) in body
/// space in its condition's family colour. Closed: the shader has a pattern for each. Which
/// condition wears which is data, the effect library's `body_looks` table, so a new condition
/// with one of these looks is a data edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyLook {
    /// Drops and streaks running down.
    Blood,
    /// Sickly veins that pulse.
    Veins,
    /// Glowing embers rising off it.
    Embers,
    /// Frost crusting its upper faces and edges.
    Frost,
    /// A wavering shimmer at its edges.
    Shimmer,
}

impl BodyLook {
    pub const ALL: [Self; 5] = [
        Self::Blood,
        Self::Veins,
        Self::Embers,
        Self::Frost,
        Self::Shimmer,
    ];
    /// How many there are: the model shader's `body` slots, in `ALL`'s order.
    pub const COUNT: usize = Self::ALL.len();

    /// Its slot in the model shader's `body` array.
    pub fn index(self) -> usize {
        self as usize
    }
}

/// The model shader's `body` slots for a figure with `conditions`: each look the `looks` table
/// gives one of them, in the colour `colour_of` gives that condition, at full strength; unused
/// slots are zero.
pub fn body_slots(
    conditions: &[String],
    looks: &std::collections::BTreeMap<String, BodyLook>,
    colour_of: impl Fn(&str) -> [f32; 3],
) -> [[f32; 4]; BodyLook::COUNT] {
    let mut slots = [[0.0; 4]; BodyLook::COUNT];
    for condition in conditions {
        if let Some(look) = looks.get(condition) {
            let [red, green, blue] = colour_of(condition);
            slots[look.index()] = [red, green, blue, 1.0];
        }
    }
    slots
}

/// A look on a figure. Closed: `vfx.wgsl` has the shapes each one draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Bleeding,
    Poisoned,
    Burning,
    Raging,
    Frozen,
    Stunned,
    Paralyzed,
    Frightened,
    Charmed,
    Blinded,
    Deafened,
    Restrained,
    Invisible,
    Hidden,
    Petrified,
    Incapacitated,
    Asleep,
    Exhausted,
    Concentrating,
    Blessed,
    Inspired,
    Hasted,
    Dodging,
    Marked,
    Cursed,
    Warded,
    Slowed,
    /// Down at 0 hit points: a weak heartbeat.
    Dying,
}

impl Status {
    /// The look of the rules' condition or status `key` (`poisoned`, `hunters_mark`, ...);
    /// `None` for one with no look (prone and dead show in the figure's pose).
    pub fn of_condition(key: &str) -> Option<Self> {
        Some(match key {
            "bleeding" | "hemorrhaging" | "bloodied" => Self::Bleeding,
            "poisoned" | "stinking_cloud" => Self::Poisoned,
            "raging" => Self::Raging,
            "burning" | "on_fire" | "heated" | "fire_shield" | "flame_blade" | "holy_nimbus" => {
                Self::Burning
            }
            "frozen" | "chilled" => Self::Frozen,
            "stunned" => Self::Stunned,
            "paralyzed" => Self::Paralyzed,
            "frightened" => Self::Frightened,
            "charmed" => Self::Charmed,
            "blinded" => Self::Blinded,
            "deafened" => Self::Deafened,
            "restrained" | "grappled" => Self::Restrained,
            "invisible" | "gaseous_form" => Self::Invisible,
            "hidden" | "hide" | "merge_with_shadows" => Self::Hidden,
            "petrified" => Self::Petrified,
            "incapacitated" => Self::Incapacitated,
            "unconscious" | "knocked_out" => Self::Asleep,
            "exhaustion" => Self::Exhausted,
            "concentrating" => Self::Concentrating,
            "blessed" | "aided" | "beacon_of_hope" | "aura_of_life" => Self::Blessed,
            "bardic_inspiration" | "heroism" | "hero" | "t_hero" | "inspired" | "helped" => {
                Self::Inspired
            }
            "hasted" | "longstrider" | "flying" | "levitating" => Self::Hasted,
            "dodging" | "blurred" | "mirror_image" => Self::Dodging,
            "hunters_mark" | "guided" | "studied" | "vexed" | "stunning_mark" | "starry_wisp"
            | "foe" => Self::Marked,
            "hex" | "bane" | "bestow_curse" | "mocked" | "sapped" | "staggered" | "hamstrung"
            | "sundered" => Self::Cursed,
            "shield"
            | "shielded"
            | "shield_of_faith"
            | "mage_armor"
            | "sanctuary"
            | "death_ward"
            | "warding_bond"
            | "g_warded"
            | "stoneskin"
            | "barkskin"
            | "protection_from_energy"
            | "protection_from_poison"
            | "protection_from_evil_and_good"
            | "resisting"
            | "holy_aura"
            | "mind_blank"
            | "freedom_of_movement"
            | "superior_defense" => Self::Warded,
            "slowed" | "time_slowed" => Self::Slowed,
            _ => return None,
        })
    }

    /// The pieces it draws round its figure.
    fn layers(self) -> &'static [Layer] {
        use Mask::{
            Blood, Chains, Drips, Flames, Frost, Halo, Heartbeat, Hearts, Hush, Motes, Runes,
            Sigil, Stars, Streaks, Swirl, Veil, Ward, Wisps,
        };
        use Spot::{Body, Chest, Eyes, Floor, Head, Waist};
        let layers: &'static [Layer] = match self {
            Self::Bleeding => &const { [layer(Blood, Body, 0.6, 0.9)] },
            Self::Poisoned => &const { [layer(Wisps, Body, 0.85, 0.8)] },
            Self::Burning => &const { [layer(Flames, Body, 0.75, 1.0)] },
            Self::Raging => &const { [layer(Flames, Body, 0.72, 0.29)] },
            Self::Frozen => &const { [layer(Frost, Body, 0.8, 0.9)] },
            Self::Stunned => &const { [layer(Stars, Head, 0.42, 1.0)] },
            Self::Paralyzed => {
                &const {
                    [
                        layer(Stars, Head, 0.42, 0.9),
                        layer(Chains, Floor, 1.0, 0.6),
                    ]
                }
            }
            Self::Frightened => &const { [layer(Wisps, Body, 0.95, 0.7)] },
            Self::Charmed => &const { [layer(Hearts, Head, 0.45, 1.0)] },
            Self::Blinded => &const { [layer(Veil, Eyes, 0.34, 1.0)] },
            Self::Deafened => &const { [layer(Hush, Eyes, 0.3, 0.9)] },
            Self::Restrained => &const { [layer(Chains, Floor, 1.05, 1.0)] },
            Self::Invisible => &const { [] },
            Self::Hidden => &const { [layer(Wisps, Body, 0.8, 0.45)] },
            Self::Petrified => &const { [] },
            Self::Incapacitated => &const { [layer(Swirl, Head, 0.36, 0.9)] },
            Self::Asleep => &const { [layer(Swirl, Head, 0.3, 0.7)] },
            Self::Exhausted => &const { [layer(Drips, Head, 0.5, 0.7)] },
            Self::Concentrating => &const { [layer(Runes, Waist, 0.95, 0.85)] },
            Self::Blessed => &const { [layer(Halo, Head, 0.32, 1.0)] },
            Self::Inspired => &const { [layer(Motes, Body, 0.6, 0.75)] },
            Self::Hasted => &const { [layer(Streaks, Body, 0.8, 0.8)] },
            Self::Dodging => &const { [layer(Streaks, Body, 0.7, 0.45)] },
            Self::Marked => &const { [layer(Sigil, Head, 0.3, 1.0)] },
            Self::Cursed => {
                &const { [layer(Sigil, Head, 0.3, 0.9), layer(Wisps, Body, 0.7, 0.35)] }
            }
            Self::Warded => &const { [layer(Ward, Chest, 0.62, 0.55)] },
            Self::Slowed => &const { [layer(Runes, Floor, 0.9, 0.5)] },
            Self::Dying => &const { [layer(Heartbeat, Chest, 0.42, 1.0)] },
        };
        layers
    }

    /// What it does to its figure's picture.
    pub fn picture(self) -> PictureLook {
        let mut look = PictureLook::PLAIN;
        match self {
            Self::Poisoned => look.tint = [0.82, 1.02, 0.7],
            Self::Frozen => {
                look.tint = [0.8, 0.95, 1.25];
                look.grey = 0.35;
            }
            Self::Paralyzed => look.grey = 0.25,
            Self::Frightened => look.tremble = 1.0,
            Self::Invisible => {
                look.fade = 0.3;
                look.shimmer = 1.0;
            }
            Self::Hidden => {
                look.fade = 0.6;
                look.tint = [0.7, 0.7, 0.8];
            }
            Self::Petrified => {
                look.grey = 1.0;
                look.tint = [0.9, 0.88, 0.85];
            }
            Self::Exhausted => look.tint = [0.9, 0.9, 0.95],
            Self::Hasted => look.shimmer = 0.15,
            Self::Dodging => look.shimmer = 0.3,
            Self::Slowed => look.tint = [0.88, 0.9, 1.08],
            _ => {}
        }
        look
    }
}

/// What a figure's looks do to its picture, combined.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureLook {
    /// Multiplies its colour.
    pub tint: [f32; 3],
    /// How much of it shows (1 all of it; less is dithered away).
    pub fade: f32,
    /// How strongly it wavers like heat haze, 0 to 1.
    pub shimmer: f32,
    /// How much of its colour turns to grey, 0 to 1.
    pub grey: f32,
    /// How much it trembles, 0 to 1.
    pub tremble: f32,
}

impl PictureLook {
    pub const PLAIN: Self = Self {
        tint: [1.0; 3],
        fade: 1.0,
        shimmer: 0.0,
        grey: 0.0,
        tremble: 0.0,
    };

    /// This look and `other` together.
    pub fn with(self, other: Self) -> Self {
        Self {
            tint: std::array::from_fn(|channel| self.tint[channel] * other.tint[channel]),
            fade: self.fade.min(other.fade),
            shimmer: self.shimmer.max(other.shimmer),
            grey: self.grey.max(other.grey),
            tremble: self.tremble.max(other.tremble),
        }
    }
}

/// Where on its figure a piece sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    /// Standing over the whole figure, turned to the camera.
    Body,
    /// Over the head, facing the camera.
    Head,
    /// At the eyes, facing the camera.
    Eyes,
    /// At the chest, facing the camera.
    Chest,
    /// Level round the waist.
    Waist,
    /// Level on the floor round the base.
    Floor,
}

/// One piece of a look: its shape, where it sits, its size (a share of the figure's height for
/// pieces on the figure, of its base's radius on the floor and the waist) and its strength.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layer {
    mask: Mask,
    spot: Spot,
    size: f32,
    strength: f32,
}

const fn layer(mask: Mask, spot: Spot, size: f32, strength: f32) -> Layer {
    Layer {
        mask,
        spot,
        size,
        strength,
    }
}

/// A figure as its looks see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bearer {
    /// The middle of its base on the floor.
    pub base: [f32; 3],
    pub height_m: f32,
    /// Its base's radius.
    pub radius_m: f32,
    /// Whether it stands (a lying figure's head is near the floor).
    pub standing: bool,
}

/// A piece over the head is centred this share of its size over its figure's top (kept low over
/// the crown so steep camera tilts never project overhead markers onto a figure standing behind).
const HEAD_LIFT_SHARE: f32 = 0.20;
/// Half-size scale of an overhead status billboard relative to `layer.size * height_m`.
const HEAD_SIZE_SCALE: f32 = 0.32;
/// A lying figure's looks sit this low, as a share of its height.
const LYING_SHARE: f32 = 0.28;
/// Floor pieces lie this far above the floor (over the base).
const FLOOR_LIFT_M: f32 = 0.08;
/// The contact shadow's radius as a share of its figure's, and its strength: the shader's pool
/// is 0.6 dark in the middle, so at most about 0.35.
const SHADOW_SHARE: f32 = 0.6;
const SHADOW_STRENGTH: f32 = 0.58;
/// Each further look on one figure turns its pieces' noise this much.
const SEED_STEP: f32 = 0.37;

/// The pieces of `status` round `bearer`, in `family`, appended to `out`; `index` counts the
/// looks already on it, so two do not move as one.
pub fn add_status(
    out: &mut Vec<VfxVertex>,
    status: Status,
    family: u32,
    bearer: &Bearer,
    index: usize,
) {
    let [x, y, z] = bearer.base;
    let tall = if bearer.standing {
        bearer.height_m
    } else {
        bearer.height_m * LYING_SHARE
    };
    for (number, layer) in status.layers().iter().enumerate() {
        let paint = Paint {
            family,
            mask: layer.mask,
            life: 0.5,
            seed: (index + number) as f32 * SEED_STEP,
            strength: layer.strength,
        };
        let size = layer.size * bearer.height_m;
        match layer.spot {
            // Rage is a persistent aura. Start above the boot and keep
            // its top below the face, even when the bearer goes prone.
            Spot::Body if status == Status::Raging => upright(
                out,
                [x, y + tall * 0.105, z],
                size * 0.5,
                tall * 0.72,
                &paint,
            ),
            Spot::Body => upright(out, [x, y, z], size * 0.5, tall * 1.05, &paint),
            Spot::Head => billboard(
                out,
                [x, y + tall + size * HEAD_LIFT_SHARE, z],
                size * HEAD_SIZE_SCALE,
                &paint,
            ),
            Spot::Eyes => billboard(out, [x, y + tall * 0.88, z], size * 0.5, &paint),
            Spot::Chest => billboard(out, [x, y + tall * 0.6, z], size * 0.5, &paint),
            Spot::Waist => ring(
                out,
                [x, y + tall * 0.45, z],
                bearer.radius_m * layer.size,
                &paint,
            ),
            Spot::Floor => ring(
                out,
                [x, y + FLOOR_LIFT_M, z],
                bearer.radius_m * layer.size * (1.0 + number as f32 * 0.08),
                &paint,
            ),
        }
    }
}

/// Discrete cinders need a stable path through the volume. Sampling sparse
/// pinpoints in the gas march causes them to split as the camera turns.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn add_embers(
    out: &mut Vec<VfxVertex>,
    family: u32,
    bearer: &Bearer,
    id: &str,
    now_ms: f64,
) {
    use std::f32::consts::TAU;
    let [x, y, z] = bearer.base;
    let scale = bearer.height_m;
    let rise = if bearer.standing {
        scale
    } else {
        scale * LYING_SHARE
    };
    let key = id
        .bytes()
        .fold(0_u32, |a, b| a.wrapping_mul(31).wrapping_add(u32::from(b)));
    let start = (key % 997) as f32 / 997.;
    for i in 0..15 {
        let seed = (start + i as f32 * 0.618_034).fract();
        let period = 840. + f64::from(seed) * 790.;
        let age = (now_ms / period + f64::from((seed * 7.3).fract())).rem_euclid(1.) as f32;
        let path = |t: f32| {
            let angle = seed * TAU + 0.39 * (t * 6. + seed * 37.).sin();
            let r = scale * (0.19 + 0.12 * (seed * 11.).fract() + 0.044 * t);
            [
                x + angle.cos() * r,
                y + rise * (0.13 + t * (0.42 + 0.37 * seed)),
                z + angle.sin() * r,
            ]
        };
        crate::vfx_shapes::beam(
            out,
            path((age - 0.039).max(0.)),
            path(age),
            scale * (0.004 + 0.003 * seed),
            &Paint {
                family,
                mask: Mask::Cinder,
                life: age,
                seed,
                strength: (age * 8.).min(1.) * (1. - age * age) * 0.84,
            },
        );
    }
}

/// How far over its figure's top (metres) the looks of `conditions` (condition keys, as the host
/// lists them) reach on a figure `height_m` tall: stunned stars, a blessing's halo or a hunter's
/// mark over the head, which the name plate keeps clear of; 0 without a look over the head.
pub fn reach_over_head_m(conditions: &[String], height_m: f32) -> f32 {
    conditions
        .iter()
        .filter_map(|condition| Status::of_condition(condition))
        .flat_map(|status| status.layers())
        .filter(|layer| layer.spot == Spot::Head)
        .map(|layer| layer.size * height_m * (HEAD_LIFT_SHARE + HEAD_SIZE_SCALE))
        .fold(0.0, f32::max)
}

/// The contact shadow under `bearer`: a soft dark pool on the floor at its feet' lift, darkest
/// in the middle and fading to nothing at its edge, so no ring or disc shows.
pub fn add_shadow(out: &mut Vec<VfxVertex>, family: u32, bearer: &Bearer) {
    let [x, y, z] = bearer.base;
    let paint = Paint {
        family,
        mask: Mask::Shadow,
        life: 0.5,
        seed: 0.0,
        strength: SHADOW_STRENGTH,
    };
    ring(
        out,
        [x, y + FEET_LIFT_M, z],
        bearer.radius_m * SHADOW_SHARE,
        &paint,
    );
}

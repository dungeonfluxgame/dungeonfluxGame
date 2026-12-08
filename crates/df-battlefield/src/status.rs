//! The lasting looks on figures, kept free of the GPU so they are tested natively: one look per
//! condition or status the host lists on a combatant (bleeding drips, poison's miasma, flames,
//! frost, stunned stars, charmed hearts, chains, a concentration's rune ring, a blessing's halo,
//! a hunter's mark, ...), drawn as effect pieces round the figure (`vfx_shapes`, their motion in
//! `vfx.wgsl`), and what the look does to the figure's picture (a sickly tint, stone grey, an
//! invisible shimmer, a frightened tremble). The look's colour is its family's, from the effect
//! library's `conditions` table; this table only says its shape. Also the figures' dressing:
//! the contact shadow under every figure and the active combatant's beacon.
use crate::vfx_shapes::{Mask, Paint, VfxVertex, billboard, ring, upright};

/// A look on a figure. Closed: `vfx.wgsl` has the shapes each one draws.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Status {
    Bleeding,
    Poisoned,
    Burning,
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
            "bleeding" | "hemorrhaging" => Self::Bleeding,
            "poisoned" | "stinking_cloud" => Self::Poisoned,
            "burning" | "on_fire" | "heated" | "raging" | "fire_shield" | "flame_blade"
            | "holy_nimbus" => Self::Burning,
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
            "bardic_inspiration" | "heroism" | "hero" | "t_hero" | "inspired" => Self::Inspired,
            "hasted" | "longstrider" | "flying" | "levitating" => Self::Hasted,
            "dodging" | "blurred" | "mirror_image" => Self::Dodging,
            "hunters_mark" | "guided" | "helped" | "studied" | "vexed" | "stunning_mark"
            | "starry_wisp" | "foe" => Self::Marked,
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
        use Mask::*;
        use Spot::*;
        let layers: &'static [Layer] = match self {
            Self::Bleeding => {
                &const { [layer(Drips, Body, 0.75, 0.9), layer(Pulse, Floor, 1.0, 0.8)] }
            }
            Self::Poisoned => &const { [layer(Wisps, Body, 0.85, 0.8)] },
            Self::Burning => &const { [layer(Flames, Body, 0.75, 1.0)] },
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
#[derive(Clone, Copy, Debug, PartialEq)]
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
#[derive(Clone, Copy, Debug, PartialEq)]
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bearer {
    /// The middle of its base on the floor.
    pub base: [f32; 3],
    pub height_m: f32,
    /// Its base's radius.
    pub radius_m: f32,
    /// Whether it stands (a lying figure's head is near the floor).
    pub standing: bool,
}

/// A lying figure's looks sit this low, as a share of its height.
const LYING_SHARE: f32 = 0.28;
/// Floor pieces lie this far above the floor (over the base).
const FLOOR_LIFT_M: f32 = 0.08;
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
            Spot::Body => upright(out, [x, y, z], size * 0.5, tall * 1.05, &paint),
            Spot::Head => billboard(out, [x, y + tall + size * 0.45, z], size * 0.5, &paint),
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

/// The contact shadow under `bearer`: a soft dark pool a little wider than its base.
pub fn add_shadow(out: &mut Vec<VfxVertex>, family: u32, bearer: &Bearer) {
    let [x, y, z] = bearer.base;
    let paint = Paint {
        family,
        mask: Mask::Shadow,
        life: 0.5,
        seed: 0.0,
        strength: 1.0,
    };
    ring(out, [x, y + 0.015, z], bearer.radius_m * 1.45, &paint);
}

/// The active combatant's beacon round `bearer`, in its side's `family`: a lit ring on the floor
/// beating gently and soft light rising from it, so whose turn it is reads across a room.
pub fn add_beacon(out: &mut Vec<VfxVertex>, family: u32, bearer: &Bearer) {
    let [x, y, z] = bearer.base;
    let paint = |mask: Mask, strength: f32| Paint {
        family,
        mask,
        life: 0.5,
        seed: 0.0,
        strength,
    };
    ring(
        out,
        [x, y + FLOOR_LIFT_M + 0.005, z],
        bearer.radius_m * 1.32,
        &paint(Mask::Beacon, 1.0),
    );
    upright(
        out,
        [x, y + 0.02, z],
        bearer.radius_m * 1.15,
        bearer.height_m * 0.9,
        &paint(Mask::Uplight, 0.55),
    );
}

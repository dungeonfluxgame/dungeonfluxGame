//! The figures' art: each combatant is a picture standing on its base, turned to the camera,
//! found by id through the effect library's manifest (`sprites` in `assets/battle/vfx/
//! manifest.json`): by the combatant's id, else its creature kind, else a silhouette for its size.
//! The picture faces the way its figure faces (flipped toward its target), bobs while it stands,
//! lies down when the creature does and flashes when it is hit. Kept free of the GPU, so the
//! shapes are tested natively; the base, its side's ring and the active highlight stay `figures`'.
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::figures::{Pose, height_m};
use crate::status::PictureLook;
use crate::wire::{CreatureSize, Side};

/// One vertex of a sprite: position, then texture u and v, its layer in the sprite array, then
/// the tint (red, green, blue multipliers), how strongly it flashes and the family it flashes in,
/// then its looks' fade, shimmer and grey (`status::PictureLook`).
pub type SpriteVertex = [f32; 14];

/// How far a standing figure bobs, as a share of its height, and how long one bob takes.
const BOB_SHARE: f32 = 0.012;
const BOB_PERIOD_MS: f64 = 2400.0;
/// A trembling figure shakes this far each way at most, as a share of its height, this fast.
const TREMBLE_SHARE: f32 = 0.012;
const TREMBLE_HZ: f64 = 7.0;
/// A lying figure is drawn this far above the floor, so it lies on its smoke-and-wave base.
pub const LYING_LIFT_M: f32 = 0.04;
/// Where a standing figure's feet are over the floor: on it, a hair up so its soles never sink
/// into the scan's floor splats.
pub const FEET_LIFT_M: f32 = 0.02;
const DOWN_TINT: [f32; 3] = [0.55, 0.55, 0.58];
const DEAD_TINT: [f32; 3] = [0.22, 0.2, 0.2];
/// A silhouette is drawn near-black with a bright rim light in its side's colour (steel blue for
/// heroes, ember red for enemies); these are the rim colours, in linear light, so it stands out on
/// its base and the scan.
const HERO_SILHOUETTE: [f32; 3] = [0.5, 0.72, 1.2];
const ENEMY_SILHOUETTE: [f32; 3] = [1.2, 0.3, 0.16];
/// Added to a stand-in's layer in its vertices, so the figure shader draws it as a rim-lit shadow
/// (`STAND_IN_LAYER_FLAG` in `vfx.wgsl`).
const STAND_IN_LAYER_FLAG: f32 = 1024.0;
/// A silhouette always shimmers this much, so it reads as a shadow presence, not a flat cut-out.
const SILHOUETTE_SHIMMER: f32 = 0.5;

/// The way a picture's figure looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Facing {
    Left,
    Right,
    /// Straight out of the picture: never flipped.
    Front,
}

/// One picture (`sprites.art.<id>`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpriteArt {
    /// Its file in the effect library: WebP with alpha, `layer_px` in size, the figure's feet at
    /// the bottom edge and a Medium figure's head at the top.
    pub file: String,
    pub faces: Facing,
    /// A grey silhouette drawn in its side's colour, standing in for missing art.
    #[serde(default)]
    pub silhouette: bool,
    /// Where the picture came from (the art it was cut from, or how it was drawn).
    pub source: String,
}

/// The figures' art (`sprites` in the manifest).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpriteManifest {
    /// Every picture's size in pixels, width then height: they share one texture array.
    pub layer_px: [u32; 2],
    /// The pictures, by art id.
    pub art: BTreeMap<String, SpriteArt>,
    /// The art of a combatant, by the rules' combatant id (`hero_fighter`, `hero-3`).
    pub combatants: BTreeMap<String, String>,
    /// The art of a creature kind, by the rules' kind (`goblin`, `fighter_longbow`).
    pub kinds: BTreeMap<String, String>,
    /// The silhouette of a creature with no art, by its size's key (`small`, `medium`, ...).
    pub silhouettes: BTreeMap<String, String>,
}

impl SpriteManifest {
    /// The art id of combatant `id` of creature `kind` and `size`: its own, its kind's, its
    /// size's silhouette, or any available silhouette; `None` only when no art or silhouette
    /// exists in the manifest.
    pub fn art_for(&self, id: &str, kind: &str, size: CreatureSize) -> Option<&str> {
        [
            self.combatants.get(id),
            self.kinds.get(kind),
            self.silhouettes.get(size.key()),
        ]
        .into_iter()
        .flatten()
        .chain(self.silhouettes.values())
        .find(|art| self.art.contains_key(*art))
        .map(String::as_str)
    }

    /// Fallback art id skipping hardcoded demo `combatants` overrides (used while a combatant's
    /// custom tabletop `CombatantVisual` standee loads so demo heroes like Kaelen/Wren never
    /// hijack custom player heroes).
    pub fn art_for_fallback(&self, kind: &str, size: CreatureSize) -> Option<&str> {
        [self.kinds.get(kind), self.silhouettes.get(size.key())]
            .into_iter()
            .flatten()
            .chain(self.silhouettes.values())
            .find(|art| self.art.contains_key(*art))
            .map(String::as_str)
    }

    /// Every art id a combatant or kind names that the manifest does not have.
    pub fn missing_art(&self) -> Vec<String> {
        self.combatants
            .values()
            .chain(self.kinds.values())
            .chain(self.silhouettes.values())
            .filter(|art| !self.art.contains_key(*art))
            .cloned()
            .collect()
    }

    /// Art ids that lack both a direct manifest entry and any valid silhouette fallback (entries
    /// that would actually render invisible on the battlefield).
    pub fn unresolved_art(&self) -> Vec<String> {
        let has_silhouette = self
            .silhouettes
            .values()
            .any(|art| self.art.contains_key(art));
        if has_silhouette {
            self.silhouettes
                .values()
                .filter(|art| !self.art.contains_key(*art))
                .cloned()
                .collect()
        } else {
            self.missing_art()
        }
    }

    /// The width of a picture as a share of its height.
    pub fn aspect(&self) -> f32 {
        self.layer_px[0] as f32 / self.layer_px[1].max(1) as f32
    }
}

/// One sprite to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sprite {
    /// The middle of its base on the floor, in metres.
    pub base: [f32; 3],
    /// Radians about the vertical; 0 faces +Z.
    pub heading: f32,
    pub size: CreatureSize,
    pub side: Side,
    pub pose: Pose,
    /// Its picture's layer in the sprite array.
    pub layer: u32,
    pub faces: Facing,
    pub silhouette: bool,
    /// How strongly it flashes now, 0 to 1.
    pub flash: f32,
    /// The family (index in the page's family table) its flash is coloured by.
    pub flash_family: u32,
    /// What its conditions do to its picture.
    pub look: PictureLook,
    /// Where its idle bob is, in milliseconds (its own phase included).
    pub bob_ms: f64,
}

/// The sprite's two triangles, seen from `eye`, appended to `out`; a picture `aspect` as wide as
/// it is high.
pub fn add_sprite(out: &mut Vec<SpriteVertex>, sprite: &Sprite, eye: [f32; 3], aspect: f32) {
    let height = height_m(sprite.size);
    let width = height * aspect;
    let right = screen_right(sprite.base, eye);
    let facing = [sprite.heading.sin(), sprite.heading.cos()];
    let looks_right = facing[0] * right[0] + facing[1] * right[2] >= 0.0;
    let flipped = match sprite.faces {
        Facing::Front => false,
        Facing::Right => !looks_right,
        Facing::Left => looks_right,
    };
    let tint = picture_tint(sprite.pose, sprite.silhouette, sprite.side, &sprite.look);
    let shimmer = if sprite.silhouette {
        sprite.look.shimmer.max(SILHOUETTE_SHIMMER)
    } else {
        sprite.look.shimmer
    };
    let half = width * 0.5;
    let [x, y, z] = sprite.base;
    // A standing picture rises from the base's top; a lying one lies on it, its head away from
    // the camera, so it reads as a figure lying down.
    let (bottom, up) = if sprite.pose == Pose::Standing {
        let bob = (std::f64::consts::TAU * sprite.bob_ms / BOB_PERIOD_MS).sin() as f32;
        // A tremble is two sines out of step, so it never settles into a sway.
        let seconds = sprite.bob_ms / 1000.0;
        let shake = ((std::f64::consts::TAU * TREMBLE_HZ * seconds).sin() * 0.6
            + (std::f64::consts::TAU * TREMBLE_HZ * 1.73 * seconds).sin() * 0.4)
            as f32
            * sprite.look.tremble
            * TREMBLE_SHARE
            * height;
        (
            [
                x + right[0] * shake,
                y + FEET_LIFT_M + bob * BOB_SHARE * height,
                z + right[2] * shake,
            ],
            [0.0, height, 0.0],
        )
    } else {
        let away = [right[2], 0.0, -right[0]];
        (
            [
                x - away[0] * height * 0.5,
                y + LYING_LIFT_M,
                z - away[2] * height * 0.5,
            ],
            [away[0] * height, 0.0, away[2] * height],
        )
    };
    let (left_u, right_u) = if flipped { (1.0, 0.0) } else { (0.0, 1.0) };
    let corner = |side: f32, rise: f32, u: f32, v: f32| -> SpriteVertex {
        [
            bottom[0] + right[0] * half * side + up[0] * rise,
            bottom[1] + up[1] * rise,
            bottom[2] + right[2] * half * side + up[2] * rise,
            u,
            v,
            sprite.layer as f32
                + if sprite.silhouette {
                    STAND_IN_LAYER_FLAG
                } else {
                    0.0
                },
            tint[0],
            tint[1],
            tint[2],
            sprite.flash,
            sprite.flash_family as f32,
            sprite.look.fade,
            shimmer,
            sprite.look.grey,
        ]
    };
    let (a, b, c, d) = (
        corner(-1.0, 0.0, left_u, 1.0),
        corner(1.0, 0.0, right_u, 1.0),
        corner(1.0, 1.0, right_u, 0.0),
        corner(-1.0, 1.0, left_u, 0.0),
    );
    out.extend([a, b, c, a, c, d]);
}

/// What a figure's picture (or model) is multiplied by: darker when down or dead, its side's rim
/// colour for a silhouette, and its looks' tint.
pub fn picture_tint(pose: Pose, silhouette: bool, side: Side, look: &PictureLook) -> [f32; 3] {
    let tint = match (pose, silhouette, side) {
        (Pose::Dead, _, _) => DEAD_TINT,
        (Pose::Down, _, _) => DOWN_TINT,
        (_, true, Side::Heroes) => HERO_SILHOUETTE,
        (_, true, Side::Enemies) => ENEMY_SILHOUETTE,
        (_, false, _) => [1.0; 3],
    };
    std::array::from_fn(|channel| tint[channel] * look.tint[channel])
}

/// The rim light of a figure of `side`, in linear light: steel blue for heroes, ember for
/// enemies, as the stand-ins' (and the models') edges.
pub fn side_rim(side: Side) -> [f32; 3] {
    match side {
        Side::Heroes => HERO_SILHOUETTE,
        Side::Enemies => ENEMY_SILHOUETTE,
    }
}

/// The level unit vector to the right on the screen of a viewer at `eye` looking at `at`; +X
/// when the eye is straight above.
pub fn screen_right(at: [f32; 3], eye: [f32; 3]) -> [f32; 3] {
    let (x, z) = (eye[0] - at[0], eye[2] - at[2]);
    let length = x.hypot(z);
    if length <= 1e-5 {
        return [1.0, 0.0, 0.0];
    }
    [z / length, 0.0, -x / length]
}

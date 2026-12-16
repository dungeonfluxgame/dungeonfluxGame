//! Shared data model, timed pieces, and anchor/vector helpers for [`super::VfxPlay`].

use crate::figures::Vertex;
use crate::projectiles::Flight;
use crate::vfx::{Form, Impact, Look, Model};
use crate::vfx_shapes::VfxVertex;
use crate::wire::{AreaView, GridView, VfxLogEntry, VfxPhase};

/// The least time between the launches of one actor's effects in one read, in milliseconds.
pub const STAGGER_MS: f64 = 350.0;
/// How long a hit target flashes, in milliseconds.
pub const FLASH_MS: f64 = 220.0;
/// When a blow lands, as a share of the lunge (`motion::LUNGE_MS`): as the lunge reaches out.
pub const BLOW_AT_MS: f64 = 160.0;

/// How long a part takes to fade in, in milliseconds.
const FADE_IN_MS: f64 = 90.0;
/// Area pieces lie this far above the floor, in metres.
pub(crate) const FLOOR_LIFT_M: f32 = 0.06;
/// A missile leaves its shooter this far below the eye (the hands), as a share of its height.
const HAND_DROP_SHARE: f32 = 0.25;
/// A hit lands this far below the target's eye (the chest), as a share of its height.
const CHEST_DROP_SHARE: f32 = 0.3;
/// How long after a burst its creatures flash, in milliseconds.
pub(crate) const AREA_FLASH_AFTER_MS: f64 = 120.0;
/// Feet in a square, as the rules count distance.
pub(crate) const FEET_PER_SQUARE: f32 = 5.0;
/// How long a lodged shaft stays attached to a target, in milliseconds.
pub(crate) const SHAFT_MS: f64 = 3900.;

/// Where a creature stood for an effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The middle of its space on the floor.
    pub base: [f32; 3],
    pub eye: [f32; 3],
    pub height_m: f32,
    /// Where its effect leaves it, when its model shows it (`ModelStage::release_point`): its
    /// hands at a cast's release, its weapon hand as its blow lands.
    pub hand: Option<[f32; 3]>,
    /// Its posed chest, when its model shows it (`ModelStage::anchors`): where blows land.
    pub chest: Option<[f32; 3]>,
}

/// One creature an effect is aimed at.
#[derive(Debug, Clone, PartialEq)]
pub struct Aim {
    pub id: String,
    pub place: Place,
    /// Whether the attack hit, when an attack roll decided it.
    pub hit: Option<bool>,
    /// Whether the hit was a critical one.
    pub critical: bool,
}

/// What reached a creature or the field, and when, for the camera's feel and the floating
/// numbers (`beats`).
#[derive(Debug, Clone, PartialEq)]
pub struct Landing {
    pub seq: u64,
    pub kind: LandingKind,
    /// The creature reached; `None` for a release over an area.
    pub target: Option<String>,
    pub at_ms: f64,
    /// Whether the attack hit, when an attack roll decided it.
    pub hit: Option<bool>,
    pub critical: bool,
    /// The look's family's index in the page's family table.
    pub family: u32,
    /// Where it landed: a target's chest, a miss's floor point, an area's origin.
    pub point: [f32; 3],
}

/// How something landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandingKind {
    /// A missile, beam or blow (or an area's touch) reaching its target.
    Strike,
    /// An area spell going off; `Landing::hit` is unused.
    Release { targets: u32 },
    /// A form on a creature without a roll (a heal's motes, a save spell's pillar).
    On,
}

/// One cue to play, laid out by the page.
#[derive(Debug, Clone, PartialEq)]
pub struct Staged {
    pub seq: u64,
    pub look: Look,
    /// The look's family's index in the page's family table.
    pub family: u32,
    /// The combatant it is by, and where it stood.
    pub actor: Option<(String, Place)>,
    pub aims: Vec<Aim>,
    /// The area it covered, for an area or a zone.
    pub area: Option<StagedArea>,
    /// Where a teleport left from and where it, or a summoning, landed, on the floor.
    pub from: Option<[f32; 3]>,
    pub to: Option<[f32; 3]>,
    /// When its actor is ready (done walking), on the page's clock.
    pub ready_ms: f64,
    /// The family index of the look's rider (`Look::rider`), flared over each hit.
    pub rider: Option<u32>,
}

/// An area laid out on the floor.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedArea {
    pub view: AreaView,
    /// The point of origin: its square's centre on the floor, raised by its height.
    pub origin: [f32; 3],
    /// Each of its squares' centre on its floor.
    pub squares: Vec<[f32; 3]>,
    pub square_m: f32,
}

impl StagedArea {
    /// `view` laid out on `grid`.
    pub fn on(grid: &GridView, view: &AreaView) -> Self {
        let [col, row] = view.origin;
        let mut origin = grid.square_centre_m(col, row);
        // The Lua area origin is an absolute world altitude. Store its local offset
        // for ground decals, never add the terrain elevation a second time.
        let mut local = view.clone();
        local.origin_h_m = (view.origin_h_m - origin[1]).max(0.);
        origin[1] += local.origin_h_m;
        Self {
            view: local,
            origin,
            squares: view
                .squares
                .iter()
                .map(|&[col, row]| grid.square_centre_m(col, row))
                .collect(),
            square_m: grid.square_m,
        }
    }

    /// The middle of its squares; `None` without any.
    pub(crate) fn middle(&self) -> Option<[f32; 3]> {
        if self.squares.is_empty() {
            return None;
        }
        let count = self.squares.len() as f32;
        Some(std::array::from_fn(|axis| {
            self.squares.iter().map(|point| point[axis]).sum::<f32>() / count
        }))
    }

    /// The level bounds of its squares, at the lowest of their floors.
    pub(crate) fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let half = self.square_m * 0.5;
        let first = self.squares.first()?;
        let mut low = [first[0] - half, first[1], first[2] - half];
        let mut high = [first[0] + half, first[1], first[2] + half];
        for point in &self.squares {
            low = [
                low[0].min(point[0] - half),
                low[1].min(point[1]),
                low[2].min(point[2] - half),
            ];
            high = [
                high[0].max(point[0] + half),
                high[1].max(point[1]),
                high[2].max(point[2] + half),
            ];
        }
        Some((low, high))
    }
}

/// What a part draws.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Piece {
    Scorch([f32; 3], f32),
    /// A missile, bolt, dart or glob on its flight; a beam reaching along it.
    Travel {
        flight: Flight,
        form: Form,
        model: Option<Model>,
    },
    /// A held beam (or a chain's leap) from its source to where it landed.
    Held {
        from: [f32; 3],
        to: [f32; 3],
        form: Form,
    },
    /// A strike where something landed, as `impact` strikes; `missed` strikes the floor.
    Impact {
        at: [f32; 3],
        missed: bool,
        impact: Impact,
        lodged: Option<(String, Model, [f32; 3])>,
        attached: Option<String>,
        /// Outward direction from the posed torso at first contact.
        normal: Option<[f32; 3]>,
    },
    /// An area's shape over its squares, `toward` its middle from its caster or origin.
    Area {
        area: StagedArea,
        form: Form,
        toward: Option<[f32; 2]>,
        /// World-space hand and hit anchors on a line, or static ignition
        /// points on the floor under damaged bodies in a fire burst.
        path: Vec<[f32; 3]>,
        victims: Vec<String>,
    },
    /// A melee blow of `form` swung by an attacker whose body is at `from`: its weapon hand
    /// reaches `at` as the blow meets its target's chest `to`, at `contact_ms`.
    Blow {
        from: [f32; 3],
        at: [f32; 3],
        to: [f32; 3],
        form: Form,
        contact_ms: f64,
        modelled: bool,
        clash: Option<[f32; 3]>,
    },
    /// A form on a creature (glow, pillar, rise, mark) or at a point (teleport, summon).
    On {
        place: Place,
        form: Form,
    },
}

impl Piece {
    /// A non-missed flare impact at `at`, optionally attached to a target torso.
    pub(crate) fn flare(at: [f32; 3], attached: Option<String>) -> Self {
        Self::Impact {
            normal: None,
            at,
            missed: false,
            attached,
            impact: Impact::Flare,
            lodged: None,
        }
    }
}

/// One timed part of an effect.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Part {
    pub(crate) seq: u64,
    pub(crate) recipe: String,
    pub(crate) family: u32,
    pub(crate) seed: f32,
    pub(crate) piece: Piece,
    pub(crate) start_ms: f64,
    /// When it ends; a part fades over its last `fade_ms`.
    pub(crate) end_ms: f64,
    pub(crate) fade_ms: f64,
    /// Its form's size: a missile's head, a beam's width, in metres.
    pub(crate) size_m: f32,
    pub(crate) hit: Option<bool>,
    /// The page clock when it was first drawn, once it was.
    pub(crate) shown_ms: Option<f64>,
}

impl Part {
    fn name(&self) -> &'static str {
        match &self.piece {
            Piece::Travel {
                form: Form::Missile,
                ..
            } => "missile",
            Piece::Travel {
                form: Form::Beam, ..
            } => "beam",
            Piece::Travel { .. } => "projectile",
            Piece::Scorch(..) => "scorch",
            Piece::Held { .. } => "beam_hold",
            Piece::Impact { missed: true, .. } => "miss_impact",
            Piece::Impact { .. } => "impact",
            Piece::Area { .. } => "area",
            Piece::Blow { .. } => "blow",
            Piece::On { form, .. } => form.key(),
        }
    }

    /// How far through its life it is at `now_ms` (0 to 1) and how strongly it shows.
    pub(crate) fn life(&self, now_ms: f64) -> (f32, f32) {
        let span = (self.end_ms - self.start_ms).max(1.0);
        let age = now_ms - self.start_ms;
        // The action clock can stop at the exact impact. A 90 ms fade
        // would hold an invisible strike while HP has already changed.
        let fade_in = if age >= 0.
            && matches!(
                self.piece,
                Piece::Impact {
                    missed: false,
                    impact: Impact::Cut | Impact::Puncture | Impact::Shock,
                    ..
                }
            ) {
            1.
        } else {
            (age / FADE_IN_MS).clamp(0.0, 1.0)
        };
        let fade_out = ((self.end_ms - now_ms) / self.fade_ms.max(1.0)).clamp(0.0, 1.0);
        (
            (age / span).clamp(0.0, 1.0) as f32,
            fade_in.min(fade_out) as f32,
        )
    }

    pub(crate) fn log_entry(&self, phase: VfxPhase, at_ms: f64, duration_ms: f64) -> VfxLogEntry {
        VfxLogEntry {
            seq: self.seq,
            recipe: self.recipe.clone(),
            part: self.name().to_owned(),
            phase,
            at_ms,
            duration_ms,
            hit: self.hit,
            play_ms: None,
        }
    }
}

/// The pieces to draw on one frame.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VfxFrame {
    /// Glows, beams, areas and impacts, for the effect shader.
    pub quads: Vec<VfxVertex>,
    /// Physical missiles, lit, in the figures' layout.
    pub missiles: Vec<Vertex>,
    /// Each missile vertex where it was on the frame before (the same count), for the motion blur.
    pub missiles_before: Vec<[f32; 3]>,
}

/// A target's flash when something hits it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Flash {
    // Local lights already illuminate the mesh on elemental impacts.
    pub(crate) gain: f32,
    pub(crate) id: String,
    pub(crate) at_ms: f64,
    /// The family it flashes in.
    pub(crate) family: u32,
}

/// A lodged shaft stays attached after the impact burst has faded. It
/// follows only visible body anchors and never delays the next action.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shaft {
    pub(crate) target: String,
    pub(crate) model: Model,
    /// Direction in the struck bone's space at contact, never accumulated frame to frame.
    pub(crate) local: df_rig::Vec3,
    pub(crate) at: Option<([f32; 3], df_rig::Quat)>,
    pub(crate) since_ms: f64,
}

/// 0 below `low`, 1 above `high`, smooth between.
pub(crate) fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    let share = ((value - low) / (high - low)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

pub(crate) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `vector` scaled to a length of 1; `None` when it has none.
pub(crate) fn unit(vector: [f32; 3]) -> Option<[f32; 3]> {
    let length = dot(vector, vector).sqrt();
    (length > 1e-5).then(|| vector.map(|value| value / length))
}

/// The level distance from `from` to `to`, in metres.
pub(crate) fn horizontal(from: [f32; 3], to: [f32; 3]) -> f32 {
    (to[0] - from[0]).hypot(to[2] - from[2])
}

/// The level unit direction from `from` to `to`, `None` when they stand together.
pub(crate) fn level_direction(from: [f32; 3], to: Option<[f32; 3]>) -> Option<[f32; 2]> {
    let to = to?;
    let (x, z) = (to[0] - from[0], to[2] - from[2]);
    let length = x.hypot(z);
    (length > 0.3).then(|| [x / length, z / length])
}

/// A creature's hands, where its missiles leave: its model's, or as high as a figure's hands.
pub(crate) fn hand(place: &Place) -> [f32; 3] {
    if let Some(hand) = place.hand {
        return hand;
    }
    [
        place.eye[0],
        place.eye[1] - place.height_m * HAND_DROP_SHARE,
        place.eye[2],
    ]
}

/// A creature's chest, where hits land: its model's, or as high as a figure's chest.
pub(crate) fn chest(place: &Place) -> [f32; 3] {
    if let Some(chest) = place.chest {
        return chest;
    }
    [
        place.eye[0],
        place.eye[1] - place.height_m * CHEST_DROP_SHARE,
        place.eye[2],
    ]
}

/// A number from 0 to 1 that varies an effect's noise, from its line and part.
pub(crate) fn seed_of(seq: u64, index: usize) -> f32 {
    let mixed = seq
        .wrapping_mul(2_654_435_761)
        .wrapping_add(index as u64 * 40_503)
        % 10_007;
    mixed as f32 / 10_007.0
}

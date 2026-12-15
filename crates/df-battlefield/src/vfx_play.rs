//! The effects playing now: each cue the host sends becomes timed parts (a missile's flight, a
//! held beam, an impact, a burst over an area, a glow, a mark), laid out from where its creatures
//! stood and timed to read at a person's pace: a launch after the attacker's wind-up, a flight
//! of at least its form's least travel, an impact as long as its form says, and the attacks of one
//! actor in one read launched one after another. A hit lands in its target and flashes it; a miss
//! flies past and strikes the floor beyond. Each part's start and end are logged for the host's
//! `BATTLE vfx` lines. Kept free of the GPU, so the timing and pieces are tested natively.
mod sorcery;

use std::collections::BTreeMap;

use crate::figures::Vertex;
use crate::projectiles::{Flight, add_missile, distance, miss_point, spin_at, tail_offset};
use crate::vfx::{Form, Impact, Look, Model, Timing};
use crate::vfx_shapes::{
    Mask, Paint, VfxVertex, beam, billboard, blade_ribbon, column, cube, decal, exposed_billboard,
    fan, ribbon, ring, upright, wall,
};
use crate::weapons::{BladeSwingSample, WeaponSlotKind, WeaponTrail, WeaponTrailSample};
use crate::wire::{AreaView, GridView, VfxLogEntry, VfxPhase};

/// The least time between the launches of one actor's effects in one read, in milliseconds.
pub const STAGGER_MS: f64 = 350.0;
/// Between the darts of one volley, in milliseconds.
const DART_STAGGER_MS: f64 = 90.0;
/// How long a hit target flashes, in milliseconds.
pub const FLASH_MS: f64 = 220.0;
/// When a blow lands, as a share of the lunge (`motion::LUNGE_MS`): as the lunge reaches out.
pub const BLOW_AT_MS: f64 = 160.0;
/// A physical missile's streak: how far back along its flight it reaches (a share of it, at
/// most `MISSILE_STREAK_MOST_M`), how wide it is each side, and how strongly it shows.
const MISSILE_STREAK_SHARE: f32 = 0.2;
const MISSILE_STREAK_MOST_M: f32 = 1.2;
const MISSILE_STREAK_M: f32 = 0.022;
const MISSILE_STREAK_STRENGTH: f32 = 0.6;
/// How long a part takes to fade in, in milliseconds.
const FADE_IN_MS: f64 = 90.0;
/// Area pieces lie this far above the floor, in metres.
const FLOOR_LIFT_M: f32 = 0.06;
/// A missile leaves its shooter this far below the eye (the hands), as a share of its height.
const HAND_DROP_SHARE: f32 = 0.25;
/// A hit lands this far below the target's eye (the chest), as a share of its height.
const CHEST_DROP_SHARE: f32 = 0.3;
/// How long the caster's glow outlasts its wind-up, in milliseconds.
const CAST_GLOW_MS: f64 = 250.0;
/// How long after a burst its creatures flash, in milliseconds.
const AREA_FLASH_AFTER_MS: f64 = 120.0;
/// A cylinder's column stands this many times its radius, at most `COLUMN_MOST_M`.
const COLUMN_RADII: f32 = 3.0;
const COLUMN_MOST_M: f32 = 6.0;
/// A wall's and a cube's least height, in metres.
const WALL_HEIGHT_M: f32 = 3.0;
/// Each area square's light is drawn this far in from its edges, in metres, and this strong.
const SQUARE_INSET_M: f32 = 0.05;
const SQUARE_STRENGTH: f32 = 0.55;
/// Feet in a square, as the rules count distance.
const FEET_PER_SQUARE: f32 = 5.0;
/// Between a chain's leap reaching one target and leaving it for the next, in milliseconds.
const CHAIN_HOP_MS: f64 = 120.0;
/// A swing's arc: how far round the attacker's shoulder it sweeps (radians) and where along it
/// the blow meets its target (a share of it); the rest is its follow-through.
const SWING_ARC_RAD: f32 = 2.0;
const SWING_CONTACT_SHARE: f32 = 0.7;
/// A swing's smear, in milliseconds: its head starts round the arc this long before the contact
/// and reaches the end of its follow-through this long after it; its tail runs this far behind
/// its head (so the smear shrinks to nothing once the head stops), and it dissolves over this
/// long from the middle of its follow-through.
const SMEAR_LEAD_MS: f64 = 100.0;
const SMEAR_FOLLOW_MS: f64 = 80.0;
const SMEAR_TAIL_MS: f64 = 70.0;
const SMEAR_DISSOLVE_MS: f64 = 110.0;
/// How wide a smear is each side at its head (its mask tapers it to its tail), and how many
/// points it is drawn through.
const SMEAR_HALF_WIDTH_M: f32 = 0.15;
const SMEAR_POINTS: usize = 12;
/// A whiff (a miss) shows this much of a hit's smear, and strikes nothing.
const WHIFF_STRENGTH: f32 = 0.5;
/// A swing turns about the attacker's shoulder, this far over its chest; the smear runs this far
/// past its weapon hand (the blade's middle), round a reach of at least `SWING_LEAST_REACH_M`.
const SHOULDER_M: f32 = 0.2;
const BLADE_M: f32 = 0.35;
const SWING_LEAST_REACH_M: f32 = 0.5;
/// How far a slash's arc tilts off the level, so it cuts from high on one side to low on the
/// other (radians).
const SLASH_TILT_RAD: f32 = 0.55;
/// A stab: its point drives this far in over this long before the contact, stops just short of
/// the chest, and its streak runs out behind it over `STAB_TAIL_MS`; a whiff slides past this far
/// aside. Every piece stays within 0.6 m of the chest whatever the gap to the attacker.
const STAB_M: f32 = 0.38;
const STAB_LEAD_MS: f64 = 70.0;
const STAB_TAIL_MS: f64 = 60.0;
const STAB_SHORT_M: f32 = 0.1;
const STAB_ASIDE_M: f32 = 0.2;
const STAB_HALF_WIDTH_M: f32 = 0.02;
/// The glint where a stab's point arrives: its size each way and how long it lasts.
const GLINT_M: f32 = 0.07;
const GLINT_MS: f64 = 140.0;
/// A claw rakes three streaks this far apart, each this long, over its lead.
const CLAW_GAP_M: f32 = 0.1;
const CLAW_M: f32 = 0.55;
const CLAW_HALF_WIDTH_M: f32 = 0.04;
/// A struck hit's flash: its size each way at its height and how long it lasts.
const STRIKE_FLASH_M: f32 = 0.22;
const STRIKE_FLASH_MS: f64 = 110.0;
/// A struck hit's sparks: how long each flies, how long its streak is behind it (seconds), how
/// wide each side, and how fast they leave (metres a second, slowest to fastest).
const SPARK_S: f32 = 0.24;
const SPARK_STREAK_S: f32 = 0.033;
const SPARK_HALF_WIDTH_M: f32 = 0.008;
const SPARK_SPEED_MPS: [f32; 2] = [2.4, 4.2];
const GRAVITY_MPS2: f32 = 9.8;
/// A blow at a target farther than this (metres, level) is struck from beyond reach, and comes
/// down this far before its target.
const BLOW_REACH_M: f32 = 3.2;
const FAR_BLOW_STEP_M: f32 = 0.8;
/// A rider's flare starts this long after its strike, in milliseconds.
const RIDER_AFTER_MS: f64 = 40.0;
/// How high a breath leaves its source, in metres above its floor.
const BREATH_HEIGHT_M: f32 = 1.0;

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
    fn middle(&self) -> Option<[f32; 3]> {
        if self.squares.is_empty() {
            return None;
        }
        let count = self.squares.len() as f32;
        Some(std::array::from_fn(|axis| {
            self.squares.iter().map(|point| point[axis]).sum::<f32>() / count
        }))
    }

    /// The level bounds of its squares, at the lowest of their floors.
    fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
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
enum Piece {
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

/// One timed part of an effect.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    seq: u64,
    recipe: String,
    family: u32,
    seed: f32,
    piece: Piece,
    start_ms: f64,
    /// When it ends; a part fades over its last `fade_ms`.
    end_ms: f64,
    fade_ms: f64,
    /// Its form's size: a missile's head, a beam's width, in metres.
    size_m: f32,
    hit: Option<bool>,
    /// The page clock when it was first drawn, once it was.
    shown_ms: Option<f64>,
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
    fn life(&self, now_ms: f64) -> (f32, f32) {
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
struct Flash {
    // Local lights already illuminate the mesh on elemental impacts.
    gain: f32,
    id: String,
    at_ms: f64,
    /// The family it flashes in.
    family: u32,
}

/// A lodged shaft stays attached after the impact burst has faded. It
/// follows only visible body anchors and never delays the next action.
#[derive(Debug, Clone, PartialEq)]
struct Shaft {
    target: String,
    model: Model,
    /// Direction in the struck bone's space at contact, never accumulated frame to frame.
    local: df_rig::Vec3,
    at: Option<([f32; 3], df_rig::Quat)>,
    since_ms: f64,
}
const SHAFT_MS: f64 = 3900.;
/// Active history window kept in a live blade-tip swing smear ribbon, in milliseconds.
const BLADE_TRAIL_SPAN_MS: f64 = 140.0;
/// Maximum gap between consecutive blade samples before starting a fresh ribbon, in milliseconds.
const BLADE_TRAIL_GAP_MS: f64 = 120.0;
/// How long a blade smear dissolves via `swing_mask` after the blade slows down or stops swinging.
const BLADE_TRAIL_DISSOLVE_MS: f64 = 140.0;
/// Blade-length-normalized tip speed threshold (metres/second) required to ignite a swing smear.
const BLADE_SWING_SPEED_MPS: f32 = 1.8;
/// Maximum tip jump between consecutive frames (metres) before treating it as a reset/teleport.
const BLADE_TRAIL_MAX_JUMP_M: f32 = 2.0;
/// Minimum physical blade span (metres) required to emit a ribbon sample.
const BLADE_TRAIL_MIN_SPAN_M: f32 = 0.05;
/// Subdivision steps per sample segment so fast swings form a smooth curved crescent even at 30 Hz.
const BLADE_TRAIL_SUBSTEPS: usize = 3;

/// Per-blade live trail ring buffer for an equipped blade in flight.
#[derive(Debug, Clone, PartialEq)]
struct BladeTrail {
    trail: WeaponTrail,
    family: u32,
    seed: f32,
    last_fast_ms: Option<f64>,
    peak_speed_mps: f32,
}

impl BladeTrail {
    fn new(actor: &str, slot: WeaponSlotKind, family: u32) -> Self {
        let hash = actor.bytes().fold(slot as u64 + 1, |acc, byte| {
            acc.wrapping_mul(131).wrapping_add(u64::from(byte))
        });
        Self {
            trail: WeaponTrail::default(),
            family,
            seed: ((hash % 997) as f32) / 997.0,
            last_fast_ms: None,
            peak_speed_mps: 0.0,
        }
    }

    fn record(&mut self, sample: BladeSwingSample, family: u32) {
        let span_m = distance(sample.blade_base_world_pos, sample.tip_world_pos);
        if span_m < BLADE_TRAIL_MIN_SPAN_M {
            return;
        }
        self.family = family;
        let mut speed_mps = 0.0_f32;
        if let Some(last) = self.trail.samples().last().copied() {
            let dt_ms = sample.at_ms - last.at_ms;
            if dt_ms <= 0.0 {
                return;
            }
            let jump_m = distance(sample.tip_world_pos, last.tip);
            if dt_ms > BLADE_TRAIL_GAP_MS || jump_m > BLADE_TRAIL_MAX_JUMP_M {
                self.trail.clear();
                self.last_fast_ms = None;
                self.peak_speed_mps = 0.0;
            } else {
                let raw_speed = jump_m / (dt_ms as f32 * 0.001);
                let length_gain = 1.0 / span_m.clamp(0.35, 1.0).sqrt();
                speed_mps = raw_speed * length_gain;
            }
        }
        self.trail.prune(sample.at_ms, BLADE_TRAIL_SPAN_MS);
        self.trail.push(
            sample.blade_base_world_pos,
            sample.tip_world_pos,
            sample.at_ms,
        );
        if speed_mps >= BLADE_SWING_SPEED_MPS {
            self.last_fast_ms = Some(sample.at_ms);
            self.peak_speed_mps = self.peak_speed_mps.max(speed_mps);
        }
    }

    fn emit(&mut self, now_ms: f64, quads: &mut Vec<VfxVertex>) -> bool {
        self.trail
            .prune(now_ms, BLADE_TRAIL_SPAN_MS + BLADE_TRAIL_DISSOLVE_MS);
        let Some(last_sample) = self.trail.samples().last().copied() else {
            return false;
        };
        if now_ms - last_sample.at_ms > BLADE_TRAIL_SPAN_MS + BLADE_TRAIL_DISSOLVE_MS {
            return false;
        }
        let Some(fast_ms) = self.last_fast_ms else {
            // Keep warm samples briefly in case the swing is still accelerating out of wind-up.
            return now_ms - last_sample.at_ms <= BLADE_TRAIL_GAP_MS;
        };
        let since_fast_ms = (now_ms - fast_ms).max(0.0);
        if since_fast_ms >= BLADE_TRAIL_DISSOLVE_MS {
            return false;
        }
        let samples = self.trail.samples();
        if samples.len() < 2 {
            return true;
        }
        let life = (since_fast_ms / BLADE_TRAIL_DISSOLVE_MS).clamp(0.0, 1.0) as f32;
        let speed_strength = ((self.peak_speed_mps - BLADE_SWING_SPEED_MPS) / 4.5).clamp(0.45, 1.0);
        let strength = speed_strength * (1.0 - life * life);
        let edges = subdivide_blade_edges(samples);
        let paint = Paint {
            family: self.family,
            mask: Mask::Swing,
            life,
            seed: self.seed,
            strength,
        };
        blade_ribbon(quads, &edges, &paint);
        true
    }
}

/// Catmull-Rom interpolation across consecutive blade samples, preserving linear blade span so
/// wide swings stay curved without shrinking toward the pivot.
fn subdivide_blade_edges(samples: &[WeaponTrailSample]) -> Vec<([f32; 3], [f32; 3])> {
    let last = samples.len() - 1;
    let mut edges = Vec::with_capacity(last * BLADE_TRAIL_SUBSTEPS + 1);
    let catmull = |p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], t: f32| -> [f32; 3] {
        let t2 = t * t;
        let t3 = t2 * t;
        std::array::from_fn(|axis| {
            0.5 * ((2.0 * p1[axis])
                + (-p0[axis] + p2[axis]) * t
                + (2.0 * p0[axis] - 5.0 * p1[axis] + 4.0 * p2[axis] - p3[axis]) * t2
                + (-p0[axis] + 3.0 * p1[axis] - 3.0 * p2[axis] + p3[axis]) * t3)
        })
    };
    for i in 0..last {
        let s0 = samples[i.saturating_sub(1)];
        let s1 = samples[i];
        let s2 = samples[i + 1];
        let s3 = samples[(i + 2).min(last)];
        let len1 = distance(s1.blade_base, s1.tip);
        let len2 = distance(s2.blade_base, s2.tip);
        let start_step = usize::from(i > 0);
        for step in start_step..=BLADE_TRAIL_SUBSTEPS {
            let t = step as f32 / BLADE_TRAIL_SUBSTEPS as f32;
            let base = catmull(
                s0.blade_base,
                s1.blade_base,
                s2.blade_base,
                s3.blade_base,
                t,
            );
            let raw_tip = catmull(s0.tip, s1.tip, s2.tip, s3.tip, t);
            let target_len = len1 + (len2 - len1) * t;
            let dir = unit(std::array::from_fn(|axis| raw_tip[axis] - base[axis]));
            let tip = match dir {
                Some(d) => std::array::from_fn(|axis| base[axis] + d[axis] * target_len),
                None => raw_tip,
            };
            edges.push((base, tip));
        }
    }
    edges
}

/// The effects playing and to come.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VfxPlay {
    pub(crate) eye: [f32; 3],
    parts: Vec<Part>,
    charges: Vec<sorcery::Charge>,
    shafts: Vec<Shaft>,
    blade_trails: BTreeMap<(String, WeaponSlotKind), BladeTrail>,
    flashes: Vec<Flash>,
    /// When each actor may launch its next effect.
    free_ms: BTreeMap<String, f64>,
    log: Vec<VfxLogEntry>,
    /// What landed in the cues added since the last take.
    landings: Vec<Landing>,
    // A bonus may be emitted before or after the roll that carries it.
    // Resolve it in this feed batch only, without scheduling another act.
    accents: Vec<(u64, Staged)>,
}

impl VfxPlay {
    /// Lays out `staged` as timed parts.
    pub fn add(&mut self, staged: &Staged) {
        let timing = staged.look.timing;
        let actor_id = staged.actor.as_ref().map(|(id, _)| id.clone());
        let start_ms = actor_id
            .as_ref()
            .and_then(|id| self.free_ms.get(id))
            .map_or(staged.ready_ms, |free| free.max(staged.ready_ms));
        // The cast cue and the effect it produces share one gesture.
        let spell = staged.look.recipe.starts_with("spell:");
        if let Some(id) = actor_id
            && !(spell && staged.look.form == Form::Glow)
        {
            self.free_ms.insert(id, start_ms + STAGGER_MS);
        }
        // A modelled actor's own gesture is the wind-up: its effect leaves its hand at the
        // release (`ready_ms`), the glow building before it; a sprite winds up after it is ready.
        let from_hand = staged
            .actor
            .as_ref()
            .is_some_and(|(_, place)| place.hand.is_some())
            // All physical blows already include their approach in ready_ms.
            // Subtracting the recipe wind-up again fires a smash before contact.
            && !staged.look.form.is_strike();
        let start_ms = if from_hand {
            start_ms - timing.windup_ms
        } else {
            start_ms
        };
        let launch_ms = start_ms + timing.windup_ms;
        if spell && let Some((actor, place)) = &staged.actor {
            self.prepare_cast(staged, actor, *place, launch_ms);
        }
        let mut layout = Layout {
            staged,
            timing,
            parts: Vec::new(),
            flashes: Vec::new(),
            landings: Vec::new(),
        };
        match staged.look.form {
            Form::Bolt | Form::Darts | Form::Spit | Form::Missile => layout.missiles(launch_ms),
            Form::Beam => layout.beams(launch_ms),
            Form::Chain => layout.chain(launch_ms),
            Form::Slash | Form::Thrust | Form::Smash | Form::Claw | Form::Bite => {
                layout.blows(start_ms)
            }
            Form::Burst
            | Form::Cone
            | Form::Line
            | Form::Column
            | Form::Cube
            | Form::Aura
            | Form::Wall
            | Form::Zone
            | Form::Breath => layout.area(start_ms, launch_ms),
            Form::Glow
            | Form::Pillar
            | Form::Rise
            | Form::Mark
            | Form::Smite
            | Form::Smoke
            | Form::Ward => layout.on_creatures(launch_ms),
            Form::Teleport | Form::Summon => layout.at_points(launch_ms),
        }
        self.parts.extend(layout.parts);
        self.flashes.extend(layout.flashes);
        self.landings.extend(layout.landings);
    }

    /// A feature with no swing of its own shares its attack's contact.
    /// It contributes colour but never delays the next action, shakes
    /// the lens twice, or generates another flight or hit sound.
    pub fn accent(&mut self, attack: u64, staged: Staged) {
        self.accents.push((attack, staged));
    }

    /// What landed in the cues added since the last call, in the order they were added.
    pub fn take_landings(&mut self) -> Vec<Landing> {
        for (attack, staged) in self.accents.drain(..) {
            for aim in &staged.aims {
                let Some(hit) = self.landings.iter().find(|hit| {
                    hit.seq == attack
                        && hit.kind == LandingKind::Strike
                        && hit.target.as_deref() == Some(aim.id.as_str())
                        && hit.hit == Some(true)
                }) else {
                    continue;
                };
                let mut layout = Layout {
                    staged: &staged,
                    timing: staged.look.timing,
                    parts: Vec::new(),
                    flashes: Vec::new(),
                    landings: Vec::new(),
                };
                layout.part(
                    Piece::Impact {
                        normal: None,
                        at: hit.point,
                        missed: false,
                        attached: Some(aim.id.clone()),
                        impact: Impact::Flare,
                        lodged: None,
                    },
                    hit.at_ms,
                    staged.look.timing.impact_ms,
                    Some(true),
                );
                self.parts.extend(layout.parts);
            }
        }
        std::mem::take(&mut self.landings)
    }

    /// What `take_landings` would take, left in place (the sound cues read it first).
    pub fn landings(&self) -> &[Landing] {
        &self.landings
    }

    /// Page-clock launch of the first actual travelling piece of this cue.
    /// A caster's readied hand can precede it by a full effect wind-up.
    pub fn launch_ms(&self, seq: u64) -> Option<f64> {
        self.parts
            .iter()
            .filter(|part| part.seq == seq && matches!(part.piece, Piece::Travel { .. }))
            .map(|part| part.start_ms)
            .reduce(f64::min)
    }

    /// The centre of the travelling model, on the same arc and clock as its mesh.
    /// A second shot cannot pull focus while the first is still crossing.
    pub fn missile_at(&self, seq: u64, now_ms: f64) -> Option<[f32; 3]> {
        self.parts.iter().find_map(|part| {
            if part.seq != seq || !(part.start_ms..part.end_ms).contains(&now_ms) {
                return None;
            }
            let Piece::Travel {
                flight,
                form: Form::Missile,
                model: Some(_),
            } = &part.piece
            else {
                return None;
            };
            let t = ((now_ms - part.start_ms) / (part.end_ms - part.start_ms).max(1.)) as f32;
            Some(flight.at(t))
        })
    }

    /// Records one live swinging blade's world-space hilt-to-tip positions for this frame.
    pub fn record_blade_swing(&mut self, actor: &str, sample: BladeSwingSample, family: u32) {
        let key = (actor.to_owned(), sample.slot);
        let trail = self
            .blade_trails
            .entry(key)
            .or_insert_with(|| BladeTrail::new(actor, sample.slot, family));
        trail.record(sample, family);
    }

    /// Forgets every effect (a restarted battle).
    pub fn clear(&mut self) {
        self.parts.clear();
        self.charges.clear();
        self.shafts.clear();
        self.blade_trails.clear();
        self.flashes.clear();
        self.free_ms.clear();
        self.accents.clear();
        self.landings.clear();
    }

    /// Whether anything is drawn or still to come.
    pub fn any(&self) -> bool {
        !self.parts.is_empty()
            || !self.shafts.is_empty()
            || !self.charges.is_empty()
            || !self.blade_trails.is_empty()
    }

    /// How white combatant `id` flashes at `now_ms`, 0 to 1.
    pub fn flash(&self, id: &str, now_ms: f64) -> f32 {
        self.flashes
            .iter()
            .filter(|flash| flash.id == id)
            .map(|flash| {
                let age = now_ms - flash.at_ms;
                if (0.0..FLASH_MS).contains(&age) {
                    flash.gain * (1.0 - age / FLASH_MS) as f32
                } else {
                    0.0
                }
            })
            .fold(0.0, f32::max)
    }

    /// The family combatant `id`'s brightest flash at `now_ms` is in, while it flashes.
    pub fn flash_family(&self, id: &str, now_ms: f64) -> Option<u32> {
        self.flashes
            .iter()
            .filter(|flash| flash.id == id && (0.0..FLASH_MS).contains(&(now_ms - flash.at_ms)))
            .min_by(|a, b| (now_ms - a.at_ms).total_cmp(&(now_ms - b.at_ms)))
            .map(|flash| flash.family)
    }

    /// The pieces shown at `now_ms`, the missiles also where they were at `before_ms` (the last
    /// frame); logs each part's first and last frame and drops the parts that have ended.
    pub fn build(&mut self, now_ms: f64, before_ms: f64) -> VfxFrame {
        self.build_exposed(now_ms, before_ms, 0.0)
    }

    /// Only a shot over a crouching ally needs extra clearance. Keep the
    /// landing point, outcome, timing and any already visible trajectory.
    pub fn clear_ally(&mut self, seq: u64) {
        for part in &mut self.parts {
            if part.seq == seq
                && part.shown_ms.is_none()
                && let Piece::Travel {
                    flight,
                    model: Some(Model::Arrow | Model::Quarrel),
                    ..
                } = &mut part.piece
            {
                flight.arc_m = flight.arc_m.max(0.32);
            }
        }
    }

    /// The shot was scheduled before animation and IK. Follow the final draw up to
    /// release, then freeze the path. The event's hit point and timing stay authoritative.
    pub fn align_arrow(&mut self, seq: u64, origin: [f32; 3]) {
        for part in &mut self.parts {
            if part.seq == seq
                && part.shown_ms.is_none()
                && let Piece::Travel {
                    flight,
                    model: Some(Model::Arrow),
                    ..
                } = &mut part.piece
            {
                flight.from = origin;
            }
        }
    }

    /// The rig already draws its sampled edge exposure. Keep the blow
    /// clock and sound intact but retire the sprite's independent arc.
    /// Only latch a clash on a verified deflection, never a plain miss.
    pub fn pose_blow(&mut self, seq: u64, now_ms: f64, point: Option<[f32; 3]>) {
        for part in &mut self.parts {
            if part.seq == seq
                && let Piece::Blow {
                    modelled,
                    clash,
                    contact_ms,
                    ..
                } = &mut part.piece
            {
                *modelled = true;
                if clash.is_none()
                    && part.hit == Some(false)
                    && (0.0..95.).contains(&(now_ms - *contact_ms))
                {
                    *clash = point;
                }
            }
        }
    }

    /// Anchor the first visible physical hit to the posed prop. Leave
    /// the particles where they started when the hand pulls away. Reject
    /// a stale or stowed socket outside the landing's neighbourhood.
    pub fn place_melee_contact(
        &mut self,
        seq: u64,
        now_ms: f64,
        tip: [f32; 3],
        chest: Option<[f32; 3]>,
    ) {
        for part in &mut self.parts {
            if part.seq == seq
                && part.shown_ms.is_none()
                && part.hit == Some(true)
                && (part.start_ms..part.end_ms).contains(&now_ms)
                && let Piece::Impact {
                    at,
                    missed: false,
                    lodged: None,
                    attached: None,
                    normal,
                    impact,
                } = &mut part.piece
                && *impact != Impact::Flare
                && distance(*at, tip) < 0.66
            {
                let centre = chest.unwrap_or(*at);
                *normal = unit(std::array::from_fn(|i| tip[i] - centre[i]));
                *at = tip;
            }
        }
    }

    /// Keep the impact on the animated torso for the brief contact beat.
    /// The authoritative landing and the simulation are unchanged.
    pub fn follow_contact(
        &mut self,
        now_ms: f64,
        chest: impl Fn(&str) -> Option<([f32; 3], df_rig::Quat)>,
    ) {
        for shaft in &mut self.shafts {
            shaft.at = chest(&shaft.target);
        }
        for part in &mut self.parts {
            if (part.start_ms..part.end_ms).contains(&now_ms) {
                match &mut part.piece {
                    Piece::Impact {
                        at,
                        attached: Some(id),
                        ..
                    } => {
                        if let Some((pos, _)) = chest(id) {
                            *at = pos;
                        }
                    }
                    Piece::Area { path, victims, .. } => {
                        for (at, id) in path.iter_mut().skip(1).zip(victims) {
                            if let Some((pos, _)) = chest(id) {
                                *at = pos;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if now_ms >= part.start_ms
                && now_ms < part.end_ms
                && let Piece::Impact {
                    at,
                    lodged: Some((id, model, forward)),
                    ..
                } = &mut part.piece
                && let Some((point, rotation)) = chest(id)
            {
                *at = point;
                if part.shown_ms.is_none() {
                    self.shafts.push(Shaft {
                        target: id.clone(),
                        model: *model,
                        local: rotation
                            .inverse()
                            .rotate(df_rig::Vec3::from_array(*forward)),
                        at: Some((point, rotation)),
                        since_ms: part.start_ms,
                    });
                }
            }
        }
    }

    pub fn build_exposed(&mut self, now_ms: f64, before_ms: f64, exposure_share: f32) -> VfxFrame {
        let mut frame = VfxFrame::default();
        self.charges.retain(|cast| {
            cast.draw(now_ms, &mut frame.quads)
                || (cast.sustained
                    && self.parts.iter().any(|part| {
                        part.seq == cast.seq
                            && part.end_ms > now_ms
                            && matches!(
                                part.piece,
                                Piece::Held { .. } | Piece::Travel { .. } | Piece::Area { .. }
                            )
                    }))
        });
        self.shafts.retain(|s| now_ms < s.since_ms + SHAFT_MS);
        for shaft in &self.shafts {
            let Some((at, rotation)) = shaft.at else {
                continue;
            };
            let forward = rotation.rotate(shaft.local).to_array();
            let start = frame.missiles.len();
            add_missile(&mut frame.missiles, shaft.model, at, forward, 0.);
            let alpha = ((shaft.since_ms + SHAFT_MS - now_ms) / 420.).clamp(0., 1.) as f32;
            for v in &mut frame.missiles[start..] {
                v[6] *= alpha;
                frame.missiles_before.push([v[0], v[1], v[2]]);
            }
        }
        for part in &mut self.parts {
            if now_ms < part.start_ms {
                continue;
            }
            if now_ms >= part.end_ms {
                if let Some(shown_ms) = part.shown_ms {
                    self.log
                        .push(entry(part, VfxPhase::End, now_ms, now_ms - shown_ms));
                }
                continue;
            }
            if part.shown_ms.is_none() {
                part.shown_ms = Some(now_ms);
                let planned = part.end_ms - part.start_ms;
                self.log.push(entry(part, VfxPhase::Start, now_ms, planned));
            }
            draw(
                part,
                now_ms,
                before_ms,
                exposure_share,
                &mut frame,
                self.eye,
            );
        }
        self.parts.retain(|part| now_ms < part.end_ms);
        self.blade_trails
            .retain(|_, trail| trail.emit(now_ms, &mut frame.quads));
        self.flashes.retain(|flash| now_ms < flash.at_ms + FLASH_MS);
        self.free_ms.retain(|_, free| now_ms < *free);
        frame
    }

    /// The parts started and ended since the last call, oldest first.
    pub fn take_log(&mut self) -> Vec<VfxLogEntry> {
        std::mem::take(&mut self.log)
    }
}

fn entry(part: &Part, phase: VfxPhase, at_ms: f64, duration_ms: f64) -> VfxLogEntry {
    VfxLogEntry {
        seq: part.seq,
        recipe: part.recipe.clone(),
        part: part.name().to_owned(),
        phase,
        at_ms,
        duration_ms,
        hit: part.hit,
        play_ms: None,
    }
}

/// The parts of one staged cue, as they are laid out.
struct Layout<'a> {
    staged: &'a Staged,
    timing: Timing,
    parts: Vec<Part>,
    flashes: Vec<Flash>,
    landings: Vec<Landing>,
}

impl Layout<'_> {
    fn part(&mut self, piece: Piece, start_ms: f64, hold_ms: f64, hit: Option<bool>) {
        let fade_ms = self.timing.fade_ms.min(hold_ms);
        self.parts.push(Part {
            seq: self.staged.seq,
            recipe: self.staged.look.recipe.clone(),
            family: self.staged.family,
            seed: seed_of(self.staged.seq, self.parts.len()),
            piece,
            start_ms,
            end_ms: start_ms + hold_ms,
            fade_ms,
            size_m: self.timing.size_m,
            hit,
            shown_ms: None,
        });
    }

    fn landed(&mut self, kind: LandingKind, aim: Option<&Aim>, at_ms: f64, point: [f32; 3]) {
        self.landings.push(Landing {
            seq: self.staged.seq,
            kind,
            target: aim.map(|aim| aim.id.clone()),
            at_ms,
            hit: aim.and_then(|aim| aim.hit),
            critical: aim.is_some_and(|aim| aim.critical),
            family: self.staged.family,
            point,
        });
    }

    fn travel_ms(&self, length_m: f32) -> f64 {
        let timing = &self.timing;
        let flown = if timing.speed_mps > 0.0 {
            f64::from(length_m / timing.speed_mps) * 1000.0
        } else {
            timing.min_travel_ms
        };
        flown.clamp(
            timing.min_travel_ms,
            timing.max_travel_ms.max(timing.min_travel_ms),
        )
    }

    /// Where a missile at `aim` lands: in its chest on a hit (or with no roll), past it on the
    /// floor on a miss.
    fn landing(&self, from: [f32; 3], aim: &Aim, index: usize) -> ([f32; 3], bool) {
        let chest = chest(&aim.place);
        if aim.hit == Some(false) {
            let seed = seed_of(self.staged.seq, index);
            let mut to = miss_point(from, chest, aim.place.base[1], seed);
            if self.staged.look.recipe.starts_with("spell:") {
                let dx = chest[0] - from[0];
                let dz = chest[2] - from[2];
                let side = if seed < 0.5 { -1. } else { 1. };
                let off = side * 1.7 / dx.hypot(dz).max(0.01);
                to[0] -= dz * off;
                to[2] += dx * off;
            }
            (to, true)
        } else {
            (chest, false)
        }
    }

    fn missiles(&mut self, launch_ms: f64) {
        let Some((_, actor)) = self.staged.actor.clone() else {
            return;
        };
        let from = hand(&actor);
        let count = if self.staged.look.form == Form::Darts && self.staged.aims.len() == 1 {
            self.timing.count.max(1) as usize
        } else {
            1
        };
        for (index, aim) in self.staged.aims.clone().iter().enumerate() {
            for dart in 0..count {
                let shot = index * count + dart;
                let (to, missed) = self.landing(from, aim, shot);
                let span = distance(from, to);
                // Keep a close shot aligned to its draw. Scale the rise with
                // distance squared up to the authored long-range arc.
                let loft = if matches!(self.staged.look.model, Some(Model::Arrow | Model::Quarrel))
                {
                    (span / 24.).min(1.)
                } else {
                    1.
                };
                let mut arc_m = span * self.timing.arc_share * loft;
                if self.staged.look.form == Form::Darts {
                    arc_m *= [0.34, 1.42, 0.91][shot % 3];
                }
                let flight = Flight { from, to, arc_m };
                let mut flown_ms = self.travel_ms(flight.length_m());
                if self.staged.look.form == Form::Darts
                    && self.staged.look.recipe.starts_with("spell:")
                {
                    flown_ms = flown_ms.min(595.);
                }
                let at_ms = launch_ms + shot as f64 * DART_STAGGER_MS;
                let piece = Piece::Travel {
                    flight,
                    form: self.staged.look.form,
                    model: self.staged.look.model,
                };
                self.part(piece, at_ms, flown_ms, aim.hit);
                self.land(aim, to, missed, at_ms + flown_ms);
            }
        }
    }

    fn beams(&mut self, launch_ms: f64) {
        let Some((_, actor)) = self.staged.actor.clone() else {
            return;
        };
        let from = hand(&actor);
        for (index, aim) in self.staged.aims.clone().iter().enumerate() {
            let (to, missed) = self.landing(from, aim, index);
            let flight = Flight {
                from,
                to,
                arc_m: 0.0,
            };
            let mut reach_ms = self.travel_ms(flight.length_m());
            if self.staged.look.recipe.starts_with("spell:") {
                reach_ms = reach_ms.max(470.);
            }
            let at_ms = launch_ms + index as f64 * DART_STAGGER_MS;
            let travel = Piece::Travel {
                flight,
                form: Form::Beam,
                model: None,
            };
            self.part(travel, at_ms, reach_ms, aim.hit);
            let held = Piece::Held {
                from,
                to,
                form: Form::Beam,
            };
            let hold_ms = self.timing.hold_ms + self.timing.fade_ms;
            self.part(held, at_ms + reach_ms, hold_ms, aim.hit);
            self.land(aim, to, missed, at_ms + reach_ms);
        }
    }

    /// Lightning leaping from the actor's hand to its first target, then on from each target
    /// it struck to the next; each leap holds a while and strikes where it lands.
    fn chain(&mut self, launch_ms: f64) {
        let Some((_, actor)) = self.staged.actor.clone() else {
            return;
        };
        let mut from = hand(&actor);
        let mut at_ms = launch_ms;
        for (index, aim) in self.staged.aims.clone().iter().enumerate() {
            let (to, missed) = self.landing(from, aim, index);
            let flight = Flight {
                from,
                to,
                arc_m: 0.0,
            };
            let reach_ms = self.travel_ms(flight.length_m());
            let travel = Piece::Travel {
                flight,
                form: Form::Chain,
                model: None,
            };
            self.part(travel, at_ms, reach_ms, aim.hit);
            let held = Piece::Held {
                from,
                to,
                form: Form::Chain,
            };
            let hold_ms = self.timing.hold_ms + self.timing.fade_ms;
            self.part(held, at_ms + reach_ms, hold_ms, aim.hit);
            self.land(aim, to, missed, at_ms + reach_ms);
            if !missed {
                from = to;
            }
            at_ms += reach_ms + CHAIN_HOP_MS;
        }
    }

    /// The impact where a missile, beam or blow landed at `at_ms`, struck as the look's impact
    /// (its rider flaring over it); a hit flashes its target.
    fn land(&mut self, aim: &Aim, to: [f32; 3], missed: bool, at_ms: f64) {
        let impact_ms = self.timing.impact_ms;
        let impact = self.staged.look.impact;
        let lodged = match self.parts.last().map(|part| &part.piece) {
            Some(Piece::Travel {
                flight,
                model: Some(model @ (Model::Arrow | Model::Quarrel)),
                ..
            }) if !missed && aim.hit == Some(true) => {
                Some((aim.id.clone(), *model, flight.direction(1.)))
            }
            _ => None,
        };
        let piece = Piece::Impact {
            normal: None,
            at: to,
            missed,
            impact,
            attached: (!missed && self.staged.look.recipe.starts_with("spell:"))
                .then(|| aim.id.clone()),
            lodged,
        };
        let fire = self.staged.look.recipe.starts_with("spell:")
            && self.staged.look.recipe.ends_with("/fire");
        self.part(
            piece,
            at_ms,
            if fire { impact_ms.max(860.) } else { impact_ms },
            aim.hit,
        );
        if fire {
            let mut floor = if missed { to } else { aim.place.base };
            floor[1] += 0.036;
            self.part(Piece::Scorch(floor, 0.61), at_ms + 50., 2600., None);
        }
        self.landed(LandingKind::Strike, Some(aim), at_ms, to);
        if aim.hit == Some(true) {
            self.flashes.push(Flash {
                gain: if fire { 0.23 } else { 1. },
                id: aim.id.clone(),
                at_ms,
                family: self.staged.family,
            });
        }
        if let (Some(rider), false) = (self.staged.rider, missed || aim.hit == Some(false)) {
            let flare = Piece::Impact {
                normal: None,
                attached: None,
                at: to,
                missed: false,
                impact: Impact::Flare,
                lodged: None,
            };
            self.part(flare, at_ms + RIDER_AFTER_MS, impact_ms, aim.hit);
            if let Some(part) = self.parts.last_mut() {
                part.family = rider;
            }
        }
    }

    /// A blow at each target: its swing starts at `start_ms` (the attacker's wind-up) and meets
    /// the target `BLOW_AT_MS` later, as the attacker's lunge or its model's clip reaches out.
    fn blows(&mut self, start_ms: f64) {
        let Some((_, actor)) = self.staged.actor.clone() else {
            return;
        };
        let at_ms = start_ms + BLOW_AT_MS;
        for aim in self.staged.aims.clone() {
            let hold_ms = self.timing.hold_ms;
            let to = chest(&aim.place);
            // A modelled attacker's blow is at its weapon hand's reach. One struck from beyond
            // reach (a spell's hand, a feature on a far target) comes down at its target, from a
            // step before it.
            let (from, at) = match level_direction(chest(&actor), Some(to)) {
                Some(toward) if horizontal(chest(&actor), to) > BLOW_REACH_M => {
                    let before = [
                        to[0] - toward[0] * FAR_BLOW_STEP_M,
                        to[1],
                        to[2] - toward[1] * FAR_BLOW_STEP_M,
                    ];
                    (before, before)
                }
                _ => (chest(&actor), actor.hand.unwrap_or_else(|| chest(&actor))),
            };
            self.part(
                Piece::Blow {
                    from,
                    at,
                    to,
                    form: self.staged.look.form,
                    contact_ms: at_ms,
                    modelled: false,
                    clash: None,
                },
                start_ms,
                at_ms - start_ms + hold_ms,
                aim.hit,
            );
            if aim.hit == Some(false) {
                self.landed(LandingKind::Strike, Some(&aim), at_ms, chest(&aim.place));
            } else {
                self.land(&aim, chest(&aim.place), false, at_ms);
            }
        }
    }

    fn area(&mut self, start_ms: f64, launch_ms: f64) {
        let Some(area) = self.staged.area.clone() else {
            return self.on_creatures(launch_ms);
        };
        let actor = self.staged.actor.as_ref().map(|(_, place)| *place);
        let from = actor.map_or(area.origin, |place| place.base);
        let mut toward = level_direction(from, area.middle())
            .or_else(|| level_direction(area.origin, area.middle()));
        let form = self.staged.look.form;
        if form == Form::Line
            && let Some(aim) = self.staged.aims.iter().max_by(|a, b| {
                distance(from, a.place.base).total_cmp(&distance(from, b.place.base))
            })
        {
            toward = level_direction(from, Some(aim.place.base)).or(toward);
        }
        let mut burst_ms = launch_ms;
        // A burst away from its caster is sent there first (Fireball's bead).
        if let (Form::Burst, Some(actor)) = (form, actor)
            && distance(actor.base, area.origin) > area.square_m
            && self.timing.speed_mps > 0.0
        {
            let from = hand(&actor);
            let flight = Flight {
                from,
                to: area.origin,
                arc_m: distance(from, area.origin) * 0.12,
            };
            let flown_ms = self.travel_ms(flight.length_m());
            let travel = Piece::Travel {
                flight,
                form: Form::Bolt,
                model: None,
            };
            self.part(travel, launch_ms, flown_ms, None);
            burst_ms += flown_ms;
        }
        // A caster glows as it casts; a zone is left, and a breath leaves the mouth.
        if let Some(actor) = actor
            && !matches!(form, Form::Zone | Form::Breath)
        {
            let glow = Piece::On {
                place: actor,
                form: Form::Glow,
            };
            self.part(glow, start_ms, launch_ms - start_ms + CAST_GLOW_MS, None);
        }
        let hold_ms = self.timing.hold_ms + self.timing.fade_ms;
        let origin = area.origin;
        let burning = form == Form::Burst && self.staged.look.recipe.ends_with("/fire");
        if burning {
            let mut floor = origin;
            floor[1] += 0.036 - area.view.origin_h_m;
            let radius = area.view.size_ft as f32 / FEET_PER_SQUARE * area.square_m;
            self.part(
                Piece::Scorch(floor, radius),
                burst_ms + AREA_FLASH_AFTER_MS,
                5100.,
                None,
            );
        }
        let mut path = Vec::new();
        let mut victims = Vec::new();
        if form == Form::Line
            && let Some(actor) = actor
        {
            path.push(hand(&actor));
            let mut aims: Vec<_> = self.staged.aims.iter().collect();
            aims.sort_by(|a, b| {
                distance(chest(&a.place), actor.base)
                    .total_cmp(&distance(chest(&b.place), actor.base))
            });
            for aim in aims {
                path.push(chest(&aim.place));
                victims.push(aim.id.clone());
            }
        } else if burning {
            // These points stay on the ground when the target flinches or falls.
            path.extend(
                self.staged
                    .aims
                    .iter()
                    .filter(|a| a.hit != Some(false))
                    .map(|a| a.place.base),
            );
        }
        self.part(
            Piece::Area {
                area,
                form,
                toward,
                path,
                victims,
            },
            burst_ms,
            if form == Form::Line && self.staged.look.recipe.ends_with("/lightning") {
                445.
            } else {
                hold_ms
            },
            None,
        );
        let targets = self.staged.aims.len() as u32;
        self.landed(LandingKind::Release { targets }, None, burst_ms, origin);
        for aim in self.staged.aims.clone() {
            let at_ms = burst_ms + AREA_FLASH_AFTER_MS;
            if form == Form::Line && self.staged.look.recipe.ends_with("/lightning") {
                let at = chest(&aim.place);
                self.part(
                    Piece::Impact {
                        normal: None,
                        attached: Some(aim.id.clone()),
                        at,
                        missed: false,
                        impact: Impact::Flare,
                        lodged: None,
                    },
                    at_ms,
                    570.,
                    aim.hit,
                );
            }
            self.landed(LandingKind::Strike, Some(&aim), at_ms, chest(&aim.place));
            self.flashes.push(Flash {
                gain: if burning {
                    0.19
                } else if form == Form::Line && self.staged.look.recipe.ends_with("/lightning") {
                    0.18
                } else {
                    1.
                },
                id: aim.id,
                at_ms,
                family: self.staged.family,
            });
        }
    }

    fn on_creatures(&mut self, launch_ms: f64) {
        let form = self.staged.look.form;
        let places: Vec<Place> = if form == Form::Glow || self.staged.aims.is_empty() {
            self.staged.actor.iter().map(|(_, place)| *place).collect()
        } else {
            for aim in self.staged.aims.clone() {
                self.landed(LandingKind::On, Some(&aim), launch_ms, chest(&aim.place));
            }
            self.staged.aims.iter().map(|aim| aim.place).collect()
        };
        let hold_ms = self.timing.hold_ms + self.timing.fade_ms;
        for place in places {
            self.part(Piece::On { place, form }, launch_ms, hold_ms, None);
        }
    }

    fn at_points(&mut self, launch_ms: f64) {
        let form = self.staged.look.form;
        let hold_ms = self.timing.hold_ms + self.timing.fade_ms;
        let actor = self.staged.actor.as_ref().map(|(_, place)| *place);
        let height_m = actor.map_or(1.7, |place| place.height_m);
        let point = |base: [f32; 3]| Place {
            base,
            eye: [base[0], base[1] + height_m * 0.75, base[2]],
            height_m,
            hand: None,
            chest: None,
        };
        let points: Vec<Place> = [self.staged.from, self.staged.to]
            .into_iter()
            .flatten()
            .map(point)
            .collect();
        let points = if points.is_empty() {
            actor.into_iter().collect()
        } else {
            points
        };
        for (index, place) in points.into_iter().enumerate() {
            // A teleport vanishes before it appears.
            let at_ms = launch_ms + index as f64 * self.timing.impact_ms * 0.5;
            self.part(Piece::On { place, form }, at_ms, hold_ms, None);
        }
    }
}

/// The creator drives the same timed projectile and impact pieces as live
/// play. Its inspection clock is independent of the scene and the simulation.
#[derive(Clone, Copy)]
pub struct ShotPreview {
    pub flight: Flight,
    pub model: Option<Model>,
    pub seconds: f32,
    pub previous: f32,
}

impl ShotPreview {
    pub const DURATION: f32 = 0.44;

    pub fn emit(self, frame: &mut VfxFrame, family: u32) {
        self.emit_exposed(frame, family, 0.0);
    }

    pub fn emit_exposed(self, frame: &mut VfxFrame, family: u32, exposure_share: f32) {
        let t = self.seconds;
        let impact = t >= Self::DURATION;
        if !(0.0..Self::DURATION + 0.54).contains(&t) {
            return;
        }
        let physical = self.model.is_some();
        let piece = if impact {
            Piece::Impact {
                normal: None,
                at: self.flight.to,
                attached: None,
                missed: false,
                lodged: None,
                impact: if physical {
                    Impact::Puncture
                } else {
                    Impact::Flare
                },
            }
        } else {
            Piece::Travel {
                flight: self.flight,
                form: if physical { Form::Missile } else { Form::Bolt },
                model: self.model,
            }
        };
        let landing = f64::from(Self::DURATION) * 1000.0;
        let part = Part {
            seq: 0,
            recipe: String::new(),
            family,
            seed: 0.617,
            piece,
            start_ms: if impact { landing } else { 0.0 },
            end_ms: if impact { landing + 540.0 } else { landing },
            fade_ms: if impact { 350.0 } else { 42.0 },
            size_m: 0.24,
            hit: Some(true),
            shown_ms: None,
        };
        draw(
            &part,
            f64::from(t) * 1000.0,
            f64::from(self.previous) * 1000.0,
            exposure_share,
            frame,
            [0.; 3],
        );
    }
}

/// Arc-length limited comet with a glowing centre, two orbiting filaments and
/// a satellite on each. Following the actual parabola keeps the wake attached.
fn magic_flight(
    out: &mut Vec<VfxVertex>,
    flight: &Flight,
    now: f32,
    open: f32,
    size: f32,
    paint: Paint,
) {
    let head = flight.at(now);
    let reach = now.min(0.38).min(1.65 / flight.length_m().max(0.001));
    let path: [[f32; 3]; 13] =
        std::array::from_fn(|i| flight.at(now - reach * (1.0 - i as f32 / 12.0)));
    let glow = |mask, gain| Paint {
        mask,
        strength: paint.strength * gain,
        ..paint
    };
    if reach > 0.001 {
        ribbon(out, &path, size * 0.58, &glow(Mask::Trail, 0.71));
        let tangent = flight.direction(now);
        let right = unit(cross(tangent, [0.0, 1.0, 0.0])).unwrap_or([1.0, 0.0, 0.0]);
        let up = cross(right, tangent);
        for sign in [-1.0, 1.0] {
            let filament: [[f32; 3]; 25] = std::array::from_fn(|i| {
                let u = i as f32 / 24.0;
                let centre = flight.at(now - reach * (1.0 - u));
                let angle = u * 9.7 - 12.0 * now + paint.seed * 3.4;
                let radius = sign * size * 0.52 * (1.0 - u * u) * (reach * 8.0).min(1.0);
                let (sin, cos) = angle.sin_cos();
                std::array::from_fn(|axis| {
                    centre[axis] + radius * (sin * up[axis] + cos * right[axis])
                })
            });
            ribbon(out, &filament, size * 0.122, &glow(Mask::Trail, 0.66));
            billboard(out, filament[14], size * 0.25, &glow(Mask::Disc, 0.49));
        }
    }
    let opened = flight.at(open);
    exposed_billboard(out, head, opened, size * 1.19, &glow(Mask::Disc, 0.89));
    exposed_billboard(out, head, opened, size * 0.51, &glow(Mask::Mark, 0.58));
}

fn draw(
    part: &Part,
    now_ms: f64,
    before_ms: f64,
    exposure_share: f32,
    frame: &mut VfxFrame,
    eye: [f32; 3],
) {
    let (life, strength) = part.life(now_ms);
    let paint = |mask: Mask, life: f32| Paint {
        family: part.family,
        mask,
        life,
        seed: part.seed,
        strength,
    };
    match &part.piece {
        Piece::Travel {
            flight,
            form,
            model,
        } => {
            let share = |at_ms: f64| {
                ((at_ms - part.start_ms) / (part.end_ms - part.start_ms).max(1.0)) as f32
            };
            let now = share(now_ms);
            // The page shutter is expressed in frame intervals. Using this
            // piece's actual elapsed time respects slow playback and pauses.
            let dt = now_ms - before_ms;
            let shutter = if (0.0..80.0).contains(&dt) {
                (dt * f64::from(exposure_share)).clamp(0.0, 60.0)
            } else {
                0.0
            };
            let open = share((now_ms - shutter).max(part.start_ms));
            match (form, model) {
                (Form::Missile, Some(model)) => {
                    let elapsed = now_ms - part.start_ms;
                    add_missile(
                        &mut frame.missiles,
                        *model,
                        flight.at(now),
                        flight.direction(now),
                        spin_at(*model, elapsed),
                    );
                    let mut before = Vec::new();
                    let then = share(before_ms.max(part.start_ms));
                    add_missile(
                        &mut before,
                        *model,
                        flight.at(then),
                        flight.direction(then),
                        spin_at(*model, (before_ms - part.start_ms).max(0.0)),
                    );
                    // A model has the same vertices wherever it is, so the two line up.
                    frame.missiles_before.extend(
                        before
                            .iter()
                            .map(|vertex| [vertex[0], vertex[1], vertex[2]]),
                    );
                    let mut streak = paint(Mask::Trail, now);
                    if let Some(offset) = tail_offset(*model) {
                        // Thin air wake, only behind the vanes. A line to the
                        // centre of an arcing missile would cut across its shape.
                        let at = flight.at(now);
                        let dir = flight.direction(now);
                        let behind = |d: f32| {
                            std::array::from_fn(|axis| at[axis] + dir[axis] * (offset - d))
                        };
                        let reach = (now * flight.length_m()).min(0.41);
                        streak.strength *= 0.082;
                        beam(&mut frame.quads, behind(reach), behind(0.0), 0.012, &streak);
                    } else {
                        let reach = MISSILE_STREAK_SHARE
                            .min(MISSILE_STREAK_MOST_M / flight.length_m().max(f32::EPSILON));
                        streak.strength *= MISSILE_STREAK_STRENGTH;
                        beam(
                            &mut frame.quads,
                            flight.at((now - reach).max(0.0)),
                            flight.at(now),
                            MISSILE_STREAK_M,
                            &streak,
                        );
                    }
                }
                (Form::Bolt | Form::Darts, _) => {
                    let mut trail = paint(Mask::Trail, now);
                    let mut radius = part.size_m;
                    if part.recipe.starts_with("spell:") {
                        radius = radius.max(if *form == Form::Darts { 0.105 } else { 0.18 });
                        trail.strength = 1.;
                        if part.recipe.ends_with("/fire") {
                            sorcery::fireball(&mut frame.quads, flight, now, open, trail);
                            return;
                        }
                        sorcery::wake(&mut frame.quads, flight, now, open, radius, trail);
                    }
                    magic_flight(&mut frame.quads, flight, now, open, radius, trail);
                }
                (Form::Beam, _) if part.recipe.ends_with("/frost") => {
                    sorcery::frost_ray(
                        &mut frame.quads,
                        flight.from,
                        flight.at(now),
                        Paint {
                            strength: 1.,
                            life: now * 0.47,
                            ..paint(Mask::Beam, now)
                        },
                    );
                }
                (Form::Beam, _) => {
                    beam(
                        &mut frame.quads,
                        flight.from,
                        flight.at(now),
                        part.size_m,
                        &paint(Mask::Beam, now),
                    );
                }
                (Form::Chain, _) => {
                    beam(
                        &mut frame.quads,
                        flight.from,
                        flight.at(now),
                        part.size_m * 1.6,
                        &paint(Mask::Chain, now),
                    );
                    exposed_billboard(
                        &mut frame.quads,
                        flight.at(now),
                        flight.at(open),
                        part.size_m * 2.0,
                        &paint(Mask::Disc, now),
                    );
                }
                _ => {
                    let head = flight.at(now);
                    let tail = flight.at((now - 0.25).max(0.0));
                    let size = part.size_m;
                    beam(
                        &mut frame.quads,
                        tail,
                        head,
                        size * 0.6,
                        &paint(Mask::Trail, now),
                    );
                    exposed_billboard(
                        &mut frame.quads,
                        head,
                        flight.at(open),
                        size,
                        &paint(Mask::Disc, now),
                    );
                }
            }
        }
        Piece::Held {
            from,
            to,
            form: Form::Beam,
        } if part.recipe.ends_with("/frost") => {
            sorcery::frost_ray(
                &mut frame.quads,
                *from,
                *to,
                Paint {
                    strength: 1. - smoothstep(0.38, 1., life),
                    ..paint(Mask::Beam, 0.47 + life)
                },
            );
        }
        Piece::Held { from, to, form } => {
            let (mask, width) = if *form == Form::Chain {
                (Mask::Chain, 1.9)
            } else {
                (Mask::Beam, 1.2)
            };
            beam(
                &mut frame.quads,
                *from,
                *to,
                part.size_m * width,
                &paint(mask, life),
            );
        }
        Piece::Impact {
            at,
            missed,
            impact,
            normal,
            ..
        } if *impact != Impact::Flare => {
            draw_strike(
                frame,
                (*at, *normal),
                *missed,
                *impact,
                now_ms - part.start_ms,
                &paint,
                life,
            );
        }
        Piece::Scorch(at, radius) => {
            let strength = smoothstep(0., 0.06, life) * (1. - smoothstep(0.49, 1., life));
            ring(
                &mut frame.quads,
                *at,
                *radius,
                &Paint {
                    strength,
                    ..paint(Mask::Char, life)
                },
            );
        }
        Piece::Impact { at, missed, .. } => {
            if part.recipe.starts_with("spell:") {
                let p = paint(Mask::Disc, life);
                if part.recipe.ends_with("/fire") {
                    let view = unit(std::array::from_fn(|k| eye[k] - at[k])).unwrap_or_default();
                    let front = if *missed {
                        *at
                    } else {
                        std::array::from_fn(|k| at[k] + 0.32 * view[k])
                    };
                    let mut contact = front;
                    if !*missed {
                        contact[1] -= 0.14 * smoothstep(0., 0.20, life);
                    }
                    sorcery::detonate(&mut frame.quads, contact, *missed, p);
                } else if part.recipe.ends_with("/lightning") {
                    sorcery::spark_contact(&mut frame.quads, *at, p);
                    let flash = 1. - smoothstep(0.04, 0.72, life);
                    billboard(
                        &mut frame.quads,
                        *at,
                        0.34,
                        &Paint {
                            mask: Mask::Star,
                            strength: flash,
                            ..p
                        },
                    );
                    billboard(
                        &mut frame.quads,
                        *at,
                        0.65,
                        &Paint {
                            mask: Mask::Radiance,
                            strength: flash,
                            ..p
                        },
                    );
                } else {
                    sorcery::bloom(&mut frame.quads, *at, *missed, p);
                }
                return;
            }
            let size = if *missed { 0.35 } else { 0.55 };
            billboard(
                &mut frame.quads,
                *at,
                size * (0.6 + life * 0.6),
                &paint(Mask::Disc, life),
            );
            if *missed {
                let floor = [at[0], at[1] + 0.02, at[2]];
                ring(
                    &mut frame.quads,
                    floor,
                    0.6 * life + 0.1,
                    &paint(Mask::Ring, life),
                );
            }
        }
        Piece::Area {
            area,
            form,
            toward,
            path,
            ..
        } => {
            if *form == Form::Line && part.recipe.ends_with("/lightning") {
                sorcery::storm(
                    &mut frame.quads,
                    area,
                    *toward,
                    path,
                    eye,
                    Paint {
                        strength: 1. - smoothstep(0.60, 1., life),
                        ..paint(Mask::Beam, life)
                    },
                    false,
                );
            } else {
                if *form != Form::Burst || !part.recipe.starts_with("spell:") {
                    draw_area(frame, area, *form, *toward, &paint, life);
                }
                if *form == Form::Burst && part.recipe.ends_with("/fire") {
                    sorcery::fire_burst(
                        &mut frame.quads,
                        area,
                        path,
                        now_ms - part.start_ms,
                        paint(Mask::Combustion, life),
                    );
                } else if *form == Form::Burst && part.recipe.starts_with("spell:") {
                    sorcery::storm(
                        &mut frame.quads,
                        area,
                        None,
                        &[],
                        eye,
                        paint(Mask::Disc, life),
                        part.recipe.ends_with("/acid"),
                    );
                }
            }
        }
        Piece::Blow {
            from,
            at,
            to,
            form,
            contact_ms,
            modelled,
            clash,
        } => {
            let since_ms = now_ms - contact_ms;
            if !modelled {
                draw_blow(frame, [*from, *at, *to], *form, since_ms, part.hit, &paint);
            } else if let Some(point) = clash
                && since_ms >= 0.
            {
                if since_ms < 106. {
                    let t = (since_ms / 106.) as f32;
                    let mut star = paint(Mask::Star, t);
                    star.strength *= (1. - t) * 1.6;
                    billboard(&mut frame.quads, *point, 0.28 + 0.10 * t, &star);
                }
                draw_sparks(&mut frame.quads, *point, since_ms, 11, None, &paint);
            }
        }
        Piece::On {
            form: Form::Glow, ..
        } if part.recipe.starts_with("spell:") => {}
        Piece::On {
            place,
            form: Form::Pillar,
        } if part.recipe.ends_with("/psychic") => {
            let mut at = chest(place);
            at[1] += place.height_m * 0.19;
            let p = paint(Mask::Shockfront, life);
            for i in 0..3 {
                let t = (life * 1.4 + i as f32 / 3.).fract();
                billboard(
                    &mut frame.quads,
                    at,
                    0.22 + t * 0.93,
                    &Paint {
                        strength: p.strength * (1. - t),
                        ..p
                    },
                );
            }
            ring(
                &mut frame.quads,
                [place.base[0], place.base[1] + FLOOR_LIFT_M, place.base[2]],
                0.95,
                &paint(Mask::Mandala, life),
            );
        }
        Piece::On { place, form } => draw_on(frame, place, *form, &paint, life),
    }
}

/// The mark a weapon's hit strikes as (`draw_strike`); `None` for a flare.
fn impact_mask(impact: Impact) -> Option<Mask> {
    match impact {
        Impact::Flare => None,
        Impact::Cut => Some(Mask::Cut),
        Impact::Puncture => Some(Mask::Puncture),
        Impact::Shock => Some(Mask::Shock),
    }
}

/// How far a swing's head has run round its arc `since_ms` after its contact (negative before
/// it): from 0 `SMEAR_LEAD_MS` before the contact, speeding up into `SWING_CONTACT_SHARE` at it,
/// then easing out to 1 over `SMEAR_FOLLOW_MS` of follow-through.
fn swung_at(since_ms: f64) -> f32 {
    let contact = SWING_CONTACT_SHARE;
    if since_ms <= 0.0 {
        let share = (1.0 + since_ms / SMEAR_LEAD_MS).clamp(0.0, 1.0) as f32;
        contact * share * share
    } else {
        let share = (since_ms / SMEAR_FOLLOW_MS).clamp(0.0, 1.0) as f32;
        contact + (1.0 - contact) * (1.0 - (1.0 - share) * (1.0 - share))
    }
}

/// How far a smear has dissolved `since_ms` after its contact, 0 to 1.
fn dissolved_at(since_ms: f64) -> f32 {
    ((since_ms - SMEAR_FOLLOW_MS * 0.5) / SMEAR_DISSOLVE_MS).clamp(0.0, 1.0) as f32
}

/// A melee blow of `form` by an attacker whose chest is at `from`, its weapon hand at `at` as
/// it meets the chest `to`, `since_ms` after that contact (negative before it). A swing is a
/// short smear following its weapon round its arc over the contact, thin at its tail and bright
/// at its edge, gone a moment after; a stab a short streak arriving at the chest with a glint;
/// a claw three rakes across it. A miss (`hit` false) is a fainter whiff past its target; its
/// sparks are its impact's, which a miss has none of.
fn draw_blow(
    frame: &mut VfxFrame,
    [from, at, to]: [[f32; 3]; 3],
    form: Form,
    since_ms: f64,
    hit: Option<bool>,
    paint: &dyn Fn(Mask, f32) -> Paint,
) {
    let quads = &mut frame.quads;
    let missed = hit == Some(false);
    let shown = if missed { WHIFF_STRENGTH } else { 1.0 };
    let toward = level_direction(from, Some(to)).unwrap_or([0.0, 1.0]);
    let forward = [toward[0], 0.0, toward[1]];
    let level_side = [toward[1], 0.0, -toward[0]];
    let pivot = [from[0], from[1] + SHOULDER_M, from[2]];
    // The swing turns about the shoulder through the weapon hand at the contact (straight at
    // the target when the hand is not drawn), the blade's middle past it.
    let reach = horizontal(pivot, at);
    let contact_direction = if reach > 0.15 {
        unit([at[0] - pivot[0], at[1] - pivot[1], at[2] - pivot[2]]).unwrap_or(forward)
    } else {
        forward
    };
    let radius = reach.max(SWING_LEAST_REACH_M) + BLADE_M;
    let round = |direction: [f32; 3], sweep: [f32; 3], angle: f32| -> [f32; 3] {
        let (sin, cos) = angle.sin_cos();
        std::array::from_fn(|axis| {
            pivot[axis] + radius * (direction[axis] * cos + sweep[axis] * sin)
        })
    };
    match form {
        Form::Slash => {
            // From high on the weapon side, down and across through the contact.
            let (tilt_sin, tilt_cos) = SLASH_TILT_RAD.sin_cos();
            let tilted = [level_side[0] * tilt_cos, tilt_sin, level_side[2] * tilt_cos];
            let along = dot(tilted, contact_direction);
            let sweep = unit(std::array::from_fn(|axis| {
                tilted[axis] - contact_direction[axis] * along
            }))
            .unwrap_or([0.0, 1.0, 0.0]);
            let point = |share: f32| {
                round(
                    contact_direction,
                    sweep,
                    (SWING_CONTACT_SHARE - share) * SWING_ARC_RAD,
                )
            };
            streak(quads, &point, since_ms, SMEAR_HALF_WIDTH_M, shown, paint);
        }
        Form::Smash => {
            // Over the shoulder from behind, down onto the target in front.
            let point = |share: f32| round(forward, [0.0, 1.0, 0.0], 1.75 - share * 2.3);
            streak(quads, &point, since_ms, SMEAR_HALF_WIDTH_M, shown, paint);
        }
        Form::Thrust => {
            // A short streak driven in at the chest, its point stopping just short of it (or
            // sliding past it, aside, on a miss); never a beam across the gap to the attacker.
            let into = unit([to[0] - at[0], to[1] - at[1], to[2] - at[2]]).unwrap_or(forward);
            let aside = if missed { STAB_ASIDE_M } else { 0.0 };
            let point = std::array::from_fn(|axis| {
                to[axis] - into[axis] * STAB_SHORT_M + level_side[axis] * aside
            });
            let back = |metres: f32| -> [f32; 3] {
                std::array::from_fn(|axis| point[axis] - into[axis] * metres)
            };
            let driven = |since_ms: f64| -> f32 {
                let share = (1.0 + since_ms / STAB_LEAD_MS).clamp(0.0, 1.0) as f32;
                STAB_M * (1.0 - share) * (1.0 - share)
            };
            let head = driven(since_ms);
            let tail = if since_ms < -STAB_LEAD_MS {
                STAB_M
            } else {
                driven(since_ms - STAB_TAIL_MS).min(STAB_M)
            };
            if tail - head > 0.01 {
                let mut stroke = paint(Mask::Trail, 0.0);
                stroke.strength *= shown;
                beam(quads, back(tail), back(head), STAB_HALF_WIDTH_M, &stroke);
            }
            if !missed && (0.0..GLINT_MS).contains(&since_ms) {
                let fading = (since_ms / GLINT_MS) as f32;
                let mut glint = paint(Mask::Disc, fading);
                glint.strength *= 1.0 - fading;
                billboard(quads, point, GLINT_M * (1.0 + fading), &glint);
            }
        }
        Form::Claw => {
            // Three rakes torn down and across the target's chest.
            let down =
                unit([level_side[0] * 0.6, -0.8, level_side[2] * 0.6]).unwrap_or([0.0, -1.0, 0.0]);
            let across = unit(cross(down, forward)).unwrap_or(level_side);
            let aside = if missed { STAB_ASIDE_M } else { 0.0 };
            for rake in [-1.0, 0.0, 1.0] {
                let middle: [f32; 3] = std::array::from_fn(|axis| {
                    to[axis] - forward[axis] * STAB_SHORT_M
                        + across[axis] * (rake * CLAW_GAP_M + aside)
                });
                let point = |share: f32| -> [f32; 3] {
                    std::array::from_fn(|axis| {
                        middle[axis] + down[axis] * CLAW_M * (share - SWING_CONTACT_SHARE)
                    })
                };
                streak(quads, &point, since_ms, CLAW_HALF_WIDTH_M, shown, paint);
            }
        }
        Form::Bite => {
            let met = (1.0 + since_ms / SMEAR_LEAD_MS).clamp(0.0, 1.0) as f32;
            let mut jaws = paint(Mask::Jaws, met);
            jaws.strength *= shown * (1.0 - dissolved_at(since_ms));
            billboard(quads, to, 0.3, &jaws);
        }
        _ => {}
    }
}

/// A swept streak through `point` (0 to 1), from where it had swung to `SMEAR_TAIL_MS` before
/// `since_ms` to where it has swung to then, `half_width` at its head, dissolving after its
/// follow-through; nothing before its lead or once its tail has caught its head.
fn streak(
    quads: &mut Vec<VfxVertex>,
    point: &dyn Fn(f32) -> [f32; 3],
    since_ms: f64,
    half_width: f32,
    shown: f32,
    paint: &dyn Fn(Mask, f32) -> Paint,
) {
    let head = swung_at(since_ms);
    let tail = swung_at(since_ms - SMEAR_TAIL_MS);
    if since_ms <= -SMEAR_LEAD_MS || head - tail <= 0.01 {
        return;
    }
    let points: Vec<[f32; 3]> = (0..SMEAR_POINTS)
        .map(|index| {
            let share = index as f32 / (SMEAR_POINTS - 1) as f32;
            point(tail + (head - tail) * share)
        })
        .collect();
    let mut stroke = paint(Mask::Swing, dissolved_at(since_ms));
    stroke.strength *= shown;
    ribbon(quads, &points, half_width, &stroke);
}

/// A weapon's strike where it landed, `age_ms` into its impact (`impact`, not a flare): on a hit
/// a brief flash, its mark (a cut, a puncture, a shock) opening small and fast, warm sparks
/// flying out under gravity and, for a puncture or a shock, a puff of grit; on a miss only a
/// little dust where it struck the floor.
fn draw_strike(
    frame: &mut VfxFrame,
    (at, normal): ([f32; 3], Option<[f32; 3]>),
    missed: bool,
    impact: Impact,
    age_ms: f64,
    paint: &dyn Fn(Mask, f32) -> Paint,
    life: f32,
) {
    let quads = &mut frame.quads;
    if missed {
        upright(quads, at, 0.26, 0.34, &paint(Mask::Puff, life));
        let mut ripple = paint(Mask::Ring, life);
        ripple.strength *= 0.35;
        ring(
            quads,
            [at[0], at[1] + 0.02, at[2]],
            0.12 + 0.3 * life,
            &ripple,
        );
        return;
    }
    if age_ms < STRIKE_FLASH_MS {
        let fading = (age_ms / STRIKE_FLASH_MS) as f32;
        let mut flash = paint(Mask::Disc, fading);
        flash.strength *= 1.0 - fading;
        billboard(quads, at, STRIKE_FLASH_M * (0.6 + 0.4 * fading), &flash);
    }
    let (mark_m, sparks, puff_m) = match impact {
        Impact::Cut => (0.145, 16, 0.0),
        Impact::Puncture => (0.24, 5, 0.2),
        Impact::Shock | Impact::Flare => (0.36, 4, 0.32),
    };
    if let Some(mask) = impact_mask(impact) {
        let open = (life * 3.0).min(1.0);
        let mut mark = paint(mask, life);
        // Leave a short edge glint at first contact. Long screen-facing
        // crosses float off the body as the defender turns away.
        mark.strength *= if impact == Impact::Cut {
            0.66 * (1.0 - smoothstep(18., 78., age_ms as f32))
        } else {
            1.0 - smoothstep(0.3, 0.7, life)
        };
        billboard(quads, at, mark_m * (0.75 + 0.25 * open), &mark);
    }
    if puff_m > 0.0 {
        let bottom = [at[0], at[1] - puff_m * 0.6, at[2]];
        upright(
            quads,
            bottom,
            puff_m,
            puff_m * 1.4,
            &paint(Mask::Puff, life),
        );
    }
    if normal.is_some() && age_ms < 155. {
        let t = (age_ms / 155.) as f32;
        let mut light = paint(Mask::Contact, t);
        light.strength *= 1. - smoothstep(0.08, 1., t);
        billboard(quads, at, 0.245 + 0.075 * t, &light);
    }
    draw_sparks(quads, at, age_ms, sparks, normal, paint);
}

fn draw_sparks(
    quads: &mut Vec<VfxVertex>,
    at: [f32; 3],
    age_ms: f64,
    sparks: usize,
    normal: Option<[f32; 3]>,
    paint: &dyn Fn(Mask, f32) -> Paint,
) {
    let seconds = (age_ms / 1000.0) as f32;
    if seconds >= SPARK_S {
        return;
    }
    let seed = paint(Mask::Spark, 0.0).seed;
    let tangent = normal.map(|n| {
        let across = unit(cross(n, [0., 1., 0.])).unwrap_or([1., 0., 0.]);
        (n, across, cross(across, n))
    });
    for spark in 0..sparks {
        let turn = (seed * 7.13 + spark as f32 * 0.618).fract() * std::f32::consts::TAU;
        let rise = -0.25 + 1.1 * (seed * 3.7 + spark as f32 * 0.414).fract();
        let speed = SPARK_SPEED_MPS[0]
            + (SPARK_SPEED_MPS[1] - SPARK_SPEED_MPS[0])
                * (seed * 5.3 + spark as f32 * 0.29).fract();
        // A contact sprays along the tangent plane and back toward
        // the attacker. Never spend half the sparks inside the torso.
        let velocity = if let Some((n, across, up)) = tangent {
            let outward = 0.20 + 0.55 * (seed * 8.1 + spark as f32 * 0.497).fract();
            let spread = (1. - outward * outward).sqrt();
            let (s, c) = turn.sin_cos();
            std::array::from_fn(|i| speed * (n[i] * outward + (across[i] * c + up[i] * s) * spread))
        } else {
            [
                turn.sin() * rise.cos() * speed,
                rise.sin() * speed,
                turn.cos() * rise.cos() * speed,
            ]
        };
        let flown = |time: f32| -> [f32; 3] {
            [
                at[0] + velocity[0] * time,
                at[1] + velocity[1] * time - 0.5 * GRAVITY_MPS2 * time * time,
                at[2] + velocity[2] * time,
            ]
        };
        let mut glow = paint(Mask::Spark, seconds / SPARK_S);
        // Leave the contact point visible through the first few frames
        // of recoil. Stagger the tails so they break up as they cool.
        let heat = 1. - seconds / SPARK_S;
        let jitter = (seed * 2.9 + spark as f32 * 0.7548777).fract();
        glow.strength *= heat * (1.15 + 0.65 * jitter);
        // Even when the clock lands exactly on the strike the first
        // shutter interval must have a nonzero length.
        let time = if tangent.is_some() {
            seconds + 0.017 * heat
        } else {
            seconds
        };
        let tail = flown((time - SPARK_STREAK_S * (0.62 + jitter * 0.8)).max(0.0));
        let width = SPARK_HALF_WIDTH_M * (0.63 + heat * (0.65 + 0.62 * jitter));
        beam(quads, tail, flown(time), width, &glow);
    }
}

/// 0 below `low`, 1 above `high`, smooth between.
fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    let share = ((value - low) / (high - low)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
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

/// `vector` scaled to a length of 1; `None` when it has none.
fn unit(vector: [f32; 3]) -> Option<[f32; 3]> {
    let length = dot(vector, vector).sqrt();
    (length > 1e-5).then(|| vector.map(|value| value / length))
}

fn draw_on(
    frame: &mut VfxFrame,
    place: &Place,
    form: Form,
    paint: &dyn Fn(Mask, f32) -> Paint,
    life: f32,
) {
    let [x, y, z] = place.base;
    let height = place.height_m;
    match form {
        Form::Glow => {
            billboard(
                &mut frame.quads,
                [x, y + height * 0.55, z],
                height * 0.6,
                &paint(Mask::Disc, life),
            );
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.7,
                &paint(Mask::Ring, life),
            );
        }
        Form::Pillar => {
            upright(
                &mut frame.quads,
                [x, y, z],
                0.45,
                height + 4.0,
                &paint(Mask::Pillar, life),
            );
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.6,
                &paint(Mask::Ring, life),
            );
        }
        Form::Rise => {
            upright(
                &mut frame.quads,
                [x, y, z],
                0.55,
                height * 1.3,
                &paint(Mask::Motes, life),
            );
            billboard(
                &mut frame.quads,
                [x, y + height * 0.5, z],
                height * 0.45,
                &paint(Mask::Disc, life * 0.5),
            );
        }
        Form::Mark => ring(
            &mut frame.quads,
            [x, y + FLOOR_LIFT_M, z],
            0.57,
            &paint(Mask::Mark, life),
        ),
        Form::Teleport => {
            column(
                &mut frame.quads,
                [x, y, z],
                0.45,
                height * 1.4,
                12,
                &paint(Mask::Column, life),
            );
            billboard(
                &mut frame.quads,
                [x, y + height * 0.5, z],
                height * 0.55,
                &paint(Mask::Disc, life),
            );
        }
        Form::Smite => {
            // A shaft of light striking down, the floor's sigil burning under it.
            upright(
                &mut frame.quads,
                [x, y, z],
                0.38,
                height + 5.0,
                &paint(Mask::Smite, life),
            );
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.85,
                &paint(Mask::Runes, life),
            );
            billboard(
                &mut frame.quads,
                [x, y + height * 0.55, z],
                height * 0.35,
                &paint(Mask::Disc, life),
            );
        }
        Form::Smoke => upright(
            &mut frame.quads,
            [x, y, z],
            0.75,
            height * 1.5,
            &paint(Mask::Smoke, life),
        ),
        Form::Ward => {
            billboard(
                &mut frame.quads,
                [x, y + height * 0.5, z],
                height * 0.62,
                &paint(Mask::Ward, life),
            );
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.75,
                &paint(Mask::Ring, life),
            );
        }
        Form::Summon => {
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.9,
                &paint(Mask::Ring, life),
            );
            column(
                &mut frame.quads,
                [x, y, z],
                0.6,
                height * 1.2,
                14,
                &paint(Mask::Column, life),
            );
        }
        _ => billboard(
            &mut frame.quads,
            [x, y + height * 0.5, z],
            height * 0.5,
            &paint(Mask::Disc, life),
        ),
    }
}

fn draw_area(
    frame: &mut VfxFrame,
    area: &StagedArea,
    form: Form,
    toward: Option<[f32; 2]>,
    paint: &dyn Fn(Mask, f32) -> Paint,
    life: f32,
) {
    let size_m = area.view.size_ft as f32 / FEET_PER_SQUARE * area.square_m;
    let origin = area.origin;
    let floor = [
        origin[0],
        origin[1] - area.view.origin_h_m + FLOOR_LIFT_M,
        origin[2],
    ];
    // How far it has spread: areas open fast, then hold.
    let spread = (life * 4.0).min(1.0);
    let quads = &mut frame.quads;
    match (form, toward) {
        (Form::Burst, _) => {
            billboard(
                quads,
                origin,
                size_m * (0.35 + 0.75 * spread),
                &paint(Mask::Disc, life),
            );
            ring(
                quads,
                floor,
                size_m * (0.2 + 0.9 * spread),
                &paint(Mask::Ring, life),
            );
        }
        (Form::Cone, Some(toward)) => {
            // An SRD cone is as wide at its end as it is long.
            fan(
                quads,
                floor,
                toward,
                size_m * spread,
                0.5_f32.atan(),
                10,
                &paint(Mask::Fan, life),
            );
            for step in 1..=3 {
                let share = step as f32 / 3.0 * spread;
                let at = [
                    floor[0] + toward[0] * size_m * share,
                    floor[1] + 0.8,
                    floor[2] + toward[1] * size_m * share,
                ];
                billboard(
                    quads,
                    at,
                    size_m * 0.25 * share + 0.2,
                    &paint(Mask::Disc, life),
                );
            }
        }
        (Form::Breath, toward) => {
            // A breath rolls out from its source, billowing as it spreads: along a line a
            // rolling stream, over a cone a widening fan, round its source a billowing ring.
            let from = [floor[0], floor[1] + BREATH_HEIGHT_M, floor[2]];
            let reach = size_m * spread;
            match (area.view.shape.as_str(), toward) {
                ("line", Some(toward)) => {
                    let to = [
                        from[0] + toward[0] * reach,
                        from[1],
                        from[2] + toward[1] * reach,
                    ];
                    beam(quads, from, to, 0.55, &paint(Mask::Breath, life));
                }
                (_, Some(toward)) => {
                    fan(
                        quads,
                        from,
                        toward,
                        reach,
                        0.5_f32.atan(),
                        10,
                        &paint(Mask::Breath, life),
                    );
                    for step in 1..=4 {
                        let share = step as f32 / 4.0 * spread;
                        let at = [
                            from[0] + toward[0] * size_m * share,
                            from[1] - 0.2 * share,
                            from[2] + toward[1] * size_m * share,
                        ];
                        billboard(
                            quads,
                            at,
                            size_m * 0.3 * share + 0.25,
                            &paint(Mask::Breath, life),
                        );
                    }
                }
                (_, None) => {
                    billboard(
                        quads,
                        from,
                        size_m * (0.4 + 0.7 * spread),
                        &paint(Mask::Breath, life),
                    );
                    ring(quads, floor, size_m * spread, &paint(Mask::Ring, life));
                }
            }
        }
        (Form::Line, Some(toward)) => {
            let from = [floor[0], floor[1] + 1.0, floor[2]];
            let reach = size_m * spread;
            let to = [
                from[0] + toward[0] * reach,
                from[1],
                from[2] + toward[1] * reach,
            ];
            beam(quads, from, to, 0.35, &paint(Mask::Beam, life));
        }
        (Form::Column, _) => {
            let height = (size_m * COLUMN_RADII).min(COLUMN_MOST_M);
            column(
                quads,
                floor,
                size_m,
                height * spread,
                20,
                &paint(Mask::Column, life),
            );
            ring(quads, floor, size_m, &paint(Mask::Ring, life));
        }
        (Form::Aura, _) => {
            let radius = size_m + area.square_m * 0.5;
            ring(quads, floor, radius, &paint(Mask::Ring, 0.5 + life * 0.5));
            column(quads, floor, radius, 1.2, 24, &paint(Mask::Column, life));
        }
        (Form::Cube | Form::Wall, _) => {
            if let Some((low, high)) = area.bounds() {
                let height = size_m.max(WALL_HEIGHT_M) * spread;
                if form == Form::Cube {
                    cube(
                        quads,
                        low,
                        [high[0], low[1] + height, high[2]],
                        &paint(Mask::Fill, life),
                    );
                } else {
                    let (from, to) = wall_ends(area, low, high);
                    wall(quads, from, to, height, &paint(Mask::Wall, life));
                }
            }
        }
        _ => {}
    }
    // Every form also lights the squares the rules put in the area.
    let half = area.square_m * 0.5 - SQUARE_INSET_M;
    let fill = Paint {
        strength: paint(Mask::Fill, life).strength * SQUARE_STRENGTH,
        ..paint(Mask::Fill, life)
    };
    for point in &area.squares {
        let [x, y, z] = [point[0], point[1] + FLOOR_LIFT_M, point[2]];
        decal(
            quads,
            [
                [x - half, y, z - half],
                [x + half, y, z - half],
                [x + half, y, z + half],
                [x - half, y, z + half],
            ],
            &fill,
        );
    }
}

/// A wall's two ends along the longer side of its squares' bounds, on the lowest floor.
fn wall_ends(area: &StagedArea, low: [f32; 3], high: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let half = area.square_m * 0.5;
    if high[0] - low[0] >= high[2] - low[2] {
        let z = (low[2] + high[2]) * 0.5;
        (
            [low[0] + half * 0.2, low[1], z],
            [high[0] - half * 0.2, low[1], z],
        )
    } else {
        let x = (low[0] + high[0]) * 0.5;
        (
            [x, low[1], low[2] + half * 0.2],
            [x, low[1], high[2] - half * 0.2],
        )
    }
}

/// The level unit direction from `from` to `to`, `None` when they stand together.
/// The level distance from `from` to `to`, in metres.
fn horizontal(from: [f32; 3], to: [f32; 3]) -> f32 {
    (to[0] - from[0]).hypot(to[2] - from[2])
}

fn level_direction(from: [f32; 3], to: Option<[f32; 3]>) -> Option<[f32; 2]> {
    let to = to?;
    let (x, z) = (to[0] - from[0], to[2] - from[2]);
    let length = x.hypot(z);
    (length > 0.3).then(|| [x / length, z / length])
}

/// A creature's hands, where its missiles leave: its model's, or as high as a figure's hands.
fn hand(place: &Place) -> [f32; 3] {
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
fn chest(place: &Place) -> [f32; 3] {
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
fn seed_of(seq: u64, index: usize) -> f32 {
    let mixed = seq
        .wrapping_mul(2_654_435_761)
        .wrapping_add(index as u64 * 40_503)
        % 10_007;
    mixed as f32 / 10_007.0
}

//! Dust kicked up by walking figures, for ambience: a small, soft, low puff at each footfall of
//! every figure walking or running on the grid (a hero or a monster, a rigged model or a
//! sprite), and a heavier one where a figure falls. Rigged actors report skinned sole
//! contacts. Other steps are found from the distance each figure
//! travels between frames (one every `WALK_STEP_M`, `RUN_STEP_M` at a run), alternating to each
//! side of its path, on the grid's floor where it stepped. The puffs never change where or when a
//! figure moves; at most `MOST_PUFFS` live at once. Each walk is logged once as
//! `feel:footsteps`. Kept free of the GPU, so the steps are tested natively.
use std::collections::{BTreeMap, VecDeque};

use crate::figures::Pose;
use crate::vfx_shapes::{Mask, Paint, VfxVertex, upright};
use crate::wire::{CreatureSize, GridView, VfxLogEntry, VfxPhase};

/// The effect family the puffs are drawn in: the physical grit, earthen in the shader's puff.
pub const FOOTSTEP_FAMILY: &str = "physical";
/// The log recipe of a walk's steps.
pub const FOOTSTEPS_RECIPE: &str = "feel:footsteps";
/// The most puffs alive at once; a new one replaces the oldest.
pub const MOST_PUFFS: usize = 48;
/// Metres between footfalls walking and running.
pub const WALK_STEP_M: f32 = 0.7;
pub const RUN_STEP_M: f32 = 1.0;
/// How far each foot falls to the side of the path, in metres.
pub const FOOT_ASIDE_M: f32 = 0.12;
/// Faster than this (metres a second, level) a figure runs.
const RUN_MPS: f32 = 2.5;
/// A move farther than this in one frame is a teleport or a placement, not a walk (metres).
const LEAP_M: f32 = 2.5;
/// A walker's first footfall comes after this share of a step, so a walk starts with dust.
const FIRST_STEP_SHARE: f32 = 0.5;
/// A puff's half width and height at a Medium walker's step, in metres (under knee height).
const PUFF_HALF_WIDTH_M: f32 = 0.16;
const PUFF_HEIGHT_M: f32 = 0.22;
/// How long a puff lasts walking and from a heavy landing, in milliseconds.
const PUFF_MS: f64 = 700.0;
const LANDING_MS: f64 = 900.0;
/// A puff's strength at full scene strength: very faint, ambience rather than an effect.
const PUFF_STRENGTH: f32 = 0.22;
/// The most any puff shows, whatever the scene asks.
const MOST_STRENGTH: f32 = 0.25;
/// A run's puffs and a landing's, as many times a walk's size.
const RUN_SCALE: f32 = 1.25;
const LANDING_SCALE: f32 = 1.6;
/// How far a puff drifts back along the walk and up over its life, in metres.
const DRIFT_BACK_M: f32 = 0.12;
const DRIFT_UP_M: f32 = 0.06;
/// A puff stands this far into the floor, so its soft foot meets it.
const SINK_M: f32 = 0.03;
/// How quickly a puff rises to its strength, as a share of its life.
const FADE_IN_SHARE: f32 = 0.15;

/// One figure as it stands this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Walker<'a> {
    pub id: &'a str,
    /// The middle of its space on the floor (lifted by a sprite's hop).
    pub base: [f32; 3],
    pub size: CreatureSize,
    pub pose: Pose,
    /// A rigged route reports real contacts through `plant` after posing.
    pub measured_since: Option<f64>,
}

/// One puff of dust.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Puff {
    /// Its foot, on the floor.
    pub at: [f32; 3],
    /// The level unit direction the walker was going, which it drifts back from.
    pub going: [f32; 2],
    pub born_ms: f64,
    pub life_ms: f64,
    /// Its size as a share of a Medium walker's step puff.
    pub scale: f32,
    /// Its strength, 0 to `MOST_STRENGTH`.
    pub strength: f32,
    pub seed: f32,
}

/// What is followed of one figure between frames.
#[derive(Clone, Debug, PartialEq)]
struct Track {
    last: [f32; 3],
    last_ms: f64,
    pose: Pose,
    /// Metres walked since its last footfall.
    since_step_m: f32,
    /// Which side its next foot falls on, -1 or 1.
    side: f32,
    /// The walk under way: when it started and its footfalls so far.
    walk: Option<(f64, u32)>,
}

/// The puffs alive and each figure's footing.
#[derive(Clone, Debug, PartialEq)]
pub struct Footsteps {
    puffs: VecDeque<Puff>,
    tracks: BTreeMap<String, Track>,
    grid: Option<GridView>,
    /// The scene's strength (`footsteps.strength`), 0 to 1: half on grass.
    strength: f32,
    made: u64,
}

impl Default for Footsteps {
    fn default() -> Self {
        Self {
            puffs: VecDeque::new(),
            tracks: BTreeMap::new(),
            grid: None,
            strength: 1.0,
            made: 0,
        }
    }
}

impl Footsteps {
    pub fn clear(&mut self) {
        self.tracks.clear();
        self.puffs.clear();
    }

    /// Puts the steps on `grid`'s floor.
    pub fn set_grid(&mut self, grid: &GridView) {
        self.grid = Some(grid.clone());
    }

    /// Sets the scene's strength, 0 (no dust) to 1.
    pub fn set_strength(&mut self, strength: f32) {
        self.strength = strength.clamp(0.0, 1.0);
    }

    /// The puffs alive.
    pub fn puffs(&self) -> impl Iterator<Item = &Puff> {
        self.puffs.iter()
    }

    /// Follows `walkers` to where they stand at `now_ms`: a puff at each footfall since the last
    /// frame and where a figure fell; forgets the figures gone and the puffs ended. Returns a
    /// `feel:footsteps` entry for each walk that ended with footfalls.
    pub fn follow(&mut self, walkers: &[Walker<'_>], now_ms: f64) -> Vec<VfxLogEntry> {
        let mut log = Vec::new();
        let mut kept = BTreeMap::new();
        for walker in walkers {
            let mut track = self.tracks.remove(walker.id).unwrap_or(Track {
                last: walker.base,
                last_ms: now_ms,
                pose: walker.pose,
                since_step_m: 0.0,
                side: 1.0,
                walk: None,
            });
            self.step(walker, &mut track, now_ms, &mut log);
            kept.insert(walker.id.to_owned(), track);
        }
        self.tracks = kept;
        self.puffs
            .retain(|puff| now_ms < puff.born_ms + puff.life_ms);
        log
    }

    fn step(
        &mut self,
        walker: &Walker<'_>,
        track: &mut Track,
        now_ms: f64,
        log: &mut Vec<VfxLogEntry>,
    ) {
        let (dx, dz) = (
            walker.base[0] - track.last[0],
            walker.base[2] - track.last[2],
        );
        let moved = dx.hypot(dz);
        let elapsed_s = ((now_ms - track.last_ms) / 1000.0) as f32;
        let fell = track.pose == Pose::Standing && walker.pose != Pose::Standing;
        if fell {
            let going = level_unit(dx, dz).unwrap_or([0.0, 1.0]);
            self.puff(
                walker.base,
                going,
                LANDING_SCALE,
                LANDING_MS,
                walker,
                now_ms,
            );
        }
        if let Some(start) = walker.measured_since
            && walker.pose == Pose::Standing
        {
            if track.walk.is_none_or(|(prior, _)| prior != start) {
                track.walk = Some((start, 0));
            }
        } else if moved > 1e-3
            && moved <= LEAP_M
            && elapsed_s > 0.0
            && walker.pose == Pose::Standing
        {
            let going = [dx / moved, dz / moved];
            let running = moved / elapsed_s > RUN_MPS;
            let spacing = if running { RUN_STEP_M } else { WALK_STEP_M };
            let (started_ms, mut steps) = track.walk.unwrap_or((track.last_ms, 0));
            if track.walk.is_none() {
                track.since_step_m = spacing * (1.0 - FIRST_STEP_SHARE);
            }
            track.since_step_m += moved;
            while track.since_step_m >= spacing {
                track.since_step_m -= spacing;
                // The footfall is behind where the walker is now by what it walked since.
                let back = track.since_step_m.min(moved);
                let aside = [going[1] * track.side, -going[0] * track.side];
                let at = [
                    walker.base[0] - going[0] * back + aside[0] * FOOT_ASIDE_M,
                    walker.base[1],
                    walker.base[2] - going[1] * back + aside[1] * FOOT_ASIDE_M,
                ];
                let scale = if running { RUN_SCALE } else { 1.0 };
                self.puff(at, going, scale, PUFF_MS, walker, now_ms);
                track.side = -track.side;
                steps += 1;
            }
            track.walk = Some((started_ms, steps));
        } else if let Some((started_ms, steps)) = track.walk.take() {
            track.since_step_m = 0.0;
            if steps > 0 {
                log.push(VfxLogEntry {
                    seq: 0,
                    recipe: FOOTSTEPS_RECIPE.to_owned(),
                    part: format!(
                        "walker:{}/steps:{steps}/strength:{:.2}",
                        walker.id,
                        self.puff_strength(walker.size)
                    ),
                    phase: VfxPhase::Start,
                    at_ms: started_ms,
                    duration_ms: track.last_ms - started_ms,
                    hit: None,
                    play_ms: None,
                });
            }
        }
        track.last = walker.base;
        track.last_ms = now_ms;
        track.pose = walker.pose;
    }

    /// A rig already supplies a draped floor height and exact landing point.
    pub fn plant(&mut self, walker: &Walker<'_>, heading: f32, running: bool, now_ms: f64) {
        if let Some(track) = self.tracks.get_mut(walker.id)
            && let Some((_, steps)) = &mut track.walk
        {
            *steps += 1;
        }
        self.puff(
            walker.base,
            [heading.sin(), heading.cos()],
            if running { RUN_SCALE } else { 1. },
            PUFF_MS,
            walker,
            now_ms,
        );
    }

    /// A puff at `at` (its floor found on the grid) by `walker` going `going`.
    fn puff(
        &mut self,
        at: [f32; 3],
        going: [f32; 2],
        scale: f32,
        life_ms: f64,
        walker: &Walker<'_>,
        now_ms: f64,
    ) {
        let strength = self.puff_strength(walker.size);
        if strength <= 0.0 {
            return;
        }
        let floor = if walker.measured_since.is_some() {
            at[1]
        } else {
            self.floor_at(at).unwrap_or(at[1])
        };
        if self.puffs.len() >= MOST_PUFFS {
            self.puffs.pop_front();
        }
        self.made += 1;
        self.puffs.push_back(Puff {
            at: [at[0], floor, at[2]],
            going,
            born_ms: now_ms,
            life_ms,
            scale: scale * size_scale(walker.size),
            strength,
            seed: (self.made.wrapping_mul(2_654_435_761) % 10_007) as f32 / 10_007.0,
        });
    }

    fn puff_strength(&self, size: CreatureSize) -> f32 {
        (PUFF_STRENGTH * self.strength * size_scale(size).sqrt()).min(MOST_STRENGTH)
    }

    /// The grid's floor height under `at`; `None` off the grid or where it has no floor.
    fn floor_at(&self, at: [f32; 3]) -> Option<f32> {
        let grid = self.grid.as_ref()?;
        let col = ((at[0] - grid.origin_m[0]) / grid.square_m).floor();
        let row = ((at[2] - grid.origin_m[2]) / grid.square_m).floor();
        if col < 0.0 || row < 0.0 || col >= f32::from(u16::MAX) || row >= f32::from(u16::MAX) {
            return None;
        }
        grid.height_m(col as u16, row as u16)
    }

    /// Draws the puffs alive at `now_ms` in effect family `family`.
    pub fn draw(&self, quads: &mut Vec<VfxVertex>, family: u32, now_ms: f64) {
        for puff in &self.puffs {
            let life = ((now_ms - puff.born_ms) / puff.life_ms) as f32;
            if !(0.0..1.0).contains(&life) {
                continue;
            }
            let drift = DRIFT_BACK_M * life;
            let bottom = [
                puff.at[0] - puff.going[0] * drift,
                puff.at[1] - SINK_M + DRIFT_UP_M * life,
                puff.at[2] - puff.going[1] * drift,
            ];
            let paint = Paint {
                family,
                mask: Mask::Puff,
                life,
                seed: puff.seed,
                strength: puff.strength * (life / FADE_IN_SHARE).min(1.0),
            };
            let grown = puff.scale * (0.8 + 0.4 * life);
            upright(
                quads,
                bottom,
                PUFF_HALF_WIDTH_M * grown,
                PUFF_HEIGHT_M * grown,
                &paint,
            );
        }
    }
}

/// A walker's puffs as many times a Medium one's.
fn size_scale(size: CreatureSize) -> f32 {
    match size {
        CreatureSize::Tiny => 0.6,
        CreatureSize::Small => 0.8,
        CreatureSize::Medium => 1.0,
        CreatureSize::Large => 1.35,
        CreatureSize::Huge => 1.6,
        CreatureSize::Gargantuan => 1.8,
    }
}

fn level_unit(x: f32, z: f32) -> Option<[f32; 2]> {
    let length = x.hypot(z);
    (length > 1e-4).then(|| [x / length, z / length])
}

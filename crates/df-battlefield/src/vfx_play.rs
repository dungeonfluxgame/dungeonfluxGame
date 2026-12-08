//! The effects playing now: each cue the host sends becomes timed parts (a missile's flight, a
//! held beam, an impact, a burst over an area, a glow, a mark), laid out from where its creatures
//! stood and timed to read at a person's pace: a launch after the attacker's wind-up, a flight
//! of at least its form's least travel, an impact as long as its form says, and the attacks of one
//! actor in one read launched one after another. A hit lands in its target and flashes it; a miss
//! flies past and strikes the floor beyond. Each part's start and end are logged for the host's
//! `BATTLE vfx` lines. Kept free of the GPU, so the timing and pieces are tested natively.
use std::collections::BTreeMap;

use crate::figures::Vertex;
use crate::projectiles::{Flight, add_missile, distance, miss_point, spin_at};
use crate::vfx::{Form, Look, Model, Timing};
use crate::vfx_shapes::{
    Mask, Paint, VfxVertex, beam, billboard, column, cube, decal, fan, ring, upright, wall,
};
use crate::wire::{AreaView, GridView, VfxLogEntry, VfxPhase};

/// The least time between the launches of one actor's effects in one read, in milliseconds.
pub const STAGGER_MS: f64 = 350.0;
/// Between the darts of one volley, in milliseconds.
const DART_STAGGER_MS: f64 = 90.0;
/// How long a hit target flashes, in milliseconds.
pub const FLASH_MS: f64 = 220.0;
/// When a blow lands, as a share of the lunge (`motion::LUNGE_MS`): as the lunge reaches out.
const BLOW_AT_MS: f64 = 160.0;
/// A physical missile's streak: how far back along its flight it reaches, and how wide it is.
const MISSILE_STREAK_SHARE: f32 = 0.2;
const MISSILE_STREAK_M: f32 = 0.05;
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

/// Where a creature stood for an effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The middle of its space on the floor.
    pub base: [f32; 3],
    pub eye: [f32; 3],
    pub height_m: f32,
}

/// One creature an effect is aimed at.
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LandingKind {
    /// A missile, beam or blow (or an area's touch) reaching its target.
    Strike,
    /// An area spell going off; `Landing::hit` is unused.
    Release { targets: u32 },
    /// A form on a creature without a roll (a heal's motes, a save spell's pillar).
    On,
}

/// One cue to play, laid out by the page.
#[derive(Clone, Debug, PartialEq)]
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
}

/// An area laid out on the floor.
#[derive(Clone, Debug, PartialEq)]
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
        origin[1] += view.origin_h_m;
        Self {
            view: view.clone(),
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
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    /// A missile, bolt, dart or glob on its flight; a beam reaching along it.
    Travel {
        flight: Flight,
        form: Form,
        model: Option<Model>,
    },
    /// A held beam from its source to where it landed.
    Held { from: [f32; 3], to: [f32; 3] },
    /// A strike where something landed; `missed` strikes the floor.
    Impact { at: [f32; 3], missed: bool },
    /// An area's shape over its squares, `toward` its middle from its caster or origin.
    Area {
        area: StagedArea,
        form: Form,
        toward: Option<[f32; 2]>,
    },
    /// A blow's arc before its attacker.
    Blow { at: [f32; 3], heading: f32 },
    /// A form on a creature (glow, pillar, rise, mark) or at a point (teleport, summon).
    On { place: Place, form: Form },
}

/// One timed part of an effect.
#[derive(Clone, Debug, PartialEq)]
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
        let fade_in = (age / FADE_IN_MS).clamp(0.0, 1.0);
        let fade_out = ((self.end_ms - now_ms) / self.fade_ms.max(1.0)).clamp(0.0, 1.0);
        (
            (age / span).clamp(0.0, 1.0) as f32,
            fade_in.min(fade_out) as f32,
        )
    }
}

/// The pieces to draw on one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VfxFrame {
    /// Glows, beams, areas and impacts, for the effect shader.
    pub quads: Vec<VfxVertex>,
    /// Physical missiles, lit, in the figures' layout.
    pub missiles: Vec<Vertex>,
    /// Each missile vertex where it was on the frame before (the same count), for the motion blur.
    pub missiles_before: Vec<[f32; 3]>,
}

/// A target's flash when something hits it.
#[derive(Clone, Debug, PartialEq)]
struct Flash {
    id: String,
    at_ms: f64,
    /// The family it flashes in.
    family: u32,
}

/// The effects playing and to come.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VfxPlay {
    parts: Vec<Part>,
    flashes: Vec<Flash>,
    /// When each actor may launch its next effect.
    free_ms: BTreeMap<String, f64>,
    log: Vec<VfxLogEntry>,
    /// What landed in the cues added since the last take.
    landings: Vec<Landing>,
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
        if let Some(id) = actor_id {
            self.free_ms.insert(id, start_ms + STAGGER_MS);
        }
        let launch_ms = start_ms + timing.windup_ms;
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
            Form::Slash => layout.blows(start_ms),
            Form::Burst
            | Form::Cone
            | Form::Line
            | Form::Column
            | Form::Cube
            | Form::Aura
            | Form::Wall
            | Form::Zone => layout.area(start_ms, launch_ms),
            Form::Glow | Form::Pillar | Form::Rise | Form::Mark => layout.on_creatures(launch_ms),
            Form::Teleport | Form::Summon => layout.at_points(launch_ms),
        }
        self.parts.extend(layout.parts);
        self.flashes.extend(layout.flashes);
        self.landings.extend(layout.landings);
    }

    /// What landed in the cues added since the last call, in the order they were added.
    pub fn take_landings(&mut self) -> Vec<Landing> {
        std::mem::take(&mut self.landings)
    }

    /// What `take_landings` would take, left in place (the sound cues read it first).
    pub fn landings(&self) -> &[Landing] {
        &self.landings
    }

    /// Forgets every effect (a restarted battle).
    pub fn clear(&mut self) {
        self.parts.clear();
        self.flashes.clear();
        self.free_ms.clear();
        self.landings.clear();
    }

    /// Whether anything is drawn or still to come.
    pub fn any(&self) -> bool {
        !self.parts.is_empty()
    }

    /// How white combatant `id` flashes at `now_ms`, 0 to 1.
    pub fn flash(&self, id: &str, now_ms: f64) -> f32 {
        self.flashes
            .iter()
            .filter(|flash| flash.id == id)
            .map(|flash| {
                let age = now_ms - flash.at_ms;
                if (0.0..FLASH_MS).contains(&age) {
                    (1.0 - age / FLASH_MS) as f32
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
        let mut frame = VfxFrame::default();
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
            draw(part, now_ms, before_ms, &mut frame);
        }
        self.parts.retain(|part| now_ms < part.end_ms);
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
            (miss_point(from, chest, aim.place.base[1], seed), true)
        } else {
            (chest, false)
        }
    }

    fn missiles(&mut self, launch_ms: f64) {
        let Some((_, actor)) = self.staged.actor.clone() else {
            return;
        };
        let from = hand(&actor);
        let count = if self.staged.look.form == Form::Darts {
            self.timing.count.max(1) as usize
        } else {
            1
        };
        for (index, aim) in self.staged.aims.clone().iter().enumerate() {
            for dart in 0..count {
                let shot = index * count + dart;
                let (to, missed) = self.landing(from, aim, shot);
                let arc_m = distance(from, to) * self.timing.arc_share;
                let flight = Flight { from, to, arc_m };
                let flown_ms = self.travel_ms(flight.length_m());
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
            let reach_ms = self.travel_ms(flight.length_m());
            let at_ms = launch_ms + index as f64 * DART_STAGGER_MS;
            let travel = Piece::Travel {
                flight,
                form: Form::Beam,
                model: None,
            };
            self.part(travel, at_ms, reach_ms, aim.hit);
            let held = Piece::Held { from, to };
            let hold_ms = self.timing.hold_ms + self.timing.fade_ms;
            self.part(held, at_ms + reach_ms, hold_ms, aim.hit);
            self.land(aim, to, missed, at_ms + reach_ms);
        }
    }

    /// The impact where a missile or beam landed at `at_ms`; a hit flashes its target.
    fn land(&mut self, aim: &Aim, to: [f32; 3], missed: bool, at_ms: f64) {
        let impact_ms = self.timing.impact_ms;
        self.part(Piece::Impact { at: to, missed }, at_ms, impact_ms, aim.hit);
        self.landed(LandingKind::Strike, Some(aim), at_ms, to);
        if aim.hit == Some(true) {
            self.flashes.push(Flash {
                id: aim.id.clone(),
                at_ms,
                family: self.staged.family,
            });
        }
    }

    fn blows(&mut self, start_ms: f64) {
        let Some((_, actor)) = self.staged.actor.clone() else {
            return;
        };
        let at_ms = start_ms + BLOW_AT_MS;
        for aim in self.staged.aims.clone() {
            let (x, z) = (
                aim.place.base[0] - actor.base[0],
                aim.place.base[2] - actor.base[2],
            );
            let heading = x.atan2(z);
            let hold_ms = self.timing.hold_ms;
            self.part(
                Piece::Blow {
                    at: chest(&actor),
                    heading,
                },
                at_ms,
                hold_ms,
                aim.hit,
            );
            if aim.hit == Some(false) {
                self.landed(
                    LandingKind::Strike,
                    Some(&aim),
                    at_ms + hold_ms * 0.4,
                    chest(&aim.place),
                );
            } else {
                self.land(&aim, chest(&aim.place), false, at_ms + hold_ms * 0.4);
            }
        }
    }

    fn area(&mut self, start_ms: f64, launch_ms: f64) {
        let Some(area) = self.staged.area.clone() else {
            return self.on_creatures(launch_ms);
        };
        let actor = self.staged.actor.as_ref().map(|(_, place)| *place);
        let from = actor.map_or(area.origin, |place| place.base);
        let toward = level_direction(from, area.middle())
            .or_else(|| level_direction(area.origin, area.middle()));
        let form = self.staged.look.form;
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
        if let Some(actor) = actor
            && form != Form::Zone
        {
            let glow = Piece::On {
                place: actor,
                form: Form::Glow,
            };
            self.part(glow, start_ms, launch_ms - start_ms + CAST_GLOW_MS, None);
        }
        let hold_ms = self.timing.hold_ms + self.timing.fade_ms;
        let origin = area.origin;
        self.part(Piece::Area { area, form, toward }, burst_ms, hold_ms, None);
        let targets = self.staged.aims.len() as u32;
        self.landed(LandingKind::Release { targets }, None, burst_ms, origin);
        for aim in self.staged.aims.clone() {
            let at_ms = burst_ms + AREA_FLASH_AFTER_MS;
            self.landed(LandingKind::Strike, Some(&aim), at_ms, chest(&aim.place));
            self.flashes.push(Flash {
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

fn draw(part: &Part, now_ms: f64, before_ms: f64, frame: &mut VfxFrame) {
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
                    // A faint streak behind it, so a thin shaft reads from the table's distance.
                    let tail = flight.at((now - MISSILE_STREAK_SHARE).max(0.0));
                    let streak = paint(Mask::Trail, now);
                    beam(
                        &mut frame.quads,
                        tail,
                        flight.at(now),
                        MISSILE_STREAK_M,
                        &streak,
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
                    billboard(&mut frame.quads, head, size, &paint(Mask::Disc, now));
                }
            }
        }
        Piece::Held { from, to } => beam(
            &mut frame.quads,
            *from,
            *to,
            part.size_m * 1.2,
            &paint(Mask::Beam, life),
        ),
        Piece::Impact { at, missed } => {
            let size = if *missed { 0.35 } else { 0.55 };
            billboard(
                &mut frame.quads,
                *at,
                size * (0.6 + life * 0.6),
                &paint(Mask::Disc, life),
            );
            let floor = [at[0], at[1] + 0.02, at[2]];
            if *missed {
                ring(
                    &mut frame.quads,
                    floor,
                    0.6 * life + 0.1,
                    &paint(Mask::Ring, life),
                );
            }
        }
        Piece::Area { area, form, toward } => draw_area(frame, area, *form, *toward, &paint, life),
        Piece::Blow { at, heading } => {
            let (sin, cos) = heading.sin_cos();
            let ahead = [at[0] + sin * 0.55, at[1], at[2] + cos * 0.55];
            let side = [cos * 0.6, 0.0, -sin * 0.6];
            let swing = life * 2.0 - 1.0;
            let from = [ahead[0] - side[0], ahead[1] + 0.35, ahead[2] - side[2]];
            let to = [
                ahead[0] + side[0] * swing.max(-0.6),
                ahead[1] - 0.25 * swing,
                ahead[2] + side[2] * swing.max(-0.6),
            ];
            beam(&mut frame.quads, from, to, 0.12, &paint(Mask::Arc, life));
        }
        Piece::On { place, form } => draw_on(frame, place, *form, &paint, life),
    }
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
        Form::Mark => billboard(
            &mut frame.quads,
            [x, y + height + 0.35, z],
            0.22,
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
fn level_direction(from: [f32; 3], to: Option<[f32; 3]>) -> Option<[f32; 2]> {
    let to = to?;
    let (x, z) = (to[0] - from[0], to[2] - from[2]);
    let length = x.hypot(z);
    (length > 0.3).then(|| [x / length, z / length])
}

/// A creature's hands, where its missiles leave.
fn hand(place: &Place) -> [f32; 3] {
    [
        place.eye[0],
        place.eye[1] - place.height_m * HAND_DROP_SHARE,
        place.eye[2],
    ]
}

/// A creature's chest, where hits land.
fn chest(place: &Place) -> [f32; 3] {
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

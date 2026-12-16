//! Cue layout: turns a [`Staged`] cue into timed [`Part`]s, target [`Flash`]es, and [`Landing`]s.

use crate::projectiles::{Flight, distance, miss_point};
use crate::vfx::{Form, Model, Timing};

use super::types::{
    AREA_FLASH_AFTER_MS, Aim, BLOW_AT_MS, FEET_PER_SQUARE, Flash, Landing, LandingKind, Part,
    Piece, Place, Staged, chest, hand, horizontal, level_direction, seed_of,
};

/// Between the darts of one volley, in milliseconds.
const DART_STAGGER_MS: f64 = 90.0;
/// How long the caster's glow outlasts its wind-up, in milliseconds.
const CAST_GLOW_MS: f64 = 250.0;
/// Between a chain's leap reaching one target and leaving it for the next, in milliseconds.
const CHAIN_HOP_MS: f64 = 120.0;
/// A blow at a target farther than this (metres, level) is struck from beyond reach, and comes
/// down this far before its target.
const BLOW_REACH_M: f32 = 3.2;
const FAR_BLOW_STEP_M: f32 = 0.8;
/// A rider's flare starts this long after its strike, in milliseconds.
const RIDER_AFTER_MS: f64 = 40.0;

/// The parts of one staged cue, as they are laid out.
pub(crate) struct Layout<'a> {
    staged: &'a Staged,
    timing: Timing,
    pub(crate) parts: Vec<Part>,
    pub(crate) flashes: Vec<Flash>,
    pub(crate) landings: Vec<Landing>,
}

impl<'a> Layout<'a> {
    pub(crate) fn new(staged: &'a Staged) -> Self {
        Self {
            staged,
            timing: staged.look.timing,
            parts: Vec::new(),
            flashes: Vec::new(),
            landings: Vec::new(),
        }
    }

    pub(crate) fn part(&mut self, piece: Piece, start_ms: f64, hold_ms: f64, hit: Option<bool>) {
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

    pub(crate) fn missiles(&mut self, launch_ms: f64) {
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

    /// Emits one zero-arc travel segment followed by its held phase and landing strike.
    fn beam_hop(
        &mut self,
        form: Form,
        from: [f32; 3],
        aim: &Aim,
        index: usize,
        at_ms: f64,
        min_reach_ms: f64,
    ) -> ([f32; 3], bool, f64) {
        let (to, missed) = self.landing(from, aim, index);
        let flight = Flight {
            from,
            to,
            arc_m: 0.0,
        };
        let reach_ms = self.travel_ms(flight.length_m()).max(min_reach_ms);
        let travel = Piece::Travel {
            flight,
            form,
            model: None,
        };
        self.part(travel, at_ms, reach_ms, aim.hit);
        let held = Piece::Held { from, to, form };
        let hold_ms = self.timing.hold_ms + self.timing.fade_ms;
        self.part(held, at_ms + reach_ms, hold_ms, aim.hit);
        self.land(aim, to, missed, at_ms + reach_ms);
        (to, missed, reach_ms)
    }

    pub(crate) fn beams(&mut self, launch_ms: f64) {
        let Some((_, actor)) = self.staged.actor.clone() else {
            return;
        };
        let from = hand(&actor);
        let min_reach_ms = if self.staged.look.recipe.starts_with("spell:") {
            470.
        } else {
            0.
        };
        for (index, aim) in self.staged.aims.clone().iter().enumerate() {
            let at_ms = launch_ms + index as f64 * DART_STAGGER_MS;
            self.beam_hop(Form::Beam, from, aim, index, at_ms, min_reach_ms);
        }
    }

    /// Lightning leaping from the actor's hand to its first target, then on from each target
    /// it struck to the next; each leap holds a while and strikes where it lands.
    pub(crate) fn chain(&mut self, launch_ms: f64) {
        let Some((_, actor)) = self.staged.actor.clone() else {
            return;
        };
        let mut from = hand(&actor);
        let mut at_ms = launch_ms;
        for (index, aim) in self.staged.aims.clone().iter().enumerate() {
            let (to, missed, reach_ms) = self.beam_hop(Form::Chain, from, aim, index, at_ms, 0.);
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
            self.part(
                Piece::flare(to, None),
                at_ms + RIDER_AFTER_MS,
                impact_ms,
                aim.hit,
            );
            if let Some(part) = self.parts.last_mut() {
                part.family = rider;
            }
        }
    }

    /// A blow at each target: its swing starts at `start_ms` (the attacker's wind-up) and meets
    /// the target `BLOW_AT_MS` later, as the attacker's lunge or its model's clip reaches out.
    pub(crate) fn blows(&mut self, start_ms: f64) {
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

    pub(crate) fn area(&mut self, start_ms: f64, launch_ms: f64) {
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
        let lightning_line = form == Form::Line && self.staged.look.recipe.ends_with("/lightning");
        self.part(
            Piece::Area {
                area,
                form,
                toward,
                path,
                victims,
            },
            burst_ms,
            if lightning_line { 445. } else { hold_ms },
            None,
        );
        let targets = self.staged.aims.len() as u32;
        self.landed(LandingKind::Release { targets }, None, burst_ms, origin);
        for aim in self.staged.aims.clone() {
            let at_ms = burst_ms + AREA_FLASH_AFTER_MS;
            if lightning_line {
                let at = chest(&aim.place);
                self.part(Piece::flare(at, Some(aim.id.clone())), at_ms, 570., aim.hit);
            }
            self.landed(LandingKind::Strike, Some(&aim), at_ms, chest(&aim.place));
            self.flashes.push(Flash {
                gain: if burning {
                    0.19
                } else if lightning_line {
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

    pub(crate) fn on_creatures(&mut self, launch_ms: f64) {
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

    pub(crate) fn at_points(&mut self, launch_ms: f64) {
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

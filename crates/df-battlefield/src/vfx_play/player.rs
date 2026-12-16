//! Stateful effect playback timeline ([`VfxPlay`]): cue scheduling, pose tracking, and frame builds.

use std::collections::BTreeMap;

use crate::projectiles::{add_missile, distance};
use crate::vfx::{Form, Impact, Model};
use crate::weapons::{BladeSwingSample, WeaponSlotKind};
use crate::wire::{VfxLogEntry, VfxPhase};

use super::blade_trail::BladeTrail;
use super::draw::draw;
use super::layout::Layout;
use super::sorcery;
use super::types::{
    FLASH_MS, Flash, Landing, LandingKind, Part, Piece, SHAFT_MS, STAGGER_MS, Shaft, Staged,
    VfxFrame, unit,
};

/// The effects playing and to come.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VfxPlay {
    pub(crate) eye: [f32; 3],
    pub(crate) parts: Vec<Part>,
    pub(super) charges: Vec<sorcery::Charge>,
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
        let mut layout = Layout::new(staged);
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
                let mut layout = Layout::new(&staged);
                layout.part(
                    Piece::flare(hit.point, Some(aim.id.clone())),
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
                        .push(part.log_entry(VfxPhase::End, now_ms, now_ms - shown_ms));
                }
                continue;
            }
            if part.shown_ms.is_none() {
                part.shown_ms = Some(now_ms);
                let planned = part.end_ms - part.start_ms;
                self.log
                    .push(part.log_entry(VfxPhase::Start, now_ms, planned));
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

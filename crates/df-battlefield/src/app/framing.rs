//! Camera-side occlusion fading, view-cutaway peepholes, optical focal-plane / tilt-shift
//! focus easing, and canvas camera telemetry publishing.

use std::collections::BTreeSet;

use crate::camera::CameraFrame;
use crate::director::Focus;
use crate::figures::{Pose, height_m};
use crate::focus::{self, Band, FigureBox, MAX_FIGURES};
use crate::follow::{self, Spring, Subject};
use crate::grid_glow::Hold;
use crate::model_stage::ModelStage;
use crate::vfx_stage::{LogClock, VfxStage};
use crate::view_cut::{self, CutHole};
use crate::wire::{CombatantView, TiltShiftSettings, VfxLogEntry, VfxPhase};

use super::figures::{combatant_model_target, pose_shown, procedural_wolf, same_spot};
use super::{
    App, FOCUS_GLIDE_S, FOCUS_LOG_MOVE, IN_THE_WAY_FADE, LYING_HEIGHT_M, PLATE_FADED_UNDER,
    SURVIVORS_KEY, TARGET_KEY,
};

/// The tilt-shift's band as it eases toward the figures (`App::focus_tilt`).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FocusEase {
    centre: Spring,
    half: Spring,
    last_ms: f64,
}

impl App {
    /// Eases each figure in the camera's way to `IN_THE_WAY_FADE` and every other back to whole,
    /// for the shot filmed at `now_ms` on a view `aspect` wide; the figures are drawn again while
    /// any fade moves. Only a followed shot fades anyone.
    pub(super) fn fade_in_the_way(&mut self, now_ms: f64, aspect: f32) {
        self.in_the_way_ms = now_ms;
        let pose = self.camera.pose();
        let filmed: Vec<_> = if let Some(group) = &self.reinforcement_shot {
            self.battle
                .iter()
                .flat_map(|b| &b.combatants)
                .filter(|c| group.ids.contains(&c.id))
                .filter_map(|c| self.camera_figure(c, now_ms))
                .collect()
        } else {
            self.camera_shot
                .as_ref()
                .map(|shot| shot.subject.figures())
                .unwrap_or_default()
        };
        // The overview and the closing shot film every figure: none is in another's way.
        let casualty = matches!(self.director.current(now_ms), Focus::Combatant(_))
            && self
                .planned_shot
                .as_ref()
                .is_some_and(|shot| shot.take.is_some_and(|take| take.name == "landing"));
        // An insert is a single-subject edit. A neighbour just out of frame
        // may still put a blade or a bow across the face. Use the same shot
        // visibility for figures, bases, labels, strings and garments.
        let take = self
            .planned_shot
            .as_ref()
            .and_then(|shot| shot.take)
            .map(|take| take.name);
        let Some(battle) = self.battle.as_ref() else {
            return;
        };
        let blast = self
            .exchange
            .contact()
            .and_then(|(seq, _)| battle.feed.iter().find(|l| l.seq == seq)?.area.as_ref());
        let mut moving = false;
        for combatant in &battle.combatants {
            let Some(figure) = self.camera_obstacle(combatant, now_ms) else {
                continue;
            };
            let partner = casualty
                && self
                    .planned_shot
                    .as_ref()
                    .and_then(|s| s.fall_partner.as_deref())
                    == Some(combatant.id.as_str());
            let active_id = self.told_active.as_deref().or(battle.active.as_deref());
            let own = partner
                || (take == Some("pass") && blast.is_some_and(|a| a.intersects(combatant)))
                || active_id == Some(combatant.id.as_str())
                || self
                    .camera_shot
                    .as_ref()
                    .and_then(|shot| shot.key.split_once(TARGET_KEY))
                    .is_some_and(|(_, target)| target == combatant.id)
                || filmed
                    .iter()
                    .any(|shown| same_spot(shown.feet, figure.feet));
            // Keep normal-sized surrounding combatants and prior casualties solid across all
            // shots (including casualty inserts) so the battlefield never empties or stipples
            // mid-fight; only hide giant occluders (> 2 m) or fallen bodies on victory.
            let giant_blocks = !own
                && figure.height_m > 2.0
                && follow::blocks_subject(&figure, &filmed, &pose, (self.camera.fov, aspect));
            let isolate = giant_blocks || (take == Some("victory") && combatant.hit_points <= 0);
            let next = if isolate { IN_THE_WAY_FADE } else { 1.0 };
            let shown = self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0);
            if (next - shown).abs() > f32::EPSILON {
                moving = true;
            }
            if next >= 1.0 {
                self.in_the_way.remove(&combatant.id);
            } else {
                self.in_the_way.insert(combatant.id.clone(), next);
            }
        }
        self.figures_stale |= moving;
        let dimmed: BTreeSet<&str> = self
            .in_the_way
            .iter()
            .filter(|(_, shown)| **shown < PLATE_FADED_UNDER)
            .map(|(id, _)| id.as_str())
            .collect();
        self.hud.dim_labels(&dimmed);
    }

    /// How tall `combatant`'s figure is drawn standing, in metres: its model's (its species'
    /// height) once that stands for it, else its picture's or stand-in's (its size's height).
    pub(super) fn figure_height_m(&self, combatant: &CombatantView) -> f32 {
        Self::drawn_height(&self.models, &self.stage, combatant)
    }

    pub(super) fn drawn_height(
        models: &ModelStage,
        stage: &VfxStage,
        combatant: &CombatantView,
    ) -> f32 {
        if procedural_wolf(combatant) {
            return height_m(combatant.size) * 1.13 / 1.75;
        }
        let (model_art, model_url, _) = combatant_model_target(stage, combatant);
        models
            .height_m_for(model_art, model_url)
            .unwrap_or_else(|| height_m(combatant.size))
    }

    /// `combatant` as the camera sees it at `now_ms`, standing where its walk has it; `None`
    /// when it is not on the table or lies down (a lying figure is in no one's way).
    pub(super) fn camera_figure(
        &self,
        combatant: &CombatantView,
        now_ms: f64,
    ) -> Option<follow::Figure> {
        let mover = self.movers.get(&combatant.id)?;
        (pose_shown(&self.held_poses, combatant, now_ms) == Pose::Standing).then(|| {
            follow::Figure {
                feet: mover.at(now_ms),
                height_m: self.figure_height_m(combatant),
            }
        })
    }

    /// `combatant` as something the camera must not film through or put its lens in at `now_ms`:
    /// standing as `camera_figure` has it, or lying (`LYING_HEIGHT_M` high) where it fell.
    pub(super) fn camera_obstacle(
        &self,
        combatant: &CombatantView,
        now_ms: f64,
    ) -> Option<follow::Figure> {
        self.camera_figure(combatant, now_ms).or_else(|| {
            Some(follow::Figure {
                feet: self.movers.get(&combatant.id)?.at(now_ms),
                height_m: LYING_HEIGHT_M,
            })
        })
    }

    /// The combatants at `now_ms` as an overview frames them: those standing, where each lying one
    /// lies, and the level way the standing face on average (`None` when they face every way).
    pub(super) fn overview_figures(
        &self,
        now_ms: f64,
    ) -> (Vec<follow::Figure>, Vec<[f32; 3]>, Option<[f32; 2]>) {
        let mut standing = Vec::new();
        let mut fallen = Vec::new();
        let mut facing = [0.0_f32; 2];
        for combatant in self.battle.iter().flat_map(|battle| &battle.combatants) {
            let Some(mover) = self.movers.get(&combatant.id) else {
                continue;
            };
            match self.camera_figure(combatant, now_ms) {
                Some(figure) => {
                    let (sin, cos) = mover.heading.sin_cos();
                    facing = [facing[0] + sin, facing[1] + cos];
                    standing.push(figure);
                }
                None => fallen.push(mover.at(now_ms)),
            }
        }
        let length = facing[0].hypot(facing[1]);
        let facing = (length > 1e-3).then(|| facing.map(|value| value / length));
        (standing, fallen, facing)
    }

    /// Every combatant at `now_ms`, standing or lying (`camera_obstacle`).
    pub(super) fn table_figures(&self, now_ms: f64) -> Vec<follow::Figure> {
        self.battle
            .iter()
            .flat_map(|battle| &battle.combatants)
            .filter_map(|combatant| self.camera_obstacle(combatant, now_ms))
            .collect()
    }

    /// The figures, standing or lying, `subject` does not film, at `now_ms`: the ones that may
    /// stand in its way or too near its eye.
    pub(super) fn bystanders(&self, subject: &Subject, now_ms: f64) -> Vec<follow::Figure> {
        let filmed = subject.figures();
        self.battle
            .iter()
            .flat_map(|battle| &battle.combatants)
            .filter_map(|combatant| self.camera_obstacle(combatant, now_ms))
            .filter(|figure| {
                !filmed
                    .iter()
                    .any(|shown| same_spot(shown.feet, figure.feet))
            })
            .collect()
    }

    /// Eases the view cutaway toward what the camera films at `stage_ms`: a peephole before each
    /// standing combatant (`cut_holes`), whatever the shot. Each new shot is logged as
    /// `feel:view_cut`.
    pub(super) fn follow_view_cut(&mut self, stage_ms: f64) {
        let elapsed_s = ((stage_ms - self.view_cut_ms) / 1000.0) as f32;
        self.view_cut_ms = stage_ms;
        let key = match self.director.current(stage_ms).clone() {
            Focus::Battle => "battle".to_owned(),
            Focus::Free => "free".to_owned(),
            _ if matches!(self.grid_hold(), Hold::Ended) => "ended".to_owned(),
            _ => self
                .camera_shot
                .as_ref()
                .map_or_else(|| "table".to_owned(), |shot| shot.key.clone()),
        };
        let holes = self.cut_holes(stage_ms);
        if self.previous_view.is_none() {
            self.view_cut.snap(&holes);
        }
        let goal = Some((key, holes));
        let Some(part) = self.view_cut.step(goal, elapsed_s) else {
            return;
        };
        let entry = VfxLogEntry {
            seq: 0,
            recipe: "feel:view_cut".to_owned(),
            part,
            phase: VfxPhase::Start,
            at_ms: stage_ms,
            duration_ms: f64::from(view_cut::EASE_S) * 1000.0,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry], LogClock::Stage);
    }

    /// The view cut's peepholes at `now_ms` by combatant id, one before each standing combatant,
    /// most wanted first and `view_cut::MAX_HOLES` at most: the acting one, the shot's target, then
    /// the rest nearest the eye first.
    fn cut_holes(&self, now_ms: f64) -> Vec<(String, CutHole)> {
        let Some(battle) = self.battle.as_ref() else {
            return Vec::new();
        };
        let eye = self.camera.pose().eye();
        let target = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.split_once(TARGET_KEY))
            .map(|(_, id)| id);
        let mut standing: Vec<(u8, f32, &str, follow::Figure)> = battle
            .combatants
            .iter()
            .filter_map(|combatant| {
                let id = combatant.id.as_str();
                let selected =
                    matches!(self.director.focus(), Focus::Combatant(focus) if focus == id)
                        || self.reinforcement_shot.as_ref()
                            .is_some_and(|shot| shot.ids.contains(&combatant.id));
                let figure = if selected || target == Some(id) {
                    self.camera_obstacle(combatant, now_ms)?
                } else {
                    self.camera_figure(combatant, now_ms)?
                };
                let rank = if selected || battle.active.as_deref() == Some(id) {
                    0
                } else if target == Some(id) {
                    1
                } else {
                    2
                };
                let apart: [f32; 3] = std::array::from_fn(|axis| figure.feet[axis] - eye[axis]);
                let distance_m = apart.iter().map(|axis| axis * axis).sum::<f32>().sqrt();
                Some((rank, distance_m, id, figure))
            })
            .collect();
        standing.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut holes: Vec<_> = standing
            .into_iter()
            .take(view_cut::MAX_HOLES)
            .map(|(_, _, id, figure)| {
                let mut hole = CutHole::before(&figure);
                if !matches!(self.director.focus(), Focus::Free) {
                    // Carry the near cut down to the feet and base ring. Retain actual
                    // floor discs, including under the wider silhouette of a fall.
                    hole.centre[1] -= figure.height_m * 0.10;
                    hole.radius_m = (hole.radius_m + 0.20).max(1.35);
                    hole.floor_y_m = figure.feet[1] + 0.10;
                    if figure.height_m <= LYING_HEIGHT_M {
                        // The final hit can hold for a few frames before the edit.
                        // Keep the existing cone through that interval instead of
                        // moving its focal point under the floor.
                        if let Some(f) =
                            self.camera_shot
                                .as_ref()
                                .and_then(|shot| match shot.subject {
                                    Subject::TwoShot { target: f, .. } if target == Some(id) => {
                                        Some(f)
                                    }
                                    _ => None,
                                })
                        {
                            hole.centre = f.middle();
                            hole.centre[1] -= f.height_m * 0.10;
                            hole.radius_m = (CutHole::before(&f).radius_m + 0.20).max(1.35);
                        } else {
                            hole.centre[1] = figure.feet[1] + 0.40;
                            hole.radius_m = 1.62;
                        }
                    }
                }
                (id.to_owned(), hole)
            })
            .collect();
        if self.reinforcement_shot.is_some()
            && let Some(plan) = &self.planned_shot
            && let Some(shot) = &self.camera_shot
            && let Some(hole) = CutHole::overhead(
                eye,
                self.camera.pose().target,
                shot.subject.actor().feet[1],
                self.camera.fov,
                plan.aspect,
            )
        {
            holes.insert(0, ("reinforcements/overhead".to_owned(), hole));
            holes.truncate(view_cut::MAX_HOLES);
        }
        // The edges of an insert can pick up an isolated splat behind a
        // nearer rock. Limit clearance to the air in front of the subject.
        if let Some(plan) = &self.planned_shot
            && let Some(take) = plan.take
            && matches!(take.name, "draw" | "receive" | "landing")
            && let Some(shot) = &self.camera_shot
        {
            let floor = match &shot.subject {
                Subject::TwoShot { target, .. } if take.name == "receive" => target.feet[1],
                _ => shot.subject.actor().feet[1],
            };
            if let Some(hole) = CutHole::foreground(
                eye,
                self.camera.pose().target,
                floor,
                self.camera.fov,
                plan.aspect,
            ) {
                holes.insert(0, ("insert/foreground".to_owned(), hole));
                holes.truncate(view_cut::MAX_HOLES);
            }
        }
        // During the crane the scanned tree canopy can lie between
        // individual character cones. Clear the air over the board too.
        if let Some(plan) = &self.planned_shot
            && plan.arrival.is_some()
            && let Some(Subject::Move { walker, .. }) =
                self.camera_shot.as_ref().map(|s| &s.subject)
            && let Some(hole) = CutHole::overhead(
                eye,
                self.camera.pose().target,
                walker.feet[1],
                self.camera.fov,
                plan.aspect,
            )
        {
            holes.insert(holes.len().min(1), ("move/overhead".to_owned(), hole));
            holes.truncate(view_cut::MAX_HOLES);
        }
        if self
            .planned_shot
            .as_ref()
            .and_then(|shot| shot.take)
            .is_some_and(|take| take.name == "pass")
            && let Some(Subject::TwoShot { actor, target }) =
                self.camera_shot.as_ref().map(|shot| &shot.subject)
        {
            let corridor = CutHole::crossing(*actor, *target);
            let slot = holes.len().min(2);
            holes.splice(
                slot..slot,
                corridor
                    .into_iter()
                    .enumerate()
                    .map(|(i, hole)| (format!("flight/{i}"), hole)),
            );
            if let Some(hole) = CutHole::foreground(
                eye,
                self.camera.pose().target,
                actor.feet[1].max(target.feet[1]),
                self.camera.fov,
                self.planned_shot.as_ref().map_or(1., |shot| shot.aspect),
            ) {
                holes.insert(slot, ("flight/foreground".to_owned(), hole));
            }
            holes.truncate(view_cut::MAX_HOLES);
        }
        holes
    }

    /// The lowest the camera's eye may be, by the eye's clearance: over the highest floor within

    pub(super) fn focal_plane(&self, camera: &CameraFrame, stage_ms: f64) -> f32 {
        let point = self.planned_shot.as_ref().and_then(|planned| {
            let take = planned.take?;
            if matches!(take.name, "victory" | "tableau" | "reinforcements") {
                return None;
            }
            if matches!(take.name, "landing" | "entrance" | "cast_portrait")
                && let Focus::Combatant(id) = self.director.focus()
            {
                let body = self.models.anchors(id)?;
                return Some(std::array::from_fn(|i| {
                    body.chest[i] * 0.12 + body.head[i] * 0.88
                }));
            }
            let shot = self.camera_shot.as_ref()?;
            if planned.key != shot.key {
                // Held shot (e.g. idle_flash): keep focus locked on the held shot's target
                // instead of pulling focus to the incoming unshown subject.
                return Some(planned.pose.target);
            }
            let subject = &shot.subject;
            if take.impact_strength() > 0.
                && let Some((actor, target)) = shot
                    .key
                    .strip_prefix("two_shot/actor:")
                    .and_then(|k| k.split_once(TARGET_KEY))
                && let (Some(a), Some(b)) =
                    (self.models.anchors(actor), self.models.anchors(target))
                && let Some(at) = planned.contact_ms
            {
                // Track the rendered actors through the step. Keep the nearer
                // hand sharp through contact before following the recoil.
                let age = (stage_ms - at) as f32;
                let ease = |t: f32| {
                    let u = t.clamp(0., 1.);
                    u * u * (3. - 2. * u)
                };
                let approach = ease((age + 580.) / 525.);
                let short = matches!(take.name, "engage" | "answer");
                let receive = ease((age - if short { 250. } else { 105. }) / 530.);
                let near = |hand: [f32; 3]| {
                    hand.iter()
                        .zip(b.chest)
                        .map(|(x, y)| (x - y).powi(2))
                        .sum::<f32>()
                };
                let hand = if short && let Some(anchors) = self.models.weapon_anchors(actor) {
                    std::array::from_fn(|i| {
                        0.5 * (anchors.grip_world_pos[i] + anchors.tip_world_pos[i])
                    })
                } else if near(a.right_hand) < near(a.left_hand) {
                    a.right_hand
                } else {
                    a.left_hand
                };
                return Some(std::array::from_fn(|i| {
                    let glove = a.chest[i] + (hand[i] - a.chest[i]) * 0.72 * approach;
                    let face = b.chest[i] + (b.head[i] - b.chest[i]) * 0.48 * receive;
                    let pull = if short {
                        0.12 + 0.07 * approach + 0.59 * receive
                    } else {
                        0.15 + 0.25 * approach + 0.38 * receive
                    };
                    glove + (face - glove) * pull
                }));
            }
            if let Subject::TwoShot { actor, target } = subject
                && matches!(take.name, "draw" | "receive")
            {
                let f = if take.name == "draw" { actor } else { target };
                let mut point = f.feet;
                point[1] += f.height_m * if take.name == "draw" { 0.80 } else { 0.64 };
                if take.name == "receive"
                    && let Some((seq, impact)) = self.exchange.contact()
                    && let Some(at) = self.stage.missile_at(seq, stage_ms)
                {
                    // Hand focus to the face as the missile reaches the body.
                    let u = ((impact - stage_ms) / 255.).clamp(0., 1.) as f32;
                    let rack = u * u * (3. - 2. * u);
                    return Some(std::array::from_fn(|i| {
                        point[i] + (at[i] - point[i]) * rack
                    }));
                }
                if take.name == "draw" {
                    let dx = target.feet[0] - actor.feet[0];
                    let dz = target.feet[2] - actor.feet[2];
                    let t = planned.contact_ms.map_or(0., |release| {
                        ((stage_ms - release + 540.) / 550.).clamp(0., 1.) as f32
                    });
                    let ease = t * t * (3. - 2. * t);
                    if let Some(body) = self
                        .battle
                        .as_ref()
                        .and_then(|b| b.active.as_deref())
                        .and_then(|id| self.models.anchors(id))
                    {
                        // Measure the actual sight line on this rig. Split
                        // focus between face and glove at full extension.
                        return Some(std::array::from_fn(|i| {
                            body.head[i] + (body.left_hand[i] - body.head[i]) * (0.42 * ease)
                        }));
                    }
                    let pull = ease * 0.37 / dx.hypot(dz).max(0.01);
                    point[0] += dx * pull;
                    point[2] += dz * pull;
                }
                return Some(point);
            }
            if take.name == "pass"
                && let Subject::TwoShot { actor, target } = subject
            {
                if let Some((seq, _)) = self.exchange.release()
                    && let Some(at) = self.stage.missile_at(seq, stage_ms)
                {
                    return Some(at);
                }
                let t = take.shot_phase(
                    stage_ms - planned.since_ms,
                    planned.contact_ms.map(|at| stage_ms - at),
                );
                let a = actor.middle();
                let b = target.middle();
                let u = 0.22 + 0.78 * (t * 1.55).min(1.);
                return Some(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * u));
            }
            let offset = planned.contact_ms.map_or(-1000., |at| stage_ms - at);
            follow::Take::focus_point(subject, offset)
        });
        camera.focus_depth(point)
    }

    /// Writes what `camera` films at `stage_ms` on the canvas as `data-*` attributes, for a
    /// capture to read with its screenshot: `camera-pitch-deg`, `camera-distance-m` (eye to look-at
    /// point), `camera-nearest-unit-m` (eye to the nearest combatant, standing or lying; empty
    /// without one), `camera-mode` (`follow`, `two_shot`, `overview`, `victory` or `free`) and the
    /// battle's `battle-round`, `battle-phase` and `battle-active`. Each is written only when it
    /// changes.
    pub(super) fn publish_camera(&mut self, camera: &CameraFrame, stage_ms: f64) {
        let back: [f32; 3] = std::array::from_fn(|axis| camera.eye[axis] - camera.target[axis]);
        let distance_m = back.iter().map(|value| value * value).sum::<f32>().sqrt();
        let pitch_deg = back[1].atan2(back[0].hypot(back[2])).to_degrees();
        let nearest_m = self
            .table_figures(stage_ms)
            .iter()
            .map(|figure| follow::nearest_m(figure, camera.eye))
            .fold(f32::INFINITY, f32::min);
        let mode = match self.director.current(stage_ms) {
            Focus::Free => "free",
            Focus::Battle => "overview",
            Focus::Combatant(_) | Focus::Follow => match &self.camera_shot {
                Some(shot) if shot.key.contains(SURVIVORS_KEY) => "victory",
                Some(shot) if matches!(shot.subject, Subject::TwoShot { .. }) => "two_shot",
                _ => "follow",
            },
        };
        let mut measured_heights = self.models.measured_heights_m();
        measured_heights.sort_by(|a, b| a.0.cmp(&b.0));
        let unit_heights_json = {
            let mut entries = String::from("{");
            for (index, (id, height_m)) in measured_heights.iter().enumerate() {
                if index > 0 {
                    entries.push(',');
                }
                if let Ok(quoted) = serde_json::to_string(id) {
                    entries.push_str(&format!("{quoted}:{height_m:.3}"));
                }
            }
            entries.push('}');
            entries
        };
        let battle = self.battle.as_ref();
        let cast = match self.director.focus() {
            Focus::Combatant(id) if self.cast_review && self.pause.paused() => {
                battle.and_then(|b| b.combatants.iter().find(|actor| actor.id == *id))
            }
            _ => None,
        };
        let telemetry = vec![
            ("data-camera-pitch-deg", format!("{pitch_deg:.1}")),
            (
                "data-camera-lens-mm",
                format!("{:.1}", 10.125 * camera.projection[5]),
            ),
            (
                "data-camera-aperture",
                format!("{:.1}", self.camera.aperture),
            ),
            (
                "data-camera-take",
                self.planned_shot
                    .as_ref()
                    .and_then(|p| p.take)
                    .map_or(mode, |t| t.name)
                    .to_owned(),
            ),
            (
                "data-camera-focus-m",
                format!("{:.2}", self.focal_plane(camera, stage_ms)),
            ),
            ("data-camera-distance-m", format!("{distance_m:.2}")),
            (
                "data-camera-nearest-unit-m",
                if nearest_m.is_finite() {
                    format!("{nearest_m:.2}")
                } else {
                    String::new()
                },
            ),
            ("data-camera-mode", mode.to_owned()),
            (
                "data-camera-subject",
                match self.director.focus() {
                    Focus::Combatant(id) => id.clone(),
                    _ => String::new(),
                },
            ),
            (
                "data-battle-round",
                battle.map_or_else(String::new, |battle| battle.round.to_string()),
            ),
            (
                "data-battle-phase",
                battle.map_or_else(String::new, |battle| battle.phase.clone()),
            ),
            (
                "data-battle-active",
                battle
                    .and_then(|battle| battle.active.clone())
                    .unwrap_or_default(),
            ),
            ("data-unit-heights", unit_heights_json),
            (
                "data-cast",
                cast.map_or_else(String::new, |c| {
                    format!("{}-{}-{}", c.id, c.hit_points, c.maximum)
                }),
            ),
        ];
        for (index, (name, value)) in telemetry.iter().enumerate() {
            if self.camera_telemetry.get(index).map(|(_, shown)| shown) == Some(value) {
                continue;
            }
            if *name == "data-cast"
                && let Some(c) = cast
                && let Some(doc) = self.window.document()
            {
                if let Some(title) = doc.get_element_by_id("cast-name") {
                    title.set_text_content(Some(&c.name));
                }
                if let Some(detail) = doc.get_element_by_id("cast-role") {
                    detail.set_text_content(Some(&format!(
                        "{}  ·  {}/{} HP",
                        c.kind.replace('_', " "),
                        c.hit_points,
                        c.maximum
                    )));
                }
            }
            if let Err(error) = self.canvas.set_attribute(name, value) {
                web_sys::console::warn_1(
                    &format!("BATTLE camera telemetry {name}: {error:?}").into(),
                );
            }
        }
        self.camera_telemetry = telemetry;
    }

    /// The tilt-shift for the frame `camera` films at `stage_ms` (`now_ms` on the page's clock):
    /// its settings, its band's centre and the boxes of the figures it keeps sharp. Focused on
    /// the figures, the band eases over every figure in view and the shot sets the strength
    /// (`focus`), logged as `feel:focus`; else the settings' band, on the framed point with auto
    /// focus.
    pub(super) fn focus_tilt(
        &mut self,
        camera: &CameraFrame,
        css: (f32, f32),
        stage_ms: f64,
        now_ms: f64,
    ) -> (TiltShiftSettings, f32, Vec<FigureBox>) {
        let aspect = css.0 / css.1.max(1.0);
        let on_screen = |point: [f32; 3]| {
            camera
                .project(point, css.0, css.1)
                .map(|[x, y]| [x / css.0.max(1.0), y / css.1.max(1.0)])
        };
        let mut figures = Vec::new();
        if let Some(battle) = &self.battle {
            for combatant in &battle.combatants {
                let Some(mover) = self.movers.get(&combatant.id) else {
                    continue;
                };
                let feet = mover.at(stage_ms);
                let tall = self.figure_height_m(combatant);
                // A fallen figure lies along the floor; a standing one rises to its head.
                let (reach, top) = if combatant.hit_points <= 0 {
                    (tall * 0.6, 0.6)
                } else {
                    (tall * 0.35, tall * 1.08)
                };
                let corners: Vec<[f32; 2]> = [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)]
                    .iter()
                    .flat_map(|(x, z)| {
                        [0.0, top]
                            .map(|up| [feet[0] + x * reach, feet[1] + up, feet[2] + z * reach])
                    })
                    .filter_map(on_screen)
                    .collect();
                // The acting figure first, so it is kept when there are more than the most.
                let acting = battle.active.as_deref() == Some(combatant.id.as_str());
                if let Some(found) = FigureBox::around(&corners, aspect) {
                    if acting {
                        figures.insert(0, found);
                    } else {
                        figures.push(found);
                    }
                }
            }
        }
        figures.truncate(MAX_FIGURES);
        if !self.tilt_figures {
            self.focus_band = None;
            let centre = if self.tilt.auto_focus {
                on_screen(self.camera.target()).map_or(self.tilt.centre, |[_, y]| y.clamp(0.0, 1.0))
            } else {
                self.tilt.centre
            };
            return (self.tilt, centre, Vec::new());
        }
        let wide = matches!(self.director.focus(), Focus::Battle);
        let strength = focus::strength(self.camera.pose().pitch, wide);
        let least_half = self.tilt.height.max(0.0) * 0.5;
        let goal = focus::band_of(&figures, least_half).unwrap_or(Band {
            centre: self.tilt.centre,
            half: least_half,
        });
        let ease = self.focus_band.get_or_insert_with(|| FocusEase {
            centre: Spring::at(goal.centre),
            half: Spring::at(goal.half),
            last_ms: now_ms,
        });
        let elapsed_s = (((now_ms - ease.last_ms) / 1000.0) as f32).clamp(0.0, 0.1);
        ease.last_ms = now_ms;
        let band = Band {
            centre: ease.centre.step(goal.centre, FOCUS_GLIDE_S, elapsed_s),
            half: ease.half.step(goal.half, FOCUS_GLIDE_S, elapsed_s),
        };
        let blur_px = self.tilt.blur_px * strength * if wide { 0.25 } else { 1. };
        self.log_focus(goal, figures.len(), blur_px, now_ms);
        let focused = TiltShiftSettings {
            height: band.half * 2.0,
            blur_px,
            angle_deg: 0.0,
            ..self.tilt
        };
        (focused, band.centre, figures)
    }

    /// Logs the tilt-shift's focus as `feel:focus` when its subject changes or its band moves:
    /// its far (top) and near (bottom) edges as shares of the screen height, the figures kept
    /// sharp and the blur.
    fn log_focus(&mut self, goal: Band, figures: usize, blur_px: f32, now_ms: f64) {
        if !self.tilt.enabled {
            return;
        }
        let subject = self.camera_shot.as_ref().map_or_else(
            || format!("{:?}", self.director.focus()).to_lowercase(),
            |shot| shot.key.clone(),
        );
        let moved = self.focus_logged.as_ref().is_none_or(|(logged, band)| {
            *logged != subject
                || (band.centre - goal.centre).abs() > FOCUS_LOG_MOVE
                || (band.half - goal.half).abs() > FOCUS_LOG_MOVE
        });
        if !moved {
            return;
        }
        let (far, near) = goal.far_near();
        let part = format!(
            "subject:{subject}/far:{far:.2}/near:{near:.2}/figures:{figures}/blur_px:{blur_px:.1}"
        );
        let entry = VfxLogEntry {
            seq: 0,
            recipe: "feel:focus".to_owned(),
            part,
            phase: VfxPhase::Start,
            at_ms: now_ms,
            duration_ms: f64::from(FOCUS_GLIDE_S) * 1000.0,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry], LogClock::Page);
        self.focus_logged = Some((subject, goal));
    }
}

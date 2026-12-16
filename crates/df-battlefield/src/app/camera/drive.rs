//! Per-frame automated camera driving, director hand-over logging, and settled shot measurement.

use crate::camera::CameraFrame;
use crate::director::Focus;
use crate::follow::{self, Subject};
use crate::vfx_stage::LogClock;
use crate::wire::VfxLogEntry;

use super::super::{App, CAMERA_SETTLE_MS};
use super::{CameraShot, camera_entry};

impl App {
    /// Moves the camera toward its director's goal for `now_ms`, on a view `aspect` wide, and
    /// keeps its eye above the floor and the cut.
    pub(in crate::app) fn drive_camera(&mut self, now_ms: f64, aspect: f32, css: (f32, f32)) {
        if self.rear.active {
            self.step_rear_control(now_ms);
            let lowest_eye_m = self.lowest_eye_m(None);
            self.update_rear_camera(now_ms, lowest_eye_m);
            self.fade_in_the_way(now_ms, aspect);
            return;
        }
        if self
            .pause_told
            .as_ref()
            .is_some_and(|told| told.winner.is_some())
        {
            self.director.finish_beat(now_ms);
        }
        if self.reinforcement_shot.as_ref().is_some_and(|shot| {
            now_ms >= shot.until_ms
                || self.director.focus() != &Focus::Follow
                || self.exchange.contact().is_some()
                || self.gallery.is_some()
        }) {
            self.reinforcement_shot = None;
        }
        let subject = self.camera_subject(now_ms);
        let mut goal = self.camera_goal(subject.as_ref(), now_ms, aspect, css);
        // A flight or a fall already eases along a timed arc. A second
        // full-length spring would lag behind contact.
        let travelling = self
            .planned_shot
            .as_ref()
            .and_then(|shot| shot.take)
            .is_some_and(|take| take.contact_angle() || matches!(take.name, "pass" | "landing"));
        // The turn order is hidden on the landing. Track the rendered torso
        // as it moves away from the grid centre. Ease down only as it settles.
        if self.letterboxed
            && aspect >= 4. / 3.
            && let Some(plan) = &self.planned_shot
            && plan.take.is_some_and(|t| t.name == "landing")
            && let Focus::Combatant(id) = self.director.focus()
            && let Some(body) = self.models.anchors(id)
            && let Some(pose) = &mut goal
        {
            if let Some(partner) = plan.fall_partner.as_deref() {
                if let (Some(standing), Some(a), Some(b)) = (
                    self.models.anchors(partner),
                    self.movers.get(partner),
                    self.movers.get(id),
                ) {
                    self.camera.fov = pose.frame_landing(
                        [standing.head, body.head],
                        [a.at(now_ms), b.at(now_ms)],
                        self.models.weapon_anchors(partner).map(|p| p.tip_world_pos),
                        self.camera.fov,
                        aspect,
                    );
                }
            } else {
                let u = ((now_ms - plan.since_ms) / 430.).clamp(0., 1.) as f32;
                pose.centre_fall(body.chest, u * u * (3. - 2. * u));
            }
        }
        // A step inside long reach moves the posed body away from its
        // grid base. Include that displacement in the live two-shot.
        if let Some((_, Subject::TwoShot { actor, target })) = &subject
            && let Some(pose) = &mut goal
            && self
                .planned_shot
                .as_ref()
                .is_some_and(|shot| shot.take.is_some_and(|t| t.impact_strength() > 0.))
            && let Some((seq, at)) = self.exchange.contact()
            && let Some(line) = self
                .battle
                .as_ref()
                .and_then(|b| b.feed.iter().find(|l| l.seq == seq))
            && line
                .cue
                .as_ref()
                .is_some_and(|c| c.kind == crate::wire::CueKind::Melee)
        {
            if self
                .planned_shot
                .as_ref()
                .and_then(|s| s.take)
                .is_some_and(|t| t.name == "parry")
            {
                pose.balance_parry(*actor, *target, (self.camera.fov, aspect));
            } else {
                let class = line
                    .cue
                    .as_ref()
                    .and_then(|c| c.attack.as_deref())
                    .and_then(crate::weapons::srd_weapon_spec)
                    .map(|s| s.class);
                let view = (self.camera.fov, aspect);
                let delta = ((now_ms - at) * 0.001) as f32;
                pose.balance_melee(
                    *actor,
                    *target,
                    view,
                    delta,
                    class,
                    self.planned_shot
                        .as_ref()
                        .is_some_and(|p| p.take.is_some_and(|t| t.name == "answer")),
                );
                if css.0 > 820. && css.1 > 500. {
                    pose.centre_hit(
                        *actor,
                        *target,
                        view,
                        delta,
                        class,
                        self.exchange.hit_pan(now_ms),
                    );
                }
            }
        }
        let mut arrival = if self.reinforcement_shot.is_some() || travelling {
            1.
        } else {
            0.
        };
        // Ease back from the tracking lens as the last stride brakes.
        // Show the surrounding lattice without cutting or slowing the turn.
        if let Some((id, Subject::Move { .. })) = &subject
            && let Some(mover) = self.movers.get(id)
            && let Some(pose) = &mut goal
        {
            let left = mover.walk.finished_ms() - now_ms;
            if let Some(plan) = self.planned_shot.as_ref()
                && let Some((fitted, destination)) = plan.arrival
            {
                let age_ramp = (((now_ms - plan.since_ms - 100.) / 300.) as f32).clamp(0., 1.);
                let smooth = age_ramp * age_ramp * (3. - 2. * age_ramp);
                let lift = follow::arrival_lift(left) * smooth;
                if lift > 0. {
                    let lens = follow::ARRIVAL_FOV;
                    let mut wide = follow::arrive(fitted, destination, left);
                    wide.distance_m = wide.distance_m.min(pose.distance_m * 1.45);
                    arrival = lift;
                    *pose = follow::Take::travel(*pose, wide, lift);
                    self.camera.fov += (lens - self.camera.fov) * lift;
                    self.camera.aperture += (3.2 - self.camera.aperture) * lift;
                }
            }
        }
        if let Some(panel) = &self.tilt_controls {
            let aperture = panel.aperture.value();
            if aperture > 0. {
                self.camera.aperture = aperture.max(1.);
            }
        }
        let lowest_eye_m = self.lowest_eye_m(subject.as_ref().map(|(_, subject)| subject));
        if let Some(mut pose) = self
            .director
            .step(goal, self.camera.pose(), now_ms, arrival)
        {
            // The missile is already interpolated on the stage clock. The
            // ordinary follow spring would trail behind it by several metres.
            if let Some((_, Subject::TwoShot { actor, target })) = &subject
                && let Some(plan) = &self.planned_shot
                && plan.take.is_some_and(|t| t.name == "pass")
                && let Some((seq, release)) = self.exchange.release()
                && let Some((_, impact)) = self.exchange.contact()
                && let Some(at) = self.stage.missile_at(seq, now_ms)
            {
                let t = ((now_ms - release) / (impact - release).max(1.)) as f32;
                pose = follow::Coverage::chase([*actor, *target], plan.start.yaw, at, t);
                self.camera.fov = 2. * (10.125_f32 / 52.).atan();
                if self
                    .tilt_controls
                    .as_ref()
                    .is_none_or(|p| p.aperture.value() <= 0.)
                {
                    self.camera.aperture = 2.8;
                }
            }
            if let Some(plan) = &self.planned_shot
                && let Some((entry, impact)) = plan.incoming
            {
                (pose, self.camera.fov) = follow::Coverage::receive_move(
                    pose,
                    entry,
                    self.camera.fov,
                    aspect,
                    now_ms - plan.since_ms,
                    impact - plan.since_ms,
                );
            }
            self.camera.set_pose(pose);
        }
        // Each hand-over between the follow and a held focus, with its reason.
        let changes: Vec<VfxLogEntry> = self
            .director
            .take_changes()
            .into_iter()
            .map(|change| {
                let what = if change.focus == Focus::Follow {
                    "resumed"
                } else {
                    "suspended"
                };
                let part = format!(
                    "follow/{what}/focus:{}/reason:{}",
                    change.focus.key(),
                    change.reason
                );
                camera_entry(part, true, change.at_ms, 0.0)
            })
            .collect();
        if !changes.is_empty() {
            self.stage.record(changes, LogClock::Stage);
        }
        self.note_camera_subject(subject, goal, now_ms, aspect, css);
        self.camera.set_lowest_eye(lowest_eye_m);
        self.fade_in_the_way(now_ms, aspect);
    }

    /// Logs a new camera subject as `feel:camera` with the distance and the acting figure's
    /// height on the screen the follow planned, and again once its glide has settled with what the
    /// camera shows (`measure_camera`).
    fn note_camera_subject(
        &mut self,
        subject: Option<(String, Subject)>,
        goal: Option<follow::Pose>,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) {
        let (Some((who, subject)), Some(goal)) = (subject, goal) else {
            // The camera stops filming anyone: say why it stands still.
            if self.camera_shot.take().is_some() {
                let part = format!("none/focus:{}", self.director.focus().key());
                self.stage
                    .record(vec![camera_entry(part, true, now_ms, 0.0)], LogClock::Stage);
            }
            return;
        };
        let key = format!("{}/actor:{who}", subject.key());
        if self
            .camera_shot
            .as_ref()
            .is_some_and(|shot| shot.key == key)
        {
            if let Some(shot) = &mut self.camera_shot {
                shot.subject = subject;
            }
            return;
        }
        let view_px = css.1.max(1.0);
        let share = follow::figure_share(&subject.actor(), &goal, self.camera.fov, aspect);
        let glide_ms = f64::from(self.director.settings().glide_s) * 1000.0;
        let part = format!(
            "{key}/planned/distance_m:{:.2}/figure_px:{:.0}/view_px:{view_px:.0}/pitch_deg:{:.0}",
            goal.distance_m,
            share * view_px,
            goal.pitch.to_degrees(),
        );
        self.stage.record(
            vec![camera_entry(part, true, now_ms, glide_ms)],
            LogClock::Stage,
        );
        self.camera_shot = Some(CameraShot {
            key,
            subject,
            settled_ms: now_ms + glide_ms + CAMERA_SETTLE_MS,
            since_ms: now_ms,
            measured: false,
        });
    }

    /// Once a subject's glide has settled, logs what the filmed `camera` shows of its acting
    /// figure: the eye's distance to it and its height on the screen, in CSS pixels.
    pub(in crate::app) fn measure_camera(
        &mut self,
        camera: &CameraFrame,
        css: (f32, f32),
        now_ms: f64,
    ) {
        let Some(shot) = self.camera_shot.as_mut().filter(|shot| !shot.measured) else {
            return;
        };
        if now_ms < shot.settled_ms {
            return;
        }
        shot.measured = true;
        let actor = shot.subject.actor();
        let head = [actor.feet[0], actor.feet[1] + actor.height_m, actor.feet[2]];
        let figure_px = match (
            camera.project(actor.feet, css.0, css.1),
            camera.project(head, css.0, css.1),
        ) {
            (Some(feet), Some(head)) => (feet[1] - head[1]).abs(),
            _ => 0.0,
        };
        let middle = [
            actor.feet[0],
            actor.feet[1] + actor.height_m * 0.5,
            actor.feet[2],
        ];
        let distance_m = (0..3)
            .map(|axis| (camera.eye[axis] - middle[axis]).powi(2))
            .sum::<f32>()
            .sqrt();
        let part = format!(
            "{}/shown/distance_m:{distance_m:.2}/figure_px:{figure_px:.0}/view_px:{:.0}",
            shot.key, css.1
        );
        let since_ms = shot.since_ms;
        self.stage.record(
            vec![camera_entry(part, false, now_ms, now_ms - since_ms)],
            LogClock::Stage,
        );
    }
}

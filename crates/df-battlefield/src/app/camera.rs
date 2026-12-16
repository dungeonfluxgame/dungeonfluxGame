//! Automated camera director, shot planning (`PlannedShot`), subject selection, goal framing,
//! and camera settlement measurement.

use wasm_bindgen::JsCast;
use web_sys::HtmlElement;

use crate::animator::{ATTACK_EVENT, SPELL_EVENT};
use crate::camera::{CameraFrame, FIELD_OF_VIEW, OrbitCamera};
use crate::director::Focus;
use crate::figures::Pose;
use crate::follow::{self, Subject, framing};
use crate::motion::space_centre;
use crate::vfx_stage::LogClock;
use crate::wire::{CreatureSize, VfxLogEntry, VfxPhase};

use super::figures::{pose_shown, procedural_wolf, staff_caster};
use super::state::spell_subject;
use super::{
    App, CAMERA_SETTLE_MS, EYE_CLEARANCE_M, LOCAL_FLOOR_M, RESULT_CORNER, SURVIVORS_KEY,
    TARGET_KEY, WALK_LEAD_MS, feel_entry,
};

/// What the camera films, for its `feel:camera` log lines.
/// The camera's goal as planned for a shot, kept while the shot lasts so the camera never searches
/// its turns again mid-shot (a walk step or its own glide would flip it round the table): its key
/// (the shot's, or `battle` for Home's overview), the view's aspect, how many figures stand and
/// lie when it is an overview, where its actor's feet stood (the goal follows a walker by that
/// much, its turn, tilt and distance held) and the pose.
pub(super) struct PlannedShot {
    // Captured at contact. Initiative can advance before the body settles.
    pub(super) fall_partner: Option<String>,
    /// The receiver's first frame after a physical flight. Ground dice must
    /// land here, not under the moving close-up camera.
    pub(super) receive: Option<follow::Pose>,
    // Entrance point and contact time, latched once at the incoming cut.
    pub(super) incoming: Option<([f32; 3], f64)>,
    pub(super) wide_launch: bool,
    // Fixed at the start of the shot. Never change sides during the crane.
    pub(super) arrival: Option<(follow::Pose, [f32; 3])>,
    pub(super) take: Option<follow::Take>,
    pub(super) start: follow::Pose,
    pub(super) since_ms: f64,
    pub(super) contact_ms: Option<f64>,
    pub(super) lens_from: [f32; 2],
    pub(super) key: String,
    pub(super) aspect: f32,
    pub(super) figures: (usize, usize),
    pub(super) feet: [f32; 3],
    pub(super) pose: follow::Pose,
}

impl PlannedShot {
    pub(super) fn sample(
        &self,
        camera: &mut OrbitCamera,
        feet: [f32; 3],
        now_ms: f64,
        glide: f32,
    ) -> follow::Pose {
        let elapsed = (now_ms - self.since_ms).max(0.);
        // The analytical critical spring stays in phase with the distance spring, even
        // when one of the two lenses is much longer than the other.
        let x = (elapsed as f32 * 0.006 / glide.max(0.001)).min(30.);
        let zoom = 1. - (1. + x) * (-x).exp();
        let mut pose = self.pose;
        let (mut fov, mut aperture) = (FIELD_OF_VIEW, 5.6);
        if let Some(take) = self.take {
            let t = take.shot_phase(elapsed, self.contact_ms.map(|at| now_ms - at));
            pose = take.drift(follow::Take::travel(self.start, self.pose, t), elapsed);
            fov = take.opening_fov(t);
            aperture = take.iris(t);
            if self.wide_launch
                && let Some(release) = self.contact_ms
            {
                // Open the 62 mm portrait to roughly 42 mm through release.
                // Keep the eye on the checked path while revealing the flight.
                let u = ((now_ms - release + 460.) / 550.).clamp(0., 1.) as f32;
                let reveal = u * u * (3. - 2. * u);
                fov *= 1. + 0.46 * reveal;
                aperture += 1.6 * reveal;
            }
            if take.impact_strength() > 0.
                && self.aspect >= 1.2
                && let Some(contact) = self.contact_ms
            {
                // Rack the zoom across contact, then return enough space for
                // the reaction and the next die. Headroom limits the crop.
                pose = take.impact_pose(pose, now_ms - contact);
                let punch = take.impact_zoom(now_ms - contact) * take.impact_strength();
                fov *= 1. - 0.16 * punch;
                aperture += 0.40 * punch;
            }
        }
        camera.fov = self.lens_from[0] + (fov - self.lens_from[0]) * zoom;
        camera.aperture = self.lens_from[1] + (aperture - self.lens_from[1]) * zoom;
        pose.target = std::array::from_fn(|axis| pose.target[axis] + feet[axis] - self.feet[axis]);
        pose
    }
}

pub(super) struct CameraShot {
    /// `<subject>/actor:<id>[/target:<id>]`.
    pub(super) key: String,
    pub(super) subject: Subject,
    pub(super) since_ms: f64,
    /// When its glide has settled and what the camera shows is measured.
    pub(super) settled_ms: f64,
    pub(super) measured: bool,
}

/// A `feel:camera` line for the effect log, on the stage's clock.
fn camera_entry(part: String, start: bool, at_ms: f64, duration_ms: f64) -> VfxLogEntry {
    feel_entry(
        "feel:camera",
        part,
        if start {
            VfxPhase::Start
        } else {
            VfxPhase::End
        },
        at_ms,
        duration_ms,
    )
}

impl App {
    /// Moves the camera toward its director's goal for `now_ms`, on a view `aspect` wide, and
    /// keeps its eye above the floor and the cut.
    pub(super) fn drive_camera(&mut self, now_ms: f64, aspect: f32, css: (f32, f32)) {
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

    /// the room never tips the camera into a plunge; with no subject (Home, a free camera) over
    /// the highest floor anywhere. The follow keeps its eye out of solid squares itself
    /// (`follow::Scenery::covers`). The roof cutaway (a development option) does not raise it:
    /// the view cut clears the eye's way.
    pub(super) fn lowest_eye_m(&self, subject: Option<&Subject>) -> f32 {
        let Some(battle) = self.battle.as_ref() else {
            return f32::NEG_INFINITY;
        };
        let grid = &battle.grid;
        let Some(subject) = subject else {
            let floors = grid.heights.iter().flatten();
            return floors.fold(grid.origin_m[1], |high, floor| high.max(*floor)) + EYE_CLEARANCE_M;
        };
        let mut filmed: Vec<[f32; 3]> =
            subject.figures().iter().map(|figure| figure.feet).collect();
        match *subject {
            Subject::Move { ahead, .. } => filmed.push(ahead),
            Subject::Area { centre, .. } => filmed.push(centre),
            Subject::Idle(_) | Subject::TwoShot { .. } => {}
        }
        let near = |col: u16, row: u16| {
            let x = grid.origin_m[0] + (f32::from(col) + 0.5) * grid.square_m;
            let z = grid.origin_m[2] + (f32::from(row) + 0.5) * grid.square_m;
            filmed
                .iter()
                .any(|feet| (feet[0] - x).hypot(feet[2] - z) <= LOCAL_FLOOR_M)
        };
        let local = (0..grid.rows)
            .flat_map(|row| (0..grid.cols).map(move |col| (col, row)))
            .filter(|&(col, row)| near(col, row))
            .filter_map(|(col, row)| grid.height_m(col, row))
            .fold(f32::NEG_INFINITY, f32::max);
        filmed.iter().fold(local, |high, feet| high.max(feet[1])) + EYE_CLEARANCE_M
    }

    /// The pose the camera should glide to at `now_ms` for `subject` (the follow's or a held
    /// combatant's); the whole battle on Home; `None` leaves it where it is. Each shot is planned
    /// once ([`PlannedShot`]) from the last plan's turn, and held while it lasts: a walker's goal
    /// moves with it, its turn, tilt and distance kept; an overview is planned again only when a
    /// figure falls or rises, or the view's shape changes.
    fn camera_goal(
        &mut self,
        subject: Option<&(String, Subject)>,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) -> Option<follow::Pose> {
        let focus = self.director.current(now_ms).clone();
        let key = match (&focus, subject) {
            (Focus::Free, _) => {
                self.planned_shot = None;
                return None;
            }
            (Focus::Battle, _) => "battle",
            (_, Some((key, _))) => key.as_str(),
            (_, None) => return None,
        };
        let overview = key == "battle" || key.starts_with(SURVIVORS_KEY);
        let figures = if overview {
            let (standing, fallen, _) = self.overview_figures(now_ms);
            (standing.len(), fallen.len())
        } else {
            (0, 0)
        };
        // A walker's goal moves with it; an overview's stays.
        let mut feet = subject
            .filter(|_| !overview && self.reinforcement_shot.is_none())
            .map_or([0.0; 3], |(_, subject)| subject.actor().feet);
        let glide = self.director.settings().glide_s;
        let kind = subject.map_or("wide", |(_, subject)| subject.key());
        // A second attack against the same target is a fresh setup. Damage and
        // reaction lines stay in the same shot as the attack they resolve.
        let action = self
            .exchange
            .contact()
            .filter(|_| focus == Focus::Follow && matches!(kind, "two_shot" | "area"));
        let seed = if matches!(focus, Focus::Combatant(_)) || kind == "move" {
            // A held close-up spans the change of initiative without a second cut.
            0
        } else {
            action.map_or(self.turn_started_seq, |(seq, _)| seq)
        };
        let flight = action.and_then(|(seq, impact)| {
            let (_, release) = self.exchange.release().filter(|(s, _)| *s == seq)?;
            let (_, Subject::TwoShot { actor, target }) = subject? else {
                return None;
            };
            let crossing = (actor.feet[0] - target.feet[0]).hypot(actor.feet[2] - target.feet[2]);
            if crossing < 2.2 {
                return None;
            }
            let magic = self
                .battle
                .as_ref()
                .and_then(|b| b.feed.iter().find(|l| l.seq == seq))
                .and_then(|l| l.cue.as_ref())
                .is_some_and(|c| c.spell.is_some());
            let track = !magic && aspect >= 1.2 && impact - release >= 860. && crossing >= 11.;
            let mut angle = if track && now_ms >= release {
                if now_ms < impact - follow::Coverage::reverse_lead(release, impact) {
                    follow::Coverage::Pass
                } else {
                    follow::Coverage::Receive
                }
            } else {
                follow::Coverage::projectile(release, impact, now_ms, magic, aspect)
            };
            if magic && aspect >= 1.2 && impact - release < 1. {
                angle = if now_ms < release - 55. {
                    follow::Coverage::Draw
                } else {
                    follow::Coverage::Pass
                };
            }
            if angle == follow::Coverage::Receive
                && self.planned_shot.as_ref().is_some_and(|plan| {
                    plan.take.is_some_and(|t| t.name == "draw")
                        && plan.contact_ms == Some(release)
                        && now_ms < plan.since_ms + 690.
                })
            {
                angle = follow::Coverage::Draw;
            }
            if angle == follow::Coverage::Draw
                && !magic
                && self
                    .battle
                    .as_ref()
                    .and_then(|b| b.feed.iter().find(|l| l.seq == seq))
                    .and_then(|l| l.cue.as_ref()?.attack.as_deref())
                    .and_then(crate::weapons::srd_weapon_spec)
                    .is_some_and(|spec| spec.class == df_rig::WeaponClass::Bow)
            {
                // Derive the angle from the acting turn, so rebuilding the
                // camera or seeking to this beat never changes the cut.
                let previous = self.battle.as_ref().map_or(0, |battle| {
                    battle
                        .feed
                        .iter()
                        .filter(|line| {
                            line.seq > self.turn_started_seq
                                && line.seq < seq
                                && line.kind == ATTACK_EVENT
                                && line.actor == battle.active
                                && line
                                    .cue
                                    .as_ref()
                                    .and_then(|c| c.attack.as_deref())
                                    .and_then(crate::weapons::srd_weapon_spec)
                                    .is_some_and(|s| s.class == df_rig::WeaponClass::Bow)
                        })
                        .count()
                });
                angle = if previous % 2 == 1 {
                    follow::Coverage::BowReturn
                } else {
                    follow::Coverage::Bow
                };
            }
            feet = angle.figure(*actor, *target).feet;
            Some((angle, release))
        });
        let card = if (self.director.introducing()
            || (self.cast_review && !self.director.filming_fall()))
            && let Focus::Combatant(id) = &focus
        {
            self.battle
                .as_ref()
                .and_then(|b| b.combatants.iter().enumerate().find(|(_, c)| c.id == *id))
                .map(|(index, actor)| {
                    let mut shot = if self.cast_review {
                        follow::Take::cast_portrait(index)
                    } else if self.intro.before_call() {
                        follow::Take::introduction(index)
                    } else {
                        follow::Take::first_actor(index)
                    };
                    // Look into the shield face instead of down its edge.
                    if actor
                        .visual
                        .as_ref()
                        .and_then(|v| v.loadout.as_ref())
                        .and_then(|l| l.off_hand.as_deref())
                        == Some("shield")
                    {
                        shot.turn = 0.16;
                    }
                    shot
                })
        } else {
            None
        };
        let setup = card.map_or_else(
            || flight.map_or("pair", |(angle, _)| angle.take().name),
            |take| take.name,
        );
        // Let the cheer play in close-up, then return to the result on
        // the battlefield. This is still Follow, so manual control wins.
        let tableau = key.starts_with(SURVIVORS_KEY)
            && self.planned_shot.as_ref().is_some_and(|plan| {
                plan.take.is_some_and(|take| {
                    take.name == "tableau"
                        || (take.name == "victory" && now_ms >= plan.since_ms + 6300.)
                })
            });
        let setup = if self.reinforcement_shot.is_some() {
            "reinforcements"
        } else if tableau {
            "tableau"
        } else {
            setup
        };
        let key = format!("{}/{kind}/{key}/{seed}/{setup}", focus.key());
        if let Some(planned) = self.planned_shot.as_ref().filter(|planned| {
            planned.key == key
                && (planned.aspect - aspect).abs() < 1e-3
                && planned.figures == figures
                && planned.arrival.is_none_or(|(_, end)| {
                    subject.is_some_and(|(id, _)| {
                        self.movers
                            .get(id)
                            .is_some_and(|m| m.walk.destination() == end)
                    })
                })
        }) {
            return Some(planned.sample(&mut self.camera, feet, now_ms, glide));
        }
        let yaw_from = self
            .planned_shot
            .as_ref()
            .map_or_else(|| self.camera.pose().yaw, |planned| planned.pose.yaw);
        let mut lens_from = [self.camera.fov, self.camera.aperture];
        let victory = key.contains(SURVIVORS_KEY);
        let landing = matches!(
            &focus,
            Focus::Combatant(id) if self.battle.as_ref().is_some_and(|battle| {
                battle.combatants.iter().any(|c| c.id == *id && c.hit_points <= 0)
            })
        );
        // Continue a lethal reaction in the same shot if we are already
        // looking at this defender. An unrelated death gets its own insert.
        let follow_fall = landing
            && self.planned_shot.as_ref().is_some_and(|p| {
                p.take.is_some_and(|t| t.name == "receive")
                    && matches!(&focus, Focus::Combatant(id) if p.key.split_once(TARGET_KEY)
                    .and_then(|(_,tail)| tail.split('/').next()) == Some(id.as_str()))
            });
        let mut arrival = None;
        let mut fall_partner = None;
        let mut wide_launch = false;
        let mut receive = None;
        let (take, start, pose) = if let Some(group) = &self.reinforcement_shot {
            let mut routes = Vec::new();
            let mut others = Vec::new();
            for actor in &self.battle.as_ref()?.combatants {
                let Some(figure) = self.camera_obstacle(actor, now_ms) else {
                    continue;
                };
                if group.ids.contains(&actor.id) {
                    let walk = &self.movers.get(&actor.id)?.walk;
                    let start = follow::Figure {
                        feet: *walk.route().first()?,
                        ..figure
                    };
                    routes.push((
                        start,
                        follow::Figure {
                            feet: walk.destination(),
                            ..figure
                        },
                    ));
                } else {
                    others.push(figure);
                }
            }
            let room = self.camera_room(css, None);
            let (start, pose) = follow::reinforcements(&routes, &others, yaw_from, aspect, &room)?;
            (Some(follow::Take::reinforcements()), start, pose)
        } else if let Some(take) = card {
            let (id, subject) = subject?;
            let room = self.camera_room(css, Some(subject));
            let facing = self.movers.get(id).map_or(yaw_from, |m| m.heading);
            let pose =
                follow::portrait(&[subject.actor()], facing, take, (take.fov, aspect), &room)?;
            let start = follow::Pose {
                distance_m: pose.distance_m * 1.07,
                yaw: pose.yaw + take.turn * 0.20,
                ..pose
            };
            (Some(take), start, pose)
        } else if focus == Focus::Follow && !overview {
            let (subject_key, subject) = subject?;
            let mut room = self.camera_room(css, Some(subject));
            let top_pad = if matches!(subject, Subject::TwoShot { .. }) {
                0.165
            } else {
                0.125
            };
            room.frame.top = room.frame.top.max(top_pad);
            room.frame.bottom = room.frame.bottom.min(0.90);
            let others = self.bystanders(subject, now_ms);
            if let (Some((angle, _)), Subject::TwoShot { actor, target }) = (flight, subject) {
                let quadruped = subject_key.split_once(TARGET_KEY).is_some_and(|(_, id)| {
                    self.battle.as_ref().is_some_and(|battle| {
                        battle
                            .combatants
                            .iter()
                            .any(|c| c.id == id && procedural_wolf(c))
                    })
                });
                let group: Vec<_> = self
                    .battle
                    .as_ref()
                    .and_then(|battle| {
                        let area = battle.feed.iter().find(|l| l.seq == seed)?.area.as_ref()?;
                        Some(
                            battle
                                .combatants
                                .iter()
                                .filter(|c| {
                                    battle.active.as_deref() != Some(c.id.as_str())
                                        && area.intersects(c)
                                })
                                .filter_map(|c| self.camera_obstacle(c, now_ms))
                                .collect(),
                        )
                    })
                    .unwrap_or_default();
                wide_launch = angle == follow::Coverage::Draw && group.len() >= 4 && aspect >= 1.2;
                // Keep the oblique staff broadside to the lens. Looking
                // along it projects its illuminated head over the face.
                // The following pass inherits this screen direction.
                let staff = self.battle.as_ref().is_some_and(|battle| {
                    battle
                        .combatants
                        .iter()
                        .any(|c| battle.active.as_ref() == Some(&c.id) && staff_caster(c))
                });
                let yaw_from = if staff && angle == follow::Coverage::Draw {
                    let axis =
                        (target.feet[0] - actor.feet[0]).atan2(target.feet[2] - actor.feet[2]);
                    let a = axis - std::f32::consts::FRAC_PI_3;
                    let b = axis + std::f32::consts::FRAC_PI_3;
                    if (a - yaw_from).sin().atan2((a - yaw_from).cos()).abs()
                        <= (b - yaw_from).sin().atan2((b - yaw_from).cos()).abs()
                    {
                        a
                    } else {
                        b
                    }
                } else {
                    yaw_from
                };
                let staff_focus = staff
                    .then(|| {
                        self.models
                            .weapon_anchors(self.battle.as_ref()?.active.as_deref()?)
                    })
                    .flatten()
                    .map(|a| a.tip_world_pos);
                let (start, pose) = if angle == follow::Coverage::Pass
                    && (group.len() > 1 || staff_focus.is_some())
                {
                    follow::Coverage::burst(
                        [*actor, *target],
                        &group,
                        yaw_from,
                        aspect,
                        &room,
                        staff_focus,
                    )
                } else {
                    angle.compose(
                        [*actor, *target],
                        &others,
                        yaw_from,
                        aspect,
                        &room,
                        follow::Receiver {
                            quadruped,
                            heading: subject_key
                                .split_once(TARGET_KEY)
                                .and_then(|(_, id)| self.movers.get(id))
                                .map(|m| m.heading),
                        },
                    )
                };
                if angle == follow::Coverage::Pass
                    && action.is_some_and(|(seq, _)| self.stage.missile_at(seq, now_ms).is_some())
                {
                    let receiver = follow::Receiver {
                        quadruped,
                        heading: subject_key
                            .split_once(TARGET_KEY)
                            .and_then(|(_, id)| self.movers.get(id))
                            .map(|m| m.heading),
                    };
                    let (framing, _) = follow::Coverage::Receive.compose(
                        [*actor, *target],
                        &others,
                        pose.yaw,
                        aspect,
                        &room,
                        receiver,
                    );
                    receive = Some(framing);
                }
                (Some(angle.take()), start, pose)
            } else {
                let previous = self.planned_shot.as_ref();
                let outgoing = previous.and_then(|shot| shot.take).map(|t| t.name);
                let from_fall = outgoing == Some("landing")
                    && matches!(subject, Subject::Idle(_) | Subject::Move { .. });
                let mut take = if from_fall {
                    follow::Take::return_to_play()
                } else {
                    follow::Take::for_subject(subject, seed)
                };
                if let Subject::TwoShot { actor, target } = subject
                    && action.is_some()
                {
                    let line = self
                        .battle
                        .as_ref()
                        .and_then(|b| b.feed.iter().find(|l| l.seq == seed));
                    let critical = line.is_some_and(|l| l.shots.iter().any(|s| s.critical));
                    let last = self.planned_shot.as_ref().and_then(|p| p.take);
                    let weapon = line
                        .and_then(|l| l.cue.as_ref())
                        .filter(|cue| cue.kind == crate::wire::CueKind::Melee)
                        .and_then(|cue| cue.attack.as_deref())
                        .and_then(crate::weapons::srd_weapon_spec)
                        .map(|s| s.class);
                    take = if line.is_some_and(crate::animator::Crossing::applies) {
                        follow::Take::parry()
                    } else if !critical
                        && weapon == Some(df_rig::WeaponClass::Polearm)
                        && target.height_m > 1.4 * actor.height_m
                    {
                        follow::Take::unequal(last)
                    } else if !critical
                        && (weapon == Some(df_rig::WeaponClass::Dagger)
                            || (weapon == Some(df_rig::WeaponClass::OneHandedHafted)
                                && (target.height_m / actor.height_m.max(0.1)) < 1.33
                                && (target.feet[0] - actor.feet[0])
                                    .hypot(target.feet[2] - actor.feet[2])
                                    < 2.4))
                    {
                        follow::Take::close_exchange(last)
                    } else if !critical
                        && matches!(
                            weapon,
                            Some(
                                df_rig::WeaponClass::TwoHandedHafted
                                    | df_rig::WeaponClass::TwoHandedBlade
                            )
                        )
                    {
                        let reply = self.battle.as_ref().is_some_and(|battle| {
                            battle.feed.iter().any(|line| {
                                line.seq > self.turn_started_seq
                                    && line.seq < seed
                                    && line.kind == ATTACK_EVENT
                                    && line.actor == battle.active
                            })
                        });
                        take.heavy_exchange(reply)
                    } else {
                        take.melee(critical, last)
                    };
                }
                // Compose against all bystanders (including large creatures) so foreground
                // figures never photobomb melee exchanges or close-ups.
                let visible = &others[..];
                let yaw_from = if let Subject::TwoShot { actor, target } = subject
                    && let Some(plan) = previous
                    && let Some(partner) = plan.fall_partner.as_deref()
                    && subject_key
                        .split_once(TARGET_KEY)
                        .is_some_and(|(id, _)| id == partner)
                    && let Some(last) = &self.camera_shot
                {
                    plan.pose
                        .next_exchange_yaw(*actor, last.subject.actor(), *target)
                } else {
                    yaw_from
                };
                let pose = follow::compose_take(
                    subject,
                    visible,
                    yaw_from,
                    (take.fov, aspect),
                    &room,
                    Some(take),
                );
                if let Subject::Move { walker, .. } = subject
                    && let Some(board) = &self.battle
                    && let Some(actor) = board.combatants.iter().find(|a| a.id == *subject_key)
                    && let Some(mover) = self.movers.get(subject_key)
                {
                    let last = mover.walk.destination();
                    let square = board.grid.square_m;
                    let footprint = f32::from(actor.size.squares());
                    let mut threats: Vec<_> = board
                        .combatants
                        .iter()
                        .filter(|a| a.side != actor.side)
                        .filter_map(|a| self.camera_figure(a, now_ms))
                        .filter_map(|f| {
                            let d = (f.feet[0] - last[0]).hypot(f.feet[2] - last[2]);
                            (d < (4.25 + 0.5 * footprint) * square).then_some((d, f))
                        })
                        .collect();
                    threats.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let nearby: Vec<_> = threats.iter().take(3).map(|(_, f)| *f).collect();
                    let shot = follow::Arrival {
                        path: mover.walk.route(),
                        walker: *walker,
                        square,
                        footprint,
                        nearby: &nearby,
                    };
                    arrival = Some((
                        shot.compose(pose, (follow::ARRIVAL_FOV, aspect), &room),
                        last,
                    ));
                }
                // Movement often arrives only a few frames after initiative.
                // Pick up the crane at its actual height without another cut.
                let continuing = outgoing == Some("return")
                    && matches!(subject, Subject::Move { .. })
                    && previous.is_some_and(|plan| {
                        now_ms - plan.since_ms < 1620.
                            && plan.key.split('/').nth(2) == Some(subject_key.as_str())
                    });
                let start = if continuing && !follow::Take::requires_cut(self.camera.pose(), pose) {
                    self.camera.pose()
                } else {
                    take.entrance(pose, subject, visible, aspect, &room)
                };
                (Some(take), start, pose)
            }
        } else if tableau {
            let mut wide = follow::Take::insert(true);
            wide.name = "tableau";
            wide.fov = FIELD_OF_VIEW;
            wide.aperture = 6.3;
            // The cast has just turned toward each other. Stay on their
            // front side for the final wide instead of looking past rubble
            // at the backs of their heads.
            let (standing, fallen, facing) = self.overview_figures(now_ms);
            let mut room = self.camera_room(css, None);
            room.frame.top = room.frame.top.max(0.18);
            let shot = follow::Overview {
                standing: &standing,
                fallen: &fallen,
                footprint: &[],
                facing,
                pitch: follow::OVERVIEW_PITCH,
                highest_pitch: follow::HIGHEST_PITCH,
            };
            let mut pose = follow::overview(&shot, yaw_from, (wide.fov, aspect), &room)?;
            // Allow for the full-height result banner above the back rank.
            pose.distance_m *= 1.025;
            (Some(wide), pose, pose)
        } else {
            let mut insert = (victory || landing).then(|| follow::Take::insert(victory));
            let paired = if landing
                && !follow_fall
                && self.letterboxed
                && self.director.filming_fall()
                && !self.dev_panels
                && self
                    .planned_shot
                    .as_ref()
                    .and_then(|s| s.take)
                    .is_some_and(|t| t.impact_strength() > 0.)
                && let Focus::Combatant(id) = &focus
                && let Some(previous) = self.camera_shot.as_ref()
                && let Some((partner, target_id)) = previous
                    .key
                    .strip_prefix("two_shot/actor:")
                    .and_then(|pair| pair.split_once(TARGET_KEY))
                && target_id == id
                && let Subject::TwoShot { actor, target } = &previous.subject
                && let Some(anchors) = self.models.anchors(id)
            {
                let lens = follow::Take::paired_landing();
                follow::paired_fall(
                    [*actor, *target],
                    self.camera.pose(),
                    anchors.head,
                    anchors.chest,
                    (lens.fov, aspect),
                    &self.camera_room(css, None),
                )
                .inspect(|_| {
                    insert = Some(lens);
                    fall_partner = Some(partner.to_owned());
                })
            } else {
                None
            };
            let view = (insert.map_or(FIELD_OF_VIEW, |t| t.fov), aspect);
            let pose = paired
                .or_else(|| self.plan_camera_goal(&focus, subject, yaw_from, now_ms, view, css))?;
            let start = if follow_fall {
                self.camera.pose()
            } else {
                pose
            };
            (insert, start, pose)
        };
        // The reverse angle begins in flight and pushes through the reaction,
        // instead of completing its move before the first frame of the cut.
        let contact_ms = match flight {
            Some((
                follow::Coverage::Draw | follow::Coverage::Bow | follow::Coverage::BowReturn,
                release,
            )) => Some(release),
            Some((follow::Coverage::Receive, _)) => None,
            Some((follow::Coverage::Pass, _)) | None => action.map(|(_, at)| at),
        };
        // Cut only at the start of a setup. World dice retain their original
        // landing locations across the edit and the HUD carries the result.
        // A fresh attack can already have dice in flight on the first
        // frame after a fall. Do not glide past the previous casualty
        // while the caption names someone else.
        let new_pair = matches!(subject, Some((_, Subject::TwoShot { .. })))
            && action.is_some()
            && self.planned_shot.as_ref().is_some_and(|old| {
                old.take.is_some_and(|t| t.name == "landing")
                    || old.key.split_once(TARGET_KEY).is_some_and(|(_, old)| {
                        key.split_once(TARGET_KEY)
                            .is_some_and(|(_, new)| old.split('/').next() != new.split('/').next())
                    })
            });
        let wave_cut = self.reinforcement_shot.is_some()
            || self
                .planned_shot
                .as_ref()
                .and_then(|p| p.take)
                .is_some_and(|t| t.name == "reinforcements");
        let idle_flash = take.is_some_and(|t| matches!(t.name, "establish" | "portrait"))
            && self
                .planned_shot
                .as_ref()
                .is_some_and(|old| now_ms - old.since_ms < 550.);
        if idle_flash
            && !wave_cut
            && !new_pair
            && card.is_none()
            && flight.is_none()
            && !victory
            && !landing
            && let Some(old) = &self.planned_shot
        {
            return Some(old.sample(&mut self.camera, old.feet, now_ms, glide));
        }
        if let Some(setup) = take
            && !follow_fall
            && self.planned_shot.is_some()
            && (wave_cut
                || new_pair
                || card.is_some()
                || matches!(
                    setup.name,
                    "low" | "cross_crit" | "ots_crit" | "profile_crit" | "return"
                )
                || flight.is_some()
                || victory
                || landing
                || follow::Take::requires_cut(self.camera.pose(), start))
        {
            self.director.cut(now_ms);
            self.previous_view = None;
            self.focus_band = None;
            let phase = setup.shot_phase(0., contact_ms.map(|at| now_ms - at));
            lens_from = [setup.opening_fov(phase), setup.iris(phase)];
            self.camera.fov = lens_from[0];
            self.camera.aperture = lens_from[1];
            let incoming = follow::Take::travel(start, pose, phase);
            self.camera.set_pose(setup.drift(incoming, 0.));
        }
        let incoming = if take.is_some_and(|t| t.name == "receive")
            && aspect >= 1.2
            && let Some((seq, release)) = self.exchange.release()
            && let Some((_, at)) = self.exchange.contact()
            && at - release >= 480.
        {
            self.stage.missile_at(seq, now_ms).map(|entry| (entry, at))
        } else {
            None
        };
        let planned = PlannedShot {
            fall_partner,
            incoming,
            receive,
            wide_launch,
            arrival,
            key,
            aspect,
            figures,
            feet,
            pose,
            take,
            start,
            since_ms: now_ms,
            contact_ms,
            lens_from,
        };
        let goal = planned.sample(&mut self.camera, feet, now_ms, glide);
        self.planned_shot = Some(planned);
        Some(goal)
    }

    /// The pose [`camera_goal`](Self::camera_goal) plans for `focus` and `subject` from the turn
    /// `yaw_from`. The battle's closing shot of its winners (`SURVIVORS_KEY`) is framed as Home's
    /// overview is, over the standing cast from lower down
    /// (`follow::VICTORY_PITCH`).
    fn plan_camera_goal(
        &self,
        focus: &Focus,
        subject: Option<&(String, Subject)>,
        yaw_from: f32,
        now_ms: f64,
        view: (f32, f32),
        css: (f32, f32),
    ) -> Option<follow::Pose> {
        match focus {
            Focus::Free => None,
            Focus::Battle => {
                // The combatants alone, as the closing shot frames them: never the level's
                // empty corners, which would take the eye out past the walls and the roof.
                let room = self.camera_room(css, None);
                let (standing, fallen, _) = self.overview_figures(now_ms);
                let shot = follow::Overview {
                    standing: &standing,
                    fallen: &fallen,
                    footprint: &[],
                    facing: None,
                    pitch: follow::OVERVIEW_PITCH,
                    highest_pitch: follow::HIGHEST_PITCH,
                };
                follow::overview(&shot, yaw_from, view, &room)
            }
            Focus::Follow if subject?.0.starts_with(SURVIVORS_KEY) => {
                let mut room = self.camera_room(css, Some(&subject?.1));
                let (standing, fallen, facing) = self.overview_figures(now_ms);
                // The closing portrait belongs to the survivors. Keep their heads
                // clear of the result ribbon, even as it animates onto the screen.
                room.frame.top = room.frame.top.max(0.19).min(room.frame.bottom * 0.5);
                if !standing.is_empty() && standing.len() <= 3 {
                    let facing = facing.map_or(yaw_from, |[x, z]| x.atan2(z));
                    return follow::portrait(
                        &standing,
                        facing,
                        follow::Take::insert(true),
                        view,
                        &room,
                    );
                }
                let shot = follow::Overview {
                    standing: &standing,
                    fallen: if standing.is_empty() { &fallen } else { &[] },
                    footprint: &[],
                    facing,
                    pitch: follow::Take::insert(true).pitch,
                    highest_pitch: follow::VICTORY_HIGHEST_PITCH,
                };
                follow::overview(&shot, yaw_from, view, &room)
            }
            Focus::Combatant(_) | Focus::Follow => {
                let (_, subject) = subject?;
                let room = self.camera_room(css, Some(subject));
                let pose = follow::compose(
                    subject,
                    &self.bystanders(subject, now_ms),
                    yaw_from,
                    view,
                    &room,
                );
                if let Focus::Combatant(id) = focus
                    && let Some(c) = self
                        .battle
                        .as_ref()?
                        .combatants
                        .iter()
                        .find(|c| c.id == *id)
                    && (c.hit_points <= 0
                        || pose_shown(&self.held_poses, c, now_ms) != Pose::Standing)
                {
                    // Foreground extras fade during the insert. Do not
                    // swing behind the falling body to dodge invisible actors.
                    let blast = self.exchange.contact().and_then(|(seq, _)| {
                        let battle = self.battle.as_ref()?;
                        let line = battle.feed.iter().find(|line| line.seq == seq)?;
                        let area = line.area.as_ref()?;
                        if !self.director.filming_fall()
                            || area.shape != "sphere"
                            || !area.intersects(c)
                        {
                            return None;
                        }
                        Some(battle.grid.square_centre_m(area.origin[0], area.origin[1]))
                    });
                    if blast.is_none()
                        && self.letterboxed
                        && !self.dev_panels
                        && self.planned_shot.as_ref().is_some_and(|p| {
                            p.take.is_some_and(|t| t.impact_strength() > 0.)
                                && p.key
                                    .split_once(TARGET_KEY)
                                    .and_then(|(_, tail)| tail.split('/').next())
                                    == Some(id.as_str())
                        })
                        && let Some(body) = self.models.anchors(id)
                        && let Some(insert) = follow::fall_insert(
                            subject.actor(),
                            self.camera.pose(),
                            body.head,
                            body.chest,
                            view,
                            &room,
                        )
                    {
                        return Some(insert);
                    }
                    return Some(follow::reaction(
                        subject.actor(),
                        self.camera.pose(),
                        blast,
                        &[],
                        view,
                        &room,
                    ));
                }
                Some(pose)
            }
        }
    }

    /// Where the follow films at this moment: the screen clear of the turn order and the panels
    /// shown (`follow::Frame::around`), the roll result ribbon avoided, the grid's scenery and the
    /// lowest the eye may be for `subject` (`lowest_eye_m`).
    fn camera_room(&self, css: (f32, f32), subject: Option<&Subject>) -> follow::Room {
        let (width, height) = (css.0.max(1.0), css.1.max(1.0));
        let mut panels = Vec::new();
        if let Some(document) = self.window.document() {
            for selector in [".ladder", ".hud", ".feed", ".controls", ".perf", ".banner"] {
                let Some(found) = document
                    .query_selector(selector)
                    .ok()
                    .flatten()
                    .and_then(|found| found.dyn_into::<HtmlElement>().ok())
                else {
                    continue;
                };
                if found.has_attribute("data-off") || found.class_list().contains("hidden") {
                    continue;
                }
                // A fixed panel's offsets are the page's; a hidden one has no size.
                let (left, top) = (found.offset_left() as f32, found.offset_top() as f32);
                let (wide, high) = (found.offset_width() as f32, found.offset_height() as f32);
                if wide < 1.0 || high < 1.0 {
                    continue;
                }
                panels.push(follow::Panel {
                    edges: [
                        left / width,
                        top / height,
                        (left + wide) / width,
                        (top + high) / height,
                    ],
                    rail: selector == ".ladder",
                });
            }
        }
        follow::Room {
            frame: follow::Frame::around(&panels, RESULT_CORNER),
            scenery: self
                .battle
                .as_ref()
                .map(|battle| follow::Scenery::of(&battle.grid))
                .unwrap_or_default(),
            view_cut: self.view_cut.enabled(),
            lowest_eye_m: self.lowest_eye_m(subject),
        }
    }

    /// Who the camera films at `now_ms` and how: a held combatant standing; following, the active
    /// combatant walking (framed ahead of itself), aiming at its newest target this turn (a
    /// two-shot), casting over an area, or standing. With the id of the acting figure and its
    /// target, for the log.
    fn camera_subject(&mut self, now_ms: f64) -> Option<(String, Subject)> {
        let focus = self.director.current(now_ms).clone();
        let battle = self.battle.as_ref()?;
        let figure = |id: &str| {
            let mover = self.movers.get(id)?;
            let combatant = battle
                .combatants
                .iter()
                .find(|combatant| combatant.id == id)?;
            Some(follow::Figure {
                feet: mover.at(now_ms),
                height_m: self.figure_height_m(combatant),
            })
        };
        if let (Focus::Follow, Some([(actor, from), (target, to)])) =
            (&focus, self.gallery_pair(now_ms))
        {
            return Some((
                format!("gallery/{}/target:{}", actor.id, target.id),
                Subject::TwoShot {
                    actor: from,
                    target: to,
                },
            ));
        }
        // Once the last die has told the battle's end, the follow frames the winners standing.
        let won = self
            .pause_told
            .as_ref()
            .and_then(|told| told.winner)
            .or_else(|| {
                // The combatant insert can finish a few frames before the HUD
                // acknowledges victory. Never cut back to the resolved attack.
                let outgoing = self.planned_shot.as_ref()?.take?;
                if matches!(outgoing.name, "landing" | "victory") {
                    battle
                        .winner
                        .as_deref()
                        .and_then(crate::wire::Side::from_key)
                } else {
                    None
                }
            });
        if let (Focus::Follow, Some(side)) = (&focus, won) {
            let standing: Vec<follow::Figure> = battle
                .combatants
                .iter()
                .filter(|combatant| combatant.side == side && combatant.hit_points > 0)
                .filter_map(|combatant| figure(&combatant.id))
                .collect();
            let points: Vec<[f32; 3]> = standing
                .iter()
                .flat_map(|figure| {
                    let [x, y, z] = figure.feet;
                    [figure.feet, [x, y + figure.height_m, z]]
                })
                .collect();
            if let (Some(first), Some(spread)) = (standing.first(), framing(&points, 0.5)) {
                // The area lies on the floor: its centre at the lowest feet, not mid-height.
                let floor = standing
                    .iter()
                    .fold(f32::INFINITY, |low, figure| low.min(figure.feet[1]));
                let subject = Subject::Area {
                    actor: *first,
                    centre: [spread.centre[0], floor, spread.centre[2]],
                    radius_m: spread.radius_m,
                };
                return Some((format!("{SURVIVORS_KEY}{}", side.key()), subject));
            }
        }
        if let Some(group) = &self.reinforcement_shot
            && let Some(id) = group.ids.get(group.ids.len() / 2)
            && let Some(entry) = figure(id)
        {
            return Some((id.clone(), Subject::Idle(entry)));
        }
        let active = match focus {
            Focus::Combatant(id) => return Some((id.clone(), Subject::Idle(figure(&id)?))),
            Focus::Follow => {
                // Keep end-of-turn saving throws framed on their roller through reveal
                // even after the server advances `battle.active` to the next combatant,
                // unless the active caster is still performing their spell chant.
                let active_acting = self
                    .told_active
                    .as_deref()
                    .or(battle.active.as_deref())
                    .is_some_and(|id| self.models.is_acting(id, now_ms));
                if !active_acting
                    && let Some(roller) = self.dice.active_save_roller()
                    && battle.active.as_deref() != Some(roller)
                    && let Some(saving) = figure(roller)
                {
                    return Some((format!("save/{roller}"), Subject::Idle(saving)));
                }
                self.told_active.as_deref().or(battle.active.as_deref())?
            }
            Focus::Battle | Focus::Free => return None,
        };
        let actor = figure(active)?;
        let mover = self.movers.get(active)?;
        if mover.walk.moving(now_ms) {
            let ahead = mover.walk.at(now_ms + WALK_LEAD_MS);
            return Some((
                active.to_owned(),
                Subject::Move {
                    walker: actor,
                    ahead,
                },
            ));
        }
        // Initiative often advances on the same tick as the last step.
        // Keep the subject through the crest, yielding to the next action
        // before release. Manual focus, new movement and victory already won.
        if let Some(id) = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.strip_prefix("move/actor:"))
            && let Some(previous) = self.movers.get(id)
            // A queued attack owns the camera before the dice launch.
            // Latching them in the outgoing track can put the landing
            // outside the incoming two-shot on a slow frame.
            && self.dice.attack_sequence().is_none()
            && (0.0..825.).contains(&(now_ms - previous.walk.finished_ms()))
            && self
                .exchange
                .release()
                .or(self.exchange.contact())
                .is_none_or(|(_, at)| at < previous.walk.finished_ms() || now_ms + 475. < at)
            && let Some(walker) = figure(id)
        {
            return Some((
                id.to_owned(),
                Subject::Move {
                    walker,
                    ahead: walker.feet,
                },
            ));
        }
        // Ignore later blows in the same packet until their setup starts.
        let beat = self.exchange.contact().map(|(seq, _)| seq);
        let acted = battle.feed.iter().rev().find(|line| {
            if beat.is_some_and(|seq| line.seq > seq) {
                return false;
            }
            line.seq > self.turn_started_seq
                && line.actor.as_deref() == Some(active)
                && (line.target.is_some() || line.area.is_some() || !line.shots.is_empty())
        });
        if let Some(line) = acted
            && line.kind == SPELL_EVENT
            && let Some(id) =
                spell_subject(line, battle).or_else(|| crate::motion::Aim::action_target(line))
            && id != active
            && let Some(target) = figure(id)
        {
            return Some((
                format!("{active}{TARGET_KEY}{id}"),
                Subject::TwoShot { actor, target },
            ));
        }
        if let Some(area) = acted.and_then(|line| line.area.as_ref())
            && !area.squares.is_empty()
        {
            let grid = &battle.grid;
            let squares: Vec<[f32; 3]> = area
                .squares
                .iter()
                .map(|&[col, row]| space_centre(grid, col, row, CreatureSize::Medium))
                .collect();
            if let Some(spread) = framing(&squares, grid.square_m * 0.5) {
                let subject = Subject::Area {
                    actor,
                    centre: spread.centre,
                    radius_m: spread.radius_m,
                };
                return Some((format!("{active}/area"), subject));
            }
        }
        if let Some(target_id) = acted.and_then(crate::motion::Aim::action_target)
            && target_id != active
            && let Some(target) = figure(target_id)
        {
            return Some((
                format!("{active}{TARGET_KEY}{target_id}"),
                Subject::TwoShot { actor, target },
            ));
        }
        Some((active.to_owned(), Subject::Idle(actor)))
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
    pub(super) fn measure_camera(&mut self, camera: &CameraFrame, css: (f32, f32), now_ms: f64) {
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

    /// The next combatant after the one in focus (or the active one), in the battle's order.
    pub(super) fn next_combatant(&self, previous: bool) -> Option<String> {
        let battle = self.battle.as_ref()?;
        let current = match self.director.focus() {
            Focus::Combatant(id) => Some(id.as_str()),
            _ => battle.active.as_deref(),
        };
        let ids: Vec<&str> = battle
            .combatants
            .iter()
            .map(|combatant| combatant.id.as_str())
            .collect();
        let index = current.and_then(|current| ids.iter().position(|id| *id == current));
        let next = if previous {
            (index.unwrap_or(0) + ids.len().max(1) - 1) % ids.len().max(1)
        } else {
            index.map_or(0, |index| (index + 1) % ids.len().max(1))
        };
        ids.get(next).map(|id| (*id).to_owned())
    }
}

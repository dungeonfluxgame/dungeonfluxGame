//! Shot caching, flight/card selection, cut transitions, and [`PlannedShot`] construction.

use crate::animator::ATTACK_EVENT;
use crate::director::Focus;
use crate::follow::{self, Subject};

use super::super::{App, SURVIVORS_KEY, TARGET_KEY};
use super::PlannedShot;

impl App {
    /// The pose the camera should glide to at `now_ms` for `subject` (the follow's or a held
    /// combatant's); the whole battle on Home; `None` leaves it where it is. Each shot is planned
    /// once ([`PlannedShot`]) from the last plan's turn, and held while it lasts: a walker's goal
    /// moves with it, its turn, tilt and distance kept; an overview is planned again only when a
    /// figure falls or rises, or the view's shape changes.
    pub(super) fn camera_goal(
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
        let flight = self.select_flight_coverage(action, subject, now_ms, aspect);
        if let Some((_, _, flight_feet)) = flight {
            feet = flight_feet;
        }
        let flight = flight.map(|(angle, release, _)| (angle, release));
        let card = self.select_card_take(&focus);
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
                    .and_then(|(_, tail)| tail.split('/').next()) == Some(id.as_str()))
            });
        let composed = if let Some(group) = &self.reinforcement_shot {
            self.compose_reinforcements(group, yaw_from, now_ms, aspect, css)?
        } else if let Some(take) = card {
            self.compose_card_portrait(take, subject, yaw_from, aspect, css)?
        } else if focus == Focus::Follow && !overview {
            self.compose_follow_shot(subject, flight, action, seed, yaw_from, now_ms, aspect, css)?
        } else if tableau {
            self.compose_tableau(yaw_from, now_ms, aspect, css)?
        } else {
            self.compose_insert(
                &focus,
                subject,
                victory,
                landing,
                follow_fall,
                yaw_from,
                now_ms,
                aspect,
                css,
            )?
        };
        let take = composed.take;
        let start = composed.start;
        let pose = composed.pose;
        let arrival = composed.arrival;
        let fall_partner = composed.fall_partner;
        let wide_launch = composed.wide_launch;
        let receive = composed.receive;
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

    fn select_flight_coverage(
        &self,
        action: Option<(u64, f64)>,
        subject: Option<&(String, Subject)>,
        now_ms: f64,
        aspect: f32,
    ) -> Option<(follow::Coverage, f64, [f32; 3])> {
        let (seq, impact) = action?;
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
        let feet = angle.figure(*actor, *target).feet;
        Some((angle, release, feet))
    }

    fn select_card_take(&self, focus: &Focus) -> Option<follow::Take> {
        if !(self.director.introducing() || (self.cast_review && !self.director.filming_fall())) {
            return None;
        }
        let Focus::Combatant(id) = focus else {
            return None;
        };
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
    }
}

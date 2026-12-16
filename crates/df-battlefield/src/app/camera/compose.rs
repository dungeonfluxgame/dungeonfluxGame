//! Shot composition helpers for reinforcements, portrait cards, follow coverage, tableau
//! overviews, victory/fall inserts, and goal planning.

use crate::animator::ATTACK_EVENT;
use crate::camera::FIELD_OF_VIEW;
use crate::director::Focus;
use crate::figures::Pose;
use crate::follow::{self, Subject};

use super::super::figures::{pose_shown, procedural_wolf, staff_caster};
use super::super::state::ReinforcementShot;
use super::super::{App, SURVIVORS_KEY, TARGET_KEY};

pub(super) struct ComposedShot {
    pub(super) take: Option<follow::Take>,
    pub(super) start: follow::Pose,
    pub(super) pose: follow::Pose,
    pub(super) arrival: Option<(follow::Pose, [f32; 3])>,
    pub(super) fall_partner: Option<String>,
    pub(super) wide_launch: bool,
    pub(super) receive: Option<follow::Pose>,
}

impl App {
    pub(super) fn compose_reinforcements(
        &self,
        group: &ReinforcementShot,
        yaw_from: f32,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) -> Option<ComposedShot> {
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
        Some(ComposedShot {
            take: Some(follow::Take::reinforcements()),
            start,
            pose,
            arrival: None,
            fall_partner: None,
            wide_launch: false,
            receive: None,
        })
    }

    pub(super) fn compose_card_portrait(
        &self,
        take: follow::Take,
        subject: Option<&(String, Subject)>,
        yaw_from: f32,
        aspect: f32,
        css: (f32, f32),
    ) -> Option<ComposedShot> {
        let (id, subject) = subject?;
        let room = self.camera_room(css, Some(subject));
        let facing = self.movers.get(id).map_or(yaw_from, |m| m.heading);
        let pose = follow::portrait(&[subject.actor()], facing, take, (take.fov, aspect), &room)?;
        let start = follow::Pose {
            distance_m: pose.distance_m * 1.07,
            yaw: pose.yaw + take.turn * 0.20,
            ..pose
        };
        Some(ComposedShot {
            take: Some(take),
            start,
            pose,
            arrival: None,
            fall_partner: None,
            wide_launch: false,
            receive: None,
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "composes follow-mode projectile or melee/move/idle coverage"
    )]
    pub(super) fn compose_follow_shot(
        &self,
        subject: Option<&(String, Subject)>,
        flight: Option<(follow::Coverage, f64)>,
        action: Option<(u64, f64)>,
        seed: u64,
        yaw_from: f32,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) -> Option<ComposedShot> {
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
        let mut arrival = None;
        let mut wide_launch = false;
        let mut receive = None;
        let (take, start, pose) =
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
            };
        Some(ComposedShot {
            take,
            start,
            pose,
            arrival,
            fall_partner: None,
            wide_launch,
            receive,
        })
    }

    pub(super) fn compose_tableau(
        &self,
        yaw_from: f32,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) -> Option<ComposedShot> {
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
        Some(ComposedShot {
            take: Some(wide),
            start: pose,
            pose,
            arrival: None,
            fall_partner: None,
            wide_launch: false,
            receive: None,
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "composes victory, fall-insert, overview, or held-focus framing"
    )]
    pub(super) fn compose_insert(
        &self,
        focus: &Focus,
        subject: Option<&(String, Subject)>,
        victory: bool,
        landing: bool,
        follow_fall: bool,
        yaw_from: f32,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) -> Option<ComposedShot> {
        let mut insert = (victory || landing).then(|| follow::Take::insert(victory));
        let mut fall_partner = None;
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
            && let Focus::Combatant(id) = focus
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
        let pose =
            paired.or_else(|| self.plan_camera_goal(focus, subject, yaw_from, now_ms, view, css))?;
        let start = if follow_fall {
            self.camera.pose()
        } else {
            pose
        };
        Some(ComposedShot {
            take: insert,
            start,
            pose,
            arrival: None,
            fall_partner,
            wide_launch: false,
            receive: None,
        })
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
}

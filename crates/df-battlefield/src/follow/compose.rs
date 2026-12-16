//! Main subject composition solver ([`compose`], [`compose_take`]) and candidate shot generators.

use crate::view_cut::ViewCut;

use super::pose::{Figure, Pose, Subject};
use super::room::{CLEARED_SHARE, Frame, Room};
use super::spring::{framing, wrapped};
use super::take::Take;
use super::visibility::{
    AREA_PITCH, FIGURE_SHARE, FIGURE_SHARE_BAND, FOLLOW_PITCH, HIGHEST_PITCH, LEAST_FIGURE_SHARE,
    MOST_HIDDEN_SHARE, NEAREST_FIGURE_M, ScreenBox, YAW_KEPT, YAW_STEPS, crosses_action,
    figure_share, fit_points, hidden_points, hidden_share, in_the_way, nearest_m, placed, raised,
    screen_box, sized,
};

/// A walker is framed this far ahead of itself along its path, in metres.
const LEAD_M: f32 = 1.2;
/// A two-shot sees the line from its actor to its target from behind the actor's shoulder, this
/// far round from side-on (radians), the first that keeps the actor in the band; nearly side-on
/// last, for a target so far that only a look across the line keeps both large enough.
const TWO_SHOT_TURNS: [f32; 6] = [0.45, 0.7, 0.95, 1.2, 1.4, 0.2];
/// The look-at point of a two-shot sits this share of the way from the actor to the target: half
/// way for a near pair, nearer the actor for a far one (the first that keeps it in the band).
const TWO_SHOT_LEANS: [f32; 4] = [0.45, 0.3, 0.18, 0.08];
/// A two-shot looks down from the follow's tilt, or a little lower (about 36°) for a target so
/// far it would stand above the frame.
const TWO_SHOT_PITCHES: [f32; 2] = [FOLLOW_PITCH, 0.63];

/// The follow's framing of `subject` with a view `aspect` wide in `room`: its figures kept in the
/// room's frame (clear of the turn order and the panels), looking down a little more where its eye
/// would be under the room's lowest eye (the floor's or the roof cutaway's clearance), so it never
/// films from inside a wall, and refitting at that tilt so everything framed stays in view.
///
/// Of the turns it may film from (the whole way round from `yaw_now`; for a two-shot, from behind
/// its actor's either shoulder), it takes the one that keeps its figures in the frame, then the
/// one with the fewest `others` nearer its eye than `NEAREST_FIGURE_M`, then the fewest of its
/// figures more than `MOST_HIDDEN_SHARE` hidden by `others` before them (`hidden_share`, the actor
/// and a target each alone), then one whose eye is in the open (not inside a solid square), then
/// the fewest of its figures in the frame's corners to avoid (the dice tray, its badge and its
/// caption), then the fewest sight lines to its figures through the room's scenery that even the
/// view cut leaves, then its figures least under `LEAST_FIGURE_SHARE`, then the fewest sight
/// lines through any scenery at all (an open sight line beats one the cut must clear), then one
/// within `YAW_KEPT` of `yaw_now` (it never swings far round for less), then the fewest `others`
/// that show on the screen but out of the frame (cut by its edge, or under the turn order:
/// `Frame::crops`), then the fewest `others` in the way (`in_the_way`), then for a two-shot one
/// that keeps its actor in the band, then the nearest to its preference.
pub fn compose(
    subject: &Subject,
    others: &[Figure],
    yaw_now: f32,
    (field_of_view, aspect): (f32, f32),
    room: &Room,
) -> Pose {
    compose_take(
        subject,
        others,
        yaw_now,
        (field_of_view, aspect),
        room,
        None,
    )
}

pub fn compose_take(
    subject: &Subject,
    others: &[Figure],
    yaw_now: f32,
    (field_of_view, aspect): (f32, f32),
    room: &Room,
    take: Option<Take>,
) -> Pose {
    let view = (field_of_view, aspect);
    let filmed = subject.figures();
    let frame = &room.frame;
    let boxes = |pose: &Pose| -> Vec<Option<ScreenBox>> {
        filmed
            .iter()
            .map(|figure| screen_box(figure, pose, view))
            .collect()
    };
    let outside = |found: &[Option<ScreenBox>]| {
        found
            .iter()
            .filter(|found| found.as_ref().is_none_or(|found| !frame.holds(found)))
            .count()
    };
    let crowded = |found: &[Option<ScreenBox>]| {
        found
            .iter()
            .flatten()
            .filter(|found| frame.crowds(found))
            .count()
    };
    // Scenery the view cut clears (in its volume, whole) hides nothing for `hard_hidden`; any
    // scenery at all counts for `raw_hidden`.
    let cut = room.view_cut.then(|| ViewCut::filming(subject));
    let hard_hidden = |pose: &Pose| {
        let eye = pose.eye();
        let forward = pose.basis().2;
        let cleared = |at: [f32; 3]| {
            cut.as_ref()
                .is_some_and(|cut| cut.share(eye, forward, at) >= CLEARED_SHARE)
        };
        hidden_points(&filmed, &room.scenery, eye, &cleared)
    };
    let raw_hidden =
        |pose: &Pose| hidden_points(&filmed, &room.scenery, pose.eye(), &|_: [f32; 3]| false);
    let too_near = |pose: &Pose| {
        let eye = pose.eye();
        others
            .iter()
            .filter(|other| nearest_m(other, eye) < NEAREST_FIGURE_M)
            .count()
    };
    let blocked = |pose: &Pose| {
        others
            .iter()
            .filter(|other| in_the_way(other, &filmed, pose, view))
            .count()
    };
    // The actor and the target each judged alone: a bystander over most of either is worse than
    // any number grazing them.
    let badly_hidden = |pose: &Pose| {
        filmed
            .iter()
            .filter(|figure| hidden_share(figure, others, pose, view) > MOST_HIDDEN_SHARE)
            .count()
    };
    let cropped = |pose: &Pose| {
        others
            .iter()
            .filter_map(|other| screen_box(other, pose, view))
            .filter(|found| frame.crops(found))
            .count()
    };
    // Out of the band (a far target under a high roof), the nearest to it is best.
    let short_of_band = |pose: &Pose| {
        let share = figure_share(&subject.actor(), pose, field_of_view, aspect);
        let short = (FIGURE_SHARE_BAND.0 - share)
            .max(share - FIGURE_SHARE_BAND.1)
            .max(0.0);
        (short * 1000.0) as u32
    };
    // How far under `LEAST_FIGURE_SHARE` its figures show, in steps of a fiftieth of the screen's
    // height: a far target a little larger reads where a smaller one does not.
    let small = |pose: &Pose| {
        filmed
            .iter()
            .map(|figure| {
                let short = LEAST_FIGURE_SHARE - figure_share(figure, pose, field_of_view, aspect);
                if short > 0.0 {
                    1 + (short * 50.0) as usize
                } else {
                    0
                }
            })
            .sum::<usize>()
    };
    // Swinging far round the table is a last resort, not a finer composition.
    let far_turn = |pose: &Pose| wrapped(pose.yaw - yaw_now).abs() > YAW_KEPT + 1e-3;
    type Key = (
        (usize, usize, usize),
        (bool, bool, usize, usize, usize),
        (usize, bool, usize),
        usize,
        bool,
        u32,
        usize,
    );
    let mut best: Option<(Key, Pose)> = None;
    // Composed in the whole frame first, then beside and over the dice tray's corner; every
    // shot is judged against the whole frame and its corners.
    let candidates = frame
        .placements()
        .into_iter()
        .flat_map(|placement| shots(subject, yaw_now, view, room, &placement, take));
    for (rank, (shot, in_band)) in candidates.enumerate() {
        let found = boxes(&shot);
        let obscured = if take.is_some() && filmed.len() == 2 {
            usize::from(
                hidden_share(&filmed[0], &filmed[1..], &shot, view) > MOST_HIDDEN_SHARE
                    || hidden_share(&filmed[1], &filmed[..1], &shot, view) > MOST_HIDDEN_SHARE,
            )
        } else {
            0
        };
        // Once primary visibility and clearance are satisfied, keep the intended
        // screen direction and height ahead of incidental bystander cropping.
        let style = match (take, subject) {
            (Some(take), Subject::TwoShot { actor, target }) => {
                let dx = target.feet[0] - actor.feet[0];
                let dz = target.feet[2] - actor.feet[2];
                let (sin, cos) = shot.yaw.sin_cos();
                let turn = (-(sin * dx + cos * dz) / dx.hypot(dz).max(0.01))
                    .clamp(-1., 1.)
                    .asin();
                let (before_sin, before_cos) = yaw_now.sin_cos();
                let flip = (dx * cos - dz * sin) * (dx * before_cos - dz * before_sin) < 0.;
                let obstructed = others
                    .iter()
                    .any(|o| crosses_action(o, &filmed, &shot, view));
                // Keep a third face out of the centre/foreground of melee two-shots.
                let intrudes = others.iter().any(|other| {
                    screen_box(other, &shot, view).is_some_and(|b| {
                        b.depth < shot.distance_m * 0.92
                            && b.max[1] > -0.84
                            && b.min[0] < 0.45
                            && b.max[0] > -0.65
                    })
                });
                let target_size = figure_share(target, &shot, view.0, view.1);
                let separation = match (&found[0], &found[1]) {
                    (Some(a), Some(b)) => {
                        ((a.min[0] + a.max[0]) - (b.min[0] + b.max[0])).abs() * 0.5
                    }
                    _ => 0.,
                };
                let min_gap = if take.impact_strength() > 0. {
                    0.58
                } else {
                    0.45
                };
                let shoulder_gap = ((min_gap - separation).max(0.) * 480.) as usize;
                // A steep view makes the floor marks look farther apart
                // but stacks the raised hands over the attacker's face.
                // Favour the lower clear line before the impact dolly.
                let height_penalty = if take.name == "second_cut" {
                    520.
                } else if take.impact_strength() > 0. {
                    420.
                } else {
                    52.
                };
                let is_crit = matches!(
                    take.name,
                    "low" | "cross_crit" | "ots_crit" | "profile_crit"
                );
                let stale_crit = is_crit && wrapped(shot.yaw - yaw_now).abs() < 0.48;
                let turn_weight = if is_crit {
                    280.
                } else if take.contact_angle() {
                    150.
                } else {
                    24.
                };
                shoulder_gap
                    + 22 * room.scenery.edges(shot, view)
                    + if take.name == "low" {
                        26 * room.scenery.backdrop(shot)
                    } else {
                        0
                    }
                    + 42 * usize::from(obstructed)
                    + 180 * usize::from(intrudes)
                    + 500 * usize::from(flip)
                    + 280 * usize::from(stale_crit)
                    + ((turn - take.turn).abs() * turn_weight
                        + (shot.pitch - take.pitch).abs() * height_penalty
                        + (0.29 - target_size).max(0.) * 130.) as usize
            }
            (Some(_), Subject::Move { walker, ahead }) => {
                let angle = (ahead[0] - walker.feet[0]).atan2(ahead[2] - walker.feet[2]);
                let across = (angle - shot.yaw).sin().abs();
                let flip_cost = if wrapped(shot.yaw - yaw_now).abs() > 1.92 {
                    250
                } else {
                    0
                };
                // A three-quarter profile keeps heel strikes visible against
                // the floor. Keep alternate angles for obstructed paths.
                flip_cost
                    + 16 * room.scenery.edges(shot, view)
                    + ((0.94 - across).abs() * 58.) as usize
            }
            (Some(_), _) => {
                let flip_cost = if wrapped(shot.yaw - yaw_now).abs() > 1.92 {
                    250
                } else {
                    0
                };
                flip_cost + 16 * room.scenery.edges(shot, view)
            }
            _ => 0,
        };
        // A short target can be hidden by a neighbour's gear even if their
        // projected bodies just miss one another. Favour an open flight line
        // over keeping incidental bystanders inside the framing guides.
        let blocked_flight = take.is_some()
            && filmed.len() == 2
            && filmed[1].height_m < 0.8 * filmed[0].height_m
            && others
                .iter()
                .any(|o| crosses_action(o, &filmed, &shot, view));
        let key = (
            (
                outside(&found) + take.map_or(0, |t| t.impact_crops(shot, &filmed, aspect, frame)),
                too_near(&shot),
                badly_hidden(&shot) + obscured,
            ),
            (
                room.scenery.covers(shot.eye()),
                blocked_flight,
                crowded(&found),
                hard_hidden(&shot),
                small(&shot),
            ),
            (
                raw_hidden(&shot)
                    * if take.is_some() && room.view_cut {
                        5
                    } else {
                        100
                    }
                    + style,
                far_turn(&shot),
                cropped(&shot),
            ),
            blocked(&shot),
            !in_band,
            short_of_band(&shot),
            rank,
        );
        if best.as_ref().is_none_or(|(best_key, _)| key < *best_key) {
            best = Some((key, shot));
        }
    }
    best.map_or_else(
        || {
            let pose = composed(subject, yaw_now, FOLLOW_PITCH, view, frame);
            raised(
                |pitch| composed(subject, yaw_now, pitch, view, frame),
                pose,
                (room.lowest_eye_m, HIGHEST_PITCH),
            )
        },
        |(_, pose)| pose,
    )
}

/// The poses the follow may film `subject` from, composed in `frame`, most preferred first, each
/// with whether it keeps the acting figure in the band; each raised over `lowest_eye_m` and
/// refitted.
fn shots(
    subject: &Subject,
    yaw_now: f32,
    view: (f32, f32),
    room: &Room,
    frame: &Frame,
    take: Option<Take>,
) -> Vec<(Pose, bool)> {
    let in_band = |pose: &Pose| {
        let share = figure_share(&subject.actor(), pose, view.0, view.1);
        share >= FIGURE_SHARE_BAND.0 - 0.005 && share <= FIGURE_SHARE_BAND.1 + 0.005
    };
    let Subject::TwoShot { actor, target } = *subject else {
        return YAW_STEPS
            .iter()
            .map(|step| {
                let yaw = wrapped(yaw_now + step);
                let pitch = if let Some(take) = take {
                    take.pitch
                } else if matches!(subject, Subject::Area { .. }) {
                    AREA_PITCH
                } else {
                    FOLLOW_PITCH
                };
                let pose = composed(subject, yaw, pitch, view, frame);
                let max_pitch = if take.is_some_and(|t| t.name == "landing") {
                    0.56
                } else if take.is_some_and(|t| t.name == "return") {
                    0.52
                } else {
                    HIGHEST_PITCH
                };
                let pose = raised(
                    |pitch| composed(subject, yaw, pitch, view, frame),
                    pose,
                    (room.lowest_eye_m, max_pitch),
                );
                (pose, in_band(&pose))
            })
            .collect();
    };
    let (dx, dz) = (
        target.feet[0] - actor.feet[0],
        target.feet[2] - actor.feet[2],
    );
    let apart = dx.hypot(dz);
    if apart < 1e-2 {
        return shots(&Subject::Idle(actor), yaw_now, view, room, frame, take);
    }
    let along = [dx / apart, dz / apart];
    let yaw_of = |side: f32, turn: f32| {
        let (sin, cos) = turn.sin_cos();
        // Side-on is across the line; turning takes the eye round behind the actor.
        let across = [-along[1] * side, along[0] * side];
        let back = [
            across[0] * cos - along[0] * sin,
            across[1] * cos - along[1] * sin,
        ];
        back[0].atan2(back[1])
    };
    let middle_turn = take.map_or(TWO_SHOT_TURNS[1], |take| take.turn);
    let near_side = if wrapped(yaw_of(1.0, middle_turn) - yaw_now).abs()
        <= wrapped(yaw_of(-1.0, middle_turn) - yaw_now).abs()
    {
        1.0
    } else {
        -1.0
    };
    let mut poses = Vec::new();
    // Even with a crowded backdrop a critical profile stays at shoulder
    // level. The per-position floor clearance still overrides these pitches.
    let directed = take.map(|t| {
        if matches!(t.name, "low" | "ots_crit") {
            [t.pitch, 0.215, 0.27]
        } else if matches!(
            t.name,
            "cross_crit"
                | "cross"
                | "profile_crit"
                | "second_cut"
                | "duel"
                | "counter"
                | "shoulder"
                | "profile"
                | "engage"
                | "answer"
                | "parry"
        ) {
            [t.pitch, (t.pitch + 0.08).min(0.32), 0.36]
        } else if t.name == "receive" {
            [t.pitch, (t.pitch + 0.08).min(0.36), 0.40]
        } else if t.name == "pass" {
            [t.pitch, (t.pitch + 0.10).min(0.42), 0.48]
        } else {
            [t.pitch, (t.pitch + 0.19).min(FOLLOW_PITCH), FOLLOW_PITCH]
        }
    });
    let pitches = directed.as_ref().map_or(&TWO_SHOT_PITCHES[..], |p| &p[..]);
    let turns = take.map_or(TWO_SHOT_TURNS, |take| {
        if take.name == "low" {
            [take.turn, -0.19, 0., 0.34, -0.34, 0.47]
        } else if take.contact_angle() {
            [
                take.turn,
                take.turn - 0.13,
                take.turn + 0.13,
                0.,
                -0.32,
                0.51,
            ]
        } else {
            [take.turn, 0.28, -0.32, -0.90, 0.85, 1.16]
        }
    });
    for &pitch in pitches {
        for side in [near_side, -near_side] {
            for lean in TWO_SHOT_LEANS {
                for turn in turns {
                    let yaw = yaw_of(side, turn);
                    let at = |pitch| two_shot(&actor, &target, (lean, yaw, pitch), view, frame);
                    let pose = raised(at, at(pitch), (room.lowest_eye_m, HIGHEST_PITCH));
                    poses.push((pose, in_band(&pose)));
                }
            }
        }
    }
    poses
}

/// `subject` filmed from `yaw` and `pitch`, held in `frame`.
fn composed(subject: &Subject, yaw: f32, pitch: f32, view: (f32, f32), frame: &Frame) -> Pose {
    let pose = match *subject {
        Subject::Idle(figure) => {
            let pose = Pose {
                target: figure.middle(),
                distance_m: 1.0,
                yaw,
                pitch,
            };
            let sized = sized(&figure, pose, view, FIGURE_SHARE);
            let fit = fit_points(&[figure.feet, figure.head()], &pose, view, frame);
            Pose {
                distance_m: sized.distance_m.max(fit),
                ..sized
            }
        }
        Subject::Move { walker, ahead } => {
            let middle = walker.middle();
            let (dx, dz) = (ahead[0] - middle[0], ahead[2] - middle[2]);
            let lead = dx.hypot(dz).min(LEAD_M) / dx.hypot(dz).max(1e-3);
            let target = [middle[0] + dx * lead, middle[1], middle[2] + dz * lead];
            let pose = Pose {
                target,
                distance_m: 1.0,
                yaw,
                pitch,
            };
            let fit = fit_points(&[walker.feet, walker.head()], &pose, view, frame);
            let sized = sized(&walker, pose, view, FIGURE_SHARE);
            Pose {
                distance_m: sized.distance_m.max(fit),
                ..sized
            }
        }
        Subject::TwoShot { actor, target } => {
            return two_shot(
                &actor,
                &target,
                (TWO_SHOT_LEANS[0], yaw, pitch),
                view,
                frame,
            );
        }
        Subject::Area {
            actor,
            centre,
            radius_m,
        } => {
            let mut points = vec![actor.feet, actor.head()];
            for (x, z) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                points.push([
                    centre[0] + x * radius_m,
                    centre[1],
                    centre[2] + z * radius_m,
                ]);
            }
            let Some(framed) = framing(&points, 0.0) else {
                return composed(&Subject::Idle(actor), yaw, pitch, view, frame);
            };
            let pose = Pose {
                target: framed.centre,
                distance_m: 1.0,
                yaw,
                pitch,
            };
            let fit = fit_points(&points, &pose, view, frame);
            Pose {
                distance_m: fit,
                ..pose
            }
        }
    };
    placed(pose, view, frame)
}

/// A two-shot from `yaw` and `pitch`, looking at the point `lean` of the way from the actor to
/// its target: as near as shows both in `frame`, never so near the actor fills more than the
/// band's top.
fn two_shot(
    actor: &Figure,
    target: &Figure,
    (lean, yaw, pitch): (f32, f32, f32),
    view: (f32, f32),
    frame: &Frame,
) -> Pose {
    let (from, to) = (actor.middle(), target.middle());
    let pose = Pose {
        target: std::array::from_fn(|axis| from[axis] + (to[axis] - from[axis]) * lean),
        distance_m: 1.0,
        yaw,
        pitch,
    };
    let points = [actor.feet, actor.head(), target.feet, target.head()];
    let fit = fit_points(&points, &pose, view, frame);
    let fitted = Pose {
        distance_m: fit,
        ..pose
    };
    if figure_share(actor, &fitted, view.0, view.1) > FIGURE_SHARE_BAND.1 {
        let sized = sized(actor, pose, view, FIGURE_SHARE_BAND.1);
        let pose = Pose {
            distance_m: sized.distance_m.max(fit),
            ..pose
        };
        return placed(pose, view, frame);
    }
    placed(fitted, view, frame)
}

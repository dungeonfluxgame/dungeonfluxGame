//! Specialized battle compositions: whole-battle [`overview`], [`portrait`], [`fallen`], and [`reaction`].

use super::pose::{Figure, Pose};
use super::room::{Frame, Room};
use super::spring::{framing, wrapped};
use super::take::Take;
use super::visibility::{
    NEAREST_FIGURE_M, YAW_STEPS, fit_points, nearest_m, overlap_tenths, placed, raised, screen_box,
};

/// A fallen body lies this far (metres, level) round where it fell, and this high, for framing.
const FALLEN_REACH_M: f32 = 1.2;
const FALLEN_HEIGHT_M: f32 = 0.5;
/// A turn this far either side of the winners' facing (radians) films them from the front.
const FACING_STEP: f32 = 0.45;

/// What Home's whole-battle overview or the battle's closing shot films: the figures standing
/// (framed head to foot, and kept from hiding one another), where each fallen body lies (framed
/// `FALLEN_REACH_M` round), the battle area's corners (or none), the level way the standing face
/// (to film them from the front; `None` for any turn), and how far it looks down at first and at
/// most.
#[derive(Debug, Clone, Copy)]
pub struct Overview<'a> {
    pub standing: &'a [Figure],
    pub fallen: &'a [[f32; 3]],
    pub footprint: &'a [[f32; 3]],
    pub facing: Option<[f32; 2]>,
    pub pitch: f32,
    pub highest_pitch: f32,
}

/// The pose for `shot` (`Overview`), as near as keeps every standing figure's feet and head, every
/// fallen body's reach and every corner of its footprint inside `FILL` of the room's frame (clear
/// of the turn order, the panels and the TV-safe margin), its eye kept over the room's lowest eye
/// without looking down past `shot.highest_pitch`.
///
/// Of the turns the whole way round (from the standing figures' facing when it has one, else
/// from `yaw_now`), it takes one whose eye is in the open, then the fewest figures nearer its eye
/// than `NEAREST_FIGURE_M`, then the fewest standing heads hidden by scenery, then the fewest
/// overlap of standing figures on the screen (`overlap_tenths`), then the nearest to their
/// facing (in `FACING_STEP`s), then the nearest to its start. `None` with nothing to frame.
pub fn overview(shot: &Overview, yaw_now: f32, view: (f32, f32), room: &Room) -> Option<Pose> {
    let mut points: Vec<[f32; 3]> = shot.footprint.to_vec();
    points.extend(
        shot.standing
            .iter()
            .flat_map(|figure| [figure.feet, figure.head()]),
    );
    for &[x, y, z] in shot.fallen {
        let reach = FALLEN_REACH_M;
        points.extend([
            [x - reach, y, z],
            [x + reach, y, z],
            [x, y, z - reach],
            [x, y, z + reach],
            [x, y + FALLEN_HEIGHT_M, z],
        ]);
    }
    let framed = framing(&points, 0.0)?;
    let frame = &room.frame;
    let at = |yaw: f32, pitch: f32| {
        let pose = Pose {
            target: framed.centre,
            distance_m: 1.0,
            yaw,
            pitch,
        };
        let fit = fit_points(&points, &pose, view, frame);
        placed(
            Pose {
                distance_m: fit,
                ..pose
            },
            view,
            frame,
        )
    };
    let bodies: Vec<Figure> = shot
        .standing
        .iter()
        .copied()
        .chain(shot.fallen.iter().map(|&feet| Figure {
            feet,
            height_m: FALLEN_HEIGHT_M,
        }))
        .collect();
    let facing_yaw = shot.facing.map(|[x, z]| x.atan2(z));
    let start = facing_yaw.unwrap_or(yaw_now);
    let never = |_: [f32; 3]| false;
    YAW_STEPS
        .iter()
        .enumerate()
        .map(|(rank, step)| {
            let yaw = wrapped(start + step);
            let first = at(yaw, shot.pitch);
            let pose = raised(
                |pitch| at(yaw, pitch),
                first,
                (room.lowest_eye_m, shot.highest_pitch),
            );
            let eye = pose.eye();
            let near = bodies
                .iter()
                .filter(|body| nearest_m(body, eye) < NEAREST_FIGURE_M)
                .count();
            let hidden = shot
                .standing
                .iter()
                .filter(|figure| room.scenery.blocks(eye, figure.head(), &never))
                .count();
            let mut overlapping = overlap_tenths(shot.standing, &pose, view);
            // A long diagonal across a crowd can clear two shoulders
            // while revealing the end of the scan. Prefer compact angles
            // within the same visibility class on a surveyed board.
            if !room.scenery.floors.is_empty() {
                let extent =
                    room.scenery.square_m * room.scenery.cols.min(room.scenery.rows) as f32;
                let span = pose.distance_m * (0.5 * view.0).tan() * view.1;
                let void_weight = if shot.standing.len() >= 8 { 2 } else { 3 };
                overlapping += (room.scenery.off_grid(pose, view) / void_weight) as u32
                    + if shot.standing.len() >= 8 {
                        (36. * span / extent.max(0.1)) as u32
                    } else {
                        0
                    };
            }
            // Judge the corners from the actual end-of-battle dolly as well
            // as the tactical pose. Keep the winners readable above the bodies.
            let mut margin = pose;
            margin.distance_m *= 1.10;
            let edge_intrusion = room.scenery.edges(pose, view)
                + room.scenery.edges(margin, view)
                + usize::from(room.scenery.covers(margin.eye())) * 5;
            let result_cost = if !shot.fallen.is_empty() && shot.facing.is_none() {
                let mut lo = 1_f32;
                let mut hi = -1_f32;
                let mut banner = 0;
                for f in shot.standing {
                    if let Some([x, y]) = margin.project(f.head(), view.0, view.1) {
                        lo = lo.min(x);
                        hi = hi.max(x);
                        banner += usize::from(y > 0.64 && x.abs() < 0.39);
                    }
                }
                let narrow = if shot.standing.len() > 1 {
                    (0.43 - (hi - lo)).max(0.)
                } else {
                    0.
                };
                banner * 9 + (narrow * 16.) as usize
            } else {
                0
            };
            let off_facing = facing_yaw.map_or(0, |facing| {
                (wrapped(yaw - facing).abs() / FACING_STEP) as u32
            });
            (
                (
                    room.scenery.covers(eye),
                    near,
                    hidden,
                    overlapping,
                    off_facing,
                    edge_intrusion * 5 + result_cost + rank / 3,
                    rank,
                ),
                pose,
            )
        })
        .min_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, pose)| pose)
}

/// 16-station cylindrical ground-and-height ring covering a ragdoll settling in any direction.
fn fallen_ring([x, y, z]: [f32; 3], radius: f32, height: f32) -> [[f32; 3]; 32] {
    std::array::from_fn(|i| {
        let (sin, cos) = (std::f32::consts::TAU * (i / 2) as f32 / 16.).sin_cos();
        [
            x + radius * sin,
            y + if i.is_multiple_of(2) { 0. } else { height },
            z + radius * cos,
        ]
    })
}

/// Hold the whole body above the result card during a fall. The ragdoll can
/// settle in any direction, so fit its ground footprint instead of its standing height.
pub fn fallen(actor: Figure, standing: Pose, view: (f32, f32), frame: &Frame) -> Pose {
    let mut safe = frame.clone();
    safe.top = safe.top.max(0.12);
    safe.bottom = safe.bottom.min(0.73);
    let [x, y, z] = actor.feet;
    let mut pose = Pose {
        target: [x, y + 0.2, z],
        pitch: standing.pitch.max(0.77),
        ..standing
    };
    let radius = (actor.height_m * 0.72).max(1.15);
    let points = fallen_ring([x, y, z], radius, 0.52);
    pose.distance_m = (standing.distance_m * 1.25).max(fit_points(&points, &pose, view, &safe));
    placed(pose, view, &safe)
}

/// Compose a character card or a full-length closing group. Keep enough open
/// space over each head for the announcement and raised hands.
pub fn portrait(
    actors: &[Figure],
    facing: f32,
    take: Take,
    view: (f32, f32),
    room: &Room,
) -> Option<Pose> {
    let review = take.name == "cast_portrait";
    let is_card = take.name == "entrance" || review;
    let mut safe = room.frame.clone();
    let title_space = match take.name {
        "cast_portrait" => 0.045,
        "entrance" => 0.14,
        _ => 0.19,
    };
    safe.top = safe.top.max(title_space);
    safe.bottom = 0.96;
    let points: Vec<_> = actors
        .iter()
        .flat_map(|f| {
            let [x, y, z] = f.feet;
            [[x, y, z], f.head()]
        })
        .collect();
    let centre = framing(&points, 0.)?.centre;
    let mut best = None;
    // Only lift the lens when the upper frame would run past the scan.
    // Keep the low, authored angle available for interiors and deep sets.
    let survey = is_card && actors.len() == 1 && !room.scenery.floors.is_empty();
    let lift_step = if review { 0.075 } else { 0.18 };
    let pitches = [
        take.pitch,
        take.pitch.max(view.0 * 0.5 + lift_step),
        take.pitch.max(view.0 * 0.5 + lift_step + 0.10),
    ];
    let pitches = &pitches[..if survey { 3 } else { 1 }];
    for (rank, offset, lift, pitch) in [0., -0.25, 0.25, -0.50, 0.50, -0.79, 0.79, -1.1, 1.1]
        .into_iter()
        .enumerate()
        .flat_map(|(rank, offset)| {
            pitches
                .iter()
                .enumerate()
                .map(move |(i, &p)| (rank, offset, i, p))
        })
    {
        let yaw = facing + take.turn + offset;
        let mut pose = Pose {
            target: centre,
            pitch,
            yaw,
            distance_m: 1.,
        };
        let (right, _, _) = pose.basis();
        let mut fit = points.clone();
        for f in actors {
            for side in [-1., 1.] {
                fit.push(std::array::from_fn(|i| {
                    f.middle()[i] + right[i] * f.height_m * side * 0.26
                }));
            }
        }
        pose.distance_m = fit_points(&fit, &pose, view, &safe).max(2.2);
        let shot = placed(pose, view, &safe);
        let eye = shot.eye();
        let hidden = actors
            .iter()
            .filter(|f| room.scenery.blocks(eye, f.head(), &|_| false))
            .count();
        // Prefer a single focal plane for the survivors. Turn around the
        // group until the farthest face holds its own against the nearest.
        let depth_spread = actors
            .iter()
            .map(|f| {
                let dx = f.feet[0] - centre[0];
                let dz = f.feet[2] - centre[2];
                ((dx * yaw.sin() + dz * yaw.cos()).abs() * 25.) as usize
            })
            .sum::<usize>();
        // A turn past three quarters hides the far arm and foreshortens
        // shields. Let obstructions override that preference, not empty sky.
        let off_scan = if survey {
            room.scenery.off_grid(shot, view)
        } else {
            0
        };
        let background = if survey {
            let profile = ((take.turn + offset).abs() - 0.53).max(0.);
            let terrain = off_scan / if review { 4 } else { 2 };
            terrain + 3 * lift + (profile * 55.) as usize
        } else {
            0
        };
        let key = (
            room.scenery.covers(eye) || eye[1] < room.lowest_eye_m,
            hidden,
            off_scan >= 24,
            overlap_tenths(actors, &shot, view),
            room.scenery.edges(shot, view) * 7
                + room.scenery.backdrop(shot) * 4
                + background
                + rank
                + depth_spread,
        );
        if best.is_none_or(|(old, _)| key < old) {
            best = Some((key, shot));
        }
    }
    best.map(|(_, pose)| pose)
}

/// Fit the fallen silhouette along the incoming shot's line. Try nearby
/// angles before falling back to an overhead safety shot.
pub fn reaction(
    actor: Figure,
    previous: Pose,
    blast: Option<[f32; 3]>,
    others: &[Figure],
    view: (f32, f32),
    room: &Room,
) -> Pose {
    let mut safe = room.frame.clone();
    safe.top = safe.top.max(0.17);
    safe.bottom = safe.bottom.min(0.735);
    let [x, y, z] = actor.feet;
    let eye = previous.eye();
    let incoming = (eye[0] - x).atan2(eye[2] - z);
    // Read a radial fall in profile. Aim just outside the tangent to the
    // pressure wave, on the side nearest the outgoing camera. This keeps
    // the hot centre behind the subject instead of between body and lens.
    let radial = blast.and_then(|origin| {
        let (dx, dz) = (x - origin[0], z - origin[2]);
        (dx.hypot(dz) >= actor.height_m).then(|| dx.atan2(dz))
    });
    let axis = radial.map_or(incoming, |outward| {
        outward
            + 1.36
                * if wrapped(incoming - outward) < 0. {
                    -1.
                } else {
                    1.
                }
    });
    let radius = (actor.height_m * 0.64).clamp(0.81, 1.9);
    let points = fallen_ring([x, y, z], radius, 0.43);
    let centre = [x, y + 0.23, z];
    let mut best = None;
    for (rank, offset) in [0., 0.24, -0.24, 0.46, -0.46, 0.72, -0.72]
        .into_iter()
        .enumerate()
    {
        let pitches = if radial.is_some() {
            [0.45, 0.55, 0.67]
        } else {
            [0.275, 0.40, 0.55]
        };
        for pitch in pitches {
            let mut pose = Pose {
                target: centre,
                yaw: axis + offset,
                pitch,
                distance_m: 1.,
            };
            pose.distance_m = fit_points(&points, &pose, view, &safe).max(2.1);
            let shot = placed(pose, view, &safe);
            let eye = shot.eye();
            if eye[1] < room.lowest_eye_m
                || room.scenery.covers(eye)
                || room.scenery.blocks(eye, centre, &|_| false)
            {
                continue;
            }
            let covered = others
                .iter()
                .filter(|f| {
                    screen_box(f, &shot, view).is_some_and(|b| {
                        b.depth < shot.distance_m
                            && b.min[0] < 0.17
                            && b.max[0] > -0.48
                            && b.max[1] > -0.5
                            && b.min[1] < 0.52
                    })
                })
                .count();
            // Even when the body itself is visible, a cropped foreground
            // bystander can fill the edge of the insert with a severed limb.
            let cropped = others
                .iter()
                .filter(|other| {
                    screen_box(other, &shot, view)
                        .is_some_and(|b| b.depth < shot.distance_m && safe.crops(&b))
                })
                .count();
            let key = (
                covered,
                room.scenery.edges(shot, view),
                cropped,
                radial.map_or(0, |outward| {
                    (100. * (wrapped(shot.yaw - outward).abs() - 1.45).max(0.)) as usize
                }),
                rank,
                (pitch * 100.) as u32,
            );
            if best.is_none_or(|(prior, _)| key < prior) {
                best = Some((key, shot));
            }
        }
    }
    best.map_or_else(
        || {
            fallen(
                actor,
                Pose {
                    distance_m: 2.0,
                    yaw: axis,
                    pitch: 0.54,
                    target: centre,
                },
                view,
                &safe,
            )
        },
        |(_, p)| p,
    )
}

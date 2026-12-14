//! Place the whole rigid-body throw once, preserving all contacts and upward faces as the
//! camera moves. Only the view's framing and the local height of the scanned floor enter here.
use df_battle_dice::wire::{DIE_RADIUS_MM, DiceThrowView};

use crate::wire::{DRAPE_POINTS, GridView};

/// Position the face value relative to its projected die. The roll stays
/// fixed in the world through a cut. The face tag may move to another side
/// or yield to the roll card when no adjacent space is available.
pub(crate) struct FaceRoom {
    pub size: [f32; 2],
    pub obstacles: Vec<[f32; 4]>,
    pub matte: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Edge {
    Below,
    Above,
    Right,
    Left,
}

/// Match the damage sum to the layout at reveal. Never reorder the
/// physical tracks or the host roll. Without a full projection preserve
/// the host order, including which dice were set aside.
pub(crate) fn damage_caption(
    dice: &[crate::dice_roll::RolledDie],
    points: &[Option<[f32; 2]>],
) -> String {
    let mut kept: Vec<_> = dice
        .iter()
        .enumerate()
        .filter(|(_, d)| d.kept)
        .map(|(i, d)| {
            (
                points
                    .get(i)
                    .copied()
                    .flatten()
                    .map(|p| p[0])
                    .unwrap_or(f32::NAN),
                d.value,
                d.sides,
            )
        })
        .collect();
    if kept.iter().all(|(x, ..)| x.is_finite()) {
        kept.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let mixed = kept.windows(2).any(|pair| pair[0].2 != pair[1].2);
    kept.into_iter()
        .map(|(_, value, sides)| {
            if mixed {
                format!("d{sides} {value}")
            } else {
                value.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

impl FaceRoom {
    pub fn tag(
        &mut self,
        [x, y]: [f32; 2],
        neighbours: &[Option<[f32; 2]>],
        damage: bool,
        attached: Option<Edge>,
    ) -> Option<([f32; 2], Edge)> {
        let [w, h] = self.size;
        let em = (h * 0.018).clamp(14., 22.);
        let (a, b) = (em * 1.16, em * 0.96);
        let padding = self.matte + 0.008 * h;
        if x < 0. || x > w || y < padding || y > h - padding {
            return None;
        }
        use Edge::*;
        let gap = h * 0.056;
        let order = if damage && neighbours.len() > 1 {
            // At a low angle a group can drift under the lower matte
            // during reveal. Choose the open side for the entire row,
            // leaving room for the move before locking individual tags.
            let low = neighbours
                .iter()
                .flatten()
                .any(|p| p[1] + gap + 2. * b + 0.013 * h > h - padding);
            if low {
                [Above, Right, Left, Below]
            } else {
                [Below, Above, Right, Left]
            }
        } else if damage {
            // When a cluster fills both sides, prefer the open foreground
            // to a boot directly behind the dice. Respect the lower matte.
            [Right, Left, Below, Above]
        } else {
            [Below, Above, Right, Left]
        };
        for edge in order {
            // Once attached, never jump through the die when initiative
            // comes back. Yield to the result card until that side clears.
            if attached.is_some_and(|side| edge != side) {
                continue;
            }
            // Align adjacent values along the outer edge of the row.
            // Even a few pixels of perspective slope can otherwise make
            // a middle tag intersect a neighbour's protected footprint.
            let row = neighbours
                .iter()
                .flatten()
                .filter(|p| damage && (p[0] - x).abs() < 3. * gap && (p[1] - y).abs() < gap * 0.5);
            let (u, v) = match edge {
                Below => (x, row.fold(y, |v, p| v.max(p[1])) + gap + b),
                Above => (x, row.fold(y, |v, p| v.min(p[1])) - gap - b),
                Left => (x - gap - a, y),
                Right => (x + gap + a, y),
            };
            let bounds = [u - a, v - b, u + a, v + b];
            if u - a < 2. || u + a > w - 2. || v - b < padding || v + b > h - padding {
                continue;
            }
            if self
                .obstacles
                .iter()
                .any(|&[l, t, r, d]| u + a > l && u - a < r && v + b > t && v - b < d)
            {
                continue;
            }
            if neighbours
                .iter()
                .flatten()
                .any(|[px, py]| (u - px).abs() < a + gap * 0.91 && (v - py).abs() < b + gap * 0.91)
            {
                continue;
            }
            self.obstacles.push(bounds);
            return Some(([u, v], edge));
        }
        None
    }
}

#[cfg(test)]
mod face_tests {
    use super::*;
    #[test]
    fn three_dice_seen_end_on_turn_together_and_leave_space_for_all_tags() {
        let rests = [[0., -0.22], [0., 0.], [0.01, 0.22]];
        for right in [[1., 0.], [0.6, 0.8], [0., -1.]] {
            let yaw = group_axis(&rests, right);
            assert!((yaw[0].hypot(yaw[1]) - 1.).abs() < 0.0001);
            let roll = Landing {
                anchor: [0.; 3],
                scale: 1.,
                right: yaw,
                centre: [0.; 2],
            };
            let points = rests.map(|r| {
                let [x, z] = roll.horizontal(r);
                Some([640. + 310. * (x * right[0] + z * right[1]), 573.])
            });
            let mut room = FaceRoom {
                size: [1280., 720.],
                matte: 61.,
                obstacles: vec![[0., 659., 1280., 720.]],
            };
            for p in points.iter().flatten() {
                assert!(room.tag(*p, &points, true, None).is_some(), "{points:?}");
            }
        }
    }

    #[test]
    fn a_damage_caption_follows_the_camera_without_reordering_the_roll() {
        let dice = [10, 1, 5, 7].map(|value| crate::dice_roll::RolledDie {
            value,
            sides: 12,
            kept: value != 7,
            roller: None,
            bonus: None,
            total: None,
            tracks: vec![],
        });
        let positions = [
            Some([696., 568.]),
            Some([650., 570.]),
            Some([604., 572.]),
            None,
        ];
        assert_eq!(damage_caption(&dice, &positions), "5 + 1 + 10");
        assert_eq!(damage_caption(&dice, &positions[..2]), "10 + 1 + 5");
        assert_eq!(
            damage_caption(&dice, &[Some([420., 175.]); 4]),
            "10 + 1 + 5"
        );
        assert_eq!(dice[0].value, 10);
        let mut mixed = dice;
        mixed[1].sides = 6;
        mixed[2].sides = 6;
        assert_eq!(damage_caption(&mixed, &positions), "d6 5 + d6 1 + d12 10");
    }

    #[test]
    fn the_low_three_die_row_stays_intact_through_the_push() {
        for h in [720., 1080., 2160.] {
            let w = h * 16. / 9.;
            let mut attached = [None; 3];
            for shift in [0., 0.007, -0.005] {
                let dice = [[0.797, 0.829], [0.758, 0.835], [0.728, 0.839]]
                    .map(|[x, y]| Some([x * w, (y + shift) * h]));
                let mut room = FaceRoom {
                    size: [w, h],
                    obstacles: vec![[0., 0.915 * h, w, h]],
                    matte: 0.085 * h,
                };
                for (i, p) in dice.iter().flatten().enumerate() {
                    let (_, side) = room.tag(*p, &dice, true, attached[i]).unwrap();
                    assert_eq!(side, Edge::Above);
                    attached[i] = Some(side);
                }
            }
        }
    }

    #[test]
    fn centre_damage_value_uses_the_foreground_below_the_boot() {
        let mut room = FaceRoom {
            size: [1280., 720.],
            obstacles: vec![[0., 659., 1280., 720.]],
            matte: 61.,
        };
        let dice = [Some([644., 572.]), Some([680., 572.]), Some([730., 572.])];
        assert_eq!(
            room.tag([680., 572.], &dice, true, None).unwrap().1,
            Edge::Below
        );
    }

    #[test]
    fn a_dolly_cannot_flip_a_result_through_the_die() {
        let mut room = FaceRoom {
            size: [1280., 720.],
            obstacles: vec![],
            matte: 61.,
        };
        let p = [925., 511.];
        let (_, side) = room.tag(p, &[], true, None).unwrap();
        assert_eq!(side, Edge::Right);
        room.obstacles = vec![[950., 0., 1280., 720.]];
        assert_eq!(room.tag(p, &[], true, Some(side)), None);
        room.obstacles.clear();
        assert_eq!(room.tag(p, &[], true, Some(side)).unwrap().1, side);
    }

    #[test]
    fn damage_faces_keep_clear_of_the_matte_other_dice_and_the_card() {
        for h in [720., 1080., 2160.] {
            let w = h * 16. / 9.;
            let mut room = FaceRoom {
                size: [w, h],
                matte: 0.085 * h,
                obstacles: vec![[0., h * 0.7, w * 0.32, h], [w * 0.78, 0., w, h]],
            };
            let dice = [Some([w * 0.47, h * 0.866]), Some([w * 0.53, h * 0.85])];
            for die in dice.iter().flatten() {
                let (_, side) = room.tag(*die, &dice, true, None).unwrap();
                assert_ne!(side, Edge::Below);
            }
            assert_eq!(room.tag([w * 0.48, h * 0.94], &[], true, None), None);
            assert_eq!(room.tag([w * 0.21, h * 0.85], &[], true, None), None);
            for rect in &room.obstacles[2..] {
                assert!(rect[3] <= h * 0.915 && rect[1] >= h * 0.085);
            }
        }
    }
}

pub(crate) type Point = [f32; 3];
pub(crate) const RADIUS_M: f32 = DIE_RADIUS_MM * 0.001;

/// Different ground patches stay visible as each kind of lens moves.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Framing {
    Board,
    Impact,
    Damage,
    Parry,
    CloseExchange,
    FollowUp,
    Unequal,
}

#[cfg(any(test, target_arch = "wasm32"))]
impl Framing {
    // Resolve from the roll actually drawn. The queue can hand off from
    // attack to damage inside a frame, after the camera was sampled.
    pub(crate) fn for_roll(
        take: Option<crate::follow::Take>,
        kind: crate::dice_roll::RollKind,
    ) -> (Self, bool) {
        use crate::dice_roll::RollKind;
        let damage = kind == RollKind::Damage;
        let attack = kind == RollKind::Attack;
        let Some(t) = take else {
            return (Self::Board, damage);
        };
        match t.name {
            "shoulder" | "second_cut" if attack => (Self::FollowUp, true),
            "parry" => (Self::Parry, true),
            "engage" | "answer" | "second_cut" if damage => (Self::CloseExchange, true),
            "engage" | "answer" | "second_cut" => (Self::Impact, attack),
            _ if t.unequal_pair() && damage => (Self::Unequal, true),
            _ if t.unequal_pair() => (Self::Impact, false),
            _ if t.impact_strength() > 0. && damage => (Self::Damage, true),
            _ if t.impact_strength() > 0. => (Self::Impact, false),
            _ => (Self::Board, damage),
        }
    }
}

pub(crate) struct FloorView<'a> {
    pub eye: Point,
    pub view: [f32; 16],
    pub lens: [f32; 2],
    pub grid: Option<&'a GridView>,
    pub feet: &'a [crate::follow::Figure],
    pub floor_m: f32,
    pub framing: Framing,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Landing {
    pub anchor: Point,
    pub scale: f32,
    pub right: [f32; 2],
    centre: [f32; 2],
}

pub(crate) fn surface(grid: &GridView, x: f32, z: f32) -> Option<f32> {
    let u = (x - grid.origin_m[0]) / grid.square_m;
    let v = (z - grid.origin_m[2]) / grid.square_m;
    if u < 0. || v < 0. {
        return None;
    }
    let (col, row) = (u as u16, v as u16);
    let last = DRAPE_POINTS - 1;
    let a = u.fract() * f32::from(last);
    let b = v.fract() * f32::from(last);
    let (i, j) = ((a as u16).min(last - 1), (b as u16).min(last - 1));
    let line = |k| {
        let left = grid.surface_m(col, row, i, k)?;
        let right = grid.surface_m(col, row, i + 1, k)?;
        Some(left + (right - left) * (a - f32::from(i)))
    };
    let top = line(j)?;
    Some(top + (line(j + 1)? - top) * (b - f32::from(j)))
}

impl Landing {
    fn horizontal(&self, local: [f32; 2]) -> [f32; 2] {
        let x = (local[0] - self.centre[0]) * self.scale;
        let z = (local[1] - self.centre[1]) * self.scale;
        let [c, s] = self.right;
        [
            self.anchor[0] + c * x - s * z,
            self.anchor[2] + s * x + c * z,
        ]
    }

    pub fn world(&self, local: Point, grid: Option<&GridView>) -> Point {
        let [x, z] = self.horizontal([local[0], local[2]]);
        // Limit correction at the edge of a stair so a flying die never teleports between floors.
        let floor = self.anchor[1];
        let y = grid
            .and_then(|g| surface(g, x, z))
            .unwrap_or(floor)
            .clamp(floor - 0.12, floor + 0.12);
        [x, y + local[1] * self.scale + 0.018, z]
    }

    pub fn rotation(&self) -> [f32; 16] {
        let [c, s] = self.right.map(|x| x * self.scale);
        [
            c, 0., s, 0., 0., self.scale, 0., 0., -s, 0., c, 0., 0., 0., 0., 1.,
        ]
    }
}

/// For a single close-up, yaw the whole recorded throw once, about its
/// rest point. The first face corner convention matches dice_mesh::die_triangles.
/// The result, every bounce, and the final pose relative to the floor survive.
fn orient_throw(throw: &DiceThrowView, right: [f32; 2]) -> Option<[f32; 2]> {
    use df_battle_dice::solids::{Solid, rotate};
    let [track] = throw.dice.as_slice() else {
        return None;
    };
    if track.kind == df_battle_dice::wire::DieKind::D4 {
        return None; // Three corner numbers, no single upward face.
    }
    let final_pose = df_battle_dice::playback::pose_at(track, f32::MAX)?;
    let q = final_pose.rotation;
    let solid = Solid::of(track.kind);
    if solid.flatness(q) < 0.99 {
        return None;
    }
    let face = &solid.faces[solid.reading_index(q)];
    let corner = |i: usize| rotate(q, solid.corners[i]);
    let mut up = corner(face[0]);
    for &i in face {
        let p = corner(i);
        for k in [0, 2] {
            up[k] -= p[k] / face.len() as f32;
        }
    }
    let length = up[0].hypot(up[2]);
    if length < 0.001 {
        return None;
    }
    let (c, s) = (-up[2] / length, -up[0] / length);
    Some([right[0] * c - right[1] * s, right[0] * s + right[1] * c])
}

/// Rotate a group around its shared centre so that the camera sees
/// separate faces. Preserve the relative arrangement and every bounce.
fn group_axis(rests: &[[f32; 2]], right: [f32; 2]) -> [f32; 2] {
    if !(2..=4).contains(&rests.len()) {
        return right;
    }
    let mut best = (0., right);
    for i in 0..18 {
        let (sin, cos) = (i as f32 * std::f32::consts::PI / 18.).sin_cos();
        let mut gap = f32::INFINITY;
        for (j, [x, z]) in rests.iter().enumerate() {
            for [a, b] in &rests[..j] {
                gap = gap.min(((x - a) * cos - (z - b) * sin).abs());
            }
        }
        if gap > best.0 {
            best = (
                gap,
                [
                    right[0] * cos - right[1] * sin,
                    right[0] * sin + right[1] * cos,
                ],
            );
        }
    }
    best.1
}

impl FloorView<'_> {
    /// Project onto the same normalized screen as the floor probes.
    fn screen(&self, point: Point) -> Option<[f32; 2]> {
        let d: Point = std::array::from_fn(|i| point[i] - self.eye[i]);
        let axis =
            |i: usize| self.view[i] * d[0] + self.view[i + 4] * d[1] + self.view[i + 8] * d[2];
        let depth = -axis(2);
        (depth > 0.01).then(|| {
            [
                0.5 + 0.5 * self.lens[0] * axis(0) / depth,
                0.5 - 0.5 * self.lens[1] * axis(1) / depth,
            ]
        })
    }

    pub fn place(&self, throw: Option<&DiceThrowView>) -> Landing {
        self.place_across_cut(throw, None)
    }

    pub fn place_across_cut(
        &self,
        throw: Option<&DiceThrowView>,
        opening: Option<&Self>,
    ) -> Landing {
        let rests: Vec<[f32; 2]> = throw
            .into_iter()
            .flat_map(|v| &v.dice)
            .filter_map(|track| track.frames.last())
            .map(|p| [f32::from(p[0]) * 0.001, f32::from(p[2]) * 0.001])
            .collect();
        let count = rests.len().max(1) as f32;
        let centre = std::array::from_fn(|i| rests.iter().map(|v| v[i]).sum::<f32>() / count);
        let right_len = self.view[0].hypot(self.view[8]).max(0.001);
        let right = [self.view[0] / right_len, self.view[8] / right_len];
        let mut best = None;
        let scenery = self.grid.map(crate::follow::Scenery::of);
        // Probe the open lower middle first. Leave the lower left to the result ribbon and
        // the right edge to initiative, and penalize a landing inside a combatant's base.
        // A free patch of ground behind a player may project right onto their
        // hands. Reserve the visible silhouettes too, before the throw begins.
        let project = |camera: &Self| {
            camera
                .feet
                .iter()
                .filter_map(|f| {
                    let [x, y, z] = f.feet;
                    let foot = camera.screen(f.feet)?;
                    let head = camera.screen([x, y + f.height_m, z])?;
                    let half = ((foot[1] - head[1]).abs() * 0.28 * camera.lens[0] / camera.lens[1])
                        .clamp(0.036, 0.13);
                    Some((
                        [foot[0].min(head[0]) - half, head[1]],
                        [foot[0].max(head[0]) + half, foot[1]],
                    ))
                })
                .collect::<Vec<_>>()
        };
        let silhouettes = project(self);
        let release = opening.map(|camera| (camera, project(camera)));
        let follow_up = self.framing == Framing::FollowUp;
        let tight = self.framing == Framing::CloseExchange;
        // For a parry the die goes in front of the gap between
        // fighters, in the same foreground strip as an unequal pair.
        let foreground = matches!(self.framing, Framing::Unequal | Framing::Parry);
        let right = if matches!(
            self.framing,
            Framing::Damage | Framing::Impact | Framing::FollowUp
        ) && rests.len() > 1
        {
            group_axis(&rests, right)
        } else if tight || foreground || rests.len() == 1 {
            throw
                .and_then(|roll| orient_throw(roll, right))
                .unwrap_or(right)
        } else {
            right
        };
        // A single damage die needs a clear patch outside the boots
        // when the defender steps into the middle of the shot.
        let solo = self.framing == Framing::Damage && rests.len() == 1;
        // Never force a group into the gap between the two feet.
        // Through a low reverse that gap can be narrower than one die.
        let group = self.framing == Framing::Damage && rests.len() > 1;
        for y in [0.79, 0.84, 0.88, 0.73, 0.67] {
            for x in [
                0.57, 0.52, 0.62, 0.655, 0.67, 0.685, 0.70, 0.72, 0.77, 0.47, 0.43, 0.40,
            ]
            .into_iter()
            .chain(
                [0.18, 0.23, 0.29, 0.34, 0.445, 0.80, 0.83]
                    .into_iter()
                    .filter(|_| solo || group || follow_up),
            ) {
                let vx = (2. * x - 1.) / self.lens[0];
                let vy = (1. - 2. * y) / self.lens[1];
                let ray: Point = std::array::from_fn(|i| {
                    let k = i * 4;
                    self.view[k] * vx + self.view[k + 1] * vy - self.view[k + 2]
                });
                if ray[1] >= -0.001 {
                    continue;
                }
                let mut floor = self.floor_m.min(self.eye[1] - 0.3);
                let mut depth = 0.;
                let mut anchor = [0.; 3];
                for _ in 0..3 {
                    depth = (floor - self.eye[1]) / ray[1];
                    anchor = std::array::from_fn(|i| self.eye[i] + depth * ray[i]);
                    let Some(sample) = self.grid.and_then(|g| surface(g, anchor[0], anchor[2]))
                    else {
                        break;
                    };
                    if (sample - floor).abs() > 0.65 || sample >= self.eye[1] - 0.22 {
                        break;
                    }
                    floor = sample;
                }
                let diameter = if rests.len() > 3 {
                    0.078
                } else if tight {
                    0.098
                } else if self.framing != Framing::Board {
                    0.084
                } else {
                    0.106
                };
                let scale = (depth * diameter / self.lens[1].max(self.lens[0] * 0.92) / RADIUS_M)
                    .clamp(0.18, 0.84);
                let candidate = Landing {
                    anchor,
                    scale,
                    right,
                    centre,
                };
                // The low critical lens trucks left and tightens at contact.
                // Reserve space along that path before the throw is latched.
                let (cx, cy) = match self.framing {
                    // During a lunge both actors close across screen centre.
                    // Leave that channel clear of dice and the result tags.
                    Framing::CloseExchange => (0.70, 0.84),
                    Framing::FollowUp => (0.73, 0.79),
                    Framing::Unequal | Framing::Parry => (0.43, 0.84),
                    // The attack die sits in the gap in the establishing
                    // shot. Damage moves to the far side after the lunge.
                    // Advantage dice span a wider patch. Leave room below
                    // both faces for the final dolly and lower matte.
                    Framing::Impact if rests.len() > 1 => (0.51, 0.71),
                    Framing::Impact => (0.53, 0.77),
                    Framing::Damage => (0.51, 0.8),
                    Framing::Board if (2..=4).contains(&rests.len()) => (0.56, 0.75),
                    Framing::Board => (0.56, 0.76),
                };
                let mut score = (x - cx).abs()
                    + (y - cy).abs()
                    + if !solo && !group && !foreground && x < 0.50 && y > 0.55 {
                        3.0
                    } else {
                        0.0
                    };
                for &at in &rests {
                    let [px, pz] = candidate.horizontal(at);
                    let ground = self.grid.and_then(|g| surface(g, px, pz));
                    score += ground.map_or(1.5, |h| (h - anchor[1]).abs() * 5.) / count;
                    // The centre alone can lie on a valid patch at a broken
                    // stair edge. Check the footprint of the whole die.
                    if let (Some(grid), Some(height)) = (self.grid, ground) {
                        let r = RADIUS_M * scale;
                        for (dx, dz) in [(r, 0.), (-r, 0.), (0., r), (0., -r)] {
                            let step =
                                surface(grid, px + dx, pz + dz).map_or(r, |h| (h - height).abs());
                            score += ((step - r * 0.28).max(0.) * 6.).min(1.) / count;
                        }
                    }
                    let centre = [px, ground.unwrap_or(anchor[1]) + RADIUS_M * scale, pz];
                    if let Some(scene) = &scenery
                        && (scene.covers(centre) || scene.blocks(self.eye, centre, &|_| false))
                    {
                        score += 9. / count;
                    }
                    if let Some([u, v]) = self.screen(centre) {
                        score += if follow_up {
                            // Both dice must clear the moving pair and lower
                            // matte. The initiative rail has faded by this cut.
                            ((0.66 - u).max(0.)
                                + (u - 0.84).max(0.)
                                + (0.67 - v).max(0.)
                                + (v - 0.81).max(0.))
                                * 65.
                                / count
                        } else if tight {
                            // A model at this edge is a soft obstruction. The
                            // initiative panel fully occludes a grounded die.
                            ((u - 0.711).max(0.) + (0.691 - u).max(0.)) * 240. / count
                                + ((0.73 - v).max(0.) + (v - 0.83).max(0.)) * 34. / count
                        } else if foreground {
                            // The taller subject's feet and cape fill the right
                            // foreground, even when its grid square lies beyond.
                            ((0.394 - u).max(0.)
                                + (u - 0.445).max(0.)
                                + (0.748 - v).max(0.)
                                + (v - 0.835).max(0.))
                                * 105.
                                / count
                        } else if solo {
                            ((0.73 - v).max(0.) + (v - 0.81).max(0.)) * 72.
                        } else if self.framing == Framing::Damage {
                            // Keep the group at boot level as the lens trucks
                            // through contact, clear of the lower caption.
                            ((0.14 - u).max(0.)
                                + (u - 0.855).max(0.)
                                + (0.756 - v).max(0.)
                                + (v - 0.814).max(0.))
                                * 72.
                                / count
                        } else if self.framing == Framing::Impact {
                            ((0.50 - u).max(0.)
                                + (u - 0.56).max(0.)
                                + (0.63 - v).max(0.)
                                + (v - 0.75).max(0.))
                                * 32.
                                / count
                        } else {
                            let bottom = if (2..=4).contains(&rests.len()) {
                                0.79
                            } else {
                                0.86
                            };
                            ((0.69 - v).max(0.) + (v - bottom).max(0.)) * 24. / count
                        };
                        let penalty = |[u, v]: [f32; 2], bodies: &[([f32; 2], [f32; 2])]| {
                            let mut value = 0.;
                            for (lo, hi) in bodies {
                                let dx = (u - hi[0]).max(lo[0] - u).max(0.);
                                let dy = (v - hi[1]).max(lo[1] - v).max(0.);
                                let obstruction = (1. - (dx / 0.077).hypot(dy / 0.105)).max(0.);
                                value += obstruction
                                    * if tight || solo || group || follow_up {
                                        6.
                                    } else {
                                        2.
                                    }
                                    / count;
                            }
                            value
                        };
                        score += penalty([u, v], &silhouettes);
                        if let Some((camera, bodies)) = &release {
                            score += match camera.screen(centre) {
                                Some(p)
                                    if (0.08..0.92).contains(&p[0])
                                        && (0.17..0.84).contains(&p[1]) =>
                                {
                                    penalty(p, bodies)
                                }
                                _ => 12. / count,
                            };
                        }
                    }
                    for f in self.feet {
                        let distance = (f.feet[0] - px).hypot(f.feet[2] - pz);
                        let radius = (0.4 * f.height_m).clamp(0.45, 1.1);
                        score += (radius + scale * RADIUS_M - distance).max(0.) * 3. / count;
                    }
                }
                if best.is_none_or(|(value, _)| score < value) {
                    best = Some((score, candidate));
                }
            }
        }
        best.map(|(_, spot)| spot).unwrap_or(Landing {
            anchor: [
                self.eye[0] + right[1] * 3.,
                self.floor_m,
                self.eye[2] - right[0] * 3.,
            ],
            right,
            centre,
            scale: 0.6,
        })
    }
}

#[cfg(test)]
mod tests {
    use df_battle_dice::wire::{DieKind, DieTrackView};

    use super::*;
    use crate::wire::GridSource;

    #[test]
    fn floor_follows_the_scan_and_preserves_bounce_height() {
        let grid = GridView {
            cols: 1,
            rows: 1,
            square_m: 3.,
            origin_m: [0.; 3],
            heights: vec![Some(1.)],
            walls: vec![],
            source: GridSource::Voxels,
            drape_cm: (0..16).map(|i| (i % 4) * 4).collect(),
        };
        let spot = Landing {
            anchor: [1.5, 1., 1.5],
            right: [0., 1.],
            scale: 0.5,
            centre: [0.; 2],
        };
        let grounded = spot.world([0., 0., 0.], Some(&grid));
        assert!((grounded[1] - 1.078).abs() < 0.001);
        let high = spot.world([0., 1., 0.], Some(&grid));
        assert!((high[1] - grounded[1] - 0.5).abs() < 0.001);
        assert_eq!(&spot.rotation()[0..3], &[0., 0., 0.5]);
        assert!(surface(&grid, -0.1, 1.).is_none());
    }

    #[test]
    fn a_close_die_is_read_upright_without_tilting_its_top_face() {
        use df_battle_dice::solids::{Solid, rotate};
        let solid = Solid::of(DieKind::D8);
        let normal = df_rig::Vec3::from_array(solid.normals[0]);
        for angle in [-2.4, -0.63, 0., 1.3, 2.8] {
            let q = df_rig::Quat::from_axis_angle(df_rig::Vec3::UP, angle)
                * df_rig::Quat::from_to(normal, df_rig::Vec3::UP);
            let [x, y, z, w] = [q.x, q.y, q.z, q.w].map(|n| (n * 30000.) as i16);
            let roll = DiceThrowView {
                dice: vec![DieTrackView {
                    kind: DieKind::D8,
                    value: 2,
                    labels: vec![],
                    frames: vec![[400, 300, 120, x, y, z, w]],
                }],
                settle_ms: 400,
                seed: None,
            };
            let [c, s] = orient_throw(&roll, [1., 0.]).unwrap();
            let rest = df_battle_dice::playback::pose_at(&roll.dice[0], 400.).unwrap();
            assert_eq!(solid.reading_index(rest.rotation), 0);
            let [x, _, z] = rotate(rest.rotation, solid.corners[solid.faces[0][0]]);
            assert!((c * x - s * z).abs() < 0.001 && s * x + c * z < -0.6);
            assert!((c.hypot(s) - 1.).abs() < 0.0001);
        }
    }

    #[test]
    fn a_three_die_damage_roll_clears_the_defenders_boot_on_a_reverse() {
        let roll = DiceThrowView {
            dice: [-260, 0, 260]
                .into_iter()
                .map(|x| DieTrackView {
                    kind: DieKind::D6,
                    value: 2,
                    labels: vec![],
                    frames: vec![[x, 120, 0, 0, 0, 0, 1]],
                })
                .collect(),
            settle_ms: 400,
            seed: None,
        };
        // A narrow contact shot where the right foot spans the old
        // centre landing. The open ground is outside the two figures.
        for sign in [-1., 1.] {
            let feet = [
                crate::follow::Figure {
                    feet: [0.21 * sign, 0., -5.],
                    height_m: 1.8,
                },
                crate::follow::Figure {
                    feet: [-0.94 * sign, 0., -5.5],
                    height_m: 1.95,
                },
            ];
            let view = FloorView {
                eye: [0., 1.8, 0.],
                view: [
                    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
                ],
                lens: [1.36, 2.42],
                grid: None,
                feet: &feet,
                floor_m: 0.,
                framing: Framing::Damage,
            };
            let landing = view.place(Some(&roll));
            for x in [-0.26, 0., 0.26] {
                let die = landing.world([x, RADIUS_M, 0.], None);
                let [u, v] = view.screen(die).unwrap();
                assert!(
                    (0.10..0.9).contains(&u) && (0.67..0.89).contains(&v),
                    "{u} {v}"
                );
                for f in feet {
                    let [a, b] = view.screen(f.feet).unwrap();
                    assert!(
                        (u - a).abs() > 0.095 || v > b + 0.04,
                        "die {u} {v} at boot {a} {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn immediate_handoff_fits_the_current_roll_in_each_heavy_shot() {
        use crate::dice_roll::RollKind;
        for reply in [false, true] {
            let take = Some(crate::follow::Take::insert(false).heavy_exchange(reply));
            let (d20, predict) = Framing::for_roll(take, RollKind::Attack);
            assert!(predict && d20 == Framing::FollowUp);
            let (damage, predict) = Framing::for_roll(take, RollKind::Damage);
            assert!(
                predict
                    && damage
                        == if reply {
                            Framing::CloseExchange
                        } else {
                            Framing::Damage
                        }
            );
        }
    }

    #[test]
    fn advantage_dice_on_a_low_lens_land_side_by_side() {
        let roll = DiceThrowView {
            dice: [-200, 200]
                .into_iter()
                .map(|z| DieTrackView {
                    kind: DieKind::D20,
                    value: 16,
                    labels: vec![],
                    frames: vec![[0, 120, z, 0, 0, 0, 1]],
                })
                .collect(),
            settle_ms: 400,
            seed: None,
        };
        let (s, c) = 0.255_f32.sin_cos();
        let view = FloorView {
            eye: [0., 2.8, 0.],
            view: [1., 0., 0., 0., 0., c, s, 0., 0., -s, c, 0., 0., 0., 0., 1.],
            lens: [2.7, 4.8],
            grid: None,
            feet: &[],
            floor_m: 0.,
            framing: Framing::Impact,
        };
        let landing = view.place(Some(&roll));
        let [[a, y], [b, z]] = [-0.20, 0.20].map(|d| {
            let [x, z] = landing.horizontal([0., d]);
            view.screen([x, 0., z]).unwrap()
        });
        assert!((a - b).abs() > 0.02 && (y - z).abs() < 0.01);
        assert!(y.max(z) < 0.85);

        // Both advantage dice used to land on the boots on a cut to
        // the second opponent. Keep their world positions through the push.
        let feet = [crate::follow::Figure {
            feet: [0.16, 0., -8.],
            height_m: 1.8,
        }];
        let finish = FloorView {
            feet: &feet,
            framing: Framing::FollowUp,
            ..view
        };
        let opening = FloorView {
            eye: [-0.4, 3.1, 1.2],
            lens: [2.1, 3.73],
            ..finish
        };
        let fixed = finish.place_across_cut(Some(&roll), Some(&opening));
        for camera in [&opening, &finish] {
            let [a, b] = camera.screen(feet[0].feet).unwrap();
            for z in [-0.20, 0.20] {
                let [u, v] = camera.screen(fixed.world([0., RADIUS_M, z], None)).unwrap();
                assert!(
                    (0.1..0.90).contains(&u) && (0.42..0.845).contains(&v),
                    "{u} {v}"
                );
                assert!((u - a).abs() > 0.10 || v > b + 0.08, "{u} {v} at {a} {b}");
            }
        }
    }

    #[test]
    fn occupied_landing_moves_the_whole_throw_clear() {
        let roll = DiceThrowView {
            dice: vec![DieTrackView {
                kind: DieKind::D20,
                value: 19,
                labels: vec![],
                frames: vec![[400, 300, 120, 0, 0, 0, 1]],
            }],
            settle_ms: 400,
            seed: None,
        };
        let mut view = FloorView {
            eye: [0., 1.8, 0.],
            view: [
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
            ],
            lens: [1.4, 2.5],
            grid: None,
            feet: &[],
            floor_m: 0.,
            framing: Framing::Board,
        };
        let first = view.place(Some(&roll));
        view.framing = Framing::Impact;
        let tight = view.place(Some(&roll));
        let [u, v] = view.screen(tight.anchor).unwrap();
        // The impact camera now pans left. A right-biased landing would
        // slide behind the right wall during the close-up.
        assert!((0.5..=0.57).contains(&u) && v < 0.81);
        view.framing = Framing::Unequal;
        let wide = view.place(Some(&roll));
        let [u, v] = view.screen(wide.anchor).unwrap();
        assert!((0.39..0.45).contains(&u) && (0.77..0.90).contains(&v));
        view.framing = Framing::Parry;
        let parry = view.place(Some(&roll));
        let [u, v] = view.screen(parry.anchor).unwrap();
        assert!((0.39..0.45).contains(&u) && (0.77..0.90).contains(&v));
        view.framing = Framing::CloseExchange;
        let clear = view.place(Some(&roll));
        let [u, v] = view.screen(clear.anchor).unwrap();
        assert!((0.68..0.72).contains(&u) && (0.76..0.9).contains(&v));
        let occupied = [crate::follow::Figure {
            feet: clear.anchor,
            height_m: 1.8,
        }];
        view.feet = &occupied;
        let moved = view.place(Some(&roll));
        assert_ne!(moved.anchor, clear.anchor);
        let [u, _] = view.screen(moved.anchor).unwrap();
        assert!(
            u < 0.73,
            "a silhouette must not push the die under initiative: {u}"
        );
        view.framing = Framing::Board;
        let body = [crate::follow::Figure {
            feet: first.anchor,
            height_m: 1.8,
        }];
        view.feet = &body;
        let second = view.place(Some(&roll));
        assert_ne!(first.anchor, second.anchor);
        view.framing = Framing::Damage;
        view.feet = &[];
        let open = view.place(Some(&roll));
        for height_m in [1.1, 1.85, 3.55] {
            let blocking = [crate::follow::Figure {
                feet: open.anchor,
                height_m,
            }];
            let view = FloorView {
                feet: &blocking,
                ..view
            };
            let clear = view.place(Some(&roll));
            let [x, y] = view.screen(clear.anchor).unwrap();
            let [u, _] = view.screen(open.anchor).unwrap();
            assert!(
                (u - x).abs() > 0.09 && (0.68..=0.885).contains(&y),
                "{height_m}: {x} {y}"
            );
        }
        assert_eq!(
            second.horizontal([0.4, 0.12]),
            [second.anchor[0], second.anchor[2]]
        );
    }
}

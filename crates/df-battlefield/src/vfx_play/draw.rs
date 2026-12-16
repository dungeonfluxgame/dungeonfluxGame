//! Frame-level piece renderer and creator [`ShotPreview`] driver.

use crate::projectiles::{Flight, add_missile, spin_at, tail_offset};
use crate::vfx::{Form, Impact, Model};
use crate::vfx_shapes::{
    Mask, Paint, VfxVertex, beam, billboard, column, cube, decal, exposed_billboard, fan, ribbon,
    ring, upright, wall,
};

use super::melee::{draw_blow, draw_sparks, draw_strike};
use super::sorcery;
use super::types::{
    FEET_PER_SQUARE, FLOOR_LIFT_M, Part, Piece, Place, StagedArea, VfxFrame, chest, cross,
    smoothstep, unit,
};

/// A physical missile's streak: how far back along its flight it reaches (a share of it, at
/// most `MISSILE_STREAK_MOST_M`), how wide it is each side, and how strongly it shows.
const MISSILE_STREAK_SHARE: f32 = 0.2;
const MISSILE_STREAK_MOST_M: f32 = 1.2;
const MISSILE_STREAK_M: f32 = 0.022;
const MISSILE_STREAK_STRENGTH: f32 = 0.6;
/// A cylinder's column stands this many times its radius, at most `COLUMN_MOST_M`.
const COLUMN_RADII: f32 = 3.0;
const COLUMN_MOST_M: f32 = 6.0;
/// A wall's and a cube's least height, in metres.
const WALL_HEIGHT_M: f32 = 3.0;
/// Each area square's light is drawn this far in from its edges, in metres, and this strong.
const SQUARE_INSET_M: f32 = 0.05;
const SQUARE_STRENGTH: f32 = 0.55;
/// How high a breath leaves its source, in metres above its floor.
const BREATH_HEIGHT_M: f32 = 1.0;

/// The creator drives the same timed projectile and impact pieces as live
/// play. Its inspection clock is independent of the scene and the simulation.
#[derive(Clone, Copy)]
pub struct ShotPreview {
    pub flight: Flight,
    pub model: Option<Model>,
    pub seconds: f32,
    pub previous: f32,
}

impl ShotPreview {
    pub const DURATION: f32 = 0.44;

    pub fn emit(self, frame: &mut VfxFrame, family: u32) {
        self.emit_exposed(frame, family, 0.0);
    }

    pub fn emit_exposed(self, frame: &mut VfxFrame, family: u32, exposure_share: f32) {
        let t = self.seconds;
        let impact = t >= Self::DURATION;
        if !(0.0..Self::DURATION + 0.54).contains(&t) {
            return;
        }
        let physical = self.model.is_some();
        let piece = if impact {
            Piece::Impact {
                normal: None,
                at: self.flight.to,
                attached: None,
                missed: false,
                lodged: None,
                impact: if physical {
                    Impact::Puncture
                } else {
                    Impact::Flare
                },
            }
        } else {
            Piece::Travel {
                flight: self.flight,
                form: if physical { Form::Missile } else { Form::Bolt },
                model: self.model,
            }
        };
        let landing = f64::from(Self::DURATION) * 1000.0;
        let part = Part {
            seq: 0,
            recipe: String::new(),
            family,
            seed: 0.617,
            piece,
            start_ms: if impact { landing } else { 0.0 },
            end_ms: if impact { landing + 540.0 } else { landing },
            fade_ms: if impact { 350.0 } else { 42.0 },
            size_m: 0.24,
            hit: Some(true),
            shown_ms: None,
        };
        draw(
            &part,
            f64::from(t) * 1000.0,
            f64::from(self.previous) * 1000.0,
            exposure_share,
            frame,
            [0.; 3],
        );
    }
}

/// Arc-length limited comet with a glowing centre, two orbiting filaments and
/// a satellite on each. Following the actual parabola keeps the wake attached.
fn magic_flight(
    out: &mut Vec<VfxVertex>,
    flight: &Flight,
    now: f32,
    open: f32,
    size: f32,
    paint: Paint,
) {
    let head = flight.at(now);
    let reach = now.min(0.38).min(1.65 / flight.length_m().max(0.001));
    let path: [[f32; 3]; 13] =
        std::array::from_fn(|i| flight.at(now - reach * (1.0 - i as f32 / 12.0)));
    let glow = |mask, gain| Paint {
        mask,
        strength: paint.strength * gain,
        ..paint
    };
    if reach > 0.001 {
        ribbon(out, &path, size * 0.58, &glow(Mask::Trail, 0.71));
        let tangent = flight.direction(now);
        let right = unit(cross(tangent, [0.0, 1.0, 0.0])).unwrap_or([1.0, 0.0, 0.0]);
        let up = cross(right, tangent);
        for sign in [-1.0, 1.0] {
            let filament: [[f32; 3]; 25] = std::array::from_fn(|i| {
                let u = i as f32 / 24.0;
                let centre = flight.at(now - reach * (1.0 - u));
                let angle = u * 9.7 - 12.0 * now + paint.seed * 3.4;
                let radius = sign * size * 0.52 * (1.0 - u * u) * (reach * 8.0).min(1.0);
                let (sin, cos) = angle.sin_cos();
                std::array::from_fn(|axis| {
                    centre[axis] + radius * (sin * up[axis] + cos * right[axis])
                })
            });
            ribbon(out, &filament, size * 0.122, &glow(Mask::Trail, 0.66));
            billboard(out, filament[14], size * 0.25, &glow(Mask::Disc, 0.49));
        }
    }
    let opened = flight.at(open);
    exposed_billboard(out, head, opened, size * 1.19, &glow(Mask::Disc, 0.89));
    exposed_billboard(out, head, opened, size * 0.51, &glow(Mask::Mark, 0.58));
}

pub(crate) fn draw(
    part: &Part,
    now_ms: f64,
    before_ms: f64,
    exposure_share: f32,
    frame: &mut VfxFrame,
    eye: [f32; 3],
) {
    let (life, strength) = part.life(now_ms);
    let paint = |mask: Mask, life: f32| Paint {
        family: part.family,
        mask,
        life,
        seed: part.seed,
        strength,
    };
    match &part.piece {
        Piece::Travel {
            flight,
            form,
            model,
        } => {
            let share = |at_ms: f64| {
                ((at_ms - part.start_ms) / (part.end_ms - part.start_ms).max(1.0)) as f32
            };
            let now = share(now_ms);
            // The page shutter is expressed in frame intervals. Using this
            // piece's actual elapsed time respects slow playback and pauses.
            let dt = now_ms - before_ms;
            let shutter = if (0.0..80.0).contains(&dt) {
                (dt * f64::from(exposure_share)).clamp(0.0, 60.0)
            } else {
                0.0
            };
            let open = share((now_ms - shutter).max(part.start_ms));
            match (form, model) {
                (Form::Missile, Some(model)) => {
                    let elapsed = now_ms - part.start_ms;
                    add_missile(
                        &mut frame.missiles,
                        *model,
                        flight.at(now),
                        flight.direction(now),
                        spin_at(*model, elapsed),
                    );
                    let mut before = Vec::new();
                    let then = share(before_ms.max(part.start_ms));
                    add_missile(
                        &mut before,
                        *model,
                        flight.at(then),
                        flight.direction(then),
                        spin_at(*model, (before_ms - part.start_ms).max(0.0)),
                    );
                    // A model has the same vertices wherever it is, so the two line up.
                    frame.missiles_before.extend(
                        before
                            .iter()
                            .map(|vertex| [vertex[0], vertex[1], vertex[2]]),
                    );
                    let mut streak = paint(Mask::Trail, now);
                    if let Some(offset) = tail_offset(*model) {
                        // Thin air wake, only behind the vanes. A line to the
                        // centre of an arcing missile would cut across its shape.
                        let at = flight.at(now);
                        let dir = flight.direction(now);
                        let behind = |d: f32| {
                            std::array::from_fn(|axis| at[axis] + dir[axis] * (offset - d))
                        };
                        let reach = (now * flight.length_m()).min(0.41);
                        streak.strength *= 0.082;
                        beam(&mut frame.quads, behind(reach), behind(0.0), 0.012, &streak);
                    } else {
                        let reach = MISSILE_STREAK_SHARE
                            .min(MISSILE_STREAK_MOST_M / flight.length_m().max(f32::EPSILON));
                        streak.strength *= MISSILE_STREAK_STRENGTH;
                        beam(
                            &mut frame.quads,
                            flight.at((now - reach).max(0.0)),
                            flight.at(now),
                            MISSILE_STREAK_M,
                            &streak,
                        );
                    }
                }
                (Form::Bolt | Form::Darts, _) => {
                    let mut trail = paint(Mask::Trail, now);
                    let mut radius = part.size_m;
                    if part.recipe.starts_with("spell:") {
                        radius = radius.max(if *form == Form::Darts { 0.105 } else { 0.18 });
                        trail.strength = 1.;
                        if part.recipe.ends_with("/fire") {
                            sorcery::fireball(&mut frame.quads, flight, now, open, trail);
                            return;
                        }
                        sorcery::wake(&mut frame.quads, flight, now, open, radius, trail);
                    }
                    magic_flight(&mut frame.quads, flight, now, open, radius, trail);
                }
                (Form::Beam, _) if part.recipe.ends_with("/frost") => {
                    sorcery::frost_ray(
                        &mut frame.quads,
                        flight.from,
                        flight.at(now),
                        Paint {
                            strength: 1.,
                            life: now * 0.47,
                            ..paint(Mask::Beam, now)
                        },
                    );
                }
                (Form::Beam, _) => {
                    beam(
                        &mut frame.quads,
                        flight.from,
                        flight.at(now),
                        part.size_m,
                        &paint(Mask::Beam, now),
                    );
                }
                (Form::Chain, _) => {
                    beam(
                        &mut frame.quads,
                        flight.from,
                        flight.at(now),
                        part.size_m * 1.6,
                        &paint(Mask::Chain, now),
                    );
                    exposed_billboard(
                        &mut frame.quads,
                        flight.at(now),
                        flight.at(open),
                        part.size_m * 2.0,
                        &paint(Mask::Disc, now),
                    );
                }
                _ => {
                    let head = flight.at(now);
                    let tail = flight.at((now - 0.25).max(0.0));
                    let size = part.size_m;
                    beam(
                        &mut frame.quads,
                        tail,
                        head,
                        size * 0.6,
                        &paint(Mask::Trail, now),
                    );
                    exposed_billboard(
                        &mut frame.quads,
                        head,
                        flight.at(open),
                        size,
                        &paint(Mask::Disc, now),
                    );
                }
            }
        }
        Piece::Held {
            from,
            to,
            form: Form::Beam,
        } if part.recipe.ends_with("/frost") => {
            sorcery::frost_ray(
                &mut frame.quads,
                *from,
                *to,
                Paint {
                    strength: 1. - smoothstep(0.38, 1., life),
                    ..paint(Mask::Beam, 0.47 + life)
                },
            );
        }
        Piece::Held { from, to, form } => {
            let (mask, width) = if *form == Form::Chain {
                (Mask::Chain, 1.9)
            } else {
                (Mask::Beam, 1.2)
            };
            beam(
                &mut frame.quads,
                *from,
                *to,
                part.size_m * width,
                &paint(mask, life),
            );
        }
        Piece::Impact {
            at,
            missed,
            impact,
            normal,
            ..
        } if *impact != Impact::Flare => {
            draw_strike(
                frame,
                (*at, *normal),
                *missed,
                *impact,
                now_ms - part.start_ms,
                &paint,
                life,
            );
        }
        Piece::Scorch(at, radius) => {
            let strength = smoothstep(0., 0.06, life) * (1. - smoothstep(0.49, 1., life));
            ring(
                &mut frame.quads,
                *at,
                *radius,
                &Paint {
                    strength,
                    ..paint(Mask::Char, life)
                },
            );
        }
        Piece::Impact { at, missed, .. } => {
            if part.recipe.starts_with("spell:") {
                let p = paint(Mask::Disc, life);
                if part.recipe.ends_with("/fire") {
                    let view = unit(std::array::from_fn(|k| eye[k] - at[k])).unwrap_or_default();
                    let front = if *missed {
                        *at
                    } else {
                        std::array::from_fn(|k| at[k] + 0.32 * view[k])
                    };
                    let mut contact = front;
                    if !*missed {
                        contact[1] -= 0.14 * smoothstep(0., 0.20, life);
                    }
                    sorcery::detonate(&mut frame.quads, contact, *missed, p);
                } else if part.recipe.ends_with("/lightning") {
                    sorcery::spark_contact(&mut frame.quads, *at, p);
                    let flash = 1. - smoothstep(0.04, 0.72, life);
                    billboard(
                        &mut frame.quads,
                        *at,
                        0.34,
                        &Paint {
                            mask: Mask::Star,
                            strength: flash,
                            ..p
                        },
                    );
                    billboard(
                        &mut frame.quads,
                        *at,
                        0.65,
                        &Paint {
                            mask: Mask::Radiance,
                            strength: flash,
                            ..p
                        },
                    );
                } else {
                    sorcery::bloom(&mut frame.quads, *at, *missed, p);
                }
                return;
            }
            let size = if *missed { 0.35 } else { 0.55 };
            billboard(
                &mut frame.quads,
                *at,
                size * (0.6 + life * 0.6),
                &paint(Mask::Disc, life),
            );
            if *missed {
                let floor = [at[0], at[1] + 0.02, at[2]];
                ring(
                    &mut frame.quads,
                    floor,
                    0.6 * life + 0.1,
                    &paint(Mask::Ring, life),
                );
            }
        }
        Piece::Area {
            area,
            form,
            toward,
            path,
            ..
        } => {
            if *form == Form::Line && part.recipe.ends_with("/lightning") {
                sorcery::storm(
                    &mut frame.quads,
                    area,
                    *toward,
                    path,
                    eye,
                    Paint {
                        strength: 1. - smoothstep(0.60, 1., life),
                        ..paint(Mask::Beam, life)
                    },
                    false,
                );
            } else {
                if *form != Form::Burst || !part.recipe.starts_with("spell:") {
                    draw_area(frame, area, *form, *toward, &paint, life);
                }
                if *form == Form::Burst && part.recipe.ends_with("/fire") {
                    sorcery::fire_burst(
                        &mut frame.quads,
                        area,
                        path,
                        now_ms - part.start_ms,
                        paint(Mask::Combustion, life),
                    );
                } else if *form == Form::Burst && part.recipe.starts_with("spell:") {
                    sorcery::storm(
                        &mut frame.quads,
                        area,
                        None,
                        &[],
                        eye,
                        paint(Mask::Disc, life),
                        part.recipe.ends_with("/acid"),
                    );
                }
            }
        }
        Piece::Blow {
            from,
            at,
            to,
            form,
            contact_ms,
            modelled,
            clash,
        } => {
            let since_ms = now_ms - contact_ms;
            if !modelled {
                draw_blow(frame, [*from, *at, *to], *form, since_ms, part.hit, &paint);
            } else if let Some(point) = clash
                && since_ms >= 0.
            {
                if since_ms < 106. {
                    let t = (since_ms / 106.) as f32;
                    let mut star = paint(Mask::Star, t);
                    star.strength *= (1. - t) * 1.6;
                    billboard(&mut frame.quads, *point, 0.28 + 0.10 * t, &star);
                }
                draw_sparks(&mut frame.quads, *point, since_ms, 11, None, &paint);
            }
        }
        Piece::On {
            form: Form::Glow, ..
        } if part.recipe.starts_with("spell:") => {}
        Piece::On {
            place,
            form: Form::Pillar,
        } if part.recipe.ends_with("/psychic") => {
            let mut at = chest(place);
            at[1] += place.height_m * 0.19;
            let p = paint(Mask::Shockfront, life);
            for i in 0..3 {
                let t = (life * 1.4 + i as f32 / 3.).fract();
                billboard(
                    &mut frame.quads,
                    at,
                    0.22 + t * 0.93,
                    &Paint {
                        strength: p.strength * (1. - t),
                        ..p
                    },
                );
            }
            ring(
                &mut frame.quads,
                [place.base[0], place.base[1] + FLOOR_LIFT_M, place.base[2]],
                0.95,
                &paint(Mask::Mandala, life),
            );
        }
        Piece::On { place, form } => draw_on(frame, place, *form, &paint, life),
    }
}

fn draw_on(
    frame: &mut VfxFrame,
    place: &Place,
    form: Form,
    paint: &dyn Fn(Mask, f32) -> Paint,
    life: f32,
) {
    let [x, y, z] = place.base;
    let height = place.height_m;
    match form {
        Form::Glow => {
            billboard(
                &mut frame.quads,
                [x, y + height * 0.55, z],
                height * 0.6,
                &paint(Mask::Disc, life),
            );
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.7,
                &paint(Mask::Ring, life),
            );
        }
        Form::Pillar => {
            upright(
                &mut frame.quads,
                [x, y, z],
                0.45,
                height + 4.0,
                &paint(Mask::Pillar, life),
            );
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.6,
                &paint(Mask::Ring, life),
            );
        }
        Form::Rise => {
            upright(
                &mut frame.quads,
                [x, y, z],
                0.55,
                height * 1.3,
                &paint(Mask::Motes, life),
            );
            billboard(
                &mut frame.quads,
                [x, y + height * 0.5, z],
                height * 0.45,
                &paint(Mask::Disc, life * 0.5),
            );
        }
        Form::Mark => ring(
            &mut frame.quads,
            [x, y + FLOOR_LIFT_M, z],
            0.57,
            &paint(Mask::Mark, life),
        ),
        Form::Teleport => {
            column(
                &mut frame.quads,
                [x, y, z],
                0.45,
                height * 1.4,
                12,
                &paint(Mask::Column, life),
            );
            billboard(
                &mut frame.quads,
                [x, y + height * 0.5, z],
                height * 0.55,
                &paint(Mask::Disc, life),
            );
        }
        Form::Smite => {
            // A shaft of light striking down, the floor's sigil burning under it.
            upright(
                &mut frame.quads,
                [x, y, z],
                0.38,
                height + 5.0,
                &paint(Mask::Smite, life),
            );
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.85,
                &paint(Mask::Runes, life),
            );
            billboard(
                &mut frame.quads,
                [x, y + height * 0.55, z],
                height * 0.35,
                &paint(Mask::Disc, life),
            );
        }
        Form::Smoke => upright(
            &mut frame.quads,
            [x, y, z],
            0.75,
            height * 1.5,
            &paint(Mask::Smoke, life),
        ),
        Form::Ward => {
            billboard(
                &mut frame.quads,
                [x, y + height * 0.5, z],
                height * 0.62,
                &paint(Mask::Ward, life),
            );
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.75,
                &paint(Mask::Ring, life),
            );
        }
        Form::Summon => {
            ring(
                &mut frame.quads,
                [x, y + FLOOR_LIFT_M, z],
                0.9,
                &paint(Mask::Ring, life),
            );
            column(
                &mut frame.quads,
                [x, y, z],
                0.6,
                height * 1.2,
                14,
                &paint(Mask::Column, life),
            );
        }
        _ => billboard(
            &mut frame.quads,
            [x, y + height * 0.5, z],
            height * 0.5,
            &paint(Mask::Disc, life),
        ),
    }
}

fn draw_area(
    frame: &mut VfxFrame,
    area: &StagedArea,
    form: Form,
    toward: Option<[f32; 2]>,
    paint: &dyn Fn(Mask, f32) -> Paint,
    life: f32,
) {
    let size_m = area.view.size_ft as f32 / FEET_PER_SQUARE * area.square_m;
    let origin = area.origin;
    let floor = [
        origin[0],
        origin[1] - area.view.origin_h_m + FLOOR_LIFT_M,
        origin[2],
    ];
    // How far it has spread: areas open fast, then hold.
    let spread = (life * 4.0).min(1.0);
    let quads = &mut frame.quads;
    match (form, toward) {
        (Form::Burst, _) => {
            billboard(
                quads,
                origin,
                size_m * (0.35 + 0.75 * spread),
                &paint(Mask::Disc, life),
            );
            ring(
                quads,
                floor,
                size_m * (0.2 + 0.9 * spread),
                &paint(Mask::Ring, life),
            );
        }
        (Form::Cone, Some(toward)) => {
            // An SRD cone is as wide at its end as it is long.
            fan(
                quads,
                floor,
                toward,
                size_m * spread,
                0.5_f32.atan(),
                10,
                &paint(Mask::Fan, life),
            );
            for step in 1..=3 {
                let share = step as f32 / 3.0 * spread;
                let at = [
                    floor[0] + toward[0] * size_m * share,
                    floor[1] + 0.8,
                    floor[2] + toward[1] * size_m * share,
                ];
                billboard(
                    quads,
                    at,
                    size_m * 0.25 * share + 0.2,
                    &paint(Mask::Disc, life),
                );
            }
        }
        (Form::Breath, toward) => {
            // A breath rolls out from its source, billowing as it spreads: along a line a
            // rolling stream, over a cone a widening fan, round its source a billowing ring.
            let from = [floor[0], floor[1] + BREATH_HEIGHT_M, floor[2]];
            let reach = size_m * spread;
            match (area.view.shape.as_str(), toward) {
                ("line", Some(toward)) => {
                    let to = [
                        from[0] + toward[0] * reach,
                        from[1],
                        from[2] + toward[1] * reach,
                    ];
                    beam(quads, from, to, 0.55, &paint(Mask::Breath, life));
                }
                (_, Some(toward)) => {
                    fan(
                        quads,
                        from,
                        toward,
                        reach,
                        0.5_f32.atan(),
                        10,
                        &paint(Mask::Breath, life),
                    );
                    for step in 1..=4 {
                        let share = step as f32 / 4.0 * spread;
                        let at = [
                            from[0] + toward[0] * size_m * share,
                            from[1] - 0.2 * share,
                            from[2] + toward[1] * size_m * share,
                        ];
                        billboard(
                            quads,
                            at,
                            size_m * 0.3 * share + 0.25,
                            &paint(Mask::Breath, life),
                        );
                    }
                }
                (_, None) => {
                    billboard(
                        quads,
                        from,
                        size_m * (0.4 + 0.7 * spread),
                        &paint(Mask::Breath, life),
                    );
                    ring(quads, floor, size_m * spread, &paint(Mask::Ring, life));
                }
            }
        }
        (Form::Line, Some(toward)) => {
            let from = [floor[0], floor[1] + 1.0, floor[2]];
            let reach = size_m * spread;
            let to = [
                from[0] + toward[0] * reach,
                from[1],
                from[2] + toward[1] * reach,
            ];
            beam(quads, from, to, 0.35, &paint(Mask::Beam, life));
        }
        (Form::Column, _) => {
            let height = (size_m * COLUMN_RADII).min(COLUMN_MOST_M);
            column(
                quads,
                floor,
                size_m,
                height * spread,
                20,
                &paint(Mask::Column, life),
            );
            ring(quads, floor, size_m, &paint(Mask::Ring, life));
        }
        (Form::Aura, _) => {
            let radius = size_m + area.square_m * 0.5;
            ring(quads, floor, radius, &paint(Mask::Ring, 0.5 + life * 0.5));
            column(quads, floor, radius, 1.2, 24, &paint(Mask::Column, life));
        }
        (Form::Cube | Form::Wall, _) => {
            if let Some((low, high)) = area.bounds() {
                let height = size_m.max(WALL_HEIGHT_M) * spread;
                if form == Form::Cube {
                    cube(
                        quads,
                        low,
                        [high[0], low[1] + height, high[2]],
                        &paint(Mask::Fill, life),
                    );
                } else {
                    let (from, to) = wall_ends(area, low, high);
                    wall(quads, from, to, height, &paint(Mask::Wall, life));
                }
            }
        }
        _ => {}
    }
    // Every form also lights the squares the rules put in the area.
    let half = area.square_m * 0.5 - SQUARE_INSET_M;
    let fill = Paint {
        strength: paint(Mask::Fill, life).strength * SQUARE_STRENGTH,
        ..paint(Mask::Fill, life)
    };
    for point in &area.squares {
        let [x, y, z] = [point[0], point[1] + FLOOR_LIFT_M, point[2]];
        decal(
            quads,
            [
                [x - half, y, z - half],
                [x + half, y, z - half],
                [x + half, y, z + half],
                [x - half, y, z + half],
            ],
            &fill,
        );
    }
}

/// A wall's two ends along the longer side of its squares' bounds, on the lowest floor.
fn wall_ends(area: &StagedArea, low: [f32; 3], high: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let half = area.square_m * 0.5;
    if high[0] - low[0] >= high[2] - low[2] {
        let z = (low[2] + high[2]) * 0.5;
        (
            [low[0] + half * 0.2, low[1], z],
            [high[0] - half * 0.2, low[1], z],
        )
    } else {
        let x = (low[0] + high[0]) * 0.5;
        (
            [x, low[1], low[2] + half * 0.2],
            [x, low[1], high[2] - half * 0.2],
        )
    }
}

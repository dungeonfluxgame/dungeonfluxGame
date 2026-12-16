//! A cast gathers at the live rig, detaches at release and breaks into sparks on contact.
use std::f32::consts::TAU;

use crate::projectiles::{Flight, distance};
use crate::vfx::Form;
use crate::vfx_shapes::{Mask, Paint, VfxVertex, beam, billboard, exposed_billboard, ribbon, ring};

use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Charge {
    actor: String,
    spell: String,
    element: String,
    target: Option<[f32; 3]>,
    pub(super) seq: u64,
    release: f64,
    base: [f32; 3],
    scale: f32,
    focus: [f32; 3],
    palm: [f32; 3],
    family: u32,
    seed: f32,
    detached: bool,
    pub(super) sustained: bool,
}

impl VfxPlay {
    pub(super) fn prepare_cast(
        &mut self,
        staged: &Staged,
        actor: &str,
        place: Place,
        release: f64,
    ) {
        let sustained = staged.look.form == Form::Beam
            || (staged.look.form == Form::Line && staged.look.recipe.ends_with("/lightning"));
        let spell = staged.look.recipe.split('/').next().unwrap_or_default();
        if let Some(cast) = self.charges.iter_mut().rev().find(|c| {
            c.actor == actor
                && c.spell == spell
                && (c.release - release).abs() < STAGGER_MS
                && !c.detached
        }) {
            if staged.look.form != Form::Glow {
                cast.seq = staged.seq;
                cast.sustained = sustained;
                cast.release = release;
                cast.family = staged.family;
                cast.target = staged.aims.first().map(|a| chest(&a.place));
            }
            return;
        }
        self.charges.push(Charge {
            actor: actor.into(),
            spell: spell.into(),
            element: staged.look.family.clone(),
            target: staged.aims.first().map(|a| chest(&a.place)),
            seq: staged.seq,
            release,
            base: place.base,
            scale: (place.height_m / 1.75).clamp(0.55, 1.65),
            focus: hand(&place),
            palm: hand(&place),
            family: staged.family,
            seed: seed_of(staged.seq, 0),
            detached: false,
            sustained,
        });
    }

    /// The gesture shares the exact clock of the visible cast, including
    /// the hold while an attack die is in the air.
    pub fn charge_release(&self, actor: &str, now_ms: f64) -> Option<f64> {
        self.charges
            .iter()
            .filter(|c| c.actor == actor && (c.release - 900. ..c.release + 520.).contains(&now_ms))
            .min_by(|l, r| {
                (now_ms - l.release)
                    .abs()
                    .total_cmp(&(now_ms - r.release).abs())
            })
            .map(|c| c.release)
    }

    pub fn pose_casts(&mut self, now_ms: f64, anchors: impl Fn(&str) -> Option<[[f32; 3]; 2]>) {
        for cast in &mut self.charges {
            if cast.sustained && cast.detached {
                if let Some([focus, palm]) = anchors(&cast.actor) {
                    cast.focus = focus;
                    cast.palm = palm;
                    for part in self.parts.iter_mut().filter(|part| part.seq == cast.seq) {
                        match &mut part.piece {
                            Piece::Travel {
                                flight,
                                form: Form::Beam,
                                ..
                            } => flight.from = focus,
                            Piece::Held {
                                from,
                                form: Form::Beam,
                                ..
                            } => *from = focus,
                            Piece::Area {
                                path,
                                form: Form::Line,
                                ..
                            } if !path.is_empty() => path[0] = focus,
                            _ => {}
                        }
                    }
                }
                continue;
            }
            if cast.detached || now_ms < cast.release - 900. {
                continue;
            }
            if let Some([focus, palm]) = anchors(&cast.actor) {
                cast.focus = focus;
                // Draw a small tongue out along the shot so it reads clear of the caster.
                if cast.element == "fire"
                    && let Some(to) = cast.target
                    && let Some(dir) = unit(std::array::from_fn(|k| to[k] - focus[k]))
                {
                    cast.focus = std::array::from_fn(|k| focus[k] + dir[k] * cast.scale * 0.045);
                }
                cast.palm = palm;
            }
            if now_ms < cast.release {
                continue;
            }
            cast.detached = true;
            for part in &mut self.parts {
                if part.seq != cast.seq || part.shown_ms.is_some() {
                    continue;
                }
                match &mut part.piece {
                    Piece::Travel {
                        flight,
                        form: Form::Bolt | Form::Darts | Form::Beam,
                        ..
                    } => flight.from = cast.focus,
                    Piece::Held {
                        from,
                        form: Form::Beam,
                        ..
                    } => *from = cast.focus,
                    Piece::Area {
                        path,
                        form: Form::Line,
                        ..
                    } if !path.is_empty() => path[0] = cast.focus,
                    _ => {}
                }
            }
        }
    }
}

fn tint(p: Paint, mask: Mask, gain: f32) -> Paint {
    Paint {
        mask,
        strength: p.strength * gain,
        ..p
    }
}

impl Charge {
    pub(super) fn draw(&self, now_ms: f64, out: &mut Vec<VfxVertex>) -> bool {
        let dt = ((now_ms - self.release) * 0.001) as f32;
        if dt >= 0.52 {
            return false;
        }
        if dt <= -0.9 {
            return true;
        }
        let rise = smoothstep(-0.9, -0.06, dt);
        let after = dt.max(0.);
        let pulse = (-dt.abs() * 11.).exp();
        let s = self.scale;
        let paint = Paint {
            family: self.family,
            mask: Mask::Mandala,
            seed: self.seed,
            life: rise,
            strength: smoothstep(-0.90, -0.58, dt) * (1. - smoothstep(0., 0.52, after)),
        };
        let mut floor = self.base;
        floor[1] += FLOOR_LIFT_M;
        ring(
            out,
            floor,
            s * (0.48 + 0.51 * rise + 0.68 * after),
            &tint(paint, Mask::Mandala, 0.84),
        );
        let ignition = if self.element == "fire" {
            // A dim coal through the pickup, then a brief flare as the
            // focus clears the head and reaches its release position.
            0.10 + 0.78 * smoothstep(-0.54, -0.12, dt)
        } else {
            1.
        };
        let p = Paint {
            strength: paint.strength * ignition * (1. - smoothstep(0., 0.32, after)),
            ..paint
        };
        if p.strength <= 0. {
            return true;
        }
        // Spirals contract from opposite sides of the body. Feed one from the free palm.
        // Elemental effects already have a directional current. Keep
        // their silhouette free of the long ceremonial ground ribbons.
        let strands = if matches!(self.element.as_str(), "fire" | "lightning") {
            0
        } else {
            3
        };
        for strand in 0..strands {
            let phase = self.seed * TAU + strand as f32 * TAU / 3. + dt * 5.8;
            let points: [[f32; 3]; 29] = std::array::from_fn(|i| {
                let u = i as f32 / 28.;
                let w = u * (2. - u);
                let a = phase + u * 5.6;
                let radius = s * (1. - w) * (0.87 - 0.39 * rise);
                let start = if strand == 0 { self.palm } else { self.base };
                let r = if strand == 0 {
                    radius * 0.32 * u
                } else {
                    radius
                };
                [
                    start[0] + (self.focus[0] - start[0]) * w + r * a.cos(),
                    start[1]
                        + (self.focus[1] - start[1]) * w
                        + s * u * (1. - u) * (a * 1.6).sin() * 0.79,
                    start[2] + (self.focus[2] - start[2]) * w + r * a.sin(),
                ]
            });
            ribbon(
                out,
                &points,
                s * (0.011 + 0.014 * rise),
                &tint(p, Mask::Trail, 0.74),
            );
            for k in 0..5 {
                let t = (k as f32 * 0.2 + dt * 1.45 + self.seed).rem_euclid(1.);
                let pos = points[(t * 28.) as usize];
                billboard(
                    out,
                    pos,
                    s * 0.056,
                    &tint(p, Mask::Star, (t * TAU * 0.5).sin()),
                );
            }
        }
        let r = s * (0.105 + 0.155 * rise + 0.062 * pulse);
        billboard(out, self.palm, 0.105 * s, &tint(p, Mask::Disc, 0.32));
        billboard(out, self.focus, r, &tint(p, Mask::Disc, 0.34));
        let at = self.focus;
        match self.element.as_str() {
            "radiant" => {
                for i in 0..8 {
                    let a = i as f32 * TAU / 8. + dt;
                    let reach = if i % 2 == 0 { 1.2 } else { 0.62 };
                    let end = [
                        at[0] + a.cos() * r * reach,
                        at[1] + a.sin() * r * reach,
                        at[2] + (a * 2.).cos() * r * 0.8,
                    ];
                    beam(out, at, end, 0.018 * s, &tint(p, Mask::Torrent, 0.68));
                }
                billboard(out, at, r * 1.12, &tint(p, Mask::Mandala, 0.78));
                billboard(out, at, r * 1.85, &tint(p, Mask::Star, 0.83));
            }
            "fire" => {
                fire(out, at, r * (0.43 + 0.55 * ignition), p);
                for i in 0..22 {
                    let h = arc::hash(21 + i * 43);
                    let u = (dt * 1.73 + h).rem_euclid(1.);
                    let a = i as f32 * 2.4 + dt * 3.;
                    let d = r * (0.15 + u * 0.78);
                    let tip = [
                        at[0] + a.cos() * d,
                        at[1] + r * (u * 2.2 - 0.45),
                        at[2] + a.sin() * d,
                    ];
                    beam(
                        out,
                        [tip[0] - r * 0.05, tip[1] - r * 0.105, tip[2]],
                        tip,
                        0.011 * s,
                        &tint(p, Mask::Cinder, 0.64 * (1. - u)),
                    );
                }
            }
            "frost" => ice(out, at, r * 1.12, dt * 3., p),
            "lightning" => {
                // Short discharges spread *toward* the target, never
                // around the head, even during the cross-body wind-up.
                let dir = self
                    .target
                    .and_then(|to| unit(std::array::from_fn(|k| to[k] - at[k])))
                    .unwrap_or([0., -1., 0.]);
                let side = unit(cross(dir, [0., 1., 0.])).unwrap_or([1., 0., 0.]);
                let up = cross(side, dir);
                for i in 0..5 {
                    let seed = (p.seed * 65535.) as u32 + i * 71 + ((dt + 1.) * 16.) as u32;
                    let angle = arc::hash(seed) * TAU;
                    let reach = r * (0.39 + 1.12 * arc::hash(seed + 7));
                    let end = std::array::from_fn(|k| {
                        at[k]
                            + reach
                                * (dir[k]
                                    + 0.73 * side[k] * angle.cos()
                                    + 0.57 * up[k] * angle.sin())
                    });
                    arc::finger(
                        out,
                        at,
                        end,
                        seed,
                        0.030 * s,
                        tint(p, Mask::Discharge, 0.85),
                    );
                }
                billboard(
                    out,
                    at,
                    0.47 * s,
                    &tint(p, Mask::Radiance, 0.40 + 0.19 * pulse),
                );
                billboard(out, at, 0.34 * s, &tint(p, Mask::Star, 0.55 + pulse * 0.42));
            }
            "psychic" if dt >= 0. && self.target.is_some() => {
                let target = self.target.unwrap();
                let peak = (dt / 0.25).min(1.);
                for sign in [-1., 1.] {
                    let points: [[f32; 3]; 23] = std::array::from_fn(|i| {
                        let t = i as f32 / 22. * peak;
                        let arch = sign * 0.34 * (TAU * 0.5 * t).sin();
                        [
                            at[0] + (target[0] - at[0]) * t + arch * (t * 10.).cos(),
                            at[1] + (target[1] - at[1]) * t + arch * (t * 10.).sin() + 0.35 * t,
                            at[2] + (target[2] - at[2]) * t + arch * (t * 10.).cos(),
                        ]
                    });
                    ribbon(out, &points, 0.063, &tint(p, Mask::Torrent, 0.9));
                }
            }
            _ => {
                for i in 0..6 {
                    let a = i as f32 * TAU / 6. + dt * 4.;
                    let gem = [
                        at[0] + a.cos() * r,
                        at[1] + a.sin() * r,
                        at[2] + (a + dt).cos() * r,
                    ];
                    billboard(out, gem, r * 0.35, &tint(p, Mask::Star, 0.97));
                }
                billboard(out, at, r * 1.35, &tint(p, Mask::Star, 0.74));
            }
        }
        true
    }
}

pub(super) fn wake(out: &mut Vec<VfxVertex>, flight: &Flight, t: f32, open: f32, r: f32, p: Paint) {
    let length = flight.length_m().max(0.01);
    let reach = (2.85 / length).min(0.65).min(t);
    let dir = flight.direction(t);
    let side = unit(cross(dir, [0., 1., 0.])).unwrap_or([1., 0., 0.]);
    let up = cross(side, dir);
    for j in 0..3 {
        let points: [[f32; 3]; 32] = std::array::from_fn(|i| {
            let w = 1. - i as f32 / 31.;
            let pos = flight.at(t - w * reach);
            let a = TAU * (p.seed + j as f32 / 3. + w * 0.92 - t * 1.6);
            let b = r * w * (2.3 - w) * (reach * length).min(1.);
            std::array::from_fn(|k| pos[k] + b * (side[k] * a.cos() + up[k] * a.sin()))
        });
        ribbon(out, &points, r * 0.092, &tint(p, Mask::Trail, 0.72));
        for i in [5, 13, 21] {
            billboard(out, points[i], r * 0.35, &tint(p, Mask::Star, 0.8));
        }
    }
    exposed_billboard(
        out,
        flight.at(t),
        flight.at(open),
        r * 2.65,
        &tint(p, Mask::Star, 1.),
    );
}

pub(super) fn bloom(out: &mut Vec<VfxVertex>, at: [f32; 3], miss: bool, p: Paint) {
    let t = p.life;
    let fade = 1. - smoothstep(0.15, 1., t);
    let p = Paint {
        strength: fade,
        ..p
    };
    let s = if miss { 0.61 } else { 1. };
    let shock = t * (2. - t);
    let flash = 1. - smoothstep(0.03, 0.55, t);
    billboard(
        out,
        at,
        s * (0.48 + 0.29 * shock),
        &tint(p, Mask::Disc, 0.82 * flash),
    );
    billboard(
        out,
        at,
        s * (0.73 + 0.66 * shock),
        &tint(p, Mask::Star, flash),
    );
    billboard(
        out,
        at,
        s * (0.23 + 1.08 * shock),
        &tint(p, Mask::Corona, 0.91),
    );
    for i in 0..30 {
        let h = seed_of((p.seed * 65535.) as u64, i);
        let a = i as f32 * 2.399963 + p.seed * TAU;
        let y = 2. * h - 0.76;
        let v = [a.cos(), y, a.sin()];
        let speed = s * (0.47 + 0.86 * ((h * 37.).fract()));
        let at_time = |u: f32| {
            let d = speed * u * (2. - u);
            [
                at[0] + v[0] * d,
                at[1] + v[1] * d - 0.47 * s * u * u,
                at[2] + v[2] * d,
            ]
        };
        let tip = at_time(t);
        beam(
            out,
            at_time((t - 0.13).max(0.)),
            tip,
            0.012 * s,
            &tint(p, Mask::Trail, 0.94),
        );
        billboard(
            out,
            tip,
            (0.036 + 0.058 * h) * s,
            &tint(p, Mask::Star, 0.91),
        );
    }
}

mod arc;
pub(super) fn spark_contact(out: &mut Vec<VfxVertex>, at: [f32; 3], p: Paint) {
    let seed = (p.seed * 65535.) as u32;
    for i in 0..3 {
        let k = seed + i * 47;
        let angle = arc::hash(k + 1) * TAU;
        let offset = (p.life * 6.).floor();
        let r = 0.27 + 0.22 * arc::hash(k + offset as u32);
        let tip = [
            at[0] + angle.cos() * r,
            at[1] - 0.08 - 0.7 * arc::hash(k + 4),
            at[2] + angle.sin() * r,
        ];
        fork(
            out,
            at,
            tip,
            offset * 3.2,
            tint(
                p,
                Mask::Discharge,
                (1. - smoothstep(0.4, 1., p.life)) * 0.83,
            ),
        );
    }
    for i in 0..19 {
        let k = seed + 37 * i;
        let t = (p.life - 0.27 * arc::hash(k + 3)) * 1.48;
        if !(0.0..1.).contains(&t) {
            continue;
        }
        let angle = arc::hash(k) * TAU;
        let r = 0.2 + arc::hash(k + 1) * 0.64;
        let pt = |u: f32| {
            [
                at[0] + r * angle.cos() * u,
                at[1] + (1.8 * arc::hash(k + 2) - 0.56 - 0.95 * u) * u,
                at[2] + r * angle.sin() * u,
            ]
        };
        beam(
            out,
            pt((t - 0.13).max(0.)),
            pt(t),
            0.051,
            &tint(p, Mask::Discharge, 1. - t * t),
        );
    }
}

mod flame;
use arc::fork;
use flame::fire;
pub(super) use flame::{detonate, fire_burst, fireball};

fn ice(out: &mut Vec<VfxVertex>, at: [f32; 3], r: f32, phase: f32, p: Paint) {
    for i in 0..15 {
        let a = phase + i as f32 * 2.4;
        let y = (i as f32 - 7.) / 8.;
        let spread = (1. - y * y).sqrt();
        let pt = |d: f32| {
            [
                at[0] + spread * a.cos() * r * d,
                at[1] + r * d * y,
                at[2] + spread * a.sin() * r * d,
            ]
        };
        beam(
            out,
            pt(0.24),
            pt(0.79 + 0.48 * seed_of(2, i)),
            r * 0.105,
            &tint(p, Mask::Facet, 1.),
        );
    }
}

pub(super) fn frost_ray(out: &mut Vec<VfxVertex>, a: [f32; 3], b: [f32; 3], p: Paint) {
    let dir = unit(std::array::from_fn(|k| b[k] - a[k])).unwrap_or([0., 0., 1.]);
    let right = unit(cross(dir, [0., 1., 0.])).unwrap_or([1., 0., 0.]);
    let up = cross(right, dir);
    beam(out, a, b, 0.25, &tint(p, Mask::Torrent, 0.96));
    for sign in [-1., 1.] {
        let strand: [[f32; 3]; 39] = std::array::from_fn(|i| {
            let u = i as f32 / 38.;
            let x = u * 23. - p.life * 8.;
            let r = sign * (0.07 + 0.15 * u) * (u * 3.).min(1.);
            std::array::from_fn(|k| {
                a[k] + (b[k] - a[k]) * u + r * (up[k] * x.sin() + right[k] * x.cos())
            })
        });
        ribbon(out, &strand, 0.025, &tint(p, Mask::Torrent, 0.68));
        for i in (3..38).step_by(3) {
            let shard = std::array::from_fn(|k| {
                strand[i][k] * 2. - (a[k] + (b[k] - a[k]) * i as f32 / 38.)
            });
            beam(out, strand[i - 1], shard, 0.04, &tint(p, Mask::Facet, 0.91));
        }
    }
    ice(out, b, 0.46, p.life * 1.65, p);
}

pub(super) fn storm(
    out: &mut Vec<VfxVertex>,
    area: &StagedArea,
    toward: Option<[f32; 2]>,
    path: &[[f32; 3]],
    eye: [f32; 3],
    p: Paint,
    acid: bool,
) {
    let r = area.view.size_ft as f32 / FEET_PER_SQUARE * area.square_m;
    let [x, y, z] = area.origin;
    let floor = y - area.view.origin_h_m + FLOOR_LIFT_M;
    let t = p.life;
    if path.len() > 1 {
        let front = (t * 6.).min(1.) * path.windows(2).map(|w| distance(w[0], w[1])).sum::<f32>();
        let mut crossed = 0.;
        for pair in path.windows(2) {
            let a = pair[0];
            let dist = distance(a, pair[1]);
            if crossed >= front || dist < 0.01 {
                break;
            }
            let u = ((front - crossed) / dist).min(1.);
            let b = std::array::from_fn(|k| a[k] + u * (pair[1][k] - a[k]));
            // Four short return strokes reuse two distinct channels.
            let tick = (t * 6.8).min(3.99);
            let flicker = 0.66 + 0.34 * (1. - tick.fract()).powi(2);
            arc::discharge(
                out,
                a,
                b,
                ((tick * 0.5).floor() + 0.82 * tick.fract()) / 0.32,
                tint(p, Mask::Discharge, flicker),
                eye,
            );
            // The luminous footprint is a ground decal. Splat colour can
            // cover terrain even where there is no opaque depth to relight.
            let pools = (distance(a, b) / 1.38).ceil().clamp(1., 10.) as usize;
            for i in 0..pools {
                let along = (i as f32 + 0.5) / pools as f32;
                let ground = [
                    a[0] + along * (b[0] - a[0]),
                    area.squares
                        .iter()
                        .min_by(|p, q| {
                            let d2 = |v: &&[f32; 3]| {
                                (v[0] - a[0] - along * (b[0] - a[0])).powi(2)
                                    + (v[2] - a[2] - along * (b[2] - a[2])).powi(2)
                            };
                            d2(p).total_cmp(&d2(q))
                        })
                        .map_or(floor, |s| s[1])
                        + 0.063,
                    a[2] + along * (b[2] - a[2]),
                ];
                ring(
                    out,
                    ground,
                    1.86,
                    &tint(p, Mask::GroundFlash, 0.34 * flicker),
                );
            }
            let contact = smoothstep(0.90, 1., u);
            billboard(out, b, 0.58, &tint(p, Mask::Star, contact * flicker));
            billboard(out, b, 0.70, &tint(p, Mask::Radiance, contact * 0.57));
            crossed += dist;
        }
        return;
    }
    if let Some([dx, dz]) = toward {
        let far = area.squares.iter().max_by(|a, b| {
            let dist = |point: &&[f32; 3]| (point[0] - x) * dx + (point[2] - z) * dz;
            dist(a).total_cmp(&dist(b))
        });
        let length = far.map_or(r, |pt| {
            ((pt[0] - x) * dx + (pt[2] - z) * dz).max(0.1).min(r)
        });
        let reach = length * (t * 6.).min(1.);
        let slope = far.map_or(0., |pt| (pt[1] - floor) / length);
        let a = [x, floor + 1.15, z];
        let b = [x + dx * reach, a[1] + slope * reach, z + dz * reach];
        fork(out, a, b, t * 22., p);
        for i in 1..7 {
            let d = reach * i as f32 / 8.;
            let sign = if i % 2 == 0 { 1. } else { -1. };
            let mid = [x + dx * d, a[1] + slope * d, z + dz * d];
            let end = [
                mid[0] + dx - dz * sign,
                floor + slope * d,
                mid[2] + dz + dx * sign,
            ];
            fork(out, mid, end, t * 31. + d, p);
            billboard(out, end, 0.52, &tint(p, Mask::Star, 0.85));
        }
        return;
    }
    let wave = (t * 2.5).min(1.);
    let origin = [x, floor + 0.07, z];
    let pulse = 1. - smoothstep(0.31, 0.96, t);
    let flare = [x, floor + 0.36, z];
    billboard(
        out,
        flare,
        r * (0.21 + wave * 0.43),
        &tint(p, Mask::Disc, 0.76 * pulse),
    );
    ring(
        out,
        origin,
        r * wave * 1.3,
        &tint(p, Mask::Shockfront, pulse),
    );
    for i in 0..42 {
        let h = seed_of(53, i);
        let a = i as f32 * 2.4 + p.seed;
        let v = (t * (1.2 + h)).min(1.);
        let d = r * (0.4 + 0.65 * h) * v * (2. - v);
        let tip = [
            x + a.cos() * d,
            floor + 4. * v * (1. - v) * (0.62 + 1.62 * (h * 7.).fract()),
            z + a.sin() * d,
        ];
        if acid {
            billboard(out, tip, 0.12 + h * 0.16, &tint(p, Mask::Disc, 0.96));
            ring(
                out,
                [tip[0], floor, tip[2]],
                v * 0.29,
                &tint(p, Mask::Ring, 0.62),
            );
        } else {
            let tail = [
                tip[0] - 0.46 * a.cos(),
                tip[1] - 0.5 * (1. - v),
                tip[2] - 0.46 * a.sin(),
            ];
            beam(out, tail, tip, 0.068, &tint(p, Mask::Facet, pulse));
        }
    }
    billboard(
        out,
        [x, floor + 0.85, z],
        r * wave * 0.77,
        &tint(
            p,
            Mask::Corona,
            if acid { 0.26 * pulse } else { 0.88 * pulse },
        ),
    );
}

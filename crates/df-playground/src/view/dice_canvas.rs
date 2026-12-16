//! 3D dice tray renderer on an HTML5 `<canvas>` inside `.kit-roll-tray`.
//!
//! Tumbles the server's seeded [`df_battle_dice::wire::DiceThrowView`] once on the page with
//! [`df_battle_dice::RapierTumbler`] (the server decides every value and sends only the seed), then
//! plays the trajectories back using [`df_battle_dice::playback::pose_at`] and
//! [`df_battle_dice::solids::Solid`] geometry with perspective projection, dynamic height-aware
//! felt shadows, directional shading, metallic gold beveled edges, and 3D-oriented face numerals.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, Document, Element, HtmlCanvasElement};

use df_battle_dice::RapierTumbler;
use df_battle_dice::playback::{Pose, pose_at};
use df_battle_dice::solids::Solid;
use df_battle_dice::wire::{DIE_RADIUS_MM, DiceThrowView, DieKind, DieTrackView};

use crate::page_log::note_error;
use crate::timeline::ErrorSource;

/// Die radius in tray metres (`DIE_RADIUS_MM / 1000`).
const DIE_RADIUS_M: f32 = DIE_RADIUS_MM / 1000.0;
/// Backing canvas resolution (2:1 aspect matching the tray, crisp on high-DPI displays).
const CANVAS_W: u32 = 880;
const CANVAS_H: u32 = 440;
/// Camera world position in tray metres: elevated, slightly angled for 3D depth.
const CAM_POS: [f32; 3] = [0.0, 3.65, 1.55];
/// Camera look-at target in tray metres.
const CAM_TARGET: [f32; 3] = [0.0, 0.05, 0.05];
/// Perspective focal factor (higher = tighter framing on the tray).
const FOCAL: f32 = 1.62;
/// Key light direction (normalized at use site).
const KEY_LIGHT: [f32; 3] = [-0.38, 0.86, 0.34];

/// Seeded throws tumbled on this page, kept so a re-drawn roll card tumbles its throw once.
const MOST_TUMBLED: usize = 8;

thread_local! {
    /// Each seeded throw as the server sent it, beside its tumble.
    static TUMBLED: RefCell<Vec<(DiceThrowView, DiceThrowView)>> =
        const { RefCell::new(Vec::new()) };
    /// Finished RAF closures, dropped outside their own callback to avoid self-drop UAF in
    /// `wasm-bindgen`.
    static RETIRED: RefCell<Vec<Closure<dyn FnMut(f64)>>> = const { RefCell::new(Vec::new()) };
}

fn drop_retired() {
    let retired = RETIRED.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    drop(retired);
}

fn retire(closure: Option<Closure<dyn FnMut(f64)>>) {
    if let Some(closure) = closure {
        RETIRED.with(|cell| cell.borrow_mut().push(closure));
    }
}

/// `physics` with its tracks: a seeded throw is tumbled once with Rapier (and remembered), a throw
/// sent with its tracks plays as sent. A throw that cannot be tumbled is noted in the page's log
/// and shows no dice.
fn tumbled(physics: DiceThrowView) -> DiceThrowView {
    if !physics.needs_tumble() {
        return physics;
    }
    TUMBLED.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((_, done)) = cache.iter().find(|(seeded, _)| *seeded == physics) {
            return done.clone();
        }
        match physics.materialize_with(&RapierTumbler::new()) {
            Ok(done) => {
                if cache.len() >= MOST_TUMBLED {
                    cache.remove(0);
                }
                cache.push((physics, done.clone()));
                done
            }
            Err(error) => {
                note_error(
                    ErrorSource::Draw,
                    &format!("could not tumble the dice: {error}"),
                );
                physics
            }
        }
    })
}

/// Creates a `<canvas class="kit-roll-canvas">` and starts its `requestAnimationFrame` playback
/// loop for `physics`, starting at `delay_ms` after insertion (minus `age_ms` if already underway).
pub fn mount(
    document: &Document,
    physics: DiceThrowView,
    delay_ms: u64,
    age_ms: u64,
) -> Result<Element, JsValue> {
    drop_retired();
    let canvas: HtmlCanvasElement = document.create_element("canvas")?.dyn_into()?;
    canvas.set_class_name("kit-roll-canvas");
    canvas.set_width(CANVAS_W);
    canvas.set_height(CANVAS_H);
    canvas.set_attribute("aria-hidden", "true")?;

    let ctx: CanvasRenderingContext2d = canvas
        .get_context("2d")?
        .ok_or_else(|| JsValue::from_str("2d canvas context unavailable"))?
        .dyn_into()?;

    let physics = tumbled(physics);
    let solids: Vec<Solid> = physics
        .dice
        .iter()
        .map(|track| Solid::of(track.kind))
        .collect();
    let start_perf_ms = perf_now() + (delay_ms as f64 - age_ms as f64);
    let settle_ms = f64::from(physics.settle_ms);

    // Draw initial frame immediately so the tray is never blank.
    let initial_elapsed = (perf_now() - start_perf_ms).max(0.0) as f32;
    draw_frame(&ctx, &physics, &solids, initial_elapsed);

    if initial_elapsed as f64 <= settle_ms + 250.0 {
        start_loop(
            canvas.clone(),
            ctx,
            physics,
            solids,
            start_perf_ms,
            settle_ms,
        );
    }
    Ok(canvas.into())
}

fn perf_now() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |perf| perf.now())
}

fn start_loop(
    canvas: HtmlCanvasElement,
    ctx: CanvasRenderingContext2d,
    physics: DiceThrowView,
    solids: Vec<Solid>,
    start_perf_ms: f64,
    settle_ms: f64,
) {
    type RafCb = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;
    let slot: RafCb = Rc::new(RefCell::new(None));
    let slot_inner = Rc::clone(&slot);

    let closure = Closure::wrap(Box::new(move |now_ms: f64| {
        drop_retired();
        if !canvas.is_connected() {
            retire(slot_inner.borrow_mut().take());
            return;
        }
        let elapsed = (now_ms - start_perf_ms).max(0.0);
        draw_frame(&ctx, &physics, &solids, elapsed as f32);
        let scheduled = elapsed < settle_ms + 250.0
            && web_sys::window().is_some_and(|window| {
                slot_inner.borrow().as_ref().is_some_and(|cb| {
                    window
                        .request_animation_frame(cb.as_ref().unchecked_ref())
                        .is_ok()
                })
            });
        if !scheduled {
            retire(slot_inner.borrow_mut().take());
        }
    }) as Box<dyn FnMut(f64)>);

    let scheduled = web_sys::window().is_some_and(|window| {
        window
            .request_animation_frame(closure.as_ref().unchecked_ref())
            .is_ok()
    });
    if scheduled {
        *slot.borrow_mut() = Some(closure);
    }
}

struct Camera {
    pos: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
}

impl Camera {
    fn for_throw(physics: &DiceThrowView, elapsed_ms: f32) -> Self {
        let settle_ms = (physics.settle_ms as f32).max(1.0);
        let mut cx = 0.0_f32;
        let mut cz = 0.0_f32;
        let mut count = 0.0_f32;
        let mut rest_positions = Vec::with_capacity(physics.dice.len());
        for track in &physics.dice {
            if let Some(pose) = pose_at(track, settle_ms) {
                cx += pose.position_m[0];
                cz += pose.position_m[2];
                count += 1.0;
                rest_positions.push(pose.position_m);
            }
        }
        if count > 0.0 {
            cx /= count;
            cz /= count;
        }
        let mut max_span = 0.0_f32;
        for pos in &rest_positions {
            let dx = (pos[0] - cx).abs();
            let dz = (pos[2] - cz).abs();
            max_span = max_span.max(dx).max(dz * 1.6);
        }
        // Smoothstep from wide throw overview into a centered close-up on the resting dice.
        let t = (elapsed_ms / settle_ms).clamp(0.0, 1.0);
        let s = t * t * (3.0 - 2.0 * t);

        let target = [
            CAM_TARGET[0] + (cx - CAM_TARGET[0]) * s,
            CAM_TARGET[1] + (0.06 - CAM_TARGET[1]) * s,
            CAM_TARGET[2] + (cz - CAM_TARGET[2]) * s,
        ];
        let close_y = (1.65 + max_span * 1.45).clamp(1.70, 3.15);
        let close_z = close_y * 0.42;
        let pos = [
            CAM_POS[0] + (cx - CAM_POS[0]) * s,
            CAM_POS[1] + (close_y - CAM_POS[1]) * s,
            CAM_POS[2] + (cz + close_z - CAM_POS[2]) * s,
        ];

        let forward = normalize(sub(target, pos));
        let world_up = [0.0, 1.0, 0.0];
        let right = normalize(cross(forward, world_up));
        let up = cross(right, forward);
        Self {
            pos,
            right,
            up,
            forward,
        }
    }

    fn project(&self, point: [f32; 3]) -> Option<(f32, f32, f32)> {
        let rel = sub(point, self.pos);
        let z = dot(rel, self.forward);
        if z <= 0.1 {
            return None;
        }
        let x = dot(rel, self.right);
        let y = dot(rel, self.up);
        let w = CANVAS_W as f32;
        let h = CANVAS_H as f32;
        let scale = h * FOCAL / z;
        Some((w * 0.5 + x * scale, h * 0.5 - y * scale, z))
    }
}

fn draw_frame(
    ctx: &CanvasRenderingContext2d,
    physics: &DiceThrowView,
    solids: &[Solid],
    elapsed_ms: f32,
) {
    let w = f64::from(CANVAS_W);
    let h = f64::from(CANVAS_H);
    ctx.clear_rect(0.0, 0.0, w, h);

    let cam = Camera::for_throw(physics, elapsed_ms);
    let light = normalize(KEY_LIGHT);
    let settled = elapsed_ms >= physics.settle_ms as f32;

    // Collect poses sorted back-to-front by camera depth so closer dice draw cleanly over farther.
    let mut order: Vec<(usize, Pose, f32)> = physics
        .dice
        .iter()
        .enumerate()
        .filter_map(|(index, track)| {
            let pose = pose_at(track, elapsed_ms)?;
            let depth = dot(sub(pose.position_m, cam.pos), cam.forward);
            Some((index, pose, depth))
        })
        .collect();
    order.sort_by(|a, b| b.2.total_cmp(&a.2));

    // Pass 1: soft shadows on the felt beneath every die.
    for &(_, pose, _) in &order {
        draw_shadow(ctx, &cam, pose.position_m);
    }

    // Pass 2: 3D shaded polyhedra with beveled gold edges and oriented numerals.
    for (index, pose, _) in order {
        let track = &physics.dice[index];
        let solid = &solids[index];
        draw_die(ctx, &cam, light, track, solid, pose, settled);
    }
}

fn draw_shadow(ctx: &CanvasRenderingContext2d, cam: &Camera, pos: [f32; 3]) {
    let height = (pos[1] - DIE_RADIUS_M * 0.55).max(0.0);
    let Some((sx, sy, z)) = cam.project([pos[0] + height * 0.16, 0.0, pos[2] - height * 0.08])
    else {
        return;
    };
    let spread = 1.0 + height * 0.75;
    let rx = (DIE_RADIUS_M * 1.05 * spread * (CANVAS_H as f32) * FOCAL / z) as f64;
    let ry = rx * 0.68;
    let alpha = (0.48 / (1.0 + height * 1.4)).clamp(0.1, 0.5);

    ctx.save();
    ctx.set_fill_style_str(&format!("rgba(0, 0, 0, {alpha:.3})"));
    ctx.begin_path();
    let _ = ctx.ellipse(
        f64::from(sx),
        f64::from(sy),
        rx,
        ry,
        0.0,
        0.0,
        std::f64::consts::TAU,
    );
    ctx.fill();
    ctx.restore();
}

struct ProjectedFace {
    index: usize,
    depth: f32,
    points: Vec<(f32, f32)>,
    world_normal: [f32; 3],
    center: [f32; 3],
    u_axis: [f32; 3],
    v_axis: [f32; 3],
}

fn draw_die(
    ctx: &CanvasRenderingContext2d,
    cam: &Camera,
    light: [f32; 3],
    track: &DieTrackView,
    solid: &Solid,
    pose: Pose,
    settled: bool,
) {
    let world_corners: Vec<[f32; 3]> = solid
        .corners
        .iter()
        .map(|corner| {
            let scaled = scale(*corner, DIE_RADIUS_M);
            add(rotate_vec(pose.rotation, scaled), pose.position_m)
        })
        .collect();

    let mut visible = Vec::with_capacity(solid.faces.len());
    let mut top_face_idx: Option<(usize, f32)> = None;

    for (face_idx, corner_indices) in solid.faces.iter().enumerate() {
        let world_normal = normalize(rotate_vec(pose.rotation, solid.normals[face_idx]));
        if world_normal[1] > top_face_idx.map_or(-2.0, |(_, best)| best) {
            top_face_idx = Some((face_idx, world_normal[1]));
        }

        let mut center = [0.0_f32; 3];
        for &ci in corner_indices {
            center = add(center, world_corners[ci]);
        }
        let inv = 1.0 / (corner_indices.len().max(1) as f32);
        center = scale(center, inv);

        let to_cam = normalize(sub(cam.pos, center));
        if dot(world_normal, to_cam) <= 0.02 {
            continue;
        }

        let mut points = Vec::with_capacity(corner_indices.len());
        let mut depth_sum = 0.0_f32;
        let mut ok = true;
        for &ci in corner_indices {
            if let Some((px, py, pz)) = cam.project(world_corners[ci]) {
                points.push((px, py));
                depth_sum += pz;
            } else {
                ok = false;
                break;
            }
        }
        if !ok || points.len() < 3 {
            continue;
        }

        // Build stable tangent frame on the face from corner 0 -> center.
        let v_raw = sub(world_corners[corner_indices[0]], center);
        let v_axis = normalize(sub(v_raw, scale(world_normal, dot(v_raw, world_normal))));
        let u_axis = normalize(cross(v_axis, world_normal));

        visible.push(ProjectedFace {
            index: face_idx,
            depth: depth_sum * inv,
            points,
            world_normal,
            center,
            u_axis,
            v_axis,
        });
    }

    visible.sort_by(|a, b| b.depth.total_cmp(&a.depth));
    let winning_face = top_face_idx.map(|(idx, _)| idx);

    for face in &visible {
        let ndl = dot(face.world_normal, light).max(0.0);
        let rim =
            (1.0 - dot(face.world_normal, normalize(sub(cam.pos, face.center))).max(0.0)).powf(2.0);
        let is_top = settled && winning_face == Some(face.index);

        // Rich obsidian-indigo enamel with warm gold-lit top face at rest.
        let (r, g, b) = if is_top {
            (
                (28.0 + ndl * 34.0 + rim * 18.0) as u8,
                (38.0 + ndl * 44.0 + rim * 16.0) as u8,
                (66.0 + ndl * 52.0 + rim * 14.0) as u8,
            )
        } else {
            (
                (16.0 + ndl * 24.0 + rim * 14.0) as u8,
                (22.0 + ndl * 30.0 + rim * 12.0) as u8,
                (40.0 + ndl * 42.0 + rim * 16.0) as u8,
            )
        };

        ctx.begin_path();
        ctx.move_to(f64::from(face.points[0].0), f64::from(face.points[0].1));
        for &(px, py) in &face.points[1..] {
            ctx.line_to(f64::from(px), f64::from(py));
        }
        ctx.close_path();

        ctx.set_fill_style_str(&format!("rgb({r}, {g}, {b})"));
        ctx.fill();

        let edge_alpha = if is_top { 0.95 } else { 0.65 };
        ctx.set_stroke_style_str(&format!("rgba(235, 200, 118, {edge_alpha:.2})"));
        ctx.set_line_width(if is_top { 2.4 } else { 1.6 });
        ctx.set_line_join("round");
        ctx.stroke();

        // Draw face numeral oriented in 3D on the face plane.
        if track.kind != DieKind::D4
            && let Some(&label) = track.labels.get(face.index)
        {
            draw_face_numeral(ctx, cam, face, track.kind, label, is_top);
        }
    }

    // For a d4, show its resting top corner value cleanly centered on the die once settled.
    if track.kind == DieKind::D4
        && settled
        && let Some((cx, cy, _)) = cam.project(pose.position_m)
    {
        ctx.save();
        ctx.set_font("800 34px Georgia, serif");
        ctx.set_text_align("center");
        ctx.set_text_baseline("middle");
        ctx.set_fill_style_str("#fff5d6");
        let _ = ctx.fill_text(&track.value.to_string(), f64::from(cx), f64::from(cy));
        ctx.restore();
    }
}

fn draw_face_numeral(
    ctx: &CanvasRenderingContext2d,
    cam: &Camera,
    face: &ProjectedFace,
    kind: DieKind,
    label: u8,
    is_top: bool,
) {
    let glyph_radius = DIE_RADIUS_M
        * match kind {
            DieKind::D6 => 0.42,
            DieKind::D8 => 0.34,
            DieKind::D10 | DieKind::Percentile => 0.30,
            DieKind::D12 => 0.32,
            DieKind::D20 => 0.28,
            DieKind::D4 => 0.25,
        };
    let Some((cx, cy, _)) = cam.project(face.center) else {
        return;
    };
    let Some((ux, uy, _)) = cam.project(add(face.center, scale(face.u_axis, glyph_radius))) else {
        return;
    };
    let Some((vx, vy, _)) = cam.project(add(face.center, scale(face.v_axis, glyph_radius))) else {
        return;
    };

    let m11 = f64::from(ux - cx) / 24.0;
    let m12 = f64::from(uy - cy) / 24.0;
    let m21 = f64::from(cx - vx) / 24.0;
    let m22 = f64::from(cy - vy) / 24.0;
    // Skip grazing faces where the projected area is near zero.
    if (m11 * m22 - m12 * m21).abs() < 0.08 {
        return;
    }

    let text = if kind == DieKind::Percentile {
        format!("{:02}", label * 10)
    } else {
        label.to_string()
    };

    ctx.save();
    let _ = ctx.set_transform(m11, m12, m21, m22, f64::from(cx), f64::from(cy));
    ctx.set_font("800 30px Georgia, serif");
    ctx.set_text_align("center");
    ctx.set_text_baseline("middle");
    ctx.set_fill_style_str(if is_top {
        "#fff7df"
    } else {
        "rgba(241, 217, 160, 0.78)"
    });
    let _ = ctx.fill_text(&text, 0.0, 0.0);
    if matches!(label, 6 | 9) && kind != DieKind::D6 && kind != DieKind::Percentile {
        ctx.set_fill_style_str(if is_top {
            "#f3d48b"
        } else {
            "rgba(241, 217, 160, 0.65)"
        });
        ctx.fill_rect(-7.0, 14.0, 14.0, 2.2);
    }
    ctx.restore();
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(v: [f32; 3], factor: f32) -> [f32; 3] {
    [v[0] * factor, v[1] * factor, v[2] * factor]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = dot(v, v).sqrt();
    if len <= f32::EPSILON {
        [0.0, 1.0, 0.0]
    } else {
        scale(v, 1.0 / len)
    }
}

fn rotate_vec(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let s = q[3];
    let t = scale(cross(u, v), 2.0);
    add(add(v, scale(t, s)), cross(u, t))
}

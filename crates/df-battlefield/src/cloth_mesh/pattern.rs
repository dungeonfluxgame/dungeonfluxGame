//! Cut each panel on a moving dress form. The solver receives the same surface
//! for its attachment seams and for the maximum excursion of unpinned vertices.
use super::*;
use df_rig::{Mat4, SkinnedMesh, Vec3};
use std::f32::consts::{PI, TAU};
mod coat;

// Axial slices relative to the neck, at 2.5% height intervals.
const BANDS: usize = 32;
const STEP: f32 = 0.025;
const COLUMNS: usize = 17;
const SIDE_STEP: f32 = 0.036;
/// Number of packed depth samples per column in the GPU dress form.
pub(super) const PACKED_ROWS: usize = BANDS / 4;
pub(super) const FORM_SIZE: usize = 3 + (COLUMNS + 1) * PACKED_ROWS;

fn column(x: f32) -> f32 {
    (x / SIDE_STEP + (COLUMNS / 2) as f32).clamp(0.0, (COLUMNS - 1) as f32)
}

/// High-resolution skin depth around sewn seams. Unlike the drape envelope,
/// these patches use the local neck and hip axes and no vertical lookahead.
#[derive(Debug, Clone, Copy, Default)]
struct Patch([[f32; 31]; 31]);

impl Patch {
    fn deposit(&mut self, x: f32, y: f32, z: f32) {
        let col = x / 0.010 + 15.0;
        let row = y / 0.010 + 15.0;
        if !(0.0..=30.0).contains(&col) || !(0.0..=30.0).contains(&row) {
            return;
        }
        for strip in &mut self.0[col as usize..=col.ceil() as usize] {
            for value in &mut strip[row as usize..=row.ceil() as usize] {
                *value = value.max(z);
            }
        }
    }

    fn sample(&self, x: f32, y: f32) -> f32 {
        let col = (x / 0.010 + 15.0).clamp(0.0, 30.0);
        let row = (y / 0.010 + 15.0).clamp(0.0, 30.0);
        let mut depth = 0.0;
        let mut weight = 0.0;
        for (i, u) in [
            (col as usize, 1.0 - col.fract()),
            (col.ceil() as usize, col.fract()),
        ] {
            for (j, v) in [
                (row as usize, 1.0 - row.fract()),
                (row.ceil() as usize, row.fract()),
            ] {
                if self.0[i][j] > 0.0 {
                    depth += self.0[i][j] * u * v;
                    weight += u * v;
                }
            }
        }
        if weight > 0.0 { depth / weight } else { 0.0 }
    }
}

// Compact neck-space patch for the swinging upper arms. One cell spans
// roughly a cape triangle. A point-sampled seam alone can clear a rounded
// sleeve at both ends and still cut straight through it along the chord.
#[derive(Debug, Clone, Copy, Default)]
struct ArmPatch([[f32; 11]; 29]);

impl ArmPatch {
    fn deposit(&mut self, x: f32, y: f32, depth: f32) {
        let col = x / 0.014 + 14.0;
        let row = 2.0 - y / 0.018;
        if !(0.0..=28.0).contains(&col) || !(0.0..=10.0).contains(&row) {
            return;
        }
        for strip in &mut self.0[col as usize..=col.ceil() as usize] {
            for z in &mut strip[row as usize..=row.ceil() as usize] {
                *z = z.max(depth);
            }
        }
    }

    fn support(&self, x: f32, y: f32) -> f32 {
        let col = x / 0.014 + 14.0;
        let row = 2.0 - y / 0.018;
        // Support the two edges sharing each corner, fading the influence
        // continuously outside their footprint. Empty cells add no lift.
        let weight = |d: f32, radius: f32| {
            let t = (radius + 1.0 - d.abs()).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let mut support = 0.0_f32;
        let first = (col - 1.7).ceil() as usize;
        let last = ((col + 1.7) as usize).min(28);
        let top = (row - 2.1).ceil() as usize;
        let bottom = ((row + 2.1) as usize).min(10);
        for i in first..=last {
            let across = weight(col - i as f32, 0.7);
            for j in top..=bottom {
                support = support.max(self.0[i][j] * across * weight(row - j as f32, 1.1));
            }
        }
        support
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct DressForm {
    rear: [[f32; BANDS]; COLUMNS],
    front: [f32; BANDS],
    // Immediate neck and shoulder measurements, before any bridging of hollows.
    shoulder: Patch,
    arms: ArmPatch,
    waist: Patch,
    chest: Patch,
    crest: Patch,
    torso: coat::Torso,
}

impl BodyRigFrame {
    /// Sample the same skinning transforms as the showcase, including hair, tunic
    /// and tails that do not have a dedicated bone. Measurements are in metres.
    pub fn fit_surface(
        &mut self,
        mesh: &SkinnedMesh,
        joints: &[[f32; 16]],
        placed: Mat4,
        arms: &[bool],
    ) {
        let h = self.height_m.max(0.1);
        let up = self.torso_up();
        let mut rear = [[0.0_f32; BANDS]; COLUMNS];
        let mut front = [0.0_f32; BANDS];
        let mut chest = Patch::default();
        let mut shoulder = Patch::default();
        let mut sleeves = ArmPatch::default();
        let mut waist = Patch::default();
        let mut crest = Patch::default();
        let mut torso = coat::Torso::default();
        for (i, &position) in mesh.positions.iter().enumerate() {
            // Sample the complete surface on the back. Thin features like a
            // skinned tail may be smaller than one grid cell during a stride.
            let point = Vec3::from_array(position);
            let mut arm = false;
            let mut skinned = Vec3::ZERO;
            for (&joint, &weight) in mesh.joints[i].iter().zip(&mesh.weights[i]) {
                let idx = joint as usize;
                arm |= weight > 0.24 && arms.get(idx).copied().unwrap_or(false);
                if weight > 0.0
                    && let Some(&matrix) = joints.get(idx)
                {
                    skinned = skinned + Mat4(matrix).transform_point(point) * weight;
                }
            }
            let world = placed.transform_point(skinned).to_array();
            let local = sub(world, self.neck);
            let hip = sub(world, self.hips);
            let neck_height = dot(local, up);
            let hip_height = dot(hip, up);
            if !arm && neck_height < 0.0 && hip_height > -0.40 * h {
                torso.deposit(self, world);
            }
            if !arm && (hip_height - 0.024 * h).abs() < 0.048 * h {
                waist.deposit(
                    dot(hip, self.hip_right) / h,
                    hip_height / h - 0.024,
                    dot(hip, self.hip_forward),
                );
            }
            let row = -neck_height / (h * STEP);
            if !(-2.55..BANDS as f32).contains(&row) {
                continue;
            }
            let x = dot(local, self.right) / h;
            let z = dot(local, self.forward);
            // Three orthogonal projections of just the upper torso. Use the
            // highest sample on each shoulder to turn the scarf over its crest.
            let y = neck_height / h;
            if arm && z < 0.0 && y > -0.15 {
                sleeves.deposit(x, y, -z);
            }
            if y >= -0.25 && x.abs() < 0.16 {
                if z < 0.0 {
                    shoulder.deposit(x, y + 0.10, -z);
                } else if !arm {
                    chest.deposit(x, y + 0.10, z);
                }
                if y > -0.045 && y < 0.060 && z.abs() < 0.105 * h {
                    crest.deposit(x, z / h, neck_height + 0.05 * h);
                }
            }
            if row < -0.75 {
                continue;
            }
            let low = row.floor() as usize;
            let high = (row.ceil() as usize).min(BANDS - 1);
            // Deposit into all four neighbouring cells so interpolating
            // between rows cannot miss the tip of a narrow protrusion.
            let c = column(x);
            if z < 0.0 {
                for strip in &mut rear[c.floor() as usize..=c.ceil() as usize] {
                    for sample in &mut strip[low..=high] {
                        *sample = sample.max(-z);
                    }
                }
            }
            if !arm && x.abs() < if row >= 8.0 { 0.121 } else { 0.068 } {
                let torso_limit = 0.155 + (row * STEP - 0.31).max(0.0) * 0.56;
                for sample in &mut front[low..=high] {
                    *sample = sample.max(z.min(h * torso_limit));
                }
            }
        }
        // Bound the lateral slope, extending the support from a moving
        // contact patch to the width of the adjacent hanging triangles.
        // A heel can kick far behind the body. Allow steeper folds below
        // the hips so it supports a local pocket rather than the whole cape.
        // The four cells bracketing each measured point stay untouched.
        let fall: [f32; BANDS] =
            std::array::from_fn(|i| h * SIDE_STEP * (0.72 + 0.43 * lower_panel(i)));
        for c in 1..COLUMNS {
            let (left, right) = rear.split_at_mut(c);
            for ((to, from), slope) in right[0].iter_mut().zip(left[c - 1]).zip(fall) {
                *to = to.max(from - slope);
            }
        }
        for c in (1..COLUMNS).rev() {
            let (left, right) = rear.split_at_mut(c);
            for ((to, from), slope) in left[c - 1].iter_mut().zip(right[0]).zip(fall) {
                *to = to.max(from - slope);
            }
        }
        self.form = DressForm {
            rear: rear.map(|strip| envelope(strip, h * STEP, true)),
            front: envelope(front, h * STEP, false),
            chest,
            crest,
            shoulder,
            arms: sleeves,
            waist,
            torso,
        };
    }

    /// Contacts engage immediately. Decay their release over several frames
    /// so the cloth falls back under gravity as the contact point moves away.
    pub fn release_contacts(&mut self, previous: &Self, dt: f32) {
        let decay = 1.0 - (-dt * 12.0).exp();
        self.form.torso.release(&previous.form.torso, decay);
        // Contact engages immediately. Briefly bridge the departing arm
        // across cell boundaries while the sewn corner follows the shoulder.
        let retain = (-dt * 36.0).exp();
        for (now, before) in self
            .form
            .arms
            .0
            .iter_mut()
            .flatten()
            .zip(previous.form.arms.0.iter().flatten())
        {
            *now += (*before - *now).max(0.0) * retain;
        }
        // Exponential decay alone can snap a large heel displacement back
        // by several centimetres in one frame. Bound only the retreat speed,
        // never the advancing contact. The shoulder follows its original rate.
        let release = 1.0 - (-dt * 8.0).exp();
        let retreat = self.height_m * 0.73 * dt;
        for (strip, prior) in self.form.rear.iter_mut().zip(&previous.form.rear) {
            for (i, (now, before)) in strip.iter_mut().zip(prior).enumerate() {
                let distance = (*before - *now).max(0.0);
                let upper = distance * decay;
                let lower = (distance * release).min(retreat);
                *now = now.max(*before - lerp(upper, lower, lower_panel(i)));
            }
        }
    }

    /// Append the dynamic depth field after the pin targets. The solver
    /// samples this at displaced positions instead of just the rest cut.
    pub(super) fn append_surface(&self, values: &mut Vec<[f32; 4]>) {
        let [x, y, z] = self.neck;
        values.push([x, y, z, STEP * self.height_m]);
        values.push([
            SIDE_STEP * self.height_m,
            COLUMNS as f32,
            BANDS as f32,
            PACKED_ROWS as f32,
        ]);
        for strip in self.form.rear.iter().chain([&self.form.front]) {
            values.extend_from_slice(strip.as_chunks::<4>().0);
        }
        // See torso_right in cloth_sim.wgsl. Keep the existing grid offsets stable.
        let [x, y, z] = self.right;
        values.push([x, y, z, 0.]);
    }
}

// Blend the upper-body fit into the freer drape below the hips.
fn lower_panel(row: usize) -> f32 {
    let t = ((row as f32 * STEP - 0.30) / 0.16).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// A cloth panel bridges small hollows. Bound the slope in both directions
// before interpolating so that even thin moving protrusions lift several rows.
fn envelope(mut rows: [f32; BANDS], step: f32, rear: bool) -> [f32; BANDS] {
    let loose = |i| if rear { lower_panel(i) } else { 0.0 };
    for i in 1..BANDS {
        rows[i] = rows[i].max(rows[i - 1] - step * (0.20 + 0.26 * loose(i)));
    }
    for i in (1..BANDS).rev() {
        // Keep contact from a swinging arm local to its height. In particular,
        // do not extend the elbow all the way up to a pinned shoulder seam.
        let slope = if i <= 6 { 1.95 } else { 0.75 + 0.28 * loose(i) };
        rows[i - 1] = rows[i - 1].max(rows[i] - step * slope);
    }
    std::array::from_fn(|i| {
        let mean = (rows[i.saturating_sub(1)] + rows[(i + 1).min(BANDS - 1)]) * 0.5;
        rows[i].max(mean)
    })
}

impl DressForm {
    fn depth(&self, rig: &BodyRigFrame, p: [f32; 3], rear: bool) -> f32 {
        let t = (dot(sub(rig.neck, p), rig.torso_up()) / (rig.height_m * STEP))
            .clamp(0.0, (BANDS - 1) as f32);
        let i = t as usize;
        let sample = |rows: &[f32; BANDS]| lerp(rows[i], rows[(i + 1).min(BANDS - 1)], t.fract());
        if !rear {
            return sample(&self.front);
        }
        let x = column(dot(sub(p, rig.neck), rig.right) / rig.height_m);
        let c = x as usize;
        lerp(
            sample(&self.rear[c]),
            sample(&self.rear[(c + 1).min(COLUMNS - 1)]),
            x.fract(),
        )
    }
}

/// Local pattern coordinates in fractions of standing height. Reach is the
/// allowable motion in metres per metre of height (negative for the outer scarf).
#[derive(Debug, Clone, Copy)]
pub(super) struct Guide {
    anchor: PinAnchor,
    off: [f32; 3],
    reach: f32,
    shell: f32,
    gap: f32,
    fold: f32,
    // Signed depth and weight of the fitted neck loop at this point.
    collar: [f32; 2],
    tailored: bool,
    sash: bool,
    ridge: u8,
    yoke: f32,
}

impl Guide {
    /// Bits 1-2 encode which side of the body this vertex covers. Bit 3
    /// selects circumferential support for the fitted coat and its skirt.
    /// Bits 4-7 carry the cape ridge profile for compressible fold support.
    pub(super) fn face_bits(self) -> u32 {
        let face = if self.collar[1] > 0.0 {
            // The open wrap follows the shoulders and ends under the hair.
            // Only the separate rear tail belongs above the back layers.
            0
        } else if self.shell <= -0.42 {
            2
        } else if self.shell >= 0.42 {
            4
        } else {
            0
        };
        face | (u32::from(self.tailored) << 3) | (u32::from(self.ridge) << 4)
    }

    fn neck(x: f32, y: f32, z: f32, reach: f32) -> Self {
        Self {
            anchor: PinAnchor::Neck,
            off: [x, y, z],
            reach,
            shell: 0.0,
            gap: 0.0,
            fold: 0.0,
            collar: [0.0; 2],
            tailored: false,
            sash: false,
            ridge: 0,
            yoke: 0.0,
        }
    }
    fn pleat(mut self, amount: f32) -> Self {
        self.fold = amount;
        self
    }
    fn collar(mut self, depth: f32, weight: f32) -> Self {
        self.collar = [depth, weight];
        self
    }
    fn belt(mut self) -> Self {
        self.anchor = PinAnchor::Hips;
        self
    }
    fn sash(mut self) -> Self {
        self.sash = true;
        self.belt().layer(1.0, 0.0)
    }

    fn layer(mut self, shell: f32, gap: f32) -> Self {
        self.shell = shell;
        self.gap = gap;
        self
    }
    pub(super) fn target(self, rig: &BodyRigFrame, clearance: f32, gap: f32) -> [f32; 4] {
        if self.tailored {
            return coat::target(self, rig, clearance);
        }
        let h = rig.height_m;
        let mut o = scale3(self.off, h);
        let [arc, row] = self.collar;
        let [x, y, z] = self.off;
        let hip = matches!(self.anchor, PinAnchor::Hips);
        let seam = clearance * 0.25;
        if row > 0.0 {
            // Project each fold onto the front, back or top surface in its
            // own section. The transition overlaps both projections to turn
            // the fabric smoothly around each shoulder.
            let section = &rig.form.chest;
            let depth = section.sample(x, y + 0.10);
            let crest = rig.form.crest.sample(x, z);
            let edge = seam + self.fold * h + 0.002 * (1.0 - arc.abs());
            let blend = ((arc - 0.36) / 0.35).clamp(0.0, 1.0);
            if crest > 0.0 {
                o[1] = lerp(crest - 0.05 * h + edge, o[1], blend);
            }
            if arc < 0.0 {
                // Follow the shoulder back to the hairline. A measured crest
                // farther back can include long hair piled above the shoulder.
                let shoulder = rig.form.crest.sample(x, -0.009);
                if shoulder > 0.0 {
                    let turn = shoulder - 0.05 * h + edge - 0.009 * h * arc * arc;
                    o[1] = o[1].min(turn);
                }
            }
            if depth > 0.0 {
                o[2] = lerp(o[2], arc.signum() * (depth + edge), blend);
            }
            // A chord between the top and side contacts cuts through a
            // rounded shoulder. Re-project outward along the local arc
            // until it clears the nearer of the two measured silhouettes.
            if blend > 0.0 && blend < 1.0 {
                for _ in 0..4 {
                    let top = rig.form.crest.sample(x, o[2] / h) - 0.05 * h + edge;
                    let side = section.sample(x, o[1] / h + 0.10) + edge;
                    let up = (top - o[1]) / (1.0 - blend);
                    let out = (side - o[2].abs()) / blend;
                    let step = up.min(out) * 0.70;
                    if step < 0.0002 {
                        break;
                    }
                    o[1] += step * (1.0 - blend);
                    o[2] += step * blend * arc.signum();
                }
            }
            let [x, y, z] = body_offset(rig.neck, rig, o);
            return [x, y, z, 0.0];
        }
        let mut p = if hip {
            hip_offset(rig.hips, rig, o)
        } else {
            body_offset(rig.neck, rig, o)
        };
        if self.sash {
            // A forward bend can move the neck a whole torso length ahead
            // of the hips. Never extrude a belt ribbon from the chest plane.
            // Continue the knot's measured support into the hanging tails.
            let waist = rig.form.waist.sample(x, y.max(0.0) - 0.024);
            let support = if waist > 0.032 * h {
                waist.min(0.156 * h)
            } else {
                rig.form.depth(rig, p, false).clamp(o[2], 0.156 * h)
            };
            let free = (-y / 0.115).clamp(0.0, 1.0);
            o[2] = lerp(support, o[2].max(support), free) + clearance + self.fold * h;
            let [x, y, z] = hip_offset(rig.hips, rig, o);
            return [x, y, z, self.reach * h];
        }
        if hip && self.reach == 0.0 && self.shell > 0.0 {
            let depth = rig.form.waist.sample(x, y - 0.024);
            if depth > 0.032 * h {
                o[2] = depth + clearance + self.fold * h;
                let [x, y, z] = hip_offset(rig.hips, rig, o);
                return [x, y, z, 0.0];
            }
        }
        if self.shell != 0.0 {
            let sign = self.shell.signum();
            let depth = dot(sub(p, rig.neck), rig.forward) * sign;
            let support = rig.form.depth(rig, p, sign < 0.0);
            let mut target_depth = depth.max(support) + clearance + self.gap * gap + self.fold * h;
            if !hip && y > -0.245 {
                let section = if sign > 0.0 {
                    &rig.form.chest
                } else {
                    &rig.form.shoulder
                };
                let local = section.sample(x, y + 0.10);
                if local > 0.018 * h {
                    let t = ((-y - 0.05) / 0.19).clamp(0.0, 1.0);
                    let loose = t * t * (3.0 - 2.0 * t);
                    let bridge = 0.002 + 0.003 * (self.reach.abs() * 400.0).min(1.0);
                    target_depth = lerp(
                        local + seam + bridge + self.fold * h * 0.14,
                        target_depth,
                        loose,
                    );
                }
            }
            if self.yoke > 0.0 {
                let sleeve = rig.form.arms.support(x, y);
                let margin = seam + 0.003 * h;
                target_depth += (sleeve + margin - target_depth).max(0.0) * self.yoke;
            }
            p = add(p, scale3(rig.forward, sign * (target_depth - depth)));
        }
        [p[0], p[1], p[2], self.reach * h]
    }
}

// Uniform quad grid. 'wrap' closes the collar and knot without an open seam.
fn panel(
    out: &mut MeshAssembler,
    rig: &BodyRigFrame,
    id: u32,
    cols: usize,
    rows: usize,
    wrap: bool,
    pattern: impl Fn(f32, f32) -> Guide,
) {
    let mut grid = Vec::with_capacity(cols * rows);
    let spans = if wrap { cols } else { cols - 1 };
    for r in 0..rows {
        let v = r as f32 / (rows - 1) as f32;
        for c in 0..cols {
            let u = c as f32 / spans as f32;
            let guide = pattern(u, v);
            let [x, y, z, _] = guide.target(rig, DEFAULT_CLEARANCE, DEFAULT_GAP);
            let pin =
                (guide.reach == 0.0).then_some((guide.anchor, scale3(guide.off, rig.height_m)));
            out.guides.push(guide);
            let uv = if wrap {
                [0.12 + 0.76 * u, 0.6 * v]
            } else {
                [u, v]
            };
            grid.push(out.add_vertex([x, y, z], uv, id, pin, (1.0 - v * 3.0).max(0.0)));
        }
    }
    for r in 0..rows - 1 {
        for c in 0..spans {
            let a = r * cols + c;
            let b = r * cols + (c + 1) % cols;
            out.add_quad(
                grid[a],
                grid[b],
                grid[a + cols],
                grid[b + cols],
                (r + c) % 2 == 1,
            );
        }
    }
}

pub(super) fn build_cape(out: &mut MeshAssembler, rig: &BodyRigFrame, spec: GarmentSpec, id: u32) {
    let wide = spec.width_scale.clamp(0.7, 1.4);
    let len = 0.68 * spec.length_scale.clamp(0.5, 1.5);
    let shoulder = (length(sub(rig.left_upper_arm, rig.right_upper_arm)) / rig.height_m * 0.51)
        .clamp(0.082, 0.155);
    out.cape_range = [out.positions.len() as u32, 25 * 25];
    panel(out, rig, id, 25, 25, false, |u, v| {
        let s = 1.0 - 2.0 * u;
        let rise = (v * 7.0).min(1.0);
        let (spread, drop, bias) = match spec.cut {
            // The short wool travelling cloak hangs across one hip.
            Cut::Ranger => (0.192, 0.72 + 0.15 * s - 0.11 * s * s, 0.034 * v),
            // Five scallops along a broad ceremonial train.
            Cut::Oracle => (
                0.285,
                1.03 - 0.15 * s * s - 0.045 * (u * TAU * 5.0).cos(),
                0.0,
            ),
            _ => (0.225, 1.0, 0.0),
        };
        let w = lerp(shoulder, spread * wide, v.powf(0.72));
        let flute = (u * TAU * 4.0 + v * 1.3 + 0.5 * (u * TAU * 1.5).sin()).cos();
        let pleat = (1.0 + flute) * (0.0065 + 0.008 * v) * (0.35 + 0.65 * rise);
        let arch = s * s * (0.066 - 0.025 * rise + 0.013 * v);
        let z = -0.089 - 0.018 * rise - 0.024 * v + arch;
        let y = (0.008 - 0.039 * s * s - 0.005 * flute) * (1.0 - v)
            - v * ((len * drop).min(0.79) - 0.032 * s * s);
        let reach = 0.122 * v.powf(1.21);
        // The corners are sewn over the shoulder plates. Fit the entire
        // pinned edge to the skin just like the unpinned rows below it.
        let mut guide = Guide::neck(s * w + bias, y + 0.024 * s * s * (1.0 - rise), z, reach)
            .layer(-1.0, 0.0)
            .pleat(pleat);
        let corner = ((s.abs() - 0.34) / 0.24).clamp(0.0, 1.0);
        let seam = ((0.21 - v) / 0.085).clamp(0.0, 1.0);
        // A scalloped or asymmetric cut can still cross the upper arm a few
        // rows below the sewn edge. Taper by actual depth below the neck too,
        // finishing within the measured patch and clear of the loose panel.
        let depth = ((guide.off[1] + 0.142) / 0.066).clamp(0.0, 1.0);
        let sleeve = depth * depth * (3.0 - 2.0 * depth);
        guide.yoke = corner * seam.max(sleeve);

        // Extra width in the cut gathers into three soft flutes below the
        // yoke. Ease them open again near the trailing edge. These are rest
        // positions for the solver, so the folds can shear in a crosswind.
        let ease = |t: f32| {
            let a = t.clamp(0.0, 1.0);
            a * a * (3.0 - 2.0 * a)
        };
        let gather = ease((v - 0.27) / 0.23)
            * ease((-guide.off[1] - 0.142) / 0.065)
            * (1.0 - 0.57 * ease((v - 0.77) / 0.23));
        let phase = (u - 0.5) * TAU * 3.20 + 1.25 * (v - 0.55) + 0.42 * (u * TAU + 1.6 * v).sin();
        let ridge = 0.5 + 0.5 * phase.cos();
        let fullness = (0.028 + 0.010 * v) * wide.min(1.0);
        guide.fold = lerp(pleat, 0.003 + ridge * fullness, gather);
        guide.ridge = (15.0 * gather * ridge * wide.min(1.0)).round() as u8;
        guide
    });
}

pub(super) fn build_scarf(out: &mut MeshAssembler, rig: &BodyRigFrame, spec: GarmentSpec, id: u32) {
    let wide = spec.width_scale.clamp(0.7, 1.4);
    let len = spec.length_scale.clamp(0.5, 1.5);
    // Cut an open shawl: retain the original width and sampling across
    // the chest, then narrow each end into a short folded shoulder tab.
    let wrap = |u: f32, v: f32| {
        let column = u * 31.0;
        let tuck = ((8.0 - column) / 8.0).max((column - 24.0) / 7.0).max(0.0);
        let a = (column - 8.0).clamp(0.0, 16.0) * TAU / 32.0;
        let (sin, cos) = a.sin_cos();
        let fold = 0.0014 * (1.0 + (v * PI * 3.2 + cos * 1.2).sin());
        let radius = lerp(0.067 + 0.018 * v * wide, 0.072 + 0.008 * v * wide, tuck);
        let side = cos * cos;
        let drop = -0.010 - 0.032 * v * wide - 0.004 * cos;
        let y = lerp(drop, 0.034 - 0.018 * v, side) - 0.012 * tuck * tuck;
        let z = -0.009 + sin.max(0.0) * 0.065 - 0.032 * tuck;
        Guide::neck(cos * radius, y, z, 0.0)
            .collar(sin.max(0.0) - tuck, v + 0.01)
            .pleat(fold)
    };
    panel(out, rig, id, 32, 7, false, wrap);
    // The front tail shares the bottom arc. The back tail sits on its
    // own curved seam at the yoke, below the hair, without a bridge in air.
    for rear in [true, false] {
        let sign = if rear { -1.0 } else { 1.0 };
        let length = if rear { 0.50 } else { 0.29 } * len;
        panel(out, rig, id, 7, 21, false, |u, v| {
            let k = u - 0.5;
            let seam = if rear {
                Guide::neck(
                    -0.023 + k * 0.059 * wide,
                    -0.026 - 0.020 * k * k,
                    -0.087,
                    0.0,
                )
                .layer(-1.0, 0.0)
            } else {
                wrap((16.0 - k * 6.0) / 31.0, 1.0)
            };
            if v == 0.0 {
                return seam;
            }
            let blend = (v * 7.0).min(1.0);
            let x = lerp(seam.off[0], -0.036 + k * 0.061 * wide, blend);
            let pleat = 0.004 * (1.0 + (u * TAU * 1.5 + v * 2.0).cos());
            let z = if rear {
                0.113 + 0.031 * v
            } else {
                0.079 + 0.003 * v
            };
            let y = lerp(seam.off[1], -0.038, blend) - length * v;
            let reach = sign * (v - 0.1).max(0.0) * if rear { 0.101 } else { 0.050 };
            Guide::neck(x, y, sign * lerp(seam.off[2].abs(), z, blend), reach)
                .layer(sign, if rear { blend } else { 0.0 })
                .pleat(pleat * blend)
        });
    }
}

pub(super) fn build_sash(out: &mut MeshAssembler, rig: &BodyRigFrame, spec: GarmentSpec, id: u32) {
    let wide = spec.width_scale.clamp(0.7, 1.4);
    let len = spec.length_scale.clamp(0.5, 1.5);
    // A gathered belt knot and two differently cut tails. The tails share
    // the knot's footprint and sit inside the arc of a swinging forearm.
    panel(out, rig, id, 14, 5, true, |u, v| {
        let (s, c) = (TAU * u).sin_cos();
        let r = 0.012 + 0.007 * (PI * v).sin();
        // Fit the center first and add the knot's thickness outside the skin;
        // projecting its near and far surfaces separately flattens the knot.
        Guide::neck(-0.020 + r * c, 0.029 - 0.038 * v, 0.076, 0.0)
            .sash()
            .pleat(0.010 + r * 0.52 * s)
    });
    for s in [-1.0_f32, 1.0] {
        panel(out, rig, id, 5, 18, false, |u, v| {
            let k = u - 0.5;
            let w = 0.019 + 0.024 * wide * (v * 5.0).min(1.0);
            let x = -0.020 + s * (0.009 + 0.023 * v.sqrt()) + k * w;
            let y = 0.005 - v * len * (0.298 - 0.041 * s + 0.021 * k * s);
            let z = 0.079 + 0.014 * (v * 6.0).min(1.0) - s * 0.004 + 0.003 * (u * TAU + v).cos();
            Guide::neck(x, y, z, (v - 0.06).max(0.0) * 0.063)
                .sash()
                .pleat(0.004 * (1.0 + (u * TAU + v * 4.0).cos()))
        });
    }
}

pub(super) fn build_mantle(
    out: &mut MeshAssembler,
    rig: &BodyRigFrame,
    spec: GarmentSpec,
    id: u32,
) {
    // Open shoulder mantle: an asymmetric back yoke with both sides cut
    // away for arm swing. There is no triangle crossing either armhole.
    let span = length(sub(rig.left_upper_arm, rig.right_upper_arm)) / rig.height_m;
    let shoulder = (0.49 * span).clamp(0.078, 0.138);
    let wide = spec.width_scale.clamp(0.7, 1.4);
    let len = spec.length_scale.clamp(0.5, 1.5);
    panel(out, rig, id, 19, 13, false, |u, v| {
        let s = 1.0 - 2.0 * u;
        let w = lerp(shoulder, 0.132 * wide, v);
        let x = w * s + 0.015 * v;
        let crease = (u * TAU * 3.0 + v * 1.6).cos();
        let top = 0.016 - 0.022 * s * s;
        let hem = -len * (0.242 + 0.046 * s - 0.041 * s * s + 0.006 * crease);
        let y = lerp(top, hem, v);
        let z = -0.075 - 0.031 * v + 0.024 * s * s;
        Guide::neck(x, y, z, 0.044 * v.powf(1.2))
            .layer(-1.0, 0.0)
            .pleat((0.002 + 0.009 * v) * (1.0 + crease))
    });
}

pub(super) fn build_tabard(
    out: &mut MeshAssembler,
    rig: &BodyRigFrame,
    spec: GarmentSpec,
    id: u32,
) {
    if spec.cut != Cut::Classic {
        coat::build(out, rig, spec, id);
        return;
    }
    for sign in [1.0_f32, -1.0] {
        panel(out, rig, id, 9, 14, false, |u, v| {
            let x = (u - 0.5) * (0.14 + 0.04 * v) * spec.width_scale;
            let z = sign * (0.08 + 0.022 * v + 0.004 * (TAU * 2.0 * u).cos());
            Guide::neck(x, 0.028 - 0.34 * spec.length_scale * v, z, 0.055 * v)
                .belt()
                .layer(sign, 0.0)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_follow_the_torso_and_pelvis_onto_the_back_or_side() {
        let rig = BodyRigFrame::standing_default([0.; 3], 0., 1.7);
        let mut wardrobe = GarmentSpec::default_wardrobe();
        for item in &mut wardrobe {
            item.enabled = true;
        }
        let mesh = ClothSimMesh::build(&wardrobe, &rig).unwrap();
        let upright = mesh.evaluate_pin_targets(&rig, 0.01, 0.015);
        for axis in [Vec3::new(1., 0., 0.), Vec3::new(0., 0., 1.)] {
            let turn = df_rig::Quat::from_axis_angle(axis, -PI * 0.5);
            let rotate = |p| turn.rotate(Vec3::from_array(p)).to_array();
            let mut down = rig;
            down.neck = rotate(rig.neck);
            down.hips = rotate(rig.hips);
            down.left_upper_arm = rotate(rig.left_upper_arm);
            down.right_upper_arm = rotate(rig.right_upper_arm);
            down.left_upper_leg = rotate(rig.left_upper_leg);
            down.right_upper_leg = rotate(rig.right_upper_leg);
            down.follow_fall();
            let fallen = mesh.simulation_targets(&down, 0.01, 0.015);
            for (&[x, y, z, _], &[a, b, c, _]) in upright.iter().zip(&fallen) {
                let expected = rotate([x, y, z]);
                assert!(
                    length(sub(expected, [a, b, c])) < 1e-4,
                    "{expected:?} versus {:?}",
                    [a, b, c]
                );
            }
            assert_eq!(fallen.last().unwrap()[..3], down.right);
        }
    }

    #[test]
    fn scarf_tails_stay_sewn_to_the_moving_wrap_and_yoke() {
        let rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        let garment = GarmentSpec::default_wardrobe()[1];
        let mesh = ClothSimMesh::build(&[garment], &rig).expect("scarf");
        assert_eq!(mesh.cape_range, [0, 0]);
        for angle in [-1.2, 0.0, 2.9] {
            let mut posed = BodyRigFrame::standing_default([0.5, -0.1, 0.35], angle, 1.7);
            posed.form.rear.fill([0.27; BANDS]);
            posed.form.front.fill(0.19);
            let points = mesh.evaluate_pin_targets(&posed, 0.026, 0.034);
            for c in 0..7 {
                let front = 32 * 7 + 7 * 21 + c;
                let rear = 32 * 7 + c;
                assert_eq!(points[front][3], 0.0);
                assert_eq!(points[rear][3], 0.0);
                for (a, b) in points[front][..3].iter().zip(&points[32 * 6 + 19 - c][..3]) {
                    assert!((a - b).abs() < 1e-5);
                }
                let [x, y, z, _] = points[rear];
                assert!(y < posed.neck[1]);
                assert!(dot(sub([x, y, z], posed.neck), posed.forward) < -0.27);
            }
        }
    }

    #[test]
    fn scarf_uses_neck_measurements_instead_of_distant_hand_contacts() {
        let mut rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        rig.form.chest.0.fill([0.13; 31]);
        rig.form.shoulder.0.fill([0.16; 31]);
        rig.form.crest.0.fill([0.065 + rig.height_m * 0.05; 31]);
        let mesh = ClothSimMesh::build(&[GarmentSpec::default_wardrobe()[1]], &rig).expect("scarf");
        let a = mesh.evaluate_pin_targets(&rig, DEFAULT_CLEARANCE, DEFAULT_GAP);
        rig.form.rear.fill([0.4; BANDS]);
        rig.form.front.fill(0.45);
        let b = mesh.evaluate_pin_targets(&rig, DEFAULT_CLEARANCE, DEFAULT_GAP);
        assert_eq!(a[..32 * 7], b[..32 * 7]);
        for row in 0..7 {
            let i = row * 32;
            assert!(b[i + 8][1] > rig.neck[1] + 0.065);
            assert!(b[i + 24][1] > rig.neck[1] + 0.065);
            assert!(b[i + 16][2] > rig.neck[2] + 0.13);
            assert!(b[i][1] < b[i + 8][1] && b[i + 31][1] < b[i + 24][1]);
            assert!(
                b[i..i + 32]
                    .iter()
                    .all(|p| p[2] > rig.neck[2] - 0.05 * rig.height_m)
            );
        }
    }

    #[test]
    fn open_mantle_and_cape_seams_clear_shoulders_and_sash_clears_belt() {
        let mut rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        rig.form.rear.fill([0.24; BANDS]);
        rig.form.front.fill(0.26);
        for mut item in GarmentSpec::default_wardrobe() {
            let rear = match item.kind {
                GarmentKind::Cape | GarmentKind::Mantle => true,
                GarmentKind::Sash => false,
                _ => continue,
            };
            item.enabled = true;
            let mesh = ClothSimMesh::build(&[item], &rig).expect("garment");
            let pins = mesh.evaluate_pin_targets(&rig, DEFAULT_CLEARANCE, DEFAULT_GAP);
            for p in pins {
                if rear {
                    assert!(p[2] <= -0.24 - DEFAULT_CLEARANCE + 1e-5);
                } else {
                    assert!(p[2] >= 0.26 + DEFAULT_CLEARANCE - 1e-5);
                }
            }
        }
    }

    #[test]
    fn sash_stays_at_pelvis_when_chest_passes_over_hands() {
        for h in [0.93, 1.72, 2.86] {
            let mut rig = BodyRigFrame::standing_default([0.; 3], 0.0, h);
            let mut sash = GarmentSpec::default_wardrobe()[4];
            sash.enabled = true;
            let mesh = ClothSimMesh::build(&[sash], &rig).unwrap();
            rig.neck = add(rig.hips, [0.0, 0.14 * h, 0.28 * h]);
            rig.right = [0., 0., -1.];
            rig.forward = [1., 0., 0.];
            rig.form.front.fill(0.36 * h);
            for [x, _, z, _] in mesh.evaluate_pin_targets(&rig, 0.006 * h, 0.01 * h) {
                assert!(x.abs() < 0.09 * h);
                assert!((0.07 * h..0.19 * h).contains(&z));
            }
        }
    }

    #[test]
    fn sewn_pins_follow_local_skin_even_when_limbs_displace_the_drape() {
        let mut rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        rig.form.rear.fill([0.4; BANDS]);
        rig.form.front.fill(0.45);
        rig.form.shoulder.deposit(0.09, 0.10, 0.12);
        rig.form.waist.deposit(0.02, 0.0, 0.14);
        let back = Guide::neck(0.09, 0.0, -0.04, 0.0).layer(-1.0, 0.0);
        let belt = Guide::neck(0.02, 0.024, 0.06, 0.0).belt().layer(1.0, 0.0);
        for clearance in [0.006, 0.012, 0.03] {
            assert!(
                (back.target(&rig, clearance, DEFAULT_GAP)[2] + 0.122 + 0.25 * clearance).abs()
                    < 1e-5
            );
            assert!((belt.target(&rig, clearance, DEFAULT_GAP)[2] - 0.14 - clearance).abs() < 1e-5);
        }
    }

    #[test]
    fn skinned_tail_and_live_distances_move_the_drape() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/battle/models/maren/maren-rigged.glb"
        );
        let model = df_rig::RiggedModel::from_glb(&std::fs::read(path).expect("Maren GLB"))
            .expect("Maren mesh");
        let mut rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        let mut joints = vec![Mat4::IDENTITY.0; model.skin.joints.len()];
        rig.fit_surface(
            &model.mesh,
            &joints,
            Mat4::IDENTITY,
            &vec![false; joints.len()],
        );
        let row = rig.form.rear[COLUMNS / 2][18];
        assert!(row > 0.05);
        for joint in &mut joints {
            joint[14] -= 0.18;
        }
        rig.fit_surface(
            &model.mesh,
            &joints,
            Mat4::IDENTITY,
            &vec![false; joints.len()],
        );
        assert!((rig.form.rear[COLUMNS / 2][18] - row - 0.18).abs() < 0.001);
        let mesh = ClothSimMesh::build(&GarmentSpec::default_wardrobe(), &rig).expect("wardrobe");
        let a = mesh.evaluate_pin_targets(&rig, 0.01, 0.015);
        let b = mesh.evaluate_pin_targets(&rig, 0.03, 0.045);
        let cape = 25 * 12 + 12;
        assert!((a[cape][2] - b[cape][2] - 0.02).abs() < 1e-5);
        let scarf = a.iter().position(|g| g[3] < 0.0).expect("outer scarf") + 7 * 8;
        assert!((a[scarf][2] - b[scarf][2] - 0.05).abs() < 1e-5);
    }

    #[test]
    fn gpu_contacts_follow_mesh_order_with_optional_layers() {
        let rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        let mut wardrobe = GarmentSpec::default_wardrobe();
        wardrobe.reverse();
        for all in [false, true] {
            for item in &mut wardrobe {
                item.enabled |= all;
            }
            let mesh = ClothSimMesh::build(&wardrobe, &rig).expect("wardrobe");
            let packed = mesh.simulation_targets(&rig, DEFAULT_CLEARANCE, DEFAULT_GAP);
            let n = mesh.vertex_count as usize;
            assert_eq!(packed.len(), n + CONTACT_WORDS);
            let mut cursor = 0;
            for item in wardrobe {
                let span = packed[n + item.kind.contact_slot()];
                if item.enabled {
                    assert_eq!(span[0], cursor as f32);
                    assert!(span[1] > span[0]);
                    cursor = span[1] as usize;
                } else {
                    assert_eq!(span, [0.0; 4]);
                }
            }
            assert_eq!(cursor, n);
            assert_eq!(packed[n + 6][1..], [17.0, 32.0, 8.0]);
        }
    }

    #[test]
    fn narrow_rear_contacts_release_gradually_without_pulling_front() {
        let mut previous = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        let mut next = previous;
        previous.form.rear[5][14] = 0.29;
        next.form.rear[7][12] = 0.33;
        next.release_contacts(&previous, 1.0 / 60.0);
        assert!((0.20..0.29).contains(&next.form.rear[5][14]));
        assert_eq!(next.form.rear[7][12], 0.33);
        assert_eq!(next.form.front, [0.0; BANDS]);
        let mut packed = Vec::new();
        next.append_surface(&mut packed);
        assert_eq!(packed.len(), FORM_SIZE);
        assert_eq!(packed[2 + 5 * PACKED_ROWS + 3][2], next.form.rear[5][14]);
    }

    #[test]
    fn heel_support_stays_local_and_releases_without_losing_clearance() {
        let h = 1.7;
        let mut rows = [0.0; BANDS];
        rows[23] = 0.40;
        let rear = envelope(rows, h * STEP, true);
        let broad = envelope(rows, h * STEP, false);
        assert_eq!(rear[23], rows[23]);
        assert!(rear[18] < broad[18] && rear[28] < broad[28]);
        let mut previous = BodyRigFrame::standing_default([0.0; 3], 0.0, h);
        let mut now = previous;
        previous.form.rear[4] = rear;
        now.form.rear[4][22] = 0.48;
        now.release_contacts(&previous, 1.0 / 60.0);
        assert_eq!(now.form.rear[4][22], 0.48);
        let dropped = rows[23] - now.form.rear[4][23];
        assert!(dropped > 0.0 && dropped < h * 0.74 / 60.0);
    }

    #[test]
    fn disabled_panels_allocate_no_mesh() {
        let rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        assert!(ClothSimMesh::build(&[], &rig).is_none());
        let mut wardrobe = GarmentSpec::default_wardrobe();
        for spec in &mut wardrobe {
            spec.enabled = false;
        }
        assert!(ClothSimMesh::build(&wardrobe, &rig).is_none());
    }
}

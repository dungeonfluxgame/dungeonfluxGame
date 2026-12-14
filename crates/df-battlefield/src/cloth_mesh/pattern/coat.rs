//! Continuous open-front torso with two armholes. Fitted rows follow cross
//! sections of the posed skin. The skirt below the belt can move independently.
use super::*;

const WAIST: usize = 14;
const SIDES: usize = 32;
const ARMHOLE: usize = 7;
const HEM: usize = WAIST + 16;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Torso([[f32; SIDES]; HEM + 1]);

// A diamond parametrisation keeps the skin sampling loop free of trig.
fn sector(x: f32, z: f32) -> f32 {
    let arc = (1.0 - z / (x.abs() + z.abs()).max(1e-7)) * 8.0;
    if x < 0.0 { SIDES as f32 - arc } else { arc }
}

impl Torso {
    pub(super) fn deposit(&mut self, rig: &BodyRigFrame, p: [f32; 3]) {
        let up = rig.torso_up();
        let t = (dot(sub(rig.neck, p), up)
            / dot(sub(rig.neck, rig.hips), up).max(0.10 * rig.height_m))
        .min(1.0);
        let off = sub(p, lerp3(rig.neck, rig.hips, t));
        let x = dot(off, rig.right);
        let z = dot(off, rig.forward);
        let r = (x * x + z * z).sqrt();
        // Long hair and tails outside the bodice belong to the cape envelope.
        // A wide stance can carry the trouser surface past that envelope.
        // Retain those samples only when they follow a posed thigh.
        let drop = (-dot(off, up) / rig.height_m).max(0.0);
        if r > (0.158 + 0.62 * drop).min(0.27) * rig.height_m {
            let near_thigh = |hip, knee| {
                let bone = sub(knee, hip);
                let delta = sub(p, hip);
                let t = (dot(delta, bone) / dot(bone, bone).max(1e-8)).clamp(0., 1.);
                let distance = sub(delta, scale3(bone, t));
                dot(distance, distance) <= (0.096 * rig.height_m).powi(2)
            };
            if drop <= 0.0
                || !(near_thigh(rig.left_upper_leg, rig.left_lower_leg)
                    || near_thigh(rig.right_upper_leg, rig.right_lower_leg))
            {
                return;
            }
        }
        let c = sector(x, z);
        let y = (t * WAIST as f32 + drop / STEP).min(HEM as f32);
        for row in &mut self.0[y as usize..=y.ceil() as usize] {
            for idx in [c as usize, c.ceil() as usize] {
                let entry = &mut row[idx % SIDES];
                *entry = entry.max(r);
            }
        }
    }

    pub(super) fn release(&mut self, previous: &Self, decay: f32) {
        for (r, before) in self.0[WAIST + 1..]
            .iter_mut()
            .flatten()
            .zip(previous.0[WAIST + 1..].iter().flatten())
        {
            *r = r.max(lerp(*before, *r, decay));
        }
    }

    fn radius(&self, x: f32, z: f32, row: f32, h: f32) -> f32 {
        let col = sector(x, z);
        let y = row.min(HEM as f32);
        let at = |row: usize| {
            let band = &self.0[row];
            let sample = |i: usize| {
                let center = band[i % SIDES];
                let neighbours = band[(i + SIDES - 1) % SIDES].max(band[(i + 1) % SIDES]);
                // Support a sparse patch from its nearest measured neighbour.
                center
                    .max(neighbours - 0.012 * h)
                    .max((0.045 + 0.016 * x * x) * h)
            };
            lerp(
                sample(col as usize),
                sample(col.ceil() as usize),
                col.fract(),
            )
        };
        lerp(at(y as usize), at(y.ceil() as usize), y.fract())
    }
}

pub(super) fn target(g: Guide, rig: &BodyRigFrame, clearance: f32) -> [f32; 4] {
    let [x, t, z] = g.off;
    let h = rig.height_m;
    let body = lerp3(rig.neck, rig.hips, t);
    let ease = 0.5 * clearance + h * g.fold;
    let mut radius = rig.form.torso.radius(x, z, t * WAIST as f32, h) + ease;
    if g.gap > 0.0 {
        // The moving leg occupies only its own sector. Leave the other
        // pleats hanging from the belt when one knee comes forward.
        let row = WAIST as f32 + g.gap / STEP;
        let support = rig.form.torso.radius(x, z, row, h);
        radius = radius.max(support + clearance + 0.004 * h);
    }
    let mut p = body_offset(body, rig, [x * radius, -g.gap * h, z * radius]);
    let arc = g.collar[0];
    if arc > 0.0 {
        // Turn the shoulder strap over the crest between its shared front
        // and rear seam vertices, without spanning the arm opening.
        let off = sub(p, rig.neck);
        let sx = dot(off, rig.right) / h;
        let sz = dot(off, rig.forward) / h;
        let top = rig.form.crest.sample(sx, sz);
        let crest = if top > 0.0 {
            top - 0.05 * h
        } else {
            -0.005 * h
        };
        // Do not let hair or a raised arm lift a shoulder seam to the ear.
        let slope = (0.013 - 0.31 * (sx.abs() - 0.05).max(0.0)) * h;
        let up = rig.torso_up();
        p = add(
            p,
            scale3(up, (crest.min(slope) + ease - dot(off, up)) * arc),
        );
    }
    [p[0], p[1], p[2], g.reach * h]
}

fn place(out: &mut MeshAssembler, rig: &BodyRigFrame, id: u32, g: Guide, uv: [f32; 2]) -> u32 {
    let [x, y, z, _] = target(g, rig, DEFAULT_CLEARANCE);
    let pin = (g.reach == 0.0).then_some((PinAnchor::Neck, scale3(g.off, rig.height_m)));
    out.guides.push(g);
    out.add_vertex(
        [x, y, z],
        uv,
        id,
        pin,
        if pin.is_some() { 1.0 } else { 0.0 },
    )
}

pub(super) fn build(out: &mut MeshAssembler, rig: &BodyRigFrame, spec: GarmentSpec, id: u32) {
    let skirt = match spec.cut {
        Cut::Scout => 4,
        Cut::Duelist => 13,
        _ => 11,
    };
    let rows = WAIST + skirt;
    let mut grid = vec![[None; SIDES + 1]; rows + 1];
    for r in 0..=rows {
        let t = r.min(WAIST) as f32 / WAIST as f32;
        let v = r.saturating_sub(WAIST) as f32 / skirt as f32;
        for c in 0..=SIDES {
            let k = c.min(SIDES - c);
            if r < ARMHOLE && (6..10).contains(&k) {
                continue;
            }
            let side = if c > SIDES / 2 { -1.0 } else { 1.0 };
            let u = k as f32 / 16.0;
            let collar = (1.0 - t * 2.4).max(0.0).powi(2);
            let open = match spec.cut {
                Cut::Scout => 0.19 + 0.18 * v,
                Cut::Duelist => 0.10 + 0.59 * v * v,
                _ => 0.028 + 0.12 * v,
            };
            let shoulder = if k <= 5 {
                0.58 + 0.086 * k as f32
            } else if k < 16 {
                PI - 0.58 - 0.086 * (15 - k) as f32
            } else {
                PI
            };
            let hollow = (PI * (t * 2.0).min(1.0)).sin();
            let inset = if k <= 5 {
                -0.024 * k as f32
            } else if k >= 10 {
                0.032 * (16 - k) as f32
            } else {
                0.0
            };
            let angle = lerp(lerp(open, PI, u) + inset * hollow, shoulder, collar);
            let (x, z) = angle.sin_cos();
            let split = (-z).max(0.0);
            let drop = match spec.cut {
                Cut::Scout => 0.060 + 0.024 * z * z,
                Cut::Duelist => 0.134 + 0.225 * split - 0.092 * split.powi(24) + 0.024 * z,
                _ => 0.205 + 0.064 * z.abs(),
            };
            let flare = (0.016 + 0.18 * drop) * spec.width_scale;
            let pleat = 0.5 + 0.5 * (angle * 9.0 + v * 0.65).cos();
            let reach = v.powf(1.35) * drop * 0.29;
            let depth = lerp(0.11, 1.0, t);
            let mut g = Guide::neck(x * side, depth, z, reach);
            g.tailored = true;
            g.fold = 0.0015 + (spec.width_scale - 1.0) * 0.010 * t + v * (flare + 0.010 * pleat);
            g.gap = drop * spec.length_scale * v;
            g.shell = if z.abs() > 0.68 { z.signum() } else { 0.0 };
            let uv = [c as f32 / SIDES as f32, r as f32 / rows as f32];
            let i = place(out, rig, id, g, uv);
            grid[r][c] = Some(i);
            if c > 0
                && r > 0
                && let (Some(a), Some(b), Some(d)) =
                    (grid[r - 1][c - 1], grid[r - 1][c], grid[r][c - 1])
            {
                out.add_quad(a, b, d, i, (c + r) % 2 == 0);
            }
        }
    }
    // Connect both straps to the exact same vertices as the body. All four
    // seam edges remain welded during shoulder and arm motion.
    for side in [1.0, -1.0] {
        let col = |k: usize| if side > 0.0 { k } else { SIDES - k };
        let mut last = [0; 6];
        for r in 0..=8 {
            let v = r as f32 / 8.0;
            let mut row = [0; 6];
            for k in 0..6 {
                let front = col(k);
                let back = col(15 - k);
                let Some(a) = grid[0][front] else { continue };
                let Some(b) = grid[0][back] else { continue };
                row[k] = match r {
                    0 => a,
                    8 => b,
                    _ => {
                        let mut g = out.guides[a as usize];
                        g.off[2] *= 1.0 - 2.0 * v;
                        g.collar[0] = (v * PI).sin().powf(0.76);
                        g.shell = 0.0;
                        place(out, rig, id, g, [front as f32 / SIDES as f32, 0.22 * v])
                    }
                };
                if r > 0 && k > 0 {
                    out.add_quad(row[k - 1], row[k], last[k - 1], last[k], (r + k) % 2 == 0);
                }
            }
            last = row;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_stance_keeps_leg_samples_beyond_the_rest_envelope_but_excludes_a_tail() {
        for height in [0.92, 1.75, 2.86] {
            let mut rig = BodyRigFrame::standing_default([0.; 3], 0., height);
            let place =
                |x, z| body_offset(rig.hips, &rig, [x * height, -0.18 * height, z * height]);
            let knee = place(0.205, 0.15);
            let fabric = place(0.252, 0.189);
            let tail = place(0., -0.31);
            rig.left_lower_leg = knee;
            let mut torso = Torso::default();
            torso.deposit(&rig, fabric);
            torso.deposit(&rig, tail);
            let row = WAIST as f32 + 0.18 / STEP;
            assert!(torso.radius(0.8, 0.6, row, height) > 0.31 * height);
            assert!(torso.radius(0., -1., row, height) < 0.11 * height);
        }
    }

    #[test]
    fn a_raised_knee_supports_the_near_skirt_without_inflating_the_far_side() {
        let mut rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.75);
        let mut skirt = Guide::neck(0.6, 1.0, 0.8, 0.052);
        skirt.tailored = true;
        skirt.gap = 0.18;
        let mut opposite = skirt;
        opposite.off[0] = -0.6;
        let before = target(opposite, &rig, DEFAULT_CLEARANCE);
        let mut torso = Torso::default();
        let knee = body_offset(rig.hips, &rig, [0.18, -0.18 * rig.height_m, 0.24]);
        torso.deposit(&rig, knee);
        rig.form.torso = torso;
        let [x, _, z, _] = target(skirt, &rig, DEFAULT_CLEARANCE);
        assert!(x > knee[0] && z > knee[2]);
        assert_eq!(before, target(opposite, &rig, DEFAULT_CLEARANCE));
    }

    #[test]
    fn high_hair_samples_cannot_pull_sewn_shoulders_to_head_height() {
        let mut rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.75);
        rig.form.crest.0.fill([0.2; 31]);
        let mut outfit = wardrobe::Wardrobe::default();
        outfit.equip(3, Some(Cut::Scout));
        let mesh = ClothSimMesh::build(&[outfit.worn[3]], &rig).unwrap();
        let points = mesh.evaluate_pin_targets(&rig, DEFAULT_CLEARANCE, DEFAULT_GAP);
        assert!(
            points
                .iter()
                .all(|p| p[1] < rig.neck[1] + 0.025 * rig.height_m)
        );
    }
}

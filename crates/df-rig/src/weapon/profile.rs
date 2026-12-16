use super::types::WeaponClass;
use crate::error::{RigError, WeaponCause};
use crate::math::{Quat, Vec3};

/// Number of uniform cross-sectional slices along the weapon's primary axis.
pub(super) const SLICE_COUNT: usize = 64;
/// Maximum edge subdivision steps per triangle when rasterizing sparse meshes into slices.
const MAX_EDGE_SUBDIVISIONS: usize = 16;

pub(super) struct SliceProfile {
    pub(super) primary_min: f32,
    pub(super) primary_max: f32,
    pub(super) r_smooth: [f32; SLICE_COUNT],
    w_x: [f32; SLICE_COUNT],
    pub(super) w_z: [f32; SLICE_COUNT],
    pub(super) c_x: [f32; SLICE_COUNT],
    pub(super) c_y: [f32; SLICE_COUNT],
    pub(super) c_z: [f32; SLICE_COUNT],
    /// Per slice, the `[low, high]` stretch across `X` of every triangle's part inside it.
    spans_x: Vec<Vec<[f32; 2]>>,
    /// The same across the other cross axis ([`cross_coords`]).
    spans_c: Vec<Vec<[f32; 2]>>,
}

impl SliceProfile {
    pub(super) fn slice_primary(&self, bin: usize) -> f32 {
        let t = (bin as f32 + 0.5) / SLICE_COUNT as f32;
        self.primary_min + t * (self.primary_max - self.primary_min)
    }

    pub(super) fn extent(&self) -> f32 {
        self.primary_max - self.primary_min
    }

    pub(super) fn slice_length(&self) -> f32 {
        self.extent() / SLICE_COUNT as f32
    }

    /// The slice holding primary coordinate `along`.
    pub(super) fn bin_at(&self, along: f32) -> usize {
        let share = ((along - self.primary_min) / self.extent()).clamp(0.0, 1.0);
        ((share * SLICE_COUNT as f32).floor() as usize).min(SLICE_COUNT - 1)
    }

    /// The thickness profile: each slice's section, whole and as its core, parts further apart
    /// than `gap` (profile units) counting as separate.
    pub(super) fn sections(&self, gap: f32) -> Sections {
        let mut whole = [None; SLICE_COUNT];
        let mut core = [None; SLICE_COUNT];
        for bin in 0..SLICE_COUNT {
            let (spans_x, spans_c) = (&self.spans_x[bin], &self.spans_c[bin]);
            let (Some((whole_x, _)), Some((whole_c, shadow_c))) =
                (merged_extents(spans_x, gap), merged_extents(spans_c, gap))
            else {
                continue;
            };
            whole[bin] = Some(Section {
                x: whole_x,
                c: whole_c,
            });
            // A part standing off the handle can bridge its shadow on one axis and not on the
            // other, so each axis's core is taken among the parts that lie in the other's.
            let beside = |spans: &[[f32; 2]], others: &[[f32; 2]], run: [f32; 2]| {
                let kept: Vec<[f32; 2]> = spans
                    .iter()
                    .zip(others)
                    .filter(|(_, other)| other[0] <= run[1] + gap && other[1] >= run[0] - gap)
                    .map(|(span, _)| *span)
                    .collect();
                merged_extents(&kept, gap).map(|(_, core)| core)
            };
            let Some(core_x) = beside(spans_x, spans_c, shadow_c) else {
                continue;
            };
            let Some(core_c) = beside(spans_c, spans_x, core_x) else {
                continue;
            };
            core[bin] = Some(Section {
                x: core_x,
                c: core_c,
            });
        }
        Sections {
            slice_length: self.slice_length(),
            whole,
            core,
        }
    }
}

/// One slice's cross-section: its `[low, high]` extent across `X` and across the other cross
/// axis ([`cross_coords`]).
#[derive(Debug, Clone, Copy)]
pub(super) struct Section {
    x: [f32; 2],
    c: [f32; 2],
}

impl Section {
    pub(super) fn widths(self) -> [f32; 2] {
        [self.x[1] - self.x[0], self.c[1] - self.c[0]]
    }

    pub(super) fn centre(self) -> [f32; 2] {
        [0.5 * (self.x[0] + self.x[1]), 0.5 * (self.c[0] + self.c[1])]
    }

    /// What a hand has to close around: the wider of the two extents.
    pub(super) fn thickness(self) -> f32 {
        let [across_x, across_c] = self.widths();
        across_x.max(across_c)
    }
}

/// A weapon's thickness profile: the section of each of its [`SLICE_COUNT`] slices (`None` where
/// a slice cuts nothing).
pub(super) struct Sections {
    pub(super) slice_length: f32,
    /// Everything the slice cuts.
    pub(super) whole: [Option<Section>; SLICE_COUNT],
    /// The widest part of the slice's shadow on each cross axis with no open gap in it: the
    /// handle itself where a knuckle bow or trigger guard stands off it.
    pub(super) core: [Option<Section>; SLICE_COUNT],
}

/// The `(whole, core)` extents of a set of `[low, high]` stretches: all of them, and the widest
/// run of them with no gap wider than `gap`.
fn merged_extents(stretches: &[[f32; 2]], gap: f32) -> Option<([f32; 2], [f32; 2])> {
    let mut sorted = stretches.to_vec();
    sorted.sort_by(|lhs, rhs| lhs[0].total_cmp(&rhs[0]));
    let mut run = *sorted.first()?;
    let whole_low = run[0];
    let mut whole_high = run[1];
    let mut core = run;
    for stretch in &sorted[1..] {
        if stretch[0] <= run[1] + gap {
            run[1] = run[1].max(stretch[1]);
        } else {
            run = *stretch;
        }
        if run[1] - run[0] > core[1] - core[0] {
            core = run;
        }
        whole_high = whole_high.max(stretch[1]);
    }
    Some(([whole_low, whole_high], core))
}

pub(super) fn primary_coord(point: Vec3, class: WeaponClass) -> f32 {
    if class == WeaponClass::Crossbow {
        point.z
    } else {
        point.y
    }
}

/// A point's two coordinates across the long axis: `(x, z)`, or `(x, y)` for a `Crossbow`.
fn cross_coords(point: Vec3, class: WeaponClass) -> (f32, f32) {
    if class == WeaponClass::Crossbow {
        (point.x, point.y)
    } else {
        (point.x, point.z)
    }
}

pub(super) fn build_slice_profile(
    points: &[Vec3],
    indices: &[u32],
    class: WeaponClass,
) -> Result<SliceProfile, RigError> {
    let mut p_min = f32::INFINITY;
    let mut p_max = f32::NEG_INFINITY;
    for &pt in points {
        let coord = primary_coord(pt, class);
        p_min = p_min.min(coord);
        p_max = p_max.max(coord);
    }
    let span = p_max - p_min;
    if !span.is_finite() || span <= 1e-6 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::DegenerateExtent,
        });
    }

    let mut bins: Vec<Vec<Vec3>> = (0..SLICE_COUNT).map(|_| Vec::new()).collect();
    let mut push_sample = |pt: Vec3| {
        let s = ((primary_coord(pt, class) - p_min) / span).clamp(0.0, 1.0);
        let idx = ((s * SLICE_COUNT as f32).floor() as usize).min(SLICE_COUNT - 1);
        bins[idx].push(pt);
    };

    for &pt in points {
        push_sample(pt);
    }
    let mut spans_x: Vec<Vec<[f32; 2]>> = vec![Vec::new(); SLICE_COUNT];
    let mut spans_c: Vec<Vec<[f32; 2]>> = vec![Vec::new(); SLICE_COUNT];
    // Sample edges of triangles that span multiple slices so sparse synthetic meshes fill bins.
    for tri in indices.as_chunks::<3>().0 {
        let verts = [
            points[tri[0] as usize],
            points[tri[1] as usize],
            points[tri[2] as usize],
        ];
        let along = verts.map(|vert| primary_coord(vert, class));
        let slice_of = |coord: f32| {
            let share = ((coord - p_min) / span).clamp(0.0, 1.0);
            ((share * SLICE_COUNT as f32).floor() as usize).min(SLICE_COUNT - 1)
        };
        let first = slice_of(along[0].min(along[1]).min(along[2]));
        let last = slice_of(along[0].max(along[1]).max(along[2]));
        for bin in first..=last {
            // The triangle's part inside the slice is convex, so its extent is that of its
            // corners: the triangle's own inside the slice and its edges' cuts by the two faces.
            let floor = p_min + span * bin as f32 / SLICE_COUNT as f32;
            let ceiling = if bin + 1 == SLICE_COUNT {
                p_max
            } else {
                p_min + span * (bin + 1) as f32 / SLICE_COUNT as f32
            };
            let mut across_x = [f32::INFINITY, f32::NEG_INFINITY];
            let mut across_c = [f32::INFINITY, f32::NEG_INFINITY];
            let mut take = |corner: Vec3| {
                let (x, c) = cross_coords(corner, class);
                across_x = [across_x[0].min(x), across_x[1].max(x)];
                across_c = [across_c[0].min(c), across_c[1].max(c)];
            };
            for start in 0..3 {
                let end = (start + 1) % 3;
                if along[start] >= floor && along[start] <= ceiling {
                    take(verts[start]);
                }
                for face in [floor, ceiling] {
                    let (before, after) = (along[start] - face, along[end] - face);
                    if before * after < 0.0 {
                        take(verts[start].lerp(verts[end], before / (before - after)));
                    }
                }
            }
            if across_x[0] <= across_x[1] {
                spans_x[bin].push(across_x);
                spans_c[bin].push(across_c);
            }
        }
        for (a, b) in [
            (verts[0], verts[1]),
            (verts[1], verts[2]),
            (verts[2], verts[0]),
        ] {
            let delta = (primary_coord(b, class) - primary_coord(a, class)).abs();
            let steps = ((delta / span) * SLICE_COUNT as f32).ceil() as usize;
            if steps > 1 {
                let capped = steps.min(MAX_EDGE_SUBDIVISIONS);
                for step in 1..capped {
                    let t = step as f32 / capped as f32;
                    push_sample(a.lerp(b, t));
                }
            }
        }
    }

    let mut r_raw = [0.0_f32; SLICE_COUNT];
    let mut w_x = [0.0_f32; SLICE_COUNT];
    let mut w_z = [0.0_f32; SLICE_COUNT];
    let mut c_x = [0.0_f32; SLICE_COUNT];
    let mut c_y = [0.0_f32; SLICE_COUNT];
    let mut c_z = [0.0_f32; SLICE_COUNT];
    let mut populated = [false; SLICE_COUNT];

    for i in 0..SLICE_COUNT {
        let bin = &bins[i];
        if bin.is_empty() {
            continue;
        }
        populated[i] = true;
        let inv_n = 1.0 / bin.len() as f32;
        let mut sx = 0.0_f32;
        let mut sy = 0.0_f32;
        let mut sz = 0.0_f32;
        let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
        for &pt in bin {
            sx += pt.x;
            sy += pt.y;
            sz += pt.z;
            min_x = min_x.min(pt.x);
            max_x = max_x.max(pt.x);
            min_z = min_z.min(pt.z);
            max_z = max_z.max(pt.z);
        }
        c_x[i] = sx * inv_n;
        c_y[i] = sy * inv_n;
        c_z[i] = sz * inv_n;
        w_x[i] = max_x - min_x;
        w_z[i] = max_z - min_z;
        let mut radii: Vec<f32> = bin
            .iter()
            .map(|pt| {
                if class == WeaponClass::Crossbow {
                    let dx = pt.x - c_x[i];
                    let dy = pt.y - c_y[i];
                    (dx * dx + dy * dy).sqrt()
                } else {
                    let dx = pt.x - c_x[i];
                    let dz = pt.z - c_z[i];
                    (dx * dx + dz * dz).sqrt()
                }
            })
            .collect();
        radii.sort_by(f32::total_cmp);
        let p95_idx = ((radii.len() - 1) * 95) / 100;
        r_raw[i] = radii[p95_idx];
    }

    interpolate_empty_slices(
        &populated, &mut r_raw, &mut w_x, &mut w_z, &mut c_x, &mut c_y, &mut c_z,
    );

    let mut r_smooth = [0.0_f32; SLICE_COUNT];
    for i in 0..SLICE_COUNT {
        let prev = r_raw[i.saturating_sub(1)];
        let curr = r_raw[i];
        let next = r_raw[(i + 1).min(SLICE_COUNT - 1)];
        r_smooth[i] = 0.25 * prev + 0.5 * curr + 0.25 * next;
    }

    Ok(SliceProfile {
        primary_min: p_min,
        primary_max: p_max,
        r_smooth,
        w_x,
        w_z,
        c_x,
        c_y,
        c_z,
        spans_x,
        spans_c,
    })
}

fn interpolate_empty_slices(
    populated: &[bool; SLICE_COUNT],
    r_raw: &mut [f32; SLICE_COUNT],
    w_x: &mut [f32; SLICE_COUNT],
    w_z: &mut [f32; SLICE_COUNT],
    c_x: &mut [f32; SLICE_COUNT],
    c_y: &mut [f32; SLICE_COUNT],
    c_z: &mut [f32; SLICE_COUNT],
) {
    for i in 0..SLICE_COUNT {
        if populated[i] {
            continue;
        }
        let left = (0..i).rev().find(|&idx| populated[idx]);
        let right = ((i + 1)..SLICE_COUNT).find(|&idx| populated[idx]);
        let (a, b, t) = match (left, right) {
            (Some(l), Some(r)) => (l, r, (i - l) as f32 / (r - l) as f32),
            (Some(l), None) => (l, l, 0.0),
            (None, Some(r)) => (r, r, 0.0),
            (None, None) => continue,
        };
        let lerp = |arr: &[f32; SLICE_COUNT]| arr[a] + (arr[b] - arr[a]) * t;
        r_raw[i] = lerp(r_raw);
        w_x[i] = lerp(w_x);
        w_z[i] = lerp(w_z);
        c_x[i] = lerp(c_x);
        c_y[i] = lerp(c_y);
        c_z[i] = lerp(c_z);
    }
}

pub(super) fn needs_primary_flip(
    class: WeaponClass,
    profile: &SliceProfile,
    rotation: Quat,
) -> bool {
    match class {
        WeaponClass::OneHandedHafted
        | WeaponClass::TwoHandedHafted
        | WeaponClass::Polearm
        | WeaponClass::Thrown => {
            let s_top: f32 = profile.r_smooth[45..64].iter().sum();
            let s_bot: f32 = profile.r_smooth[0..19].iter().sum();
            if s_bot > s_top * 1.12 {
                return true;
            }
            if s_top > s_bot * 1.12 {
                return false;
            }
            rotation.rotate(Vec3::UP).y < 0.0
        }
        WeaponClass::OneHandedBlade | WeaponClass::TwoHandedBlade | WeaponClass::Dagger => {
            let lower_peak =
                max_slice(&profile.w_z[5..27]).max(max_slice(&profile.r_smooth[5..27]));
            let upper_peak =
                max_slice(&profile.w_z[37..59]).max(max_slice(&profile.r_smooth[37..59]));
            if upper_peak > lower_peak * 1.12 {
                return true;
            }
            if lower_peak > upper_peak * 1.12 {
                return false;
            }
            let bot_end = mean_slice(&profile.r_smooth[0..6]);
            let top_end = mean_slice(&profile.r_smooth[58..64]);
            if bot_end < top_end * 0.78 {
                return true;
            }
            if top_end < bot_end * 0.78 {
                return false;
            }
            rotation.rotate(Vec3::UP).y < 0.0
        }
        WeaponClass::Crossbow => {
            let front_prod = max_slice(&profile.w_x[35..62]);
            let back_prod = max_slice(&profile.w_x[2..29]);
            if back_prod > front_prod * 1.12 {
                return true;
            }
            if front_prod > back_prod * 1.12 {
                return false;
            }
            rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0
        }
        WeaponClass::Staff | WeaponClass::Bow | WeaponClass::Wand => {
            rotation.rotate(Vec3::UP).y < 0.0
        }
        WeaponClass::Shield => false,
    }
}

pub(super) fn needs_front_flip(
    class: WeaponClass,
    profile: &SliceProfile,
    points: &[Vec3],
    rotation: Quat,
) -> bool {
    match class {
        WeaponClass::OneHandedHafted
        | WeaponClass::TwoHandedHafted
        | WeaponClass::Polearm
        | WeaponClass::OneHandedBlade
        | WeaponClass::TwoHandedBlade
        | WeaponClass::Dagger
        | WeaponClass::Thrown => {
            let (s_min, s_max) = class.grip_search_band().unwrap_or((0.10, 0.30));
            let b0 = band_start(s_min);
            let b1 = band_end(s_max);
            let c_z_grip = mean_slice(&profile.c_z[b0..=b1]);
            let head_z = mean_slice(&profile.c_z[44..60]);
            let ecc = head_z - c_z_grip;
            let threshold = 0.01 * profile.extent();
            if ecc < -threshold {
                return true;
            }
            if ecc > threshold {
                return false;
            }
            rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0
        }
        WeaponClass::Bow => {
            let riser_z = mean_slice(&profile.c_z[28..36]);
            let tips_z = 0.5 * (mean_slice(&profile.c_z[0..4]) + mean_slice(&profile.c_z[60..64]));
            let e_mid = riser_z - tips_z;
            if e_mid.abs() > 0.005 * profile.extent() {
                return e_mid < 0.0;
            }
            rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0
        }
        WeaponClass::Shield => {
            let (mut sum_x, mut sum_y) = (0.0_f32, 0.0_f32);
            let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
            for &pt in points {
                sum_x += pt.x;
                sum_y += pt.y;
                min_z = min_z.min(pt.z);
                max_z = max_z.max(pt.z);
            }
            let cx = sum_x / points.len() as f32;
            let cy = sum_y / points.len() as f32;
            let radius = 0.5 * profile.extent();
            let (mut center_z, mut center_n) = (0.0_f32, 0usize);
            let (mut rim_z, mut rim_n) = (0.0_f32, 0usize);
            for &pt in points {
                let d = ((pt.x - cx).powi(2) + (pt.y - cy).powi(2)).sqrt();
                if d < 0.35 * radius {
                    center_z += pt.z;
                    center_n += 1;
                } else if d > 0.70 * radius {
                    rim_z += pt.z;
                    rim_n += 1;
                }
            }
            let depth = max_z - min_z;
            if center_n > 0 && rim_n > 0 && depth > 1e-5 {
                let dome = (center_z / center_n as f32) - (rim_z / rim_n as f32);
                if dome < -0.02 * depth {
                    return true;
                }
                if dome > 0.02 * depth {
                    return false;
                }
            }
            rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0
        }
        WeaponClass::Staff | WeaponClass::Wand => rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0,
        WeaponClass::Crossbow => false,
    }
}

pub(super) fn band_bin(s: f32) -> usize {
    ((s * SLICE_COUNT as f32).floor() as usize).min(SLICE_COUNT - 1)
}

pub(super) fn band_start(s_min: f32) -> usize {
    band_bin(s_min)
}

pub(super) fn band_end(s_max: f32) -> usize {
    band_bin(s_max)
}

fn max_slice(values: &[f32]) -> f32 {
    values.iter().copied().fold(0.0_f32, f32::max)
}

pub(super) fn mean_slice(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f32>() / values.len() as f32
}

use super::profile::{
    SLICE_COUNT, Section, Sections, SliceProfile, band_bin, band_end, band_start, mean_slice,
};
use super::types::{WeaponClass, WeaponMeta};
use crate::math::Vec3;

/// Length of handle one closed hand takes, in metres at weapon scale 1.
const HAND_WIDTH_M: f32 = 0.10;
/// Most of a weapon's length one hand takes: a wand, dart or other weapon shorter than
/// `HAND_WIDTH_M / HAND_MOST_LENGTH_SHARE` is held on a stretch this share of it.
const HAND_MOST_LENGTH_SHARE: f32 = 0.22;
/// A stretch is handle-like when it is no thicker than this many times the thinnest hand-wide
/// stretch in the class's grip band (a haft's wrap and ferrules pass, a head or guard does not).
const HANDLE_SLACK: f32 = 1.6;
/// What thickness costs when the main hand's place is chosen among handle-like stretches: one
/// twice as thick as the thinnest counts as this share of the weapon's length further from
/// where the hand is wanted, so a hand settles beside a collar or langets, not on them.
const GRIP_THICKNESS_WEIGHT: f32 = 0.25;
/// Most `X` against the other cross axis (either way) of a roughly round handle section.
const HANDLE_ROUND_RATIO: f32 = 2.0;
/// Open gap, in metres at weapon scale 1, between a handle and a part standing off it (a knuckle
/// bow, a trigger guard): parts further apart than this are not one section.
const GUARD_GAP_M: f32 = 0.006;

/// Where hands can close on a weapon of one class: its thickness profile, the band its main
/// hand is sought in and a hand's reach in slices.
pub(super) struct Handle {
    class: WeaponClass,
    sections: Sections,
    band: (usize, usize),
    /// Slices a hand covers either side of its centre slice.
    half: usize,
    /// Least slices between the centre slices of two hands that do not overlap.
    apart: usize,
}

impl Handle {
    /// The handle of a weapon `length_m` long whose mesh `profile` slices; `None` for a class
    /// that is not held by a handle (`Shield`).
    pub(super) fn new(class: WeaponClass, profile: &SliceProfile, length_m: f32) -> Option<Self> {
        let (s_min, s_max) = class.grip_search_band()?;
        let units_per_metre = profile.extent() / length_m;
        let sections = profile.sections(GUARD_GAP_M * units_per_metre);
        let hand_run = HAND_WIDTH_M.min(HAND_MOST_LENGTH_SHARE * length_m) * units_per_metre;
        let hand_slices = hand_run / sections.slice_length;
        Some(Self {
            class,
            sections,
            band: (band_start(s_min), band_end(s_max)),
            half: (0.5 * hand_slices).floor() as usize,
            apart: (hand_slices.ceil() as usize).max(1),
        })
    }

    /// The sections a hand has to close on. A blade's guard may wrap the hand (a knuckle bow,
    /// quillons curling down) and a stock carries a trigger guard, so those classes are held by
    /// the handle's core; a hafted weapon's hand stays clear of everything its head hangs
    /// around the haft.
    fn held(&self) -> &[Option<Section>; SLICE_COUNT] {
        match self.class {
            WeaponClass::OneHandedBlade
            | WeaponClass::TwoHandedBlade
            | WeaponClass::Dagger
            | WeaponClass::Crossbow => &self.sections.core,
            WeaponClass::OneHandedHafted
            | WeaponClass::TwoHandedHafted
            | WeaponClass::Polearm
            | WeaponClass::Bow
            | WeaponClass::Staff
            | WeaponClass::Wand
            | WeaponClass::Shield
            | WeaponClass::Thrown => &self.sections.whole,
        }
    }

    /// The slice the class's main hand goes to when the handle allows it: under the guard for
    /// blades and thrown weapons, else the class's usual share of the length.
    fn preferred(&self) -> usize {
        match self.class {
            WeaponClass::OneHandedBlade
            | WeaponClass::TwoHandedBlade
            | WeaponClass::Dagger
            | WeaponClass::Thrown => self.band.1,
            WeaponClass::OneHandedHafted => band_bin(0.22),
            WeaponClass::TwoHandedHafted | WeaponClass::Polearm => band_bin(0.54),
            WeaponClass::Bow | WeaponClass::Shield => band_bin(0.50),
            WeaponClass::Staff => band_bin(0.52),
            WeaponClass::Wand => band_bin(0.14),
            WeaponClass::Crossbow => band_bin(0.28),
        }
    }

    /// Thickness of the thickest slice under a hand centred on slice `centre`; `None` when the
    /// hand hangs off an end or over a slice that cuts nothing.
    fn thickness(&self, centre: usize) -> Option<f32> {
        let first = centre.checked_sub(self.half)?;
        let last = centre + self.half;
        if last >= SLICE_COUNT {
            return None;
        }
        let held = self.held();
        (first..=last).try_fold(0.0_f32, |most, bin| Some(most.max(held[bin]?.thickness())))
    }

    /// The handle's own `(widths, centre)` under a hand centred on slice `centre`: the middle
    /// value of the slices' cores, across `X` and across the other cross axis.
    fn core(&self, centre: usize) -> Option<([f32; 2], [f32; 2])> {
        let first = centre.saturating_sub(self.half);
        let last = (centre + self.half).min(SLICE_COUNT - 1);
        let cores: Vec<Section> = (first..=last)
            .filter_map(|bin| self.sections.core[bin])
            .collect();
        if cores.is_empty() {
            return None;
        }
        let middle = |value: fn(Section) -> f32| {
            let mut values: Vec<f32> = cores.iter().copied().map(value).collect();
            values.sort_by(f32::total_cmp);
            values[values.len() / 2]
        };
        Some((
            [
                middle(|section| section.widths()[0]),
                middle(|section| section.widths()[1]),
            ],
            [
                middle(|section| section.centre()[0]),
                middle(|section| section.centre()[1]),
            ],
        ))
    }

    pub(super) fn handle_half_m(&self, centre: usize, units_per_metre: f32) -> Option<[f32; 2]> {
        let (widths, _) = self.core(centre)?;
        Some(widths.map(|width| 0.5 * width / units_per_metre))
    }

    fn is_round(&self, centre: usize) -> bool {
        self.core(centre).is_some_and(|([across_x, across_c], _)| {
            across_x.max(across_c) <= HANDLE_ROUND_RATIO * across_x.min(across_c)
        })
    }

    /// The thinnest hand-wide stretch whose centre lies in the class's band.
    fn thinnest(&self) -> Option<f32> {
        (self.band.0..=self.band.1)
            .filter_map(|centre| self.thickness(centre))
            .min_by(f32::total_cmp)
    }

    /// The thickest a handle-like slice of this weapon is.
    fn limit(&self) -> Option<f32> {
        Some(HANDLE_SLACK * self.thinnest()?)
    }

    /// Whether a hand centred on slice `centre` closes on a handle-like stretch.
    pub(super) fn is_on_handle(&self, centre: usize) -> bool {
        match (self.thickness(centre), self.limit()) {
            (Some(thickness), Some(limit)) => thickness <= limit,
            _ => false,
        }
    }

    /// The best of `centres` for a hand wanted on slice `wanted`: among the handle-like ones,
    /// the roughly round ones when there are any, the one that is nearest, a thicker stretch
    /// counting as further by `thickness_weight` (see [`GRIP_THICKNESS_WEIGHT`]).
    fn choose(
        &self,
        centres: impl Iterator<Item = usize>,
        wanted: usize,
        thickness_weight: f32,
    ) -> Option<usize> {
        let thinnest = self.thinnest()?.max(1e-6);
        let on_handle: Vec<(usize, f32)> = centres
            .filter_map(|centre| Some((centre, self.thickness(centre)?)))
            .filter(|(_, thickness)| *thickness <= HANDLE_SLACK * thinnest)
            .collect();
        let round: Vec<(usize, f32)> = on_handle
            .iter()
            .copied()
            .filter(|(centre, _)| self.is_round(*centre))
            .collect();
        let choices = if round.is_empty() { on_handle } else { round };
        let cost = |(centre, thickness): (usize, f32)| {
            centre.abs_diff(wanted) as f32 / SLICE_COUNT as f32
                + thickness_weight * (thickness / thinnest - 1.0).max(0.0)
        };
        choices
            .into_iter()
            .min_by(|lhs, rhs| cost(*lhs).total_cmp(&cost(*rhs)))
            .map(|(centre, _)| centre)
    }

    /// The main hand's centre slice: the best handle-like stretch of the band for where the
    /// class holds a weapon, or that place itself when the band has none.
    fn primary(&self) -> usize {
        let preferred = self.preferred();
        self.choose(self.band.0..=self.band.1, preferred, GRIP_THICKNESS_WEIGHT)
            .unwrap_or(preferred)
    }

    /// The off hand's centre slice for a main hand on slice `primary`: on the side `wanted`
    /// (slices from the main hand, signed) points to and clear of the main hand, the
    /// handle-like stretch nearest it (the arms' reach sets the spacing, so thickness does not
    /// move it); the thinnest stretch there when none is handle-like.
    fn secondary(&self, primary: usize, wanted: f32) -> Option<usize> {
        let centres = if wanted < 0.0 {
            0..=primary.checked_sub(self.apart)?
        } else {
            primary + self.apart..=SLICE_COUNT - 1
        };
        let wanted_bin = (primary as f32 + wanted)
            .round()
            .clamp(0.0, (SLICE_COUNT - 1) as f32) as usize;
        self.choose(centres.clone(), wanted_bin, 0.0).or_else(|| {
            centres
                .filter_map(|centre| Some((centre, self.thickness(centre)?)))
                .min_by(|lhs, rhs| lhs.1.total_cmp(&rhs.1))
                .map(|(centre, _)| centre)
        })
    }

    /// How far the handle stays handle-like from the centre of slice `primary`, in profile
    /// units: `[toward the butt, toward the tip]`.
    pub(super) fn run(&self, primary: usize) -> Option<[f32; 2]> {
        let limit = self.limit()?;
        let held = self.held();
        let is_handle =
            |bin: &usize| held[*bin].is_some_and(|section| section.thickness() <= limit);
        let below = (0..primary).rev().take_while(is_handle).count();
        let above = (primary + 1..SLICE_COUNT).take_while(is_handle).count();
        let length = self.sections.slice_length;
        Some([(below as f32 + 0.5) * length, (above as f32 + 0.5) * length])
    }
}

/// The primary grip of a weapon `length_m` long, in the space of `points` (the canonical axes,
/// any scale): the centre of the handle where the class's main hand closes on it.
pub(super) fn find_grip_origin(
    class: WeaponClass,
    profile: &SliceProfile,
    points: &[Vec3],
    length_m: f32,
) -> Vec3 {
    let Some(handle) = Handle::new(class, profile, length_m) else {
        // A shield rides its inner back face: the centre of the face against the forearm.
        let mut sum_x = 0.0_f32;
        let mut sum_y = 0.0_f32;
        let mut min_z = f32::INFINITY;
        for &pt in points {
            sum_x += pt.x;
            sum_y += pt.y;
            min_z = min_z.min(pt.z);
        }
        let inv = 1.0 / points.len() as f32;
        return Vec3::new(sum_x * inv, sum_y * inv, min_z);
    };

    let bin = handle.primary();
    let along = profile.slice_primary(bin);
    if class == WeaponClass::Crossbow {
        let [x, y] = handle
            .core(bin)
            .map_or([profile.c_x[bin], profile.c_y[bin]], |(_, centre)| centre);
        Vec3::new(x, y, along)
    } else {
        let [x, z] = handle
            .core(bin)
            .map_or([profile.c_x[bin], profile.c_z[bin]], |(_, centre)| centre);
        Vec3::new(x, along, z)
    }
}

pub(super) fn build_weapon_meta(
    class: WeaponClass,
    length_m: f32,
    baked: &[Vec3],
    profile: &SliceProfile,
) -> WeaponMeta {
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
    for &pt in baked {
        min_y = min_y.min(pt.y);
        max_y = max_y.max(pt.y);
        min_z = min_z.min(pt.z);
        max_z = max_z.max(pt.z);
    }

    let wanted_secondary_m = match class {
        WeaponClass::TwoHandedBlade => {
            let raw = class.default_secondary_grip_m().unwrap_or(-0.18);
            let low = (min_y + 0.03).min(-0.04);
            Some(raw.clamp(low, -0.04))
        }
        WeaponClass::TwoHandedHafted => {
            let raw = class.default_secondary_grip_m().unwrap_or(-0.36);
            let low = (min_y + 0.06).min(-0.12);
            Some(raw.clamp(low, -0.12))
        }
        WeaponClass::Polearm => {
            let raw = class.default_secondary_grip_m().unwrap_or(-0.55);
            let low = (min_y + 0.06).min(-0.18);
            Some(raw.clamp(low, -0.18))
        }
        WeaponClass::Staff => {
            let raw = class.default_secondary_grip_m().unwrap_or(-0.42);
            let low = (min_y + 0.06).min(-0.15);
            Some(raw.clamp(low, -0.15))
        }
        WeaponClass::Crossbow => {
            let raw = class.default_secondary_grip_m().unwrap_or(0.22);
            let high = (max_z - 0.05).max(0.06);
            Some(raw.clamp(0.06, high))
        }
        _ => None,
    };
    // The mesh is in metres here, so slices and metres convert by the slice length alone.
    let handle = Handle::new(class, profile, profile.extent());
    let slice_length_m = profile.slice_length();
    let grip_bin = profile.bin_at(0.0);
    let secondary_bin = wanted_secondary_m.and_then(|wanted_m| {
        handle
            .as_ref()?
            .secondary(grip_bin, wanted_m / slice_length_m)
    });
    let secondary_grip_m = match secondary_bin {
        Some(bin) => Some((bin as f32 - grip_bin as f32) * slice_length_m),
        None => wanted_secondary_m,
    };
    let handle_half_m = |bin: usize| handle.as_ref()?.handle_half_m(bin, 1.0);

    let tip_offset_m = match class {
        WeaponClass::Bow => [0.0, 0.04_f32.min(max_y * 0.25), 0.06],
        WeaponClass::Crossbow => [0.0, profile.c_y[SLICE_COUNT - 1], max_z],
        WeaponClass::Shield => [0.0, 0.0, max_z],
        WeaponClass::OneHandedHafted | WeaponClass::TwoHandedHafted => {
            let head_z = baked
                .iter()
                .filter(|pt| pt.y >= max_y * 0.65)
                .map(|pt| pt.z)
                .fold(0.0_f32, f32::max);
            [profile.c_x[56], max_y * 0.88, head_z]
        }
        _ => [
            profile.c_x[SLICE_COUNT - 1],
            max_y,
            profile.c_z[SLICE_COUNT - 1],
        ],
    };

    let blade_base_m = match class {
        WeaponClass::OneHandedBlade | WeaponClass::TwoHandedBlade | WeaponClass::Dagger => {
            let guard_bin = (5..27)
                .max_by(|&a, &b| profile.w_z[a].total_cmp(&profile.w_z[b]))
                .unwrap_or(14);
            let base_y = profile
                .slice_primary((guard_bin + 2).min(SLICE_COUNT - 1))
                .max(0.05 * max_y);
            Some([0.0, base_y, 0.0])
        }
        WeaponClass::OneHandedHafted | WeaponClass::TwoHandedHafted | WeaponClass::Polearm => {
            let shaft_r = mean_slice(&profile.r_smooth[20..40]).max(1e-4);
            let head_start = (40..SLICE_COUNT)
                .find(|&idx| profile.r_smooth[idx] > shaft_r * 1.30)
                .unwrap_or(48);
            Some([
                0.0,
                profile.slice_primary(head_start).max(0.55 * max_y),
                0.0,
            ])
        }
        WeaponClass::Thrown => Some([0.0, 0.70 * max_y, 0.0]),
        WeaponClass::Bow
        | WeaponClass::Crossbow
        | WeaponClass::Staff
        | WeaponClass::Wand
        | WeaponClass::Shield => None,
    };

    let (bowstring_top_m, bowstring_bottom_m, bowstring_nock_m) = if class == WeaponClass::Bow {
        let top_band = min_y + 0.94 * (max_y - min_y);
        let bot_band = min_y + 0.06 * (max_y - min_y);
        let top = baked
            .iter()
            .copied()
            .filter(|pt| pt.y >= top_band)
            .min_by(|a, b| a.z.total_cmp(&b.z))
            .unwrap_or(Vec3::new(0.0, max_y, min_z));
        let bot = baked
            .iter()
            .copied()
            .filter(|pt| pt.y <= bot_band)
            .min_by(|a, b| a.z.total_cmp(&b.z))
            .unwrap_or(Vec3::new(0.0, min_y, min_z));
        let nock = (top + bot) * 0.5;
        (
            Some(top.to_array()),
            Some(bot.to_array()),
            Some(nock.to_array()),
        )
    } else {
        (None, None, None)
    };

    WeaponMeta {
        id: String::new(),
        class,
        length_m,
        primary_grip_m: [0.0, 0.0, 0.0],
        secondary_grip_m,
        primary_handle_half_m: handle_half_m(grip_bin),
        secondary_handle_half_m: secondary_bin.and_then(handle_half_m),
        handle_run_m: handle.as_ref().and_then(|handle| handle.run(grip_bin)),
        tip_offset_m,
        blade_base_m,
        bowstring_top_m,
        bowstring_bottom_m,
        bowstring_nock_m,
        grip_cant_deg: class.grip_cant_deg(),
        clamp_offhand_ik: class.clamp_offhand_ik(),
        default_active_socket: class.default_active_socket(),
        default_stow_socket: class.default_stow_socket(),
    }
}

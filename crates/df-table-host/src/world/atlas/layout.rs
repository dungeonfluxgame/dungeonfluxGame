//! Deterministic compass layout solver on the 0..100 SVG canvas and edge-id generation.

use super::types::{
    CompassDir, MAXIMUM_ATLAS_ID_LEN, MAXIMUM_MAP_COORD, MINIMUM_MAP_COORD, PlaceEdge, RegionAtlas,
};

/// Minimum squared Euclidean distance between any two placed nodes on the 0..100 canvas (12^2).
pub(super) const MINIMUM_NODE_SEPARATION_SQ: i32 = 144;
/// Grid stride for the deterministic fallback scan when local compass rings are saturated.
const FALLBACK_GRID_STEP: u8 = 4;
/// Default canvas center used when seeding a new region's starting location.
pub(super) const DEFAULT_START_POS: [u8; 2] = [50, 56];

/// Sixteen evenly spaced vectors (magnitude ~20) on screen coordinates (+x east, +y south) used
/// for deterministic collision-avoidance fan-out around a preferred compass direction.
const COMPASS_WHEEL_16: [(i32, i32); 16] = [
    (0, -20),
    (8, -18),
    (15, -15),
    (18, -8),
    (20, 0),
    (18, 8),
    (15, 15),
    (8, 18),
    (0, 20),
    (-8, 18),
    (-15, 15),
    (-18, 8),
    (-20, 0),
    (-18, -8),
    (-15, -15),
    (-8, -18),
];

/// Radial multipliers (as numerator / 4) tested during collision avoidance.
const COLLISION_RADII_QUARTERS: [i32; 5] = [4, 5, 3, 7, 9];

/// Solves a deterministic coordinate for `node_id` anchored on `anchor_id` inside `region`.
pub(super) fn solve_position_from(
    region: &RegionAtlas,
    anchor_id: &str,
    compass: Option<CompassDir>,
    node_id: &str,
) -> [u8; 2] {
    let anchor_pos = region
        .nodes
        .get(anchor_id)
        .map_or(DEFAULT_START_POS, |node| node.pos);
    let occupied: Vec<[u8; 2]> = region.nodes.values().map(|node| node.pos).collect();
    solve_node_position(anchor_pos, compass, node_id, &occupied)
}

/// Computes a deterministic, collision-free coordinate inside `12..=88` relative to `anchor`.
pub(super) fn solve_node_position(
    anchor: [u8; 2],
    compass: Option<CompassDir>,
    node_id: &str,
    occupied: &[[u8; 2]],
) -> [u8; 2] {
    let direction = compass.unwrap_or_else(|| fallback_compass_for_id(node_id));
    let (primary_dx, primary_dy) = direction.offset();
    let desired = clamp_coord(
        i32::from(anchor[0]) + primary_dx,
        i32::from(anchor[1]) + primary_dy,
    );
    if clears_all(desired, occupied) {
        return desired;
    }

    let base_index = direction.wheel_index();
    let len = COMPASS_WHEEL_16.len();
    for &radius_q in &COLLISION_RADII_QUARTERS {
        for step in 0..=8usize {
            let candidates: [usize; 2] = [
                (base_index + step) % len,
                (base_index + len - (step % len)) % len,
            ];
            let count = if step == 0 || step == 8 { 1 } else { 2 };
            for &index in &candidates[..count] {
                let (vx, vy) = COMPASS_WHEEL_16[index];
                let candidate = clamp_coord(
                    i32::from(anchor[0]) + (vx * radius_q) / 4,
                    i32::from(anchor[1]) + (vy * radius_q) / 4,
                );
                if clears_all(candidate, occupied) {
                    return candidate;
                }
            }
        }
    }

    // Canvas is densely packed: pick the deterministic grid point inside 12..=88 that maximizes
    // clearance from the nearest existing node, breaking ties by proximity to `desired`.
    let mut best = desired;
    let mut best_clearance = min_dist_sq(desired, occupied);
    let mut best_target_dist = 0;

    let mut y = MINIMUM_MAP_COORD;
    while y <= MAXIMUM_MAP_COORD {
        let mut x = MINIMUM_MAP_COORD;
        while x <= MAXIMUM_MAP_COORD {
            let candidate = [x, y];
            let clearance = min_dist_sq(candidate, occupied);
            let target_dist = dist_sq(candidate, desired);
            if clearance > best_clearance
                || (clearance == best_clearance && target_dist < best_target_dist)
            {
                best = candidate;
                best_clearance = clearance;
                best_target_dist = target_dist;
            }
            x = x.saturating_add(FALLBACK_GRID_STEP);
        }
        y = y.saturating_add(FALLBACK_GRID_STEP);
    }

    best
}

fn fallback_compass_for_id(id: &str) -> CompassDir {
    // 64-bit FNV-1a gives a stable, platform-independent index with zero dependencies.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let bucket = u64::try_from(CompassDir::CARDINALS_8.len()).unwrap_or(8);
    let index = usize::try_from(hash % bucket).unwrap_or(0);
    CompassDir::CARDINALS_8[index]
}

fn clamp_coord(x: i32, y: i32) -> [u8; 2] {
    let clamped_x = x.clamp(i32::from(MINIMUM_MAP_COORD), i32::from(MAXIMUM_MAP_COORD));
    let clamped_y = y.clamp(i32::from(MINIMUM_MAP_COORD), i32::from(MAXIMUM_MAP_COORD));
    [
        u8::try_from(clamped_x).unwrap_or(MINIMUM_MAP_COORD),
        u8::try_from(clamped_y).unwrap_or(MINIMUM_MAP_COORD),
    ]
}

pub(super) fn dist_sq(a: [u8; 2], b: [u8; 2]) -> i32 {
    let dx = i32::from(a[0]) - i32::from(b[0]);
    let dy = i32::from(a[1]) - i32::from(b[1]);
    dx * dx + dy * dy
}

fn min_dist_sq(candidate: [u8; 2], occupied: &[[u8; 2]]) -> i32 {
    occupied
        .iter()
        .map(|point| dist_sq(candidate, *point))
        .min()
        .unwrap_or(i32::MAX)
}

fn clears_all(candidate: [u8; 2], occupied: &[[u8; 2]]) -> bool {
    occupied
        .iter()
        .all(|point| dist_sq(candidate, *point) >= MINIMUM_NODE_SEPARATION_SQ)
}

pub(super) fn make_unique_edge_id(existing: &[PlaceEdge], from: &str, to: &str) -> String {
    let from_part = &from[..from.len().min(24)];
    let to_part = &to[..to.len().min(24)];
    let base = format!("edge_{from_part}_{to_part}");
    if !existing.iter().any(|edge| edge.id == base) {
        return base;
    }
    for suffix in 2u32.. {
        let tail = format!("_{suffix}");
        let max_prefix = MAXIMUM_ATLAS_ID_LEN.saturating_sub(tail.len());
        let prefix = &base[..base.len().min(max_prefix)];
        let candidate = format!("{prefix}{tail}");
        if !existing.iter().any(|edge| edge.id == candidate) {
            return candidate;
        }
    }
    base
}

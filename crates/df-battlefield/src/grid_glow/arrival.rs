//! Transient world-space movement lighting. Use the actor clock, not the
//! UI clock, so pauses, hit stops and variable stride lengths stay aligned.
use super::{GlowEvent, GridEdge, STEP_M};
use std::collections::HashMap;

/// Two straight edges fitted separately over a root can disagree at
/// their shared corner by more than one step. For the transient flare
/// reconcile these small differences, preserving separate cliff levels.
/// Computed once per board. Resting edges keep their original heights.
pub fn joined_heights(edges: &[GridEdge]) -> Vec<[f32; 2]> {
    let key = |p: [f32; 3]| (p[0].to_bits(), p[2].to_bits());
    let mut heights = HashMap::<_, Vec<f32>>::new();
    for p in edges.iter().flat_map(|e| e.ends) {
        heights.entry(key(p)).or_default().push(p[1]);
    }
    edges
        .iter()
        .map(|e| {
            e.ends.map(|p| {
                let near = heights[&key(p)]
                    .iter()
                    .copied()
                    .filter(|y| (*y - p[1]).abs() <= 2. * STEP_M);
                let (low, high) = near.fold((p[1], p[1]), |(lo, hi), y| (lo.min(y), hi.max(y)));
                low + (high - low) * 0.55
            })
        })
        .collect()
}
/// Build once alongside the edge mesh. Reconcile drape samples on either
/// side of a seam, keeping a drop on its own level and holes empty.
pub fn pulse_tiles(grid: &super::GridView) -> impl Iterator<Item = [[f32; 3]; 4]> + '_ {
    let corner = move |col: u16, row: u16, floor: f32| {
        let mut sum = 0.;
        let mut n = 0;
        let last = super::DRAPE_POINTS - 1;
        for dx in 0..=1 {
            for dz in 0..=1 {
                let (Some(c), Some(r)) = (col.checked_sub(dx), row.checked_sub(dz)) else {
                    continue;
                };
                if grid
                    .height_m(c, r)
                    .is_some_and(|y| (floor - y).abs() <= STEP_M)
                    && let Some(y) = grid.surface_m(c, r, dx * last, dz * last)
                {
                    sum += y;
                    n += 1;
                }
            }
        }
        [
            grid.origin_m[0] + f32::from(col) * grid.square_m,
            sum / n as f32 + super::LINE_LIFT_M,
            grid.origin_m[2] + f32::from(row) * grid.square_m,
        ]
    };
    (0..grid.rows).flat_map(move |r| {
        (0..grid.cols).filter_map(move |c| {
            let y = grid.height_m(c, r)?;
            Some([
                corner(c, r, y),
                corner(c + 1, r, y),
                corner(c + 1, r + 1, y),
                corner(c, r + 1, y),
            ])
        })
    })
}

const CELLS: usize = 64;
const PULSES: usize = 8;
const TAIL_MS: f64 = 1460.;

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Arrivals(Vec<Route>);

#[derive(Debug, Clone, PartialEq)]
struct Route {
    cells: Vec<[f32; 2]>,
    half: f32,
    start: f64,
    pulse: f64,
}

/// vec4s shared with grid.wgsl. Header, outward pulses, then ordered cells.
/// Active cell data alone is uploaded, with no route work for an idle grid.
pub struct ArrivalFrame {
    pub data: [[f32; 4]; 1 + PULSES + CELLS],
}

impl ArrivalFrame {
    pub fn pulse_visible(&self) -> bool {
        self.data[1..=self.data[0][1] as usize]
            .iter()
            .any(|v| (0.0..0.70).contains(&v[3]))
    }

    pub fn used(&self) -> &[[f32; 4]] {
        let n = self.data[0][0] as usize;
        &self.data[..if self.data[0][1] == 0. {
            1
        } else {
            1 + PULSES + n
        }]
    }
}

impl Arrivals {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// A short lead during braking keeps the route visible in the tracking
    /// shot. The landing flash can never precede the actual final foot plant.
    pub fn schedule(
        &mut self,
        mut cells: Vec<[f32; 2]>,
        square_m: f32,
        size: u16,
        walk_ms: f64,
        finish_ms: f64,
    ) -> Option<GlowEvent> {
        cells.dedup();
        if cells.len() < 2 || square_m <= 0. || size == 0 || finish_ms <= walk_ms {
            return None;
        }
        let sweep = (129. * (cells.len() - 1) as f64).clamp(170., 640.);
        // Land within one 30 Hz frame of the stop, even on a short
        // stride. The route compresses to fit, never the walking clip.
        let pulse = finish_ms + 24.;
        let start = (pulse - sweep).max(walk_ms);
        self.0.push(Route {
            cells,
            half: square_m * 0.5 * f32::from(size),
            start,
            pulse,
        });
        Some(GlowEvent {
            recipe: "grid:arrival",
            at_ms: start,
            duration_ms: pulse - start + TAIL_MS,
        })
    }

    pub fn sample(&mut self, stage_ms: f64) -> ArrivalFrame {
        self.0.retain(|r| stage_ms < r.pulse + TAIL_MS);
        let mut data = [[0.; 4]; 1 + PULSES + CELLS];
        let mut pulses = 0;
        let mut count = 0;
        // On a crowded frame reserve the destinations before the trail.
        for route in self
            .0
            .iter()
            .rev()
            .filter(|r| stage_ms >= r.start)
            .take(PULSES)
        {
            let [x, z] = *route.cells.last().unwrap();
            let half = route.half;
            data[1 + pulses] = [x, z, half, ((stage_ms - route.pulse) * 0.001) as f32];
            pulses += 1;
        }
        for route in self
            .0
            .iter()
            .rev()
            .filter(|r| stage_ms >= r.start)
            .take(PULSES)
        {
            let step = (route.pulse - route.start) / (route.cells.len() - 1) as f64;
            for (i, &[x, z]) in route.cells.iter().rev().enumerate() {
                let age = (stage_ms - route.pulse + step * i as f64) * 0.001;
                if !(0.0..1.08).contains(&age) {
                    continue;
                }
                if count == CELLS {
                    break;
                }
                data[1 + PULSES + count] = [x, z, route.half, age as f32];
                count += 1;
            }
        }
        data[0] = [count as f32, pulses as f32, 0., 0.];
        ArrivalFrame { data }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lit_corners_close_over_roots_but_preserve_separate_floors() {
        let edge = |y| GridEdge {
            ends: [[0., y, 0.], [1., y, 0.]],
            drop_m: None,
        };
        let joined = joined_heights(&[edge(0.), edge(0.36), edge(1.4)]);
        assert_eq!(joined[0], joined[1]);
        assert!(joined[0][0] > 0. && joined[0][0] < 0.36);
        assert_eq!(joined[2], [1.4; 2]);
    }
    #[test]
    fn a_turn_lights_in_order_then_pulses_at_the_landing() {
        let mut a = Arrivals::default();
        let path = vec![[0., 0.], [1.5, 0.], [1.5, 1.5]];
        let event = a.schedule(path, 1.5, 1, 10., 1000.).unwrap();
        let early = a.sample(event.at_ms - 1.);
        assert_eq!(early.used().len(), 1);
        let start = a.sample(event.at_ms + 30.);
        assert_eq!(start.data[0][0], 1.);
        assert_eq!(&start.data[9][..2], &[0., 0.]);
        assert!(start.data[1][3] < 0.);
        assert!(a.sample(1000.).data[1][3] < 0.);
        let end = a.sample(1180.);
        assert_eq!(end.data[0][0], 3.);
        assert_eq!(&end.data[1][..3], &[1.5, 1.5, 0.75]);
        assert!(end.data[1][3] > 0.);
        assert_eq!(end.data, a.sample(1180.).data);
        assert_eq!(a.sample(3000.).used().len(), 1);
        assert!(a.0.is_empty());
    }
    #[test]
    fn pulse_waits_for_the_plant_and_is_visible_by_the_next_frame() {
        for duration in [90., 470., 3200.] {
            let mut a = Arrivals::default();
            let path = (0..7).map(|i| [i as f32, 0.]).collect();
            let event = a.schedule(path, 1., 1, 0., duration).unwrap();
            assert!(event.at_ms >= 0.);
            assert!(!a.sample(duration).pulse_visible());
            assert!(a.sample(duration + 33.).pulse_visible());
            assert!(!a.sample(duration + 840.).pulse_visible());
            assert!(!a.sample(duration + 2000.).pulse_visible());
        }
    }

    #[test]
    fn arrivals_coexist_and_clear_on_restart() {
        let mut a = Arrivals::default();
        assert!(a.schedule(vec![[0.; 2]; 2], 1., 1, 0., 200.).is_none());
        for j in 0..2 {
            a.schedule(vec![[0., 0.], [2., j as f32]], 1.5, 2, 0., 500.);
        }
        let f = a.sample(600.);
        assert_eq!(f.data[0][1], 2.);
        assert_eq!(f.data[1][2], 1.5);
        a.clear();
        assert_eq!(a.sample(600.).used().len(), 1);
    }
}

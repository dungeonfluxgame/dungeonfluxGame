//! A single local escape at the call for initiative. Routes use only the visible
//! grid and the original footprints. None of these animals enter the turn order.
use std::f32::consts::TAU;

use df_rig::Vec3;

use crate::audio_cues::{Anchor, Play};
use crate::dice_floor::surface;
use crate::figures::Vertex;
use crate::follow::Pose;
use crate::wire::GridView;

mod mesh;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Animal {
    Bird,
    Cat,
    Dog,
    Rat,
}

/// Species, delay in seconds and preferred side of the frame.
const CAST: [(Animal, f32, f32); 7] = [
    (Animal::Dog, 0.86, 0.23),
    (Animal::Cat, 0.52, -0.28),
    (Animal::Rat, 0.32, -0.16),
    (Animal::Rat, 1.23, 0.14),
    (Animal::Bird, 0.21, -0.21),
    (Animal::Bird, 0.34, -0.09),
    (Animal::Bird, 1.02, 0.08),
];

struct Route {
    kind: Animal,
    start: Vec3,
    direction: Vec3,
    distance: f32,
    delay: f32,
    /// Signed turn per metre along the exit tangent.
    bend: f32,
    stride: f32,
}

impl Route {
    fn at(&self, metres: f32) -> Vec3 {
        self.start
            + self.direction * metres
            + Vec3::UP.cross(self.direction) * (0.5 * self.bend * metres * metres)
    }

    fn facing(&self, metres: f32) -> Vec3 {
        (self.direction + Vec3::UP.cross(self.direction) * (self.bend * metres))
            .normalized()
            .unwrap_or(self.direction)
    }

    fn speed(&self) -> f32 {
        self.stride
            * match self.kind {
                Animal::Bird => 4.8 + self.delay * 2.0,
                Animal::Dog => 4.6,
                Animal::Cat => 4.0,
                Animal::Rat => 2.8,
            }
    }

    fn distance_at(&self, age: f32) -> f32 {
        // Accelerate for the first quarter second, then hold the stride length.
        let t = (age - self.delay).max(0.);
        self.speed() * (t - 0.12 * (1. - (-t / 0.12).exp()))
    }
}

struct Yard<'a> {
    grid: &'a GridView,
    feet: &'a [(Vec3, f32)],
    centre: Vec3,
    scenery: crate::follow::Scenery,
    camera: Pose,
    lens: [f32; 2],
}

/// Sample the escape once per call. Both shutter samples then evaluate
/// the same route, even if the clock stops or the frame rate changes.
struct ScatterSeed(u32);

impl ScatterSeed {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 16_777_216.
    }
}

fn horizontal(v: Vec3) -> f32 {
    v.x.hypot(v.z)
}

impl Yard<'_> {
    fn clear(&self, point: Vec3, radius: f32) -> bool {
        self.feet
            .iter()
            .all(|&(at, r)| horizontal(at - point) > r + radius)
            && horizontal(point - Vec3::from_array(self.camera.eye())) > 1.1
    }

    fn cell(&self, p: Vec3) -> [u16; 2] {
        let grid = self.grid;
        [
            ((p.x - grid.origin_m[0]) / grid.square_m) as u16,
            ((p.z - grid.origin_m[2]) / grid.square_m) as u16,
        ]
    }

    fn length(&self, route: &Route, radius: f32) -> f32 {
        let mut last = self.cell(route.start);
        let mut height = route.start.y;
        let bird = route.kind == Animal::Bird;
        for step in 1..=36 {
            let distance = step as f32 * 0.2;
            let point = route.at(distance);
            if bird && distance > 1.7 {
                return 7.5;
            }
            let Some(y) = surface(self.grid, point.x, point.z) else {
                return distance - 0.3;
            };
            let next = self.cell(point);
            let blocked = next != last
                && self.grid.walls.iter().any(|&[a, b, c, d]| {
                    ([a, b] == last && [c, d] == next) || ([a, b] == next && [c, d] == last)
                });
            if blocked || (y - height).abs() > 0.17 || !self.clear(point, radius) {
                return distance - 0.35;
            }
            last = next;
            height = y;
        }
        7.2
    }

    fn route(
        &self,
        kind: Animal,
        delay: f32,
        side: f32,
        others: &[Route],
        seed: &mut ScatterSeed,
    ) -> Option<Route> {
        let radius = match kind {
            Animal::Dog => 0.42,
            Animal::Cat => 0.29,
            _ => 0.15,
        };
        let mut best = None;
        let mut score = f32::NEG_INFINITY;
        let phase = seed.unit() * TAU;
        let stride = 0.88 + 0.26 * seed.unit();
        let preferred_y = seed.unit() * 0.91 - 0.64;
        // Sample the visible court, including the edges of the encounter.
        let spread = (self.camera.distance_m * (0.5 * self.lens[0]).tan()).clamp(1.7, 5.8);
        for i in 0..96 {
            let angle = phase + i as f32 * 2.3999631;
            let (x, z) = angle.sin_cos();
            let radius_share = (i as f32 / 96.).sqrt();
            let mut start = self.centre + Vec3::new(x, 0., z) * (0.64 + spread * radius_share);
            if !self.clear(start, radius)
                || others
                    .iter()
                    .any(|r| horizontal(start - r.start) < radius + 0.34)
            {
                continue;
            }
            let Some(y) = surface(self.grid, start.x, start.z) else {
                continue;
            };
            start.y = y;
            let Some([u, v]) = self
                .camera
                .project(start.to_array(), self.lens[0], self.lens[1])
            else {
                continue;
            };
            if u.abs() > 0.88 || v.abs() > 0.83 || (u > 0.32 && v > -0.12) {
                continue;
            }
            // A valid floor can be behind the foreground masonry. Prefer
            // animals the viewer can see before they run in different directions.
            let hidden = self.scenery.blocks(
                self.camera.eye(),
                (start + Vec3::UP * 0.22).to_array(),
                &|_| false,
            );
            for turn in [0., -0.66, 0.66, -1.22, 1.22] {
                let (dx, dz) = (angle + turn).sin_cos();
                let mut route = Route {
                    kind,
                    start,
                    direction: Vec3::new(dx, 0., dz),
                    distance: 0.,
                    delay,
                    bend: (seed.unit() - 0.5) * if kind == Animal::Rat { 0.46 } else { 0.27 },
                    stride,
                };
                route.distance = self.length(&route, radius);
                if route.distance < 1.12 {
                    continue;
                }
                let Some([end, _]) =
                    self.camera
                        .project(route.at(1.5).to_array(), self.lens[0], self.lens[1])
                else {
                    continue;
                };
                let overlap = others.iter().any(|other| {
                    (1..=15).any(|step| {
                        let age = step as f32 * 0.16;
                        let a = route.distance_at(age);
                        let b = other.distance_at(age);
                        a < route.distance
                            && b < other.distance
                            && horizontal(route.at(a) - other.at(b)) < radius + 0.24
                    })
                });
                // Keep the hound's full silhouette clear of the central
                // initiative throw as it accelerates toward the edge.
                let dice_lane = kind == Animal::Dog
                    && [0., 0.45, 0.9].into_iter().any(|d| {
                        self.camera
                            .project(route.at(d).to_array(), self.lens[0], self.lens[1])
                            .is_some_and(|[x, y]| {
                                (x - 0.14).abs() < 0.18 && (y + 0.10).abs() < 0.17
                            })
                    });
                if overlap {
                    continue;
                }
                let separation = others
                    .iter()
                    .map(|r| horizontal(start - r.start))
                    .fold(2.25, f32::min);
                let parallel = others
                    .iter()
                    .map(|r| r.direction.dot(route.direction))
                    .fold(-1., f32::max);
                let merit = route.distance.min(4.5) * 0.43
                    - if hidden { 3. } else { 0. }
                    - (parallel - 0.52).max(0.) * 1.55
                    - (u - side).abs() * 2.45
                    - (v - preferred_y).abs() * 1.55
                    + (end - u).abs().min(0.42) * 1.7
                    + separation * 0.81
                    - turn.abs() * 0.20
                    - if dice_lane { 2.0 } else { 0. };
                if merit > score {
                    score = merit;
                    best = Some(route);
                }
            }
        }
        best
    }
}

#[derive(Default)]
pub(crate) struct Wildlife {
    waiting: bool,
    started_ms: Option<f64>,
    routes: Vec<Route>,
    old: Vec<Vertex>,
}

impl Wildlife {
    /// Gate both the escape and its spatial sounds before routes are built.
    pub fn begin_encounter(&mut self, opening: bool, scene: Option<&crate::wire::SceneView>) {
        self.reset(opening && scene.is_some_and(|scene| scene.outdoors));
    }

    fn reset(&mut self, opening: bool) {
        self.waiting = opening;
        self.started_ms = None;
        self.routes.clear();
    }

    pub fn active(&self) -> bool {
        self.started_ms.is_some()
    }

    pub fn ready(&self, before_call: bool) -> bool {
        self.waiting && !before_call
    }

    pub fn scatter(
        &mut self,
        now_ms: f64,
        grid: &GridView,
        feet: &[(Vec3, f32)],
        camera: Pose,
        lens: [f32; 2],
    ) -> Vec<Play> {
        self.waiting = false;
        if feet.is_empty() {
            return Vec::new();
        }
        let centre =
            feet.iter().fold(Vec3::ZERO, |sum, (point, _)| sum + *point) * (1. / feet.len() as f32);
        let yard = Yard {
            scenery: crate::follow::Scenery::of(grid),
            grid,
            feet,
            centre,
            camera,
            lens,
        };
        let mut seed = ScatterSeed(((now_ms * 1000.) as u32 ^ 0x94d0_49bb).max(1));
        let mirror = if seed.unit() < 0.5 { -1. } else { 1. };
        for (kind, delay, side) in CAST {
            let delay = delay * (0.71 + 0.67 * seed.unit());
            let side = (side * 1.85 * mirror + (seed.unit() - 0.5) * 0.60).clamp(-0.71, 0.63);
            if let Some(route) = yard.route(kind, delay, side, &self.routes, &mut seed) {
                self.routes.push(route);
            }
        }
        self.started_ms = Some(now_ms);
        [
            (Animal::Bird, "bird_chirp", -0.5),
            (Animal::Dog, "church_dog", -8.0),
        ]
        .into_iter()
        .filter_map(|(kind, sound, gain_db)| {
            let route = self.routes.iter().find(|r| r.kind == kind)?;
            Some(Play {
                sound: sound.into(),
                at_ms: now_ms + f64::from(route.delay) * 1000.,
                anchor: Anchor::Point(route.start.to_array()),
                gain_db,
                seq: None,
                cause: "initiative_wildlife",
                visual: true,
            })
        })
        .collect()
    }

    pub fn draw(
        &mut self,
        grid: &GridView,
        now_ms: f64,
        previous_ms: f64,
        sun: [f32; 3],
        out: &mut Vec<Vertex>,
        previous: &mut Vec<[f32; 3]>,
    ) {
        let Some(started) = self.started_ms else {
            return;
        };
        let age = ((now_ms - started) * 0.001) as f32;
        let before = ((previous_ms - started) * 0.001).max(0.) as f32;
        let mut remains = false;
        for route in &self.routes {
            if route.distance_at(age) >= route.distance {
                continue;
            }
            remains = true;
            self.old.clear();
            let first = out.len();
            mesh::draw(route, grid, before, sun, &mut self.old);
            mesh::draw(route, grid, age, sun, out);
            debug_assert_eq!(out.len() - first, self.old.len());
            previous.extend(self.old.iter().map(|v| [v[0], v[1], v[2]]));
        }
        if !remains {
            self.started_ms = None;
            self.routes.clear();
            self.old = Vec::new();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::GridSource;

    #[test]
    fn only_outdoor_openings_schedule_an_escape() {
        let outdoor = serde_json::from_str(r#"{"scene_id":"woods","outdoors":true}"#).unwrap();
        let hall = serde_json::from_str(r#"{"scene_id":"hall","outdoors":false}"#).unwrap();
        let legacy = serde_json::from_str(r#"{"scene_id":"unclassified"}"#).unwrap();
        let mut flock = Wildlife::default();
        for indoor in [Some(&hall), Some(&legacy), None] {
            flock.begin_encounter(true, Some(&outdoor));
            assert!(flock.ready(false));
            flock.begin_encounter(true, indoor);
            assert!(!flock.ready(false));
            assert!(!flock.active());
        }
        flock.begin_encounter(false, Some(&outdoor));
        assert!(!flock.ready(false));
    }

    fn court() -> GridView {
        GridView {
            cols: 10,
            rows: 10,
            square_m: 1.524,
            origin_m: [-7.62, 0., -7.62],
            heights: vec![Some(0.); 100],
            walls: vec![],
            source: GridSource::Voxels,
            drape_cm: vec![],
        }
    }

    fn view() -> Pose {
        Pose {
            target: [0., 0.5, 0.],
            distance_m: 11.,
            yaw: 0.,
            pitch: 0.51,
        }
    }

    #[test]
    fn a_fresh_call_scatter_is_spatial_stops_at_pause_and_clears_after_the_escape() {
        let grid = court();
        let mut flock = Wildlife::default();
        flock.reset(false);
        assert!(!flock.ready(false));
        flock.reset(true);
        assert!(!flock.ready(true));
        assert!(flock.ready(false));
        let feet = [
            (Vec3::new(-1., 0., -2.5), 0.57),
            (Vec3::new(1., 0., 2.5), 0.57),
        ];
        let sounds = flock.scatter(100., &grid, &feet, view(), [0.7, 1.777]);
        assert_eq!(flock.routes.len(), CAST.len());
        assert_eq!(sounds.len(), 2);
        assert!(
            sounds
                .iter()
                .all(|cue| matches!(cue.anchor, Anchor::Point(_)))
        );
        assert!(sounds[0].at_ms < sounds[1].at_ms);
        assert!(!flock.ready(false));
        assert!(flock.active());
        let mut current = Vec::new();
        let mut previous = Vec::new();
        for ms in [420., 460., 460., 6000.] {
            let then = if ms == 420. { 200. } else { 460. };
            current.clear();
            previous.clear();
            flock.draw(&grid, ms, then, [0., 1., 0.], &mut current, &mut previous);
            assert_eq!(current.len(), previous.len());
            assert!(current.iter().flatten().all(|v| v.is_finite()));
            if ms < 6000. {
                assert!(!current.is_empty());
                let moved = current.iter().zip(&previous).any(|(v, p)| v[..3] != p[..]);
                assert_eq!(moved, then != ms);
            }
        }
        assert!(current.is_empty() && !flock.active() && !flock.ready(false));
        flock.reset(true);
        assert!(flock.ready(false));
    }

    #[test]
    fn the_call_varies_routes_but_replays_the_same_paths_within_a_throw() {
        let grid = court();
        let feet = [
            (Vec3::new(-1., 0., -2.5), 0.57),
            (Vec3::new(1., 0., 2.5), 0.57),
        ];
        let launch = |ms| {
            let mut flock = Wildlife::default();
            flock.reset(true);
            flock.scatter(ms, &grid, &feet, view(), [0.7, 1.777]);
            flock.routes
        };
        for ms in [100., 1800., 5540., 9456.] {
            let routes = launch(ms);
            let repeat = launch(ms);
            let other = launch(ms + 43.);
            assert_eq!(routes.len(), CAST.len());
            assert!(horizontal(routes[0].start - other[0].start) > 0.25);
            assert!(routes.iter().any(|r| horizontal(r.start) > 2.75));
            for (i, r) in routes.iter().enumerate() {
                assert_eq!(r.at(0.72), repeat[i].at(0.72));
                for earlier in &routes[..i] {
                    assert!(horizontal(r.start - earlier.start) > 0.5);
                }
                for step in 0..24 {
                    let d = r.distance * step as f32 / 24.;
                    let tangent = (r.at(d + 0.002) - r.at(d)).normalized().unwrap();
                    assert!(tangent.dot(r.facing(d)) > 0.999);
                }
            }
        }
    }

    #[test]
    fn a_blocked_court_has_no_routes_or_sounds() {
        let mut grid = court();
        grid.heights.fill(None);
        let mut flock = Wildlife::default();
        flock.reset(true);
        assert!(
            flock
                .scatter(0., &grid, &[(Vec3::ZERO, 0.5)], view(), [0.7, 1.777])
                .is_empty()
        );
        assert!(flock.routes.is_empty());
    }

    #[test]
    fn runners_turn_out_of_view_before_crossing_a_wall() {
        let mut grid = court();
        grid.walls.push([5, 5, 6, 5]);
        let yard = Yard {
            scenery: crate::follow::Scenery::of(&grid),
            grid: &grid,
            feet: &[],
            centre: Vec3::ZERO,
            camera: view(),
            lens: [0.7, 1.777],
        };
        let route = Route {
            kind: Animal::Dog,
            start: Vec3::new(0.1, 0., 0.2),
            direction: Vec3::new(1., 0., 0.),
            distance: 0.,
            delay: 0.,
            bend: 0.,
            stride: 1.,
        };
        assert!(yard.length(&route, 0.3) < 1.4);
    }
}

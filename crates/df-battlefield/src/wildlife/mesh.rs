//! The four embedded skins are baked in development/build-battle-wildlife.py.
//! Bind coordinates keep fur and wing joints attached through each stride.
use std::cell::RefCell;
use std::f32::consts::TAU;
use std::sync::OnceLock;

use df_rig::Vec3;

use super::{Animal, GridView, Route, Vertex, surface};

struct Model {
    vertices: Vec<(Vec3, Vec3, Vec3)>,
    indices: Vec<u16>,
}

fn model(kind: Animal) -> &'static Model {
    static HOUND: OnceLock<Model> = OnceLock::new();
    static TABBY: OnceLock<Model> = OnceLock::new();
    static RAT: OnceLock<Model> = OnceLock::new();
    static ROOK: OnceLock<Model> = OnceLock::new();
    let (store, bytes): (_, &[u8]) = match kind {
        Animal::Dog => (
            &HOUND,
            include_bytes!("../../../../assets/battle/models/wildlife/hound.mesh"),
        ),
        Animal::Cat => (
            &TABBY,
            include_bytes!("../../../../assets/battle/models/wildlife/tabby.mesh"),
        ),
        Animal::Rat => (
            &RAT,
            include_bytes!("../../../../assets/battle/models/wildlife/rat.mesh"),
        ),
        Animal::Bird => (
            &ROOK,
            include_bytes!("../../../../assets/battle/models/wildlife/rook.mesh"),
        ),
    };
    store.get_or_init(|| {
        let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        let (body, triangles) = bytes[4..].split_at(count * 12);
        let vertices = body
            .as_chunks::<12>()
            .0
            .iter()
            .map(|v| {
                let p = std::array::from_fn(|i| {
                    f32::from(i16::from_le_bytes([v[2 * i], v[2 * i + 1]])) * 0.0001
                });
                let normal = std::array::from_fn(|i| f32::from(v[i + 6] as i8) / 126.);
                let coat = std::array::from_fn(|i| f32::from(v[i + 9]) / 255.);
                (
                    Vec3::from_array(p),
                    Vec3::from_array(normal),
                    Vec3::from_array(coat),
                )
            })
            .collect();
        let indices = triangles
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| u16::from_le_bytes(*v))
            .collect();
        Model { vertices, indices }
    })
}

fn ramp(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

struct Gait {
    kind: Animal,
    phase: f32,
    motion: f32,
    height: f32,
}

impl Gait {
    fn wing(&self, mut p: Vec3, mut n: Vec3) -> (Vec3, Vec3) {
        let span = (p.x.abs() - 0.063).max(0.);
        let fold = ramp(span * 7.);
        let flap = self.phase - fold * 0.52;
        let angle = (1.15 * flap.cos() + 0.16) * self.motion + (1. - self.motion) * 1.16;
        let (sin, cos) = angle.sin_cos();
        let side = p.x.signum();
        p.x += side * span * (cos - 1.);
        p.y += span * sin;
        p.z -= span * (0.37 - self.motion * 0.29) + 0.025 * fold * flap.sin();
        p.y += 0.027 * self.phase.sin() * self.motion;
        n = n.lerp(
            Vec3::new(
                n.x * cos - side * n.y * sin,
                n.y * cos + side * n.x * sin,
                n.z,
            ),
            fold,
        );
        (p, n)
    }

    fn bound(&self, mut p: Vec3) -> Vec3 {
        let tail = ramp((-p.z - 0.272) * 9.);
        let head = ramp((p.z - 0.119) * 5.) * ramp((p.y - self.height * 0.65) * 10.);
        let leg =
            ramp((self.height - p.y) / self.height) * ramp((p.z.abs() - 0.043) * 14.) * (1. - tail);
        let beat = self.phase + 0.56 * p.x.signum() + if p.z < 0. { 2.7 } else { 0. };
        let (swing, lift) = beat.sin_cos();
        let gathering = self.phase.cos() * self.motion;
        if self.kind == Animal::Dog {
            let ear = ramp((p.x.abs() - 0.077) * 33.)
                * ramp((p.z - 0.19) * 20.)
                * ramp((p.y - 0.32) * 20.);
            p.x += ear * p.x.signum() * 0.025 * (1. + gathering) * self.motion;
            p.z -= ear * self.motion * (0.025 + 0.021 * self.phase.sin());
        }
        p.x += (0.108 * tail * (self.phase * 0.57 + p.z * 5.).sin() + 0.018 * head * gathering)
            * self.motion;
        p.y += 0.036 * tail * (self.phase + p.z * 3.).sin() * self.motion;
        p.y += 0.034 * (1. - leg) * (0.5 + 0.5 * gathering) * self.motion;
        p.y += leg * lift.max(0.) * self.motion * self.height * 0.33;
        p.y += head * ramp((p.y - self.height - 0.145) * 18.) * 0.024 * gathering;
        p.z += leg * swing * self.height * 0.68 * self.motion + p.z * 0.074 * gathering;
        p
    }
}

fn shadow(out: &mut Vec<Vertex>, origin: Vec3, side: Vec3, forward: Vec3, alpha: f32) {
    let centre = origin + Vec3::UP * 0.019;
    let edge = |i: usize| {
        let (s, c) = (TAU * i as f32 / 12.).sin_cos();
        let p = centre + side * (s * 0.196) + forward * (c * 0.386);
        [p.x, p.y, p.z, 0.018, 0.012, 0.007, 0.]
    };
    for i in 0..12 {
        out.extend([
            [
                centre.x,
                centre.y,
                centre.z,
                0.016,
                0.012,
                0.008,
                alpha * 0.62,
            ],
            edge(i),
            edge(i + 1),
        ]);
    }
}

pub(super) fn draw(route: &Route, grid: &GridView, age: f32, sun: [f32; 3], out: &mut Vec<Vertex>) {
    let elapsed = (age - route.delay).max(0.);
    let distance = route.distance_at(age);
    let (scale, hz) = match route.kind {
        Animal::Dog => (1.16, 3.6),
        Animal::Cat => (0.79, 4.55),
        Animal::Rat => (0.44, 6.7),
        Animal::Bird => (0.98, 4.35 + route.delay * 4.),
    };
    let gait = Gait {
        kind: route.kind,
        phase: (elapsed * hz * route.stride + route.delay * 2.3) * TAU,
        motion: ramp(elapsed * 7.),
        height: if route.kind == Animal::Rat {
            0.18
        } else {
            0.29
        },
    };
    let forward = route.facing(distance);
    let side = Vec3::UP.cross(forward);
    let mut origin = route.at(distance);
    let flight = if route.kind == Animal::Bird {
        // Take off steeply, then flatten into a faster outward flight.
        let climb = 1.9 + route.delay * 2.7;
        climb * (elapsed * 0.55 + 0.25 * (1. - (-elapsed * 2.5).exp()))
    } else {
        0.
    };
    if flight < 0.95 {
        origin.y = surface(grid, origin.x, origin.z).unwrap_or(origin.y);
    }
    let alpha = ramp(age * 10.) * ramp((route.distance - distance) * 1.9);
    shadow(
        out,
        origin,
        side * scale,
        forward * scale,
        alpha * ramp(1. - flight * 1.25),
    );
    origin.y += flight + 0.012;
    let sun = Vec3::from_array(sun);
    let mesh = model(route.kind);
    thread_local! {
        static CACHE: RefCell<Vec<Vertex>> = const { RefCell::new(Vec::new()) };
    }
    CACHE.with(|cache| {
        let mut vertices = cache.borrow_mut();
        vertices.clear();
        vertices.extend(mesh.vertices.iter().map(|&(bind, normal, colour)| {
            let (p, n) = if gait.kind == Animal::Bird {
                gait.wing(bind, normal)
            } else {
                (gait.bound(bind), normal)
            };
            let bank = if route.kind == Animal::Bird {
                1.65
            } else {
                0.55
            };
            let tilt = bank * route.bend * gait.motion;
            let place =
                |v: Vec3| side * (v.x + v.y * tilt) + Vec3::UP * (v.y - v.x * tilt) + forward * v.z;
            let world = origin + place(p) * scale;
            let light = 0.39 + n.y * 0.19 + place(n).dot(sun).max(0.) * 1.09;
            let tint = colour * light;
            let uv = bind.to_array().map(|v| ((v + 1.) * 211.) as u32 & 255);
            let strand = if alpha >= 1. {
                2. + (uv[0] | uv[1] << 8 | uv[2] << 16) as f32
            } else {
                alpha
            };
            [world.x, world.y, world.z, tint.x, tint.y, tint.z, strand]
        }));
        out.extend(mesh.indices.iter().map(|&i| vertices[usize::from(i)]));
    });
}

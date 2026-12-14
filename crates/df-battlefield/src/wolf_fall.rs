//! Articulated fall for the unrigged quadruped. A rigid trunk, neck, tail and
//! four legs are resolved against scan heights on a fixed clock. Poses remain
//! in animal space so a turning camera cannot drag the body around.
use super::{Point, ease};
use df_rig::Vec3 as V;
const N: usize = 16;
const DT: f32 = 1. / 120.;
const REST: [V; N] = [
    V::new(-0.108, 0.58, 0.26),
    V::new(0.108, 0.58, 0.26),
    V::new(-0.108, 0.58, -0.32),
    V::new(0.108, 0.58, -0.32),
    V::new(0., 0.74, 0.02),
    V::new(0., 0.415, 0.04),
    V::new(0., 0.865, 0.558),
    V::new(0., 0.28, -0.85),
    V::new(-0.108, 0.048, 0.31),
    V::new(0.108, 0.048, 0.31),
    V::new(-0.108, 0.048, -0.37),
    V::new(0.108, 0.048, -0.37),
    // Forelimb elbows and hind stifles bend in opposite directions.
    V::new(-0.108, 0.342, 0.204),
    V::new(0.108, 0.342, 0.204),
    V::new(-0.108, 0.328, -0.236),
    V::new(0.108, 0.328, -0.236),
];
const RAD: [f32; N] = [
    0.085, 0.085, 0.073, 0.073, 0.074, 0.062, 0.15, 0.062, 0.048, 0.048, 0.048, 0.048, 0.059,
    0.059, 0.072, 0.072,
];
const MASS_INV: [f32; N] = [
    1., 1., 1., 1., 1., 1., 1.65, 5., 4., 4., 4., 4., 2.5, 2.5, 2.5, 2.5,
];

#[derive(Clone, Copy)]
pub(crate) struct Skin {
    origin: V,
    axes: [V; 3],
    delta: [V; N - 6],
    pub weight: f32,
}
impl Skin {
    pub fn direction(&self, [x, y, z]: Point) -> Point {
        (self.axes[0] * x + self.axes[1] * y + self.axes[2] * z).to_array()
    }

    fn rigid(&self, p: V) -> V {
        self.origin + V::from_array(self.direction(p.to_array()))
    }

    pub(super) fn deform(&self, point: Point, v: &super::CoatVertex) -> Point {
        let p = V::from_array(point);
        let leg = usize::from(p.x > 0.) + 2 * usize::from(p.z < 0.);
        let joint = REST[12 + leg].y;
        let below = ((joint - p.y) / (joint - REST[8 + leg].y)).clamp(0., 1.);
        let limb = self.delta[6 + leg].lerp(self.delta[2 + leg], below);
        let offset = limb * v.leg + self.delta[0] * v.head + self.delta[1] * v.tail;
        let mut q = self.rigid(p) + offset;
        q.y = q.y.max(0.002);
        q.to_array()
    }
    fn new(p: [V; N], weight: f32) -> Self {
        let y = (p[4] - p[5]).normalized().unwrap_or(V::UP);
        let z = (p[0] + p[1] - p[2] - p[3])
            .normalized()
            .unwrap_or(V::new(0., 0., 1.));
        let x = y.cross(z).normalized().unwrap_or(V::new(1., 0., 0.));
        let mut skin = Self {
            origin: V::ZERO,
            axes: [x, z.cross(x), z],
            delta: [V::ZERO; N - 6],
            weight,
        };
        skin.origin = p[0] - skin.rigid(REST[0]);
        skin.delta = std::array::from_fn(|j| p[6 + j] - skin.rigid(REST[6 + j]));
        skin
    }
}

#[derive(Default)]
pub(crate) struct Fall {
    dodge_ms: Option<f64>,
    recoil_ms: Option<f64>,
    chain: Option<Chain>,
    #[cfg(target_arch = "wasm32")]
    last: Option<Skin>,
    recovering: f32,
    last_ms: Option<f64>,
}
struct Chain {
    nodes: [V; N],
    old: [V; N],
    ticks: usize,
    budget: f32,
}
impl Chain {
    fn new(sign: f32) -> Self {
        let old = REST.map(|p| p - V::new(-sign * (p.y - 0.5) * 5.2, 0.07, 0.15 * p.x) * DT);
        Self {
            nodes: REST,
            old,
            ticks: 0,
            budget: 0.,
        }
    }
    fn step(&mut self, ground: &impl Fn(V) -> f32) {
        let before = self.nodes;
        let p = &mut self.nodes;
        for (point, old) in p.iter_mut().zip(self.old) {
            let vel = (*point - old) * 0.985;
            *point = *point + vel - V::UP * (9.81 * DT * DT);
        }
        self.old = before;
        let floors: [f32; N] = std::array::from_fn(|i| ground(p[i]) + RAD[i]);
        // The weight-bearing limbs fold after the trunk drops. Retain segment
        // lengths, but let the two sides come to rest at different angles.
        let fold = ease((self.ticks as f32 - 13.) / 47.);
        // Change the rest angles with internal distance constraints only.
        // Driving the paws directly would transfer spurious momentum to the trunk.
        let mut rest = REST;
        for j in 0..4 {
            let tuck = [0.22, 1.22, 1.12, 0.44][j];
            let sign = if j < 2 { 1. } else { -1. };
            let upper = (REST[j] - REST[j + 12]).length();
            let lower = (REST[j + 12] - REST[j + 8]).length();
            let knee = REST[j]
                + V::new(0., -0.225 + 0.11 * tuck, -sign * (0.115 + 0.105 * tuck))
                    .normalized()
                    .unwrap()
                    * upper;
            let paw = knee
                + V::new(0., -0.26 + 0.12 * tuck, sign * (0.10 + 0.31 * tuck))
                    .normalized()
                    .unwrap()
                    * lower;
            rest[j + 12] = REST[j + 12].lerp(knee, fold);
            rest[j + 8] = REST[j + 8].lerp(paw, fold);
        }
        for _ in 0..8 {
            let mut enforce = |a: usize, b: usize, stiffness: f32| {
                let d = p[b] - p[a];
                let dist = d.length().max(0.0001);
                let adjust = d
                    * ((dist - (rest[b] - rest[a]).length()) / dist * stiffness
                        / (MASS_INV[a] + MASS_INV[b]));
                p[a] = p[a] + adjust * MASS_INV[a];
                p[b] = p[b] - adjust * MASS_INV[b];
            };
            for a in 0..6 {
                for b in (a + 1)..6 {
                    enforce(a, b, 1.);
                }
            }
            for a in [0, 1, 4] {
                enforce(a, 6, 0.58);
            }
            for a in [2, 3, 5] {
                enforce(a, 7, 0.12);
            }
            for j in 0..4 {
                enforce(j, j + 12, 0.9);
                enforce(j + 12, j + 8, 0.88);
                enforce(j ^ 1, j + 12, 0.23);
                enforce(j ^ 2, j + 12, 0.22);
                enforce(j, j + 8, 0.65);
                enforce(j ^ 1, j + 8, 0.16);
                enforce(j ^ 2, j + 8, 0.32);
                enforce(5, j + 8, 0.13);
            }
            for i in 0..N {
                p[i].y = p[i].y.max(floors[i]);
            }
        }
        for i in 0..N {
            if p[i].y <= floors[i] + 0.001 {
                let slip = (p[i] - before[i]) * 0.54;
                self.old[i] = V::new(
                    p[i].x - slip.x,
                    p[i].y + slip.y.min(0.) * 0.14,
                    p[i].z - slip.z,
                );
            }
        }
        self.ticks += 1;
    }
}

impl Fall {
    pub fn evade(&mut self, contact_ms: f64) {
        self.dodge_ms = Some(contact_ms);
    }

    pub fn recoil(&mut self, contact_ms: f64) {
        self.recoil_ms = Some(contact_ms);
    }

    fn flinch(&self, ms: f64, sign: f32) -> Option<Skin> {
        let t = (ms - self.recoil_ms?) as f32;
        if !(0.0..670.0).contains(&t) {
            return None;
        }
        // Fast compression and a slower return. Keep all four paws on their marks.
        let force = ease(t / 108.) * (1. - ease((t - 108.) / 562.));
        let mut pose = Skin::new(REST, 0.);
        pose.origin = V::new(sign * 0.062, -0.14, -0.185) * force;
        // Keep the planted paws, but make the muzzle break the line of
        // contact before the weight returns to the front legs.
        pose.delta[0] = V::new(sign * 0.175, -0.04, -0.092) * force;
        pose.delta[1] = V::new(-sign * 0.15, -0.035, 0.) * force;
        for j in 0..4 {
            pose.delta[2 + j] = pose.origin * -1.;
            pose.delta[6 + j] =
                pose.origin * -0.5 + V::new(0., 0., if j < 2 { -0.06 } else { 0.06 }) * force;
        }
        Some(pose)
    }

    // Hind paws stay planted. The forequarters pivot back, then recover.
    fn dodge(&self, ms: f64) -> Option<Skin> {
        let dt = (ms - self.dodge_ms?) as f32;
        if !(-235.0..490.0).contains(&dt) {
            return None;
        }
        let lift = ease((dt + 235.) / 205.) * (1. - ease((dt - 30.) / 460.));
        let mut pose = Skin::new(REST, 0.);
        let (s, c) = (0.26 * lift).sin_cos();
        pose.axes = [V::new(c, 0., -s), V::UP, V::new(s, 0., c)];
        let hip = V::new(0., 0., -0.34);
        pose.origin = hip - pose.rigid(hip) - V::new(0., 0.042, 0.105) * lift;
        pose.delta[0] = V::new(0.07, -0.072, -0.08) * lift;
        pose.delta[1] = V::new(0.12, 0.05, 0.) * lift;
        for j in 0..4 {
            let rest = REST[j + 8];
            let toe = if j < 2 {
                V::new(
                    0.,
                    0.042 * lift + 0.052 * (std::f32::consts::PI * lift).sin(),
                    0.,
                )
            } else {
                rest - pose.rigid(rest)
            };
            pose.delta[2 + j] = toe;
            pose.delta[6 + j] = toe * 0.48;
        }
        Some(pose)
    }
    #[cfg(target_arch = "wasm32")]
    pub fn crown(&self) -> V {
        let rest = REST[6];
        self.last
            .map_or(rest, |skin| skin.rigid(rest) + skin.delta[0])
            + V::UP * 0.24
    }

    #[cfg(target_arch = "wasm32")]
    pub fn chest(&self) -> (V, df_rig::Quat) {
        let rest = V::new(0., 0.55, 0.16);
        self.last.map_or((rest, df_rig::Quat::IDENTITY), |skin| {
            let [x, y, z] = skin.axes;
            (skin.rigid(rest), df_rig::Quat::from_basis(x, y, z))
        })
    }

    #[cfg(target_arch = "wasm32")]
    pub fn pair(
        &mut self,
        ms: f64,
        down: bool,
        sign: f32,
        ground: impl Fn(V) -> f32,
    ) -> (Option<Skin>, Option<Skin>) {
        let current = self.sample(ms, down, sign, ground);
        (current, std::mem::replace(&mut self.last, current))
    }
    pub fn sample(
        &mut self,
        ms: f64,
        down: bool,
        sign: f32,
        ground: impl Fn(V) -> f32,
    ) -> Option<Skin> {
        let previous = self.last_ms.replace(ms);
        let dt = previous.map_or(0., |last| ((ms - last) * 0.001).clamp(0., 0.12) as f32);
        if down {
            let chain = self.chain.get_or_insert_with(|| Chain::new(sign));
            chain.budget += if previous.is_none() { 2. } else { dt };
            while chain.ticks < 200 && chain.budget >= DT {
                chain.step(&ground);
                chain.budget -= DT;
            }
            self.recovering = 0.;
        } else if self.chain.is_some() {
            self.recovering += dt / 0.69;
            if self.recovering >= 1. {
                self.chain = None;
            }
        }
        if self.chain.is_none() {
            return self.flinch(ms, sign).or_else(|| self.dodge(ms));
        }
        self.chain.as_ref().map(|c| {
            let blend = ease(self.recovering);
            let nodes = std::array::from_fn(|i| c.nodes[i].lerp(REST[i], blend));
            Skin::new(nodes, (1. - blend) * ease(c.ticks as f32 / 23.))
        })
    }
}

#[test]
fn dodge_withdraws_the_muzzle_then_returns() {
    let mut wolf = Fall::default();
    wolf.evade(500.);
    let muzzle = REST[6];
    let moving = wolf.sample(500., false, 1., |_| 0.).unwrap();
    assert!(moving.rigid(muzzle).z < muzzle.z - 0.08);
    assert!(wolf.sample(1000., false, 1., |_| 0.).is_none());
}

#[test]
fn impact_compresses_the_shoulders_after_contact_and_keeps_paws_planted() {
    let mut wolf = Fall::default();
    wolf.recoil(1000.);
    assert!(wolf.sample(999., false, 1., |_| 0.).is_none());
    let pose = wolf.sample(1108., false, 1., |_| 0.).unwrap();
    assert!(pose.rigid(REST[0]).z < REST[0].z - 0.12);
    for j in 0..4 {
        let paw = REST[j + 8];
        assert!((pose.rigid(paw) + pose.delta[2 + j] - paw).length() < 1e-5);
    }
    assert!(wolf.sample(1700., false, 1., |_| 0.).is_none());
}

#[test]
fn falls_on_either_side_sleep_and_recover() {
    for sign in [-1., 1.] {
        let mut state = Fall::default();
        assert!(state.sample(0., false, sign, |_| 0.).is_none());
        for i in 1..=60 {
            let skin = state
                .sample(f64::from(i) * 33., true, sign, |_| 0.)
                .unwrap();
            let centre = skin.rigid(V::new(0., 0.58, 0.));
            assert!(centre.y.is_finite() && centre.y > 0.12);
            if i == 60 {
                assert!(centre.y < 0.28, "height {}", centre.y);
            }
        }
        let chain = state.chain.as_ref().unwrap();
        assert_eq!(chain.ticks, 200);
        let p = &chain.nodes;
        assert!(p[0].length() < 1.2);
        assert!(((p[0] - p[8]).length() - (p[1] - p[9]).length()).abs() > 0.055);
        for j in 0..4 {
            assert!(
                ((p[j] - p[j + 12]).length() - (REST[j] - REST[j + 12]).length()).abs() < 0.035
            );
            assert!(p[8 + j].y >= RAD[8 + j]);
        }
        for i in 61..=85 {
            let _ = state.sample(f64::from(i) * 33., false, sign, |_| 0.);
        }
        assert!(state.chain.is_none());
    }
}

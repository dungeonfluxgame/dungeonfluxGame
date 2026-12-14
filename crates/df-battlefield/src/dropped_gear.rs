//! The exact rendered hand prop becomes a free rigid body on a zero-HP collapse or death. Its slot
//! owns both states, so an attachment and a floor copy can never coexist.
use df_rig::{Mat4, Quat, Transform, Vec3, WeaponClass, WeaponSocket};

use crate::{battle_fall::Floor, figures::Pose};

const STEP: f32 = 1.0 / 120.0;
const GRAVITY: f32 = 9.81;
const SKIN: f32 = 0.009;
const X: Vec3 = Vec3::new(1., 0., 0.);
const Z: Vec3 = Vec3::new(0., 0., 1.);

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Hands {
    #[default]
    Holding,
    Empty,
}

impl Hands {
    /// The rules drop held items on a zero-HP collapse. Keep a single drop
    /// through subsequent death or healing until the get-up has finished.
    pub(crate) fn next(self, pose: Pose, zero_hp: bool, recovering: bool) -> Self {
        match pose {
            Pose::Dead => Self::Empty,
            Pose::Down if zero_hp => Self::Empty,
            Pose::Standing if !recovering => Self::Holding,
            _ => self,
        }
    }

    pub(crate) fn released(self, socket: WeaponSocket) -> bool {
        self == Self::Empty && matches!(socket, WeaponSocket::LeftHand | WeaponSocket::RightHand)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Material {
    Metal,
    Wood,
    Focus,
}

impl Material {
    pub fn for_item(id: &str, class: WeaponClass) -> Self {
        match (id, class) {
            ("club" | "greatclub" | "sling" | "whip" | "quarterstaff" | "spellbook", _)
            | (_, WeaponClass::Bow | WeaponClass::Crossbow | WeaponClass::Staff) => Self::Wood,
            (_, WeaponClass::Wand) => Self::Focus,
            _ => Self::Metal,
        }
    }
}

/// One reduced contact hull per streamed mesh. Sample the actual extremes
/// along axes, diagonals and corners, including curved and off-axis heads.
pub(crate) struct Shape {
    points: Vec<Vec3>,
    centre: Vec3,
    size: Vec3,
}

impl Shape {
    /// A back sling slides off the shoulder when trapped beneath the
    /// torso. Use the posed shoulder span as the displacement scale. Test
    /// all support points, including wide limbs outside the long axis.
    pub fn rest_sling(
        &self,
        mut frame: df_rig::SocketFrame,
        class: WeaponClass,
        scale: f32,
        girth: [f32; 2],
        shoulder: [Vec3; 3],
        floor: &Floor<'_>,
    ) -> df_rig::SocketFrame {
        let [chest, side, head] = shoulder;
        let span = (side - chest).length();
        let Some(lateral) = Vec3::new(side.x - chest.x, 0., side.z - chest.z).normalized() else {
            return frame;
        };
        let room = chest.y - floor.height(chest.x, chest.z);
        if span < 0.01 || room > span * 2.6 {
            return frame;
        }
        let outward = crate::weapons::sling_normal(frame, class);
        let normal = surface_normal(floor, chest);
        let trapped = crate::focus::smoothstep(0.16, 0.78, -outward.dot(normal))
            * (1. - crate::focus::smoothstep(0.74, 2.6, room / span));
        if trapped <= 0. {
            return frame;
        }
        let matrix = crate::weapons::weapon_matrix(frame, scale, girth, class);
        let centre = matrix.transform_point(self.centre);
        let flat = Quat::from_to(outward, -normal);
        let turn = Quat::IDENTITY.slerp(flat, trapped);
        frame.rotation = (turn * frame.rotation).normalized();
        // Keep a short tether to the outside of the shoulder even on the
        // ground. Pivot about the mesh centre, not an off-centre socket.
        // Slide down the ribs as the strap pays out. Ignore the vertical
        // component while the actor is still sitting up.
        let toward_waist = limited(
            Vec3::new(chest.x - head.x, 0., chest.z - head.z),
            span * 1.1,
        );
        let target = chest + lateral * (1.92 * span) + toward_waist;
        let offset = centre.lerp(target, trapped);
        frame.origin = offset + turn.rotate(frame.origin - centre);
        let posed = crate::weapons::weapon_matrix(frame, scale, girth, class);
        let depth = self
            .points
            .iter()
            .map(|&local| {
                let at = posed.transform_point(local);
                floor.height(at.x, at.z) + SKIN - at.y
            })
            .fold(f32::NEG_INFINITY, f32::max);
        if depth.is_finite() {
            frame.origin.y += depth.max(0.) + depth.min(0.) * trapped;
        }
        frame
    }

    pub fn new(positions: &[[f32; 3]]) -> Self {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for p in positions {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        let lo = Vec3::from_array(min);
        let hi = Vec3::from_array(max);
        let centre = (lo + hi) * 0.5;
        let size = hi - lo;
        let inverse = Vec3::from_array(size.to_array().map(|s| 1. / s.max(0.001)));
        let mut points = Vec::new();
        for n in 0..27 {
            if n == 13 {
                continue;
            }
            let axis = Vec3::new(
                (n % 3) as f32 - 1.,
                (n / 3 % 3) as f32 - 1.,
                (n / 9) as f32 - 1.,
            )
            .scaled(inverse);
            let mut high = f32::NEG_INFINITY;
            let mut found = centre;
            for &xyz in positions {
                let p = Vec3::from_array(xyz);
                let score = axis.dot(p);
                if score > high {
                    high = score;
                    found = p;
                }
            }
            if !points.contains(&found) {
                points.push(found);
            }
        }
        Self {
            points,
            centre,
            size,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Impact {
    pub point: Vec3,
    pub speed: f32,
    pub material: Material,
}

#[derive(Clone, Copy)]
struct Sample {
    matrix: Mat4,
    at_ms: f64,
}

/// A slot is observed after every hold adjustment including final nonuniform
/// scale. History survives a prone pose, but never an empty or changed slot.
#[derive(Default)]
pub(crate) struct Slot {
    before: Option<Sample>,
    last: Option<Sample>,
    dropped: Option<Box<Body>>,
}

pub(crate) struct Release<'a> {
    pub fallback: Mat4,
    pub shape: &'a Shape,
    pub material: Material,
    pub floor: &'a Floor<'a>,
    pub base: Vec3,
    pub side: Vec3,
    pub now_ms: f64,
}

impl Slot {
    pub fn hold(&mut self, matrix: Mat4, at_ms: f64) {
        if self.last.is_some_and(|p| p.at_ms < at_ms) {
            self.before = self.last;
        }
        self.last = Some(Sample { matrix, at_ms });
    }

    /// Returning true asks the renderer to discard stale motion vectors.
    pub fn reset_if_needed(&mut self, holding: bool, was_visible: bool, at_ms: f64) -> bool {
        let reset = !was_visible
            || self.last.is_some_and(|p| p.at_ms > at_ms)
            || self
                .dropped
                .as_ref()
                .is_some_and(|b| holding || b.at_ms > at_ms);
        if reset {
            *self = Self::default();
        }
        reset
    }

    /// Sparse contact occlusion follows the hull, including curved props.
    /// Fade the radius to zero while the object is still airborne.
    pub fn contacts(&self, floor: &Floor<'_>, out: &mut Vec<[f32; 4]>) {
        let Some(body) = self.dropped.as_ref() else {
            return;
        };
        let start = out.len();
        // The hull extremes of a long, flat object often cluster around
        // the guard. Spread the same four contact samples along its length.
        if body.face_normal != Vec3::ZERO && body.rotation.rotate(body.long_axis).y.abs() < 0.23 {
            let axis = body.rotation.rotate(body.long_axis);
            let half = body
                .support
                .iter()
                .map(|p| p.dot(body.long_axis).abs())
                .fold(0., f32::max);
            for t in [-0.76, -0.24, 0.24, 0.76] {
                let p = body.position + axis * (half * t);
                let y = floor.height(p.x, p.z);
                let radius = 0.094 * (1. - (p.y - y - SKIN - 0.03).max(0.) / 0.12);
                if radius > 0.012 {
                    out.push([p.x, y, p.z, radius]);
                }
            }
            if out.len() - start == 4 {
                return;
            }
        }
        for &local in &body.support {
            let point = body.position + body.rotation.rotate(local);
            let y = floor.height(point.x, point.z);
            let radius = 0.094 * (1. - (point.y - y - SKIN).max(0.) / 0.14);
            if radius <= 0.012
                || out[start..].iter().any(|p| {
                    (point.x - p[0]).powi(2) + (point.z - p[2]).powi(2) < 0.072_f32.powi(2)
                })
            {
                continue;
            }
            out.push([point.x, y, point.z, radius]);
            if out.len() - start == 4 {
                break;
            }
        }
    }

    pub fn drop_item(&mut self, release: &Release<'_>) -> (Mat4, Option<Impact>) {
        let body = self
            .dropped
            .get_or_insert_with(|| Box::new(Body::new(release, self.before, self.last)));
        let sound = body.advance(release.now_ms, release.floor);
        (body.matrix(), sound)
    }
}

struct Body {
    position: Vec3,
    rotation: Quat,
    scale: Vec3,
    local_centre: Vec3,
    support: Vec<Vec3>,
    long_axis: Vec3,
    // The thinnest direction on long, flat meshes. A round staff has none.
    face_normal: Vec3,
    inverse_inertia: Vec3,
    velocity: Vec3,
    spin: Vec3,
    material: Material,
    at_ms: f64,
    pending: f32,
    age: f32,
    quiet: f32,
    asleep: bool,
    cooldown: f32,
    impacts: u8,
}

fn limited(v: Vec3, max: f32) -> Vec3 {
    v * (max / v.length().max(max))
}

impl Body {
    fn new(release: &Release<'_>, before: Option<Sample>, last: Option<Sample>) -> Self {
        let matrix = last.map_or(release.fallback, |p| p.matrix);
        let scale =
            Vec3::from_array([X, Vec3::UP, Z].map(|axis| matrix.transform_vector(axis).length()));
        let shape = release.shape;
        let size = shape.size.scaled(scale);
        // Only slender shapes can balance implausibly on a narrow end.
        // Classify after the rig and attachment scales have both been applied.
        let long_axis = if size.x > 2.25 * size.y.max(size.z) {
            X
        } else if size.y > 2.25 * size.x.max(size.z) {
            Vec3::UP
        } else if size.z > 2.25 * size.x.max(size.y) {
            Z
        } else {
            Vec3::ZERO
        };
        let (thin, other) = if size.x < size.y && size.x < size.z {
            (X, size.y.min(size.z))
        } else if size.y < size.z {
            (Vec3::UP, size.x.min(size.z))
        } else {
            (Z, size.x.min(size.y))
        };
        let face_normal = if long_axis != Vec3::ZERO && size.dot(thin) * 1.65 < other {
            thin
        } else {
            Vec3::ZERO
        };
        let squared = size.scaled(size);
        let inverse_inertia = Vec3::from_array(
            [
                squared.y + squared.z,
                squared.x + squared.z,
                squared.x + squared.y,
            ]
            .map(|i| 12. / i.max(0.012)),
        );
        let mut rotation = matrix.rotation_quat();
        let mut position = matrix.transform_point(shape.centre);
        let mut velocity = Vec3::ZERO;
        let mut spin = Vec3::ZERO;
        if let Some(last) = last {
            if let Some(earlier) = before {
                let dt = ((last.at_ms - earlier.at_ms) * 0.001) as f32;
                if (0.002..0.18).contains(&dt) {
                    velocity = limited(
                        (position - earlier.matrix.transform_point(shape.centre)) * (1. / dt),
                        2.1,
                    );
                    let dq = (rotation * earlier.matrix.rotation_quat().inverse()).normalized();
                    let axis = Vec3::new(dq.x, dq.y, dq.z);
                    spin = limited(axis * (2. * dq.w.signum() / dt), 6.);
                }
            }
            // The fingers release away from the falling torso. Do not launch
            // a previously downed figure's prop a second time.
            let above = position.y - release.floor.height(position.x, position.z);
            let share = ((above - 0.08) / 0.48).clamp(0., 1.);
            let offset = position - release.base;
            let out = (release.side * 0.5 + Vec3::new(offset.x, 0., offset.z))
                .normalized()
                .unwrap_or(release.side);
            velocity = velocity + out * (1.16 * share);
            if long_axis == Vec3::ZERO {
                spin = spin + out.cross(Vec3::UP) * (4.3 * share) + out * (1.9 * share);
            } else {
                // Bias the release roll in the direction of the existing lean,
                // rather than kicking a nearly horizontal prop back upright.
                // Use the available fall time, then leave the flight free.
                let axis = rotation.rotate(long_axis);
                let lean = Vec3::UP
                    .cross(axis)
                    .normalized()
                    .unwrap_or(Vec3::UP.cross(out));
                let flight = (velocity.y
                    + (velocity.y.powi(2) + 2. * GRAVITY * above.max(0.)).sqrt())
                    / GRAVITY;
                let roll = axis.y.clamp(-1., 1.).asin() / flight.max(0.26);
                let tumble = lean * roll + axis * (1.9 + spin.dot(axis) * 0.5);
                spin = spin.lerp(tumble, share * 0.8);
            }
        } else {
            // A replay may first show a body already dead. Place the item
            // beside it immediately, broad side down, with no retroactive cue.
            position = release.base + release.side * 0.53;
            let heading = release.side.x.atan2(release.side.z) + 0.45;
            rotation = Quat::from_axis_angle(Vec3::UP, heading) * Quat::from_to(thin, Vec3::UP);
        }
        let mut result = Self {
            position,
            rotation,
            scale,
            local_centre: shape.centre.scaled(scale),
            long_axis,
            face_normal,
            support: shape
                .points
                .iter()
                .map(|p| (*p - shape.centre).scaled(scale))
                .collect(),
            inverse_inertia,
            velocity,
            spin,
            material: release.material,
            at_ms: release.now_ms,
            pending: 0.,
            age: 0.,
            quiet: 0.,
            asleep: last.is_none(),
            cooldown: 0.,
            impacts: 0,
        };
        if result.asleep {
            let (depth, _) = result.contact(release.floor);
            result.position.y += depth;
        }
        result
    }

    fn matrix(&self) -> Mat4 {
        Transform {
            translation: self.position - self.rotation.rotate(self.local_centre),
            rotation: self.rotation,
            scale: self.scale,
        }
        .matrix()
    }

    fn contact(&self, floor: &Floor<'_>) -> (f32, Vec3) {
        let mut hit = (f32::NEG_INFINITY, Vec3::ZERO);
        for &local in &self.support {
            let arm = self.rotation.rotate(local);
            let p = self.position + arm;
            let depth = floor.height(p.x, p.z) + SKIN - p.y;
            if depth > hit.0 {
                hit = (depth, arm);
            }
        }
        hit
    }

    fn inverse_moment(&self, world: Vec3) -> Vec3 {
        self.rotation.rotate(
            self.rotation
                .inverse()
                .rotate(world)
                .scaled(self.inverse_inertia),
        )
    }

    fn impulse(&mut self, arm: Vec3, axis: Vec3, speed: f32, limit: f32) -> f32 {
        let moment = self.inverse_moment(arm.cross(axis));
        let mass = 1. + axis.dot(moment.cross(arm));
        let scalar = (speed / mass.max(1.)).min(limit);
        self.velocity = self.velocity + axis * scalar;
        self.spin = self.spin + moment * scalar;
        scalar
    }

    fn advance(&mut self, at_ms: f64, floor: &Floor<'_>) -> Option<Impact> {
        let dt = ((at_ms - self.at_ms) * 0.001).clamp(0., 0.1) as f32;
        self.at_ms = at_ms;
        if self.asleep || dt == 0. {
            return None;
        }
        self.pending += dt;
        let mut hit = None;
        while self.pending >= STEP && !self.asleep {
            self.pending -= STEP;
            if let Some(cue) = self.step(floor) {
                hit = Some(cue);
            }
        }
        hit
    }

    // Resolve unstable edge contact missed by the discrete hull. Roll about
    // the long axis toward the closer broad face while still touching down.
    // Preserve pitch and yaw and re-seat the new support on the actual slope.
    fn roll_off_edge(&mut self, floor: &Floor<'_>, axis: Vec3) -> bool {
        if self.face_normal == Vec3::ZERO || self.cooldown > 0. || self.velocity.y.abs() > 0.38 {
            return false;
        }
        let normal = surface_normal(floor, self.position);
        let face = self.rotation.rotate(self.face_normal);
        let cos = face.dot(normal);
        let sin = axis.dot(face.cross(normal));
        let angle = (sin * cos.signum()).atan2(cos.abs());
        if angle.abs() < 0.065 {
            return false;
        }
        let rate = (angle * 14.).clamp(-6.4, 6.4);
        let turn = Quat::from_axis_angle(axis, rate * STEP);
        self.rotation = (turn * self.rotation).normalized();
        let (depth, _) = self.contact(floor);
        self.position.y += depth;
        self.spin = self.spin - axis * (self.spin.dot(axis) * 0.42);
        true
    }

    fn step(&mut self, floor: &Floor<'_>) -> Option<Impact> {
        self.age += STEP;
        self.cooldown -= STEP;
        self.velocity.y -= GRAVITY * STEP;
        self.position = self.position + self.velocity * STEP;
        let turn = Quat::from_axis_angle(self.spin, self.spin.length() * STEP);
        self.rotation = (turn * self.rotation).normalized();
        let mut grounded = false;
        let mut cue = None;
        // Revisit the deepest support as a long prop rocks from end to end.
        for _ in 0..4 {
            let (depth, arm) = self.contact(floor);
            if depth < -0.0001 {
                break;
            }
            grounded = true;
            self.position.y += depth.max(0.);
            let p = self.position + arm;
            let normal = surface_normal(floor, p);
            let speed = -(self.velocity + self.spin.cross(arm)).dot(normal);
            if speed <= 0. {
                break;
            }
            let bounce = if speed < 0.60 {
                0.
            } else {
                match self.material {
                    Material::Metal => 0.36,
                    Material::Wood => 0.25,
                    Material::Focus => 0.20,
                }
            };
            let impulse = self.impulse(arm, normal, speed * (1. + bounce), f32::INFINITY);
            let motion = self.velocity + self.spin.cross(arm);
            let slip = motion - normal * motion.dot(normal);
            if let Some(axis) = slip.normalized() {
                self.impulse(arm, -axis, slip.length(), 0.55 * impulse);
            }
            if speed > 0.65 && self.cooldown <= 0. && self.impacts < 3 {
                let energy = speed * 0.78_f32.powi(i32::from(self.impacts));
                cue = Some(Impact {
                    point: p,
                    speed: energy,
                    material: self.material,
                });
                self.cooldown = 0.103;
                self.impacts += 1;
            }
        }
        if grounded {
            let axis = self.rotation.rotate(self.long_axis);
            if axis.y.abs() > 0.5 {
                // A high centre on one end is still rocking. Rolling drag and
                // the sleep timeout would otherwise freeze this unstable pose.
                // Break even a perfectly axial landing with a small fraction
                // of the gravity-driven angular speed about the contact.
                let radius =
                    (self.position.y - floor.height(self.position.x, self.position.z)).max(0.1);
                let rate = 0.46 * (GRAVITY / radius).sqrt();
                let tip = Vec3::UP
                    .cross(axis * axis.y.signum())
                    .normalized()
                    .unwrap_or(Z);
                let speed = self.spin.dot(tip);
                if speed.abs() < rate {
                    self.spin = self.spin + tip * (rate - speed);
                }
                self.quiet = 0.;
                return cue;
            }
            let rocking = self.roll_off_edge(floor, axis);
            self.spin = self.spin * 0.935;
            self.velocity = self.velocity * 0.975;
            self.quiet = if !rocking && self.velocity.length() < 0.14 && self.spin.length() < 0.65 {
                self.quiet + STEP
            } else {
                0.
            };
            self.asleep = self.quiet >= 0.16 || self.age >= 4.;
        } else {
            self.spin = self.spin * 0.998;
            self.quiet = 0.;
        }
        cue
    }
}

fn surface_normal(floor: &Floor<'_>, p: Vec3) -> Vec3 {
    let span = 0.04;
    let dx = floor.height(p.x - span, p.z) - floor.height(p.x + span, p.z);
    let dz = floor.height(p.x, p.z - span) - floor.height(p.x, p.z + span);
    Vec3::new(dx.clamp(-span, span), 2. * span, dz.clamp(-span, span))
        .normalized()
        .unwrap_or(Vec3::UP)
}

impl Impact {
    pub fn play(self, at_ms: f64) -> crate::audio_cues::Play {
        crate::audio_cues::Play {
            sound: self.material.id().into(),
            at_ms,
            anchor: crate::audio_cues::Anchor::Point(self.point.to_array()),
            gain_db: -4.0 + 20. * (self.speed / 4.0).clamp(0.1, 1.2).log10(),
            seq: None,
            cause: "weapon_drop",
            visual: true,
        }
    }
}

pub(crate) const SAMPLE_RATE: u32 = 24_000;
impl Material {
    fn id(self) -> &'static str {
        match self {
            Self::Metal => "drop_metal",
            Self::Wood => "drop_wood",
            Self::Focus => "drop_focus",
        }
    }

    pub fn from_sound(id: &str) -> Option<Self> {
        [Self::Metal, Self::Wood, Self::Focus]
            .into_iter()
            .find(|m| m.id() == id)
    }

    /// A sharp impact and a succession of grains as the item scrapes the
    /// ground. Drive short, unevenly spaced resonances with this same noise
    /// instead of playing sustained pitches. All detail shares one SFX voice.
    pub fn sample(self) -> Vec<f32> {
        use std::f32::consts::TAU;
        let modes: [(f32, f32, f32); 8] = match self {
            Self::Metal => [
                (142., 0.017, 0.13),
                (376., 0.013, 0.083),
                (738., 0.028, 0.092),
                (1394., 0.038, 0.086),
                (2187., 0.062, 0.052),
                (2304., 0.048, 0.037),
                (3814., 0.041, 0.049),
                (6187., 0.019, 0.058),
            ],
            Self::Wood => [
                (118., 0.020, 0.23),
                (205., 0.016, 0.19),
                (293., 0.012, 0.16),
                (571., 0.020, 0.12),
                (809., 0.012, 0.11),
                (928., 0.013, 0.08),
                (1572., 0.008, 0.095),
                (2475., 0.006, 0.078),
            ],
            Self::Focus => [
                (177., 0.018, 0.13),
                (325., 0.013, 0.08),
                (1128., 0.031, 0.07),
                (1751., 0.038, 0.095),
                (2666., 0.051, 0.044),
                (3249., 0.040, 0.043),
                (4517., 0.051, 0.048),
                (5649., 0.034, 0.047),
            ],
        };
        let rate = SAMPLE_RATE as f32;
        // y[n] = 2 r cos(w) y[n-1] - r*r y[n-2] + x[n] sin(w)
        let mut resonators = modes.map(|(hz, decay, gain)| {
            let r = (-1. / (rate * decay)).exp();
            let (sin, cos) = (TAU * hz / rate).sin_cos();
            (2. * r * cos, r * r, sin * gain, 0., 0.)
        });
        let (body, edge, decay, seed) = match self {
            Self::Metal => (1.10, 0.62, 0.987, 0x238ac41du32),
            Self::Wood => (1.73, 0.17, 0.990, 0x7414ab23),
            Self::Focus => (1.00, 0.53, 0.983, 0x58ace617),
        };
        let mut noise = seed;
        let mut random = || {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            noise as i32 as f32 / i32::MAX as f32
        };
        let mut pulse = 1.;
        let mut scrape = 0.75;
        let mut low = 0.;
        let mut mid = 0.;
        let mut air = 0.;
        let mut next = 39;
        let mut signal = vec![0.; (SAMPLE_RATE * 7 / 20) as usize];
        let mut peak = 0.001f32;
        for (i, sample) in signal.iter_mut().enumerate() {
            let t = i as f32 / rate;
            let dry = random();
            // Irregular contacts with grit and a loose metal fitting.
            if i == next {
                pulse += scrape * (0.13 + 0.45 * random().abs());
                next += 37 + (random().abs() * 247.) as usize;
            }
            if self == Self::Metal {
                pulse += match i {
                    283 => 0.54,
                    397 => 0.18,
                    901 => 0.38,
                    1578 => 0.16,
                    1841 => 0.09,
                    _ => 0.,
                };
            }
            let force = dry * (pulse + 0.29 * scrape);
            low += 0.067 * (force - low);
            mid += 0.39 * (force - mid);
            let ring: f32 = resonators
                .iter_mut()
                .map(|(a, b, k, y, z)| {
                    let v = *a * *y - *b * *z + *k * force;
                    *z = *y;
                    *y = v;
                    v
                })
                .sum();
            air += 0.65 * (ring - air);
            let grain = low * 1.9 + mid * body + (force - mid) * edge;
            let value =
                (grain + air * 0.42) * (t * 3000.).min(1.) * ((0.35 - t) * 38.).clamp(0., 1.);
            *sample = value;
            peak = peak.max(value.abs());
            pulse *= decay;
            scrape *= 0.99893;
        }
        for sample in &mut signal {
            *sample *= 0.88 / peak;
        }
        signal
    }
}

#[cfg(test)]
#[path = "dropped_gear_tests.rs"]
mod tests;

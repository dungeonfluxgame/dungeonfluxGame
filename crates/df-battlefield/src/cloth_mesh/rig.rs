//! Anatomical rig frames, pin anchors, analytical body capsule colliders, and vector math.

use df_rig::StandardBone;

use super::pattern::DressForm;
use super::props;

/// Maximum analytical body capsules passed to `cloth_sim.wgsl`.
pub const MAX_BODY_CAPSULES: usize = 20;

/// Character anatomical anchors in world space for building and pinning cloth garments.
#[derive(Debug, Clone, Copy)]
pub struct BodyRigFrame {
    pub(super) form: DressForm,
    pub prop: props::PropContacts,
    pub hips: [f32; 3],
    pub spine: [f32; 3],
    pub chest: [f32; 3],
    pub neck: [f32; 3],
    pub head: [f32; 3],
    pub left_shoulder: [f32; 3],
    pub right_shoulder: [f32; 3],
    pub left_upper_arm: [f32; 3],
    pub left_lower_arm: [f32; 3],
    pub left_hand: [f32; 3],
    pub right_upper_arm: [f32; 3],
    pub right_lower_arm: [f32; 3],
    pub right_hand: [f32; 3],
    pub left_upper_leg: [f32; 3],
    pub left_lower_leg: [f32; 3],
    pub left_foot: [f32; 3],
    pub right_upper_leg: [f32; 3],
    pub right_lower_leg: [f32; 3],
    pub right_foot: [f32; 3],
    pub floor_y: f32,
    pub height_m: f32,
    /// Upper-torso forward & left-to-right axes derived from `LeftUpperArm - RightUpperArm`.
    pub forward: [f32; 3],
    pub right: [f32; 3],
    /// Pelvis forward & left-to-right axes derived from `LeftUpperLeg - RightUpperLeg`.
    pub hip_forward: [f32; 3],
    pub hip_right: [f32; 3],
}

impl BodyRigFrame {
    /// While falling, follow the actual shoulder line and spine, even face down.
    /// The ordinary upright gait retains its yaw-only frame.
    pub fn follow_fall(&mut self) {
        let upright = normalize_or(sub(self.neck, self.hips), [0., 1., 0.]);
        let axes = |span, fallback| {
            let forward = normalize_or(cross(span, upright), fallback);
            let right = normalize_or(cross(upright, forward), self.right);
            (right, normalize_or(cross(right, upright), forward))
        };
        let shoulders = axes(sub(self.left_upper_arm, self.right_upper_arm), self.forward);
        let pelvis = axes(sub(self.left_upper_leg, self.right_upper_leg), shoulders.1);
        (self.right, self.forward) = shoulders;
        (self.hip_right, self.hip_forward) = pelvis;
    }

    pub(super) fn torso_up(&self) -> [f32; 3] {
        cross(self.forward, self.right)
    }

    /// Carry only the per-actor local contact field. Bone, pin, velocity and
    /// prop transforms continue updating on every rendered frame.
    pub fn reuse_surface(&mut self, old: &Self) {
        self.form = old.form;
    }

    /// Synthetic standing reference frame for unit tests or before a rig finishes loading.
    #[must_use]
    pub fn standing_default(base: [f32; 3], heading: f32, height_m: f32) -> Self {
        let f = [heading.sin(), 0.0, heading.cos()];
        let r = [heading.cos(), 0.0, -heading.sin()];
        let pt = |rx: f32, uy: f32, fz: f32| -> [f32; 3] {
            [
                base[0] + r[0] * rx * height_m + f[0] * fz * height_m,
                base[1] + uy * height_m,
                base[2] + r[2] * rx * height_m + f[2] * fz * height_m,
            ]
        };
        Self {
            form: DressForm::default(),
            prop: props::PropContacts::default(),
            hips: pt(0.0, 0.53, 0.0),
            spine: pt(0.0, 0.62, 0.0),
            chest: pt(0.0, 0.74, 0.0),
            neck: pt(0.0, 0.83, 0.0),
            head: pt(0.0, 0.91, 0.0),
            left_shoulder: pt(0.11, 0.80, 0.0),
            right_shoulder: pt(-0.11, 0.80, 0.0),
            left_upper_arm: pt(0.16, 0.78, 0.0),
            left_lower_arm: pt(0.20, 0.62, 0.02),
            left_hand: pt(0.22, 0.48, 0.05),
            right_upper_arm: pt(-0.16, 0.78, 0.0),
            right_lower_arm: pt(-0.20, 0.62, 0.02),
            right_hand: pt(-0.22, 0.48, 0.05),
            left_upper_leg: pt(0.07, 0.50, 0.0),
            left_lower_leg: pt(0.07, 0.27, 0.0),
            left_foot: pt(0.07, 0.05, 0.03),
            right_upper_leg: pt(-0.07, 0.50, 0.0),
            right_lower_leg: pt(-0.07, 0.27, 0.0),
            right_foot: pt(-0.07, 0.05, 0.03),
            floor_y: base[1],
            height_m,
            forward: f,
            right: r,
            hip_forward: f,
            hip_right: r,
        }
    }

    /// Builds a [`BodyRigFrame`] from posed `StandardBone` world coordinates, falling back to
    /// anatomical proportions for any bone absent on a custom rig.
    #[must_use]
    pub fn from_bones(
        bones: &[Option<[f32; 3]>; df_rig::BONE_COUNT],
        base: [f32; 3],
        heading: f32,
        height_m: f32,
    ) -> Self {
        let fallback = Self::standing_default(base, heading, height_m);
        let b = |bone: StandardBone, def: [f32; 3]| bones[bone.index()].unwrap_or(def);
        let chest = bones[StandardBone::UpperChest.index()]
            .or(bones[StandardBone::Chest.index()])
            .unwrap_or(fallback.chest);
        let left_shoulder = b(StandardBone::LeftShoulder, fallback.left_shoulder);
        let right_shoulder = b(StandardBone::RightShoulder, fallback.right_shoulder);
        let left_upper_arm = b(StandardBone::LeftUpperArm, fallback.left_upper_arm);
        let right_upper_arm = b(StandardBone::RightUpperArm, fallback.right_upper_arm);
        let left_upper_leg = b(StandardBone::LeftUpperLeg, fallback.left_upper_leg);
        let right_upper_leg = b(StandardBone::RightUpperLeg, fallback.right_upper_leg);

        // Use the wide LeftUpperArm -> RightUpperArm span (~34cm, NOT the 7cm inner clavicles)
        // for a rock-solid upper-torso orientation that never whips during combat animations.
        let arm_span = sub(left_upper_arm, right_upper_arm);
        let right_horiz = normalize_or([arm_span[0], 0.0, arm_span[2]], fallback.right);
        let forward_horiz = normalize_or(cross(right_horiz, [0.0, 1.0, 0.0]), fallback.forward);

        // Separate hip orientation from LeftUpperLeg -> RightUpperLeg (~16cm span) so waist
        // sashes and tabards stay glued to the hip belt even when the upper torso twists.
        let leg_span = sub(left_upper_leg, right_upper_leg);
        let hip_right = normalize_or([leg_span[0], 0.0, leg_span[2]], right_horiz);
        let hip_forward = normalize_or(cross(hip_right, [0.0, 1.0, 0.0]), forward_horiz);

        Self {
            form: DressForm::default(),
            prop: props::PropContacts::default(),
            hips: b(StandardBone::Hips, fallback.hips),
            spine: b(StandardBone::Spine, fallback.spine),
            chest,
            neck: b(StandardBone::Neck, fallback.neck),
            head: b(StandardBone::Head, fallback.head),
            left_shoulder,
            right_shoulder,
            left_upper_arm,
            left_lower_arm: b(StandardBone::LeftLowerArm, fallback.left_lower_arm),
            left_hand: b(StandardBone::LeftHand, fallback.left_hand),
            right_upper_arm,
            right_lower_arm: b(StandardBone::RightLowerArm, fallback.right_lower_arm),
            right_hand: b(StandardBone::RightHand, fallback.right_hand),
            left_upper_leg,
            left_lower_leg: b(StandardBone::LeftLowerLeg, fallback.left_lower_leg),
            left_foot: b(StandardBone::LeftFoot, fallback.left_foot),
            right_upper_leg,
            right_lower_leg: b(StandardBone::RightLowerLeg, fallback.right_lower_leg),
            right_foot: b(StandardBone::RightFoot, fallback.right_foot),
            floor_y: base[1],
            height_m,
            forward: forward_horiz,
            right: right_horiz,
            hip_forward,
            hip_right,
        }
    }
}

/// How one pinned vertex follows the character's animated skeleton.
#[derive(Debug, Clone, Copy)]
pub struct PinBinding {
    pub vertex_index: u32,
    pub anchor: PinAnchor,
    /// Offset in `(right, up, forward)` body-basis metres from the anchor bone.
    pub local_offset: [f32; 3],
}

#[derive(Debug, Clone, Copy)]
pub enum PinAnchor {
    Neck,
    Chest,
    LeftShoulder,
    RightShoulder,
    Hips,
    /// Linearly blends between left shoulder (`0.0`), neck (`0.5`), and right shoulder (`1.0`).
    CollarArc(f32),
}

impl PinAnchor {
    #[must_use]
    pub fn evaluate(self, rig: &BodyRigFrame) -> [f32; 3] {
        match self {
            Self::Neck => rig.neck,
            Self::Chest => rig.chest,
            Self::LeftShoulder => rig.left_shoulder,
            Self::RightShoulder => rig.right_shoulder,
            Self::Hips => rig.hips,
            Self::CollarArc(t) => {
                // Quadratic Bezier from shoulder to shoulder through the neck.
                let l = lerp3(rig.left_shoulder, rig.left_upper_arm, 0.55);
                let r = lerp3(rig.right_shoulder, rig.right_upper_arm, 0.55);
                let mid = rig.neck;
                let u = 1.0 - t;
                [
                    u * u * l[0] + 2.0 * u * t * mid[0] + t * t * r[0],
                    u * u * l[1] + 2.0 * u * t * mid[1] + t * t * r[1],
                    u * u * l[2] + 2.0 * u * t * mid[2] + t * t * r[2],
                ]
            }
        }
    }
}

/// Analytical bone capsule collider matching `CapsuleCollider` in `cloth_sim.wgsl`.
#[derive(Debug, Clone, Copy, Default)]
pub struct BodyCapsule {
    pub a_now: [f32; 3],
    pub radius: f32,
    pub b_now: [f32; 3],
    pub active: f32,
    pub a_prev: [f32; 3],
    pub b_prev: [f32; 3],
}

/// Derives analytical body capsules from the character's current and previous posed frames.
#[must_use]
pub fn build_body_colliders(
    now: &BodyRigFrame,
    prev: Option<&BodyRigFrame>,
) -> ([BodyCapsule; MAX_BODY_CAPSULES], u32) {
    let p = prev.unwrap_or(now);
    let h = now.height_m.max(0.5);
    let mut caps = [BodyCapsule::default(); MAX_BODY_CAPSULES];
    let mut count = 0usize;
    let mut push = |a_n: [f32; 3], b_n: [f32; 3], a_p: [f32; 3], b_p: [f32; 3], r_frac: f32| {
        if count < MAX_BODY_CAPSULES {
            caps[count] = BodyCapsule {
                a_now: a_n,
                radius: r_frac * h,
                b_now: b_n,
                active: 1.0,
                a_prev: a_p,
                b_prev: b_p,
            };
            count += 1;
        }
    };

    // Anatomical 18-capsule body collider hull using twin left/right torso capsules (wide
    // side-to-side, tight front-to-back) + hand spheres so arms, hands, chest, and robes
    // cleanly deflect cloth without bloated barrel gaps.
    let head_top_n = add(now.head, [0.0, 0.05 * h, 0.0]);
    let head_top_p = add(p.head, [0.0, 0.05 * h, 0.0]);
    push(now.head, head_top_n, p.head, head_top_p, 0.068);
    push(now.neck, now.head, p.neck, p.head, 0.044);

    // Twin Left & Right Upper Torso (Chest) capsules: +-0.050*h sideways, 0.088*h radius
    // -> spans +-0.138*h width and +-0.088*h front-to-back (matches real character mesh!).
    let chest_off_n = scale3(now.right, 0.050 * h);
    let chest_off_p = scale3(p.right, 0.050 * h);
    let upper_mid_n = lerp3(now.chest, now.neck, 0.45);
    let upper_mid_p = lerp3(p.chest, p.neck, 0.45);
    push(
        add(now.spine, chest_off_n),
        add(upper_mid_n, chest_off_n),
        add(p.spine, chest_off_p),
        add(upper_mid_p, chest_off_p),
        0.088,
    );
    push(
        sub(now.spine, chest_off_n),
        sub(upper_mid_n, chest_off_n),
        sub(p.spine, chest_off_p),
        sub(upper_mid_p, chest_off_p),
        0.088,
    );

    // Twin Left & Right Lower Torso / Hip-Belt capsules: +-0.054*h sideways, 0.095*h radius
    // -> spans +-0.149*h width and +-0.095*h front-to-back.
    let hip_off_n = scale3(now.hip_right, 0.054 * h);
    let hip_off_p = scale3(p.hip_right, 0.054 * h);
    push(
        add(now.hips, hip_off_n),
        add(now.spine, chest_off_n),
        add(p.hips, hip_off_p),
        add(p.spine, chest_off_p),
        0.095,
    );
    push(
        sub(now.hips, hip_off_n),
        sub(now.spine, chest_off_n),
        sub(p.hips, hip_off_p),
        sub(p.spine, chest_off_p),
        0.095,
    );

    // Shoulder bar & Pelvis/Skirt guard bar
    push(
        now.left_upper_arm,
        now.right_upper_arm,
        p.left_upper_arm,
        p.right_upper_arm,
        0.068,
    );
    let skirt_l_n = add(now.left_upper_leg, [0.0, -0.05 * h, 0.0]);
    let skirt_r_n = add(now.right_upper_leg, [0.0, -0.05 * h, 0.0]);
    let skirt_l_p = add(p.left_upper_leg, [0.0, -0.05 * h, 0.0]);
    let skirt_r_p = add(p.right_upper_leg, [0.0, -0.05 * h, 0.0]);
    push(skirt_l_n, skirt_r_n, skirt_l_p, skirt_r_p, 0.092);

    // Arms + Hand spheres (hands push cloth aside instead of poking through scarves/sashes!)
    push(
        now.left_upper_arm,
        now.left_lower_arm,
        p.left_upper_arm,
        p.left_lower_arm,
        0.054,
    );
    push(
        now.left_lower_arm,
        now.left_hand,
        p.left_lower_arm,
        p.left_hand,
        0.046,
    );
    push(
        now.left_hand,
        now.left_hand,
        p.left_hand,
        p.left_hand,
        0.050,
    );
    push(
        now.right_upper_arm,
        now.right_lower_arm,
        p.right_upper_arm,
        p.right_lower_arm,
        0.054,
    );
    push(
        now.right_lower_arm,
        now.right_hand,
        p.right_lower_arm,
        p.right_hand,
        0.046,
    );
    push(
        now.right_hand,
        now.right_hand,
        p.right_hand,
        p.right_hand,
        0.050,
    );

    // Legs (with tunic/boot clearance)
    push(
        now.left_upper_leg,
        now.left_lower_leg,
        p.left_upper_leg,
        p.left_lower_leg,
        0.078,
    );
    push(
        now.left_lower_leg,
        now.left_foot,
        p.left_lower_leg,
        p.left_foot,
        0.062,
    );
    push(
        now.right_upper_leg,
        now.right_lower_leg,
        p.right_upper_leg,
        p.right_lower_leg,
        0.078,
    );
    push(
        now.right_lower_leg,
        now.right_foot,
        p.right_lower_leg,
        p.right_foot,
        0.062,
    );

    (caps, count as u32)
}

// --- Vector math helpers ---

pub(super) fn body_offset(origin: [f32; 3], rig: &BodyRigFrame, off: [f32; 3]) -> [f32; 3] {
    let up = rig.torso_up();
    std::array::from_fn(|i| {
        origin[i] + rig.right[i] * off[0] + up[i] * off[1] + rig.forward[i] * off[2]
    })
}

pub(super) fn hip_offset(origin: [f32; 3], rig: &BodyRigFrame, off: [f32; 3]) -> [f32; 3] {
    let up = cross(rig.hip_forward, rig.hip_right);
    std::array::from_fn(|i| {
        origin[i] + rig.hip_right[i] * off[0] + up[i] * off[1] + rig.hip_forward[i] * off[2]
    })
}

pub(super) fn scale3(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

pub(super) fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(super) fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(super) fn length(v: [f32; 3]) -> f32 {
    dot(v, v).sqrt()
}

pub(super) fn normalize_or(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let l = length(v);
    if l > 1e-6 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        fallback
    }
}

pub(super) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub(super) fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_colliders_build_non_empty_valid_capsules() {
        let rig = BodyRigFrame::standing_default([1.0, 0.2, 2.0], 0.5, 1.8);
        let (caps, count) = build_body_colliders(&rig, None);
        assert!(count >= 12 && (count as usize) <= MAX_BODY_CAPSULES);
        for c in &caps[..count as usize] {
            assert!(c.radius > 0.02 && c.radius < 0.5);
            assert!(c.active > 0.5);
        }
    }
}

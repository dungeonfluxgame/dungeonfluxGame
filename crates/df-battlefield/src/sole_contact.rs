//! Terrain contact at the skinned heel and toe, after the animation machine.
//! Work in metres so a small rig does not inherit a giant's step height.
use super::{Footing, IkPose, IkSolver, LegIkConfig, LegSide, Quat, StandardBone, Vec3};

/// Maximum ankle slope conformity angle (radians, ~26 degrees).
const MAX_ANKLE_TILT_RAD: f32 = 0.45;

fn surface_normal(floor: &impl Fn(f32, f32) -> f32, x: f32, z: f32) -> Vec3 {
    const STEP_M: f32 = 0.16;
    const LEDGE_M: f32 = 0.28;
    let h0 = floor(x, z);
    let sample = |nx, nz| {
        let h = floor(nx, nz);
        if (h - h0).abs() > LEDGE_M { h0 } else { h }
    };
    let dx = (sample(x + STEP_M, z) - sample(x - STEP_M, z)) / (2.0 * STEP_M);
    let dz = (sample(x, z + STEP_M) - sample(x, z - STEP_M)) / (2.0 * STEP_M);
    Vec3::new(-dx, 1.0, -dz).normalized().unwrap_or(Vec3::UP)
}

fn align_ankles_to_floor(
    pose: &mut IkPose<'_>,
    floor: &impl Fn(f32, f32) -> f32,
    arc: [f32; 2],
) -> bool {
    let placed_rot = pose.placed.rotation_quat();
    let mut tilted = false;
    for (i, (_, foot, _)) in SIDES.into_iter().enumerate() {
        let weight = 1.0 - super::ease(arc[i] / 0.03);
        if weight <= 0.01 {
            continue;
        }
        let Some(node) = pose.profile.node(foot) else {
            continue;
        };
        let ankle = pose.placed.transform_point(pose.worlds[node].translation());
        let normal = surface_normal(floor, ankle.x, ankle.z);
        let angle = Vec3::UP.dot(normal).clamp(-1.0, 1.0).acos();
        if angle <= 0.008 {
            continue;
        }
        let Some(axis) = Vec3::UP.cross(normal).normalized() else {
            continue;
        };
        let tilt_world = Quat::from_axis_angle(axis, angle.min(MAX_ANKLE_TILT_RAD) * weight);
        let tilt_rig = (placed_rot.inverse() * tilt_world * placed_rot).normalized();
        let foot_world = pose.worlds[node].rotation_quat();
        let parent_world = pose
            .rig
            .parent(node)
            .map_or(Quat::IDENTITY, |parent| pose.worlds[parent].rotation_quat());
        pose.locals[node].rotation = (parent_world.inverse() * tilt_rig * foot_world).normalized();
        tilted = true;
    }
    if tilted {
        let mut worlds = Vec::with_capacity(pose.worlds.len());
        pose.rig.world_matrices(pose.locals, &mut worlds);
        pose.worlds.copy_from_slice(&worlds);
    }
    tilted
}

const SIDES: [(LegSide, StandardBone, StandardBone); 2] = [
    (
        LegSide::Left,
        StandardBone::LeftFoot,
        StandardBone::LeftUpperLeg,
    ),
    (
        LegSide::Right,
        StandardBone::RightFoot,
        StandardBone::RightUpperLeg,
    ),
];

fn probes(
    pose: &IkPose<'_>,
    footing: &Footing,
    ground: f32,
    height: f32,
    floor: &impl Fn(f32, f32) -> f32,
) -> [(f32, f32); 2] {
    let mut feet = [(f32::INFINITY, f32::NEG_INFINITY); 2];
    for probe in footing.support.iter().take_while(|p| p.leg.is_some()) {
        let p = pose.placed.transform_point(probe.position(pose.worlds));
        let (low, rise) = &mut feet[usize::from(probe.leg == Some(LegSide::Right))];
        *low = low.min(p.y);
        // Ignore a distant tread or a vertical wall in a noisy scanned floor.
        let step = floor(p.x, p.z) - ground;
        let limit = (height * 0.27).clamp(0.25, 0.65);
        let influence = 1. - super::ease((step.abs() / limit - 1.) * 3.);
        *rise = rise.max(ground + step * influence + 0.004 - p.y);
    }
    feet
}

/// One advance and return. The lead foot starts first and lands early,
/// then the trailing foot closes. In reverse the supporting foot swaps.
/// The hip always travels between the two ankles.
#[derive(Default)]
pub(crate) struct Advance {
    pub root: Vec3,
    offsets: [Vec3; 2],
}

impl Advance {
    /// The contact step is shared by the camera and the rig. A shorter
    /// grip closes the distance, with a bounded stride on small bodies.
    pub(crate) fn distance(gap: Vec3, height: f32, class: Option<df_rig::WeaponClass>) -> Vec3 {
        use df_rig::WeaponClass;
        let stand_off = match class {
            Some(WeaponClass::Dagger) => (height * 0.532).clamp(0.57, 1.10),
            Some(WeaponClass::Thrown) => 1.62,
            Some(WeaponClass::OneHandedBlade) => (height * 0.72).clamp(0.85, 1.22),
            Some(WeaponClass::OneHandedHafted) => (height * 0.55).clamp(0.67, 1.10),
            Some(WeaponClass::TwoHandedBlade) => (height * 0.91).clamp(1.13, 1.68),
            Some(WeaponClass::Polearm) => (height * 0.80).clamp(1.09, 1.60),
            _ => 1.44,
        };
        let reach = gap.length();
        let limit = match class {
            Some(WeaponClass::Polearm) => 2.02,
            Some(WeaponClass::Dagger) => 1.94,
            _ => 0.97,
        };
        gap * ((reach - stand_off).clamp(0., height * limit) / reach.max(0.01))
    }

    pub(crate) const RETURN_S: f32 = 1.02;
    pub(crate) const SHORT_RETURN_S: f32 = 0.585;

    pub(crate) fn return_s(class: Option<df_rig::WeaponClass>) -> f32 {
        if class == Some(df_rig::WeaponClass::Polearm) {
            Self::RETURN_S
        } else {
            Self::SHORT_RETURN_S
        }
    }

    /// The camera and the rig share the return, including the part after
    /// the table action has handed off to idle. A long reach needs time
    /// for a weight transfer before the two steps back.
    pub(crate) fn attack(
        delta: f32,
        distance: Vec3,
        height: f32,
        class: Option<df_rig::WeaponClass>,
    ) -> Self {
        let time = if delta > 0.
            && distance.length() > height * 0.97
            && Self::return_s(class) == Self::RETURN_S
        {
            0.055 + 0.53 * ((delta - 0.19) / (Self::RETURN_S - 0.19)).clamp(0., 1.)
        } else {
            delta
        };
        Self::sample(time, distance, height)
    }

    /// Catch the recoil on the rear boot. The forward boot remains
    /// anchored while the knee bends and the hips give ground.
    pub(crate) fn catch_step(age: f32, height: f32, heading: f32, left: bool) -> Self {
        use super::ease;
        let (sin, cos) = heading.sin_cos();
        let back = Vec3::new(-sin, 0., -cos);
        let out = Vec3::new(cos, 0., -sin) * if left { 1. } else { -1. };
        let scale = height.min(3.6);
        let load = ease(age / 0.215) * (1. - ease((age - 0.32) / 0.62));
        let bend = ease(age / 0.155) * (1. - ease((age - 0.41) / 0.54));
        let step = ease((age - 0.025) / 0.19) * (1. - ease((age - 0.53) / 0.37));
        let root = ((back * 0.087 + out * 0.024) * load - Vec3::UP * (0.045 * bend)) * scale;
        let mut offsets = [-root; 2];
        let lift = 4. * step * (1. - step) * 0.038;
        offsets[usize::from(!left)] =
            ((back * 0.129 + out * 0.036) * step + Vec3::UP * lift) * scale - root;
        Self { root, offsets }
    }

    pub(crate) fn sample(delta: f32, distance: Vec3, height: f32) -> Self {
        let long = distance.length() > height * 0.97;
        let (out, hold, back, cycles) = if long {
            (0.63, 0.055, 0.53, 2.)
        } else {
            (0.48, 0.125, 0.46, 1.)
        };
        let phase = if delta < 0. {
            1. + delta / out
        } else {
            1. - (delta - hold) / back
        };
        let local = phase.clamp(0., 1.) * cycles;
        let cycle = local.floor();
        let t = local - cycle;
        let length = distance.length() / cycles;
        let lift = (height * 0.053).min(length * 0.21);
        let swing = |phase| {
            let u = super::ease(phase);
            (u, 4. * u * (1. - u))
        };
        // A long stride uses a passing step so neither leg has to span
        // the whole gap. At every instant one sole supports the body.
        let [(a, ha), (b, hb)] = if length > height * 0.46 {
            let (start, up) = swing(t / 0.28);
            let (end, down) = swing((t - 0.72) / 0.28);
            [((start + end) * 0.5, up + down), swing((t - 0.28) / 0.44)]
        } else {
            [swing(t * 2.), swing(t * 2. - 1.)]
        };
        // The body glides through a support exchange, even though the
        // planted ankle itself must reach zero velocity on touchdown.
        let ramp = |u: f32| u * u / 0.32;
        let progress = if t < 0.2 {
            ramp(t)
        } else if t > 0.8 {
            1. - ramp(1. - t)
        } else {
            (t - 0.1) / 0.8
        };
        let root = distance * ((cycle + progress) / cycles);
        Self {
            root,
            offsets: [(a, ha), (b, hb)]
                .map(|(u, arc)| distance * ((cycle + u) / cycles) - root + Vec3::UP * (arc * lift)),
        }
    }
}

const LOWER: [(StandardBone, StandardBone); 2] = [
    (StandardBone::LeftLowerLeg, StandardBone::LeftToes),
    (StandardBone::RightLowerLeg, StandardBone::RightToes),
];

#[derive(Clone, Copy)]
struct Boot {
    ankle: Vec3,
    contact: (usize, Vec3),
    rotation: df_rig::Quat,
    toe: Option<df_rig::Quat>,
}

/// The first stance of an attack, in world space. Travel, falls and
/// changes of rig each start with a new stance.
#[derive(Default)]
pub(crate) struct AttackFeet {
    boots: [Option<Boot>; 2],
    last: Option<(f64, Vec3)>,
    release_ms: f64,
    settling: [f32; 2],
}

impl AttackFeet {
    const REPLANT_MS: f64 = 215.;

    /// Keep the feet through the final blend to guard. A replay seek,
    /// teleport or interrupt must never drag a previous stance with it.
    pub(crate) fn engaged(
        &mut self,
        now_ms: f64,
        home: Vec3,
        height: f32,
        action: crate::models::AnimState,
        preparing: bool,
        cued: bool,
    ) -> bool {
        use crate::models::AnimState::*;
        // A missed frame at the impact can exceed the normal seek
        // threshold. Keep both world anchors while the same stance
        // is live, at the same home, within its existing release window.
        if self.last.is_some_and(|(at, base)| {
            let moved = (home - base).length();
            let held = (preparing || cued) && moved < 0.01 * height && now_ms <= self.release_ms;
            now_ms < at || (now_ms - at > 220. && !held) || moved > height * 0.12
        }) {
            *self = Self::default();
        }
        if preparing
            || matches!(
                action,
                Melee | MeleeHeavy | Critical | Ranged | Cast | Thrown | Parry
            )
            || (action == Idle && cued && self.last.is_some())
        {
            if self.settling != [0.; 2] {
                self.boots = [None; 2];
            }
            self.release_ms = now_ms + 360.;
            self.settling = [0.; 2];
        } else if action != Idle
            || self.last.is_none()
            || now_ms >= self.release_ms + 2. * Self::REPLANT_MS
        {
            *self = Self::default();
            return false;
        } else {
            let t = ((now_ms - self.release_ms) / Self::REPLANT_MS) as f32;
            self.settling = [super::ease(t), super::ease(t - 1.)];
        }
        self.last = Some((now_ms, home));
        true
    }

    fn capture(pose: &IkPose<'_>, footing: &Footing, root: Vec3) -> [Option<Boot>; 2] {
        let facing = pose.placed.rotation_quat();
        let low = probes(pose, footing, 0., 1., &|_, _| 0.);
        std::array::from_fn(|i| {
            let node = pose.profile.node(SIDES[i].1)?;
            let mut ankle = pose.placed.transform_point(pose.worlds[node].translation()) - root;
            if !low[i].0.is_finite() {
                return None;
            }
            ankle.y += root.y + 0.004 - low[i].0;
            let contact = footing
                .support
                .iter()
                .enumerate()
                .take_while(|(_, probe)| probe.leg.is_some())
                .filter(|(_, probe)| probe.leg == Some(SIDES[i].0))
                .map(|(index, probe)| {
                    (
                        index,
                        pose.placed.transform_point(probe.position(pose.worlds)) - root - ankle,
                    )
                })
                .min_by(|(_, a), (_, b)| a.y.total_cmp(&b.y))?;
            Some(Boot {
                ankle,
                contact,
                rotation: (facing * pose.worlds[node].rotation_quat()).normalized(),
                toe: pose
                    .profile
                    .node(LOWER[i].1)
                    .map(|j| pose.locals[j].rotation),
            })
        })
    }

    // Guard and attack takes can end with different foot spacing. Step
    // back one boot at a time instead of snapping to the idle animation.
    fn stance(
        &mut self,
        pose: &IkPose<'_>,
        footing: &Footing,
        root: Vec3,
        height: f32,
    ) -> [Option<Boot>; 2] {
        if self.boots.iter().all(Option::is_none) {
            self.boots = Self::capture(pose, footing, root);
        }
        if self.settling == [0.; 2] {
            return self.boots;
        }
        let idle = Self::capture(pose, footing, root);
        let low = probes(pose, footing, 0., height, &|_, _| 0.);
        let floor = low[0].0.min(low[1].0);
        std::array::from_fn(|i| {
            let a = self.boots[i]?;
            let mut b = idle[i]?;
            b.ankle.y += low[i].0 - floor;
            let t = self.settling[i];
            let lift = (height * 0.025).min((b.ankle - a.ankle).length() * 0.5);
            Some(Boot {
                contact: a.contact,
                ankle: a.ankle.lerp(b.ankle, t) + Vec3::UP * (lift * 4. * t * (1. - t)),
                rotation: a.rotation.slerp(b.rotation, t),
                toe: a.toe.zip(b.toe).map(|(from, to)| from.slerp(to, t)),
            })
        })
    }

    pub(crate) fn plant(
        &mut self,
        ik: &dyn IkSolver,
        pose: &mut IkPose<'_>,
        footing: &Footing,
        height: f32,
        step: &Advance,
        floor: &impl Fn(f32, f32) -> f32,
    ) -> [f32; 2] {
        let boots = self.stance(pose, footing, step.root, height);
        // The table already supplies the travelling root. Some takes
        // translate the hips again by more than a leg length. Keep the
        // weight shift, but recenter excess travel over the boot pair.
        if let [Some(l), Some(r)] = boots
            && let Some(node) = pose.profile.node(StandardBone::Hips)
        {
            let current = pose.placed.transform_point(pose.worlds[node].translation());
            let offset = (l.ankle + r.ankle) * 0.5 + step.root - current;
            let horizontal = Vec3::new(offset.x, 0., offset.z);
            let correction = horizontal
                * (1. - self.settling[1])
                * (1. - height * 0.042 / horizontal.length().max(0.0001)).max(0.);
            pose.placed.0[12] += correction.x;
            pose.placed.0[14] += correction.z;
        }
        let mut targets = [None; 2];
        let mut drop = 0f32;
        for (i, boot) in boots.iter().enumerate() {
            let Some(boot) = boot else { continue };
            let point = |bone| {
                let node = pose.profile.node(bone)?;
                Some(pose.placed.transform_point(pose.worlds[node].translation()))
            };
            let (Some(hip), Some(knee), Some(ankle)) =
                (point(SIDES[i].2), point(LOWER[i].0), point(SIDES[i].1))
            else {
                continue;
            };
            let mut target = boot.ankle + step.root + step.offsets[i];
            let ground = self.last.map_or(0., |(_, home)| home.y);
            let step_up = floor(target.x, target.z) - ground;
            target.y += ground
                + step_up
                    * (1.
                        - super::ease(
                            (step_up.abs() / (height * 0.27).clamp(0.25, 0.65) - 1.) * 3.,
                        ));
            targets[i] = Some(target);
            // Leave enough room for the knee to bend without stretching
            // the support leg or pulling its boot along behind the pelvis.
            let reach = ((hip - knee).length() + (knee - ankle).length()) * 0.965;
            let d = hip - target;
            drop = drop.min((reach * reach - d.x * d.x - d.z * d.z).max(0.).sqrt() - d.y);
        }
        pose.placed.0[13] += drop.max(-height * 0.15);
        let facing = pose.placed.rotation_quat();
        for (i, target) in targets.into_iter().enumerate() {
            let (Some(target), Some(boot)) = (target, boots[i]) else {
                continue;
            };
            let (side, foot, _) = SIDES[i];
            let Some(node) = pose.profile.node(foot) else {
                continue;
            };
            let Some(parent) = pose.rig.parent(node) else {
                continue;
            };
            let pole = pelvis_knee_pole(pose, side).1;
            ik.solve_leg(
                pose,
                target,
                pole,
                LegIkConfig {
                    side,
                    ..Default::default()
                },
            );
            pose.locals[node].rotation = ((facing * pose.worlds[parent].rotation_quat()).inverse()
                * boot.rotation)
                .normalized();
            if let (Some(toe), Some(rotation)) = (pose.profile.node(LOWER[i].1), boot.toe) {
                pose.locals[toe].rotation = rotation;
            }
        }
        for &node in pose.rig.order() {
            let local = pose.locals[node].matrix();
            pose.worlds[node] = pose
                .rig
                .parent(node)
                .map_or(local, |p| pose.worlds[p] * local);
        }
        // A solved ankle can be motionless while the shin weights drag
        // the boot. Pin its original sole sample on the bearing phase only.
        for (i, boot) in boots.into_iter().enumerate() {
            let (Some(boot), Some(target)) = (boot, targets[i]) else {
                continue;
            };
            if self.settling[i] > 0. || (step.offsets[i] + step.root).y > 0.0001 {
                continue;
            }
            let (index, offset) = boot.contact;
            let skin = pose
                .placed
                .transform_point(footing.support[index].position(pose.worlds));
            let d = target + offset - skin;
            let shift = Vec3::new(d.x, 0., d.z);
            if !(0.00018..height * 0.012).contains(&shift.length()) {
                continue;
            }
            let (side, foot, _) = SIDES[i];
            let Some(node) = pose.profile.node(foot) else {
                continue;
            };
            let ankle = pose.placed.transform_point(pose.worlds[node].translation());
            let pole = pelvis_knee_pole(pose, side).1;
            ik.solve_leg(
                pose,
                ankle + shift,
                pole,
                LegIkConfig {
                    side,
                    ..Default::default()
                },
            );
        }
        std::array::from_fn(|i| {
            if targets[i].is_some() {
                (step.root.y + step.offsets[i].y).max(0.)
            } else {
                0.
            }
        })
    }
}

/// World-space forward knee pole derived from the posed pelvis so spinning clips
/// (such as victory dances or spin slashes) never bend knees backwards.
fn pelvis_knee_pole(pose: &IkPose<'_>, side: LegSide) -> (Vec3, Vec3) {
    let facing = pose.placed.rotation_quat();
    let pelvis_front = pose
        .profile
        .bone_front(StandardBone::Hips, pose.worlds)
        .map(|f| facing.rotate(f))
        .and_then(|v| Vec3::new(v.x, 0.0, v.z).normalized())
        .unwrap_or_else(|| facing.rotate(Vec3::new(0.0, 0.0, 1.0)));
    let left = Vec3::UP
        .cross(pelvis_front)
        .normalized()
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    let turnout = if side == LegSide::Left { 0.15 } else { -0.15 };
    let natural = (pelvis_front + left * turnout)
        .normalized()
        .unwrap_or(pelvis_front);
    (pelvis_front, natural)
}

/// Preserves a valid forward-bent knee plane from the posed leg, falling back to
/// `pelvis_knee_pole` whenever the leg is nearly straight or spun opposite the root.
fn knee_pole(
    pose: &IkPose<'_>,
    side: LegSide,
    thigh: StandardBone,
    lower: StandardBone,
    ankle: Vec3,
) -> Vec3 {
    let (pelvis_front, natural) = pelvis_knee_pole(pose, side);
    let point = |bone| {
        let joint = pose.profile.node(bone)?;
        Some(
            pose.placed
                .transform_point(pose.worlds[joint].translation()),
        )
    };
    if let (Some(hip), Some(knee)) = (point(thigh), point(lower)) {
        let bend = knee - (hip + ankle) * 0.5;
        let len = bend.length();
        if len > 0.03 {
            let dir = bend * (1.0 / len);
            if dir.dot(pelvis_front) > 0.15 {
                return dir;
            }
        }
    }
    natural
}

/// Shift the root to the lower supporting tread. Flex only the leg over
/// the higher tread, preserving the clip's rolling foot and the swing arc.
pub(crate) fn fit(
    ik: &dyn IkSolver,
    pose: &mut IkPose<'_>,
    footing: &Footing,
    height: f32,
    ground: f32,
    floor: impl Fn(f32, f32) -> f32,
    arc: [f32; 2],
) -> f32 {
    // Tilt planted ankles to the local terrain normal first so sole probes and per-leg IK
    // measure and seat the already-conformed boot plane against the slope.
    let _ = align_ankles_to_floor(pose, &floor, arc);
    let desired_foot_world: [Option<Quat>; 2] = std::array::from_fn(|i| {
        let node = pose.profile.node(SIDES[i].1)?;
        Some((pose.placed.rotation_quat() * pose.worlds[node].rotation_quat()).normalized())
    });

    // Compare each sole with the terrain under it plus its planned
    // swing. A downhill boot can still be lower than the planted one
    // after toe-off. Pulling it down to the lower tread erases the arc.
    let on_path = |pose: &IkPose<'_>| {
        let mut feet = probes(pose, footing, ground, height, &floor);
        for ((_, rise), lift) in feet.iter_mut().zip(arc) {
            *rise += lift;
        }
        feet
    };
    let feet = on_path(pose);
    let low = feet[0].0.min(feet[1].0);
    if !low.is_finite() {
        return 0.;
    }
    let cap = (height * 0.21).clamp(0.22, 0.54);
    let highest = feet[0].1.max(feet[1].1);
    // As a boot lifts, stop treating its air gap as a negative floor height.
    // The blend also avoids a jump at the toe-off threshold.
    // When both feet are planted idle (`arc <= 0.001`), anchor pelvis drop to the lower
    // downhill sole so wide-stance Large rigs (e.g. ogre) never clamp short of the floor.
    let both_planted = arc[0] <= 0.001 && arc[1] <= 0.001;
    let support = if both_planted && feet[0].1.is_finite() && feet[1].1.is_finite() {
        feet[0].1.min(feet[1].1)
    } else {
        feet.iter()
            .filter(|(y, _)| y.is_finite())
            .map(|(y, rise)| {
                let swing = super::ease((y - low) / (height * 0.035));
                rise + (highest - rise) * swing
            })
            .fold(highest, f32::min)
    };
    let shift = support.clamp(-cap, cap);
    pose.placed.0[13] += shift;
    let mut adjusted = false;
    for (i, ((side, foot, thigh), (_, rise))) in SIDES.into_iter().zip(feet).enumerate() {
        let allow_lower = arc[i] <= 0.001;
        let delta = (rise - shift).clamp(-cap, cap);
        if delta <= 0.0005 && !(allow_lower && delta.abs() > 0.0005) {
            continue;
        }
        let Some(node) = pose.profile.node(foot) else {
            continue;
        };
        let ankle = pose.placed.transform_point(pose.worlds[node].translation());
        let lower = LOWER[usize::from(side == LegSide::Right)].0;
        let pole = knee_pole(pose, side, thigh, lower, ankle);
        ik.solve_leg(
            pose,
            ankle + Vec3::UP * delta,
            pole,
            LegIkConfig {
                side,
                ..Default::default()
            },
        );
        // Preserve the slope-conformed world foot orientation after the knee/shin bend.
        if let Some(target_world) = desired_foot_world[i] {
            let placed_rot = pose.placed.rotation_quat();
            let parent_world = pose
                .rig
                .parent(node)
                .map_or(Quat::IDENTITY, |p| pose.worlds[p].rotation_quat());
            let target_rig = (placed_rot.inverse() * target_world).normalized();
            pose.locals[node].rotation = (parent_world.inverse() * target_rig).normalized();
            let mut worlds = Vec::with_capacity(pose.worlds.len());
            pose.rig.world_matrices(pose.locals, &mut worlds);
            pose.worlds.copy_from_slice(&worlds);
        }
        adjusted = true;
    }
    if !adjusted {
        return shift;
    }
    // A joint limit may leave a small residual. Resolve it once from the
    // posed mesh, never accumulate an offset between frames.
    let corrected = on_path(pose);
    let residual = corrected[0]
        .1
        .max(corrected[1].1)
        .clamp(0., (cap - shift).max(0.));
    pose.placed.0[13] += residual;
    shift + residual
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animator::{figure_matrix, footing, ground_lift};
    use crate::models::ModelManifest;
    use df_rig::{Conventions, IkBackend, RigProfile, RiggedModel};
    use std::{fs, path::PathBuf};

    #[test]
    fn a_reaction_plants_one_boot_and_brings_the_other_back_to_its_mark() {
        for h in [1.1, 1.75, 3.55] {
            for left in [true, false] {
                for i in 0..=33 {
                    let t = i as f32 / 30.;
                    let a = Advance::catch_step(t, h, 0.7, left);
                    let planted = a.root + a.offsets[usize::from(left)];
                    assert!(planted.length() < 0.0001);
                    let free = a.root + a.offsets[usize::from(!left)];
                    assert!(free.y >= -0.0001 && free.length() < 0.15 * h);
                    if i == 3 {
                        assert!(free.y > 0.025 * h);
                    }
                    if i == 8 {
                        assert!(a.root.y < -0.038 * h && a.root.length() > 0.08 * h);
                    }
                    if i >= 30 {
                        assert!(a.root.length() + free.length() < 0.001);
                    }
                }
            }
        }
    }

    #[test]
    fn the_long_reach_steps_home_even_after_the_attack_clip_ends() {
        let h = 1.75;
        let class = Some(df_rig::WeaponClass::Polearm);
        let d = Advance::distance(Vec3::new(0., 0., 3.88), h, class);
        let mut last = d;
        for i in 0..=33 {
            let a = Advance::attack(i as f32 / 30., d, h, class);
            assert!((last - a.root).length() < 0.18);
            if i < 6 {
                assert!((d - a.root).length() < 0.001);
            }
            if i == 12 {
                assert!(a.root.z > d.z * 0.64);
            }
            if i >= 31 {
                assert!(a.root.length() < 0.001);
            }
            last = a.root;
        }
    }

    #[test]
    fn short_blades_close_to_arm_length_without_overstepping() {
        use df_rig::WeaponClass;
        let gap = Vec3::new(0., 0., 2.15);
        for height in [1.10, 1.76, 2.16] {
            let short = Advance::distance(gap, height, Some(WeaponClass::Dagger));
            let long = Advance::distance(gap, height, Some(WeaponClass::Polearm));
            let strides = if short.z > height * 0.97 { 2. } else { 1. };
            assert!(short.z > long.z && short.z / strides <= height * 0.97 + 1e-5);
            if strides > 1. {
                assert!(
                    (Advance::sample(-0.315, short, height).root.z - short.z * 0.5).abs() < 0.001
                );
            }
            assert!(gap.z - short.z >= 0.56);
        }
        assert_eq!(
            Advance::distance(Vec3::ZERO, 1.7, Some(WeaponClass::Dagger)),
            Vec3::ZERO
        );
    }

    #[test]
    fn advance_keeps_support_until_the_other_foot_moves_and_returns_home() {
        let forward = Vec3::new(0., 0., 0.64);
        for (base, span) in [(0., -0.48), (0.125, 0.46)] {
            let start = Advance::sample(base + span, forward, 1.5);
            let early = Advance::sample(base + span * 0.8, forward, 1.5);
            let late = Advance::sample(base + span * 0.2, forward, 1.5);
            assert!(start.root.length() < 0.001);
            assert!(early.offsets[0].y > 0.);
            assert!((early.root + early.offsets[1]).length() < 0.001);
            assert!(late.offsets[1].y > 0.);
            assert!((late.root + late.offsets[0] - forward).length() < 0.001);
        }
        let hit = Advance::sample(0., forward, 1.5);
        assert!((hit.root - forward).length() < 0.001);
        assert!(hit.offsets.iter().all(|p| p.length() < 0.001));
    }

    #[test]
    fn long_advance_changes_support_twice_without_a_jump() {
        let height = 1.4;
        let distance = Advance::distance(
            Vec3::new(2.5, 0., 3.),
            height,
            Some(df_rig::WeaponClass::Polearm),
        );
        assert!(distance.length() > height);
        for (base, span) in [(0., -0.63), (0.055, 0.53)] {
            let sample = |t: f32| Advance::sample(base + span * (1. - t), distance, height);
            for (portion, share) in [(0., 0.), (0.5, 0.5), (1., 1.)] {
                let at = sample(portion);
                assert!((at.root - distance * share).length() < 0.001);
                assert!(at.offsets.iter().all(|o| o.length() < 0.001));
                for dt in [-0.001, 0.001] {
                    assert!((sample(portion + dt).root - at.root).length() < 0.001);
                }
            }
            for start in [0., 0.5] {
                let lead = sample(start + 0.10);
                let trail = sample(start + 0.25);
                assert!(lead.offsets[0].y > 0. && trail.offsets[1].y > 0.);
                assert!((lead.root + lead.offsets[1] - distance * start).length() < 0.001);
                let close = sample(start + 0.4);
                assert!(close.offsets[0].y > 0.);
                assert!(
                    (close.root + close.offsets[1] - distance * (start + 0.5)).length() < 0.001
                );
                assert!(
                    (trail.root + trail.offsets[0] - distance * (start + 0.25)).length() < 0.001
                );
            }
        }
    }

    #[test]
    fn a_tread_under_one_foot_does_not_lift_the_other() {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
        let manifest: ModelManifest =
            serde_json::from_slice(&fs::read(folder.join("manifest.json")).unwrap()).unwrap();
        let conventions =
            Conventions::from_json(&fs::read(folder.join(&manifest.skeletons)).unwrap()).unwrap();
        for name in ["berserker", "goblin", "ogre", "wren"] {
            let entry = &manifest.characters[name];
            let m = RiggedModel::from_glb(&fs::read(folder.join(&entry.model)).unwrap()).unwrap();
            let profile =
                RigProfile::new(&m.rig, conventions.get(&entry.convention).unwrap()).unwrap();
            let hull = footing(&m, &profile);
            let h = entry.height_m().unwrap();
            let scale = h / hull.height;
            for backend in [IkBackend::Native, IkBackend::Keel] {
                let (mut locals, mut worlds) = (vec![], vec![]);
                profile.pose_locals(&m.rig, profile.bind_pose(), &mut locals);
                m.rig.world_matrices(&locals, &mut worlds);
                let lift = ground_lift(&profile, &worlds, &hull, false) * scale;
                let placed = figure_matrix([0., lift, 0.], 0., scale, &hull, 0.);
                let mut posed = IkPose {
                    rig: &m.rig,
                    profile: &profile,
                    locals: &mut locals,
                    worlds: &mut worlds,
                    placed,
                };
                let step = |x: f32, _: f32| if x > 0. { h * 0.04 } else { 0. };
                fit(backend.solver(), &mut posed, &hull, h, 0., step, [0.; 2]);
                for (_, gap) in probes(&posed, &hull, 0., h, &step) {
                    assert!(gap.abs() < 0.012, "{name} {backend:?} error {gap} m");
                }
                // The lead boot must visibly clear the same tread while
                // the second boot still supports the actor.
                let before = probes(&posed, &hull, 0., h, &step);
                let advance = Advance::sample(-0.34, Vec3::new(0., 0., h * 0.44), h);
                let arc = AttackFeet::default().plant(
                    backend.solver(),
                    &mut posed,
                    &hull,
                    h,
                    &advance,
                    &step,
                );
                fit(backend.solver(), &mut posed, &hull, h, 0., step, arc);
                let after = probes(&posed, &hull, 0., h, &step);
                assert!(
                    after[0].0 > before[0].0 + 0.015,
                    "{name} {backend:?} boot failed to lift {before:?} -> {after:?}"
                );
                assert!(
                    after[1].1.abs() < 0.015,
                    "{name} {backend:?} lost support {after:?}"
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "sole_contact_tests.rs"]
mod sole_contact_tests;

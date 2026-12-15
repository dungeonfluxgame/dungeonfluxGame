//! Presentation-only handoff between the battle animator and df-anim rigid bodies.
//! Capture the rendered rig after IK. A fall never moves a combatant's rules square.
use df_rig::{SocketFrame, WeaponMeta};
use std::sync::{Arc, OnceLock};

use df_anim::{
    CombatCatalog, CombatMove, DownReaction, Handedness, MotionFit, RagdollBackend, RagdollBody,
    RagdollMode, RagdollPoint, RagdollPose, RagdollRecovery, RagdollReflex, RagdollSetup,
    RagdollSolver, SurfaceHit, TerrainSurface, WeightClass, create_ragdoll,
};
use df_rig::{
    Mat4, Quat, Rig, RigProfile, StandardBone, StandardClip, StandardPose, Transform, Vec3,
    WeaponClass,
};

use crate::{figures::Pose, wire::GridView};

pub(crate) struct Floor<'a> {
    pub grid: &'a GridView,
    pub fallback: f32,
}

impl Floor<'_> {
    pub fn height(&self, x: f32, z: f32) -> f32 {
        crate::dice_floor::surface(self.grid, x, z).unwrap_or(self.fallback)
    }

    /// Surface normal estimated by central finite differences across roughly half a boot length,
    /// clamping sudden vertical ledges so walls and steps never invert an ankle.
    pub fn normal(&self, x: f32, z: f32) -> Vec3 {
        const STEP_M: f32 = 0.16;
        const LEDGE_M: f32 = 0.28;
        let h0 = self.height(x, z);
        let sample = |nx, nz| {
            let h = self.height(nx, nz);
            if (h - h0).abs() > LEDGE_M { h0 } else { h }
        };
        let dx = (sample(x + STEP_M, z) - sample(x - STEP_M, z)) / (2.0 * STEP_M);
        let dz = (sample(x, z + STEP_M) - sample(x, z - STEP_M)) / (2.0 * STEP_M);
        Vec3::new(-dx, 1.0, -dz).normalized().unwrap_or(Vec3::UP)
    }
}

impl TerrainSurface for Floor<'_> {
    fn sample(&self, x: f32, z: f32) -> SurfaceHit {
        SurfaceHit {
            height_y_m: self.height(x, z),
            normal: self.normal(x, z),
            walkable: true,
        }
    }
}

#[derive(Default)]
struct Sample {
    locals: Vec<Transform>,
    placed: Option<Mat4>,
    at_ms: f64,
    base: Vec3,
}

impl Sample {
    fn body(&self, rig: &Rig, profile: &RigProfile) -> Option<RagdollPose> {
        let placed = self.placed?;
        let mut worlds = Vec::new();
        rig.world_matrices(&self.locals, &mut worlds);
        RagdollPose::from_rig(rig, profile, &worlds, &placed)
    }
}

struct Impact {
    direction: Vec3,
    heavy: bool,
    at_ms: f64,
}

pub(crate) struct Frame<'a> {
    pub rig: &'a Rig,
    pub profile: &'a RigProfile,
    pub floor: Floor<'a>,
    pub condition: Pose,
    pub zero_hp: bool,
    pub base: Vec3,
    pub now_ms: f64,
    pub urgent: bool,
    pub motions: Option<&'a crate::motion_driver::MotionLibrary>,
}

pub(crate) struct PhysicalPose {
    pub pose: StandardPose,
    pub placed: Mat4,
}

struct Fall {
    solver: Option<Box<dyn RagdollSolver>>,
    entry: StandardPose,
    current: StandardPose,
    origin: Mat4,
    base: Vec3,
    elapsed: f32,
    reflex: RagdollReflex,
    entering: Option<Arc<StandardClip>>,
    recovery: Option<Recovery>,
    settled_boots: Option<SettledBoots>,
    thud_emitted: bool,
}

struct SettledBoots {
    worlds: Vec<Mat4>,
    shadows: Vec<[f32; 4]>,
}

struct Recovery {
    plan: RagdollRecovery,
    clip: Arc<StandardClip>,
    phase: f32,
}

#[derive(Default)]
pub(crate) struct Falls {
    previous: Sample,
    last: Sample,
    impact: Option<Impact>,
    fall: Option<Box<Fall>>,
    was_down: bool,
    drop: Option<(CombatMove, u64)>,
    rise: Option<u64>,
}

impl Falls {
    /// True while a ragdoll physics solver or get-up recovery clip is actively stepping.
    pub(crate) fn is_active_physics(&self) -> bool {
        self.fall
            .as_ref()
            .is_some_and(|fall| fall.solver.is_some() || fall.recovery.is_some())
    }

    /// The condition change owns timing. A fall can land on either side,
    /// so the get-up cue supplies its take and the settled chest picks the side.
    pub fn cue(&mut self, key: &str, variation: u64) -> bool {
        match df_anim::MotionMove::from_key(key) {
            Some(df_anim::MotionMove::Combat(movement)) if movement.holds() => {
                self.drop = Some((movement, variation));
            }
            Some(df_anim::MotionMove::Combat(
                CombatMove::GetUpFromFront | CombatMove::GetUpFromBack,
            )) => {
                self.rise = Some(variation);
            }
            _ => return false,
        }
        true
    }

    pub fn first_seen(&mut self, condition: Pose) {
        self.was_down = condition != Pose::Standing;
    }

    pub fn remember(&mut self, locals: &[Transform], placed: Mat4, base: Vec3, now_ms: f64) {
        // Paused frames must not overwrite the last measurable velocity.
        if now_ms > self.last.at_ms {
            std::mem::swap(&mut self.previous, &mut self.last);
        }
        self.last.at_ms = now_ms;
        self.last.placed = Some(placed);
        self.last.base = base;
        self.last.locals.clear();
        self.last.locals.extend_from_slice(locals);
    }

    /// Reuse the final skinned fit once a body has gone to sleep at this
    /// placement. A new fall, movement or recovery invalidates the fit.
    pub fn fit_fallen_boots(
        &mut self,
        floor: &Floor<'_>,
        ik: &dyn df_rig::IkSolver,
        pose: &mut df_rig::IkPose<'_>,
        footing: &crate::animator::Footing,
        height: f32,
        contacts: &mut Vec<[f32; 4]>,
    ) -> Option<[f32; 2]> {
        let fall = self.fall.as_mut()?;
        if fall.reflex != RagdollReflex::Off || fall.recovery.is_some() {
            return None;
        }
        if let Some(rest) = &fall.settled_boots
            && self.last.placed == Some(pose.placed)
            && self.last.locals.len() == pose.locals.len()
        {
            pose.locals.copy_from_slice(&self.last.locals);
            pose.worlds.copy_from_slice(&rest.worlds);
            contacts.extend_from_slice(&rest.shadows);
            return None;
        }
        let start = contacts.len();
        let gaps = floor.fit_boots(ik, pose, footing, height, fall.elapsed, contacts);
        if fall.solver.is_none() {
            fall.settled_boots = Some(SettledBoots {
                worlds: pose.worlds.to_vec(),
                shadows: contacts[start..].to_vec(),
            });
        }
        Some(gaps)
    }

    pub fn blast(&mut self, origin: [f32; 3], caster: Option<[f32; 3]>, at_ms: f64) {
        let delta = self.last.base - Vec3::from_array(origin);
        let source = if delta.x.hypot(delta.z) < 0.1 {
            caster.unwrap_or(origin)
        } else {
            origin
        };
        self.impact(source, true, at_ms);
    }

    pub fn impact(&mut self, source: [f32; 3], heavy: bool, at_ms: f64) {
        let offset = self.last.base - Vec3::from_array(source);
        if let Some(direction) = Vec3::new(offset.x, 0., offset.z).normalized() {
            self.impact = Some(Impact {
                direction,
                heavy,
                at_ms,
            });
        }
    }

    fn start(&mut self, frame: &Frame<'_>) -> Option<Box<Fall>> {
        let body = self.last.body(frame.rig, frame.profile)?;
        let origin = self.last.placed?;
        let mut dt = ((self.last.at_ms - self.previous.at_ms) * 0.001) as f32;
        let previous = self
            .previous
            .body(frame.rig, frame.profile)
            .filter(|previous| {
                let travel =
                    (body.point(RagdollPoint::Hips) - previous.point(RagdollPoint::Hips)).length();
                (0.001..0.16).contains(&dt) && travel < 0.6
            });
        // A discontinuity in a clip or a hard turn is not a physical launch.
        if let Some(previous) = &previous {
            for p in RagdollPoint::ALL {
                dt = dt.max((body.point(p) - previous.point(p)).length() / 5.);
            }
            for b in RagdollBody::ALL {
                dt = dt.max(body.body_frame(b).angle_to(previous.body_frame(b)) / 14.);
            }
        }
        let impact = self
            .impact
            .take()
            .filter(|hit| !self.was_down && (-100.0..2200.).contains(&(frame.now_ms - hit.at_ms)));
        let reflex = frame.reflex();
        let setup = RagdollSetup {
            pose: &body,
            previous: previous.as_ref(),
            frame_s: dt,
            mode: if self.was_down || impact.as_ref().is_some_and(|hit| hit.heavy) {
                RagdollMode::Knockback
            } else {
                RagdollMode::Collapse
            },
            terrain: &frame.floor,
            reflex,
        };
        let mut solver = create_ragdoll(RagdollBackend::Rapier, &setup)
            .or_else(|_| {
                create_ragdoll(
                    RagdollBackend::Xpbd,
                    &RagdollSetup {
                        reflex: RagdollReflex::Off,
                        ..setup
                    },
                )
            })
            .ok()?;
        if let Some(hit) = impact {
            let force = if hit.heavy { 34. } else { 17. };
            solver.apply_impulse(RagdollBody::Chest, hit.direction * force);
            solver.apply_impulse(RagdollBody::Hips, hit.direction * (0.36 * force));
        }
        let entry = frame.profile.standard_pose(frame.rig, &self.last.locals);
        let default = if frame.condition == Pose::Dead {
            CombatMove::DeathCollapse
        } else {
            CombatMove::Knockdown
        };
        let (movement, take) = self.drop.take().unwrap_or((default, 0));
        // A dying figure already on the floor simply stops defending itself.
        let entering = frame
            .motions
            .filter(|_| !self.was_down)
            .and_then(|library| library.fall_clip(movement, take));
        Some(Box::new(Fall {
            entering,
            solver: Some(solver),
            current: entry.clone(),
            entry,
            origin,
            base: self.last.base,
            elapsed: 0.,
            reflex,
            recovery: None,
            settled_boots: None,
            thud_emitted: self.was_down,
        }))
    }

    pub fn update(
        &mut self,
        frame: &Frame<'_>,
        animated: &StandardPose,
        placed: Mat4,
    ) -> Option<PhysicalPose> {
        if frame.now_ms < self.last.at_ms {
            *self = Self::default();
        }
        let down = frame.condition != Pose::Standing;
        // Rebuild from the last rendered pose on a change of reflex, with
        // neither a fresh impulse nor a second collapse on the way to death.
        let reflex = frame.reflex();
        let changed = self.fall.as_ref().is_some_and(|fall| fall.reflex != reflex);
        let resume = self.fall.is_none() && frame.condition == Pose::Down && frame.zero_hp;
        if down && (!self.was_down || changed || resume) {
            self.fall = self.start(frame).or_else(|| self.fall.take());
        }
        self.was_down = down;
        let fall = self.fall.as_mut()?;
        let dt = ((frame.now_ms - self.last.at_ms) * 0.001).clamp(0., 0.10) as f32;
        if down {
            fall.advance(dt);
            let delta = (frame.base - fall.base).to_array();
            for (n, d) in delta.into_iter().enumerate() {
                fall.origin.0[12 + n] += d;
            }
            fall.base = frame.base;
            return Some(PhysicalPose {
                pose: fall.current.clone(),
                placed: fall.origin,
            });
        }
        let result = fall.recover(dt, frame, animated, placed, self.rise.take().unwrap_or(0));
        if result.is_none() {
            self.fall = None;
        }
        result
    }

    /// Emits a one-shot world-space impact point on the exact frame a collapsing body's hips or
    /// chest reaches the floor, scaled by `height_m` so goblins, humans and ogres time accurately.
    pub fn check_body_impact(
        &mut self,
        profile: &RigProfile,
        worlds: &[Mat4],
        placed: Mat4,
        floor: &Floor<'_>,
        height_m: f32,
    ) -> Option<[f32; 3]> {
        let fall = self.fall.as_mut()?;
        if fall.thud_emitted || fall.elapsed < 0.14 || fall.recovery.is_some() {
            return None;
        }
        let sample = |bone| {
            let joint = profile.node(bone)?;
            let at = placed.transform_point(worlds.get(joint)?.translation());
            let fy = floor.height(at.x, at.z);
            Some((at, at.y - fy, fy))
        };
        let scale = height_m.max(0.8);
        let hips = sample(StandardBone::Hips);
        let chest = sample(StandardBone::Chest);
        let hips_hit = hips.is_some_and(|(_, gap, _)| gap <= 0.14 * scale);
        let chest_hit = chest.is_some_and(|(_, gap, _)| gap <= 0.22 * scale);
        if hips_hit || chest_hit || fall.elapsed >= 1.15 {
            fall.thud_emitted = true;
            let (at, _, fy) = chest.or(hips)?;
            return Some([at.x, fy, at.z]);
        }
        None
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn recovery_catalog() -> Option<&'static CombatCatalog> {
    static CATALOG: OnceLock<Option<CombatCatalog>> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            let class = WeaponClass::OneHandedBlade;
            let mut catalog =
                CombatCatalog::synthesized(class, Handedness::Right, WeightClass::Medium).ok()?;
            if let Ok(Some(database)) = crate::performance::library() {
                database.fill_catalog(&mut catalog, class, MotionFit::WholeBody);
            }
            Some(catalog)
        })
        .as_ref()
}

impl Fall {
    fn advance(&mut self, dt: f32) {
        let Some(solver) = self.solver.as_mut() else {
            return;
        };
        if dt <= 0. {
            return;
        }
        // Rapier accumulates 60 Hz substeps. Stop retaining a physics world for a
        // motionless body, including a joint that never sleeps on rough terrain.
        self.elapsed += dt;
        solver.step(dt);
        let body = solver.to_standard_pose();
        self.current = if let Some(clip) = self.entering.as_ref().filter(|_| self.elapsed < 0.32) {
            // The impulse is already running. Show the authored reaction first,
            // then hand the limbs to physics before ground contact.
            let reaction = clip.sample(self.elapsed, false);
            self.entry
                .blend(&reaction, ease(self.elapsed / 0.10))
                .blend(&body, ease((self.elapsed - 0.08) / 0.24))
        } else if self.elapsed < 0.11 {
            self.entry.blend(&body, ease(self.elapsed / 0.11))
        } else {
            body
        };
        // A recoverable fighter keeps the engine's active muscle targets.
        // Other bodies can release the physics world once they settle.
        let active = matches!(
            self.reflex,
            RagdollReflex::Defend {
                once_down: DownReaction::Writhe
            }
        ) && solver.backend() == RagdollBackend::Rapier;
        if !active && ((self.elapsed > 1.4 && solver.is_settled()) || self.elapsed >= 5.) {
            self.solver = None;
        }
    }

    fn recover(
        &mut self,
        dt: f32,
        frame: &Frame<'_>,
        animated: &StandardPose,
        placed: Mat4,
        variation: u64,
    ) -> Option<PhysicalPose> {
        self.solver = None;
        let catalog = recovery_catalog()?;
        let Recovery { plan, clip, phase } = self.recovery.get_or_insert_with(|| {
            // Plan against the exact lying pose that will be sampled. A different
            // take's hip offset would pop the body sideways on the first frame.
            let mut fitted = catalog.clone();
            if let Some(library) = frame.motions {
                for movement in [CombatMove::GetUpFromBack, CombatMove::GetUpFromFront] {
                    if let Some(clip) = library.fall_clip(movement, variation) {
                        fitted.set_imported(movement, clip, None);
                    }
                }
            }
            let plan = RagdollRecovery::plan(&self.current, &fitted);
            Recovery {
                clip: Arc::clone(&fitted.action(plan.get_up).clip),
                plan,
                phase: 0.,
            }
        });
        // If the rules already started the next movement or attack, yield promptly.
        *phase += dt / if frame.urgent { 0.33 } else { 1.35 };
        if *phase >= 1. {
            return None;
        }
        let sample = clip.sample(clip.duration_s() * *phase, false);
        let pose = plan
            .pose
            .blend(&sample, ease(*phase / 0.22))
            .blend(animated, ease((*phase - 0.70) / 0.30));

        // Rotate about the rig's own rest hip, not its file origin. Settle the
        // root back on the live mover only as the feet come under the torso.
        let scale = self.origin.transform_vector(Vec3::UP).length();
        let turn = Quat::from_axis_angle(Vec3::UP, plan.heading_rad);
        let local_hip = self.origin.inverse_affine()?.transform_point(self.base);
        let offset =
            local_hip - turn.rotate(local_hip) + plan.origin * frame.profile.hip_height_m();
        let start = self.origin.transform_point(offset);
        let r = ease((*phase - 0.12) / 0.88);
        let placed = Transform {
            translation: start.lerp(placed.translation(), r),
            rotation: (self.origin.rotation_quat() * turn).slerp(placed.rotation_quat(), r),
            scale: Vec3::ONE * scale,
        }
        .matrix();
        Some(PhysicalPose { pose, placed })
    }
}

impl Frame<'_> {
    fn reflex(&self) -> RagdollReflex {
        let once_down = match self.condition {
            Pose::Prone => DownReaction::CoverUp,
            Pose::Down if self.zero_hp => DownReaction::Writhe,
            Pose::Down => DownReaction::BlackOut,
            Pose::Standing | Pose::Dead => return RagdollReflex::Off,
        };
        RagdollReflex::Defend { once_down }
    }
}

impl Floor<'_> {
    /// Limits on the retargeted fall can put the skinned toe well below
    /// the physical capsule. Correct the weighted boot, keeping the
    /// ankle's horizontal contact, orientation and the current knee plane.
    fn fit_boots(
        &self,
        ik: &dyn df_rig::IkSolver,
        pose: &mut df_rig::IkPose<'_>,
        footing: &crate::animator::Footing,
        height: f32,
        elapsed: f32,
        contacts: &mut Vec<[f32; 4]>,
    ) -> [f32; 2] {
        use StandardBone::*;
        use df_rig::{LegIkConfig, LegSide};
        let boots = |pose: &df_rig::IkPose<'_>| {
            let mut lowest = [(f32::INFINITY, Vec3::ZERO); 2];
            for p in footing.support.iter().take_while(|p| p.leg.is_some()) {
                let at = pose.placed.transform_point(p.position(pose.worlds));
                let gap = at.y - self.height(at.x, at.z);
                let boot = &mut lowest[usize::from(p.leg == Some(LegSide::Right))];
                if gap < boot.0 {
                    *boot = (gap, at);
                }
            }
            lowest
        };
        let mut lowest = boots(pose);
        // After the torso lands, a shin capsule can hold a heel just above
        // the surface. Settle only near-ground boots, fading out on a raised
        // knee, a ledge or an airborne torso. Keep the initial tumble free.
        let torso = [Hips, Chest].map(|bone| {
            let Some(joint) = pose.profile.node(bone) else {
                return 0.;
            };
            let at = pose
                .placed
                .transform_point(pose.worlds[joint].translation());
            let gap = at.y - self.height(at.x, at.z);
            ease((0.17 - gap / height) / 0.06)
        });
        let settle = ease((elapsed - 0.72) / 0.40) * torso[0].min(torso[1]);
        let desired = lowest.map(|(gap, _)| {
            if !gap.is_finite() || gap <= 0. {
                return 0.;
            }
            let near = ease((0.24 - gap / height) / 0.06);
            gap * (1. - settle * near)
        });
        let limits =
            std::array::from_fn::<_, 2, _>(|i| (lowest[i].0 - desired[i]).abs().min(height * 0.28));
        // Skin weights can pull a toe along with the shin. Reproject once
        // after bending to keep the weighted surface at its target.
        for pass in 0..2 {
            let mut moved = false;
            for (i, (side, upper, lower, foot)) in [
                (LegSide::Left, LeftUpperLeg, LeftLowerLeg, LeftFoot),
                (LegSide::Right, RightUpperLeg, RightLowerLeg, RightFoot),
            ]
            .into_iter()
            .enumerate()
            {
                let gap = lowest[i].0 - desired[i];
                if !gap.is_finite()
                    || limits[i] <= 0.0005
                    || (pass == 1 && gap.abs() < height * 0.0015)
                {
                    continue;
                }
                let point = |b| {
                    Some(
                        pose.placed
                            .transform_point(pose.worlds.get(pose.profile.node(b)?)?.translation()),
                    )
                };
                let (Some(hip), Some(knee), Some(ankle)) =
                    (point(upper), point(lower), point(foot))
                else {
                    continue;
                };
                let Some(axis) = (ankle - hip).normalized() else {
                    continue;
                };
                let bend = knee - hip;
                let offset = bend - axis * axis.dot(bend);
                let front = pose
                    .profile
                    .bone_front(upper, pose.worlds)
                    .map(|v| pose.placed.rotation_quat().rotate(v))
                    .unwrap_or(Vec3::UP);
                let pole = offset
                    .normalized()
                    .filter(|_| offset.length() > height * 0.008)
                    .unwrap_or(front);
                let delta = (-gap).clamp(-limits[i], limits[i]);
                moved |= ik
                    .solve_leg(
                        pose,
                        ankle + Vec3::UP * delta,
                        pole,
                        LegIkConfig {
                            side,
                            max_reach_share: 0.9995,
                            ..Default::default()
                        },
                    )
                    .applied;
            }
            if !moved {
                break;
            }
            lowest = boots(pose);
        }
        for (gap, at) in lowest {
            if gap < height * 0.03 {
                contacts.push([at.x, at.y - gap, at.z, height * 0.08 - gap.max(0.)]);
            }
        }
        lowest.map(|(gap, _)| gap)
    }
}

impl Frame<'_> {
    pub fn ground_body(
        &self,
        placed: &mut Mat4,
        worlds: &[Mat4],
        height: f32,
        contacts: &mut Vec<[f32; 4]>,
    ) {
        // The skinned rig can differ from the rigid capsules after joint limits.
        // Resolve residual penetration without replacing the solver's airborne arc.
        use StandardBone::*;
        let probes = [
            (Hips, 0.074),
            (Chest, 0.08),
            (Head, 0.068),
            (LeftLowerLeg, 0.034),
            (RightLowerLeg, 0.034),
            (LeftFoot, 0.026),
            (RightFoot, 0.026),
            (LeftLowerArm, 0.026),
            (RightLowerArm, 0.026),
            (LeftHand, 0.02),
            (RightHand, 0.02),
        ]
        .map(|(bone, radius)| {
            let at = placed.transform_point(worlds.get(self.profile.node(bone)?)?.translation());
            Some((at, self.floor.height(at.x, at.z), radius * height))
        });
        let lift = probes
            .iter()
            .flatten()
            .map(|(at, y, r)| y + r - at.y)
            .fold(0., f32::max)
            .min(height * 0.10);
        placed.0[13] += lift;
        for (index, probe) in probes.into_iter().enumerate() {
            let Some((at, y, r)) = probe else { continue };
            let gap = (at.y + lift - y - r).max(0.);
            // Hips and chest support a wide contact patch. A boot-sized
            // Gaussian disappears entirely under the prone silhouette.
            // Use the same atlas slots and fade before airborne poses.
            let spread = if index < 2 { 3.75 } else { 2.3 };
            let radius = spread * r * (1. - gap / (2.3 * r).max(1e-5));
            if radius > 0.025 {
                contacts.push([at.x, y, at.z, radius]);
            }
        }
    }
}

/// Local offset of the last animated grip or sling, including two-hand and
/// bow adjustments. It stays relative to the moving bone as the arm goes slack.
pub(crate) struct Carry(SocketFrame);

impl Carry {
    pub fn from_world(socket: SocketFrame, held: SocketFrame) -> Self {
        let inverse = socket.rotation.inverse();
        Self(SocketFrame {
            origin: inverse.rotate(held.origin - socket.origin),
            rotation: (inverse * held.rotation).normalized(),
        })
    }

    pub fn follow(
        &self,
        socket: SocketFrame,
        meta: &WeaponMeta,
        scale: f32,
        floor: &Floor<'_>,
    ) -> SocketFrame {
        let mut held = SocketFrame {
            origin: socket.origin + socket.rotation.rotate(self.0.origin),
            rotation: (socket.rotation * self.0.rotation).normalized(),
        };
        let z = Vec3::new(0., 0., 1.);
        let (axis, tip) = match meta.class {
            WeaponClass::Crossbow => (z, meta.tip_offset_m[2]),
            WeaponClass::Bow => (
                Vec3::UP,
                meta.bowstring_top_m.map_or(0.5 * meta.length_m, |p| p[1]),
            ),
            _ => (Vec3::UP, meta.tip_offset_m[1]),
        };
        let along = held.rotation.rotate(axis);
        let distance = scale
            * if along.y < 0. {
                tip.max(0.)
            } else {
                (meta.length_m - tip).max(0.)
            };
        let end = held.origin + along * (-along.y.signum() * distance);
        let floor_y = floor.height(end.x, end.z) + 0.016;
        if end.y < floor_y && distance > 0.01 {
            // Pivot about the grip instead of letting a long prop disappear below the scan.
            let y = along.y.signum() * ((held.origin.y - floor_y) / distance).clamp(0., 1.);
            let horizontal = Vec3::new(along.x, 0., along.z).normalized().unwrap_or(z);
            let tangent = horizontal * (1. - y * y).sqrt() + Vec3::UP * y;
            held.rotation = (Quat::from_to(along, tangent) * held.rotation).normalized();
        }
        held
    }
}

#[derive(Default)]
pub(crate) struct FallTint {
    previous: Option<(Pose, [f32; 3])>,
    transition: Option<(f64, [f32; 3], bool)>,
}

impl FallTint {
    pub fn sample(&mut self, pose: Pose, target: [f32; 3], now_ms: f64) -> [f32; 3] {
        if let Some((last, tint)) = self.previous
            && last != pose
        {
            self.transition = Some((now_ms, tint, last == Pose::Standing));
        }
        let mut colour = target;
        if let Some((at, from, falling)) = self.transition {
            let t = if falling {
                (now_ms - at - 480.) / 720.
            } else {
                (now_ms - at) / 350.
            };
            let mix = ease(t as f32);
            colour = std::array::from_fn(|i| from[i] + (target[i] - from[i]) * mix);
            if t >= 1. || now_ms < at {
                self.transition = None;
                colour = target;
            }
        }
        self.previous = Some((pose, colour));
        colour
    }
}

#[cfg(test)]
#[path = "battle_fall_tests.rs"]
mod tests;

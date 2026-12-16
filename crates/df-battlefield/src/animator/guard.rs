//! Post-pose gaze tracking, combat guard steering, hit-recoil layers, portraits, and carry holds.

use df_rig::{Quat, StandardBone, StandardPose, WeaponClass};

use crate::models::AnimState;
#[cfg(any(target_arch = "wasm32", test))]
use crate::models::ModelManifest;
use crate::performance::Performance;

#[cfg(any(target_arch = "wasm32", test))]
use super::feed::release_ms_for;
#[cfg(any(target_arch = "wasm32", test))]
use super::math::IDLE_PHASE_SPAN_MS;
use super::math::{
    X, Y, Z, about, body_turn, ease, ease_window, exp_approach, rotate_in_frame, slerp_bones,
    step_unit,
};
use super::procedural::{
    brace_for_hit, breathe, flinch, gesture_arm, portrait_gesture, settle_hit,
};
#[cfg(any(target_arch = "wasm32", test))]
use super::sole_contact;
use super::state::Animator;

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CarryState {
    pub mix: f32,
    pub lift: f32,
    pub at_ms: Option<f64>,
    pub rest_weight: f32,
    pub rest_ms: Option<f64>,
}

impl Animator {
    /// Aim the chest and head independently of the feet. Keep the authored action's
    /// spine twist while reaching, then resume the idle look. Settle into quiet
    /// breathing when the party has won or withdrawn.
    pub fn track(
        &mut self,
        pose: &mut StandardPose,
        bind: &StandardPose,
        offset: Option<[f32; 3]>,
        peaceful: bool,
        now_ms: f64,
    ) {
        let dt = self
            .gaze_at_ms
            .replace(now_ms)
            .map_or(0.1, |last| ((now_ms - last) * 0.001).max(0.) as f32);
        // A scripted victory is a full-body move while the rules are idle.
        if peaceful && self.playing.state == AnimState::Idle && self.cued_move().is_none() {
            let since = *self.relaxed_since.get_or_insert(now_ms);
            *pose = pose.blend(
                &breathe(bind, now_ms),
                ease(((now_ms - since) / 550.) as f32),
            );
        } else {
            self.relaxed_since = None;
        }
        // Keep a long idle from holding a locked elbow and a cocked
        // wrist at full extension. Let the incoming take own its action.
        if !peaceful
            && self.playing.state == AnimState::Idle
            && self.cued_move().is_none()
            && self.guard_class == Some(WeaponClass::OneHandedBlade)
        {
            let guard = ease(((now_ms - self.playing.started_ms) as f32) / 290.);
            let breath = (now_ms * 0.0031).sin() as f32;
            gesture_arm(
                pose,
                false,
                [1.12, 0.30, 0.32, 0.94 + 0.07 * breath],
                guard * 0.48,
            );
            if self.shield_share < 0.01 {
                gesture_arm(pose, true, [1.27, 0.04, 0.29, 0.77], guard * 0.41);
            }
        }
        // The physical hit precedes the damage die. A fatal cue can spend
        // that interval waiting for a floor pose, with no Hurt act at all.
        // Give it a reaction now, and keep a defender's arms close to the
        // existing guard instead of turning a stagger into an answering swing.
        let immobilized = self
            .cued_move()
            .is_some_and(|key| matches!(key, "restrained" | "stunned"));
        if immobilized {
            return;
        }
        let reacting = self
            .cued_move()
            .is_some_and(|key| key.starts_with("stagger") || key.starts_with("flinch"));
        let age = self.reaction_age_ms(reacting, now_ms);
        self.apply_hit_reaction(pose, peaceful, reacting, age, now_ms);
        self.update_gaze(pose, offset, peaceful, reacting, now_ms, dt);
        let (low_hit, roll_away) =
            self.apply_close_guard(pose, offset, peaceful, reacting, age, dt);
        self.apply_gaze_and_recoil(pose, peaceful, reacting, low_hit, roll_away, age);
        // The contact layer can add flexion to an already bent elbow.
        self.ik_backend.solver().enforce_limits(pose);
    }

    fn reaction_age_ms(&self, reacting: bool, now_ms: f64) -> f32 {
        // The reaction clip can lead the flash during hit-stop. Its clock
        // must not restart on the flash, or the legs jump up at contact.
        if reacting && let Some(engine) = &self.engine {
            engine.move_elapsed_s(now_ms) * 1000.
        } else if self.playing.state == AnimState::Hurt {
            (now_ms - self.playing.started_ms) as f32
        } else {
            self.impact_ms
                .map_or(f32::INFINITY, |at| (now_ms - at) as f32)
        }
    }

    fn apply_hit_reaction(
        &mut self,
        pose: &mut StandardPose,
        peaceful: bool,
        reacting: bool,
        age: f32,
        now_ms: f64,
    ) {
        if !peaceful
            && (reacting || age < 1300.)
            && matches!(self.playing.state, AnimState::Idle | AnimState::Hurt)
        {
            brace_for_hit(
                pose,
                self.guard_before_hit.as_ref(),
                age,
                reacting || self.playing.state == AnimState::Hurt,
            );
        } else if !peaceful && self.playing.state == AnimState::Idle && self.cued_move().is_none() {
            self.guard_before_hit = Some(pose.clone());
        }
        // Ease through the damage-roll pause. The short contact is followed by
        // a slower contraction and release. This is identical for lethal and
        // nonlethal blows until the roll has been revealed.
        if !peaceful
            && self.engine.is_some()
            && let Some(at) = self.impact_ms
            && matches!(self.playing.state, AnimState::Hurt | AnimState::Idle)
            && (self.cued_move().is_none() || reacting)
        {
            let age = (now_ms - at) as f32;
            if reacting {
                // The clip may start before the flash. Keep its footwork
                // continuous but accent the exact contact on the upper body.
                // The stop can hold age zero for two TV frames. Take
                // the initial impulse at contact, then blend into the
                // authored recoil without moving its root or feet.
                if age >= 0. {
                    let accent = 0.36 - 0.10 * ease(age / 72.);
                    flinch(pose, accent * (1. - ease((age - 62.) / 235.)));
                }
            }
            settle_hit(pose, age);
        }
        // The engine has its own recoil below. Adding the fallback bend
        // as well throws the chest clear of the incoming hand too early.
        if self.playing.state == AnimState::Hurt && !reacting {
            // Preserve the imported flinch while giving small rigs a readable
            // recoil at battle-camera scale. Feet and the walk path stay fixed.
            let t = ((now_ms - self.playing.started_ms) * 0.001) as f32;
            let impulse = ease_window(t, -0.022, 0.098, 0.14, 0.47);
            // Shift the pelvis back over bent knees. The equal and opposite ankle
            // rotation keeps the soles level and the shins under the moving hips.
            let bend = 0.25 * impulse;
            let mut travel = pose.hips_travel();
            travel.z -= 0.5 * bend.sin();
            travel.y -= 0.5 * (1. - bend.cos());
            pose.set_hips_travel(travel);
            for (thigh, ankle) in [
                (StandardBone::LeftUpperLeg, StandardBone::LeftFoot),
                (StandardBone::RightUpperLeg, StandardBone::RightFoot),
            ] {
                pose.turn(thigh, about(X, -bend));
                pose.turn(ankle, about(X, bend));
            }
            pose.turn(StandardBone::Spine, about(X, -0.145 * impulse));
            pose.turn(StandardBone::Chest, about(X, -0.155 * impulse));
            pose.turn(StandardBone::Head, about(X, -0.064 * impulse));
        }
    }

    fn update_gaze(
        &mut self,
        pose: &StandardPose,
        offset: Option<[f32; 3]>,
        peaceful: bool,
        reacting: bool,
        now_ms: f64,
        dt: f32,
    ) {
        let mut desired = [0.; 3];
        let striking = matches!(
            self.playing.state,
            AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
        );
        if (!peaceful || self.relaxed_since.is_some())
            && let Some([x, y, z]) = offset
            && x.hypot(z) > 0.001
            && (striking
                || reacting
                || matches!(
                    self.playing.state,
                    AnimState::Idle
                        | AnimState::Walk
                        | AnimState::Run
                        | AnimState::Ranged
                        | AnimState::Cast
                ))
        {
            let facing = body_turn(pose, StandardBone::Head).rotate(Z);
            let chest = body_turn(pose, StandardBone::UpperChest).rotate(Z);
            let bearing = x.atan2(z) - self.heading.unwrap_or_default();
            // Some guards counter-rotate the head against a side-on chest.
            // Steering both from the head alone leaves the torso facing away.
            // Keep the side-on stance while the head stays on the moving
            // target during draw, release and follow-through.
            // Preserve the take's shoulder turn. Let the neck compensate
            // for the torso during the swing to keep the eyes on the other actor.
            let chest_limit = if striking {
                0.12
            } else if peaceful {
                0.36
            } else if self.playing.state == AnimState::Ranged {
                0.48
            } else {
                0.78
            };
            let torso = crate::follow::wrapped(bearing - chest.x.atan2(chest.z))
                .clamp(-chest_limit, chest_limit);
            let gaze = crate::follow::wrapped(bearing - facing.x.atan2(facing.z) - torso);
            desired = [
                torso,
                gaze.clamp(-0.85, 0.85),
                (facing.y.atan2(facing.x.hypot(facing.z)) - y.atan2(x.hypot(z))).clamp(-0.54, 0.65),
            ];
        }
        if let Some(since) = self.relaxed_since {
            let elapsed = (now_ms - since) as f32;
            let glance = ease_window(elapsed, 180., 740., 2800., 980.);
            desired = desired.map(|angle| angle * glance);
        }
        for (value, goal) in self.gaze.iter_mut().zip(desired) {
            *value = exp_approach(*value, goal, 14., dt);
        }
    }

    fn apply_close_guard(
        &mut self,
        pose: &mut StandardPose,
        offset: Option<[f32; 3]>,
        peaceful: bool,
        reacting: bool,
        age: f32,
        dt: f32,
    ) -> (bool, bool) {
        let hafted = self.engine_weapon() == Some(Some(WeaponClass::TwoHandedHafted));
        // A low hit under a broad guard turns the defender off axis.
        // Keep explicit left/right takes authoritative. Alternate the
        // shoulder on repeated front reactions using the damage variant.
        let low_hit = reacting
            && hafted
            && self.playing.state == AnimState::Hurt
            && self.cued_move().is_some_and(|key| key.ends_with("_front"))
            && offset.is_some_and(|[_, y, _]| y < -0.58);
        let roll_away = low_hit && !self.playing.variant.is_multiple_of(2);
        let guarding = !peaceful
            && (hafted || self.engine_weapon() == Some(Some(WeaponClass::TwoHandedBlade)))
            && matches!(self.playing.state, AnimState::Idle | AnimState::Hurt)
            && (self.cued_move().is_none() || reacting);
        let near = offset.filter(|_| guarding).map_or(0., |[x, _, z]| {
            // A broad two-handed guard needs to clear the approach lane
            // before a shorter opponent steps inside the head of the club.
            if low_hit {
                // The incoming step leaves range again before the
                // flinch completes. Carry the guard through the recoil.
                let hold = ease_window(age, 0., 115., 330., 400.);
                ease((3.8 - x.hypot(z)) / 1.35).max(hold)
            } else if hafted {
                ease((2.2 - x.hypot(z)) / 0.85)
            } else {
                ease((2.5 - x.hypot(z)) / 0.86)
            }
        });
        self.close_guard = exp_approach(self.close_guard, near, 16., dt);
        // A short entrant can walk under the forward grip. Use the
        // sightline slope, independent of each rig's height, to keep the
        // guard outboard. Level opponents still need full rib clearance.
        let low = offset.map_or(0., |[x, y, z]| {
            ease((-y / x.hypot(z).max(0.01) - 0.10) / 0.25)
        });
        self.low_guard = exp_approach(self.low_guard, low, 18., dt);
        if self.close_guard > 0.002 && !self.off_feet() {
            // Keep the point on the outside of the opponent as they close.
            // Ease both arms back into the authored take before contact.
            // A large prop carries its weight down while the chest
            // recoils. Ease both arms together through the reaction.
            let give = if reacting {
                ease_window(age, 0., 87., 149., 295.)
            } else {
                0.
            };
            let drop = if roll_away {
                0.72
            } else if hafted {
                0.46
            } else {
                0.13
            };
            let lower = about(X, (0.27 + drop * give) * self.close_guard);
            let bearing = if low_hit {
                -0.96 + 0.42 * give
            } else if hafted {
                -0.38
            } else {
                -0.92
            };
            let outside = about(Y, bearing * self.close_guard);
            let delta = outside * lower;
            for (joint, parent) in [
                (StandardBone::LeftUpperArm, StandardBone::LeftShoulder),
                (StandardBone::RightUpperArm, StandardBone::RightShoulder),
            ] {
                let p = body_turn(pose, parent);
                rotate_in_frame(pose, joint, p, delta);
            }
        }
        (low_hit, roll_away)
    }

    fn apply_gaze_and_recoil(
        &self,
        pose: &mut StandardPose,
        peaceful: bool,
        reacting: bool,
        low_hit: bool,
        roll_away: bool,
        age: f32,
    ) {
        let [torso, gaze, pitch] = self.gaze;
        // Share steep sightlines with the neck. A deeper torso tilt pulls
        // the supporting shoulder out of reach during two-handed recovery.
        let trunk_pitch = pitch.clamp(-0.42, 0.48);
        let head_pitch = pitch + (pitch - trunk_pitch) * (0.30 / 0.70);
        for (bone, yaw, weight) in [
            (StandardBone::Spine, torso * 0.34, 0.10),
            (StandardBone::Chest, torso * 0.34, 0.10),
            (StandardBone::UpperChest, torso * 0.32, 0.10),
            (StandardBone::Neck, gaze * 0.52, 0.36),
            (StandardBone::Head, gaze * 0.48, 0.34),
        ] {
            let tilt = if matches!(bone, StandardBone::Neck | StandardBone::Head) {
                head_pitch
            } else {
                trunk_pitch
            };
            pose.turn(bone, about(Y, yaw) * about(X, tilt * weight));
        }
        // Keep the authored reaction's foot support. Transfer the impulse
        // through the ribs after gaze steering so looking at the attacker
        // cannot cancel the recoil or the delayed shoulder drop.
        if reacting && !peaceful && matches!(self.playing.state, AnimState::Hurt | AnimState::Idle)
        {
            let side = if roll_away || self.cued_move().is_some_and(|m| m.ends_with("_left")) {
                -1.
            } else {
                1.
            };
            let hit = if low_hit {
                // A very tall opponent needs to give ground visibly
                // while the smaller fighter is still in the close-up.
                ease_window(age, 0., 85., 186., 230.)
            } else {
                ease_window(age, 28., 110., 128., 220.)
            };
            let fold = ease_window(age, 130., 330., 535., 640.);
            let breath = ease_window(age, 265., 215., 590., 720.);
            pose.turn(
                StandardBone::Spine,
                about(X, -0.34 * hit + 0.18 * fold) * about(Z, side * 0.10 * fold),
            );
            pose.turn(
                StandardBone::Chest,
                about(X, -0.21 * hit + 0.13 * fold) * about(Y, side * 0.19 * hit),
            );
            pose.turn(StandardBone::Neck, about(X, 0.10 * hit + 0.13 * breath));
            pose.turn(StandardBone::Head, about(X, -0.19 * fold));
            if low_hit {
                let roll = ease_window(age, 0., 155., 310., 440.);
                pose.turn(
                    StandardBone::Chest,
                    about(Z, side * 0.20 * roll) * about(Y, side * 0.18 * hit),
                );
                pose.turn(
                    StandardBone::Neck,
                    about(X, 0.16 * roll) * about(Y, -side * 0.13 * roll),
                );
            }
        }
    }

    /// Enter on a live pose, then carry the gesture into a moving hold.
    /// Hidden characters wait for their own card. A late asset load must
    /// not pick up the end of somebody else's entrance.
    pub fn portrait(
        &mut self,
        pose: &mut StandardPose,
        id: &str,
        introducing: bool,
        peaceful: bool,
        visible: bool,
        now_ms: f64,
    ) {
        if !peaceful || !visible || self.playing.state != AnimState::Idle {
            self.portrait_start = None;
            return;
        }
        let (opening, start) = self.portrait_start.get_or_insert((introducing, now_ms));
        if *opening != introducing {
            *opening = introducing;
            *start = now_ms;
        }
        let time = ((now_ms - *start) / 1000.).max(0.) as f32;
        portrait_gesture(pose, id, introducing, time);
        self.ik_backend.solver().enforce_limits(pose);
    }

    /// A sword-and-shield guard keeps the main weapon's authored stance
    /// and uses the shield stance just for the arm wearing the strap.
    pub fn shield_guard(&mut self, pose: &mut StandardPose, strapped: bool, now_ms: f64) {
        let ready = strapped
            && matches!(
                self.state(),
                AnimState::Idle | AnimState::Walk | AnimState::Run
            )
            && self.cued_move().is_none();
        let step = self
            .gaze_at_ms
            .map_or(1., |at| ((now_ms - at) as f32 / 180.).clamp(0., 1.));
        self.shield_share = step_unit(self.shield_share, ready, step);
        if self.shield_share == 0. || !strapped {
            return;
        }
        if let Some(guard) =
            Performance::for_action(Some(WeaponClass::Shield), AnimState::Idle, 0, None, None)
        {
            let held = guard.sample((now_ms * 0.001) as f32);
            let share = ease(self.shield_share);
            slerp_bones(
                pose,
                &held,
                &[
                    StandardBone::LeftShoulder,
                    StandardBone::LeftUpperArm,
                    StandardBone::LeftLowerArm,
                ],
                share,
            );
            // Keep the strapped-shield wrist neutral along the forearm instead of copying
            // the idle clip's steep wrist droop.
            pose.set_rotation(
                StandardBone::LeftHand,
                pose.rotation(StandardBone::LeftHand)
                    .slerp(Quat::IDENTITY, share),
            );
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
impl Animator {
    /// Resolve newly streamed grips during a paused load. Keep the clocks
    /// for actions, travel, weapon changes and reactions frozen.
    pub(crate) fn settle_loaded_guard(&mut self) {
        if self.state() == AnimState::Idle
            && let Some(driver) = &mut self.engine
            && !driver.busy()
        {
            driver.settle_initial_guard();
            self.carry.rest_ms = None;
            self.carry.at_ms = None;
            self.gaze_at_ms = None;
        }
    }

    /// The host can return to idle before a motion finishes. Keep the
    /// original arm timing through locomotion, handover and recovery.
    pub(crate) fn resting_grip(&self, now_ms: f64) -> bool {
        self.engine_share() >= 0.999
            && self.cued_move().is_none()
            && self.engine_speed_m_s() < 0.01
            && self.state() == AnimState::Idle
            && !self.is_acting(now_ms)
    }

    /// Lift and nock while the recorded bow move is waiting to begin.
    pub(crate) fn waiting_draw(
        &self,
        manifest: &ModelManifest,
        now_ms: f64,
    ) -> Option<(u64, f32, bool)> {
        if self.state() != AnimState::Idle {
            return None;
        }
        let (seq, start) = self.engine.as_ref()?.waiting_draw(now_ms)?;
        let duration = release_ms_for(manifest, &self.profile, AnimState::Ranged, seq).max(1.);
        let t = ((now_ms - start) / duration) as f32;
        Some((seq, ease(t / 0.68), (0.1..1.).contains(&t)))
    }

    /// Keep the defensive step on the motion machine's reaction clock.
    /// The table can return to idle before the recovering boot lands.
    pub(crate) fn stagger_step(
        &self,
        now_ms: f64,
        height: f32,
        heading: f32,
    ) -> Option<sole_contact::Advance> {
        let key = self.cued_move()?;
        if !(key.starts_with("flinch") || key.starts_with("stagger"))
            || !matches!(self.playing.state, AnimState::Idle | AnimState::Hurt)
            || self.guard_before_hit.is_none()
            || self.off_feet()
        {
            return None;
        }
        let age = self.engine.as_ref()?.move_elapsed_s(now_ms);
        (age < 0.96).then(|| {
            sole_contact::Advance::catch_step(age, height, heading, key.ends_with("_left"))
        })
    }

    /// Establish a reachable two-palm guard before retargeting. The
    /// creator's unarmed idle needs the same shoulder spacing as battle.
    pub(crate) fn staff_guard(pose: &mut StandardPose, mix: f32, cast: f32, breath: f32) {
        // Bare-hand counter gestures spin the shoulders across the
        // casting line. Share the turn with the hips and keep the head up.
        use StandardBone::*;
        for (bone, amount) in [
            (Spine, 0.43),
            (Chest, 0.48),
            (UpperChest, 0.45),
            (Neck, 0.50),
            (Head, 0.40),
        ] {
            pose.set_rotation(
                bone,
                pose.rotation(bone).slerp(Quat::IDENTITY, amount * mix),
            );
        }
        // Put the supporting shoulder forward as the staff lifts. Share
        // the turn down the spine and keep the gaze on the cast line.
        for (joint, yaw) in [
            (Spine, -0.25),
            (Chest, -0.39),
            (UpperChest, -0.19),
            (Neck, 0.38),
            (Head, 0.40),
        ] {
            pose.turn(joint, about(Y, yaw * cast * mix));
        }
        let share = 0.97 * mix;
        gesture_arm(
            pose,
            false,
            [1.42, 0.21 + 0.31 * cast, 0.03, 1.03 + 0.035 * breath],
            share,
        );
        gesture_arm(
            pose,
            true,
            [
                1.42,
                0.62 + 0.31 * cast,
                -0.18,
                1.38 - 0.19 * cast + 0.035 * breath,
            ],
            share,
        );
    }

    /// Set the elbows and initial hand spacing before the measured grip solve.
    /// A bare-hand spell gesture can cross the forearms. Keep the staff in
    /// both hands and lift the whole diagonal through the spell instead.
    pub(crate) fn carry_arms(
        &mut self,
        pose: &mut StandardPose,
        staff: bool,
        sword_and_shield: bool,
        release_s: Option<f32>,
        now_ms: f64,
    ) {
        let dt = self
            .carry
            .at_ms
            .replace(now_ms)
            .map_or(1., |t| ((now_ms - t) * 0.001).max(0.) as f32);
        let ready = matches!(
            self.state(),
            AnimState::Idle | AnimState::Walk | AnimState::Run
        );
        let spell = staff && matches!(self.state(), AnimState::Cast | AnimState::Ranged);
        let target = if (staff || sword_and_shield) && (ready || spell) {
            1.
        } else {
            0.
        };
        self.carry.mix = exp_approach(self.carry.mix, target, 18., dt);
        let previous_lift = self.carry.lift;
        self.carry.lift = 0.;
        if self.carry.mix < 0.001 || !(staff || sword_and_shield) {
            return;
        }
        let breath = (now_ms * 0.0031).sin() as f32;
        if staff {
            let cast = release_s
                .filter(|_| spell)
                .map_or(0., |t| ease_window(t, -0.89, 0.68, 0.13, 0.64));
            let cast = cast.max(previous_lift - dt * 2.2);
            self.carry.lift = cast;
            Self::staff_guard(pose, self.carry.mix, cast, breath);
        } else {
            // Drop the shoulder and let the forearm lead from the elbow.
            // The other arm retains the shield take.
            gesture_arm(
                pose,
                false,
                [1.35, 0.18 + 0.035 * breath, -0.06, 1.12 + 0.04 * breath],
                0.96 * self.carry.mix,
            );
        }
        self.ik_backend.solver().enforce_limits(pose);
    }

    /// Offset the ribs over the support side of the guard. Apply before
    /// retargeting and the grip solve, leaving pelvis, feet and wrists alone.
    pub(crate) fn idle_balance(
        &mut self,
        pose: &mut StandardPose,
        phase_ms: f64,
        now_ms: f64,
        free: bool,
    ) {
        use StandardBone::*;
        use WeaponClass::*;
        let dt = self
            .carry
            .rest_ms
            .replace(now_ms)
            .map_or(1., |last| ((now_ms - last) * 0.001).clamp(0., 0.1) as f32);
        let ready = free && self.state() == AnimState::Idle && self.cued_move().is_none();
        self.carry.rest_weight = step_unit(
            self.carry.rest_weight,
            ready,
            if ready { dt * 3. } else { dt * 9. },
        );
        let weight = ease(self.carry.rest_weight) * self.engine_share() * (1. - self.close_guard);
        if weight < 0.001 || self.off_feet() {
            return;
        }
        let phase = phase_ms as f32 * (std::f32::consts::TAU / IDLE_PHASE_SPAN_MS as f32);
        let breath = (phase + now_ms as f32 * 0.0017).sin();
        let bias = phase.cos();
        let twist = (bias * 0.15 + breath * 0.023) * weight;
        let lean = (phase.sin() * 0.067 + breath * 0.016) * weight;
        for (bone, share) in [(Spine, 0.58), (Chest, 0.42), (Neck, -0.54), (Head, -0.46)] {
            pose.turn(bone, about(Y, twist * share) * about(Z, lean * share));
        }
        // Leave the face visible above a resting shield. Pivot the whole
        // forearm assembly through the shoulder, so the strap stays attached
        // on short and tall rigs. An actual block retains its authored pose.
        if self.shield_share > 0.01 {
            let p = pose.rotation(LeftShoulder);
            let lower = about(X, 0.42 * weight * self.shield_share);
            rotate_in_frame(pose, LeftUpperArm, p, lower);
        }
        let class = self.engine_weapon().flatten();
        let heavy = class == Some(TwoHandedHafted);
        if heavy
            || matches!(
                class,
                Some(OneHandedBlade | OneHandedHafted | Dagger | Wand)
            )
        {
            // Lower the pair together on a heavy prop. For short grips
            // counterpose the free elbow and leave a strapped arm alone.
            for (arm, shoulder, side) in [
                (RightUpperArm, RightShoulder, 1.),
                (LeftUpperArm, LeftShoulder, -1.),
            ] {
                if side < 0. && !heavy && self.shield_share > 0.01 {
                    continue;
                }
                let turn = if heavy {
                    about(X, 0.32 * weight)
                } else {
                    about(X, (side * bias * 0.27 + breath * 0.04) * weight)
                        * about(Y, -side * (0.10 + 0.13 * phase.sin()) * weight)
                };
                let p = pose.rotation(shoulder);
                rotate_in_frame(pose, arm, p, turn);
            }
        }
    }

    pub(crate) fn guard_share(&self) -> f32 {
        self.close_guard * self.low_guard
    }

    pub(crate) fn carry_weights(&self) -> (f32, f32) {
        (self.carry.mix, self.carry.lift)
    }
}

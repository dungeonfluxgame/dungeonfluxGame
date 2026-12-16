//! Per-frame character rig posing, motion-engine stepping, foot/arm IK, weapon holds, and
//! instance buffer allocation for [`super::ModelStage`].

use df_rig::{ArmSide, IkPose, StandardBone, TwoBoneIkConfig, Vec3, WeaponSocket};

use crate::animator::{
    Animator, FigureInput, body_anchors, change_entry, figure_matrix, ground_lift, idle_phase_ms,
    plant_standing_feet,
};
use crate::dropped_gear;
use crate::figures::{Pose, label_over_head};
use crate::models::{AnimState, ground_base};
use crate::motion_driver::{MotionFetch, MotionMiss, attach_entry, motion_entry};
use crate::weapon_hold::{FigureHands, HoldRequest, PosedRig, curve_nocks, finger_closing};
use crate::weapons::{
    LoadoutContext, LoadoutStance, WeaponSlotKind, WeaponUseMode, WielderBody, offhand_grip,
    resolve_loadout_placements, stands_on_guard, two_hand_hold, weapon_hand_pull,
};

use super::lighting::{PipelineCheck, create_figure_binding};
use super::materials::upload_figure_skin_state;
use super::placement::WeaponPlacementInput;
use super::{
    Drawn, FOOT_HANDOFF_MS, FootHandoff, LEG_BONES, LoadoutState, ModelInput, ModelStage,
    REACH_HEIGHTS, Slot, WeaponInstanceGpu, WeaponSlot,
};

impl ModelStage {
    /// Poses and places this frame's modelled `figures` at `now_ms`; the others are forgotten.
    #[allow(clippy::too_many_arguments, reason = "borrows pose and scene state")]
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        figures: &[ModelInput<'_>],
        grid: &crate::wire::GridView,
        now_ms: f64,
        scene: &mut crate::battle_scene::BattleScene,
        review: (&mut crate::review::Review, u64),
    ) {
        if self.shared.is_none() || self.pipeline_check != PipelineCheck::Valid {
            return;
        }
        let mode = self.aa_mode();
        if self.aa_check != PipelineCheck::Pending && self.aa_logged != Some(mode) {
            self.aa_logged = Some(mode);
            self.log.push(mode.log_entry(now_ms));
        }
        self.weapon_anchors.clear();
        self.blade_swings.clear();
        self.contacts.clear();
        self.bowstrings.clear();
        self.slings.clear();
        for pending in std::mem::take(&mut self.pending_cues) {
            if let Some(waiting) = self.settle_cue(pending, now_ms) {
                self.pending_cues.push(waiting);
            }
        }
        let mut old_drawn = std::mem::take(&mut self.drawn);
        let mut new_weapon_requests: Vec<String> = Vec::new();
        let mut new_motion_requests: Vec<MotionFetch> = Vec::new();
        // Pre-select the oldest overdue idle figures past their own refresh interval, strictly
        // excluding active/recovering actors and classifying settled corpses at 500 ms so visible
        // corpses never starve living visible bystanders. During active contact/cast exchanges,
        // drop to 1 idle pose per frame so hero close-ups never stall on background posing.
        let live_exchange = figures.iter().any(|f| {
            f.contact.is_some() || f.incoming_blow.is_some() || f.cast_release_ms.is_some()
        });
        let max_idle_poses_per_frame: usize = if live_exchange { 1 } else { 3 };
        let mut overdue_idle: Vec<(bool, f64, String)> = old_drawn
            .iter()
            .filter_map(|(id, old)| {
                let animator = self.animators.get(id);
                if animator.is_some_and(|a| a.recently_acted(now_ms, 600.0)) {
                    return None;
                }
                let is_settled_body = animator
                    .is_some_and(|a| matches!(a.state(), AnimState::Down | AnimState::Death))
                    && !old.falls.is_active_physics();
                let live_visible = old.visible && !is_settled_body;
                let min_gap = if live_visible { 48.0 } else { 500.0 };
                let age = now_ms - old.posed_at_ms;
                (age >= min_gap).then(|| (!live_visible, old.posed_at_ms, id.clone()))
            })
            .collect();
        overdue_idle.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let idle_refresh_allow: Vec<String> = overdue_idle
            .into_iter()
            .take(max_idle_poses_per_frame)
            .map(|(_, _, id)| id)
            .collect();
        let mut idle_refreshes_this_frame: usize = 0;
        for figure in figures {
            let Some(name) = self.character_key(figure.art, figure.model_url) else {
                continue;
            };
            let effective = self.effective_profile(&name, &figure.profile);
            let Some(shared) = &self.shared else {
                continue;
            };
            let Some(Slot::Ready(character)) = self.characters.get(&name) else {
                continue;
            };
            // The same player can select a new body while keeping the same
            // inventory and height. The old palm transforms belong to its rig.
            if old_drawn
                .get(figure.id)
                .is_some_and(|old| old.character != name)
            {
                self.holds.remove(figure.id);
                self.animators.remove(figure.id);
            }
            let animator = if let Some(animator) = self.animators.get_mut(figure.id) {
                animator.set_profile(&shared.manifest, effective.clone(), now_ms);
                animator
            } else {
                self.animators
                    .entry(figure.id.to_owned())
                    .or_insert_with(|| {
                        Animator::with_profile(&shared.manifest, effective.clone(), now_ms)
                    })
            };
            let input = FigureInput {
                pose: figure.pose,
                moving: figure.moving,
                flash: figure.look.flash,
                heading: figure.heading,
            };
            let changes = animator.update_travel(
                &shared.manifest,
                &shared.clips,
                &input,
                now_ms,
                figure.travel.map(|travel| (travel, grid.square_m)),
            );
            let anim_state = animator.state();
            let waiting_draw = animator.waiting_draw(&shared.manifest, now_ms);
            let action_seq =
                waiting_draw.map_or_else(|| animator.action_sequence(), |(seq, _, _)| seq);
            let is_acting = animator.is_acting(now_ms);
            let recently_acted = animator.recently_acted(now_ms, 600.0);
            // In large crowd battles, reuse settled corpse poses (`Down`/`Death` once ragdoll
            // sleeps) at 2 Hz, off-screen idle figures at 2 Hz, and visible idle bystanders at
            // 20 Hz (48 ms) with a hard per-frame refresh cap so `pose_ms` never spikes.
            let active_fall = old_drawn
                .get(figure.id)
                .is_some_and(|old| old.falls.is_active_physics());
            let is_settled_body =
                matches!(anim_state, AnimState::Down | AnimState::Death) && !active_fall;
            let throttle_candidate = figures.len() > 6
                && !is_acting
                && !recently_acted
                && figure.moving.is_none()
                && figure.travel.is_none()
                && figure.contact.is_none()
                && figure.incoming_blow.is_none()
                && figure.cast_release_ms.is_none()
                && !figure.introducing
                && figure.duck <= 0.0
                && figure.look.flash <= 0.0
                && figure.look.fade >= 0.99
                && (matches!(anim_state, AnimState::Idle) || is_settled_body)
                && waiting_draw.is_none()
                && animator.cued_move().is_none();
            if throttle_candidate
                && let Some(old) = old_drawn.get(figure.id)
                && old.character == name
                && old.in_take == (figure.look.fade > 0.0)
            {
                let interval_ms = if is_settled_body || !old.visible {
                    500.0
                } else {
                    48.0
                };
                let within_interval =
                    now_ms >= old.posed_at_ms && now_ms - old.posed_at_ms < interval_ms;
                let prioritized = idle_refresh_allow.iter().any(|id| id == figure.id);
                let over_frame_budget = idle_refreshes_this_frame >= max_idle_poses_per_frame
                    || (!idle_refresh_allow.is_empty() && !prioritized);
                if (within_interval || over_frame_budget)
                    && let Some(kept) = old_drawn.remove(figure.id)
                {
                    self.contacts.extend_from_slice(&kept.cached_contacts);
                    scene.keep_present(figure.id, kept.visible);
                    self.drawn.insert(figure.id.to_owned(), kept);
                    continue;
                }
                idle_refreshes_this_frame += 1;
            }
            let clip_time_s = animator.action_clip_time_s(now_ms);
            let playing_clip = animator.playing_clip().cloned();
            let placements = figure.loadout.map(|loadout| {
                let state = self
                    .loadout_states
                    .entry(figure.id.to_owned())
                    .or_insert_with(|| LoadoutState {
                        equipment: Default::default(),
                        stance: LoadoutStance::initial_for(&effective, loadout),
                        active_attack_id: None,
                        step_target: None,
                        punch: None,
                        missed: false,
                    });
                let release_s = playing_clip.as_ref().and_then(|clip| clip.release_s);
                let thrown_released = anim_state == AnimState::Thrown
                    && release_s.is_some_and(|release| clip_time_s.is_some_and(|t| t >= release));
                resolve_loadout_placements(
                    loadout,
                    &LoadoutContext {
                        stance: state.stance,
                        anim_state,
                        active_attack_id: state.active_attack_id.as_deref(),
                        thrown_released,
                        profile: &effective,
                    },
                )
            });

            let mut placements = placements;
            if figure.peaceful
                && anim_state == AnimState::Idle
                && let Some(items) = &mut placements
            {
                items.retain(|p| p.slot != WeaponSlotKind::Action);
                crate::weapons::at_rest(items);
            }
            let class = placements
                .as_ref()
                .and_then(|items| items.iter().find(|item| item.is_primary_active))
                .and_then(|item| {
                    let spec = crate::weapons::srd_weapon_spec(&item.weapon_id)?;
                    Some(crate::weapons::grip_class(
                        spec.class,
                        item.mode == WeaponUseMode::TwoHanded,
                    ))
                });
            // A figure standing ready gets its motion machine once its stance and gaits are
            // in, and a new one as soon as the weapon shown in its hand changes class, so the
            // stance is always the shown weapon's: the cues waiting on it stay, and only a
            // move that plays is first let end.
            if let Some(library) = &self.motions
                && anim_state == AnimState::Idle
                && figure.pose == Pose::Standing
                && animator.engine_weapon() != Some(class)
                && !animator.engine_mid_move()
            {
                match library.machine(character.hip_height_m, class) {
                    Ok(machine) => {
                        let at_rest = self.paused
                            && animator.engine_weapon().is_none()
                            && figure.moving.is_none()
                            && !is_acting;
                        animator.attach_engine(machine, class, grid.square_m);
                        if at_rest {
                            animator.settle_loaded_guard();
                        }
                        self.log.push(attach_entry(figure.id, class, now_ms));
                    }
                    Err(MotionMiss::NotLoaded(_)) => {
                        new_motion_requests.extend(library.missing_for_figure(class));
                    }
                    Err(MotionMiss::Unplayable(_)) => {}
                }
            }
            for log in animator.take_motion_log() {
                self.log.push(motion_entry(figure.id, &log));
            }
            let performance = animator.perform(class);
            for change in changes {
                let mut log = change_entry(figure.id, &change);
                if let Some(id) = performance.filter(|_| change.to == anim_state) {
                    log.part.push_str("/db:");
                    log.part.push_str(id);
                }
                self.log.push(log);
            }
            let phase_ms = idle_phase_ms(figure.id);
            let mut pose = animator.pose_breathing(
                &shared.clips,
                character.profile.bind_pose(),
                now_ms,
                self.breath_ms + phase_ms,
            );
            let rolling = animator.rolling() && figure.pose == Pose::Standing;
            if figure.pose == Pose::Standing && !rolling {
                // The engine's reaction can outlast the shorter table act.
                // Keep the same spatial bound through recovery and handover.
                if figure.moving.is_none() && !animator.off_feet() {
                    crate::animator::on_square(&mut pose);
                }
                let watching =
                    figure.watch_target.is_some() && animator.watching() && !figure.peaceful;
                let look_at = if figure.peaceful {
                    figure.companion
                } else if watching {
                    figure.watch_target
                } else {
                    figure.aim_target
                };
                let origin = if watching { 0.90 } else { 0.73 };
                let offset = look_at.map(|at| {
                    [
                        at[0] - figure.base[0],
                        at[1]
                            - figure.base[1]
                            - character.footing.height * character.scale * origin,
                        at[2] - figure.base[2],
                    ]
                });
                if figure.duck > 0. && anim_state == AnimState::Idle && figure.moving.is_none() {
                    crate::animator::duck(&mut pose, figure.duck);
                }
                let strapped = placements.as_ref().is_some_and(|items| {
                    items.iter().any(|item| {
                        item.mode == WeaponUseMode::Shield
                            && item.socket == WeaponSocket::LeftForearm
                    })
                });
                animator.shield_guard(&mut pose, strapped, now_ms);
                animator.track(
                    &mut pose,
                    character.profile.bind_pose(),
                    offset,
                    figure.peaceful,
                    now_ms,
                );
                if !strapped
                    && matches!(
                        class,
                        Some(
                            df_rig::WeaponClass::OneHandedBlade
                                | df_rig::WeaponClass::OneHandedHafted
                        )
                    )
                    && matches!(
                        anim_state,
                        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
                    )
                    && !placements.as_ref().is_some_and(|items| {
                        items.iter().any(|p| p.socket == WeaponSocket::LeftHand)
                    })
                    && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == action_seq)
                {
                    crate::animator::balance_strike(&mut pose, ((now_ms - at) * 0.001) as f32);
                }
                if matches!(
                    class,
                    Some(
                        df_rig::WeaponClass::Thrown
                            | df_rig::WeaponClass::OneHandedBlade
                            | df_rig::WeaponClass::OneHandedHafted
                    )
                ) && matches!(
                    anim_state,
                    AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
                ) && figure.attack_hit != Some(false)
                    && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == action_seq)
                    && let Some(key) = animator.cued_move()
                {
                    crate::animator::carry_cut(&mut pose, key, ((now_ms - at) * 0.001) as f32);
                }
            }
            if let Some(travel) = figure.travel
                && matches!(anim_state, AnimState::Walk | AnimState::Run)
                && !animator.off_feet()
                && animator.cued_move().is_none()
            {
                crate::animator::balance_stride(
                    &mut pose,
                    travel.speed_m_s,
                    character.footing.height * character.scale,
                );
            }
            if figure.pose == Pose::Standing && !animator.off_feet() {
                let active = !figure.peaceful && animator.arms_by_hold();
                let staff = active
                    && class == Some(df_rig::WeaponClass::Staff)
                    && placements.as_ref().is_some_and(|items| {
                        items
                            .iter()
                            .any(|p| p.is_primary_active && p.mode == WeaponUseMode::TwoHanded)
                    });
                let paired = active
                    && class == Some(df_rig::WeaponClass::OneHandedBlade)
                    && placements
                        .as_ref()
                        .is_some_and(|items| items.iter().any(|p| p.mode == WeaponUseMode::Shield));
                let release = figure
                    .cast_release_ms
                    .map(|at| ((now_ms - at) * 0.001) as f32)
                    .or_else(|| {
                        figure
                            .contact
                            .filter(|(seq, _)| *seq == action_seq)
                            .map(|(_, at)| ((now_ms - at) * 0.001) as f32)
                    })
                    .or_else(|| {
                        clip_time_s
                            .zip(playing_clip.as_ref())
                            .and_then(|(time, clip)| Some((time - clip.release_s?) / clip.speed))
                    });
                animator.carry_arms(&mut pose, staff, paired, release, now_ms);
                animator.idle_balance(
                    &mut pose,
                    phase_ms,
                    now_ms,
                    active && !is_acting && figure.moving.is_none() && figure.duck == 0.,
                );
            }
            // The load shift follows the actual support phase. Apply it before
            // retargeting so foot placement, held props and cloth see one pose.
            if let Some(previous) = old_drawn.get_mut(figure.id).filter(|p| p.character == name) {
                let free = figure.pose == Pose::Standing
                    && !figure.introducing
                    && figure.duck <= 0.
                    && !is_acting
                    && waiting_draw.is_none()
                    && animator.cued_move().is_none()
                    && !animator.off_feet()
                    && matches!(
                        anim_state,
                        AnimState::Idle | AnimState::Walk | AnimState::Run
                    );
                let gait = figure.travel.and_then(|_| animator.gait_phases());
                if free
                    && anim_state == AnimState::Idle
                    && figure.moving.is_none()
                    && figure.travel.is_none()
                    && let Some(library) = &self.motions
                {
                    previous.injury.prepare_idle(
                        figure.vitals,
                        phase_ms,
                        now_ms + self.breath_ms,
                        library,
                        &mut new_motion_requests,
                    );
                }
                previous.injury.apply(
                    &mut pose,
                    figure.vitals,
                    free,
                    gait,
                    phase_ms,
                    (now_ms, self.breath_ms),
                );
            }
            let mut transfers = [None; 2];
            if let Some(items) = &mut placements
                && let Some(state) = self.loadout_states.get_mut(figure.id)
            {
                let free = figure.pose == Pose::Standing
                    && !rolling
                    && !animator.off_feet()
                    && !is_acting
                    && !figure.introducing
                    && matches!(
                        anim_state,
                        AnimState::Idle | AnimState::Walk | AnimState::Run
                    );
                transfers = state.equipment.update(items, now_ms, free, &mut pose);
            }
            let rig = &character.model.rig;
            character.profile.pose_locals(rig, &pose, &mut self.locals);
            rig.world_matrices(&self.locals, &mut self.worlds);
            if figure.pose == Pose::Standing
                && figure.moving.is_none()
                && animator.lie_share() == 0.0
                && !animator.off_feet()
            {
                plant_standing_feet(
                    self.ik_backend.solver(),
                    rig,
                    &character.profile,
                    &mut self.locals,
                    &mut self.worlds,
                    &character.footing,
                );
            }
            // A figure keeps its feet, or once fallen by a clip its back, on its base whatever
            // its clip's rig was; the procedural lying places itself.
            let mut base = figure.base;
            let striking = matches!(
                anim_state,
                AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
            );
            // Release metadata describes the source take. The table can hold
            // contact while waiting for the defender or a physical die.
            let delta = figure
                .contact
                .filter(|(seq, _)| *seq == action_seq)
                .map(|(_, at)| ((now_ms - at) * 0.001) as f32)
                .or_else(|| {
                    clip_time_s
                        .zip(playing_clip.as_ref())
                        .and_then(|(time, clip)| Some((time - clip.release_s?) / clip.speed))
                })
                .unwrap_or(-1.);

            let missed = figure
                .contact
                .filter(|(seq, _)| *seq == action_seq)
                .and(figure.attack_hit)
                .map_or_else(
                    || self.loadout_states.get(figure.id).is_some_and(|s| s.missed),
                    |hit| !hit,
                );
            let height_m = character.footing.height * character.scale;
            let mut step_target = figure.aim_target;
            let mut step_class = class;
            let mut punch = None;
            if let Some(state) = self.loadout_states.get_mut(figure.id) {
                if striking {
                    if !state
                        .step_target
                        .is_some_and(|(seq, _, _)| seq == action_seq)
                    {
                        state.punch = None;
                    }
                    if class.is_none()
                        && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == action_seq)
                        && let Some(motion) =
                            animator.cued_move().or(state.active_attack_id.as_deref())
                        && let Some(take) = crate::animator::Punch::new(
                            motion,
                            at,
                            figure.target_height.unwrap_or(height_m),
                        )
                    {
                        state.punch = Some(take);
                    }
                    if let Some((_, at, grip)) =
                        state.step_target.filter(|(seq, _, _)| *seq == action_seq)
                    {
                        step_class = grip;
                        step_target = Some(at);
                    } else if let Some(at) = step_target {
                        state.step_target = Some((action_seq, at, class));
                    }
                }
                if let Some(take) = state.punch
                    && (striking || anim_state == AnimState::Idle && now_ms >= take.at_ms)
                    && (now_ms - take.at_ms) < 585.
                    && figure.pose == Pose::Standing
                    && !animator.off_feet()
                {
                    punch = Some(take);
                    step_target = state.step_target.map(|(_, point, _)| point);
                }
            }
            let delta = punch.map_or(delta, |take| ((now_ms - take.at_ms) * 0.001) as f32);
            let thrust = if striking || punch.is_some() {
                crate::animator::contact_share(delta)
            } else {
                0.
            };
            use crate::animator::sole_contact::Advance;
            let heading = animator.heading().unwrap_or(figure.heading);
            let recovery = if anim_state == AnimState::Idle
                && figure.attack_hit.is_some()
                && figure.pose == Pose::Standing
                && !animator.off_feet()
                && let Some((seq, at)) = figure.contact
                && let Some((_, target, grip)) = self
                    .loadout_states
                    .get(figure.id)
                    .and_then(|s| s.step_target)
                    .filter(|(id, _, _)| *id == seq)
                && (0.0..f64::from(Advance::return_s(grip)) * 1000.).contains(&(now_ms - at))
            {
                step_class = grip;
                step_target = Some(target);
                Some(((now_ms - at) * 0.001) as f32)
            } else {
                None
            };
            let step_clock = recovery.unwrap_or(delta);
            let advance = if (striking || punch.is_some() || recovery.is_some())
                && figure.travel.is_none()
                && (-0.63..Advance::RETURN_S).contains(&step_clock)
                && let Some(at) = step_target
            {
                let gap = Vec3::new(at[0] - base[0], 0., at[2] - base[2]);
                let distance = if let Some(take) = punch {
                    take.distance(gap, height_m)
                } else {
                    Advance::distance(gap, height_m, step_class)
                };
                Some(Advance::attack(step_clock, distance, height_m, step_class))
            } else if figure.travel.is_none() && figure.pose == Pose::Standing && !figure.peaceful {
                animator.stagger_step(now_ms, height_m, heading)
            } else {
                None
            };
            if let Some(step) = &advance {
                base[0] += step.root.x;
                base[2] += step.root.z;
            }
            if rolling {
                let offset = animator.roll_offset(now_ms, height_m, grid.square_m);
                base[0] += heading.sin() * offset;
                base[2] += heading.cos() * offset;
            }
            base = ground_base(figure.pose, figure.base, base);
            let ground = Vec3::from_array(base);
            if let Some(step) = &advance {
                base[1] += step.root.y;
            }
            let can_step =
                figure.pose == Pose::Standing && animator.lie_share() == 0. && !animator.off_feet();
            // During flight the ground is the path, not the lower airborne
            // sole. The stride solver owns the vertical correction.
            if animator.lie_share() == 0.0 && !(can_step && figure.travel.is_some()) {
                // On inversion the boots are the highest part of the
                // silhouette. Let the shoulder and back support the pose.
                let fallen = rolling || figure.pose != Pose::Standing;
                let lift =
                    ground_lift(&character.profile, &self.worlds, &character.footing, fallen);
                base[1] += lift * character.scale;
            }
            let mut placed = figure_matrix(
                base,
                heading,
                character.scale,
                &character.footing,
                animator.lie_share(),
            );
            let floor = crate::battle_fall::Floor {
                grid,
                fallback: figure.base[1],
            };
            let mut stride = crate::battle_stride::Stride::default();
            let mut planted = None;
            let mut attack_feet = crate::animator::sole_contact::AttackFeet::default();
            let mut foot_handoff = old_drawn
                .get(figure.id)
                .filter(|p| p.character == name)
                .map_or_else(FootHandoff::default, |p| p.foot_handoff);
            let advancing = advance.is_some();
            let mut planned_arc = None;
            if can_step && let Some(travel) = figure.travel {
                if let Some(previous) = old_drawn.get_mut(figure.id).filter(|p| p.character == name)
                {
                    stride = std::mem::take(&mut previous.stride);
                }
                let mut frame = df_anim::FootPlacementFrame {
                    rig,
                    profile: &character.profile,
                    pose: &pose,
                    figure_placed: placed,
                    terrain: &floor,
                    phases: df_anim::FootPhases::STANDING,
                    dt_s: 1. / 30.,
                    stride_scale: 1.,
                    off_feet: false,
                };
                frame.phases = animator
                    .gait_phases()
                    .unwrap_or_else(|| stride.phases(frame, &self.worlds, height_m));
                let (solved, landing) = stride.solve(
                    frame,
                    now_ms,
                    travel,
                    &mut self.locals,
                    &mut self.worlds,
                    self.ik_backend.solver(),
                    &character.footing,
                    height_m,
                    ground,
                );
                base[1] += solved.0[13] - placed.0[13];
                placed = solved;
                planted = landing;
            } else if can_step {
                let mut legs = IkPose {
                    rig,
                    profile: &character.profile,
                    locals: &mut self.locals,
                    worlds: &mut self.worlds,
                    placed,
                };
                if let Some(previous) = old_drawn.get_mut(figure.id).filter(|p| p.character == name)
                {
                    attack_feet = std::mem::take(&mut previous.attack_feet);
                }
                let arc = if attack_feet.engaged(
                    now_ms,
                    Vec3::from_array(figure.base),
                    height_m,
                    anim_state,
                    advance.is_some() || waiting_draw.is_some(),
                    animator.cued_move().is_some(),
                ) {
                    let lift = attack_feet.plant(
                        self.ik_backend.solver(),
                        &mut legs,
                        &character.footing,
                        height_m,
                        &advance.unwrap_or_default(),
                        &|x, z| floor.height(x, z),
                    );
                    if advancing {
                        planned_arc = Some(lift);
                    }
                    lift
                } else {
                    [0.; 2]
                };
                crate::animator::sole_contact::fit(
                    self.ik_backend.solver(),
                    &mut legs,
                    &character.footing,
                    height_m,
                    ground.y,
                    |x, z| floor.height(x, z),
                    arc,
                );
                base[1] += legs.placed.0[13] - placed.0[13];
                placed = legs.placed;
            }
            if can_step {
                let used_stride = figure.travel.is_some();
                if foot_handoff.last_y.is_some() && foot_handoff.used_stride != used_stride {
                    foot_handoff.blend_from_rot = foot_handoff.last_rot;
                    foot_handoff.blend_from_y = foot_handoff.last_y;
                    foot_handoff.blend_started_ms = Some(now_ms);
                }
                if let Some(start_ms) = foot_handoff.blend_started_ms {
                    let t = ((now_ms - start_ms) / FOOT_HANDOFF_MS).clamp(0.0, 1.0) as f32;
                    if t < 1.0 {
                        let s = t * t * (3.0 - 2.0 * t);
                        let mut tweaked = false;
                        for (k, bone) in LEG_BONES.iter().enumerate() {
                            if let (Some(from_q), Some(node)) = (
                                foot_handoff.blend_from_rot[k],
                                character.profile.node(*bone),
                            ) {
                                self.locals[node].rotation =
                                    from_q.slerp(self.locals[node].rotation, s);
                                tweaked = true;
                            }
                        }
                        if let Some(from_y) = foot_handoff.blend_from_y {
                            let blended_y = from_y + (placed.0[13] - from_y) * s;
                            base[1] += blended_y - placed.0[13];
                            placed.0[13] = blended_y;
                        }
                        if tweaked {
                            rig.world_matrices(&self.locals, &mut self.worlds);
                        }
                    } else {
                        foot_handoff.blend_started_ms = None;
                    }
                }
                foot_handoff.used_stride = used_stride;
                foot_handoff.last_y = Some(placed.0[13]);
                for (k, bone) in LEG_BONES.iter().enumerate() {
                    foot_handoff.last_rot[k] = character
                        .profile
                        .node(*bone)
                        .map(|node| self.locals[node].rotation);
                }
            } else {
                foot_handoff = FootHandoff::default();
            }
            let frame = crate::battle_fall::Frame {
                rig,
                profile: &character.profile,
                floor: crate::battle_fall::Floor {
                    grid,
                    fallback: figure.base[1],
                },
                condition: figure.pose,
                zero_hp: figure.vitals.0 <= 0,
                base: ground,
                now_ms,
                urgent: is_acting || figure.moving.is_some(),
                motions: self.motions.as_ref(),
            };
            let contact_start = self.contacts.len();
            let physical = old_drawn
                .get_mut(figure.id)
                .filter(|state| state.character == name)
                .and_then(|state| state.falls.update(&frame, &pose, placed));
            if let Some(physical) = &physical {
                character
                    .profile
                    .pose_locals(rig, &physical.pose, &mut self.locals);
                rig.world_matrices(&self.locals, &mut self.worlds);
                base = ground.to_array();
                placed = physical.placed;
                frame.ground_body(&mut placed, &self.worlds, height_m, &mut self.contacts);
                if let Some(state) = old_drawn.get_mut(figure.id)
                    && let Some(pt) = state.falls.check_body_impact(
                        &character.profile,
                        &self.worlds,
                        placed,
                        &frame.floor,
                        height_m,
                    )
                {
                    let cause = if figure.pose == Pose::Dead {
                        "died"
                    } else {
                        "down"
                    };
                    self.body_impacts.push((cause, pt));
                }
                if figure.pose == Pose::Dead
                    && let Some(state) = old_drawn.get_mut(figure.id)
                    && let Some([left, right]) = state.falls.fit_fallen_boots(
                        &frame.floor,
                        self.ik_backend.solver(),
                        &mut df_rig::IkPose {
                            rig,
                            profile: &character.profile,
                            locals: &mut self.locals,
                            worlds: &mut self.worlds,
                            placed,
                        },
                        &character.footing,
                        height_m,
                        &mut self.contacts,
                    )
                    && review.0.enabled
                {
                    review.0.note(
                        review.1,
                        "fall_pose",
                        format!(
                            "actor:{}/stage:{now_ms:.1}/height:{height_m:.3}/\
                         left:{left:.4}/right:{right:.4}",
                            figure.id
                        ),
                    );
                }
            }
            if rolling && physical.is_none() {
                frame.ground_body(&mut placed, &self.worlds, height_m, &mut self.contacts);
            }
            let figure_rot = placed.rotation_quat();
            // A figure its machine poses holds its weapons by the rig library's hold
            // (`weapon_hold`). Both drivers use the action clock for the draw.
            // The engine keeps its measured grip and handles strike contact after fitting.
            // TODO(DEV-12): a browser test that a machine-driven figure's weapons are drawn at
            // their holds' frames with the fingers closed and a held bow's string in the
            // string hand, and that a figure the manifest's clips pose is drawn as before.
            let by_hold =
                animator.arms_by_hold() && physical.is_none() && figure.pose == Pose::Standing;

            if !rolling
                && physical.is_none()
                && figure.pose == Pose::Standing
                && figure.look.fade > 0.
            {
                for (ankle, toes) in [
                    (StandardBone::LeftFoot, StandardBone::LeftToes),
                    (StandardBone::RightFoot, StandardBone::RightToes),
                ] {
                    let joint = |bone| {
                        self.worlds
                            .get(character.profile.node(bone)?)
                            .map(|world| placed.transform_point(world.translation()))
                    };
                    if let Some(foot) = joint(ankle) {
                        let sole = (foot + joint(toes).unwrap_or(foot)) * 0.5;
                        let support_y = floor
                            .height(sole.x, sole.z)
                            .clamp(ground.y - 0.11, ground.y + 0.09);
                        let lift = ((sole.y - support_y) / height_m.max(0.1) - 0.06).max(0.);
                        let radius = height_m * (0.18 - lift).max(0.);
                        if radius > 0.025 {
                            self.contacts.push([sole.x, support_y, sole.z, radius]);
                        }
                    }
                }
            }
            let bow_blend_and_draw = waiting_draw.map_or_else(
                || bow_timing(anim_state, is_acting, clip_time_s, &playing_clip),
                |(_, blend, drawing)| (blend, drawing),
            );
            let bow_ready = class == Some(df_rig::WeaponClass::Bow)
                && matches!(anim_state, AnimState::Idle | AnimState::Ranged);
            let point_ready = class == Some(df_rig::WeaponClass::Thrown)
                && matches!(
                    anim_state,
                    AnimState::Idle
                        | AnimState::Melee
                        | AnimState::MeleeHeavy
                        | AnimState::Critical
                );
            let aim = step_target.map(|point| {
                let mut at = Vec3::from_array(point);
                if thrust > 0. && class == Some(df_rig::WeaponClass::Polearm) {
                    // An oversized defender's chest can sit above the
                    // attacker's head. Meet the torso on its lower ribs.
                    let excess = (figure.target_height.unwrap_or(height_m) - height_m).max(0.);
                    at.y -= (excess * 0.27).min(height_m * 0.32) * thrust;
                    if !missed && excess > 0.4 * height_m {
                        // Keep the planted step on its original line, but
                        // meet the near ribs instead of burying the blade
                        // in the centre of the larger rig.
                        let chest = figure.aim_target.map(Vec3::from_array).unwrap_or(at);
                        let toward = Vec3::new(chest.x - base[0], 0., chest.z - base[2]);
                        if let Some(dir) = toward.normalized() {
                            let near = (height_m + excess) * 0.09;
                            let point =
                                Vec3::new(chest.x, at.y.min(base[1] + height_m * 1.005), chest.z)
                                    - dir * near;
                            at = at.lerp(point, thrust);
                        }
                    }
                }
                if thrust > 0. && class == Some(df_rig::WeaponClass::Dagger) {
                    // The anchor is the centre of the defender. Stop at the
                    // near face of the torso so the short grip stays visible.
                    let ray = Vec3::new(at.x - base[0], 0., at.z - base[2]);
                    if let Some(dir) = ray.normalized() {
                        at =
                            at - dir * (figure.target_height.unwrap_or(height_m) * 0.077).min(0.21);
                    }
                }
                if missed && thrust > 0. {
                    // Direct a failed performance past the silhouette, not through it.
                    let across = Vec3::new(figure.heading.cos(), 0., -figure.heading.sin());
                    at = at - across * (0.51 * thrust) + Vec3::UP * (0.36 * thrust);
                }
                at
            });
            if bow_ready
                && by_hold
                && bow_blend_and_draw.0 > 0.
                && physical.is_none()
                && figure.pose == Pose::Standing
                && let Some(target) = aim
            {
                let mut posed = PosedRig {
                    rig,
                    profile: &character.profile,
                    locals: &mut self.locals,
                    worlds: &mut self.worlds,
                    placed: &placed,
                };
                posed.present_draw(ArmSide::Left, target, bow_blend_and_draw.0);
            }
            // The short authored loose starts only 233 ms before release.
            // Raise the arms on the full action clock before fitting the
            // measured hand to the grip, including on engine-driven rigs.
            if (!by_hold
                || punch.is_some()
                || (bow_ready && bow_blend_and_draw.0 > 0.)
                || (thrust > 0. && matches!(class, Some(df_rig::WeaponClass::OneHandedHafted))))
                && physical.is_none()
                && figure.pose == Pose::Standing
                && let Some(at) = aim
                && let Some(anchors) = body_anchors(&character.profile, &self.worlds, &placed)
                && (point_ready || bow_ready || thrust > 0.)
            {
                // Correct the imported performance on this actor's own proportions and
                // the live target height, before skinning, attachments and cloth.
                let sockets = character
                    .profile
                    .socket_frames(&self.worlds, &placed, figure_rot);
                let mut solve = |socket: WeaponSocket, side, goal, weight| {
                    if let Some(hand) = sockets[socket.index()] {
                        self.ik_backend.solver().solve_arm(
                            &mut IkPose {
                                rig,
                                profile: &character.profile,
                                locals: &mut self.locals,
                                worlds: &mut self.worlds,
                                placed,
                            },
                            hand.origin.lerp(goal, weight),
                            TwoBoneIkConfig {
                                side,
                                deadzone_m: 0.,
                                full_blend_m: 0.,
                                // Leave a visible elbow bend at maximum reach,
                                // including on short arms and during release.
                                max_reach_share: if bow_ready { 0.966 } else { 0.975 },
                            },
                        );
                    }
                };
                let chest = Vec3::from_array(anchors.chest);
                let across = Vec3::new(figure.heading.cos(), 0., -figure.heading.sin());
                // Keep both hands in a relaxed low guard between actions. The source
                // clips have wildly different arm rolls and high guards on some rigs.
                let forward = Vec3::new(figure.heading.sin(), 0., figure.heading.cos());
                let low = chest + (forward * 0.13 - Vec3::UP * 0.19) * height_m;
                let right = low - across * (height_m * 0.13);
                let left = low + across * (height_m * 0.13);
                if let Some(take) = punch {
                    let socket = if take.side == ArmSide::Left {
                        WeaponSocket::LeftHand
                    } else {
                        WeaponSocket::RightHand
                    };
                    solve(socket, take.side, take.goal(chest, at, height_m), thrust);
                } else if striking && !point_ready {
                    // Blend a short reach over the Lua take at contact. Retain the
                    // authored wind-up and recovery, and let the grip solver own
                    // the support hand on two-handed moves.
                    let axis = (at - chest).normalized().unwrap_or(forward);
                    let reach = if class == Some(df_rig::WeaponClass::TwoHandedBlade) {
                        0.18
                    } else {
                        0.28
                    };
                    solve(
                        WeaponSocket::RightHand,
                        ArmSide::Right,
                        chest + (axis * reach - across * 0.055) * height_m,
                        thrust * 0.86,
                    );
                } else if point_ready {
                    let axis = (at - chest).normalized().unwrap_or(forward);
                    let hand = chest + (axis * 0.235 - across * 0.115) * height_m;
                    solve(
                        WeaponSocket::RightHand,
                        ArmSide::Right,
                        right.lerp(hand, thrust),
                        0.9 + 0.1 * thrust,
                    );
                    solve(
                        WeaponSocket::LeftHand,
                        ArmSide::Left,
                        left,
                        0.8 * (1. - thrust),
                    );
                } else {
                    // Maintain separation from the stowed blade and the torso
                    // even before or just after the actual shot.
                    let left =
                        left + (across * 0.065 + forward * 0.04 - Vec3::UP * 0.022) * height_m;
                    let weight = bow_blend_and_draw.0;
                    let draw = Vec3::from_array(anchors.head)
                        + (forward * 0.005 - across * 0.074 - Vec3::UP * 0.014) * height_m;
                    let axis = (at - draw).normalized().unwrap_or(Vec3::UP);
                    let bow = draw + axis * (height_m * 0.398);
                    let release = clip_time_s
                        .filter(|_| waiting_draw.is_none())
                        .zip(playing_clip.as_ref())
                        .and_then(|(t, clip)| Some((t - clip.release_s?) / clip.speed))
                        .unwrap_or(-1.);
                    // Let the string hand come back alongside the cheek on
                    // release instead of freezing under the chin.
                    let follow = ease_in((release + 0.012) / 0.085);
                    let pull = bow.lerp(draw, 0.46 + 0.54 * weight)
                        - (forward * 0.087 + across * 0.065 - Vec3::UP * 0.027)
                            * (height_m * follow);
                    solve(
                        WeaponSocket::LeftHand,
                        ArmSide::Left,
                        if by_hold { bow } else { left.lerp(bow, weight) },
                        if by_hold {
                            weight
                        } else {
                            0.91 + 0.09 * weight
                        },
                    );
                    solve(
                        WeaponSocket::RightHand,
                        ArmSide::Right,
                        if by_hold {
                            pull
                        } else {
                            right.lerp(pull, weight)
                        },
                        if by_hold {
                            weight
                        } else {
                            0.91 + 0.09 * weight
                        },
                    );
                }
            }
            // The wielder's head, torso and pelvis, which no weapon passes through (an arm's IK
            // leaves them where they are).
            let before_ik = character
                .profile
                .socket_frames(&self.worlds, &placed, figure_rot);
            let body = body_anchors(&character.profile, &self.worlds, &placed);
            let forward = Vec3::new(heading.sin(), 0.0, heading.cos());
            let wielder = body
                .as_ref()
                .filter(|_| physical.is_none())
                .and_then(|body| {
                    WielderBody::new(
                        body,
                        &before_ik,
                        height_m,
                        forward,
                        stands_on_guard(anim_state).then(|| Vec3::from_array(base)),
                    )
                });
            // Zero-iteration analytic 2-bone left-arm IK onto a two-handed weapon's off-hand
            // grip (`weapons::two_hand_hold`, never behind the chest or out of reach), run
            // BEFORE `skin.joint_matrices`; when the off hand can take no grip from where the
            // clip holds the weapon, the right arm first brings it in toward the guard
            // (`weapons::weapon_hand_pull`). The weapon is then drawn as that hold.
            let mut guard = crate::weapons::GuardMotion::default();
            let mut two_handed_hold = None;
            if !by_hold
                && let (Some(placements), Some(manifest)) = (&placements, &self.weapon_manifest)
                && let Some(primary) = placements
                    .iter()
                    .find(|p| p.is_primary_active && p.mode == WeaponUseMode::TwoHanded)
                && let Some(mut resolved) = manifest.resolve(&primary.weapon_id)
                && let Some(mut right) = before_ik[WeaponSocket::RightHand.index()]
                && let Some(left) = before_ik[WeaponSocket::LeftHand.index()]
                && let Some(wielder) = &wielder
            {
                character
                    .hands
                    .fit_mesh(&mut resolved, height_m, primary.slot, primary.socket);
                let meta = &resolved.meta;
                let scale = resolved.drawn_scale(height_m);
                let mut hold = two_hand_hold(right, left, meta, scale, resolved.girth, wielder);
                if hold.is_none()
                    && let Some(pull) =
                        weapon_hand_pull(right, left, meta, scale, resolved.girth, wielder)
                {
                    let _ = self.ik_backend.solver().solve_arm(
                        &mut IkPose {
                            rig,
                            profile: &character.profile,
                            locals: &mut self.locals,
                            worlds: &mut self.worlds,
                            placed,
                        },
                        pull,
                        TwoBoneIkConfig {
                            side: ArmSide::Right,
                            deadzone_m: 0.0,
                            full_blend_m: 0.0,
                            ..TwoBoneIkConfig::default()
                        },
                    );
                    if let Some(moved) = character.profile.socket_frame(
                        WeaponSocket::RightHand,
                        &self.worlds,
                        &placed,
                        figure_rot,
                    ) {
                        right = moved;
                        hold = two_hand_hold(right, left, meta, scale, resolved.girth, wielder);
                    }
                }
                if let (Some(mut hold), Some(secondary)) = (hold, meta.secondary_grip_m) {
                    if thrust > 0.
                        && !meta.clamp_offhand_ik
                        && let Some(to) = aim.and_then(|at| (at - hold.origin).normalized())
                    {
                        let arc = df_rig::Quat::from_to(hold.rotation.rotate(Vec3::UP), to);
                        let aimed = df_rig::SocketFrame {
                            rotation: hold.rotation.slerp(arc * hold.rotation, thrust),
                            ..hold
                        };
                        let aimed = crate::weapons::settle_in_hand(
                            aimed,
                            meta,
                            scale,
                            resolved.girth,
                            wielder,
                        );
                        if wielder.holds(offhand_grip(aimed, secondary, scale)) {
                            hold = aimed;
                        }
                    }
                    if anim_state == AnimState::Idle && !meta.clamp_offhand_ik {
                        if let Some(previous) = old_drawn.get_mut(figure.id)
                            && previous.character == name
                            && previous
                                .carried
                                .as_ref()
                                .is_some_and(|items| items.contains(primary))
                        {
                            guard = std::mem::take(&mut previous.guard);
                        }
                        hold = guard.smooth(hold, meta, scale, resolved.girth, wielder, now_ms);
                    }
                    if figure.duck > 0. && !meta.clamp_offhand_ik {
                        // Fold a long prop across the knees instead of driving
                        // its end down through the ground during the crouch.
                        let tip = crate::weapons::drawn_tip(meta, resolved.girth);
                        let vector = hold.rotation.rotate(tip) * scale;
                        let floor = ground.y + 0.06 - hold.origin.y;
                        if vector.y < floor {
                            let mut level = Vec3::new(vector.x, 0., vector.z);
                            let y = (floor / vector.length().max(0.01)).clamp(-1., 1.);
                            level = level.normalized().unwrap_or(forward) * (1. - y * y).sqrt()
                                + Vec3::UP * y;
                            let lifted = df_rig::SocketFrame {
                                rotation: df_rig::Quat::from_to(vector, level) * hold.rotation,
                                ..hold
                            };
                            let lifted = crate::weapons::clear_of_body(
                                lifted,
                                meta,
                                scale,
                                &wielder.capsules,
                            );
                            if wielder.holds(offhand_grip(lifted, secondary, scale)) {
                                hold = lifted;
                            }
                        }
                    }
                    let _ = self.ik_backend.solver().solve_arm(
                        &mut IkPose {
                            rig,
                            profile: &character.profile,
                            locals: &mut self.locals,
                            worlds: &mut self.worlds,
                            placed,
                        },
                        offhand_grip(hold, secondary, scale),
                        TwoBoneIkConfig {
                            deadzone_m: 0.0,
                            full_blend_m: 0.0,
                            ..TwoBoneIkConfig::default()
                        },
                    );
                    two_handed_hold = Some(hold);
                }
            }
            // The machine's pose and the planted feet stand; now the hold: each weapon in its
            // measured hand, pointed, the off hand on a two-handed one, a shield faced out.
            let mut held = Vec::new();
            let mut contact_pivot = None;
            let mut grip_class = None;
            if by_hold
                && let (Some(placements), Some(manifest)) = (&placements, &self.weapon_manifest)
            {
                let in_hand: Vec<_> = placements
                    .iter()
                    .filter(|placement| {
                        // During spell casting, let the authored cast clip drive one-handed
                        // arms directly so WeaponHold::aim never twists a sickle/wand elbow
                        // above the shoulder.
                        if matches!(anim_state, AnimState::Cast)
                            && placement.mode == WeaponUseMode::OneHanded
                        {
                            return false;
                        }
                        matches!(
                            placement.mode,
                            WeaponUseMode::OneHanded
                                | WeaponUseMode::TwoHanded
                                | WeaponUseMode::Bow
                                | WeaponUseMode::Shield
                        )
                    })
                    .filter_map(|placement| {
                        let mut resolved = manifest.resolve(&placement.weapon_id)?;
                        curve_nocks(&mut resolved);
                        Some((placement, resolved))
                    })
                    .collect();
                let mut wanted: Vec<_> = in_hand
                    .iter()
                    .map(|(placement, resolved)| HoldRequest {
                        slot: placement.slot,
                        weapon_id: &placement.weapon_id,
                        meta: &resolved.meta,
                        scale: resolved.drawn_scale(height_m),
                        socket: placement.socket,
                        both_hands: placement.mode == WeaponUseMode::TwoHanded,
                    })
                    .collect();
                // The weapon in both hands first: its off hand is the other arm.
                wanted.sort_by_key(|request| !request.both_hands);
                let mut posed = PosedRig {
                    rig,
                    profile: &character.profile,
                    locals: &mut self.locals,
                    worlds: &mut self.worlds,
                    placed: &placed,
                };
                let holds = self.holds.entry(figure.id.to_owned()).or_default();
                holds.carry = animator.carry_weights();
                holds.guard = animator.guard_share();
                holds.resting = animator.resting_grip(now_ms)
                    && !advancing
                    && figure.moving.is_none()
                    && figure.crossing.is_none()
                    && figure.travel.is_none()
                    && thrust <= 0.;
                grip_class = wanted
                    .first()
                    .map(|r| crate::weapons::grip_class(r.meta.class, r.both_hands));
                held = holds.pose(&character.hands, &wanted, height_m, &mut posed, now_ms);
                if let Some(bind) = figure.crossing
                    && physical.is_none()
                    && figure.pose == Pose::Standing
                    && let Some(request) = wanted
                        .iter()
                        .find(|w| w.both_hands && w.meta.class == df_rig::WeaponClass::Polearm)
                {
                    crate::weapon_hold::HeldPose::stage_crossing(
                        &mut held, &mut posed, request, bind,
                    );
                } else if (thrust > 0.
                    || (striking
                        && !missed
                        && grip_class == Some(df_rig::WeaponClass::TwoHandedHafted)
                        && (0.0..crate::weapon_hold::HAFT_RECOVERY_S).contains(&delta)))
                    && physical.is_none()
                    && let Some(target) = aim
                    && let Some((primary, _)) =
                        in_hand.iter().find(|(item, _)| item.is_primary_active)
                    && let Some(request) = wanted.iter().find(|w| w.slot == primary.slot)
                    && matches!(
                        primary.mode,
                        WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded
                    )
                {
                    // Continue the arc through the contact beat. The animated
                    // hand stays attached through approach and recovery.
                    let point = if missed && request.both_hands {
                        let across = Vec3::new(heading.cos(), 0., -heading.sin());
                        let t = (delta / 0.17).clamp(-1., 1.);
                        target + (across * 0.52 - Vec3::UP * 0.70) * t
                    } else if !missed
                        && !request.both_hands
                        && matches!(
                            request.meta.class,
                            df_rig::WeaponClass::Thrown
                                | df_rig::WeaponClass::OneHandedBlade
                                | df_rig::WeaponClass::OneHandedHafted
                        )
                        && let Some(cut) = animator.cued_move().and_then(|key| {
                            crate::weapon_hold::single_cut(
                                key,
                                target,
                                heading,
                                [height_m, figure.target_height.unwrap_or(height_m)],
                                delta,
                            )
                        })
                    {
                        cut
                    } else if primary.weapon_id == "scimitar"
                        || class == Some(df_rig::WeaponClass::OneHandedHafted)
                    {
                        let side = Vec3::new(heading.cos(), 0., -heading.sin());
                        let sweep = (delta / 0.18).clamp(-1., 1.);
                        target + (side * 0.60 - Vec3::UP * 0.44) * sweep
                    } else {
                        target
                    };
                    if !missed
                        && request.both_hands
                        && grip_class == Some(df_rig::WeaponClass::TwoHandedHafted)
                    {
                        // Keep the reach envelope and authored hand spacing.
                        // Only the final contact pass follows the loaded edge.
                        let mut meta = request.meta.clone();
                        let mut room = None;
                        if let Some((_, resolved)) =
                            in_hand.iter().find(|(p, _)| p.slot == request.slot)
                            && let Some(WeaponSlot::Ready(mesh)) =
                                self.weapons.get(resolved.mesh_id)
                            && let Some(edge) = mesh.haft_edge
                        {
                            meta.tip_offset_m = edge;
                            room = mesh.haft_bounds.map(|bounds| (bounds, base[1]));
                        }
                        crate::weapon_hold::HeldPose::stage_hafted_hit(
                            &mut held,
                            &mut posed,
                            &HoldRequest {
                                meta: &meta,
                                ..*request
                            },
                            target,
                            figure.target_height.unwrap_or(height_m),
                            delta,
                            room,
                        );
                    } else {
                        crate::weapon_hold::HeldPose::stage_contact(
                            &mut held,
                            &mut posed,
                            request,
                            point,
                            if matches!(
                                class,
                                Some(df_rig::WeaponClass::Polearm | df_rig::WeaponClass::Dagger)
                            ) {
                                thrust
                            } else {
                                thrust * thrust
                            },
                        );
                    }
                    if request.meta.class == df_rig::WeaponClass::Dagger
                        && let Some(prop) = held.iter().find(|p| p.slot == request.slot)
                    {
                        contact_pivot = prop.contact_pivot(&posed, request, thrust);
                    }
                }
                if !striking
                    && figure.pose == Pose::Standing
                    && physical.is_none()
                    && let Some((from, age)) = figure.incoming_blow
                    && let Some((primary, _)) = in_hand.iter().find(|(p, _)| {
                        p.is_primary_active
                            && matches!(p.mode, WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded)
                    })
                    && let Some(request) = wanted.iter().find(|r| r.slot == primary.slot)
                    && let Some(prop) = held.iter_mut().find(|p| p.slot == primary.slot)
                {
                    prop.open_guard(
                        &mut posed,
                        request,
                        Vec3::from_array(from) - Vec3::from_array(base),
                        age,
                        base[1],
                    );
                }
                if bow_ready
                    && bow_blend_and_draw.0 > 0.
                    && let Some(target) = aim
                    && let Some(bow) = wanted
                        .iter()
                        .find(|w| w.meta.class == df_rig::WeaponClass::Bow)
                    && let Some(grip) = held.iter_mut().find(|p| p.slot == bow.slot)
                {
                    grip.sight_bow(
                        &mut posed,
                        bow,
                        &character.hands,
                        target,
                        bow_blend_and_draw.0,
                    );
                }
            } else {
                self.holds.remove(figure.id);
            }

            let mut elbows = df_rig::ElbowGuard::default();
            if physical.is_none() && figure.pose == Pose::Standing {
                if let Some(last) = old_drawn.get(figure.id).filter(|p| p.character == name) {
                    elbows = last.elbows;
                }
                let old_sockets =
                    character
                        .profile
                        .socket_frames(&self.worlds, &placed, figure_rot);
                if matches!(
                    grip_class,
                    Some(
                        df_rig::WeaponClass::Dagger
                            | df_rig::WeaponClass::OneHandedBlade
                            | df_rig::WeaponClass::OneHandedHafted
                            | df_rig::WeaponClass::Wand
                    )
                ) {
                    let gripping = crate::weapon_hold::HeldPose::gripping(&held);
                    for (i, (side, socket)) in [
                        (ArmSide::Right, WeaponSocket::RightHand),
                        (ArmSide::Left, WeaponSocket::LeftHand),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if gripping[i]
                            && let Some(hand) = old_sockets[socket.index()]
                        {
                            let pivot = contact_pivot
                                .filter(|(s, _)| *s == side)
                                .map_or(hand.origin, |(_, tip)| tip);
                            crate::weapon_hold::guide_short_arm(
                                &mut PosedRig {
                                    rig,
                                    profile: &character.profile,
                                    locals: &mut self.locals,
                                    worlds: &mut self.worlds,
                                    placed: &placed,
                                },
                                side,
                                pivot,
                            );
                        }
                    }
                }
                let mut ik = IkPose {
                    rig,
                    profile: &character.profile,
                    locals: &mut self.locals,
                    worlds: &mut self.worlds,
                    placed,
                };
                let haft = held.iter().find_map(|prop| {
                    Some((
                        prop.haft_pivots?,
                        prop.haft_palms(ik.profile, ik.worlds, &ik.placed)?[0],
                    ))
                });
                if let Some((side, tip)) = contact_pivot {
                    elbows.apply_at_contact(&mut ik, now_ms, side, tip);
                } else if let Some((pivots, _)) = haft {
                    elbows.apply_measured_grips(&mut ik, now_ms, pivots);
                } else {
                    elbows.apply_weapon_grips(
                        &mut ik,
                        now_ms,
                        crate::weapon_hold::HeldPose::gripping(&held),
                        grip_class,
                    );
                }
                elbows.settle_free_wrist(
                    &mut ik,
                    now_ms,
                    crate::weapon_hold::HeldPose::free_hand(&held),
                );
                // Measure after the last hinge correction. Track only
                // the moving or acting rigs so a crowd of idle guards
                // cannot drown out the actual contact frames.
                if review.0.enabled && (figure.travel.is_some() || is_acting || advancing) {
                    let seq = figure
                        .contact
                        .filter(|_| figure.attack_hit.is_some() && figure.travel.is_none())
                        .map_or(review.1, |(seq, _)| seq);
                    review.0.rig_pose(
                        seq,
                        figure.id,
                        now_ms,
                        &ik,
                        crate::review::RigContact {
                            feet: &character.footing,
                            floor: &floor,
                            arc: planned_arc,
                            support: held.iter().find_map(|p| p.off_hand),
                        },
                    );
                }
                // Keep a strap attached to the corrected forearm. A hard
                // flexion stop can also move a hand just outside the grip.
                for prop in &mut held {
                    let Some(item) = placements
                        .as_ref()
                        .and_then(|p| p.iter().find(|p| p.slot == prop.slot))
                    else {
                        continue;
                    };
                    if let Some((_, old)) = haft
                        && let Some([main, support]) =
                            prop.haft_palms(&character.profile, &self.worlds, &placed)
                    {
                        prop.frame.origin = prop.frame.origin + (main - old);
                        if review.0.enabled && is_acting {
                            let local = |point| {
                                prop.frame
                                    .rotation
                                    .inverse()
                                    .rotate(point - prop.frame.origin)
                            };
                            let (a, b) = (local(main), local(support));
                            let seq = figure.contact.map_or(review.1, |(seq, _)| seq);
                            review.0.note(
                                seq,
                                "grip_pose",
                                format!(
                                    "actor:{}/stage:{now_ms:.1}/main_mm:{:.2}/support_mm:{:.2}/\
                                 spacing_mm:{:.2}",
                                    figure.id,
                                    a.x.hypot(a.z) * 1000.,
                                    b.x.hypot(b.z) * 1000.,
                                    (b.y - a.y).abs() * 1000.
                                ),
                            );
                        }
                        continue;
                    }
                    if let Some(old) = old_sockets[item.socket.index()]
                        && let Some(new) = character.profile.socket_frame(
                            item.socket,
                            &self.worlds,
                            &placed,
                            figure_rot,
                        )
                    {
                        // The two palm pivots already define the shaft.
                        // Copying the main hand roll onto it a second time
                        // would sweep the other end out of the support hand.
                        if prop.off_hand.is_some() {
                            prop.frame.origin = prop.frame.origin + (new.origin - old.origin);
                            continue;
                        }
                        let turn = new.rotation * old.rotation.inverse();
                        prop.frame.origin =
                            new.origin + turn.rotate(prop.frame.origin - old.origin);
                        prop.frame.rotation = (turn * prop.frame.rotation).normalized();
                    }
                }
            }
            character
                .model
                .skin
                .joint_matrices(&self.worlds, &mut self.joints);
            let mut cloth = if (physical.is_some()
                || (figure.pose == Pose::Standing && animator.lie_share() == 0.))
                && scene.dress(device, figure, &name, height_m, is_acting)
            {
                let mut rig = character.cloth_rig(&self.worlds, placed, base, heading, height_m);
                if rolling || physical.is_some() {
                    rig.follow_fall();
                    rig.floor_y = frame.floor.height(rig.hips[0], rig.hips[2]);
                }
                let fit = scene.needs_surface(
                    figure.id,
                    physical.is_some() || is_acting || figure.moving.is_some(),
                    figure.pose != Pose::Standing,
                    &mut rig,
                );
                if fit {
                    character.fit_cloth(&mut rig, &self.joints, placed);
                }
                Some((rig, fit))
            } else {
                None
            };
            if let Some(anchors) = body_anchors(&character.profile, &self.worlds, &placed) {
                let crown = character.footing.crown * character.scale;
                let plate = if rolling {
                    // Anchor above the whole silhouette while the head is
                    // down. A head-following card would cover the roll.
                    let top = character
                        .footing
                        .support
                        .iter()
                        .map(|p| placed.transform_point(p.position(&self.worlds)).y)
                        .fold(anchors.head[1] + crown, f32::max);
                    label_over_head([figure.base[0], top, figure.base[2]], 0.)
                } else {
                    label_over_head(anchors.head, crown)
                };
                if let Some(slot) = self.plates.get_mut(figure.id) {
                    *slot = plate;
                } else {
                    self.plates.insert(figure.id.to_owned(), plate);
                }
                if let Some(slot) = self.anchors.get_mut(figure.id) {
                    *slot = anchors;
                } else {
                    self.anchors.insert(figure.id.to_owned(), anchors);
                }
            }
            let (key, mut state) = match old_drawn.remove_entry(figure.id) {
                Some((key, state)) if state.character == name => (key, state),
                Some((key, _)) => (key, self.new_drawn(device, &name, self.joints.len())),
                None => (
                    figure.id.to_owned(),
                    self.new_drawn(device, &name, self.joints.len()),
                ),
            };
            if physical.is_none() {
                state.stride = stride;
                state.attack_feet = attack_feet;
                state.foot_handoff = foot_handoff;
                state.planted = planted;
            } else {
                state.stride = Default::default();
                state.attack_feet = Default::default();
                state.foot_handoff = FootHandoff::default();
                state.planted = None;
            }
            state.guard = guard;
            state.elbows = elbows;
            state.in_take = figure.look.fade > 0.;
            // The fingers close on what the hold has them hold, on the figure's own skin.
            state.hands = state
                .hands
                .next(figure.pose, frame.zero_hp, physical.is_some());
            let empty = state.hands == dropped_gear::Hands::Empty;
            let mut closing = if empty {
                [None; 2]
            } else {
                finger_closing(&held)
            };
            if punch.is_some() && !empty && physical.is_none() {
                for side in [ArmSide::Left, ArmSide::Right] {
                    if character.hands.of(side).is_some() {
                        FigureHands::draw_fingers(&mut closing, side);
                    }
                }
            }
            if by_hold
                && bow_ready
                && bow_blend_and_draw.1
                && bow_blend_and_draw.0 > 0.25
                && let Some(grip) = held.iter().find(|grip| {
                    placements.as_ref().is_some_and(|items| {
                        items
                            .iter()
                            .any(|p| p.slot == grip.slot && p.mode == WeaponUseMode::Bow)
                    })
                })
            {
                let draw_side = if grip.side == ArmSide::Left {
                    ArmSide::Right
                } else {
                    ArmSide::Left
                };
                if character.hands.of(draw_side).is_some() {
                    FigureHands::draw_fingers(&mut closing, draw_side);
                }
            }
            state.fit_fingers(device, character, closing);
            if state.previous.is_none() {
                state.falls.first_seen(figure.pose);
            }
            state.falls.remember(&self.locals, placed, ground, now_ms);
            let before = state
                .previous
                .as_ref()
                .map_or(placed, |(before, _)| *before);
            let mut shaded = figure.look;
            shaded.tint = state.shading.sample(figure.pose, shaded.tint, now_ms);
            let look = &shaded;
            let factor = character.base_colour_factor;
            let tint: [f32; 3] =
                std::array::from_fn(|channel| look.tint[channel] * factor[channel]);
            upload_figure_skin_state(
                queue,
                &mut state,
                character,
                placed,
                before,
                &self.joints,
                &mut self.joint_bytes,
                tint,
                look,
            );

            state.effect_ground = ground.to_array();
            let reach_centre = body
                .as_ref()
                .filter(|_| physical.is_some())
                .map_or([base[0], base[1] + height_m * 0.5, base[2]], |anchors| {
                    anchors.chest
                });
            let mut reach_radius = height_m * REACH_HEIGHTS;

            for instance in &mut state.weapons {
                if instance
                    .release
                    .reset_if_needed(!empty, instance.active_this_frame, now_ms)
                {
                    instance.previous = None;
                    instance.carry = None;
                }
                instance.active_this_frame = false;
            }
            // A drop freezes the actual rendered loadout, including an empty
            // hand after a throw. Only a first snapshot needs a resting prop.
            if empty {
                if state.carried.is_none()
                    && let Some(loadout) = figure.loadout
                {
                    state.carried = Some(resolve_loadout_placements(
                        loadout,
                        &LoadoutContext {
                            stance: LoadoutStance::initial_for(&effective, loadout),
                            anim_state: AnimState::Idle,
                            active_attack_id: None,
                            thrown_released: false,
                            profile: &effective,
                        },
                    ));
                }
            } else if physical.is_none() {
                state.carried = placements;
            }
            self.place_figure_weapons(
                device,
                queue,
                &name,
                figure,
                &mut state,
                grid,
                scene,
                review.0,
                &mut new_weapon_requests,
                &mut cloth,
                reach_centre,
                &mut reach_radius,
                WeaponPlacementInput {
                    placed,
                    figure_rot,
                    ground,
                    base,
                    forward,
                    heading,
                    height_m,
                    aim,
                    bow_blend_and_draw,
                    bow_ready,
                    action_seq,
                    point_ready,
                    thrust,
                    is_acting,
                    anim_state,
                    clip_time_s,
                    now_ms,
                    physical_active: physical.is_some(),
                    body,
                    look,
                    wielder: wielder.as_ref(),
                    held: &held,
                    two_handed_hold,
                    transfers: &transfers,
                },
            );
            if let Some((rig, fit)) = cloth {
                scene.pose(device, queue, figure.id, rig, fit);
            }
            // Dissolve the independent ambient footprint with its caster.
            // Zero radius terminates the GPU support array, so remove
            // invisible samples instead of leaving holes before later actors.
            if figure.look.fade < 0.01 {
                self.contacts.truncate(contact_start);
            } else if figure.look.fade < 1. {
                for contact in &mut self.contacts[contact_start..] {
                    contact[3] *= figure.look.fade.sqrt();
                }
            }
            state.reach = (reach_centre, reach_radius);
            state.posed_at_ms = now_ms;
            state.cached_contacts = self.contacts[contact_start..].to_vec();
            self.drawn.insert(key, state);
        }
        if !new_weapon_requests.is_empty() {
            for mesh_id in new_weapon_requests {
                self.wanted_weapons.insert(mesh_id);
            }
            self.request_weapons();
        }
        self.request_motions(new_motion_requests);
        self.animators.retain(|id, _| self.drawn.contains_key(id));
        self.holds.retain(|id, _| self.drawn.contains_key(id));
        // A cue can precede the actor's first uploaded mesh. Keep their
        // loadout through streaming gaps until reset_aim starts a new fight.
        self.anchors.retain(|id, _| self.drawn.contains_key(id));
        self.weapon_anchors
            .retain(|id, _| self.drawn.contains_key(id));
        self.bowstrings.retain(|id, _| self.drawn.contains_key(id));
        self.plates.retain(|id, _| self.drawn.contains_key(id));
    }

    /// A figure's GPU state for a character of `joints` joints.
    pub(super) fn new_drawn(&self, device: &wgpu::Device, character: &str, joints: usize) -> Drawn {
        let joint_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield model joints"),
            size: (joints.max(1) * 2 * 64) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (uniform, group) = create_figure_binding(
            device,
            &self.figure_layout,
            &joint_buffer,
            "battlefield model figure",
            "battlefield model figure",
        );
        Drawn {
            character: character.to_owned(),
            falls: Default::default(),
            injury: Default::default(),
            stride: Default::default(),
            attack_feet: Default::default(),
            foot_handoff: FootHandoff::default(),
            effect_ground: [0.; 3],
            elbows: Default::default(),
            planted: None,
            shading: Default::default(),
            hands: Default::default(),
            carried: None,
            guard: Default::default(),
            uniform,
            joints: joint_buffer,
            group,
            previous: None,
            reach: ([0.0; 3], 0.0),
            visible: true,
            in_take: true,
            weapons: Vec::new(),
            closed: None,
            posed_at_ms: f64::NEG_INFINITY,
            cached_contacts: Vec::new(),
        }
    }

    pub(super) fn weapon_instance<'a>(
        &self,
        device: &wgpu::Device,
        instances: &'a mut Vec<WeaponInstanceGpu>,
        slot: WeaponSlotKind,
        mesh_id: String,
    ) -> &'a mut WeaponInstanceGpu {
        let index = instances
            .iter()
            .position(|i| i.slot == slot)
            .unwrap_or_else(|| {
                let index = instances.len();
                instances.push(self.new_weapon_instance(device, slot, mesh_id.clone()));
                index
            });
        let instance = &mut instances[index];
        if instance.mesh_id != mesh_id {
            instance.mesh_id = mesh_id;
            instance.previous = None;
            instance.carry = None;
            instance.release = Default::default();
        }
        instance
    }

    fn new_weapon_instance(
        &self,
        device: &wgpu::Device,
        slot: WeaponSlotKind,
        mesh_id: String,
    ) -> WeaponInstanceGpu {
        let (uniform, group) = create_figure_binding(
            device,
            &self.figure_layout,
            &self.weapon_joints,
            "battlefield weapon uniform",
            "battlefield weapon figure",
        );
        WeaponInstanceGpu {
            slot,
            mesh_id,
            uniform,
            group,
            previous: None,
            carry: None,
            release: Default::default(),
            active_this_frame: false,
        }
    }
}

fn ease_in(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn bow_timing(
    anim_state: AnimState,
    is_acting: bool,
    clip_time_s: Option<f32>,
    playing_clip: &Option<crate::models::ClipEntry>,
) -> (f32, bool) {
    if anim_state != AnimState::Ranged || !is_acting {
        return (0.0, false);
    }
    let (Some(t), Some(clip)) = (clip_time_s, playing_clip.as_ref()) else {
        return (0.5, false);
    };
    let from_s = clip.from_s.unwrap_or(0.0);
    let release = clip.release_s.unwrap_or(from_s + 0.8);
    let draw_start = from_s + 0.10 * (release - from_s);
    let is_drawing = t >= draw_start && t < release;
    let blend = ease_in((t - from_s) / (0.68 * (release - from_s)).max(0.05))
        * (1. - ease_in((t - release - 0.14) / 0.56));
    (blend, is_drawing)
}

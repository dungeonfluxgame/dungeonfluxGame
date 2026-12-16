//! Per-frame `ModelStage::update` orchestrator driving pose, footing, arm IK, weapon holds,
//! cloth fitting, GPU skin upload, and weapon placement.

use crate::animator::{Animator, FigureInput, idle_phase_ms, plant_standing_feet};
use crate::battle_fall::Floor;
use crate::figures::Pose;
use crate::motion_driver::MotionFetch;

use super::super::lighting::PipelineCheck;
use super::super::placement::WeaponPlacementInput;
use super::super::{ModelInput, ModelStage, Slot};
use super::{arm_ik, finalize, footing, holds, pose};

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
        let (max_idle_poses_per_frame, idle_refresh_allow) =
            pose::select_idle_refreshes(figures, &old_drawn, &self.animators, now_ms);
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
            if pose::can_reuse_throttled_idle(
                figures.len(),
                figure,
                &name,
                anim_state,
                is_acting,
                recently_acted,
                waiting_draw.is_none(),
                animator.cued_move().is_none(),
                &old_drawn,
                now_ms,
                &idle_refresh_allow,
                &mut idle_refreshes_this_frame,
                max_idle_poses_per_frame,
            ) && let Some(kept) = old_drawn.remove(figure.id)
            {
                self.contacts.extend_from_slice(&kept.cached_contacts);
                scene.keep_present(figure.id, kept.visible);
                self.drawn.insert(figure.id.to_owned(), kept);
                continue;
            }
            let clip_time_s = animator.action_clip_time_s(now_ms);
            let playing_clip = animator.playing_clip().cloned();
            let (mut placements, class) = pose::resolve_placements(
                &mut self.loadout_states,
                figure,
                &effective,
                anim_state,
                clip_time_s,
                playing_clip.as_ref(),
            );
            pose::attach_motion_and_log(
                self.motions.as_ref(),
                self.paused,
                &mut self.log,
                &mut new_motion_requests,
                animator,
                figure,
                character.hip_height_m,
                grid.square_m,
                anim_state,
                is_acting,
                class,
                changes,
                now_ms,
            );
            let phase_ms = idle_phase_ms(figure.id);
            let mut pose = animator.pose_breathing(
                &shared.clips,
                character.profile.bind_pose(),
                now_ms,
                self.breath_ms + phase_ms,
            );
            let rolling = animator.rolling() && figure.pose == Pose::Standing;
            let transfers = pose::apply_standing_pose_and_transfers(
                &pose::StandingPoseInput {
                    figure,
                    character,
                    name: &name,
                    class,
                    anim_state,
                    action_seq,
                    is_acting,
                    waiting_draw_none: waiting_draw.is_none(),
                    clip_time_s,
                    playing_clip: playing_clip.as_ref(),
                    rolling,
                    phase_ms,
                    now_ms,
                    breath_ms: self.breath_ms,
                },
                &mut pose,
                animator,
                &mut placements,
                &mut old_drawn,
                &mut self.loadout_states,
                self.motions.as_ref(),
                &mut new_motion_requests,
            );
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
            let step = footing::compute_attack_step(
                &mut self.loadout_states,
                animator,
                character,
                figure,
                &self.worlds,
                class,
                anim_state,
                action_seq,
                clip_time_s,
                playing_clip.as_ref(),
                rolling,
                grid.square_m,
                now_ms,
            );
            let floor = Floor {
                grid,
                fallback: figure.base[1],
            };
            let footing = footing::solve_footing(
                character,
                &name,
                figure,
                animator,
                &pose,
                &step,
                &floor,
                anim_state,
                waiting_draw.is_some(),
                now_ms,
                &self.ik_backend,
                &mut self.locals,
                &mut self.worlds,
                &mut old_drawn,
            );
            let contact_start = self.contacts.len();
            let fall = footing::apply_falls_and_contacts(
                character,
                &name,
                figure,
                grid,
                &pose,
                footing.base,
                footing.placed,
                step.ground,
                step.height_m,
                is_acting,
                rolling,
                now_ms,
                self.motions.as_ref(),
                &self.ik_backend,
                &mut self.locals,
                &mut self.worlds,
                &mut old_drawn,
                &mut self.contacts,
                &mut self.body_impacts,
                (&mut *review.0, review.1),
            );
            let base = fall.base;
            let placed = fall.placed;
            let figure_rot = placed.rotation_quat();
            // A figure its machine poses holds its weapons by the rig library's hold
            // (`weapon_hold`). Both drivers use the action clock for the draw.
            // The engine keeps its measured grip and handles strike contact after fitting.
            // TODO(DEV-12): a browser test that a machine-driven figure's weapons are drawn at
            // their holds' frames with the fingers closed and a held bow's string in the
            // string hand, and that a figure the manifest's clips pose is drawn as before.
            let by_hold =
                animator.arms_by_hold() && !fall.physical_active && figure.pose == Pose::Standing;
            let targets = arm_ik::compute_aim_targets(
                figure,
                base,
                step.height_m,
                class,
                anim_state,
                is_acting,
                waiting_draw,
                clip_time_s,
                playing_clip.as_ref(),
                step.step_target,
                step.thrust,
                step.missed,
            );
            arm_ik::solve_aim_and_bow_ik(
                character,
                figure,
                placed,
                figure_rot,
                step.height_m,
                class,
                by_hold,
                fall.physical_active,
                &targets,
                step.punch,
                step.striking,
                step.thrust,
                waiting_draw.is_none(),
                clip_time_s,
                playing_clip.as_ref(),
                &self.ik_backend,
                &mut self.locals,
                &mut self.worlds,
            );
            let two_handed = arm_ik::solve_two_handed_grip(
                character,
                &name,
                figure,
                placed,
                figure_rot,
                base,
                step.ground,
                step.heading,
                step.height_m,
                anim_state,
                by_hold,
                fall.physical_active,
                step.thrust,
                targets.aim,
                now_ms,
                placements.as_deref(),
                self.weapon_manifest.as_ref(),
                &self.ik_backend,
                &mut self.locals,
                &mut self.worlds,
                &mut old_drawn,
            );
            let mut holds_out = holds::solve_weapon_holds(
                character,
                figure,
                animator,
                placed,
                base,
                step.heading,
                step.height_m,
                class,
                anim_state,
                by_hold,
                fall.physical_active,
                step.advance.is_some(),
                step.striking,
                step.missed,
                step.delta,
                step.thrust,
                &targets,
                now_ms,
                placements.as_deref(),
                self.weapon_manifest.as_ref(),
                &self.weapons,
                &mut self.holds,
                &mut self.locals,
                &mut self.worlds,
            );
            let elbows = holds::apply_elbow_guard(
                character,
                &name,
                figure,
                placed,
                figure_rot,
                fall.physical_active,
                is_acting,
                step.advance.is_some(),
                footing.planned_arc,
                &floor,
                now_ms,
                placements.as_deref(),
                holds_out.grip_class,
                holds_out.contact_pivot,
                &mut holds_out.held,
                &old_drawn,
                &mut self.locals,
                &mut self.worlds,
                (&mut *review.0, review.1),
            );
            let lie_share = animator.lie_share();
            character
                .model
                .skin
                .joint_matrices(&self.worlds, &mut self.joints);
            let mut cloth = finalize::prepare_cloth_rig(
                device,
                scene,
                character,
                &name,
                figure,
                lie_share,
                fall.physical_active,
                rolling,
                is_acting,
                &self.worlds,
                &self.joints,
                placed,
                base,
                step.heading,
                step.height_m,
                &floor,
            );
            finalize::update_plates_and_anchors(
                character,
                figure,
                &self.worlds,
                placed,
                rolling,
                &mut self.plates,
                &mut self.anchors,
            );
            let (key, mut state) = match old_drawn.remove_entry(figure.id) {
                Some((key, state)) if state.character == name => (key, state),
                Some((key, _)) => (key, self.new_drawn(device, &name, self.joints.len())),
                None => (
                    figure.id.to_owned(),
                    self.new_drawn(device, &name, self.joints.len()),
                ),
            };
            let committed = finalize::commit_drawn_state(
                device,
                queue,
                &mut state,
                character,
                figure,
                &effective,
                footing,
                two_handed.guard,
                elbows,
                fall.physical_active,
                fall.zero_hp,
                by_hold,
                targets.bow_ready,
                targets.bow_blend_and_draw,
                step.punch,
                &holds_out.held,
                placements,
                two_handed.body.as_ref(),
                &self.locals,
                &self.joints,
                &mut self.joint_bytes,
                base,
                placed,
                step.ground,
                step.height_m,
                now_ms,
            );
            let mut reach_radius = committed.reach_radius;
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
                committed.reach_centre,
                &mut reach_radius,
                WeaponPlacementInput {
                    placed,
                    figure_rot,
                    ground: step.ground,
                    base,
                    forward: two_handed.forward,
                    heading: step.heading,
                    height_m: step.height_m,
                    aim: targets.aim,
                    bow_blend_and_draw: targets.bow_blend_and_draw,
                    bow_ready: targets.bow_ready,
                    action_seq,
                    point_ready: targets.point_ready,
                    thrust: step.thrust,
                    is_acting,
                    anim_state,
                    clip_time_s,
                    now_ms,
                    physical_active: fall.physical_active,
                    body: two_handed.body,
                    look: &committed.shaded,
                    wielder: two_handed.wielder.as_ref(),
                    held: &holds_out.held,
                    two_handed_hold: two_handed.two_handed_hold,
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
            state.reach = (committed.reach_centre, reach_radius);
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
}

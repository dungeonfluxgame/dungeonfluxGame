//! Animation cues, loadout stances, combatant queries, and anti-aliasing controls for
//! [`super::ModelStage`].

use std::collections::BTreeMap;

use df_rig::Mat4;

use crate::aa::AaMode;
use crate::animator::{
    Animator, BodyAnchors, Pace, aim_turn_for, body_anchors, figure_matrix, move_pace_for,
    release_hand, release_ms_for, release_pose_for,
};
use crate::controls::ControlPanel;
use crate::models::{AnimProfile, AnimState};
use crate::motion_driver::{CueMoment, MotionLog, MotionMiss, fit_cue, motion_entry};
use crate::weapons::{
    BladeSwingSample, BowstringDraw, LoadoutStance, WeaponAnchors, WeaponSlotKind,
};
use crate::wire::{CueView, MotionCueView, VfxLogEntry};

use super::lighting::PipelineCheck;
use super::loader::custom_model_key;
use super::{Character, CueFigure, LoadoutState, ModelStage, Slot};

/// A cued move waiting for its clips: the machine plays it if they arrive before its moment,
/// else the figure acts as before cues.
pub(super) struct PendingCue {
    figure: String,
    cue: MotionCueView,
    moment: CueMoment,
}

impl ModelStage {
    /// Figure `id` plays cued move `cue` (`wire::MotionCueView`) in place of the act `moment`
    /// names, at the act's own moment: on its motion machine when the figure has one and the
    /// move's clips arrive in time, else as the act itself, exactly as with no cue. A stop cue
    /// ends the figure's looping move. A figure not drawn as its model (`target` is `None`, or
    /// its model is not in) plays nothing; the cue is logged `no_machine`, so every cue the
    /// host sends leaves a line.
    // TODO(DEV-12): browser test of the motion engine: the index and a figure's clips are fetched
    // once, a cue waits for its clips and falls back to its act at its moment.
    /// Triggers a manual action animation (`AnimState::Melee`, `AnimState::Parry`, etc.) on `id`.
    pub fn trigger_act(&mut self, id: &str, state: AnimState, now_ms: f64) {
        if let Some(animator) = self.animators.get_mut(id) {
            animator.act(state, now_ms);
        }
    }

    /// Sets whether `id` should hold a crouched combat stance.
    pub fn set_crouching(&mut self, id: &str, crouching: bool) {
        if let Some(animator) = self.animators.get_mut(id) {
            animator.set_crouching(crouching);
        }
    }

    /// Whether `id` is currently playing a full-body action clip (attack, parry, cast, etc.).
    pub fn is_acting(&self, id: &str, now_ms: f64) -> bool {
        self.animators
            .get(id)
            .is_some_and(|animator| animator.is_acting(now_ms))
    }

    pub fn cue_for(
        &mut self,
        id: &str,
        target: Option<CueFigure<'_>>,
        cue: &MotionCueView,
        moment: CueMoment,
    ) {
        let ready = target.filter(|((art, model_url), _)| self.is_ready_for(*art, *model_url));
        let key = ready.and_then(|((art, model_url), profile)| {
            Some((self.character_key(art, model_url)?, profile))
        });
        let (Some((key, profile)), Some(shared)) = (key, &self.shared) else {
            self.log_unplayed(id, cue, moment.at_ms);
            return;
        };
        let effective = self.effective_profile(&key, profile);
        let animator = self.animators.entry(id.to_owned()).or_insert_with(|| {
            Animator::with_profile(&shared.manifest, effective.clone(), moment.at_ms)
        });
        animator.set_profile(&shared.manifest, effective.clone(), moment.at_ms);
        if cue.stop {
            animator.stop_cue(cue.id, moment.at_ms + f64::from(cue.delay_ms));
            return;
        }
        let act_release_ms = moment
            .fallback
            .map(|(state, variant)| release_ms_for(&shared.manifest, &effective, state, variant));
        let mut fitted = cue.clone();
        if let Some(Some(equipped)) = animator.engine_weapon() {
            crate::motion_driver::fit_grip_class(&mut fitted, equipped);
        }
        let pending = PendingCue {
            figure: id.to_owned(),
            cue: fitted,
            moment: CueMoment {
                act_release_ms,
                ..moment
            },
        };
        let now_ms = moment.now_ms;
        if let Some(waiting) = self.settle_cue(pending, now_ms) {
            self.pending_cues.push(waiting);
        }
    }

    /// Logs `cue` of figure `id`, which no machine plays, at `at_ms`.
    fn log_unplayed(&mut self, id: &str, cue: &MotionCueView, at_ms: f64) {
        let key = cue.motion.as_deref().unwrap_or("stop");
        let log = MotionLog::clips(cue.id, key, cue.variation, at_ms, "no_machine");
        self.log.push(motion_entry(id, &log));
    }

    /// Gives `pending` to its figure's machine when its clips are in, or to the manifest's
    /// clips when the machine cannot play it; returns it while it can still wait.
    pub(super) fn settle_cue(&mut self, pending: PendingCue, now_ms: f64) -> Option<PendingCue> {
        let (cue, moment) = (&pending.cue, &pending.moment);
        let Some(animator) = self.animators.get_mut(&pending.figure) else {
            // The figure left the stage while its cue waited.
            self.log_unplayed(&pending.figure, cue, moment.at_ms);
            return None;
        };
        // The act it replaces starts at the figure's moment, so the wait ends there.
        // Non-fallback cues (dodge, disengage, chants) get a short fetch grace window so
        // first-use clips finish loading instead of dropping on frame 0.
        let grace_ms = if moment.fallback.is_none() {
            450.0
        } else {
            0.0
        };
        let delay_ms = moment
            .fallback
            .map_or(f64::from(cue.delay_ms).max(grace_ms), |_| 0.0);
        let waits = now_ms < moment.at_ms + delay_ms;
        let (why, missing) = match &self.motions {
            None => ("no_machine", Vec::new()),
            Some(_) if animator.engine_weapon().is_none() => ("no_machine", Vec::new()),
            Some(library) => match library.resolve(cue) {
                // The live machine yields to the fitted reaction, physics and
                // recovery as one continuous condition change.
                Ok(resolved) if resolved.kind == df_anim::MotionKind::Down => {
                    if let Some(state) = self.drawn.get_mut(&pending.figure)
                        && state.falls.cue(&resolved.key, cue.variation)
                    {
                        let mut log = MotionLog::clips(
                            cue.id,
                            &resolved.key,
                            cue.variation,
                            moment.at_ms,
                            "physical",
                        );
                        log.driver = crate::motion_driver::MotionDriverKind::Ragdoll;
                        animator.cue_clips(log, None);
                        return None;
                    }
                    ("fall", Vec::new())
                }
                Ok(resolved) => {
                    let moment = CueMoment { now_ms, ..*moment };
                    animator.cue(fit_cue(cue, resolved, &moment));
                    return None;
                }
                Err(MotionMiss::NotLoaded(files)) => ("not_loaded", files),
                Err(MotionMiss::Unplayable(why)) => (why, Vec::new()),
            },
        };
        let can_wait =
            waits && self.motions.is_some() && matches!(why, "no_machine" | "not_loaded");
        if !can_wait {
            let key = cue.motion.as_deref().unwrap_or_default();
            let log = MotionLog::clips(cue.id, key, cue.variation, moment.at_ms, why);
            animator.cue_clips(log, moment.fallback);
        }
        self.request_motions(missing);
        can_wait.then_some(pending)
    }

    /// Apply the blast to every damaged body at its own contact, radially
    /// from the blast centre. An actor at the centre falls away from the caster.
    pub fn blast_contact(
        &mut self,
        id: &str,
        origin: [f32; 3],
        caster: Option<[f32; 3]>,
        at_ms: f64,
    ) {
        if let Some(target) = self.drawn.get_mut(id) {
            target.falls.blast(origin, caster, at_ms);
        }
    }

    /// Updates a combatant's active weapon stance and aim target when a feed cue arrives.
    pub fn note_cue(
        &mut self,
        actor_id: &str,
        cue: &CueView,
        target_id: Option<&str>,
        at_ms: f64,
        action: bool,
        missed: bool,
    ) {
        use crate::wire::CueKind;
        if matches!(cue.kind, CueKind::Melee | CueKind::Ranged)
            && !missed
            && let Some(source) = self.anchors.get(actor_id)
            && let Some(target) = target_id.and_then(|id| self.drawn.get_mut(id))
        {
            target.falls.impact(source.chest, cue.heavy, at_ms);
        }
        // Damage, buffs and follow-up feature cues can share the actor without
        // asking them to change what is in their hands during a roll.
        if !action {
            return;
        }
        let entry = self
            .loadout_states
            .entry(actor_id.to_owned())
            .or_insert(LoadoutState {
                equipment: Default::default(),
                stance: LoadoutStance::Melee,
                active_attack_id: None,
                step_target: None,
                punch: None,
                missed: false,
            });
        entry.stance = LoadoutStance::from_cue(cue, entry.stance);
        entry.active_attack_id.clone_from(&cue.attack);
        entry.step_target = None;
        entry.punch = None;
        entry.missed = missed;
    }

    /// The live world-space VFX anchors (grip, blade base, tip) of `id`'s primary active weapon.
    pub fn weapon_anchors(&self, id: &str) -> Option<WeaponAnchors> {
        self.weapon_anchors.get(id).copied()
    }

    /// Live swinging blade hilt-to-tip samples for every held blade in an attack swing this frame.
    pub fn blade_swings(&self) -> &BTreeMap<(String, WeaponSlotKind), BladeSwingSample> {
        &self.blade_swings
    }

    /// Live bowstring world-space endpoints for all archers holding a bow.
    pub fn bowstrings(&self) -> &BTreeMap<String, BowstringDraw> {
        &self.bowstrings
    }

    pub fn effect_ground(&self, id: &str) -> Option<[f32; 3]> {
        Some(self.drawn.get(id)?.effect_ground)
    }

    pub fn planted(&self, id: &str) -> Option<crate::battle_stride::Plant> {
        self.drawn.get(id)?.planted
    }

    pub fn slings(&self) -> &[crate::figures::Vertex] {
        &self.slings
    }

    pub fn watching(&self, id: &str) -> bool {
        self.animators.get(id).is_none_or(Animator::watching)
    }

    /// Restarting a fight can reuse actor ids. Forget the previous targets and holds.
    pub fn reset_aim(&mut self) {
        // The draw slots also own ragdolls and detached props. A replay can
        // reuse every actor id and begin with a different set of survivors.
        self.drawn.clear();
        self.gear_impacts.clear();
        self.body_impacts.clear();
        self.weapon_anchors.clear();
        self.blade_swings.clear();
        self.loadout_states.clear();
        self.animators.clear();
        self.holds.clear();
        self.anchors.clear();
    }

    /// Resolves the character slot key for a built-in `art` or custom `model_url`.
    pub(super) fn character_key(
        &self,
        art: Option<&str>,
        model_url: Option<&str>,
    ) -> Option<String> {
        if let Some(url) = model_url {
            return Some(custom_model_key(url));
        }
        let art = art?;
        self.shared
            .as_ref()?
            .manifest
            .character_for_art(art)
            .map(ToOwned::to_owned)
    }

    /// Enriches `profile` with a built-in character's manifest species when `species_id` is unset.
    pub(super) fn effective_profile(
        &self,
        character_key: &str,
        profile: &AnimProfile,
    ) -> AnimProfile {
        if profile.species_id.is_some() {
            return profile.clone();
        }
        self.shared
            .as_ref()
            .and_then(|shared| shared.manifest.characters.get(character_key))
            .and_then(|entry| entry.species.as_deref())
            .map_or_else(
                || profile.clone(),
                |species| profile.with_species_fallback(species),
            )
    }

    /// The character standing for built-in `art` or custom `model_url`, once ready on the GPU.
    fn ready_for(&self, art: Option<&str>, model_url: Option<&str>) -> Option<&Character> {
        if self.pipeline_check != PipelineCheck::Valid {
            return None;
        }
        let key = self.character_key(art, model_url)?;
        match self.characters.get(&key)? {
            Slot::Ready(character) => Some(character),
            Slot::Loading | Slot::Failed => None,
        }
    }

    /// Whether a figure with built-in `art` or custom `model_url` is drawn as its 3D model.
    pub fn is_ready_for(&self, art: Option<&str>, model_url: Option<&str>) -> bool {
        self.ready_for(art, model_url).is_some()
    }

    /// How tall a figure with built-in `art` or custom `model_url` stands, in metres; `None`
    /// until its model is ready.
    pub fn height_m_for(&self, art: Option<&str>, model_url: Option<&str>) -> Option<f32> {
        self.ready_for(art, model_url)
            .map(|character| character.footing.height * character.scale)
    }

    /// How a figure walks a move of `squares` squares `square_m` wide under `profile`; `None`
    /// until its model is ready.
    pub fn pace_for(
        &self,
        art: Option<&str>,
        model_url: Option<&str>,
        profile: &AnimProfile,
        squares: usize,
        square_m: f32,
    ) -> Option<Pace> {
        let shared = self.shared.as_ref()?;
        let key = self.character_key(art, model_url)?;
        let character = self.ready_for(art, model_url)?;
        let effective = self.effective_profile(&key, profile);
        move_pace_for(
            &shared.manifest,
            &shared.clips,
            &effective,
            character.hip_height_m,
            squares,
            square_m,
        )
    }

    /// When the effect of action `state` (`variant_index`) leaves a modelled figure under
    /// `profile`, in milliseconds from the action's start; `None` while not drawn as its model.
    pub fn release_ms_for(
        &self,
        art: Option<&str>,
        model_url: Option<&str>,
        profile: &AnimProfile,
        state: AnimState,
        variant_index: u64,
    ) -> Option<f64> {
        let key = self.character_key(art, model_url)?;
        self.ready_for(art, model_url)?;
        let effective = self.effective_profile(&key, profile);
        Some(release_ms_for(
            &self.shared.as_ref()?.manifest,
            &effective,
            state,
            variant_index,
        ))
    }

    /// How many figures are drawn as their models.
    pub fn drawn_count(&self) -> usize {
        self.drawn.len()
    }

    pub fn visible_count(&self) -> usize {
        self.drawn.values().filter(|state| state.visible).count()
    }

    /// Each figure drawn as its model, by id, with its drawn crown-to-sole height in metres
    /// (its rig's measured height times the scale it is drawn at), for the page's diagnostics.
    pub fn measured_heights_m(&self) -> Vec<(String, f32)> {
        self.drawn
            .iter()
            .filter_map(|(id, drawn)| match self.characters.get(&drawn.character) {
                Some(Slot::Ready(character)) => {
                    Some((id.clone(), character.footing.height * character.scale))
                }
                _ => None,
            })
            .collect()
    }

    /// Adds the "Figures" section to the tool panel `panel`: the anti-aliasing switch, read by
    /// `read_controls`.
    pub fn add_controls(&mut self, panel: &mut ControlPanel) {
        let Some(section) = panel.section("Figures") else {
            return;
        };
        let on = self.aa_mode == AaMode::Multisample;
        self.aa_toggle = panel.toggle(&section, "Anti-aliasing", on);
    }

    /// Takes the tool panel's anti-aliasing switch, after one of its controls changed.
    pub fn read_controls(&mut self) {
        if let Some(toggle) = &self.aa_toggle {
            self.aa_mode = if toggle.on() {
                AaMode::Multisample
            } else {
                AaMode::Off
            };
        }
    }

    pub fn set_showcase_aa(&mut self, enabled: bool) {
        self.aa_mode = if enabled {
            AaMode::Multisample
        } else {
            AaMode::Off
        };
    }

    /// The anti-aliasing drawn: the mode asked for once the browser accepted its pipelines.
    pub(super) fn aa_mode(&self) -> AaMode {
        match self.aa_check {
            PipelineCheck::Valid => self.aa_mode,
            PipelineCheck::Pending | PipelineCheck::Invalid => AaMode::Off,
        }
    }

    /// Runs idle figures' breath `breath_ms` ahead of the stage's clock: while the battle is
    /// paused its clock stands still and they keep breathing (`pause::PauseClock::breath_ms`).
    pub fn set_breath(&mut self, breath_ms: f64, paused: bool) {
        self.breath_ms = breath_ms;
        self.paused = paused;
    }

    /// Figure `id`'s posed hands, chest and head on the last frame, while it is drawn as its
    /// model: where effects land on it.
    pub fn anchors(&self, id: &str) -> Option<BodyAnchors> {
        self.anchors.get(id).copied()
    }

    /// Where figure `id`'s name plate points on the last frame, while it is drawn as its model:
    /// just over its own crown.
    pub fn plate(&self, id: &str) -> Option<[f32; 3]> {
        self.plates.get(id).copied()
    }

    /// Where the effect of action `state` (`variant_index`) leaves a modelled figure standing at
    /// `base` facing `heading`; `None` while it is not drawn as its model or has no release moment.
    pub fn release_point_for(
        &mut self,
        target: (Option<&str>, Option<&str>),
        profile: &AnimProfile,
        action: (AnimState, u64, Option<df_rig::WeaponClass>),
        base: [f32; 3],
        heading: f32,
    ) -> Option<[f32; 3]> {
        let (art, model_url) = target;
        let (state, variant_index, class) = action;
        let name = self.character_key(art, model_url)?;
        let effective = self.effective_profile(&name, profile);
        let shared = self.shared.as_ref()?;
        let Some(Slot::Ready(character)) = self.characters.get(&name) else {
            return None;
        };
        let performance =
            crate::performance::Performance::for_action(class, state, variant_index, None, None);
        let (motion_key, turned) = if let Some(performance) = &performance {
            (format!("db:{}", performance.id()), heading)
        } else {
            let key = shared
                .manifest
                .resolve_for(&effective, state, variant_index)?
                .motion
                .log_name();
            (
                key,
                heading + aim_turn_for(&shared.manifest, &effective, state, variant_index),
            )
        };
        let own = *self
            .releases
            .entry((name, motion_key))
            .or_insert_with(|| {
                let pose = if let Some(mut pose) =
                    performance.as_ref().and_then(|action| action.release())
                {
                    self.ik_backend.solver().enforce_limits(&mut pose);
                    pose
                } else {
                    release_pose_for(
                        &shared.manifest,
                        &shared.clips,
                        character.profile.bind_pose(),
                        &effective,
                        state,
                        variant_index,
                        self.ik_backend.solver(),
                    )?
                };
                let rig = &character.model.rig;
                let mut locals = Vec::new();
                let mut worlds = Vec::new();
                character.profile.pose_locals(rig, &pose, &mut locals);
                rig.world_matrices(&locals, &mut worlds);
                body_anchors(&character.profile, &worlds, &Mat4::IDENTITY)
            })
            .as_ref()?;
        let placed = figure_matrix(base, turned, character.scale, &character.footing, 0.0);
        let point = own.release(release_hand(state));
        Some(
            placed
                .transform_point(df_rig::Vec3::from_array(point))
                .to_array(),
        )
    }

    /// Figure `id` acts `state` (`variant_index`) at `at_ms` under `profile`, when drawn as a 3D
    /// model.
    pub fn act_for(
        &mut self,
        id: &str,
        target: (Option<&str>, Option<&str>),
        profile: &AnimProfile,
        action: (AnimState, u64),
        at_ms: f64,
        ready_ms: f64,
    ) {
        let (art, model_url) = target;
        let (state, variant_index) = action;
        if !self.is_ready_for(art, model_url) {
            return;
        }
        let Some(key) = self.character_key(art, model_url) else {
            return;
        };
        let effective = self.effective_profile(&key, profile);
        let Some(shared) = &self.shared else {
            return;
        };
        let animator = self
            .animators
            .entry(id.to_owned())
            .or_insert_with(|| Animator::with_profile(&shared.manifest, effective.clone(), at_ms));
        let start = if state == AnimState::Dodge {
            crate::animator::dodge_start_ms(
                &shared.manifest,
                &effective,
                variant_index,
                ready_ms,
                at_ms,
            )
        } else {
            at_ms
        };
        animator.set_profile(&shared.manifest, effective, start);
        animator.act_variant(state, start, variant_index);
    }

    /// The model log entries since the last call: loads, failures and changes of state.
    pub fn take_log(&mut self) -> Vec<VfxLogEntry> {
        std::mem::take(&mut self.log)
    }
}

//! Crowd idle-pose throttling, loadout placement resolution, motion-engine attachment, and
//! standing posture / equipment transfer adjustments for [`super::super::ModelStage`].

use std::collections::BTreeMap;

use df_rig::{StandardPose, WeaponClass, WeaponSocket};

use crate::animator::{Animator, StateChange, change_entry};
use crate::equipment::Transfer;
use crate::figures::Pose;
use crate::models::{AnimProfile, AnimState, ClipEntry};
use crate::motion_driver::{MotionFetch, MotionLibrary, MotionMiss, attach_entry, motion_entry};
use crate::weapons::{
    LoadoutContext, LoadoutStance, WeaponPlacement, WeaponSlotKind, WeaponUseMode,
    resolve_loadout_placements,
};
use crate::wire::VfxLogEntry;

use super::super::{Character, Drawn, LoadoutState, ModelInput};

/// Pre-selects the oldest overdue idle figures past their refresh interval, strictly excluding
/// active/recovering actors and classifying settled corpses at 500 ms so visible corpses never
/// starve living visible bystanders. During active contact/cast exchanges, drops to 1 idle pose
/// per frame so hero close-ups never stall on background posing.
pub(super) fn select_idle_refreshes(
    figures: &[ModelInput<'_>],
    old_drawn: &BTreeMap<String, Drawn>,
    animators: &BTreeMap<String, Animator>,
    now_ms: f64,
) -> (usize, Vec<String>) {
    let live_exchange = figures
        .iter()
        .any(|f| f.contact.is_some() || f.incoming_blow.is_some() || f.cast_release_ms.is_some());
    let max_idle_poses_per_frame: usize = if live_exchange { 1 } else { 3 };
    let mut overdue_idle: Vec<(bool, f64, String)> = old_drawn
        .iter()
        .filter_map(|(id, old)| {
            let animator = animators.get(id);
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
    (max_idle_poses_per_frame, idle_refresh_allow)
}

/// Checks whether a crowd bystander or settled corpse can skip re-posing on this frame and reuse
/// its previously uploaded GPU skin and cached ground contacts.
#[allow(
    clippy::too_many_arguments,
    reason = "evaluates crowd pose throttling criteria"
)]
pub(super) fn can_reuse_throttled_idle(
    figures_len: usize,
    figure: &ModelInput<'_>,
    name: &str,
    anim_state: AnimState,
    is_acting: bool,
    recently_acted: bool,
    waiting_draw_none: bool,
    cued_move_none: bool,
    old_drawn: &BTreeMap<String, Drawn>,
    now_ms: f64,
    idle_refresh_allow: &[String],
    idle_refreshes_this_frame: &mut usize,
    max_idle_poses_per_frame: usize,
) -> bool {
    // In large crowd battles, reuse settled corpse poses (`Down`/`Death` once ragdoll
    // sleeps) at 2 Hz, off-screen idle figures at 2 Hz, and visible idle bystanders at
    // 20 Hz (48 ms) with a hard per-frame refresh cap so `pose_ms` never spikes.
    let active_fall = old_drawn
        .get(figure.id)
        .is_some_and(|old| old.falls.is_active_physics());
    let is_settled_body = matches!(anim_state, AnimState::Down | AnimState::Death) && !active_fall;
    let throttle_candidate = figures_len > 6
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
        && waiting_draw_none
        && cued_move_none;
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
        let within_interval = now_ms >= old.posed_at_ms && now_ms - old.posed_at_ms < interval_ms;
        let prioritized = idle_refresh_allow.iter().any(|id| id == figure.id);
        let over_frame_budget = *idle_refreshes_this_frame >= max_idle_poses_per_frame
            || (!idle_refresh_allow.is_empty() && !prioritized);
        if within_interval || over_frame_budget {
            return true;
        }
        *idle_refreshes_this_frame += 1;
    }
    false
}

/// Resolves the active weapon loadout placements and primary grip weapon class for one figure.
pub(super) fn resolve_placements(
    loadout_states: &mut BTreeMap<String, LoadoutState>,
    figure: &ModelInput<'_>,
    effective: &AnimProfile,
    anim_state: AnimState,
    clip_time_s: Option<f32>,
    playing_clip: Option<&ClipEntry>,
) -> (Option<Vec<WeaponPlacement>>, Option<WeaponClass>) {
    let mut placements = figure.loadout.map(|loadout| {
        let state = loadout_states
            .entry(figure.id.to_owned())
            .or_insert_with(|| LoadoutState {
                equipment: Default::default(),
                stance: LoadoutStance::initial_for(effective, loadout),
                active_attack_id: None,
                step_target: None,
                punch: None,
                missed: false,
            });
        let release_s = playing_clip.and_then(|clip| clip.release_s);
        let thrown_released = anim_state == AnimState::Thrown
            && release_s.is_some_and(|release| clip_time_s.is_some_and(|t| t >= release));
        resolve_loadout_placements(
            loadout,
            &LoadoutContext {
                stance: state.stance,
                anim_state,
                active_attack_id: state.active_attack_id.as_deref(),
                thrown_released,
                profile: effective,
            },
        )
    });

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
    (placements, class)
}

/// Attaches the motion engine when ready for the figure's current weapon class and drains motion
/// and state-change logs.
#[allow(
    clippy::too_many_arguments,
    reason = "synchronizes motion library and logs for one figure"
)]
pub(super) fn attach_motion_and_log(
    motions: Option<&MotionLibrary>,
    paused: bool,
    log: &mut Vec<VfxLogEntry>,
    new_motion_requests: &mut Vec<MotionFetch>,
    animator: &mut Animator,
    figure: &ModelInput<'_>,
    hip_height_m: f32,
    square_m: f32,
    anim_state: AnimState,
    is_acting: bool,
    class: Option<WeaponClass>,
    changes: Vec<StateChange>,
    now_ms: f64,
) {
    // A figure standing ready gets its motion machine once its stance and gaits are
    // in, and a new one as soon as the weapon shown in its hand changes class, so the
    // stance is always the shown weapon's: the cues waiting on it stay, and only a
    // move that plays is first let end.
    if let Some(library) = motions
        && anim_state == AnimState::Idle
        && figure.pose == Pose::Standing
        && animator.engine_weapon() != Some(class)
        && !animator.engine_mid_move()
    {
        match library.machine(hip_height_m, class) {
            Ok(machine) => {
                let at_rest = paused
                    && animator.engine_weapon().is_none()
                    && figure.moving.is_none()
                    && !is_acting;
                animator.attach_engine(machine, class, square_m);
                if at_rest {
                    animator.settle_loaded_guard();
                }
                log.push(attach_entry(figure.id, class, now_ms));
            }
            Err(MotionMiss::NotLoaded(_)) => {
                new_motion_requests.extend(library.missing_for_figure(class));
            }
            Err(MotionMiss::Unplayable(_)) => {}
        }
    }
    for entry in animator.take_motion_log() {
        log.push(motion_entry(figure.id, &entry));
    }
    let performance = animator.perform(class);
    for change in changes {
        let mut entry = change_entry(figure.id, &change);
        if let Some(id) = performance.filter(|_| change.to == anim_state) {
            entry.part.push_str("/db:");
            entry.part.push_str(id);
        }
        log.push(entry);
    }
}

pub(super) struct StandingPoseInput<'a> {
    pub(super) figure: &'a ModelInput<'a>,
    pub(super) character: &'a Character,
    pub(super) name: &'a str,
    pub(super) class: Option<WeaponClass>,
    pub(super) anim_state: AnimState,
    pub(super) action_seq: u64,
    pub(super) is_acting: bool,
    pub(super) waiting_draw_none: bool,
    pub(super) clip_time_s: Option<f32>,
    pub(super) playing_clip: Option<&'a ClipEntry>,
    pub(super) rolling: bool,
    pub(super) phase_ms: f64,
    pub(super) now_ms: f64,
    pub(super) breath_ms: f64,
}

/// Applies standing posture overrides (look-at tracking, duck, shield guard, strike balance,
/// stride balance, carry arms, idle balance, injury shifts, and draw/stow equipment transfers).
#[allow(
    clippy::too_many_arguments,
    reason = "applies standing procedural pose layers in order"
)]
pub(super) fn apply_standing_pose_and_transfers(
    input: &StandingPoseInput<'_>,
    pose: &mut StandardPose,
    animator: &mut Animator,
    placements: &mut Option<Vec<WeaponPlacement>>,
    old_drawn: &mut BTreeMap<String, Drawn>,
    loadout_states: &mut BTreeMap<String, LoadoutState>,
    motions: Option<&MotionLibrary>,
    new_motion_requests: &mut Vec<MotionFetch>,
) -> [Option<Transfer>; 2] {
    let figure = input.figure;
    let character = input.character;
    let anim_state = input.anim_state;
    let class = input.class;
    let now_ms = input.now_ms;
    let phase_ms = input.phase_ms;
    if figure.pose == Pose::Standing && !input.rolling {
        // The engine's reaction can outlast the shorter table act.
        // Keep the same spatial bound through recovery and handover.
        if figure.moving.is_none() && !animator.off_feet() {
            crate::animator::on_square(pose);
        }
        let watching = figure.watch_target.is_some() && animator.watching() && !figure.peaceful;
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
                at[1] - figure.base[1] - character.footing.height * character.scale * origin,
                at[2] - figure.base[2],
            ]
        });
        if figure.duck > 0. && anim_state == AnimState::Idle && figure.moving.is_none() {
            crate::animator::duck(pose, figure.duck);
        }
        let strapped = placements.as_ref().is_some_and(|items| {
            items.iter().any(|item| {
                item.mode == WeaponUseMode::Shield && item.socket == WeaponSocket::LeftForearm
            })
        });
        animator.shield_guard(pose, strapped, now_ms);
        animator.track(
            pose,
            character.profile.bind_pose(),
            offset,
            figure.peaceful,
            now_ms,
        );
        if !strapped
            && matches!(
                class,
                Some(WeaponClass::OneHandedBlade | WeaponClass::OneHandedHafted)
            )
            && matches!(
                anim_state,
                AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
            )
            && !placements
                .as_ref()
                .is_some_and(|items| items.iter().any(|p| p.socket == WeaponSocket::LeftHand))
            && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == input.action_seq)
        {
            crate::animator::balance_strike(pose, ((now_ms - at) * 0.001) as f32);
        }
        if matches!(
            class,
            Some(WeaponClass::Thrown | WeaponClass::OneHandedBlade | WeaponClass::OneHandedHafted)
        ) && matches!(
            anim_state,
            AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
        ) && figure.attack_hit != Some(false)
            && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == input.action_seq)
            && let Some(key) = animator.cued_move()
        {
            crate::animator::carry_cut(pose, key, ((now_ms - at) * 0.001) as f32);
        }
    }
    if let Some(travel) = figure.travel
        && matches!(anim_state, AnimState::Walk | AnimState::Run)
        && !animator.off_feet()
        && animator.cued_move().is_none()
    {
        crate::animator::balance_stride(
            pose,
            travel.speed_m_s,
            character.footing.height * character.scale,
        );
    }
    if figure.pose == Pose::Standing && !animator.off_feet() {
        let active = !figure.peaceful && animator.arms_by_hold();
        let staff = active
            && class == Some(WeaponClass::Staff)
            && placements.as_ref().is_some_and(|items| {
                items
                    .iter()
                    .any(|p| p.is_primary_active && p.mode == WeaponUseMode::TwoHanded)
            });
        let paired = active
            && class == Some(WeaponClass::OneHandedBlade)
            && placements
                .as_ref()
                .is_some_and(|items| items.iter().any(|p| p.mode == WeaponUseMode::Shield));
        let release = figure
            .cast_release_ms
            .map(|at| ((now_ms - at) * 0.001) as f32)
            .or_else(|| {
                figure
                    .contact
                    .filter(|(seq, _)| *seq == input.action_seq)
                    .map(|(_, at)| ((now_ms - at) * 0.001) as f32)
            })
            .or_else(|| {
                input
                    .clip_time_s
                    .zip(input.playing_clip)
                    .and_then(|(time, clip)| Some((time - clip.release_s?) / clip.speed))
            });
        animator.carry_arms(pose, staff, paired, release, now_ms);
        animator.idle_balance(
            pose,
            phase_ms,
            now_ms,
            active && !input.is_acting && figure.moving.is_none() && figure.duck == 0.,
        );
    }
    // The load shift follows the actual support phase. Apply it before
    // retargeting so foot placement, held props and cloth see one pose.
    if let Some(previous) = old_drawn
        .get_mut(figure.id)
        .filter(|p| p.character == input.name)
    {
        let free = figure.pose == Pose::Standing
            && !figure.introducing
            && figure.duck <= 0.
            && !input.is_acting
            && input.waiting_draw_none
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
            && let Some(library) = motions
        {
            previous.injury.prepare_idle(
                figure.vitals,
                phase_ms,
                now_ms + input.breath_ms,
                library,
                new_motion_requests,
            );
        }
        previous.injury.apply(
            pose,
            figure.vitals,
            free,
            gait,
            phase_ms,
            (now_ms, input.breath_ms),
        );
    }
    let mut transfers = [None; 2];
    if let Some(items) = placements
        && let Some(state) = loadout_states.get_mut(figure.id)
    {
        let free = figure.pose == Pose::Standing
            && !input.rolling
            && !animator.off_feet()
            && !input.is_acting
            && !figure.introducing
            && matches!(
                anim_state,
                AnimState::Idle | AnimState::Walk | AnimState::Run
            );
        transfers = state.equipment.update(items, now_ms, free, pose);
    }
    transfers
}

//! Cloth rig preparation, nameplate/anchor updates, per-figure GPU skin upload, and GPU
//! figure/weapon instance buffer allocation for [`super::super::ModelStage`].

use std::collections::BTreeMap;

use df_rig::{ArmSide, ElbowGuard, Mat4, Transform, Vec3};

use crate::animator::{BodyAnchors, Punch, body_anchors};
use crate::battle_fall::Floor;
use crate::battle_scene::BattleScene;
use crate::cloth_mesh::BodyRigFrame;
use crate::dropped_gear;
use crate::figures::{Pose, label_over_head};
use crate::models::{AnimProfile, AnimState};
use crate::vfx_stage::ModelLook;
use crate::weapon_hold::{FigureHands, HeldPose, finger_closing};
use crate::weapons::{
    LoadoutContext, LoadoutStance, WeaponPlacement, WeaponSlotKind, WeaponUseMode,
    resolve_loadout_placements,
};

use super::footing::FootingResult;
use super::super::lighting::create_figure_binding;
use super::super::materials::upload_figure_skin_state;
use super::super::{
    Character, Drawn, FootHandoff, ModelInput, ModelStage, REACH_HEIGHTS, WeaponInstanceGpu,
};

/// Prepares the cloth collision rig for a standing or falling figure when dressed by `scene`.
#[allow(
    clippy::too_many_arguments,
    reason = "extracts cloth collision rig and surface fit"
)]
pub(super) fn prepare_cloth_rig(
    device: &wgpu::Device,
    scene: &mut BattleScene,
    character: &Character,
    name: &str,
    figure: &ModelInput<'_>,
    lie_share: f32,
    physical_active: bool,
    rolling: bool,
    is_acting: bool,
    worlds: &[Mat4],
    joints: &[[f32; 16]],
    placed: Mat4,
    base: [f32; 3],
    heading: f32,
    height_m: f32,
    floor: &Floor<'_>,
) -> Option<(BodyRigFrame, bool)> {
    if (physical_active || (figure.pose == Pose::Standing && lie_share == 0.))
        && scene.dress(device, figure, name, height_m, is_acting)
    {
        let mut rig = character.cloth_rig(worlds, placed, base, heading, height_m);
        if rolling || physical_active {
            rig.follow_fall();
            rig.floor_y = floor.height(rig.hips[0], rig.hips[2]);
        }
        let fit = scene.needs_surface(
            figure.id,
            physical_active || is_acting || figure.moving.is_some(),
            figure.pose != Pose::Standing,
            &mut rig,
        );
        if fit {
            character.fit_cloth(&mut rig, joints, placed);
        }
        Some((rig, fit))
    } else {
        None
    }
}

/// Updates cached head/chest/hand body anchors and floating nameplate position for one figure.
pub(super) fn update_plates_and_anchors(
    character: &Character,
    figure: &ModelInput<'_>,
    worlds: &[Mat4],
    placed: Mat4,
    rolling: bool,
    plates: &mut BTreeMap<String, [f32; 3]>,
    anchors_map: &mut BTreeMap<String, BodyAnchors>,
) {
    if let Some(anchors) = body_anchors(&character.profile, worlds, &placed) {
        let crown = character.footing.crown * character.scale;
        let plate = if rolling {
            // Anchor above the whole silhouette while the head is
            // down. A head-following card would cover the roll.
            let top = character
                .footing
                .support
                .iter()
                .map(|p| placed.transform_point(p.position(worlds)).y)
                .fold(anchors.head[1] + crown, f32::max);
            label_over_head([figure.base[0], top, figure.base[2]], 0.)
        } else {
            label_over_head(anchors.head, crown)
        };
        if let Some(slot) = plates.get_mut(figure.id) {
            *slot = plate;
        } else {
            plates.insert(figure.id.to_owned(), plate);
        }
        if let Some(slot) = anchors_map.get_mut(figure.id) {
            *slot = anchors;
        } else {
            anchors_map.insert(figure.id.to_owned(), anchors);
        }
    }
}

pub(super) struct CommitResult {
    pub(super) shaded: ModelLook,
    pub(super) reach_centre: [f32; 3],
    pub(super) reach_radius: f32,
}

/// Commits per-frame foot/elbow/finger/fall state onto `state`, uploads the figure's skinned
/// joint matrices and uniform buffer, and snapshots carried loadout state before weapon placement.
#[allow(
    clippy::too_many_arguments,
    reason = "commits posed rig state onto Drawn and uploads GPU skinning"
)]
pub(super) fn commit_drawn_state(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    state: &mut Drawn,
    character: &Character,
    figure: &ModelInput<'_>,
    effective: &AnimProfile,
    footing: FootingResult,
    guard: crate::weapons::GuardMotion,
    elbows: ElbowGuard,
    physical_active: bool,
    zero_hp: bool,
    by_hold: bool,
    bow_ready: bool,
    bow_blend_and_draw: (f32, bool),
    punch: Option<Punch>,
    held: &[HeldPose],
    placements: Option<Vec<WeaponPlacement>>,
    body: Option<&BodyAnchors>,
    locals: &[Transform],
    joints: &[[f32; 16]],
    joint_bytes: &mut Vec<u8>,
    base: [f32; 3],
    placed: Mat4,
    ground: Vec3,
    height_m: f32,
    now_ms: f64,
) -> CommitResult {
    if !physical_active {
        state.stride = footing.stride;
        state.attack_feet = footing.attack_feet;
        state.foot_handoff = footing.foot_handoff;
        state.planted = footing.planted;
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
    state.hands = state.hands.next(figure.pose, zero_hp, physical_active);
    let empty = state.hands == dropped_gear::Hands::Empty;
    let mut closing = if empty {
        [None; 2]
    } else {
        finger_closing(held)
    };
    if punch.is_some() && !empty && !physical_active {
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
    state.falls.remember(locals, placed, ground, now_ms);
    let before = state
        .previous
        .as_ref()
        .map_or(placed, |(before, _)| *before);
    let mut shaded = figure.look;
    shaded.tint = state.shading.sample(figure.pose, shaded.tint, now_ms);
    let factor = character.base_colour_factor;
    let tint: [f32; 3] = std::array::from_fn(|channel| shaded.tint[channel] * factor[channel]);
    upload_figure_skin_state(
        queue,
        state,
        character,
        placed,
        before,
        joints,
        joint_bytes,
        tint,
        &shaded,
    );

    state.effect_ground = ground.to_array();
    let reach_centre = body
        .filter(|_| physical_active)
        .map_or([base[0], base[1] + height_m * 0.5, base[2]], |anchors| {
            anchors.chest
        });
    let reach_radius = height_m * REACH_HEIGHTS;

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
                    stance: LoadoutStance::initial_for(effective, loadout),
                    anim_state: AnimState::Idle,
                    active_attack_id: None,
                    thrown_released: false,
                    profile: effective,
                },
            ));
        }
    } else if !physical_active {
        state.carried = placements;
    }
    CommitResult {
        shaded,
        reach_centre,
        reach_radius,
    }
}

impl ModelStage {
    /// A figure's GPU state for a character of `joints` joints.
    pub(in crate::model_stage) fn new_drawn(
        &self,
        device: &wgpu::Device,
        character: &str,
        joints: usize,
    ) -> Drawn {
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

    pub(in crate::model_stage) fn weapon_instance<'a>(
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

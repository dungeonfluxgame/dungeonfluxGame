//! Weapon attachment placement, dropped-gear physics, bowstring/blade-swing/sling extraction,
//! and Character Creator showcase staging for [`super::ModelStage`].

use df_rig::{
    ArmSide, BowAimInput, Mat4, Quat, SocketFrame, StandardBone, Vec3, WeaponClass, WeaponSocket,
    solve_bow_aim,
};

use crate::animator::{BodyAnchors, figure_matrix, ground_lift};
use crate::dropped_gear;
use crate::models::AnimState;
use crate::vfx_stage::ModelLook;
use crate::weapon_hold::{
    HeldPose, HoldRequest, PosedRig, curve_nocks, finger_closing, held_bow_string,
};
use crate::weapons::{
    BladeSwingSample, BowstringDraw, SlingRoom, WeaponAnchors, WeaponSlotKind, WeaponUseMode,
    WielderBody, body_clear_frame, held_weapon_frame, is_blade_class, posed_crown_y, weapon_matrix,
};

use super::lighting::PipelineCheck;
use super::loader::clock_ms;
use super::materials::{pack_figure_uniform, upload_figure_skin_state};
use super::{Drawn, ModelInput, ModelStage, REACH_HEIGHTS, Slot, WeaponSlot};

pub(super) struct WeaponPlacementInput<'a> {
    pub(super) placed: Mat4,
    pub(super) figure_rot: Quat,
    pub(super) ground: Vec3,
    pub(super) base: [f32; 3],
    pub(super) forward: Vec3,
    pub(super) heading: f32,
    pub(super) height_m: f32,
    pub(super) aim: Option<Vec3>,
    pub(super) bow_blend_and_draw: (f32, bool),
    pub(super) bow_ready: bool,
    pub(super) action_seq: u64,
    pub(super) point_ready: bool,
    pub(super) thrust: f32,
    pub(super) is_acting: bool,
    pub(super) anim_state: AnimState,
    pub(super) clip_time_s: Option<f32>,
    pub(super) now_ms: f64,
    pub(super) physical_active: bool,
    pub(super) body: Option<BodyAnchors>,
    pub(super) look: &'a ModelLook,
    pub(super) wielder: Option<&'a WielderBody>,
    pub(super) held: &'a [HeldPose],
    pub(super) two_handed_hold: Option<SocketFrame>,
    pub(super) transfers: &'a [Option<crate::equipment::Transfer>; 2],
}

fn offset_for_cloak(
    frame: &mut SocketFrame,
    socket: WeaponSocket,
    class: WeaponClass,
    height_m: f32,
) {
    if matches!(
        socket,
        WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
    ) {
        let layer = if class == WeaponClass::Bow {
            0.043
        } else {
            0.037
        };
        frame.origin =
            frame.origin + crate::weapons::sling_normal(*frame, class) * (height_m * layer);
    }
}

impl ModelStage {
    /// Places every carried or dropped weapon for one posed figure, updating bowstrings, blade
    /// swings, slings, weapon anchors, cloth prop collisions, and GPU weapon uniforms.
    #[allow(
        clippy::too_many_arguments,
        reason = "places posed figure attachments onto GPU"
    )]
    pub(super) fn place_figure_weapons(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        character_key: &str,
        figure: &ModelInput<'_>,
        state: &mut Drawn,
        grid: &crate::wire::GridView,
        scene: &mut crate::battle_scene::BattleScene,
        review: &mut crate::review::Review,
        new_weapon_requests: &mut Vec<String>,
        cloth: &mut Option<(crate::cloth_mesh::BodyRigFrame, bool)>,
        reach_centre: [f32; 3],
        reach_radius: &mut f32,
        input: WeaponPlacementInput<'_>,
    ) {
        let Some(Slot::Ready(character)) = self.characters.get(character_key) else {
            return;
        };
        let floor = crate::battle_fall::Floor {
            grid,
            fallback: figure.base[1],
        };
        let WeaponPlacementInput {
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
            physical_active,
            body,
            look,
            wielder,
            held,
            two_handed_hold,
            transfers,
        } = input;
        if let (Some(placements), Some(manifest)) = (&state.carried, &self.weapon_manifest) {
            let sockets = character
                .profile
                .socket_frames(&self.worlds, &placed, figure_rot);
            let aim_dir = Vec3::new(figure.heading.sin(), 0.0, figure.heading.cos());
            // The crown as posed (a crouched stance stands lower than the figure's height).
            let room = SlingRoom {
                crown_y: body.as_ref().map_or(base[1] + height_m, |body| {
                    posed_crown_y(
                        Vec3::from_array(body.head),
                        Vec3::from_array(body.chest),
                        character.footing.crown * character.scale,
                    )
                }),
                floor_y: base[1],
                forward,
            };
            let terrain = &floor;
            let covered_back = !physical_active && cloth.is_some() && scene.covers_back(figure.id);
            for placement in placements {
                let Some(mut resolved) = manifest.resolve(&placement.weapon_id) else {
                    continue;
                };
                curve_nocks(&mut resolved);
                character
                    .hands
                    .fit_mesh(&mut resolved, height_m, placement.slot, placement.socket);
                let mesh_id = resolved.mesh_id.to_owned();
                if !self.wanted_weapons.contains(&mesh_id) {
                    new_weapon_requests.push(mesh_id.clone());
                }
                let total_scale = resolved.drawn_scale(height_m);
                if state.hands.released(placement.socket) {
                    let Some(WeaponSlot::Ready(mesh)) = self.weapons.get(&mesh_id) else {
                        continue;
                    };
                    let instance =
                        self.weapon_instance(device, &mut state.weapons, placement.slot, mesh_id);
                    let sign = if placement.socket == WeaponSocket::LeftHand {
                        1.
                    } else {
                        -1.
                    };
                    let side = Vec3::new(heading.cos(), 0., -heading.sin()) * sign;
                    let fallback = weapon_matrix(
                        df_rig::SocketFrame {
                            origin: ground,
                            rotation: df_rig::Quat::IDENTITY,
                        },
                        total_scale,
                        resolved.girth,
                        resolved.meta.class,
                    );
                    let (matrix, impact) = instance.release.drop_item(&dropped_gear::Release {
                        fallback,
                        shape: &mesh.shape,
                        material: dropped_gear::Material::for_item(
                            &placement.weapon_id,
                            resolved.meta.class,
                        ),
                        floor: &floor,
                        base: ground,
                        side,
                        now_ms,
                    });
                    if let Some(hit) = impact {
                        self.gear_impacts.push(hit);
                    }
                    instance.release.contacts(&floor, &mut self.contacts);
                    // Keep the original PBR material after separation. The
                    // corpse's tint, flash and condition effects stay on it.
                    let dropped_look = ModelLook {
                        tint: [1.; 3],
                        flash: 0.,
                        grey: 0.,
                        rim: [0.; 3],
                        shimmer: 0.,
                        body: [[0.; 4]; 5],
                        ..*look
                    };
                    let tint = std::array::from_fn(|i| mesh.base_colour_factor[i]);
                    let length = resolved.meta.length_m.max(0.1);
                    let bytes = pack_figure_uniform(
                        &matrix,
                        &instance.previous.unwrap_or(matrix),
                        tint,
                        &dropped_look,
                        1.,
                        [0., 0., 0., 1. / length],
                        &dropped_look.body,
                        mesh.pbr_factors,
                        mesh.emissive_factor,
                        0.,
                    );
                    queue.write_buffer(&instance.uniform, 0, &bytes);
                    instance.active_this_frame = true;
                    instance.previous = Some(matrix);
                    *reach_radius = (*reach_radius).max(
                        (matrix.translation() - Vec3::from_array(reach_centre)).length()
                            + total_scale * length,
                    );
                    if placement.mode == WeaponUseMode::Bow
                        && let (Some(top), Some(bottom)) = (
                            resolved.meta.bowstring_top_m,
                            resolved.meta.bowstring_bottom_m,
                        )
                    {
                        let at = |p| {
                            matrix.translation()
                                + matrix
                                    .rotation_quat()
                                    .rotate(Vec3::from_array(p) * total_scale)
                        };
                        let (top, bottom) = (at(top), at(bottom));
                        self.bowstrings.insert(
                            figure.id.to_owned(),
                            BowstringDraw {
                                seq: 0,
                                arrow_direction: forward.to_array(),
                                top: top.to_array(),
                                nock: ((top + bottom) * 0.5).to_array(),
                                bottom: bottom.to_array(),
                                is_drawing: false,
                            },
                        );
                    }
                    continue;
                }
                let Some(base_frame) = sockets[placement.socket.index()] else {
                    continue;
                };
                let hold = two_handed_hold.filter(|_| {
                    placement.mode == WeaponUseMode::TwoHanded && placement.is_primary_active
                });
                // Where a machine-driven figure's hold has this weapon.
                let grip = held.iter().find(|pose| pose.slot == placement.slot);
                let frame = match (placement.mode, hold) {
                    // Released arms are driven by the solver. Keep every attachment on
                    // its posed socket without bow aim or a standing two-hand constraint.
                    _ if physical_active => state
                        .weapons
                        .iter()
                        .find(|item| item.slot == placement.slot && item.mesh_id == mesh_id)
                        .and_then(|item| item.carry.as_ref())
                        .map_or(base_frame, |offset| {
                            offset.follow(base_frame, &resolved.meta, total_scale, &floor)
                        }),
                    _ if grip.is_some() => {
                        let frame = grip.map_or(base_frame, |grip| grip.frame);
                        if placement.mode == WeaponUseMode::Bow {
                            // Read the nock from the hand after the whole draw has turned.
                            let string_hand = if placement.socket == WeaponSocket::LeftHand {
                                WeaponSocket::RightHand
                            } else {
                                WeaponSocket::LeftHand
                            };
                            let string = held_bow_string(
                                frame,
                                &resolved.meta,
                                total_scale,
                                character
                                    .hands
                                    .string_point(
                                        if string_hand == WeaponSocket::RightHand {
                                            ArmSide::Right
                                        } else {
                                            ArmSide::Left
                                        },
                                        &character.profile,
                                        &self.worlds,
                                        &placed,
                                    )
                                    .or_else(|| {
                                        sockets[string_hand.index()].map(|hand| hand.origin)
                                    }),
                                bow_blend_and_draw.1 && bow_blend_and_draw.0 >= 0.42,
                            );
                            self.bowstrings.insert(
                                figure.id.to_owned(),
                                BowstringDraw {
                                    seq: action_seq,
                                    arrow_direction: string.arrow.to_array(),
                                    top: string.top.to_array(),
                                    nock: string.nock.to_array(),
                                    bottom: string.bottom.to_array(),
                                    is_drawing: string.drawn,
                                },
                            );
                        }
                        frame
                    }
                    (_, Some(hold)) => hold,
                    (WeaponUseMode::Bow, None) => {
                        let mut left =
                            sockets[WeaponSocket::LeftHand.index()].unwrap_or(base_frame);
                        let right = sockets[WeaponSocket::RightHand.index()].unwrap_or(left);
                        let (aim_blend, is_drawing) = bow_blend_and_draw;
                        // Source rig hand rolls vary. Stabilise the prop's up axis
                        // against the horizon as it rises onto the sight line.
                        if let Some(direction) = aim.and_then(|at| (at - left.origin).normalized())
                            && let Some(across) = Vec3::UP.cross(direction).normalized()
                        {
                            let upright = df_rig::Quat::from_basis(
                                across,
                                direction.cross(across),
                                direction,
                            );
                            left.rotation = left
                                .rotation
                                .slerp(upright, if bow_ready { 1. } else { aim_blend });
                        }
                        let top = Vec3::from_array(resolved.meta.bowstring_top_m.unwrap_or([
                            0.0,
                            resolved.meta.length_m * 0.48,
                            -0.15,
                        ]));
                        let bot = Vec3::from_array(resolved.meta.bowstring_bottom_m.unwrap_or([
                            0.0,
                            -resolved.meta.length_m * 0.48,
                            -0.15,
                        ]));
                        let rest = Vec3::from_array(resolved.meta.tip_offset_m);
                        let solved = solve_bow_aim(&BowAimInput {
                            left_hand: left,
                            right_hand: right,
                            aim_target_world: figure.aim_target.map(Vec3::from_array),
                            fallback_aim_direction: aim_dir,
                            aim_blend,
                            is_drawing,
                            bowstring_top_local: top,
                            bowstring_bottom_local: bot,
                            arrow_rest_local: rest,
                            weapon_scale: total_scale,
                        });
                        // Hand IK can leave a small lateral offset at the rest. Bring the
                        // shaft and drawn string onto one ray through the rest and
                        // the live chest, keeping the animated draw length.
                        let mut nock = solved.string_nock_world;
                        let mut shaft = solved.arrow_direction;
                        if is_drawing
                            && let Some(to) =
                                aim.and_then(|at| (at - solved.arrow_rest_world).normalized())
                        {
                            let length = (solved.arrow_rest_world - nock).length();
                            shaft = shaft.lerp(to, aim_blend).normalized().unwrap_or(to);
                            nock = solved.arrow_rest_world - shaft * length;
                        }
                        self.bowstrings.insert(
                            figure.id.to_owned(),
                            BowstringDraw {
                                seq: action_seq,
                                arrow_direction: shaft.to_array(),
                                top: solved.string_top_world.to_array(),
                                nock: nock.to_array(),
                                bottom: solved.string_bottom_world.to_array(),
                                is_drawing,
                            },
                        );
                        solved.bow_frame
                    }
                    (mode, None) => {
                        let Some(frame) = held_weapon_frame(
                            mode,
                            placement.socket,
                            &sockets,
                            &resolved.meta,
                            total_scale,
                            &room,
                        ) else {
                            continue;
                        };
                        frame
                    }
                };
                let mut frame = frame;
                if figure.peaceful
                    && figure.id == "hero_archer"
                    && placement.mode == WeaponUseMode::Stowed
                    && resolved.meta.class == df_rig::WeaponClass::Bow
                {
                    let side = Vec3::new(heading.cos(), 0., -heading.sin());
                    frame.origin = frame.origin + side * (0.145 * height_m);
                }
                if !physical_active
                    && grip.is_none()
                    && placement.is_primary_active
                    && !point_ready
                    && placement.mode == WeaponUseMode::OneHanded
                    && thrust > 0.
                    && let Some(to) = aim.and_then(|at| (at - frame.origin).normalized())
                {
                    let arc = df_rig::Quat::from_to(frame.rotation.rotate(Vec3::UP), to);
                    frame.rotation = frame.rotation.slerp(arc * frame.rotation, thrust);
                }
                if !physical_active
                    && grip.is_none()
                    && placement.is_primary_active
                    && point_ready
                    && let Some(to) = aim.and_then(|at| (at - frame.origin).normalized())
                {
                    let ready = (aim_dir * 0.42 + Vec3::UP).normalized().unwrap_or(Vec3::UP);
                    let line = ready.lerp(to, thrust).normalized().unwrap_or(to);
                    let delta = df_rig::Quat::from_to(frame.rotation.rotate(Vec3::UP), line);
                    frame.rotation = delta * frame.rotation;
                }
                // A weapon never passes through its wielder's head, torso or pelvis: in
                // hand it swings about its grip just clear of them, on the back it sits out
                // (a two-handed hold is drawn so already).
                let frame = match wielder {
                    Some(wielder) if hold.is_none() && grip.is_none() => body_clear_frame(
                        frame,
                        placement.mode,
                        placement.socket,
                        &resolved.meta,
                        total_scale,
                        resolved.girth,
                        wielder,
                    ),
                    _ => frame,
                };
                let mut frame = frame;
                if covered_back {
                    // The rigid back clearance covers the body. Space the sling
                    // outside the cloak as well, along the local back normal.
                    offset_for_cloak(&mut frame, placement.socket, resolved.meta.class, height_m);
                }
                if !physical_active
                    && let Some(transfer) = crate::equipment::transfer_for(transfers, placement)
                    && let Some(mut stored) = held_weapon_frame(
                        transfer.mode,
                        transfer.socket,
                        &sockets,
                        &resolved.meta,
                        total_scale,
                        &room,
                    )
                {
                    if covered_back {
                        offset_for_cloak(
                            &mut stored,
                            transfer.socket,
                            resolved.meta.class,
                            height_m,
                        );
                    }
                    frame = transfer.frame(stored, frame);
                }
                let pole = matches!(
                    resolved.meta.class,
                    df_rig::WeaponClass::Polearm | df_rig::WeaponClass::Thrown
                ) && matches!(
                    placement.socket,
                    WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
                );
                if (pole
                    || (placement.socket == WeaponSocket::BackCenter
                        && resolved.meta.class == df_rig::WeaponClass::Bow))
                    && !physical_active
                    && look.fade > 0.95
                    && let Some(anchors) = &body
                {
                    let chest = Vec3::from_array(anchors.chest);
                    let axis = frame.rotation.rotate(Vec3::UP);
                    let mut shoulder = Vec3::from_array(anchors.left_shoulder);
                    // Attach the leather loops to the middle of the shaft,
                    // even when the grip is close to one end.
                    let (middle, spread) = if pole {
                        if (shoulder - chest).dot(axis) < 0.
                            && let Some(joint) = character.profile.node(StandardBone::RightUpperArm)
                            && let Some(matrix) = self.worlds.get(joint)
                        {
                            shoulder = placed.transform_point(matrix.translation());
                        }
                        (
                            resolved.meta.tip_offset_m[1] - resolved.meta.length_m * 0.5,
                            0.13,
                        )
                    } else {
                        (0., 0.063)
                    };
                    let scale = height_m / 1.75;
                    let strap =
                        shoulder.lerp(chest, 0.33) + (Vec3::UP * 0.052 - forward * 0.06) * scale;
                    let lower = chest + (chest - shoulder) * 0.78
                        - (Vec3::UP * 0.18 + forward * 0.09) * scale;
                    for (anchor, side) in [(strap, 1.), (lower, -1.)] {
                        let loop_at =
                            frame.origin + axis * ((middle + spread * side) * total_scale);
                        crate::projectiles::add_sling(
                            &mut self.slings,
                            anchor.to_array(),
                            loop_at.to_array(),
                            scale,
                        );
                    }
                }
                if physical_active
                    && matches!(
                        placement.socket,
                        WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
                    )
                    && let Some(anchors) = &body
                    && let Some(WeaponSlot::Ready(mesh)) = self.weapons.get(&mesh_id)
                {
                    let chest = Vec3::from_array(anchors.chest);
                    let left = Vec3::from_array(anchors.left_shoulder);
                    let side = if placement.mode == WeaponUseMode::StowedCrossedBack {
                        chest + (chest - left)
                    } else {
                        left
                    };
                    frame = mesh.shape.rest_sling(
                        frame,
                        resolved.meta.class,
                        total_scale,
                        resolved.girth,
                        [chest, side, Vec3::from_array(anchors.head)],
                        terrain,
                    );
                }
                let girth = resolved.girth;
                let m_now = weapon_matrix(frame, total_scale, girth, resolved.meta.class);
                // Project the string attachments through the final rendered transform,
                // including the clearance adjustment and nonuniform mesh scale.
                if placement.mode == WeaponUseMode::Bow
                    && let Some(string) = self.bowstrings.get_mut(figure.id)
                    && let (Some(top), Some(bottom)) = (
                        resolved.meta.bowstring_top_m,
                        resolved.meta.bowstring_bottom_m,
                    )
                {
                    // The local nocks already include the mesh thickness.
                    let uniform = frame.matrix(total_scale);
                    let top = uniform.transform_point(Vec3::from_array(top));
                    let bottom = uniform.transform_point(Vec3::from_array(bottom));
                    string.top = top.to_array();
                    string.bottom = bottom.to_array();
                    if !string.is_drawing {
                        string.nock = ((top + bottom) * 0.5).to_array();
                    }
                }
                let tip_world = m_now.transform_point(Vec3::from_array(resolved.meta.tip_offset_m));
                let tip_dist = (tip_world - Vec3::from_array(reach_centre)).length();
                *reach_radius = (*reach_radius).max(tip_dist + 0.15);

                let blade_base_local = resolved.meta.blade_base_m.unwrap_or([0.0, 0.12, 0.0]);
                let blade_base_world = m_now.transform_point(Vec3::from_array(blade_base_local));
                let is_blade = is_blade_class(resolved.meta.class);
                let in_attack_swing = is_acting
                    && !physical_active
                    && matches!(
                        anim_state,
                        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
                    );
                if in_attack_swing
                    && is_blade
                    && matches!(
                        placement.mode,
                        WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded
                    )
                {
                    self.blade_swings.insert(
                        (figure.id.to_owned(), placement.slot),
                        BladeSwingSample {
                            slot: placement.slot,
                            blade_base_world_pos: blade_base_world.to_array(),
                            tip_world_pos: tip_world.to_array(),
                            at_ms: now_ms,
                        },
                    );
                }

                if placement.is_primary_active {
                    let tip_world = match self.weapons.get(&mesh_id) {
                        Some(WeaponSlot::Ready(mesh))
                            if placement.mode == WeaponUseMode::TwoHanded
                                && crate::weapons::grip_class(resolved.meta.class, true)
                                    == df_rig::WeaponClass::TwoHandedHafted =>
                        {
                            mesh.haft_edge
                                .map(|p| m_now.transform_point(Vec3::from_array(p)))
                                .unwrap_or(tip_world)
                        }
                        _ => tip_world,
                    };
                    if review.enabled
                        && figure.attack_hit.is_some()
                        && let Some((seq, _)) = figure.contact
                    {
                        let p = frame.origin;
                        review.note(
                            seq,
                            "held_prop",
                            format!(
                                "actor:{}/stage:{now_ms:.1}/item:{}/mode:{:?}/loaded:{}/\
                                 grip:{:.3}_{:.3}_{:.3}/tip:{:.3}_{:.3}_{:.3}",
                                figure.id,
                                placement.weapon_id,
                                placement.mode,
                                matches!(self.weapons.get(&mesh_id), Some(WeaponSlot::Ready(_))),
                                p.x,
                                p.y,
                                p.z,
                                tip_world.x,
                                tip_world.y,
                                tip_world.z
                            ),
                        );
                    }
                    self.weapon_anchors.insert(
                        figure.id.to_owned(),
                        WeaponAnchors {
                            grip_world_pos: frame.origin.to_array(),
                            blade_base_world_pos: blade_base_world.to_array(),
                            tip_world_pos: tip_world.to_array(),
                        },
                    );
                    if in_attack_swing
                        && !is_blade
                        && let Some(anchors) = self.weapon_anchors.get(figure.id)
                    {
                        scene.swing(
                            figure.id,
                            clip_time_s.unwrap_or((now_ms * 0.001) as f32),
                            *anchors,
                        );
                    }
                }

                let Some(WeaponSlot::Ready(weapon_gpu)) = self.weapons.get(&mesh_id) else {
                    continue;
                };
                let instance =
                    self.weapon_instance(device, &mut state.weapons, placement.slot, mesh_id);
                let m_prev = instance.previous.unwrap_or(m_now);
                if placement.is_primary_active
                    && let Some((rig, _)) = cloth
                {
                    rig.fit_prop(&weapon_gpu.prop_profile, m_now, m_prev);
                }
                let w_factor = weapon_gpu.base_colour_factor;
                let w_tint: [f32; 3] =
                    std::array::from_fn(|channel| look.tint[channel] * w_factor[channel]);
                let blade_span = resolved.meta.length_m.max(0.1);
                // A thin dark shaft otherwise disappears against shadowed stone
                // at the peak of a fast swing. Maintain a warm reflected-light floor.
                let mut emissive = weapon_gpu.emissive_factor;
                if point_ready && placement.is_primary_active {
                    for (value, floor) in emissive.iter_mut().zip([0.17, 0.095, 0.041]) {
                        *value = value.max(floor);
                    }
                }
                let blade_light = if placement.is_primary_active
                    && resolved.meta.class == df_rig::WeaponClass::Dagger
                {
                    thrust
                } else if placement.is_primary_active
                    && placement.mode == WeaponUseMode::TwoHanded
                    && crate::weapons::grip_class(resolved.meta.class, true)
                        == df_rig::WeaponClass::TwoHandedHafted
                {
                    // This class has a broad metal head and a wooden handle.
                    // Preserve a continuous sky reflection through the lift.
                    2.
                } else if pole {
                    -1.
                } else {
                    0.
                };
                let weapon_uniform = pack_figure_uniform(
                    &m_now,
                    &m_prev,
                    w_tint,
                    look,
                    1.0,
                    [0.0, 0.0, 0.0, 1.0 / blade_span],
                    &[[0.0; 4]; 5],
                    weapon_gpu.pbr_factors,
                    emissive,
                    blade_light,
                );
                if !physical_active {
                    instance.carry = Some(crate::battle_fall::Carry::from_world(base_frame, frame));
                }
                queue.write_buffer(&instance.uniform, 0, &weapon_uniform);
                instance.release.hold(m_now, now_ms);
                instance.previous = Some(m_now);
                instance.active_this_frame = true;
            }
        }
    }

    /// Bake just a few poses per frame so the first run does not block the UI.
    /// The benchmark starts its warmup only once every phase is ready.
    pub fn prepare_walk(&mut self) -> bool {
        let Some(clip) = self.shared.as_ref().and_then(|s| s.clips.get("walk")) else {
            return false;
        };
        let Some(Slot::Ready(character)) = self.characters.get("maren") else {
            return false;
        };
        let duration = clip.duration_s().max(1e-3);
        let steps = walk_steps(duration);
        if self.walk_forms.is_empty() {
            self.walk_forms.reserve_exact(steps);
        }
        for index in self.walk_forms.len()..steps.min(self.walk_forms.len() + 4) {
            let pose = clip.sample(duration * (index as f32 / steps as f32), true);
            let rig = &character.model.rig;
            character.profile.pose_locals(rig, &pose, &mut self.locals);
            rig.world_matrices(&self.locals, &mut self.worlds);
            let lift = ground_lift(&character.profile, &self.worlds, &character.footing, false);
            let base = [0., lift * character.scale, 0.];
            let placed = figure_matrix(base, 0., character.scale, &character.footing, 0.);
            let mut contact = character.cloth_rig(
                &self.worlds,
                placed,
                base,
                0.,
                character.footing.height * character.scale,
            );
            character
                .model
                .skin
                .joint_matrices(&self.worlds, &mut self.joints);
            character.fit_cloth(&mut contact, &self.joints, placed);
            self.walk_forms.push(contact);
        }
        self.walk_forms.len() == steps
    }

    pub fn release_walk(&mut self) {
        self.walk_forms = Vec::new();
    }

    pub fn reset_crowd(&mut self) {
        self.drawn.clear();
        self.showcase_fit = None;
    }

    /// Poses a single showcase character (used by the Character Creator) with an arbitrary clip
    /// name and optional primary weapon mesh id, returning its live world-space
    /// [`crate::cloth_mesh::BodyRigFrame`] for cloth garment attachment and body collision.
    #[allow(clippy::too_many_arguments, reason = "shares character preview pass")]
    pub fn update_showcase(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        character_id: &str,
        clip_id: &str,
        clip_time_s: f32,
        base: [f32; 3],
        heading: f32,
        weapon_id: Option<&str>,
        fit_cloth: bool,
        slot: &str,
        reuse_walk: bool,
        capture_prop: Option<&mut dyn FnMut(f32, WeaponAnchors)>,
    ) -> Option<crate::cloth_mesh::BodyRigFrame> {
        if self.shared.is_none() || self.pipeline_check != PipelineCheck::Valid {
            return None;
        }
        let shared = self.shared.as_ref()?;
        let Slot::Ready(character) = self.characters.get(character_id)? else {
            return None;
        };
        let mut sample = None;
        let mut sampled_phase = None;
        let mut pose = if let Some(clip) = shared.clips.get(clip_id) {
            let duration = clip.duration_s().max(1e-3);
            let mut time = clip_time_s.rem_euclid(duration);
            if reuse_walk && character_id == "maren" && clip_id == "walk" && heading == 0.0 {
                let steps = walk_steps(duration);
                let index = ((time / duration * steps as f32).round() as usize) % steps;
                time = duration * (index as f32 / steps as f32);
                sample = Some(index);
            }
            sampled_phase = Some(time);
            clip.sample(time, true)
        } else {
            character.profile.bind_pose().clone()
        };
        let height_m = character.footing.height * character.scale;

        // Use exactly the same measured grip before skinning as in a
        // battle. Keep history on the showcase slot only for this body.
        let preview = weapon_id.filter(|id| !id.is_empty()).and_then(|id| {
            let mut item = self.weapon_manifest.as_ref()?.resolve(id)?;
            curve_nocks(&mut item);
            let (socket, mode) = item.preview_grip();
            Some((id, item, socket, mode))
        });
        let mut carry = (0., 0.);
        if let Some((_, item, _, WeaponUseMode::TwoHanded)) = &preview {
            carry =
                crate::weapon_hold::preview_carry(&mut pose, item.meta.class, clip_id, clip_time_s);
        }
        self.ik_backend.solver().enforce_limits(&mut pose);
        let rig = &character.model.rig;
        character.profile.pose_locals(rig, &pose, &mut self.locals);
        rig.world_matrices(&self.locals, &mut self.worlds);
        let lift = ground_lift(&character.profile, &self.worlds, &character.footing, false);
        let mut grounded = base;
        grounded[1] += lift * character.scale;
        let placed = figure_matrix(grounded, heading, character.scale, &character.footing, 0.0);
        let figure_rot = placed.rotation_quat();

        if self
            .drawn
            .get(slot)
            .is_none_or(|state| state.character != character_id)
            || preview.is_none()
        {
            self.holds.remove(slot);
        }
        let mut grips = Vec::new();
        if let Some((id, item, socket, mode)) = &preview {
            let request = HoldRequest {
                slot: WeaponSlotKind::MainHand,
                weapon_id: id,
                meta: &item.meta,
                scale: item.drawn_scale(height_m),
                socket: *socket,
                both_hands: *mode == WeaponUseMode::TwoHanded,
            };
            let mut posed = PosedRig {
                rig,
                profile: &character.profile,
                locals: &mut self.locals,
                worlds: &mut self.worlds,
                placed: &placed,
            };
            let holds = self.holds.entry(slot.to_owned()).or_default();
            holds.carry = carry;
            grips = holds.preview_pose(&character.hands, request, height_m, &mut posed, clock_ms());
        }

        character
            .model
            .skin
            .joint_matrices(&self.worlds, &mut self.joints);

        let (key, mut state) = match self.drawn.remove_entry(slot) {
            Some((key, state)) if state.character == character_id => (key, state),
            _ => (
                slot.to_owned(),
                self.new_drawn(device, character_id, self.joints.len()),
            ),
        };
        state.fit_fingers(device, character, finger_closing(&grips));
        let (before, joints_before) = match &state.previous {
            Some((before, joints_before)) => (*before, joints_before.as_slice()),
            None => (placed, self.joints.as_slice()),
        };
        let same_pose = state.previous.is_some()
            && before.0 == placed.0
            && joints_before == self.joints.as_slice();
        let look = ModelLook {
            tint: [1.0, 1.0, 1.0],
            rim: [0.0, 0.0, 0.0],
            flash: 0.0,
            flash_colour: [1.0, 1.0, 1.0],
            grey: 0.0,
            fade: 1.0,
            shimmer: 0.0,
            body: [[0.0; 4]; 5],
        };
        let factor = character.base_colour_factor;
        let tint = [factor[0], factor[1], factor[2]];
        upload_figure_skin_state(
            queue,
            &mut state,
            character,
            placed,
            before,
            &self.joints,
            &mut self.joint_bytes,
            tint,
            &look,
        );

        let mut held_prop = None;
        for instance in &mut state.weapons {
            // Never sweep across frames where the prop was absent or loading.
            if !instance.active_this_frame {
                instance.previous = None;
            }
            instance.active_this_frame = false;
        }
        let mut new_weapon_request = None;
        if let Some((_, resolved, socket, mode)) = preview {
            let mesh_id = resolved.mesh_id.to_owned();
            if !self.wanted_weapons.contains(&mesh_id) {
                new_weapon_request = Some(mesh_id.clone());
            }
            let sockets = character
                .profile
                .socket_frames(&self.worlds, &placed, figure_rot);
            let total_scale = resolved.drawn_scale(height_m);
            let room = SlingRoom {
                crown_y: grounded[1] + height_m,
                floor_y: grounded[1],
                forward: Vec3::new(heading.sin(), 0.0, heading.cos()),
            };
            // Preserve the authored aiming direction in the paired demo
            // while keeping its pivot at the fitted centre of the palm.
            let held =
                if clip_id == "archery_shot" && resolved.meta.class == df_rig::WeaponClass::Bow {
                    let phase = sampled_phase.unwrap_or_default();
                    sockets[WeaponSocket::LeftHand.index()].map(|mut left| {
                        if let Some(grip) = grips.first() {
                            left.origin = grip.frame.origin;
                        }
                        let solved = solve_bow_aim(&BowAimInput {
                            left_hand: left,
                            right_hand: sockets[WeaponSocket::RightHand.index()].unwrap_or(left),
                            aim_target_world: None,
                            fallback_aim_direction: Vec3::new(1.0, 0.0, 0.0),
                            aim_blend: (1.0 - (phase - 1.4).abs() * 1.9).clamp(0.0, 1.0),
                            is_drawing: (0.15..1.4).contains(&phase),
                            bowstring_top_local: Vec3::from_array(
                                resolved.meta.bowstring_top_m.unwrap_or([
                                    0.0,
                                    resolved.meta.length_m * 0.48,
                                    -0.15,
                                ]),
                            ),
                            bowstring_bottom_local: Vec3::from_array(
                                resolved.meta.bowstring_bottom_m.unwrap_or([
                                    0.0,
                                    -resolved.meta.length_m * 0.48,
                                    -0.15,
                                ]),
                            ),
                            arrow_rest_local: Vec3::from_array(resolved.meta.tip_offset_m),
                            weapon_scale: total_scale,
                        });
                        solved.bow_frame
                    })
                } else if let Some(grip) = grips.first() {
                    Some(grip.frame)
                } else {
                    held_weapon_frame(mode, socket, &sockets, &resolved.meta, total_scale, &room)
                };
            if let Some(frame) = held
                && let Some(WeaponSlot::Ready(weapon_gpu)) = self.weapons.get(&mesh_id)
            {
                // The primary palm may be on the narrower rear section.
                // Render exactly the diameter used for finger closure.
                let girth = grips
                    .first()
                    .and_then(|p| p.girth)
                    .map_or(resolved.girth, |g| [g; 2]);
                let m_now = weapon_matrix(frame, total_scale, girth, resolved.meta.class);
                let inst = self.weapon_instance(
                    device,
                    &mut state.weapons,
                    WeaponSlotKind::MainHand,
                    mesh_id,
                );
                let m_prev = inst.previous.unwrap_or(m_now);
                held_prop = Some((&weapon_gpu.prop_profile, m_now, m_prev));
                // Supply the rendered endpoints only when the solo preview
                // requests them. An absent or loading mesh emits no sample.
                if let (Some(capture), Some(phase)) = (capture_prop, sampled_phase) {
                    let world = |point| m_now.transform_point(Vec3::from_array(point)).to_array();
                    capture(
                        phase,
                        WeaponAnchors {
                            grip_world_pos: frame.origin.to_array(),
                            blade_base_world_pos: world(
                                resolved.meta.blade_base_m.unwrap_or([0.0, 0.12, 0.0]),
                            ),
                            tip_world_pos: world(resolved.meta.tip_offset_m),
                        },
                    );
                }
                let w_factor = weapon_gpu.base_colour_factor;
                let w_tint = [w_factor[0], w_factor[1], w_factor[2]];
                let blade_span = resolved.meta.length_m.max(0.1);
                let w_uniform = pack_figure_uniform(
                    &m_now,
                    &m_prev,
                    w_tint,
                    &look,
                    1.0,
                    [0.0, 0.0, 0.0, 1.0 / blade_span],
                    &[[0.0; 4]; 5],
                    weapon_gpu.pbr_factors,
                    weapon_gpu.emissive_factor,
                    0.,
                );
                queue.write_buffer(&inst.uniform, 0, &w_uniform);
                inst.previous = Some(m_now);
                inst.active_this_frame = true;
            }
        }

        let mut cloth_rig = character.cloth_rig(&self.worlds, placed, grounded, heading, height_m);
        if !fit_cloth {
            self.showcase_fit = None;
        } else if let Some(form) = sample.and_then(|i| self.walk_forms.get(i)) {
            // Only unreleased local distances are shared. Anchors, prop motion,
            // released contacts and the simulation history belong to this actor.
            cloth_rig.reuse_surface(form);
        } else if slot == "showcase"
            && same_pose
            && let Some(saved) = &self.showcase_fit
        {
            cloth_rig = **saved;
        } else {
            character.fit_cloth(&mut cloth_rig, &self.joints, placed);
            if slot == "showcase" {
                if let Some(saved) = &mut self.showcase_fit {
                    **saved = cloth_rig;
                } else {
                    self.showcase_fit = Some(Box::new(cloth_rig));
                }
            }
        }
        if let Some((profile, now, before)) = held_prop {
            cloth_rig.fit_prop(profile, now, before);
        }
        state.reach = (
            [grounded[0], grounded[1] + height_m * 0.5, grounded[2]],
            height_m * REACH_HEIGHTS,
        );
        self.drawn.insert(key, state);
        if let Some(mesh_id) = new_weapon_request {
            self.wanted_weapons.insert(mesh_id);
            self.request_weapons();
        }
        Some(cloth_rig)
    }
}

fn walk_steps(duration: f32) -> usize {
    (duration * 240.0).ceil().clamp(1., 512.) as usize
}

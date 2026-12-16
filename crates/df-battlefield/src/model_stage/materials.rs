//! GPU vertex/index/PBR-texture upload, browser image decoding, weapon mesh silhouette tuning,
//! figure uniform packing, and cloth/finger skin helpers for [`super::ModelStage`].

use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Blob, BlobPropertyBag, ColorSpaceConversion, ImageBitmap, ImageBitmapOptions, OffscreenCanvas,
    OffscreenCanvasRenderingContext2d, PremultiplyAlpha,
};
use wgpu::util::DeviceExt;

use df_rig::{Mat4, Picture, PictureKind, RigidMesh, StandardBone, Vec3};

use crate::animator::hip_height_m;
use crate::dropped_gear;
use crate::vfx_stage::{ModelLook, mip_levels, sprite_array, write_layer};
use crate::weapon_hold::{FigureHands, HandClosing, bow_curve, closed_skin};

use super::loader::{Decoded, DecodedWeapon};
use super::{
    Character, ClosedSkinGpu, Drawn, FIGURE_BYTES, FLAT_NORMAL, MOST_TEXTURE_PX, ModelStage,
    PLAIN_ROUGHNESS, WeaponMeshGpu,
};

fn create_vertex_buffer(device: &wgpu::Device, label: &str, bytes: &[u8]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytes,
        usage: wgpu::BufferUsages::VERTEX,
    })
}

fn floats_to_bytes(rows: &[f32]) -> Vec<u8> {
    rows.iter().flat_map(|value| value.to_le_bytes()).collect()
}

fn create_float_vertex_buffer(device: &wgpu::Device, label: &str, rows: &[f32]) -> wgpu::Buffer {
    create_vertex_buffer(device, label, &floats_to_bytes(rows))
}

fn create_index_buffer(device: &wgpu::Device, label: &str, indices: &[u32]) -> wgpu::Buffer {
    let bytes: Vec<u8> = indices
        .iter()
        .flat_map(|index| index.to_le_bytes())
        .collect();
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &bytes,
        usage: wgpu::BufferUsages::INDEX,
    })
}

/// Uploads optional base colour (sRGB) and linear normal/roughness PBR maps and binds them to
/// `picture_layout` with `sampler`.
fn upload_pbr_pictures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    label: &str,
    picture: Option<&(Vec<u8>, [u32; 2])>,
    material: Option<&(Vec<u8>, Vec<u8>, [u32; 2])>,
) -> wgpu::BindGroup {
    // A model without a base colour picture is drawn in its base colour factor alone.
    let (rgba, size) = match picture {
        Some((rgba, size)) => (rgba.as_slice(), *size),
        None => (&[255_u8; 4][..], [1, 1]),
    };
    let texture = sprite_array(device, size, 1);
    write_layer(queue, &texture, size, 0, rgba);
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    // The normal map and roughness are data, not colour: kept linear.
    let (normal, roughness, material_size) = match material {
        Some((normal, roughness, size)) => (normal.as_slice(), roughness.as_slice(), *size),
        None => (&FLAT_NORMAL[..], &PLAIN_ROUGHNESS[..], [1, 1]),
    };
    let material_tex = linear_array(device, material_size, 2);
    write_layer(queue, &material_tex, material_size, 0, normal);
    write_layer(queue, &material_tex, material_size, 1, roughness);
    let material_view = material_tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&material_view),
            },
        ],
    })
}

fn normalize_normal_tangent(n: &mut [f32; 3], t: &mut [f32; 4]) {
    if let Some(unit) = Vec3::from_array(*n).normalized() {
        *n = unit.to_array();
    }
    if let Some(unit) = Vec3::new(t[0], t[1], t[2]).normalized() {
        [t[0], t[1], t[2]] = unit.to_array();
    }
}

/// Girth trims mesh thickness but also flattens the authored bow curve. Restore the silhouette
/// on both GPU LODs, including their tangent frames, before deriving any prop contacts.
pub(super) fn bend_bow_mesh(mesh: &mut RigidMesh, length_m: f32, girth: [f32; 2]) {
    let bend = bow_curve(length_m, girth);
    for ((p, n), t) in mesh
        .positions
        .iter_mut()
        .zip(&mut mesh.normals)
        .zip(&mut mesh.tangents)
    {
        let slope = 2. * bend * p[1];
        p[2] -= bend * p[1] * p[1];
        n[1] += slope * n[2];
        t[2] -= slope * t[1];
        normalize_normal_tangent(n, t);
    }
}

/// Fitting the scimitar handle to a small hand otherwise makes the broad face nearly disappear in
/// profile. Open up the middle of the silhouette without moving the ends.
pub(super) fn widen_scimitar_mesh(mesh: &mut RigidMesh) {
    for ((p, n), t) in mesh
        .positions
        .iter_mut()
        .zip(&mut mesh.normals)
        .zip(&mut mesh.tangents)
    {
        let u = ((p[1] - 0.1075) / 0.558).clamp(0., 1.);
        let s = 4. * u * (1. - u);
        let width = 1. + 0.86 * s * s;
        let slope = 8. * s * (1. - 2. * u) * (0.86 * p[2] + 0.032) / 0.558;
        p[2] = p[2] * width + 0.032 * s * s;
        n[2] /= width;
        n[1] -= slope * n[2];
        t[2] = width * t[2] + slope * t[1];
        normalize_normal_tangent(n, t);
    }
}

/// Writes a figure's uniform buffer and current+previous joint matrices to the GPU and records
/// them as the next frame's previous state.
#[allow(
    clippy::too_many_arguments,
    reason = "uploads figure uniform and joint skin state"
)]
pub(super) fn upload_figure_skin_state(
    queue: &wgpu::Queue,
    state: &mut Drawn,
    character: &Character,
    placed: Mat4,
    before: Mat4,
    joints: &[[f32; 16]],
    joint_bytes: &mut Vec<u8>,
    tint: [f32; 3],
    look: &ModelLook,
) {
    let joints_before = state
        .previous
        .as_ref()
        .map_or(joints, |(_, prev_joints)| prev_joints.as_slice());
    let footing = &character.footing;
    let uniform_bytes = pack_figure_uniform(
        &placed,
        &before,
        tint,
        look,
        joints.len() as f32,
        [
            footing.feet[0],
            footing.feet[1],
            footing.feet[2],
            1.0 / footing.height.max(1e-3),
        ],
        &look.body,
        character.pbr_factors,
        character.emissive_factor,
        0.,
    );
    queue.write_buffer(&state.uniform, 0, &uniform_bytes);
    joint_bytes.clear();
    joint_bytes.extend(
        joints
            .iter()
            .chain(joints_before)
            .flatten()
            .flat_map(|value| value.to_le_bytes()),
    );
    queue.write_buffer(&state.joints, 0, joint_bytes);
    match &mut state.previous {
        Some((prev_placed, prev_joints)) => {
            *prev_placed = placed;
            prev_joints.clear();
            prev_joints.extend_from_slice(joints);
        }
        None => state.previous = Some((placed, joints.to_vec())),
    }
}

impl ModelStage {
    /// Puts `decoded` on the GPU, scaled to stand `height_m` tall.
    pub(super) fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        decoded: Decoded,
        height_m: f32,
    ) -> Character {
        let mesh = &decoded.model.mesh;
        let joints_bytes: Vec<u8> = mesh
            .joints
            .as_flattened()
            .iter()
            .flat_map(|joint| joint.to_le_bytes())
            .collect();
        let vertices = [
            create_float_vertex_buffer(
                device,
                "battlefield model positions",
                mesh.positions.as_flattened(),
            ),
            create_float_vertex_buffer(
                device,
                "battlefield model normals",
                mesh.normals.as_flattened(),
            ),
            create_float_vertex_buffer(
                device,
                "battlefield model tangents",
                mesh.tangents.as_flattened(),
            ),
            create_float_vertex_buffer(device, "battlefield model uvs", mesh.uvs.as_flattened()),
            create_vertex_buffer(device, "battlefield model joints", &joints_bytes),
            create_float_vertex_buffer(
                device,
                "battlefield model weights",
                mesh.weights.as_flattened(),
            ),
        ];
        let indices = create_index_buffer(device, "battlefield model indices", &mesh.indices);
        let pictures = upload_pbr_pictures(
            device,
            queue,
            &self.picture_layout,
            &self.sampler,
            "battlefield model pictures",
            decoded.picture.as_ref(),
            decoded.material.as_ref(),
        );
        let scale = height_m / decoded.footing.height.max(1e-3);
        Character {
            hip_height_m: hip_height_m(&decoded.profile, &decoded.footing, height_m),
            hands: FigureHands::measure(
                &decoded.model,
                &decoded.profile,
                &decoded.convention,
                scale,
            ),
            base_colour_factor: mesh.base_colour_factor,
            pbr_factors: [
                mesh.metallic_factor,
                mesh.roughness_factor,
                mesh.normal_scale,
                mesh.occlusion_strength,
            ],
            emissive_factor: mesh.emissive_factor,
            index_count: mesh.indices.len() as u32,
            model: decoded.model,
            profile: decoded.profile,
            footing: decoded.footing,
            scale,
            vertices,
            indices,
            pictures,
        }
    }

    /// Uploads a decoded rigid weapon `.glb` onto the GPU using `model.wgsl`'s 6-stream layout
    /// with constant identity skinning (`joints = [0, 0, 0, 0]`, `weights = [1, 0, 0, 0]`).
    pub(super) fn upload_weapon(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        decoded: DecodedWeapon,
        haft_edge: Option<[f32; 3]>,
    ) -> WeaponMeshGpu {
        let mesh = &decoded.mesh;
        let count = mesh.positions.len();
        let joints_bytes = vec![0_u8; count * 8];
        let mut weights_bytes = Vec::with_capacity(count * 16);
        for _ in 0..count {
            for value in [1.0_f32, 0.0, 0.0, 0.0] {
                weights_bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        let vertices = [
            create_float_vertex_buffer(
                device,
                "battlefield weapon positions",
                mesh.positions.as_flattened(),
            ),
            create_float_vertex_buffer(
                device,
                "battlefield weapon normals",
                mesh.normals.as_flattened(),
            ),
            create_float_vertex_buffer(
                device,
                "battlefield weapon tangents",
                mesh.tangents.as_flattened(),
            ),
            create_float_vertex_buffer(device, "battlefield weapon uvs", mesh.uvs.as_flattened()),
            create_vertex_buffer(device, "battlefield weapon joints", &joints_bytes),
            create_vertex_buffer(device, "battlefield weapon weights", &weights_bytes),
        ];
        let indices = create_index_buffer(device, "battlefield weapon indices", &mesh.indices);
        let pictures = upload_pbr_pictures(
            device,
            queue,
            &self.picture_layout,
            &self.sampler,
            "battlefield weapon pictures",
            decoded.picture.as_ref(),
            decoded.material.as_ref(),
        );
        WeaponMeshGpu {
            haft_bounds: haft_edge
                .map(|_| crate::weapon_hold::HaftBounds::measure(&mesh.positions)),
            haft_edge,
            shape: dropped_gear::Shape::new(&mesh.positions),
            prop_profile: crate::cloth_mesh::props::PropProfile::new(
                &mesh.positions,
                &mesh.indices,
            ),
            base_colour_factor: mesh.base_colour_factor,
            pbr_factors: [
                mesh.metallic_factor,
                mesh.roughness_factor,
                mesh.normal_scale,
                mesh.occlusion_strength,
            ],
            emissive_factor: mesh.emissive_factor,
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
            pictures,
        }
    }
}

impl Drawn {
    pub(super) fn fit_fingers(
        &mut self,
        device: &wgpu::Device,
        character: &Character,
        closing: [Option<HandClosing>; 2],
    ) {
        if self
            .closed
            .as_ref()
            .map_or([None; 2], |closed| closed.closing)
            != closing
        {
            let mesh = &character.model.mesh;
            self.closed = closed_skin(mesh, &character.hands, &closing).map(|skin| ClosedSkinGpu {
                closing,
                positions: create_float_vertex_buffer(
                    device,
                    "battlefield model closed positions",
                    skin.positions.as_flattened(),
                ),
                normals: create_float_vertex_buffer(
                    device,
                    "battlefield model closed normals",
                    skin.normals.as_flattened(),
                ),
            });
        }
    }
}

/// A linear RGBA8 picture array of `layers` layers with its mips, for data (normals, roughness).
fn linear_array(device: &wgpu::Device, size: [u32; 2], layers: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("battlefield model material"),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: layers.max(1),
        },
        mip_level_count: mip_levels(size),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Packs one 320-byte `Figure` uniform shared by skinned characters and rigid weapons.
#[allow(clippy::too_many_arguments, reason = "matches GPU figure layout")]
pub(super) fn pack_figure_uniform(
    placed: &Mat4,
    before: &Mat4,
    tint: [f32; 3],
    look: &ModelLook,
    joint_count: f32,
    frame: [f32; 4],
    body: &[[f32; 4]; 5],
    pbr_factors: [f32; 4],
    emissive: [f32; 3],
    blade_light: f32,
) -> [u8; FIGURE_BYTES as usize] {
    let mut uniform_bytes = [0_u8; FIGURE_BYTES as usize];
    let mut offset = 0;
    let mut push = |values: &[f32]| {
        for value in values {
            uniform_bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            offset += 4;
        }
    };
    push(&placed.0);
    push(&before.0);
    push(&[
        tint[0],
        tint[1],
        tint[2],
        look.flash,
        look.flash_colour[0],
        look.flash_colour[1],
        look.flash_colour[2],
        look.grey,
        look.fade,
        joint_count,
        look.shimmer,
        0.0,
        frame[0],
        frame[1],
        frame[2],
        frame[3],
        look.rim[0],
        look.rim[1],
        look.rim[2],
        1.0,
    ]);
    for slot in body {
        push(slot);
    }
    push(&pbr_factors);
    push(&[emissive[0], emissive[1], emissive[2], blade_light]);
    uniform_bytes
}

/// Decodes any combination of tangent-space normal map, ORM/metallic-roughness map, and optional
/// separate occlusion map into two size-matched RGBA8 layers (`layer 0 = normal`, `layer 1 = ORM`).
pub(super) async fn decode_pbr_material(
    normal_map: Option<&Picture>,
    metallic_roughness: Option<&Picture>,
    occlusion_map: Option<&Picture>,
) -> Result<Option<(Vec<u8>, Vec<u8>, [u32; 2])>, String> {
    if normal_map.is_none() && metallic_roughness.is_none() && occlusion_map.is_none() {
        return Ok(None);
    }
    let fill = |pixel: [u8; 4], size: [u32; 2]| -> Vec<u8> {
        let count = (size[0] as usize) * (size[1] as usize);
        let mut out = Vec::with_capacity(count * 4);
        for _ in 0..count {
            out.extend_from_slice(&pixel);
        }
        out
    };
    let (normal, mut mr, size) = match (normal_map, metallic_roughness) {
        (Some(n), Some(r)) => {
            let (normal, size) = decode(n, None).await?;
            let (mr, _) = decode(r, Some(size)).await?;
            (normal, mr, size)
        }
        (Some(n), None) => {
            let (normal, size) = decode(n, None).await?;
            (normal, fill(PLAIN_ROUGHNESS, size), size)
        }
        (None, Some(r)) => {
            let (mr, size) = decode(r, None).await?;
            (fill(FLAT_NORMAL, size), mr, size)
        }
        (None, None) => {
            let occ = occlusion_map.expect("checked non-empty above");
            let (_, size) = decode(occ, None).await?;
            (fill(FLAT_NORMAL, size), fill(PLAIN_ROUGHNESS, size), size)
        }
    };
    if let Some(occ) = occlusion_map {
        let (occ_bytes, _) = decode(occ, Some(size)).await?;
        let (pixels, _) = mr.as_chunks_mut::<4>();
        let (occlusion, _) = occ_bytes.as_chunks::<4>();
        for (dst, src) in pixels.iter_mut().zip(occlusion) {
            dst[0] = src[0];
        }
    }
    Ok(Some((normal, mr, size)))
}

/// `picture` decoded by the browser into RGBA8 as stored (no colour conversion), at `size` or at
/// most `MOST_TEXTURE_PX` a side.
pub(super) async fn decode(
    picture: &Picture,
    size: Option<[u32; 2]>,
) -> Result<(Vec<u8>, [u32; 2]), String> {
    let refused = |what: &str| format!("the browser could not decode a model picture ({what})");
    let window = web_sys::window().ok_or_else(|| refused("no window"))?;
    let kind = match picture.kind {
        PictureKind::Png => "image/png",
        PictureKind::Jpeg => "image/jpeg",
        PictureKind::Webp => "image/webp",
    };
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(picture.bytes.as_slice()));
    let options = BlobPropertyBag::new();
    options.set_type(kind);
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &options)
        .map_err(|_| refused("blob"))?;
    let raw = ImageBitmapOptions::new();
    raw.set_color_space_conversion(ColorSpaceConversion::None);
    raw.set_premultiply_alpha(PremultiplyAlpha::None);
    let promise = window
        .create_image_bitmap_with_blob_and_image_bitmap_options(&blob, &raw)
        .map_err(|_| refused("bitmap"))?;
    let bitmap: ImageBitmap = JsFuture::from(promise)
        .await
        .map_err(|_| refused(kind))?
        .dyn_into()
        .map_err(|_| refused("bitmap"))?;
    let (width, height) = (bitmap.width(), bitmap.height());
    let shrink = (f64::from(MOST_TEXTURE_PX) / f64::from(width.max(height).max(1))).min(1.0);
    let size = size.unwrap_or([
        ((f64::from(width) * shrink).round() as u32).max(1),
        ((f64::from(height) * shrink).round() as u32).max(1),
    ]);
    let canvas = OffscreenCanvas::new(size[0], size[1]).map_err(|_| refused("canvas"))?;
    let context: OffscreenCanvasRenderingContext2d = canvas
        .get_context("2d")
        .ok()
        .flatten()
        .and_then(|context| context.dyn_into().ok())
        .ok_or_else(|| refused("canvas"))?;
    context
        .draw_image_with_image_bitmap_and_dw_and_dh(
            &bitmap,
            0.0,
            0.0,
            f64::from(size[0]),
            f64::from(size[1]),
        )
        .map_err(|_| refused("draw"))?;
    bitmap.close();
    let pixels = context
        .get_image_data(0.0, 0.0, f64::from(size[0]), f64::from(size[1]))
        .map_err(|_| refused("pixels"))?;
    Ok((pixels.data().0, size))
}

impl Character {
    pub(super) fn cloth_rig(
        &self,
        worlds: &[Mat4],
        placed: Mat4,
        grounded: [f32; 3],
        heading: f32,
        height_m: f32,
    ) -> crate::cloth_mesh::BodyRigFrame {
        let character = self;
        let mut bones = [None; df_rig::BONE_COUNT];
        for bone in StandardBone::ALL {
            if let Some(node) = character.profile.node(bone)
                && let Some(world) = worlds.get(node)
            {
                let p = placed.transform_point(world.translation());
                bones[bone.index()] = Some(p.to_array());
            }
        }

        crate::cloth_mesh::BodyRigFrame::from_bones(&bones, grounded, heading, height_m)
    }

    pub(super) fn fit_cloth(
        &self,
        cloth_rig: &mut crate::cloth_mesh::BodyRigFrame,
        joints: &[[f32; 16]],
        placed: Mat4,
    ) {
        let character = self;
        let arm_roots = [
            character.profile.node(StandardBone::LeftUpperArm),
            character.profile.node(StandardBone::RightUpperArm),
        ];
        let arms: Vec<bool> = character
            .model
            .skin
            .joints
            .iter()
            .map(|&joint| {
                std::iter::successors(Some(joint), |&node| character.model.rig.parent(node))
                    .any(|node| arm_roots.contains(&Some(node)))
            })
            .collect();
        cloth_rig.fit_surface(&character.model.mesh, joints, placed, &arms);
    }
}

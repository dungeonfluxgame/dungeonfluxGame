//! A rig as a GLB holds it: the node tree and its rest pose ([`Rig`]), the skin that binds a mesh
//! to it ([`Skin`]), the skinned mesh itself ([`SkinnedMesh`]) and a clip animating the tree
//! ([`RigClip`]). The node rest pose is taken as the bind pose; the skin's inverse bind matrices
//! carry the mesh into each joint's space.
use crate::error::{GlbCause, RigError};
use crate::glb::{self, Glb};
use crate::math::{Mat4, Quat, Transform, Vec3};

/// Hard ceiling on joints in a single skin.
const MAX_SKIN_JOINTS: usize = 512;
/// Hard ceiling on channels in a single animation.
const MAX_ANIMATION_CHANNELS: usize = 1_024;
/// Hard ceiling on animation clip duration, in seconds (10 minutes).
pub(crate) const MAX_CLIP_DURATION_S: f32 = 600.0;

/// A node tree and its rest pose.
#[derive(Debug, Clone, PartialEq)]
pub struct Rig {
    pub(crate) names: Vec<String>,
    pub(crate) parents: Vec<Option<usize>>,
    pub(crate) rest: Vec<Transform>,
    /// Every node, each after its parent.
    pub(crate) order: Vec<usize>,
}

/// The joints a mesh is bound to: node indices, and each joint's inverse bind matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    pub joints: Vec<usize>,
    pub inverse_binds: Vec<Mat4>,
}

/// A picture embedded in a GLB, still encoded.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub kind: PictureKind,
    pub bytes: Vec<u8>,
}

/// How a picture is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureKind {
    Png,
    Jpeg,
    Webp,
}

/// A triangle mesh bound to a skin: per vertex its place, normal and texture coordinate in the
/// bind pose, and up to four joints (indices into [`Skin::joints`]) with weights summing to 1.
#[derive(Debug, Clone, PartialEq)]
pub struct SkinnedMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Each vertex's tangent and its bitangent's sign (glTF `TANGENT`); `[0, 0, 0, 1]` for a
    /// mesh without tangents, whose normal map is then not used.
    pub tangents: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    /// Three per triangle.
    pub indices: Vec<u32>,
    /// The material's base colour picture, when it has one.
    pub base_colour: Option<Picture>,
    /// The material's base colour factor (linear RGBA), multiplied into the picture.
    pub base_colour_factor: [f32; 4],
    /// The material's tangent-space normal map, when it has one.
    pub normal_map: Option<Picture>,
    /// The material's metallic-roughness picture (roughness in green, metal in blue), when it
    /// has one.
    pub metallic_roughness: Option<Picture>,
    /// glTF 2.0 `pbrMetallicRoughness.metallicFactor` (default `1.0`).
    pub metallic_factor: f32,
    /// glTF 2.0 `pbrMetallicRoughness.roughnessFactor` (default `1.0`).
    pub roughness_factor: f32,
    /// glTF 2.0 `normalTexture.scale` (default `1.0`).
    pub normal_scale: f32,
    /// Optional ambient occlusion picture (red channel).
    pub occlusion_map: Option<Picture>,
    /// glTF 2.0 `occlusionTexture.strength` (default `1.0`).
    pub occlusion_strength: f32,
    /// Optional sRGB emissive picture.
    pub emissive_map: Option<Picture>,
    /// glTF 2.0 `emissiveFactor` linear RGB (default `[0.0; 3]`).
    pub emissive_factor: [f32; 3],
}

/// A static triangle mesh flattened across all mesh-bearing nodes of a GLB, with node world
/// transforms baked into positions, normals, and tangents.
#[derive(Debug, Clone, PartialEq)]
pub struct RigidMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Each vertex's tangent and bitangent sign (glTF `TANGENT`); `[0, 0, 0, 1]` when absent.
    pub tangents: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    /// Three per triangle.
    pub indices: Vec<u32>,
    /// The material's base colour picture, when it has one.
    pub base_colour: Option<Picture>,
    /// The material's base colour factor (linear RGBA), multiplied into the picture.
    pub base_colour_factor: [f32; 4],
    /// The material's tangent-space normal map, when it has one.
    pub normal_map: Option<Picture>,
    /// The material's metallic-roughness picture (roughness in green, metal in blue), when it
    /// has one.
    pub metallic_roughness: Option<Picture>,
    /// glTF 2.0 `pbrMetallicRoughness.metallicFactor` (default `1.0`).
    pub metallic_factor: f32,
    /// glTF 2.0 `pbrMetallicRoughness.roughnessFactor` (default `1.0`).
    pub roughness_factor: f32,
    /// glTF 2.0 `normalTexture.scale` (default `1.0`).
    pub normal_scale: f32,
    /// Optional ambient occlusion picture (red channel).
    pub occlusion_map: Option<Picture>,
    /// glTF 2.0 `occlusionTexture.strength` (default `1.0`).
    pub occlusion_strength: f32,
    /// Optional sRGB emissive picture.
    pub emissive_map: Option<Picture>,
    /// glTF 2.0 `emissiveFactor` linear RGB (default `[0.0; 3]`).
    pub emissive_factor: [f32; 3],
}

/// A rigged model: its rig, skin and mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct RiggedModel {
    pub rig: Rig,
    pub skin: Skin,
    pub mesh: SkinnedMesh,
}

/// A clip as a rig's file holds it: its own node tree and keyframed tracks on its nodes.
#[derive(Debug, Clone, PartialEq)]
pub struct RigClip {
    rig: Rig,
    tracks: Vec<Track>,
    duration_s: f32,
    /// The time between frames, when the file keys every node at one fixed step.
    frame_s: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
struct Track {
    node: usize,
    values: TrackValues,
    times_s: Vec<f32>,
    /// Holds each key until the next instead of blending.
    step: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum TrackValues {
    Rotation(Vec<Quat>),
    Translation(Vec<Vec3>),
    Scale(Vec<Vec3>),
}

fn invalid(cause: GlbCause) -> RigError {
    RigError::InvalidGlb { cause }
}

/// A node's matrix as scale, rotation and translation (glTF forbids shear in node matrices).
fn decompose(matrix: &[f32; 16]) -> Transform {
    let column = |index: usize| {
        Vec3::new(
            matrix[index * 4],
            matrix[index * 4 + 1],
            matrix[index * 4 + 2],
        )
    };
    let scale = Vec3::new(column(0).length(), column(1).length(), column(2).length());
    let axis = |index: usize, length: f32| column(index) * (1.0 / length.max(1e-12));
    let (x, y, z) = (axis(0, scale.x), axis(1, scale.y), axis(2, scale.z));
    Transform {
        translation: Vec3::new(matrix[12], matrix[13], matrix[14]),
        rotation: Quat::from_basis(x, y, z),
        scale,
    }
}

impl Rig {
    fn from_nodes(nodes: &[glb::Node]) -> Result<Self, RigError> {
        let mut parents = vec![None; nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            for &child in &node.children {
                let slot = parents
                    .get_mut(child)
                    .ok_or_else(|| invalid(GlbCause::MissingPart))?;
                if slot.is_some() || child == index {
                    return Err(invalid(GlbCause::InvalidHierarchy));
                }
                *slot = Some(index);
            }
        }
        let mut order = Vec::with_capacity(nodes.len());
        let mut placed = vec![false; nodes.len()];
        let mut stack: Vec<usize> = (0..nodes.len())
            .filter(|node| parents[*node].is_none())
            .rev()
            .collect();
        while let Some(node) = stack.pop() {
            placed[node] = true;
            order.push(node);
            stack.extend(nodes[node].children.iter().rev());
        }
        if placed.contains(&false) {
            return Err(invalid(GlbCause::InvalidHierarchy));
        }
        let rest = nodes
            .iter()
            .map(|node| match node.matrix {
                Some(matrix) => decompose(&matrix),
                None => Transform {
                    translation: node.translation.map_or(Vec3::ZERO, Vec3::from_array),
                    rotation: node.rotation.map_or(Quat::IDENTITY, Quat::from_array),
                    scale: node.scale.map_or(Vec3::ONE, Vec3::from_array),
                },
            })
            .collect();
        let names = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| node.name.clone().unwrap_or_else(|| format!("node {index}")))
            .collect();
        Ok(Self {
            names,
            parents,
            rest,
            order,
        })
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn name(&self, node: usize) -> &str {
        &self.names[node]
    }

    pub fn parent(&self, node: usize) -> Option<usize> {
        self.parents[node]
    }

    /// Node `node`'s rest (bind) place relative to its parent.
    pub fn rest(&self, node: usize) -> Transform {
        self.rest[node]
    }

    /// The node named `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|candidate| candidate == name)
    }

    /// Every node, each after its parent.
    pub fn order(&self) -> &[usize] {
        &self.order
    }

    /// Each node's world matrix for `locals` (one per node), into `out`.
    pub fn world_matrices(&self, locals: &[Transform], out: &mut Vec<Mat4>) {
        out.resize(self.len(), Mat4::IDENTITY);
        for &node in &self.order {
            let local = locals
                .get(node)
                .copied()
                .unwrap_or(self.rest[node])
                .matrix();
            out[node] = match self.parents[node] {
                Some(parent) => out[parent] * local,
                None => local,
            };
        }
    }

    /// Each node's world rotation for `locals` (scale ignored), into `out`.
    pub fn world_rotations(&self, locals: &[Transform], out: &mut Vec<Quat>) {
        out.resize(self.len(), Quat::IDENTITY);
        self.write_world_rotations(locals, out);
    }

    /// Writes each node's world rotation into a pre-sized slice of length `self.len()`.
    pub(crate) fn write_world_rotations(&self, locals: &[Transform], out: &mut [Quat]) {
        for &node in &self.order {
            let local = locals
                .get(node)
                .map_or(self.rest[node].rotation, |local| local.rotation);
            out[node] = match self.parents[node] {
                Some(parent) => out[parent] * local,
                None => local,
            };
        }
    }
}

impl Skin {
    /// Each joint's skinning matrix (its world matrix times its inverse bind matrix) for the
    /// node world matrices `worlds`, as the shader reads them, into `out`.
    pub fn joint_matrices(&self, worlds: &[Mat4], out: &mut Vec<[f32; 16]>) {
        out.clear();
        out.extend(
            self.joints
                .iter()
                .zip(&self.inverse_binds)
                .map(|(&node, inverse)| (worlds[node] * *inverse).0),
        );
    }
}

impl RiggedModel {
    /// The first skinned mesh of GLB `bytes`, its skin and the whole node tree.
    pub fn from_glb(bytes: &[u8]) -> Result<Self, RigError> {
        let glb = Glb::parse(bytes)?;
        let document = &glb.document;
        let rig = Rig::from_nodes(&document.nodes)?;
        let (mesh, skin) = document
            .nodes
            .iter()
            .find_map(|node| Some((node.mesh?, node.skin?)))
            .ok_or(RigError::NotSkinned)?;
        let skin_record = document
            .skins
            .get(skin)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
        if skin_record.joints.len() > MAX_SKIN_JOINTS {
            return Err(invalid(GlbCause::OutOfRange));
        }
        if skin_record.joints.iter().any(|&joint| joint >= rig.len()) {
            return Err(invalid(GlbCause::MissingPart));
        }
        let inverse_binds = match skin_record.inverse_bind_matrices {
            Some(accessor) => {
                if glb.accessor_count(accessor)? != skin_record.joints.len() {
                    return Err(invalid(GlbCause::OutOfRange));
                }
                glb.floats::<16>(accessor)?.into_iter().map(Mat4).collect()
            }
            None => vec![Mat4::IDENTITY; skin_record.joints.len()],
        };
        if inverse_binds.len() != skin_record.joints.len() {
            return Err(invalid(GlbCause::OutOfRange));
        }
        let skin = Skin {
            joints: skin_record.joints.clone(),
            inverse_binds,
        };
        let mesh = read_mesh(&glb, mesh, skin.joints.len())?;
        Ok(Self { rig, skin, mesh })
    }
}

impl RigidMesh {
    /// Reads and flattens every triangle-list primitive across all mesh-bearing nodes of GLB
    /// `bytes`, baking node world transforms into vertex positions, normals, and tangents.
    pub fn from_glb(bytes: &[u8]) -> Result<Self, RigError> {
        let glb = Glb::parse(bytes)?;
        let document = &glb.document;
        let rig = Rig::from_nodes(&document.nodes)?;
        let mut worlds = Vec::new();
        rig.world_matrices(&rig.rest, &mut worlds);

        let mut instances: Vec<(usize, Mat4)> = rig
            .order()
            .iter()
            .filter_map(|&node| Some((document.nodes[node].mesh?, worlds[node])))
            .collect();
        if instances.is_empty() && !document.meshes.is_empty() {
            instances.extend((0..document.meshes.len()).map(|index| (index, Mat4::IDENTITY)));
        }
        if instances.is_empty() {
            return Err(invalid(GlbCause::MissingPart));
        }

        let mut merged = Self {
            positions: Vec::new(),
            normals: Vec::new(),
            tangents: Vec::new(),
            uvs: Vec::new(),
            indices: Vec::new(),
            base_colour: None,
            base_colour_factor: [1.0; 4],
            normal_map: None,
            metallic_roughness: None,
            metallic_factor: 1.0,
            roughness_factor: 1.0,
            normal_scale: 1.0,
            occlusion_map: None,
            occlusion_strength: 1.0,
            emissive_map: None,
            emissive_factor: [0.0; 3],
        };
        let mut material_loaded = false;

        for (mesh_index, world) in instances {
            let mesh = document
                .meshes
                .get(mesh_index)
                .ok_or_else(|| invalid(GlbCause::MissingPart))?;
            for primitive in &mesh.primitives {
                append_rigid_primitive(&glb, primitive, &world, &mut merged, &mut material_loaded)?;
            }
        }
        if merged.positions.is_empty() || merged.indices.is_empty() {
            return Err(invalid(GlbCause::MissingPart));
        }
        Ok(merged)
    }
}

fn append_rigid_primitive(
    glb: &Glb<'_>,
    primitive: &glb::Primitive,
    world: &Mat4,
    merged: &mut RigidMesh,
    material_loaded: &mut bool,
) -> Result<(), RigError> {
    if primitive.mode.is_some_and(|mode| mode != 4) {
        return Err(invalid(GlbCause::UnsupportedMesh));
    }
    let attributes = &primitive.attributes;
    let position_accessor = attributes
        .position
        .ok_or_else(|| invalid(GlbCause::UnsupportedMesh))?;
    let raw_positions = glb.floats::<3>(position_accessor)?;
    let count = raw_positions.len();
    if count == 0 {
        return Ok(());
    }
    if merged
        .positions
        .len()
        .checked_add(count)
        .is_none_or(|total| total > glb::MAX_ACCESSOR_COUNT)
    {
        return Err(invalid(GlbCause::OutOfRange));
    }
    let base_vertex =
        u32::try_from(merged.positions.len()).map_err(|_| invalid(GlbCause::OutOfRange))?;
    let raw_normals = match attributes.normal {
        Some(accessor) => Some(glb.floats::<3>(accessor)?),
        None => None,
    };
    let raw_tangents = match attributes.tangent {
        Some(accessor) => glb.floats::<4>(accessor)?,
        None => vec![[0.0, 0.0, 0.0, 1.0]; count],
    };
    let raw_uvs = match attributes.texcoord {
        Some(accessor) => glb.floats::<2>(accessor)?,
        None => vec![[0.0; 2]; count],
    };
    let raw_indices: Vec<u32> = match primitive.indices {
        Some(accessor) => glb
            .integers::<1>(accessor)?
            .into_iter()
            .map(|[index]| index)
            .collect(),
        None => (0..u32::try_from(count).map_err(|_| invalid(GlbCause::OutOfRange))?).collect(),
    };
    if raw_normals.as_ref().is_some_and(|n| n.len() != count)
        || raw_tangents.len() != count
        || raw_uvs.len() != count
        || !raw_indices.len().is_multiple_of(3)
        || raw_indices.iter().any(|&index| index as usize >= count)
    {
        return Err(invalid(GlbCause::OutOfRange));
    }
    if raw_positions
        .iter()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return Err(invalid(GlbCause::OutOfRange));
    }

    let inverse = world.inverse_affine();
    let mirrored = world.determinant_3x3() < 0.0;
    let mut baked_positions = Vec::with_capacity(count);
    for position in raw_positions {
        let point = world.transform_point(Vec3::from_array(position));
        if !point.x.is_finite() || !point.y.is_finite() || !point.z.is_finite() {
            return Err(invalid(GlbCause::OutOfRange));
        }
        baked_positions.push(point.to_array());
    }
    let baked_normals = match raw_normals {
        Some(normals) => normals
            .into_iter()
            .map(|normal| {
                let vector = Vec3::from_array(normal);
                let transformed = inverse.map_or_else(
                    || world.transform_vector(vector),
                    |inv| inv.transform_vector_transpose(vector),
                );
                transformed.normalized().unwrap_or(Vec3::UP).to_array()
            })
            .collect(),
        None => compute_vertex_normals(&baked_positions, &raw_indices, mirrored),
    };
    let tangent_sign = if mirrored { -1.0 } else { 1.0 };
    let baked_tangents = raw_tangents.into_iter().map(|tangent| {
        let axis = world.transform_vector(Vec3::new(tangent[0], tangent[1], tangent[2]));
        let unit = axis.normalized().unwrap_or(Vec3::ZERO);
        [unit.x, unit.y, unit.z, tangent[3] * tangent_sign]
    });

    merged.positions.extend(baked_positions);
    merged.normals.extend(baked_normals);
    merged.tangents.extend(baked_tangents);
    merged.uvs.extend(raw_uvs);
    for triangle in raw_indices.as_chunks::<3>().0 {
        let (a, b, c) = (
            base_vertex + triangle[0],
            base_vertex + triangle[1],
            base_vertex + triangle[2],
        );
        if mirrored {
            merged.indices.extend_from_slice(&[a, c, b]);
        } else {
            merged.indices.extend_from_slice(&[a, b, c]);
        }
    }

    if !*material_loaded && let Some(material_index) = primitive.material {
        let material = glb
            .document
            .materials
            .get(material_index)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
        let pbr = material.pbr_metallic_roughness.as_ref();
        let picture = |texture: Option<&crate::glb::TextureReference>| {
            texture
                .map(|texture| read_picture(glb, texture.index))
                .transpose()
        };
        merged.base_colour = picture(pbr.and_then(|pbr| pbr.base_color_texture.as_ref()))?;
        merged.base_colour_factor = pbr
            .and_then(|pbr| pbr.base_color_factor)
            .unwrap_or([1.0; 4]);
        merged.normal_map = material
            .normal_texture
            .as_ref()
            .map(|texture| read_picture(glb, texture.index))
            .transpose()?;
        merged.normal_scale = material
            .normal_texture
            .as_ref()
            .and_then(|texture| texture.scale)
            .unwrap_or(1.0);
        merged.metallic_roughness =
            picture(pbr.and_then(|pbr| pbr.metallic_roughness_texture.as_ref()))?;
        merged.metallic_factor = pbr
            .and_then(|pbr| pbr.metallic_factor)
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        merged.roughness_factor = pbr
            .and_then(|pbr| pbr.roughness_factor)
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        merged.occlusion_map = material
            .occlusion_texture
            .as_ref()
            .map(|texture| read_picture(glb, texture.index))
            .transpose()?;
        merged.occlusion_strength = material
            .occlusion_texture
            .as_ref()
            .and_then(|texture| texture.strength)
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        merged.emissive_map = picture(material.emissive_texture.as_ref())?;
        merged.emissive_factor = material.emissive_factor.unwrap_or([0.0; 3]);
        *material_loaded = true;
    }
    Ok(())
}

fn compute_vertex_normals(
    positions: &[[f32; 3]],
    indices: &[u32],
    mirrored: bool,
) -> Vec<[f32; 3]> {
    let mut accum = vec![Vec3::ZERO; positions.len()];
    for triangle in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = if mirrored {
            (
                triangle[0] as usize,
                triangle[2] as usize,
                triangle[1] as usize,
            )
        } else {
            (
                triangle[0] as usize,
                triangle[1] as usize,
                triangle[2] as usize,
            )
        };
        let p0 = Vec3::from_array(positions[i0]);
        let p1 = Vec3::from_array(positions[i1]);
        let p2 = Vec3::from_array(positions[i2]);
        let face = (p1 - p0).cross(p2 - p0);
        accum[i0] = accum[i0] + face;
        accum[i1] = accum[i1] + face;
        accum[i2] = accum[i2] + face;
    }
    accum
        .into_iter()
        .map(|normal| normal.normalized().unwrap_or(Vec3::UP).to_array())
        .collect()
}

fn read_mesh(glb: &Glb<'_>, mesh: usize, joint_count: usize) -> Result<SkinnedMesh, RigError> {
    let document = &glb.document;
    let mesh = document
        .meshes
        .get(mesh)
        .ok_or_else(|| invalid(GlbCause::MissingPart))?;
    let [primitive] = mesh.primitives.as_slice() else {
        return Err(invalid(GlbCause::UnsupportedMesh));
    };
    // Mode 4 is a triangle list, glTF's default.
    if primitive.mode.is_some_and(|mode| mode != 4) {
        return Err(invalid(GlbCause::UnsupportedMesh));
    }
    let attributes = &primitive.attributes;
    let (Some(joints), Some(weights)) = (attributes.joints, attributes.weights) else {
        return Err(RigError::NotSkinned);
    };
    let (Some(position), Some(normal)) = (attributes.position, attributes.normal) else {
        return Err(invalid(GlbCause::UnsupportedMesh));
    };
    let positions = glb.floats::<3>(position)?;
    let count = positions.len();
    let normals = glb.floats::<3>(normal)?;
    let tangents = match attributes.tangent {
        Some(tangent) => glb.floats::<4>(tangent)?,
        None => vec![[0.0, 0.0, 0.0, 1.0]; count],
    };
    let uvs = match attributes.texcoord {
        Some(texcoord) => glb.floats::<2>(texcoord)?,
        None => vec![[0.0; 2]; count],
    };
    let joints: Vec<[u16; 4]> = glb
        .integers::<4>(joints)?
        .into_iter()
        .map(|row| row.map(|joint| u16::try_from(joint).unwrap_or(u16::MAX)))
        .collect();
    if joints
        .iter()
        .flatten()
        .any(|&joint| usize::from(joint) >= joint_count)
    {
        return Err(invalid(GlbCause::OutOfRange));
    }
    let weights: Vec<[f32; 4]> = glb
        .floats::<4>(weights)?
        .into_iter()
        .map(|row| {
            let total: f32 = row.iter().sum();
            if total > 1e-6 {
                row.map(|weight| weight / total)
            } else {
                [1.0, 0.0, 0.0, 0.0]
            }
        })
        .collect();
    let indices: Vec<u32> = match primitive.indices {
        Some(indices) => glb
            .integers::<1>(indices)?
            .into_iter()
            .map(|[index]| index)
            .collect(),
        None => (0..u32::try_from(count).map_err(|_| invalid(GlbCause::OutOfRange))?).collect(),
    };
    if [
        normals.len(),
        tangents.len(),
        uvs.len(),
        joints.len(),
        weights.len(),
    ] != [count; 5]
        || !indices.len().is_multiple_of(3)
        || indices.iter().any(|&index| index as usize >= count)
    {
        return Err(invalid(GlbCause::OutOfRange));
    }
    let material = primitive
        .material
        .and_then(|material| document.materials.get(material));
    let pbr = material.and_then(|material| material.pbr_metallic_roughness.as_ref());
    let picture = |texture: Option<&crate::glb::TextureReference>| {
        texture
            .map(|texture| read_picture(glb, texture.index))
            .transpose()
    };
    let base_colour = picture(pbr.and_then(|pbr| pbr.base_color_texture.as_ref()))?;
    let normal_map = material
        .and_then(|material| material.normal_texture.as_ref())
        .map(|texture| read_picture(glb, texture.index))
        .transpose()?;
    let normal_scale = material
        .and_then(|material| material.normal_texture.as_ref())
        .and_then(|texture| texture.scale)
        .unwrap_or(1.0);
    let metallic_roughness = picture(pbr.and_then(|pbr| pbr.metallic_roughness_texture.as_ref()))?;
    let metallic_factor = pbr
        .and_then(|pbr| pbr.metallic_factor)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let roughness_factor = pbr
        .and_then(|pbr| pbr.roughness_factor)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let occlusion_map = material
        .and_then(|material| material.occlusion_texture.as_ref())
        .map(|texture| read_picture(glb, texture.index))
        .transpose()?;
    let occlusion_strength = material
        .and_then(|material| material.occlusion_texture.as_ref())
        .and_then(|texture| texture.strength)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let emissive_map = picture(material.and_then(|material| material.emissive_texture.as_ref()))?;
    let emissive_factor = material
        .and_then(|material| material.emissive_factor)
        .unwrap_or([0.0; 3]);
    Ok(SkinnedMesh {
        positions,
        normals,
        tangents,
        uvs,
        joints,
        weights,
        indices,
        base_colour,
        base_colour_factor: pbr
            .and_then(|pbr| pbr.base_color_factor)
            .unwrap_or([1.0; 4]),
        normal_map,
        metallic_roughness,
        metallic_factor,
        roughness_factor,
        normal_scale,
        occlusion_map,
        occlusion_strength,
        emissive_map,
        emissive_factor,
    })
}

fn read_picture(glb: &Glb<'_>, texture: usize) -> Result<Picture, RigError> {
    let document = &glb.document;
    let image = document
        .textures
        .get(texture)
        .and_then(|texture| texture.source)
        .and_then(|source| document.images.get(source))
        .ok_or_else(|| invalid(GlbCause::MissingPart))?;
    let view = image
        .buffer_view
        .ok_or_else(|| invalid(GlbCause::ExternalBuffer))?;
    let kind = match image.mime_type.as_deref() {
        Some("image/png") => PictureKind::Png,
        Some("image/jpeg") => PictureKind::Jpeg,
        Some("image/webp") => PictureKind::Webp,
        _ => return Err(invalid(GlbCause::UnsupportedMesh)),
    };
    Ok(Picture {
        kind,
        bytes: glb.view(view)?.to_vec(),
    })
}

impl RigClip {
    /// The first animation of GLB `bytes` over that file's node tree.
    pub fn from_glb(bytes: &[u8]) -> Result<Self, RigError> {
        let glb = Glb::parse(bytes)?;
        let rig = Rig::from_nodes(&glb.document.nodes)?;
        let animation = glb
            .document
            .animations
            .first()
            .ok_or(RigError::NoAnimation)?;
        if animation.channels.len() > MAX_ANIMATION_CHANNELS {
            return Err(invalid(GlbCause::OutOfRange));
        }
        let mut tracks = Vec::with_capacity(animation.channels.len());
        let mut duration_s: f32 = 0.0;
        for channel in &animation.channels {
            let Some(node) = channel.target.node.filter(|node| *node < rig.len()) else {
                continue;
            };
            let sampler = animation
                .samplers
                .get(channel.sampler)
                .ok_or_else(|| invalid(GlbCause::MissingPart))?;
            let step = match sampler.interpolation.as_deref() {
                None | Some("LINEAR") => false,
                Some("STEP") => true,
                Some(_) => return Err(invalid(GlbCause::UnsupportedInterpolation)),
            };
            let times_s: Vec<f32> = glb
                .floats::<1>(sampler.input)?
                .into_iter()
                .map(|[time]| time)
                .collect();
            if times_s.is_empty()
                || times_s
                    .iter()
                    .any(|time| !time.is_finite() || !(0.0..=MAX_CLIP_DURATION_S).contains(time))
            {
                return Err(invalid(GlbCause::OutOfRange));
            }
            let values = match channel.target.path.as_str() {
                "rotation" => {
                    let raw = glb.floats::<4>(sampler.output)?;
                    if raw.iter().any(|row| row.iter().any(|v| !v.is_finite())) {
                        return Err(invalid(GlbCause::OutOfRange));
                    }
                    TrackValues::Rotation(raw.into_iter().map(Quat::from_array).collect())
                }
                "translation" => {
                    let raw = glb.floats::<3>(sampler.output)?;
                    if raw.iter().any(|row| row.iter().any(|v| !v.is_finite())) {
                        return Err(invalid(GlbCause::OutOfRange));
                    }
                    TrackValues::Translation(raw.into_iter().map(Vec3::from_array).collect())
                }
                "scale" => {
                    let raw = glb.floats::<3>(sampler.output)?;
                    if raw.iter().any(|row| row.iter().any(|v| !v.is_finite())) {
                        return Err(invalid(GlbCause::OutOfRange));
                    }
                    TrackValues::Scale(raw.into_iter().map(Vec3::from_array).collect())
                }
                // Morph target weights do not move a skeleton.
                _ => continue,
            };
            let length = match &values {
                TrackValues::Rotation(values) => values.len(),
                TrackValues::Translation(values) | TrackValues::Scale(values) => values.len(),
            };
            if length != times_s.len() {
                return Err(invalid(GlbCause::OutOfRange));
            }
            duration_s = duration_s.max(times_s[times_s.len() - 1]);
            tracks.push(Track {
                node,
                values,
                times_s,
                step,
            });
        }
        Ok(Self {
            rig,
            tracks,
            duration_s,
            frame_s: None,
        })
    }

    /// A clip of `rig` keyed every `frame_s` seconds from time 0, as a motion file of fixed
    /// frames holds it: for each listed node its rotation, or its translation, in every frame.
    /// A node outside `rig` and a node without frames are left at rest.
    pub(crate) fn from_frames(
        rig: Rig,
        frame_s: f32,
        rotations: Vec<(usize, Vec<Quat>)>,
        translations: Vec<(usize, Vec<Vec3>)>,
    ) -> Self {
        let rotations = rotations
            .into_iter()
            .map(|(node, values)| (node, values.len(), TrackValues::Rotation(values)));
        let translations = translations
            .into_iter()
            .map(|(node, values)| (node, values.len(), TrackValues::Translation(values)));
        let tracks: Vec<Track> = rotations
            .chain(translations)
            .filter(|(node, frames, _)| *node < rig.len() && *frames > 0)
            .map(|(node, frames, values)| Track {
                node,
                values,
                times_s: (0..frames).map(|frame| frame as f32 * frame_s).collect(),
                step: false,
            })
            .collect();
        let duration_s = tracks
            .iter()
            .filter_map(|track| track.times_s.last().copied())
            .fold(0.0, f32::max);
        Self {
            rig,
            tracks,
            duration_s,
            frame_s: Some(frame_s),
        }
    }

    /// The node tree the clip animates (the file's own; its rest pose is the source rig's).
    pub fn rig(&self) -> &Rig {
        &self.rig
    }

    pub fn duration_s(&self) -> f32 {
        self.duration_s
    }

    /// The time between the clip's frames, in seconds, when its file keys every node at one
    /// fixed step (a BVH); `None` for a GLB, whose tracks each keep their own key times.
    pub fn frame_s(&self) -> Option<f32> {
        self.frame_s
    }

    /// Each node's local place at `time_s` (held at either end), into `out`: animated tracks
    /// where the clip has them, the rest pose elsewhere.
    pub fn locals_at(&self, time_s: f32, out: &mut Vec<Transform>) {
        out.clear();
        out.extend_from_slice(&self.rig.rest);
        for track in &self.tracks {
            let (before, after, share) = keys_at(&track.times_s, time_s, track.step);
            let local = &mut out[track.node];
            match &track.values {
                TrackValues::Rotation(values) => {
                    local.rotation = if before == after {
                        values[before]
                    } else {
                        values[before].slerp(values[after], share)
                    };
                }
                TrackValues::Translation(values) => {
                    local.translation = if before == after {
                        values[before]
                    } else {
                        values[before].lerp(values[after], share)
                    };
                }
                TrackValues::Scale(values) => {
                    local.scale = if before == after {
                        values[before]
                    } else {
                        values[before].lerp(values[after], share)
                    };
                }
            }
        }
    }
}

/// The keys around `time_s` in `times_s` (not empty, ascending) and how far between them.
fn keys_at(times_s: &[f32], time_s: f32, step: bool) -> (usize, usize, f32) {
    let last = times_s.len() - 1;
    let after = times_s.partition_point(|key| *key <= time_s);
    if after == 0 {
        return (0, 0, 0.0);
    }
    if after > last {
        return (last, last, 0.0);
    }
    let before = after - 1;
    if step {
        return (before, before, 0.0);
    }
    let span = times_s[after] - times_s[before];
    let share = if span > 0.0 {
        ((time_s - times_s[before]) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (before, after, share)
}

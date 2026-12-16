use serde_json::{Map, Value, json};

use crate::error::{GlbCause, RigError};
use crate::glb::{self, FLOAT, UNSIGNED_INT};
use crate::rig::{Picture, PictureKind, RigidMesh};

/// Packs a single flattened [`RigidMesh`] into a self-contained, 4-byte-aligned glTF 2.0 GLB with
/// identity node transform, float32 vertex attributes, updated `POSITION` `min`/`max` bounds, and
/// any embedded PBR textures.
pub fn pack_rigid_mesh_glb(mesh: &RigidMesh) -> Result<Vec<u8>, RigError> {
    let mut binary = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();

    let (min_pos, max_pos) = position_bounds(&mesh.positions);
    let pos_view = push_f32_view(&mut binary, &mut buffer_views, &mesh.positions);
    let pos_acc = accessors.len();
    accessors.push(json!({
        "bufferView": pos_view,
        "componentType": FLOAT,
        "count": mesh.positions.len(),
        "type": "VEC3",
        "min": min_pos,
        "max": max_pos,
    }));

    let nrm_view = push_f32_view(&mut binary, &mut buffer_views, &mesh.normals);
    let nrm_acc = accessors.len();
    accessors.push(json!({
        "bufferView": nrm_view,
        "componentType": FLOAT,
        "count": mesh.normals.len(),
        "type": "VEC3",
    }));

    let uv_view = push_f32_view(&mut binary, &mut buffer_views, &mesh.uvs);
    let uv_acc = accessors.len();
    accessors.push(json!({
        "bufferView": uv_view,
        "componentType": FLOAT,
        "count": mesh.uvs.len(),
        "type": "VEC2",
    }));

    let mut attributes = Map::new();
    attributes.insert("POSITION".to_owned(), json!(pos_acc));
    attributes.insert("NORMAL".to_owned(), json!(nrm_acc));
    attributes.insert("TEXCOORD_0".to_owned(), json!(uv_acc));

    let has_tangents = mesh
        .tangents
        .iter()
        .any(|t| t[0] * t[0] + t[1] * t[1] + t[2] * t[2] > 1e-8);
    if has_tangents {
        let tan_view = push_f32_view(&mut binary, &mut buffer_views, &mesh.tangents);
        let tan_acc = accessors.len();
        accessors.push(json!({
            "bufferView": tan_view,
            "componentType": FLOAT,
            "count": mesh.tangents.len(),
            "type": "VEC4",
        }));
        attributes.insert("TANGENT".to_owned(), json!(tan_acc));
    }

    let idx_view = push_u32_view(&mut binary, &mut buffer_views, &mesh.indices);
    let idx_acc = accessors.len();
    accessors.push(json!({
        "bufferView": idx_view,
        "componentType": UNSIGNED_INT,
        "count": mesh.indices.len(),
        "type": "SCALAR",
    }));

    let mut images = Vec::new();
    let mut textures = Vec::new();
    let mut add_texture = |picture: &Option<Picture>| -> Option<usize> {
        let picture = picture.as_ref()?;
        let view = push_raw_view(&mut binary, &mut buffer_views, &picture.bytes);
        let mime = match picture.kind {
            PictureKind::Png => "image/png",
            PictureKind::Jpeg => "image/jpeg",
            PictureKind::Webp => "image/webp",
        };
        let image_index = images.len();
        images.push(json!({
            "bufferView": view,
            "mimeType": mime,
        }));
        let tex_index = textures.len();
        textures.push(json!({ "source": image_index }));
        Some(tex_index)
    };

    let mut pbr = Map::new();
    pbr.insert("baseColorFactor".to_owned(), json!(mesh.base_colour_factor));
    pbr.insert("metallicFactor".to_owned(), json!(mesh.metallic_factor));
    pbr.insert("roughnessFactor".to_owned(), json!(mesh.roughness_factor));
    if let Some(tex) = add_texture(&mesh.base_colour) {
        pbr.insert("baseColorTexture".to_owned(), json!({ "index": tex }));
    }
    if let Some(tex) = add_texture(&mesh.metallic_roughness) {
        pbr.insert(
            "metallicRoughnessTexture".to_owned(),
            json!({ "index": tex }),
        );
    }
    let mut material = Map::new();
    material.insert("pbrMetallicRoughness".to_owned(), Value::Object(pbr));
    if let Some(tex) = add_texture(&mesh.normal_map) {
        material.insert(
            "normalTexture".to_owned(),
            json!({ "index": tex, "scale": mesh.normal_scale }),
        );
    }
    if let Some(tex) = add_texture(&mesh.occlusion_map) {
        material.insert(
            "occlusionTexture".to_owned(),
            json!({ "index": tex, "strength": mesh.occlusion_strength }),
        );
    }
    if mesh.emissive_factor.iter().any(|&v| v > 0.0) {
        material.insert("emissiveFactor".to_owned(), json!(mesh.emissive_factor));
    }

    let mut root = Map::new();
    root.insert(
        "asset".to_owned(),
        json!({ "version": "2.0", "generator": "df-rig" }),
    );
    root.insert("scene".to_owned(), json!(0));
    root.insert("scenes".to_owned(), json!([{ "nodes": [0] }]));
    root.insert("nodes".to_owned(), json!([{ "name": "Weapon", "mesh": 0 }]));
    root.insert(
        "meshes".to_owned(),
        json!([{
            "primitives": [{
                "attributes": Value::Object(attributes),
                "indices": idx_acc,
                "material": 0,
                "mode": 4
            }]
        }]),
    );
    root.insert(
        "materials".to_owned(),
        Value::Array(vec![Value::Object(material)]),
    );
    if !textures.is_empty() {
        root.insert("textures".to_owned(), Value::Array(textures));
        root.insert("images".to_owned(), Value::Array(images));
    }
    root.insert("accessors".to_owned(), Value::Array(accessors));
    root.insert("bufferViews".to_owned(), Value::Array(buffer_views));
    root.insert(
        "buffers".to_owned(),
        json!([{ "byteLength": binary.len() }]),
    );

    if binary.len() > u32::MAX as usize {
        return Err(RigError::InvalidGlb {
            cause: GlbCause::OutOfRange,
        });
    }
    glb::pack_glb_chunks(&Value::Object(root), Some(&binary), &[])
}

fn push_f32_view<const N: usize>(
    binary: &mut Vec<u8>,
    views: &mut Vec<Value>,
    rows: &[[f32; N]],
) -> usize {
    align4(binary);
    let offset = binary.len();
    for row in rows {
        for value in row {
            binary.extend_from_slice(&value.to_le_bytes());
        }
    }
    let length = binary.len() - offset;
    let index = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": length,
    }));
    index
}

fn push_u32_view(binary: &mut Vec<u8>, views: &mut Vec<Value>, values: &[u32]) -> usize {
    align4(binary);
    let offset = binary.len();
    for value in values {
        binary.extend_from_slice(&value.to_le_bytes());
    }
    let length = binary.len() - offset;
    let index = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": length,
    }));
    index
}

fn push_raw_view(binary: &mut Vec<u8>, views: &mut Vec<Value>, bytes: &[u8]) -> usize {
    align4(binary);
    let offset = binary.len();
    binary.extend_from_slice(bytes);
    let length = binary.len() - offset;
    let index = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": length,
    }));
    index
}

fn align4(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

fn position_bounds(positions: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let mut min_xyz = [f32::INFINITY; 3];
    let mut max_xyz = [f32::NEG_INFINITY; 3];
    for pos in positions {
        for axis in 0..3 {
            min_xyz[axis] = min_xyz[axis].min(pos[axis]);
            max_xyz[axis] = max_xyz[axis].max(pos[axis]);
        }
    }
    (min_xyz, max_xyz)
}

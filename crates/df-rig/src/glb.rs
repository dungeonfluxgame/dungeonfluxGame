//! The binary glTF 2.0 container (GLB): a JSON chunk over serde_json and the binary chunk it
//! points into. Reads only what rigs need: nodes, skins, one skinned mesh, its base colour
//! picture and animations. The JSON shapes stay private; the rest of the crate sees our types.
//! It never follows an external `uri` (a rig is one self-contained file) and refuses sparse
//! accessors and cubic-spline channels, as typed errors.
use serde::Deserialize;

use crate::error::{GlbCause, RigError};

const MAGIC: &[u8; 4] = b"glTF";
const JSON_CHUNK: u32 = 0x4E4F_534A;
const BINARY_CHUNK: u32 = 0x004E_4942;
const FLOAT: u32 = 5126;
const UNSIGNED_INT: u32 = 5125;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_BYTE: u32 = 5121;

/// The parts of a GLB file this crate reads.
pub(crate) struct Glb<'a> {
    pub(crate) document: Document,
    binary: &'a [u8],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Document {
    #[serde(default)]
    pub(crate) nodes: Vec<Node>,
    #[serde(default)]
    pub(crate) skins: Vec<Skin>,
    #[serde(default)]
    pub(crate) meshes: Vec<Mesh>,
    #[serde(default)]
    pub(crate) materials: Vec<Material>,
    #[serde(default)]
    pub(crate) textures: Vec<Texture>,
    #[serde(default)]
    pub(crate) images: Vec<Image>,
    #[serde(default)]
    pub(crate) animations: Vec<Animation>,
    #[serde(default)]
    accessors: Vec<Accessor>,
    #[serde(default)]
    buffer_views: Vec<BufferView>,
    #[serde(default)]
    buffers: Vec<Buffer>,
}

#[derive(Deserialize)]
pub(crate) struct Node {
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    pub(crate) children: Vec<usize>,
    pub(crate) translation: Option<[f32; 3]>,
    pub(crate) rotation: Option<[f32; 4]>,
    pub(crate) scale: Option<[f32; 3]>,
    pub(crate) matrix: Option<[f32; 16]>,
    pub(crate) mesh: Option<usize>,
    pub(crate) skin: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Skin {
    pub(crate) joints: Vec<usize>,
    pub(crate) inverse_bind_matrices: Option<usize>,
}

#[derive(Deserialize)]
pub(crate) struct Mesh {
    pub(crate) primitives: Vec<Primitive>,
}

#[derive(Deserialize)]
pub(crate) struct Primitive {
    pub(crate) attributes: Attributes,
    pub(crate) indices: Option<usize>,
    pub(crate) material: Option<usize>,
    pub(crate) mode: Option<u32>,
}

#[derive(Deserialize)]
pub(crate) struct Attributes {
    #[serde(rename = "POSITION")]
    pub(crate) position: Option<usize>,
    #[serde(rename = "NORMAL")]
    pub(crate) normal: Option<usize>,
    #[serde(rename = "TANGENT")]
    pub(crate) tangent: Option<usize>,
    #[serde(rename = "TEXCOORD_0")]
    pub(crate) texcoord: Option<usize>,
    #[serde(rename = "JOINTS_0")]
    pub(crate) joints: Option<usize>,
    #[serde(rename = "WEIGHTS_0")]
    pub(crate) weights: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Material {
    pub(crate) pbr_metallic_roughness: Option<Pbr>,
    pub(crate) normal_texture: Option<TextureReference>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pbr {
    pub(crate) base_color_texture: Option<TextureReference>,
    pub(crate) base_color_factor: Option<[f32; 4]>,
    pub(crate) metallic_roughness_texture: Option<TextureReference>,
}

#[derive(Deserialize)]
pub(crate) struct TextureReference {
    pub(crate) index: usize,
}

#[derive(Deserialize)]
pub(crate) struct Texture {
    pub(crate) source: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Image {
    pub(crate) buffer_view: Option<usize>,
    pub(crate) mime_type: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Animation {
    pub(crate) channels: Vec<Channel>,
    pub(crate) samplers: Vec<AnimationSampler>,
}

#[derive(Deserialize)]
pub(crate) struct Channel {
    pub(crate) sampler: usize,
    pub(crate) target: ChannelTarget,
}

#[derive(Deserialize)]
pub(crate) struct ChannelTarget {
    pub(crate) node: Option<usize>,
    pub(crate) path: String,
}

#[derive(Deserialize)]
pub(crate) struct AnimationSampler {
    pub(crate) input: usize,
    pub(crate) output: usize,
    #[serde(default)]
    pub(crate) interpolation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Accessor {
    buffer_view: Option<usize>,
    #[serde(default)]
    byte_offset: usize,
    component_type: u32,
    #[serde(default)]
    normalized: bool,
    count: usize,
    #[serde(rename = "type")]
    kind: String,
    sparse: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BufferView {
    buffer: usize,
    #[serde(default)]
    byte_offset: usize,
    byte_length: usize,
    byte_stride: Option<usize>,
}

#[derive(Deserialize)]
struct Buffer {
    uri: Option<String>,
}

fn invalid(cause: GlbCause) -> RigError {
    RigError::InvalidGlb { cause }
}

fn read_u32(bytes: &[u8], at: usize) -> Result<u32, RigError> {
    let word = bytes
        .get(at..at + 4)
        .ok_or_else(|| invalid(GlbCause::Truncated))?;
    Ok(u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
}

impl<'a> Glb<'a> {
    /// Reads the container and its JSON; the binary chunk stays borrowed.
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Self, RigError> {
        if bytes.get(0..4) != Some(MAGIC.as_slice()) {
            return Err(invalid(GlbCause::NotGlb));
        }
        if read_u32(bytes, 4)? != 2 {
            return Err(invalid(GlbCause::UnsupportedVersion));
        }
        let mut at = 12;
        let mut json = None;
        let mut binary: &[u8] = &[];
        while at + 8 <= bytes.len() {
            let length = read_u32(bytes, at)? as usize;
            let kind = read_u32(bytes, at + 4)?;
            let chunk = bytes
                .get(at + 8..at + 8 + length)
                .ok_or_else(|| invalid(GlbCause::Truncated))?;
            match kind {
                JSON_CHUNK => json = Some(chunk),
                BINARY_CHUNK => binary = chunk,
                _ => {}
            }
            at += 8 + length;
        }
        let json = json.ok_or_else(|| invalid(GlbCause::Truncated))?;
        let document: Document = serde_json::from_slice(json).map_err(|error| {
            invalid(GlbCause::UnreadableJson {
                line: error.line(),
                column: error.column(),
            })
        })?;
        if document.buffers.iter().any(|buffer| buffer.uri.is_some()) {
            return Err(invalid(GlbCause::ExternalBuffer));
        }
        Ok(Self { document, binary })
    }

    fn view_bytes(&self, view: usize) -> Result<(&'a [u8], Option<usize>), RigError> {
        let view = self
            .document
            .buffer_views
            .get(view)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
        if view.buffer != 0 {
            return Err(invalid(GlbCause::ExternalBuffer));
        }
        let bytes = self
            .binary
            .get(view.byte_offset..view.byte_offset + view.byte_length)
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
        Ok((bytes, view.byte_stride))
    }

    /// The bytes of buffer view `view` (an embedded picture).
    pub(crate) fn view(&self, view: usize) -> Result<&'a [u8], RigError> {
        self.view_bytes(view).map(|(bytes, _)| bytes)
    }

    /// Accessor `index` as `WIDTH`-wide rows, each component read by `read` from its type and
    /// bytes.
    fn rows<const WIDTH: usize, T: Copy + Default>(
        &self,
        index: usize,
        read: impl Fn(&Accessor, &[u8]) -> T,
    ) -> Result<Vec<[T; WIDTH]>, RigError> {
        let accessor = self
            .document
            .accessors
            .get(index)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
        if accessor.sparse.is_some() {
            return Err(invalid(GlbCause::UnsupportedAccessor));
        }
        let width = match accessor.kind.as_str() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => return Err(invalid(GlbCause::UnsupportedAccessor)),
        };
        let size = match accessor.component_type {
            FLOAT | UNSIGNED_INT => 4,
            UNSIGNED_SHORT => 2,
            UNSIGNED_BYTE => 1,
            _ => return Err(invalid(GlbCause::UnsupportedAccessor)),
        };
        if width != WIDTH {
            return Err(invalid(GlbCause::UnsupportedAccessor));
        }
        let Some(view) = accessor.buffer_view else {
            // No view: every element is zero (glTF 2.0, 3.6.2.1).
            return Ok(vec![[T::default(); WIDTH]; accessor.count]);
        };
        let (bytes, stride) = self.view_bytes(view)?;
        let element = size * WIDTH;
        let stride = stride.unwrap_or(element);
        let mut rows = Vec::with_capacity(accessor.count);
        for row in 0..accessor.count {
            let start = accessor.byte_offset + row * stride;
            let data = bytes
                .get(start..start + element)
                .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
            rows.push(std::array::from_fn(|component| {
                read(accessor, &data[component * size..(component + 1) * size])
            }));
        }
        Ok(rows)
    }

    /// Accessor `index` as `WIDTH`-wide rows of floats; integer components read as 0..1 when the
    /// accessor is normalised, else as their values.
    pub(crate) fn floats<const WIDTH: usize>(
        &self,
        index: usize,
    ) -> Result<Vec<[f32; WIDTH]>, RigError> {
        self.rows(index, |accessor, bytes| {
            let value = match bytes {
                [a, b, c, d] if accessor.component_type == FLOAT => {
                    f32::from_le_bytes([*a, *b, *c, *d])
                }
                [a, b, c, d] => u32::from_le_bytes([*a, *b, *c, *d]) as f32,
                [a, b] => f32::from(u16::from_le_bytes([*a, *b])),
                [a] => f32::from(*a),
                _ => 0.0,
            };
            match (accessor.normalized, bytes.len()) {
                (true, 2) => value / 65535.0,
                (true, 1) => value / 255.0,
                _ => value,
            }
        })
    }

    /// Accessor `index` as unsigned integers (indices, joint numbers), one per component.
    pub(crate) fn integers<const WIDTH: usize>(
        &self,
        index: usize,
    ) -> Result<Vec<[u32; WIDTH]>, RigError> {
        let accessor = self
            .document
            .accessors
            .get(index)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
        if accessor.normalized || accessor.component_type == FLOAT {
            return Err(invalid(GlbCause::UnsupportedAccessor));
        }
        self.rows(index, |_, bytes| match bytes {
            [a, b, c, d] => u32::from_le_bytes([*a, *b, *c, *d]),
            [a, b] => u32::from(u16::from_le_bytes([*a, *b])),
            [a] => u32::from(*a),
            _ => 0,
        })
    }
}

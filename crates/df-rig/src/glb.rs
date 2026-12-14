//! The binary glTF 2.0 container (GLB): a JSON chunk over serde_json and the binary chunk it
//! points into. Reads only what rigs need: nodes, skins, one skinned mesh, its base colour
//! picture and animations. The JSON shapes stay private; the rest of the crate sees our types.
//! It never follows an external `uri` (a rig is one self-contained file) and refuses sparse
//! accessors and cubic-spline channels, as typed errors.
use std::cell::Cell;
use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;

use crate::error::{GlbCause, RigError};
use crate::math::{Mat4, Quat, Transform, Vec3};

/// Default Y-axis facing turn in degrees (`-90°`), rotating `+X` forward to `+Z` forward.
pub const DEFAULT_FACING_TURN_DEGREES: f32 = -90.0;

const MAGIC: &[u8; 4] = b"glTF";
const JSON_CHUNK: u32 = 0x4E4F_534A;
const BINARY_CHUNK: u32 = 0x004E_4942;
pub(crate) const FLOAT: u32 = 5126;
pub(crate) const UNSIGNED_INT: u32 = 5125;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_BYTE: u32 = 5121;
/// Hard ceiling on elements in any single glTF accessor to prevent OOM on crafted files.
pub(crate) const MAX_ACCESSOR_COUNT: usize = 1_000_000;
/// Tighter element ceiling for viewless zero-filled accessors to curb amplification.
const MAX_VIEWLESS_ACCESSOR_COUNT: usize = 65_536;
/// Cumulative decoded byte budget across all accessor reads of one GLB (32 MiB).
const MAX_GLB_DECODED_BYTES: usize = 32 * 1024 * 1024;

/// The parts of a GLB file this crate reads.
pub(crate) struct Glb<'a> {
    pub(crate) document: Document,
    binary: &'a [u8],
    decoded_bytes: Cell<usize>,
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
    pub(crate) normal_texture: Option<NormalTextureReference>,
    pub(crate) occlusion_texture: Option<OcclusionTextureReference>,
    pub(crate) emissive_texture: Option<TextureReference>,
    pub(crate) emissive_factor: Option<[f32; 3]>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pbr {
    pub(crate) base_color_texture: Option<TextureReference>,
    pub(crate) base_color_factor: Option<[f32; 4]>,
    pub(crate) metallic_roughness_texture: Option<TextureReference>,
    pub(crate) metallic_factor: Option<f32>,
    pub(crate) roughness_factor: Option<f32>,
}

#[derive(Deserialize)]
pub(crate) struct TextureReference {
    pub(crate) index: usize,
}

#[derive(Deserialize)]
pub(crate) struct NormalTextureReference {
    pub(crate) index: usize,
    pub(crate) scale: Option<f32>,
}

#[derive(Deserialize)]
pub(crate) struct OcclusionTextureReference {
    pub(crate) index: usize,
    pub(crate) strength: Option<f32>,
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
    let end = at
        .checked_add(4)
        .ok_or_else(|| invalid(GlbCause::Truncated))?;
    let word = bytes
        .get(at..end)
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
        let mut at = 12usize;
        let mut json = None;
        let mut binary: &[u8] = &[];
        while let Some(header_end) = at.checked_add(8) {
            if header_end > bytes.len() {
                break;
            }
            let length =
                usize::try_from(read_u32(bytes, at)?).map_err(|_| invalid(GlbCause::Truncated))?;
            let kind_at = at
                .checked_add(4)
                .ok_or_else(|| invalid(GlbCause::Truncated))?;
            let kind = read_u32(bytes, kind_at)?;
            let chunk_end = header_end
                .checked_add(length)
                .ok_or_else(|| invalid(GlbCause::Truncated))?;
            let chunk = bytes
                .get(header_end..chunk_end)
                .ok_or_else(|| invalid(GlbCause::Truncated))?;
            match kind {
                JSON_CHUNK => json = Some(chunk),
                BINARY_CHUNK => binary = chunk,
                _ => {}
            }
            at = chunk_end;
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
        Ok(Self {
            document,
            binary,
            decoded_bytes: Cell::new(0),
        })
    }

    /// Declared element count of accessor `index`, without decoding or allocating its rows.
    pub(crate) fn accessor_count(&self, index: usize) -> Result<usize, RigError> {
        self.document
            .accessors
            .get(index)
            .map(|accessor| accessor.count)
            .ok_or_else(|| invalid(GlbCause::MissingPart))
    }

    fn reserve_decoded_bytes(&self, bytes: usize) -> Result<(), RigError> {
        let total = self
            .decoded_bytes
            .get()
            .checked_add(bytes)
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
        if total > MAX_GLB_DECODED_BYTES {
            return Err(invalid(GlbCause::OutOfRange));
        }
        self.decoded_bytes.set(total);
        Ok(())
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
        let end = view
            .byte_offset
            .checked_add(view.byte_length)
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
        let bytes = self
            .binary
            .get(view.byte_offset..end)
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
        let size: usize = match accessor.component_type {
            FLOAT | UNSIGNED_INT => 4,
            UNSIGNED_SHORT => 2,
            UNSIGNED_BYTE => 1,
            _ => return Err(invalid(GlbCause::UnsupportedAccessor)),
        };
        if width != WIDTH {
            return Err(invalid(GlbCause::UnsupportedAccessor));
        }
        if accessor.count > MAX_ACCESSOR_COUNT {
            return Err(invalid(GlbCause::OutOfRange));
        }
        let alloc_bytes = accessor
            .count
            .checked_mul(std::mem::size_of::<[T; WIDTH]>())
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
        let Some(view) = accessor.buffer_view else {
            if accessor.count > MAX_VIEWLESS_ACCESSOR_COUNT {
                return Err(invalid(GlbCause::OutOfRange));
            }
            self.reserve_decoded_bytes(alloc_bytes)?;
            // No view: every element is zero (glTF 2.0, 3.6.2.1).
            return Ok(vec![[T::default(); WIDTH]; accessor.count]);
        };
        let (bytes, stride) = self.view_bytes(view)?;
        let element = size
            .checked_mul(WIDTH)
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
        let stride = stride.unwrap_or(element);
        if stride < element {
            return Err(invalid(GlbCause::OutOfRange));
        }
        if accessor.count == 0 {
            if accessor.byte_offset > bytes.len() {
                return Err(invalid(GlbCause::OutOfRange));
            }
            return Ok(Vec::new());
        }
        let last_end = (accessor.count - 1)
            .checked_mul(stride)
            .and_then(|offset| accessor.byte_offset.checked_add(offset))
            .and_then(|start| start.checked_add(element))
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
        if last_end > bytes.len() {
            return Err(invalid(GlbCause::OutOfRange));
        }
        self.reserve_decoded_bytes(alloc_bytes)?;
        let mut rows = Vec::with_capacity(accessor.count);
        for row in 0..accessor.count {
            let start = row
                .checked_mul(stride)
                .and_then(|offset| accessor.byte_offset.checked_add(offset))
                .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
            let end = start
                .checked_add(element)
                .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
            let data = bytes
                .get(start..end)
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

struct UnpackedGlb {
    document: Value,
    binary: Option<Vec<u8>>,
    extra_chunks: Vec<(u32, Vec<u8>)>,
}

fn unpack_glb_chunks(bytes: &[u8]) -> Result<UnpackedGlb, RigError> {
    if bytes.get(0..4) != Some(MAGIC.as_slice()) {
        return Err(invalid(GlbCause::NotGlb));
    }
    if read_u32(bytes, 4)? != 2 {
        return Err(invalid(GlbCause::UnsupportedVersion));
    }
    let declared_length =
        usize::try_from(read_u32(bytes, 8)?).map_err(|_| invalid(GlbCause::Truncated))?;
    if declared_length < 12 || declared_length > bytes.len() {
        return Err(invalid(GlbCause::Truncated));
    }
    let bounded = bytes
        .get(..declared_length)
        .ok_or_else(|| invalid(GlbCause::Truncated))?;
    let mut at = 12usize;
    let mut json_chunk: Option<&[u8]> = None;
    let mut binary: Option<Vec<u8>> = None;
    let mut extra_chunks = Vec::new();
    let mut chunk_index = 0usize;
    while at < bounded.len() {
        let header_end = at
            .checked_add(8)
            .ok_or_else(|| invalid(GlbCause::Truncated))?;
        if header_end > bounded.len() {
            return Err(invalid(GlbCause::Truncated));
        }
        let length =
            usize::try_from(read_u32(bounded, at)?).map_err(|_| invalid(GlbCause::Truncated))?;
        let kind_at = at
            .checked_add(4)
            .ok_or_else(|| invalid(GlbCause::Truncated))?;
        let kind = read_u32(bounded, kind_at)?;
        let chunk_end = header_end
            .checked_add(length)
            .ok_or_else(|| invalid(GlbCause::Truncated))?;
        let chunk = bounded
            .get(header_end..chunk_end)
            .ok_or_else(|| invalid(GlbCause::Truncated))?;
        if chunk_index == 0 {
            if kind != JSON_CHUNK {
                return Err(invalid(GlbCause::Truncated));
            }
            json_chunk = Some(chunk);
        } else {
            match kind {
                JSON_CHUNK => return Err(invalid(GlbCause::Truncated)),
                BINARY_CHUNK => {
                    if binary.is_some() {
                        return Err(invalid(GlbCause::Truncated));
                    }
                    binary = Some(chunk.to_vec());
                }
                other => extra_chunks.push((other, chunk.to_vec())),
            }
        }
        at = chunk_end;
        chunk_index += 1;
    }
    let json_bytes = json_chunk.ok_or_else(|| invalid(GlbCause::Truncated))?;
    let document: Value = serde_json::from_slice(json_bytes).map_err(|error| {
        invalid(GlbCause::UnreadableJson {
            line: error.line(),
            column: error.column(),
        })
    })?;
    if !document.is_object() {
        return Err(invalid(GlbCause::UnreadableJson { line: 1, column: 1 }));
    }
    if document
        .get("buffers")
        .and_then(Value::as_array)
        .is_some_and(|buffers| buffers.iter().any(|buffer| buffer.get("uri").is_some()))
    {
        return Err(invalid(GlbCause::ExternalBuffer));
    }
    Ok(UnpackedGlb {
        document,
        binary,
        extra_chunks,
    })
}

fn pad_chunk(bytes: &mut Vec<u8>, pad_byte: u8) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(pad_byte);
    }
}

pub(crate) fn pack_glb_chunks(
    document: &Value,
    binary: Option<&[u8]>,
    extra_chunks: &[(u32, Vec<u8>)],
) -> Result<Vec<u8>, RigError> {
    let mut json_bytes = serde_json::to_vec(document).map_err(|_| invalid(GlbCause::OutOfRange))?;
    pad_chunk(&mut json_bytes, b' ');
    let json_len_u32 =
        u32::try_from(json_bytes.len()).map_err(|_| invalid(GlbCause::OutOfRange))?;

    let bin_bytes = binary.map(|slice| {
        let mut owned = slice.to_vec();
        pad_chunk(&mut owned, 0u8);
        owned
    });
    let bin_len_u32 = match &bin_bytes {
        Some(bytes) => Some(u32::try_from(bytes.len()).map_err(|_| invalid(GlbCause::OutOfRange))?),
        None => None,
    };

    let mut padded_extras = Vec::with_capacity(extra_chunks.len());
    for (kind, data) in extra_chunks {
        let mut owned = data.clone();
        pad_chunk(&mut owned, 0u8);
        let len_u32 = u32::try_from(owned.len()).map_err(|_| invalid(GlbCause::OutOfRange))?;
        padded_extras.push((*kind, len_u32, owned));
    }

    let mut total = 12usize
        .checked_add(8)
        .and_then(|value| value.checked_add(json_bytes.len()))
        .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
    if let Some(bytes) = &bin_bytes {
        total = total
            .checked_add(8)
            .and_then(|value| value.checked_add(bytes.len()))
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
    }
    for (_, _, data) in &padded_extras {
        total = total
            .checked_add(8)
            .and_then(|value| value.checked_add(data.len()))
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
    }
    let total_u32 = u32::try_from(total).map_err(|_| invalid(GlbCause::OutOfRange))?;

    let mut output = Vec::with_capacity(total);
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&2u32.to_le_bytes());
    output.extend_from_slice(&total_u32.to_le_bytes());
    output.extend_from_slice(&json_len_u32.to_le_bytes());
    output.extend_from_slice(&JSON_CHUNK.to_le_bytes());
    output.extend_from_slice(&json_bytes);
    if let (Some(len_u32), Some(bytes)) = (bin_len_u32, bin_bytes) {
        output.extend_from_slice(&len_u32.to_le_bytes());
        output.extend_from_slice(&BINARY_CHUNK.to_le_bytes());
        output.extend_from_slice(&bytes);
    }
    for (kind, len_u32, data) in padded_extras {
        output.extend_from_slice(&len_u32.to_le_bytes());
        output.extend_from_slice(&kind.to_le_bytes());
        output.extend_from_slice(&data);
    }
    debug_assert_eq!(output.len(), total);
    Ok(output)
}

fn json_usize(value: &Value) -> Result<usize, RigError> {
    let number = value
        .as_u64()
        .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
    usize::try_from(number).map_err(|_| invalid(GlbCause::OutOfRange))
}

fn json_f32_array<const N: usize>(value: &Value) -> Result<[f32; N], RigError> {
    let items = value
        .as_array()
        .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
    if items.len() != N {
        return Err(invalid(GlbCause::OutOfRange));
    }
    let mut out = [0.0f32; N];
    for (slot, item) in out.iter_mut().zip(items.iter()) {
        let number = item.as_f64().ok_or_else(|| invalid(GlbCause::OutOfRange))?;
        let scalar = number as f32;
        if !scalar.is_finite() {
            return Err(invalid(GlbCause::OutOfRange));
        }
        *slot = scalar;
    }
    Ok(out)
}

fn f32_slice_to_json(values: &[f32]) -> Result<Value, RigError> {
    let mut items = Vec::with_capacity(values.len());
    for &scalar in values {
        let number = serde_json::Number::from_f64(f64::from(scalar))
            .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
        items.push(Value::Number(number));
    }
    Ok(Value::Array(items))
}

/// Bakes a right-handed Y-axis rotation of `degrees` (`-90.0` aligns `+X` forward to `+Z`
/// forward) into every mesh primitive's float32 `POSITION`, `NORMAL`, and `TANGENT` vertex
/// accessors, updates `min`/`max` bounds, and repacks a strictly 4-byte-aligned GLB.
pub fn turn_glb_y(glb: &[u8], degrees: f32) -> Result<Vec<u8>, RigError> {
    if !degrees.is_finite() {
        return Err(invalid(GlbCause::OutOfRange));
    }
    let mut unpacked = unpack_glb_chunks(glb)?;
    let (sin, cos) = degrees.to_radians().sin_cos();

    let mut targets: Vec<(usize, bool, usize)> = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(meshes) = unpacked.document.get("meshes").and_then(Value::as_array) {
        for mesh in meshes {
            let Some(primitives) = mesh.get("primitives").and_then(Value::as_array) else {
                continue;
            };
            for primitive in primitives {
                let Some(attributes) = primitive.get("attributes").and_then(Value::as_object)
                else {
                    continue;
                };
                for (name, update_bounds, width) in [
                    ("POSITION", true, 3usize),
                    ("NORMAL", true, 3usize),
                    ("TANGENT", false, 4usize),
                ] {
                    let Some(index_value) = attributes.get(name) else {
                        continue;
                    };
                    let index = json_usize(index_value)?;
                    if seen.insert(index) {
                        targets.push((index, update_bounds, width));
                    }
                }
            }
        }
    }

    if !targets.is_empty() {
        let binary = unpacked
            .binary
            .as_mut()
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
        let view_specs: Vec<(usize, usize, usize, Option<usize>)> = unpacked
            .document
            .get("bufferViews")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?
            .iter()
            .map(|view| {
                let buffer = view.get("buffer").map_or(Ok(0usize), json_usize)?;
                let byte_offset = view.get("byteOffset").map_or(Ok(0usize), json_usize)?;
                let byte_length = view
                    .get("byteLength")
                    .ok_or_else(|| invalid(GlbCause::MissingPart))
                    .and_then(json_usize)?;
                let byte_stride = view.get("byteStride").map(json_usize).transpose()?;
                Ok((buffer, byte_offset, byte_length, byte_stride))
            })
            .collect::<Result<Vec<_>, RigError>>()?;

        let accessors = unpacked
            .document
            .get_mut("accessors")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;

        for (accessor_index, update_bounds, width) in targets {
            let accessor = accessors
                .get_mut(accessor_index)
                .and_then(Value::as_object_mut)
                .ok_or_else(|| invalid(GlbCause::MissingPart))?;
            if accessor.contains_key("sparse") {
                return Err(invalid(GlbCause::UnsupportedAccessor));
            }
            let component_type = accessor
                .get("componentType")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid(GlbCause::UnsupportedAccessor))?;
            let expected_kind = if width == 3 { "VEC3" } else { "VEC4" };
            let kind = accessor
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid(GlbCause::UnsupportedAccessor))?;
            if component_type != u64::from(FLOAT) || kind != expected_kind {
                return Err(invalid(GlbCause::UnsupportedAccessor));
            }
            let count = accessor
                .get("count")
                .ok_or_else(|| invalid(GlbCause::MissingPart))
                .and_then(json_usize)?;
            if count > MAX_ACCESSOR_COUNT {
                return Err(invalid(GlbCause::OutOfRange));
            }
            let Some(view_index_val) = accessor.get("bufferView") else {
                continue;
            };
            let view_index = json_usize(view_index_val)?;
            let &(buffer, view_offset, view_length, byte_stride) = view_specs
                .get(view_index)
                .ok_or_else(|| invalid(GlbCause::MissingPart))?;
            if buffer != 0 {
                return Err(invalid(GlbCause::ExternalBuffer));
            }
            let view_end = view_offset
                .checked_add(view_length)
                .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
            if view_end > binary.len() {
                return Err(invalid(GlbCause::OutOfRange));
            }
            let accessor_offset = accessor.get("byteOffset").map_or(Ok(0usize), json_usize)?;
            let element_bytes = width * 4;
            let stride = byte_stride.unwrap_or(element_bytes);
            if stride < element_bytes {
                return Err(invalid(GlbCause::OutOfRange));
            }
            if count == 0 {
                if accessor_offset > view_length {
                    return Err(invalid(GlbCause::OutOfRange));
                }
                continue;
            }
            let last_end = (count - 1)
                .checked_mul(stride)
                .and_then(|offset| accessor_offset.checked_add(offset))
                .and_then(|start| start.checked_add(element_bytes))
                .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
            if last_end > view_length {
                return Err(invalid(GlbCause::OutOfRange));
            }
            let base = view_offset
                .checked_add(accessor_offset)
                .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
            let mut min_xyz = [f32::INFINITY; 3];
            let mut max_xyz = [f32::NEG_INFINITY; 3];
            for row in 0..count {
                let row_start = base
                    .checked_add(row * stride)
                    .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
                let slice = binary
                    .get_mut(row_start..row_start + 12)
                    .ok_or_else(|| invalid(GlbCause::OutOfRange))?;
                let x = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
                let y = f32::from_le_bytes([slice[4], slice[5], slice[6], slice[7]]);
                let z = f32::from_le_bytes([slice[8], slice[9], slice[10], slice[11]]);
                let new_x = x * cos + z * sin;
                let new_z = -x * sin + z * cos;
                slice[0..4].copy_from_slice(&new_x.to_le_bytes());
                slice[8..12].copy_from_slice(&new_z.to_le_bytes());
                if update_bounds {
                    min_xyz[0] = min_xyz[0].min(new_x);
                    min_xyz[1] = min_xyz[1].min(y);
                    min_xyz[2] = min_xyz[2].min(new_z);
                    max_xyz[0] = max_xyz[0].max(new_x);
                    max_xyz[1] = max_xyz[1].max(y);
                    max_xyz[2] = max_xyz[2].max(new_z);
                }
            }
            if update_bounds {
                accessor.insert("min".to_owned(), f32_slice_to_json(&min_xyz)?);
                accessor.insert("max".to_owned(), f32_slice_to_json(&max_xyz)?);
            }
        }
    }

    pack_glb_chunks(
        &unpacked.document,
        unpacked.binary.as_deref(),
        &unpacked.extra_chunks,
    )
}

/// Applies a right-handed Y-axis rotation of `degrees` (`-90.0` aligns `+X` forward to `+Z`
/// forward) cleanly on the GLB's root scene nodes without mutating binary buffer bytes,
/// preserving binary chunks with strict 4-byte glTF alignment padding.
pub fn rotate_glb_root_nodes_y(glb: &[u8], degrees: f32) -> Result<Vec<u8>, RigError> {
    if !degrees.is_finite() {
        return Err(invalid(GlbCause::OutOfRange));
    }
    let turn_quat = Quat::from_axis_angle(Vec3::UP, degrees.to_radians());
    rewrite_glb_nodes(glb, Some(turn_quat), &[])
}

/// `glb` with `turn` (when given) applied on its root scene nodes and each node of `names`
/// given that name, its binary buffer untouched (`crate::conform_glb`).
pub(crate) fn rewrite_glb_nodes(
    glb: &[u8],
    turn: Option<Quat>,
    names: &[(usize, String)],
) -> Result<Vec<u8>, RigError> {
    let mut unpacked = unpack_glb_chunks(glb)?;
    let node_count = unpacked
        .document
        .get("nodes")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if node_count == 0 {
        return Err(invalid(GlbCause::MissingPart));
    }

    let mut root_indices = BTreeSet::new();
    if let Some(scenes) = unpacked.document.get("scenes").and_then(Value::as_array) {
        for scene in scenes {
            if let Some(scene_nodes) = scene.get("nodes").and_then(Value::as_array) {
                for node_val in scene_nodes {
                    let index = json_usize(node_val)?;
                    if index >= node_count {
                        return Err(invalid(GlbCause::MissingPart));
                    }
                    root_indices.insert(index);
                }
            }
        }
    }
    if root_indices.is_empty() {
        let mut has_parent = vec![false; node_count];
        if let Some(nodes) = unpacked.document.get("nodes").and_then(Value::as_array) {
            for node in nodes {
                if let Some(children) = node.get("children").and_then(Value::as_array) {
                    for child_val in children {
                        let child = json_usize(child_val)?;
                        let slot = has_parent
                            .get_mut(child)
                            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
                        *slot = true;
                    }
                }
            }
        }
        for (index, parented) in has_parent.into_iter().enumerate() {
            if !parented {
                root_indices.insert(index);
            }
        }
    }
    if root_indices.is_empty() {
        return Err(invalid(GlbCause::InvalidHierarchy));
    }

    let nodes = unpacked
        .document
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| invalid(GlbCause::MissingPart))?;

    for (index, name) in names {
        let node = nodes
            .get_mut(*index)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
        node.insert("name".to_owned(), Value::String(name.clone()));
    }
    let Some(turn_quat) = turn else {
        return pack_glb_chunks(
            &unpacked.document,
            unpacked.binary.as_deref(),
            &unpacked.extra_chunks,
        );
    };
    let turn_matrix = Transform {
        translation: Vec3::ZERO,
        rotation: turn_quat,
        scale: Vec3::ONE,
    }
    .matrix();

    for index in root_indices {
        let node = nodes
            .get_mut(index)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| invalid(GlbCause::MissingPart))?;
        if let Some(matrix_val) = node.get("matrix") {
            let existing = Mat4(json_f32_array::<16>(matrix_val)?);
            let rotated = turn_matrix * existing;
            node.insert("matrix".to_owned(), f32_slice_to_json(&rotated.0)?);
        } else {
            let existing_quat = match node.get("rotation") {
                Some(val) => Quat::from_array(json_f32_array::<4>(val)?),
                None => Quat::IDENTITY,
            };
            let combined = (turn_quat * existing_quat).normalized();
            node.insert(
                "rotation".to_owned(),
                f32_slice_to_json(&combined.to_array())?,
            );
            if let Some(trans_val) = node.get("translation") {
                let translation = Vec3::from_array(json_f32_array::<3>(trans_val)?);
                let rotated = turn_quat.rotate(translation);
                node.insert(
                    "translation".to_owned(),
                    f32_slice_to_json(&rotated.to_array())?,
                );
            }
        }
    }

    pack_glb_chunks(
        &unpacked.document,
        unpacked.binary.as_deref(),
        &unpacked.extra_chunks,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_glb(json: &str, binary: &[u8]) -> Vec<u8> {
        let mut json_bytes = json.as_bytes().to_vec();
        while !json_bytes.len().is_multiple_of(4) {
            json_bytes.push(b' ');
        }
        let mut bin_bytes = binary.to_vec();
        while !bin_bytes.len().is_multiple_of(4) {
            bin_bytes.push(0);
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&JSON_CHUNK.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&BINARY_CHUNK.to_le_bytes());
        out.extend_from_slice(&bin_bytes);
        out
    }

    #[test]
    fn parse_rejects_huge_chunk_length_without_overflow() {
        let mut glb = Vec::new();
        glb.extend_from_slice(MAGIC);
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&20u32.to_le_bytes());
        glb.extend_from_slice(&u32::MAX.to_le_bytes());
        glb.extend_from_slice(&JSON_CHUNK.to_le_bytes());
        assert_eq!(
            Glb::parse(&glb).err(),
            Some(RigError::InvalidGlb {
                cause: GlbCause::Truncated,
            })
        );
    }

    #[test]
    fn view_bytes_rejects_overflowing_offset_and_length() {
        let offset = usize::MAX - 4;
        let json = format!(
            concat!(
                r#"{{"buffers":[{{}}],"bufferViews":["#,
                r#"{{"buffer":0,"byteOffset":{offset},"byteLength":16}}]}}"#,
            ),
            offset = offset,
        );
        let raw = pack_glb(&json, &[0u8; 32]);
        let glb = Glb::parse(&raw).unwrap();
        assert_eq!(
            glb.view(0),
            Err(RigError::InvalidGlb {
                cause: GlbCause::OutOfRange,
            })
        );
    }

    #[test]
    fn rows_rejects_huge_accessor_count_and_overflow_without_allocating() {
        for count in [10_000_000usize, usize::MAX] {
            // Viewless zero-filled accessor must reject huge count before allocating.
            let viewless = format!(
                r#"{{"accessors":[{{"componentType":5126,"count":{count},"type":"VEC3"}}]}}"#
            );
            let raw = pack_glb(&viewless, &[]);
            let glb = Glb::parse(&raw).unwrap();
            assert_eq!(
                glb.floats::<3>(0),
                Err(RigError::InvalidGlb {
                    cause: GlbCause::OutOfRange,
                })
            );

            // Buffer-backed accessor on a tiny 16-byte buffer must reject before allocating.
            let backed = format!(
                concat!(
                    r#"{{"buffers":[{{}}],"bufferViews":[{{"buffer":0,"byteLength":16}}],"#,
                    r#""accessors":[{{"bufferView":0,"componentType":5126,"#,
                    r#""count":{count},"type":"VEC3"}}]}}"#,
                ),
                count = count
            );
            let raw = pack_glb(&backed, &[0u8; 16]);
            let glb = Glb::parse(&raw).unwrap();
            assert_eq!(
                glb.floats::<3>(0),
                Err(RigError::InvalidGlb {
                    cause: GlbCause::OutOfRange,
                })
            );
        }

        // Crafted accessor with count within MAX_ACCESSOR_COUNT but exceeding buffer bytes.
        let over_buffer = concat!(
            r#"{"buffers":[{}],"bufferViews":[{"buffer":0,"byteLength":12}],"#,
            r#""accessors":[{"bufferView":0,"componentType":5126,"count":500000,"type":"VEC3"}]}"#,
        );
        let raw = pack_glb(over_buffer, &[0u8; 12]);
        let glb = Glb::parse(&raw).unwrap();
        assert_eq!(
            glb.floats::<3>(0),
            Err(RigError::InvalidGlb {
                cause: GlbCause::OutOfRange,
            })
        );

        // Overflowing byteOffset + row * stride must fail cleanly.
        let overflow_stride = format!(
            concat!(
                r#"{{"buffers":[{{}}],"bufferViews":["#,
                r#"{{"buffer":0,"byteLength":16,"byteStride":{stride}}}],"#,
                r#""accessors":[{{"bufferView":0,"byteOffset":{offset},"componentType":5126,"#,
                r#""count":2,"type":"VEC3"}}]}}"#,
            ),
            stride = usize::MAX,
            offset = usize::MAX - 4,
        );
        let raw = pack_glb(&overflow_stride, &[0u8; 16]);
        let glb = Glb::parse(&raw).unwrap();
        assert_eq!(
            glb.floats::<3>(0),
            Err(RigError::InvalidGlb {
                cause: GlbCause::OutOfRange,
            })
        );
    }

    #[test]
    fn viewless_accessor_cap_and_cumulative_decoded_budget_prevent_amplification() {
        // Viewless accessor above MAX_VIEWLESS_ACCESSOR_COUNT is rejected immediately.
        let over_viewless = format!(
            r#"{{"accessors":[{{"componentType":5126,"count":{},"type":"SCALAR"}}]}}"#,
            MAX_VIEWLESS_ACCESSOR_COUNT + 1
        );
        let raw = pack_glb(&over_viewless, &[]);
        let glb = Glb::parse(&raw).unwrap();
        assert_eq!(
            glb.floats::<1>(0),
            Err(RigError::InvalidGlb {
                cause: GlbCause::OutOfRange,
            })
        );

        // Repeated reads of a 65,536-element viewless VEC4 (1 MiB each) fail once 32 MiB is hit.
        let at_cap = format!(
            r#"{{"accessors":[{{"componentType":5126,"count":{},"type":"VEC4"}}]}}"#,
            MAX_VIEWLESS_ACCESSOR_COUNT
        );
        let raw = pack_glb(&at_cap, &[]);
        let glb = Glb::parse(&raw).unwrap();
        for _ in 0..32 {
            assert!(glb.floats::<4>(0).is_ok());
        }
        assert_eq!(
            glb.floats::<4>(0),
            Err(RigError::InvalidGlb {
                cause: GlbCause::OutOfRange,
            })
        );
    }

    fn build_facing_test_glb(positions: &[[f32; 3]], normals: &[[f32; 3]]) -> Vec<u8> {
        let mut bin = Vec::new();
        for vertex in positions {
            for component in vertex {
                bin.extend_from_slice(&component.to_le_bytes());
            }
        }
        let normal_offset = bin.len();
        for normal in normals {
            for component in normal {
                bin.extend_from_slice(&component.to_le_bytes());
            }
        }
        // Add an unaligned trailing byte to ensure 4-byte padding is enforced by the packer.
        let unaligned_bin_len = bin.len();
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "HeroRoot", "mesh": 0, "translation": [1.0, 0.0, 0.0] }],
            "meshes": [{
                "primitives": [{
                    "attributes": { "POSITION": 0, "NORMAL": 1 }
                }]
            }],
            "accessors": [
                {
                    "bufferView": 0,
                    "componentType": FLOAT,
                    "count": positions.len(),
                    "type": "VEC3",
                    "min": [0.0, 0.0, 0.0],
                    "max": [1.0, 2.0, 0.0]
                },
                {
                    "bufferView": 1,
                    "componentType": FLOAT,
                    "count": normals.len(),
                    "type": "VEC3"
                }
            ],
            "bufferViews": [
                { "buffer": 0, "byteOffset": 0, "byteLength": normal_offset },
                {
                    "buffer": 0,
                    "byteOffset": normal_offset,
                    "byteLength": unaligned_bin_len - normal_offset
                }
            ],
            "buffers": [{ "byteLength": unaligned_bin_len }]
        });
        pack_glb(&json.to_string(), &bin)
    }

    fn assert_valid_aligned_glb_container(bytes: &[u8]) {
        assert!(bytes.len() >= 20);
        assert_eq!(&bytes[0..4], MAGIC);
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 2);
        let declared_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(declared_len, bytes.len());
        let mut cursor = 12usize;
        let mut chunk_count = 0usize;
        while cursor < bytes.len() {
            let chunk_len =
                u32::from_le_bytes(bytes[cursor..cursor + 4].try_into().unwrap()) as usize;
            let chunk_kind = u32::from_le_bytes(bytes[cursor + 4..cursor + 8].try_into().unwrap());
            assert_eq!(
                chunk_len % 4,
                0,
                "chunk {chunk_count} must be 4-byte aligned"
            );
            if chunk_count == 0 {
                assert_eq!(chunk_kind, JSON_CHUNK);
            }
            cursor += 8 + chunk_len;
            chunk_count += 1;
        }
        assert_eq!(cursor, bytes.len());
    }

    #[test]
    fn turn_glb_y_rotates_plus_x_vertices_and_normals_to_plus_z_and_updates_bounds() {
        let positions = [[1.0, 0.5, 0.0], [0.0, 2.0, 1.0]];
        let normals = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let raw = build_facing_test_glb(&positions, &normals);

        let turned = turn_glb_y(&raw, DEFAULT_FACING_TURN_DEGREES).unwrap();
        assert_valid_aligned_glb_container(&turned);

        let parsed = Glb::parse(&turned).unwrap();
        let turned_pos = parsed.floats::<3>(0).unwrap();
        let turned_nrm = parsed.floats::<3>(1).unwrap();

        // +X (1, 0.5, 0) rotated -90 deg around +Y becomes +Z (0, 0.5, 1).
        assert!((turned_pos[0][0] - 0.0).abs() < 1e-5);
        assert!((turned_pos[0][1] - 0.5).abs() < 1e-5);
        assert!((turned_pos[0][2] - 1.0).abs() < 1e-5);
        // +Z (0, 2.0, 1) rotated -90 deg around +Y becomes -X (-1, 2.0, 0).
        assert!((turned_pos[1][0] - (-1.0)).abs() < 1e-5);
        assert!((turned_pos[1][1] - 2.0).abs() < 1e-5);
        assert!((turned_pos[1][2] - 0.0).abs() < 1e-5);

        // Normals match the exact rotation.
        assert!((turned_nrm[0][0] - 0.0).abs() < 1e-5);
        assert!((turned_nrm[0][2] - 1.0).abs() < 1e-5);
        assert!((turned_nrm[1][0] - (-1.0)).abs() < 1e-5);
        assert!((turned_nrm[1][2] - 0.0).abs() < 1e-5);

        // Verify updated min/max bounds in the JSON chunk.
        let unpacked = unpack_glb_chunks(&turned).unwrap();
        let min_bounds = unpacked.document["accessors"][0]["min"].as_array().unwrap();
        let max_bounds = unpacked.document["accessors"][0]["max"].as_array().unwrap();
        assert!((min_bounds[0].as_f64().unwrap() - (-1.0)).abs() < 1e-5);
        assert!((max_bounds[2].as_f64().unwrap() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn rotate_glb_root_nodes_y_applies_minus_90_orientation_and_preserves_bin_chunk() {
        let positions = [[1.0, 0.0, 0.0]];
        let normals = [[1.0, 0.0, 0.0]];
        let raw = build_facing_test_glb(&positions, &normals);
        let original_bin = unpack_glb_chunks(&raw).unwrap().binary.unwrap();

        let rotated = rotate_glb_root_nodes_y(&raw, DEFAULT_FACING_TURN_DEGREES).unwrap();
        assert_valid_aligned_glb_container(&rotated);

        let unpacked = unpack_glb_chunks(&rotated).unwrap();
        // Binary buffer chunk is preserved verbatim with 4-byte alignment.
        assert_eq!(unpacked.binary.unwrap(), original_bin);

        // Root node carries the -90 deg Y quaternion and rotated translation (+X -> +Z).
        let node = &unpacked.document["nodes"][0];
        let rot = json_f32_array::<4>(&node["rotation"]).unwrap();
        let quat = Quat::from_array(rot);
        let forward = quat.rotate(Vec3::new(1.0, 0.0, 0.0));
        assert!((forward.x - 0.0).abs() < 1e-5);
        assert!((forward.y - 0.0).abs() < 1e-5);
        assert!((forward.z - 1.0).abs() < 1e-5);

        let trans = json_f32_array::<3>(&node["translation"]).unwrap();
        assert!((trans[0] - 0.0).abs() < 1e-5);
        assert!((trans[1] - 0.0).abs() < 1e-5);
        assert!((trans[2] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn rotate_glb_root_nodes_y_composes_with_matrix_nodes_and_rejects_invalid_inputs() {
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [{
                "name": "MatrixRoot",
                "matrix": [
                    1.0, 0.0, 0.0, 0.0,
                    0.0, 1.0, 0.0, 0.0,
                    0.0, 0.0, 1.0, 0.0,
                    2.0, 0.0, 0.0, 1.0
                ]
            }]
        });
        // Unaligned 3-byte binary payload tests strict 4-byte padding in the repacker.
        let mut raw = Vec::new();
        let mut json_bytes = json.to_string().into_bytes();
        pad_chunk(&mut json_bytes, b' ');
        let bin_bytes = vec![1u8, 2u8, 3u8, 0u8];
        let total = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
        raw.extend_from_slice(MAGIC);
        raw.extend_from_slice(&2u32.to_le_bytes());
        raw.extend_from_slice(&(total as u32).to_le_bytes());
        raw.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        raw.extend_from_slice(&JSON_CHUNK.to_le_bytes());
        raw.extend_from_slice(&json_bytes);
        raw.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
        raw.extend_from_slice(&BINARY_CHUNK.to_le_bytes());
        raw.extend_from_slice(&bin_bytes);

        let rotated = rotate_glb_root_nodes_y(&raw, DEFAULT_FACING_TURN_DEGREES).unwrap();
        assert_valid_aligned_glb_container(&rotated);
        let unpacked = unpack_glb_chunks(&rotated).unwrap();
        let matrix = Mat4(json_f32_array::<16>(&unpacked.document["nodes"][0]["matrix"]).unwrap());
        let moved = matrix.transform_point(Vec3::ZERO);
        assert!((moved.x - 0.0).abs() < 1e-5);
        assert!((moved.z - 2.0).abs() < 1e-5);

        assert_eq!(
            turn_glb_y(b"not-a-glb", DEFAULT_FACING_TURN_DEGREES),
            Err(RigError::InvalidGlb {
                cause: GlbCause::NotGlb,
            })
        );
        assert_eq!(
            rotate_glb_root_nodes_y(&raw, f32::NAN),
            Err(RigError::InvalidGlb {
                cause: GlbCause::OutOfRange,
            })
        );
    }
}

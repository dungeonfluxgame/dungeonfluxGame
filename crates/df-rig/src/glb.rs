//! The binary glTF 2.0 container (GLB): a JSON chunk over serde_json and the binary chunk it
//! points into. Reads only what rigs need: nodes, skins, one skinned mesh, its base colour
//! picture and animations. The JSON shapes stay private; the rest of the crate sees our types.
//! It never follows an external `uri` (a rig is one self-contained file) and refuses sparse
//! accessors and cubic-spline channels, as typed errors.
use std::cell::Cell;

use serde::Deserialize;

use crate::error::{GlbCause, RigError};

const MAGIC: &[u8; 4] = b"glTF";
const JSON_CHUNK: u32 = 0x4E4F_534A;
const BINARY_CHUNK: u32 = 0x004E_4942;
const FLOAT: u32 = 5126;
const UNSIGNED_INT: u32 = 5125;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_BYTE: u32 = 5121;
/// Hard ceiling on elements in any single glTF accessor to prevent OOM on crafted files.
const MAX_ACCESSOR_COUNT: usize = 1_000_000;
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
}

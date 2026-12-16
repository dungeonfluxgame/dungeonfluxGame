//! Packed WebGPU NeDO weight binary header constants and loader.

/// Header magic for `assets/battle/cloth/nedo-2026-12-08.bin`.
pub const NEDO_WEIGHT_MAGIC: [u8; 4] = *b"NEDO";
/// Expected binary format version.
pub const NEDO_WEIGHT_VERSION: u32 = 2;
/// Expected NeDO hidden width (`width = 96, depth = 1`).
pub const NEDO_WIDTH: u32 = 96;
/// Expected number of `u32` words in the coalesced GPU weight payload.
pub const NEDO_BODY_U32_COUNT: usize = 57_320;

/// Validated NeDO WebGPU weight payload ready for direct upload into a `STORAGE` buffer.
#[derive(Debug, Clone)]
pub struct NedoWeights {
    pub width: u32,
    pub depth: u32,
    pub initial_scale: f32,
    pub norm_eps: f32,
    /// Raw little-endian byte slice of length `NEDO_BODY_U32_COUNT * 4`.
    pub gpu_bytes: Vec<u8>,
}

impl NedoWeights {
    /// Parses and validates a binary produced by `development/nedo-convert.py`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 32 {
            return Err("NeDO weights truncated before 32-byte header".to_owned());
        }
        if bytes[0..4] != NEDO_WEIGHT_MAGIC {
            return Err("NeDO weights missing NEDO magic header".to_owned());
        }
        let rd_u32 = |off: usize| -> u32 {
            u32::from_le_bytes(bytes[off..off + 4].try_into().expect("4 bytes"))
        };
        let rd_f32 = |off: usize| -> f32 { f32::from_bits(rd_u32(off)) };
        let version = rd_u32(4);
        let width = rd_u32(8);
        let depth = rd_u32(12);
        let initial_scale = rd_f32(16);
        let norm_eps = rd_f32(20);
        let body_u32 = rd_u32(24) as usize;
        if version != NEDO_WEIGHT_VERSION {
            return Err(format!("Unsupported NeDO weight version {version}"));
        }
        if width != NEDO_WIDTH || depth != 1 {
            return Err(format!(
                "Unsupported NeDO architecture width={width} depth={depth}"
            ));
        }
        if body_u32 != NEDO_BODY_U32_COUNT {
            return Err(format!(
                "Unexpected NeDO weight count: got {body_u32}, expected {NEDO_BODY_U32_COUNT}"
            ));
        }
        let expected_len = 32 + body_u32 * 4;
        if bytes.len() != expected_len {
            return Err(format!(
                "NeDO weights byte length mismatch: got {}, expected {expected_len}",
                bytes.len()
            ));
        }
        if !initial_scale.is_finite() || initial_scale <= 0.0 || !norm_eps.is_finite() {
            return Err("NeDO weights contain invalid header floats".to_owned());
        }
        Ok(Self {
            width,
            depth,
            initial_scale,
            norm_eps,
            gpu_bytes: bytes[32..].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_nedo_weights_binary_parses_cleanly() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/battle/cloth/nedo-2026-12-08.bin"
        );
        let bytes = std::fs::read(path).expect("nedo-2026-12-08.bin exists");
        let weights = NedoWeights::from_bytes(&bytes).expect("valid NeDO binary");
        assert_eq!(weights.width, 96);
        assert_eq!(weights.depth, 1);
        assert_eq!(weights.gpu_bytes.len(), NEDO_BODY_U32_COUNT * 4);
    }
}

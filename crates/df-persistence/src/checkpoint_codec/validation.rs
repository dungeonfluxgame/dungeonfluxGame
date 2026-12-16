use df_model::checkpoint::CheckpointPins;
use df_types::BuildRevision;

use super::wire::{CodecError, MAGIC, STORAGE_CODEC_VERSION, TACTICAL_CODEC_VERSION};

// PostgreSQL metadata describes this private byte format, not the canonical
// model schema. Refuse legacy/mismatched metadata before decoding any payload.
pub(crate) fn validate_storage_format(
    version: i32,
    magic: &[u8; 4],
    document: &[u8],
) -> Result<(), CodecError> {
    let header = document.get(..6).ok_or(CodecError::Truncated)?;
    let encoded = i32::from(u16::from_be_bytes([header[4], header[5]]));
    if version != encoded
        || header.get(..4) != Some(magic.as_slice())
        || !(encoded == STORAGE_CODEC_VERSION
            || (magic == b"DFCP" && encoded == i32::from(TACTICAL_CODEC_VERSION)))
    {
        return Err(CodecError::UnsupportedCodec);
    }
    Ok(())
}

pub(crate) fn checkpoint_storage_version(document: &[u8]) -> Result<i32, CodecError> {
    let header = document.get(..6).ok_or(CodecError::Truncated)?;
    let version = i32::from(u16::from_be_bytes([header[4], header[5]]));
    validate_storage_format(version, MAGIC, document)?;
    Ok(version)
}

/// Diagnostic capacity of admitted pins, including actual owned label capacities.
pub(crate) fn pins_retained_heap_bytes(pins: &CheckpointPins) -> Option<usize> {
    let mut total = 0_usize;
    for label in [
        &pins.rules.ruleset,
        &pins.rules.catalog,
        &pins.rules.source_manifest,
        &pins.rules.handler,
        &pins.content.content,
        &pins.content.package,
    ] {
        total = total.checked_add(label.retained_heap_bytes())?;
    }
    for kind in [
        BuildRevision::Source,
        BuildRevision::Native,
        BuildRevision::Wasm,
        BuildRevision::Configuration,
        BuildRevision::Content,
    ] {
        total = total.checked_add(pins.build.revision(kind).retained_heap_bytes())?;
    }
    Some(total)
}

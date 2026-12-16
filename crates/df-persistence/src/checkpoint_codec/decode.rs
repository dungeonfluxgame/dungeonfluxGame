use std::mem::size_of;

use df_model::checkpoint::{
    AcceptedDecision, AssetReference, Basis, CHECKPOINT_SCHEMA, Checkpoint, CheckpointError,
    CheckpointLimits, CheckpointPins, GameState, ReferenceInventory, TacticalSnapshot,
};
use df_types::{BuildRevision, OperationId, RevisionLabel, SessionId};

use super::wire::{
    CODEC_VERSION, CodecError, CodecLimits, Decoder, MAGIC, TACTICAL_CODEC_VERSION, Wire,
};

fn read_checkpoint_header(
    input: &mut Decoder<'_>,
) -> Result<(u16, u16, Basis, CheckpointPins), CodecError> {
    if input.take(MAGIC.len())? != MAGIC {
        return Err(CodecError::UnsupportedCodec);
    }
    let version = u16::read(input)?;
    if ![CODEC_VERSION, TACTICAL_CODEC_VERSION].contains(&version) {
        return Err(CodecError::UnsupportedCodec);
    }
    let schema = u16::read(input)?;
    if schema != CHECKPOINT_SCHEMA {
        return Err(CodecError::Checkpoint(CheckpointError::UnsupportedSchema));
    }
    let basis = Basis::read(input)?;
    let decoded_pins = CheckpointPins::read(input)?;
    Ok((version, schema, basis, decoded_pins))
}

/// Row keys/pins are trusted selected recovery basis; checkpoint bytes cannot supply authority.
pub(crate) fn decode_checkpoint(
    bytes: &[u8],
    expected: Basis,
    pins: &CheckpointPins,
    inventory: ReferenceInventory<'_>,
    checkpoint_limits: CheckpointLimits,
    codec_limits: CodecLimits,
) -> Result<Checkpoint, CodecError> {
    decode_checkpoint_with_recovery(
        bytes,
        expected,
        pins,
        inventory,
        checkpoint_limits,
        codec_limits,
        None,
    )
}

pub(crate) fn decode_checkpoint_with_recovery(
    bytes: &[u8],
    expected: Basis,
    pins: &CheckpointPins,
    inventory: ReferenceInventory<'_>,
    checkpoint_limits: CheckpointLimits,
    codec_limits: CodecLimits,
    recovery: Option<&crate::decision_adapter::RecoverySource>,
) -> Result<Checkpoint, CodecError> {
    let limits = codec_limits.validate()?;
    let mut input = Decoder::from_validated(bytes, limits)?;
    let (version, schema, basis, decoded_pins) = read_checkpoint_header(&mut input)?;
    let mut state = GameState::read(&mut input)?;
    if version == TACTICAL_CODEC_VERSION {
        let snapshots = Vec::<Option<TacticalSnapshot>>::read(&mut input)?;
        if snapshots.len() != state.encounters.len() || snapshots.iter().all(Option::is_none) {
            return Err(CodecError::InvalidValue);
        }
        for (encounter, snapshot) in state.encounters.iter_mut().zip(snapshots) {
            encounter.tactical = snapshot;
        }
    }
    if input.offset != bytes.len() {
        return Err(CodecError::TrailingBytes);
    }
    let resolved_resources = recovery
        .and_then(|source| source.resource_resolver)
        .map(|resolve| resolve(&state))
        .transpose()
        .map_err(CodecError::ResourceResolution)?;
    let resolved_assets = recovery
        .and_then(|source| source.asset_resolver)
        .map(|resolve| resolve(&state))
        .transpose()
        .map_err(CodecError::AssetResolution)?;
    if resolved_assets.as_ref().is_some_and(|assets| {
        assets.len() > checkpoint_limits.maximum_records
            || assets.len() > limits.maximum_collection_items
            || assets
                .iter()
                .try_fold(0_usize, |retained, asset| {
                    retained
                        .checked_add(size_of::<AssetReference>())?
                        .checked_add(asset.key.retained_heap_bytes())
                })
                .is_none_or(|retained| retained > limits.maximum_allocated_bytes)
    }) {
        return Err(CodecError::Capacity);
    }
    let inventory = ReferenceInventory {
        resources: resolved_resources.as_deref().unwrap_or(inventory.resources),
        assets: resolved_assets.as_deref().unwrap_or(inventory.assets),
        ..inventory
    };
    let checkpoint = Checkpoint::new(
        schema,
        basis,
        decoded_pins,
        state,
        inventory,
        checkpoint_limits,
    )
    .map_err(CodecError::Checkpoint)?;
    checkpoint
        .validate_resume(expected, pins)
        .map_err(CodecError::Checkpoint)?;
    Ok(checkpoint)
}

/// Read bounded header provenance for refusal diagnostics only. This never admits state;
/// recovery still decodes the complete envelope with trusted pins and inventory.
pub(crate) fn decode_checkpoint_configuration(
    bytes: &[u8],
    codec_limits: CodecLimits,
) -> Result<RevisionLabel, CodecError> {
    decode_checkpoint_pins(bytes, codec_limits)
        .map(|pins| pins.build.revision(BuildRevision::Configuration).clone())
}

/// The pins a stored document was written under, read from its header for refusal
/// diagnostics only (see `decode_checkpoint_configuration`).
pub(crate) fn decode_checkpoint_pins(
    bytes: &[u8],
    codec_limits: CodecLimits,
) -> Result<CheckpointPins, CodecError> {
    let mut input = Decoder::new(bytes, codec_limits)?;
    let (_, _, _, pins) = read_checkpoint_header(&mut input)?;
    Ok(pins)
}

pub(super) fn decode_record<T: Wire>(
    magic: &[u8; 4],
    bytes: &[u8],
    limits: CodecLimits,
) -> Result<T, CodecError> {
    let mut input = Decoder::new(bytes, limits)?;
    if input.take(magic.len())? != magic || u16::read(&mut input)? != CODEC_VERSION {
        return Err(CodecError::UnsupportedCodec);
    }
    let value = T::read(&mut input)?;
    if input.offset != bytes.len() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(value)
}

pub(crate) fn decode_receipt(
    bytes: &[u8],
    expected_session: SessionId,
    expected_operation: OperationId,
    maximum_receipt_bytes: usize,
    limits: CodecLimits,
) -> Result<df_session::submission::DecisionReceipt, CodecError> {
    let (basis, decision): (Basis, AcceptedDecision) = decode_record(b"DFRC", bytes, limits)?;
    if basis.session != expected_session || decision.operation != expected_operation {
        return Err(CodecError::InvalidValue);
    }
    df_session::submission::DecisionReceipt::new(basis, decision, maximum_receipt_bytes)
        .map_err(|_| CodecError::InvalidValue)
}

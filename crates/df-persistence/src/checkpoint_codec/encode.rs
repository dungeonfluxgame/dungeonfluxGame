use df_model::checkpoint::{Checkpoint, DurableIntent, GameFact};

use super::wire::{
    CODEC_VERSION, CodecError, CodecLimits, Encoder, MAGIC, TACTICAL_CODEC_VERSION, Wire,
};

fn encode_with_header(
    magic: &[u8; 4],
    version: u16,
    limits: CodecLimits,
    write_body: impl FnOnce(&mut Encoder) -> Result<(), CodecError>,
) -> Result<Vec<u8>, CodecError> {
    let mut output = Encoder::new(limits)?;
    output.put(magic)?;
    version.write(&mut output)?;
    write_body(&mut output)?;
    Ok(output.bytes)
}

fn encode_record<T: Wire>(
    magic: &[u8; 4],
    value: &T,
    limits: CodecLimits,
) -> Result<Vec<u8>, CodecError> {
    encode_with_header(magic, CODEC_VERSION, limits, |output| value.write(output))
}

pub(crate) fn encode_checkpoint(
    checkpoint: &Checkpoint,
    limits: CodecLimits,
) -> Result<Vec<u8>, CodecError> {
    let tactical = checkpoint
        .state()
        .encounters
        .iter()
        .any(|encounter| encounter.tactical.is_some());
    let version = if tactical {
        TACTICAL_CODEC_VERSION
    } else {
        CODEC_VERSION
    };
    encode_with_header(MAGIC, version, limits, |output| {
        checkpoint.schema().write(output)?;
        checkpoint.basis().write(output)?;
        checkpoint.pins().write(output)?;
        checkpoint.state().write(output)?;
        if tactical {
            let encounters = &checkpoint.state().encounters;
            output.write_collection(
                encounters.len(),
                encounters.iter().map(|encounter| &encounter.tactical),
            )?;
        }
        Ok(())
    })
}

pub(crate) fn encode_fact(fact: &GameFact, limits: CodecLimits) -> Result<Vec<u8>, CodecError> {
    encode_record(b"DFFA", fact, limits)
}

pub(crate) fn encode_intent(
    intent: &DurableIntent,
    limits: CodecLimits,
) -> Result<Vec<u8>, CodecError> {
    encode_record(b"DFIT", intent, limits)
}

pub(crate) fn encode_receipt(
    receipt: &df_session::submission::DecisionReceipt,
    limits: CodecLimits,
) -> Result<Vec<u8>, CodecError> {
    encode_with_header(b"DFRC", CODEC_VERSION, limits, |output| {
        receipt.basis().write(output)?;
        receipt.decision().write(output)
    })
}

mod decode;
mod encode;
mod records;
mod validation;
mod wire;

#[cfg(test)]
mod diagnostic_tests;
#[cfg(test)]
mod tests;

pub use wire::CodecLimits;

pub(crate) use decode::{
    decode_checkpoint, decode_checkpoint_configuration, decode_checkpoint_pins,
    decode_checkpoint_with_recovery, decode_receipt,
};
pub(crate) use encode::{encode_checkpoint, encode_fact, encode_intent, encode_receipt};
pub(crate) use validation::{
    checkpoint_storage_version, pins_retained_heap_bytes, validate_storage_format,
};
pub(crate) use wire::{CodecError, STORAGE_CODEC_VERSION};

//! Support inbox contracts and ports; provider effects and persistence stay with their owners.
#![forbid(unsafe_code)]

pub mod classification;
pub mod contracts;
#[cfg(feature = "fakes")]
pub mod fakes;
pub mod gmail;
pub mod ingest;
pub mod ports;

pub const RESERVED_SUPPORT_MIGRATION: u16 = 27;

//! The bytes of the store: digests, the `head`, `pins` and manifest files, and the engine payload.
//!
//! One strict decoder serves commit and open, so what the store writes is exactly what it will
//! accept. Strict means: unknown fields refused, a duplicate key refused (serde's derive does),
//! `segments` and `pins` strictly ascending, at most `MAXIMUM_SEGMENTS` and `MAXIMUM_PINS`, names
//! of `[a-z0-9_]{1,64}`, digests of 64 lowercase hex digits, a `format` other than 1 is
//! `Unsupported`, and a manifest has a parent exactly when its generation is above 1. A decoder
//! never trusts a digest: the caller compares it with the hash of the file it names.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::engine::limits::{MAXIMUM_PINS, MAXIMUM_SEGMENT_NAME_BYTES, MAXIMUM_SEGMENTS};
use crate::engine::report::CheckpointDocument;

use super::{CheckpointError, CommitId, CorruptCause, RestoreError, Segments};

/// The version of every file the store writes.
pub const FORMAT: u32 = 1;
/// The name of the segment that holds the engine's own checkpoint.
pub const ENGINE_SEGMENT: &str = "engine";

/// The SHA-256 of some bytes: the name of the file that holds them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest([u8; 32]);

impl Digest {
    /// The SHA-256 of `bytes`: the name a file of those bytes is stored under.
    pub fn of(bytes: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        Self::from_hasher(hasher)
    }

    pub(super) fn from_hasher(hasher: Sha256) -> Self {
        Self(hasher.finalize().into())
    }

    /// Parses exactly 64 lowercase hexadecimal digits.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 64 {
            return None;
        }
        let mut bytes = [0_u8; 32];
        for (index, pair) in text.as_bytes().chunks(2).enumerate() {
            let high = hex_value(pair[0])?;
            let low = hex_value(pair[1])?;
            bytes[index] = high << 4 | low;
        }
        Some(Self(bytes))
    }
}

fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Digest({self})")
    }
}

impl Serialize for Digest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("not 64 lowercase hex digits"))
    }
}

/// Whether `name` is a valid segment name: `[a-z0-9_]{1,64}`.
pub fn valid_segment_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAXIMUM_SEGMENT_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The `head` file: which manifest is current.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadFile {
    pub format: u32,
    pub generation: u64,
    pub commit: u64,
    pub manifest: Digest,
}

/// The manifest a manifest names as its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParentRef {
    pub generation: u64,
    pub manifest: Digest,
}

/// One manifest: a generation's commit, its parent and the digests of its segments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFile {
    pub format: u32,
    pub generation: u64,
    pub commit: u64,
    pub parent: Option<ParentRef>,
    pub segments: Vec<(String, Digest)>,
}

/// One pinned generation: kept until released, whatever the retention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinEntry {
    pub generation: u64,
    pub manifest: Digest,
    /// The head's generation when the pin was made.
    pub made_at: u64,
}

/// The `pins` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinsFile {
    pub format: u32,
    pub version: u64,
    pub pins: Vec<PinEntry>,
}

/// A decoded file the format refuses, as the error `open` and `load` report.
pub(super) fn refuse(cause: CorruptCause) -> RestoreError {
    RestoreError::Corrupt { cause }
}

#[derive(Deserialize)]
struct FormatProbe {
    format: u32,
}

/// Reads `format` first, so a file from a later version is `Unsupported` and not `Corrupt`.
fn probe(bytes: &[u8], malformed: CorruptCause) -> Result<(), RestoreError> {
    let probe: FormatProbe = serde_json::from_slice(bytes).map_err(|_| refuse(malformed))?;
    if probe.format == FORMAT {
        Ok(())
    } else {
        Err(RestoreError::Unsupported {
            format: probe.format,
        })
    }
}

pub fn decode_head(bytes: &[u8]) -> Result<HeadFile, RestoreError> {
    probe(bytes, CorruptCause::HeadMalformed)?;
    let head: HeadFile =
        serde_json::from_slice(bytes).map_err(|_| refuse(CorruptCause::HeadMalformed))?;
    // Generations start at 1: a head of generation 0 is no head.
    if head.generation == 0 {
        return Err(refuse(CorruptCause::HeadMalformed));
    }
    Ok(head)
}

pub fn decode_manifest(bytes: &[u8]) -> Result<ManifestFile, RestoreError> {
    let malformed = CorruptCause::ManifestMalformed;
    probe(bytes, malformed)?;
    let manifest: ManifestFile = serde_json::from_slice(bytes).map_err(|_| refuse(malformed))?;
    let ascending = manifest
        .segments
        .windows(2)
        .all(|pair| pair[0].0 < pair[1].0);
    let valid_names = manifest
        .segments
        .iter()
        .all(|(name, _)| valid_segment_name(name));
    if manifest.segments.len() > MAXIMUM_SEGMENTS
        || !ascending
        || !valid_names
        || manifest.generation == 0
        || manifest.parent.is_some() != (manifest.generation > 1)
        || manifest
            .parent
            .is_some_and(|parent| parent.generation.checked_add(1) != Some(manifest.generation))
    {
        return Err(refuse(malformed));
    }
    Ok(manifest)
}

pub fn decode_pins(bytes: &[u8]) -> Result<PinsFile, RestoreError> {
    let malformed = CorruptCause::PinsMalformed;
    probe(bytes, malformed)?;
    let pins: PinsFile = serde_json::from_slice(bytes).map_err(|_| refuse(malformed))?;
    let ascending = pins
        .pins
        .windows(2)
        .all(|pair| pair[0].generation < pair[1].generation);
    if pins.pins.len() > MAXIMUM_PINS
        || !ascending
        || pins.pins.iter().any(|pin| pin.generation == 0)
    {
        return Err(refuse(malformed));
    }
    Ok(pins)
}

/// The bytes of a file the store writes. The structures serialize without failing: they hold only
/// numbers, strings and digests.
pub fn encode<T: Serialize>(file: &T) -> Vec<u8> {
    serde_json::to_vec(file).unwrap_or_default()
}

/// The engine payload, version 1: `{"format":1,"commit":C,"document":...}`.
#[derive(Serialize)]
struct EnginePayload<'a> {
    format: u32,
    commit: u64,
    document: &'a CheckpointDocument,
}

/// The checkpoint document could not be written as an engine payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeError;

impl fmt::Display for EncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the checkpoint document cannot be written")
    }
}

impl std::error::Error for EncodeError {}

/// The bytes of the `engine` segment for `document` as commit `commit`.
pub fn encode_engine(
    commit: CommitId,
    document: &CheckpointDocument,
) -> Result<Vec<u8>, EncodeError> {
    serde_json::to_vec(&EnginePayload {
        format: FORMAT,
        commit: commit.get(),
        document,
    })
    .map_err(|_| EncodeError)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineEnvelope {
    format: u32,
    commit: u64,
    document: CheckpointDocument,
}

/// Checks that `bytes` are an engine payload of commit `commit`: the whole envelope and
/// `CheckpointDocument` read (independent of rebuilding a table from it, #1957), and the
/// envelope's commit and the dump's commit are the checkpoint's.
pub(super) fn check_engine(bytes: &[u8], commit: CommitId) -> Result<(), CheckpointError> {
    let envelope: EngineEnvelope =
        serde_json::from_slice(bytes).map_err(|_| CheckpointError::EngineUndecodable)?;
    if envelope.format != FORMAT {
        return Err(CheckpointError::EngineUndecodable);
    }
    if envelope.commit != commit.get() || envelope.document.dump.commit != commit.get() {
        return Err(CheckpointError::CommitMismatch);
    }
    Ok(())
}

/// Segments rebuilt from the bytes of the files a manifest names, in name order.
pub(super) fn segments_from(files: BTreeMap<String, Vec<u8>>) -> Segments {
    let mut segments = Segments::default();
    for (name, bytes) in files {
        segments.insert(name, bytes);
    }
    segments
}

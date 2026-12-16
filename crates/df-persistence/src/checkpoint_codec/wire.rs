use std::mem::size_of;

use df_model::checkpoint::{
    CheckpointError, ContentDigest, EffectId, EntityId, FactId, JobId, RecordId, ResolutionId,
    TimerId, WindowId,
};
use df_types::{
    BuildIdentity, BuildRevision, ClientBindingId, LocaleTag, MemberId, OperationId, RecoveryEpoch,
    RevisionLabel, RunId, SessionId, SessionRevision,
};

// Version 3 preserves persistent NPC identity, independent social axes, and obligation lineage.
// Versions 1 and 2 refuse rather than synthesizing missing canonical state.
pub(super) const CODEC_VERSION: u16 = 3;
pub(super) const TACTICAL_CODEC_VERSION: u16 = 4;
pub(crate) const STORAGE_CODEC_VERSION: i32 = CODEC_VERSION as i32;
pub(super) const MAGIC: &[u8; 4] = b"DFCP";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodecError {
    Capacity,
    Truncated,
    InvalidValue,
    UnsupportedCodec,
    TrailingBytes,
    Checkpoint(CheckpointError),
    ResourceResolution(df_session::submission::RepositoryError),
    AssetResolution(df_session::submission::RepositoryError),
}

pub(super) fn budget_failure(budget: &'static str, actual: usize, limit: usize) -> CodecError {
    df_observe::record_audit_line(
        "persistence.checkpoint_budget",
        format!("CHECKPOINT capacity_refused budget={budget} actual={actual} limit={limit}"),
    );
    df_session::submission::note_refusal_diagnostic(
        "checkpoint-codec-budget",
        format!("Capacity budget={budget} actual={actual} limit={limit}"),
    );
    CodecError::Capacity
}

/// Every allocation and collection is bounded before reading storage-controlled lengths.
#[derive(Clone, Copy)]
pub struct CodecLimits {
    pub maximum_document_bytes: usize,
    pub maximum_allocated_bytes: usize,
    pub maximum_collection_items: usize,
    pub maximum_text_bytes: usize,
}

impl CodecLimits {
    pub(crate) fn validate(self) -> Result<Self, CodecError> {
        for (budget, limit) in [
            ("document_bytes", self.maximum_document_bytes),
            ("allocation_bytes", self.maximum_allocated_bytes),
            ("collection_items", self.maximum_collection_items),
            ("text_bytes", self.maximum_text_bytes),
        ] {
            if limit == 0 {
                return Err(budget_failure(budget, 1, limit));
            }
        }
        Ok(self)
    }
}

pub(super) struct Encoder {
    pub(super) bytes: Vec<u8>,
    pub(super) maximum: usize,
    pub(super) allocation_remaining: usize,
    pub(super) allocation_limit: usize,
    pub(super) items_remaining: usize,
    pub(super) items_limit: usize,
    pub(super) maximum_text_bytes: usize,
}

impl Encoder {
    pub(super) fn new(limits: CodecLimits) -> Result<Self, CodecError> {
        let limits = limits.validate()?;
        Ok(Self {
            bytes: Vec::new(),
            maximum: limits.maximum_document_bytes,
            allocation_remaining: limits.maximum_allocated_bytes,
            allocation_limit: limits.maximum_allocated_bytes,
            items_remaining: limits.maximum_collection_items,
            items_limit: limits.maximum_collection_items,
            maximum_text_bytes: limits.maximum_text_bytes,
        })
    }

    pub(super) fn allocate(&mut self, count: usize) -> Result<(), CodecError> {
        self.allocation_remaining =
            self.allocation_remaining
                .checked_sub(count)
                .ok_or_else(|| {
                    budget_failure(
                        "allocation_bytes",
                        self.allocation_limit
                            .saturating_sub(self.allocation_remaining)
                            .saturating_add(count),
                        self.allocation_limit,
                    )
                })?;
        Ok(())
    }

    pub(super) fn put(&mut self, bytes: &[u8]) -> Result<(), CodecError> {
        let next = self
            .bytes
            .len()
            .checked_add(bytes.len())
            .ok_or(CodecError::Capacity)?;
        if next > self.maximum {
            return Err(budget_failure("document_bytes", next, self.maximum));
        }
        if next > self.bytes.capacity() {
            let target = self
                .bytes
                .capacity()
                .max(64)
                .checked_mul(2)
                .unwrap_or(self.maximum)
                .min(self.maximum)
                .max(next);
            self.bytes
                .try_reserve_exact(
                    target
                        .checked_sub(self.bytes.len())
                        .ok_or(CodecError::Capacity)?,
                )
                .map_err(|_| CodecError::Capacity)?;
            if self.bytes.capacity() > self.maximum {
                return Err(CodecError::Capacity);
            }
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    pub(super) fn write_collection<'a, T: Wire + 'a>(
        &mut self,
        len: usize,
        items: impl Iterator<Item = &'a T>,
    ) -> Result<(), CodecError> {
        self.items_remaining = self.items_remaining.checked_sub(len).ok_or_else(|| {
            budget_failure(
                "collection_items",
                self.items_limit
                    .saturating_sub(self.items_remaining)
                    .saturating_add(len),
                self.items_limit,
            )
        })?;
        self.allocate(
            len.checked_mul(size_of::<T>())
                .ok_or(CodecError::Capacity)?,
        )?;
        u32::try_from(len)
            .map_err(|_| CodecError::Capacity)?
            .write(self)?;
        for item in items {
            item.write(self)?;
        }
        Ok(())
    }
}

pub(super) struct Decoder<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) offset: usize,
    pub(super) allocation_remaining: usize,
    pub(super) allocation_limit: usize,
    pub(super) items_remaining: usize,
    pub(super) items_limit: usize,
    pub(super) maximum_text_bytes: usize,
}

impl<'a> Decoder<'a> {
    pub(super) fn from_validated(bytes: &'a [u8], limits: CodecLimits) -> Result<Self, CodecError> {
        if bytes.len() > limits.maximum_document_bytes {
            return Err(budget_failure(
                "document_bytes",
                bytes.len(),
                limits.maximum_document_bytes,
            ));
        }
        Ok(Self {
            bytes,
            offset: 0,
            allocation_remaining: limits.maximum_allocated_bytes,
            allocation_limit: limits.maximum_allocated_bytes,
            items_remaining: limits.maximum_collection_items,
            items_limit: limits.maximum_collection_items,
            maximum_text_bytes: limits.maximum_text_bytes,
        })
    }

    pub(super) fn new(bytes: &'a [u8], limits: CodecLimits) -> Result<Self, CodecError> {
        Self::from_validated(bytes, limits.validate()?)
    }

    pub(super) fn take(&mut self, count: usize) -> Result<&'a [u8], CodecError> {
        let end = self.offset.checked_add(count).ok_or(CodecError::Capacity)?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or(CodecError::Truncated)?;
        self.offset = end;
        Ok(bytes)
    }

    pub(super) fn allocate(&mut self, count: usize) -> Result<(), CodecError> {
        self.allocation_remaining =
            self.allocation_remaining
                .checked_sub(count)
                .ok_or_else(|| {
                    budget_failure(
                        "allocation_bytes",
                        self.allocation_limit
                            .saturating_sub(self.allocation_remaining)
                            .saturating_add(count),
                        self.allocation_limit,
                    )
                })?;
        Ok(())
    }
}

pub(super) trait Wire: Sized {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError>;
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError>;
}

macro_rules! integer_wire {
    ($($integer:ty),+ $(,)?) => {$(
        impl Wire for $integer {
            fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
                output.put(&self.to_be_bytes())
            }
            fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
                let bytes = input
                    .take(size_of::<Self>())?
                    .try_into()
                    .map_err(|_| CodecError::Truncated)?;
                Ok(Self::from_be_bytes(bytes))
            }
        }
    )+};
}
integer_wire!(u8, u16, u32, u64, i64);

impl Wire for bool {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        u8::from(*self).write(output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        match u8::read(input)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(CodecError::InvalidValue),
        }
    }
}

impl<const N: usize> Wire for [u8; N] {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        output.put(self)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        input.take(N)?.try_into().map_err(|_| CodecError::Truncated)
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        output.write_collection(self.len(), self.iter())
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        let count = usize::try_from(u32::read(input)?).map_err(|_| CodecError::Capacity)?;
        input.items_remaining = input.items_remaining.checked_sub(count).ok_or_else(|| {
            budget_failure(
                "collection_items",
                input
                    .items_limit
                    .saturating_sub(input.items_remaining)
                    .saturating_add(count),
                input.items_limit,
            )
        })?;
        let bytes = count
            .checked_mul(size_of::<T>())
            .ok_or(CodecError::Capacity)?;
        input.allocate(bytes)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| CodecError::Capacity)?;
        let actual_bytes = values
            .capacity()
            .checked_mul(size_of::<T>())
            .ok_or(CodecError::Capacity)?;
        input.allocate(
            actual_bytes
                .checked_sub(bytes)
                .ok_or(CodecError::Capacity)?,
        )?;
        for _ in 0..count {
            values.push(T::read(input)?);
        }
        Ok(values)
    }
}

impl<T: Wire> Wire for Option<T> {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        match self {
            None => 0_u8.write(output),
            Some(value) => {
                1_u8.write(output)?;
                value.write(output)
            }
        }
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        match u8::read(input)? {
            0 => Ok(None),
            1 => Ok(Some(T::read(input)?)),
            _ => Err(CodecError::InvalidValue),
        }
    }
}

impl<A: Wire, B: Wire> Wire for (A, B) {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        self.0.write(output)?;
        self.1.write(output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        Ok((A::read(input)?, B::read(input)?))
    }
}

impl Wire for String {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        if self.len() > output.maximum_text_bytes {
            return Err(budget_failure(
                "text_bytes",
                self.len(),
                output.maximum_text_bytes,
            ));
        }
        output.allocate(self.len())?;
        u32::try_from(self.len())
            .map_err(|_| CodecError::Capacity)?
            .write(output)?;
        output.put(self.as_bytes())
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        let count = usize::try_from(u32::read(input)?).map_err(|_| CodecError::Capacity)?;
        if count > input.maximum_text_bytes {
            return Err(budget_failure(
                "text_bytes",
                count,
                input.maximum_text_bytes,
            ));
        }
        input.allocate(count)?;
        let value =
            std::str::from_utf8(input.take(count)?).map_err(|_| CodecError::InvalidValue)?;
        let mut text = String::new();
        text.try_reserve_exact(count)
            .map_err(|_| CodecError::Capacity)?;
        input.allocate(
            text.capacity()
                .checked_sub(count)
                .ok_or(CodecError::Capacity)?,
        )?;
        text.push_str(value);
        Ok(text)
    }
}

macro_rules! identity_wire {
    ($($identity:ty),+ $(,)?) => {$(
        impl Wire for $identity {
            fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
                output.put(self.as_bytes())
            }
            fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
                Self::from_bytes(input.take(16)?).map_err(|_| CodecError::InvalidValue)
            }
        }
    )+};
}
identity_wire!(
    SessionId,
    MemberId,
    RunId,
    OperationId,
    ClientBindingId,
    EntityId,
    FactId,
    ResolutionId,
    WindowId,
    JobId,
    TimerId,
    EffectId,
    RecordId
);

fn write_short_str(text: &str, output: &mut Encoder) -> Result<(), CodecError> {
    let bytes = text.as_bytes();
    output.allocate(bytes.len())?;
    u16::try_from(bytes.len())
        .map_err(|_| CodecError::Capacity)?
        .write(output)?;
    output.put(bytes)
}

fn read_short_str<'a>(
    input: &mut Decoder<'a>,
    max_bytes: usize,
) -> Result<(&'a str, usize), CodecError> {
    let count = usize::from(u16::read(input)?);
    if count == 0 || count > max_bytes {
        return Err(CodecError::InvalidValue);
    }
    input.allocate(count)?;
    let text = std::str::from_utf8(input.take(count)?).map_err(|_| CodecError::InvalidValue)?;
    Ok((text, count))
}

impl Wire for RevisionLabel {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        write_short_str(self.as_str(), output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        let (text, count) = read_short_str(input, 128)?;
        let label = Self::new(Some(text)).map_err(|_| CodecError::InvalidValue)?;
        input.allocate(
            label
                .retained_heap_bytes()
                .checked_sub(count)
                .ok_or(CodecError::Capacity)?,
        )?;
        Ok(label)
    }
}

impl Wire for LocaleTag {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        write_short_str(self.as_str(), output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        let (text, count) = read_short_str(input, Self::MAX_BYTES)?;
        let locale = Self::parse(text).map_err(|_| CodecError::InvalidValue)?;
        if locale.as_str() != text {
            return Err(CodecError::InvalidValue);
        }
        input.allocate(
            locale
                .retained_heap_bytes()
                .checked_sub(count)
                .ok_or(CodecError::Capacity)?,
        )?;
        Ok(locale)
    }
}

impl Wire for RecoveryEpoch {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        self.get().write(output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        Self::new(u64::read(input)?).map_err(|_| CodecError::InvalidValue)
    }
}

impl Wire for SessionRevision {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        self.epoch().write(output)?;
        self.sequence().write(output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        let epoch = RecoveryEpoch::read(input)?;
        Ok(Self::new(epoch, u64::read(input)?))
    }
}

impl Wire for BuildIdentity {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        for kind in [
            BuildRevision::Source,
            BuildRevision::Native,
            BuildRevision::Wasm,
            BuildRevision::Configuration,
            BuildRevision::Content,
        ] {
            let label = self.revision(kind);
            output.allocate(label.as_str().len())?;
            label.write(output)?;
        }
        Ok(())
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        let source = RevisionLabel::read(input)?;
        let native = RevisionLabel::read(input)?;
        let wasm = RevisionLabel::read(input)?;
        let configuration = RevisionLabel::read(input)?;
        let content = RevisionLabel::read(input)?;
        // BuildIdentity owns copies: account for those allocations before constructing it.
        for label in [&source, &native, &wasm, &configuration, &content] {
            input.allocate(label.retained_heap_bytes())?;
        }
        Self::new(
            Some(source.as_str()),
            Some(native.as_str()),
            Some(wasm.as_str()),
            Some(configuration.as_str()),
            Some(content.as_str()),
        )
        .map_err(|_| CodecError::InvalidValue)
    }
}

impl Wire for ContentDigest {
    fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
        self.0.write(output)
    }
    fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
        Ok(Self(<[u8; 32]>::read(input)?))
    }
}

macro_rules! record_wire {
    ($record:ty { $($field:ident),* $(,)? }) => {
        impl Wire for $record {
            fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
                $(self.$field.write(output)?;)*
                Ok(())
            }
            fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
                Ok(Self { $($field: Wire::read(input)?,)* })
            }
        }
    };
}
pub(super) use record_wire;

macro_rules! enum_wire {
    ($enum:ty { $($tag:literal => $variant:ident),+ $(,)? }) => {
        impl Wire for $enum {
            fn write(&self, output: &mut Encoder) -> Result<(), CodecError> {
                match self {
                    $(Self::$variant => u16::write(&$tag, output),)+
                }
            }
            fn read(input: &mut Decoder<'_>) -> Result<Self, CodecError> {
                match u16::read(input)? {
                    $($tag => Ok(Self::$variant),)+
                    _ => Err(CodecError::InvalidValue),
                }
            }
        }
    };
}
pub(super) use enum_wire;

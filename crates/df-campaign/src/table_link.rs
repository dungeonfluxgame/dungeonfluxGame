//! The shared contracts between the portal's placer, the placed `df-table-host` and the runner
//! (`planning/hosted-placement.md` sections 2.2, 2.3, 2.7, 3.2, 3.5; slice note
//! `planning/placement-slices/T0-shared-contracts.md`).
//!
//! Pure library code: no I/O, no clock of its own (every time-dependent check takes a
//! [`Clock`](crate::clock::Clock)), no randomness except where a function says so.
//!
//! - [`token`]: derived keys, the link token and its verification.
//! - [`descriptor`]: the start frame the placer writes on the host's stdin.
//! - [`callback`]: the host-to-portal calls, the heartbeat and the control-listener HMAC.
//! - [`status`]: `GET /control/status` and the host's typed start exit codes.

use std::fmt;
use std::marker::PhantomData;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use zeroize::Zeroizing;

use crate::secrets::{hex, unhex};

pub mod callback;
pub mod descriptor;
pub mod status;
pub mod token;

/// An identity that travels as 32 lowercase hexadecimal digits in a table-link JSON body.
pub trait WireIdentity: Sized {
    /// Parses the canonical text; `None` for anything else, including the zero identity.
    fn from_wire(text: &str) -> Option<Self>;
    /// The canonical text.
    fn to_wire(&self) -> String;
}

macro_rules! wire_identity {
    ($($ty:ty),+ $(,)?) => {$(
        impl WireIdentity for $ty {
            fn from_wire(text: &str) -> Option<Self> {
                <$ty>::from_hex(text).ok()
            }
            fn to_wire(&self) -> String {
                hex(self.as_bytes())
            }
        }
    )+};
}
wire_identity!(
    df_types::SessionId,
    df_types::MemberId,
    df_types::CampaignId,
    df_types::TenantId,
    df_types::OperationId
);

/// The portal placement row's identity. Opaque and nonzero; it grants nothing.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PlacementId([u8; 16]);

impl PlacementId {
    /// Accepts exactly 16 bytes with at least one nonzero byte.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let value: [u8; 16] = bytes.try_into().ok()?;
        (value != [0; 16]).then_some(Self(value))
    }

    /// The identity's bytes.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl WireIdentity for PlacementId {
    fn from_wire(text: &str) -> Option<Self> {
        if text.len() != 32 {
            return None;
        }
        Self::from_bytes(&unhex(text)?)
    }

    fn to_wire(&self) -> String {
        hex(&self.0)
    }
}

/// An identity as it appears on the wire: 32 lowercase hexadecimal digits.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct WireId<T>(
    /// The identity.
    pub T,
);

impl<T: WireIdentity> Serialize for WireId<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_wire())
    }
}

impl<'de, T: WireIdentity> Deserialize<'de> for WireId<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor<T>(PhantomData<T>);
        impl<T: WireIdentity> de::Visitor<'_> for Visitor<T> {
            type Value = WireId<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("32 lowercase hexadecimal digits naming a nonzero identity")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
                T::from_wire(text)
                    .map(WireId)
                    .ok_or_else(|| E::invalid_value(de::Unexpected::Str("an identity"), &self))
            }
        }
        deserializer.deserialize_str(Visitor(PhantomData))
    }
}

/// A 32-byte secret. Bytes are wiped on drop, equality is constant-time, `Debug` prints the type
/// only, and there is no `Clone`: a copy is made deliberately with `duplicate`.
pub(crate) struct Secret32(Zeroizing<[u8; 32]>);

impl Secret32 {
    pub(crate) fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub(crate) fn duplicate(&self) -> Self {
        Self::from_bytes(*self.0)
    }

    pub(crate) fn ct_eq(&self, other: &Self) -> bool {
        self.0
            .iter()
            .zip(other.0.iter())
            .fold(0_u8, |difference, (left, right)| {
                difference | (left ^ right)
            })
            == 0
    }

    pub(crate) fn wire_text(&self) -> Zeroizing<String> {
        Zeroizing::new(hex(&*self.0))
    }

    pub(crate) fn from_wire_text(text: &str) -> Option<Self> {
        if text.len() != 64 {
            return None;
        }
        let bytes = Zeroizing::new(unhex(text)?);
        let array: [u8; 32] = bytes.as_slice().try_into().ok()?;
        Some(Self::from_bytes(array))
    }
}

/// Declares a distinct secret newtype over `Secret32`: redacted `Debug`, constant-time `Eq`,
/// 64-digit hexadecimal serde, deliberate `duplicate`.
macro_rules! secret_32 {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        pub struct $name($crate::table_link::Secret32);

        impl $name {
            /// Wraps raw key bytes; the caller's copy is theirs to wipe.
            pub fn from_bytes(bytes: [u8; 32]) -> Self {
                Self($crate::table_link::Secret32::from_bytes(bytes))
            }

            /// The raw bytes, for the HMAC and the wire only.
            pub fn expose(&self) -> &[u8; 32] {
                self.0.bytes()
            }

            /// An explicit second copy; both wipe on drop.
            pub fn duplicate(&self) -> Self {
                Self(self.0.duplicate())
            }
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(concat!(stringify!($name), "(redacted)"))
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                self.0.ct_eq(&other.0)
            }
        }

        impl Eq for $name {}

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.0.wire_text().as_str())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<Self, D::Error> {
                let text = ::zeroize::Zeroizing::new(
                    <String as ::serde::Deserialize>::deserialize(deserializer)?,
                );
                $crate::table_link::Secret32::from_wire_text(&text)
                    .map(Self)
                    .ok_or_else(|| {
                        <D::Error as ::serde::de::Error>::custom(
                            "expected 64 lowercase hexadecimal digits",
                        )
                    })
            }
        }
    };
}
pub(crate) use secret_32;

/// Bytes that hold secrets: wiped on drop and, unlike a plain `Vec`, wiped when they grow (each
/// growth copies into a new zeroizing allocation and wipes the old one). No `Clone`, redacted
/// `Debug`. It is a writer, so serializers fill it directly; [`SecretBuffer::with_limit`] makes
/// the writer fail on the write that would pass a size, before anything larger is allocated.
pub struct SecretBuffer {
    bytes: Zeroizing<Vec<u8>>,
    limit: usize,
    overflowed: bool,
}

impl Default for SecretBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretBuffer {
    /// An empty, unbounded buffer.
    pub fn new() -> Self {
        Self::with_limit(usize::MAX)
    }

    /// An empty buffer that refuses any write that would take it past `limit` bytes.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            bytes: Zeroizing::new(Vec::new()),
            limit,
            overflowed: false,
        }
    }

    /// A buffer holding a copy of `bytes`.
    pub fn from_slice(bytes: &[u8]) -> Self {
        let mut buffer = Self::new();
        buffer.bytes.extend_from_slice(bytes);
        buffer
    }

    /// The bytes written so far.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The number of bytes written.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether nothing was written.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Whether a write was refused for passing the limit.
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }
}

impl std::io::Write for SecretBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let needed = self.bytes.len().saturating_add(bytes.len());
        if needed > self.limit {
            self.overflowed = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::OutOfMemory,
                "the secret buffer limit was reached",
            ));
        }
        if needed > self.bytes.capacity() {
            let capacity = needed
                .max(256)
                .max(self.bytes.capacity().saturating_mul(2))
                .min(self.limit);
            let mut grown = Zeroizing::new(Vec::with_capacity(capacity));
            grown.extend_from_slice(&self.bytes);
            self.bytes = grown;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl fmt::Debug for SecretBuffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretBuffer(redacted)")
    }
}

/// A secret text (a provider key). Wiped on drop, `Debug` prints nothing of it, no `Clone`.
pub struct SecretText(Zeroizing<String>);

impl SecretText {
    /// Wraps a secret; an empty text is not a key.
    pub fn new(text: String) -> Option<Self> {
        (!text.is_empty()).then(|| Self(Zeroizing::new(text)))
    }

    /// The text of a buffer that holds UTF-8; `None` if it does not (or is empty). The buffer is
    /// wiped when dropped.
    pub fn from_buffer(buffer: &SecretBuffer) -> Option<Self> {
        Self::new(std::str::from_utf8(buffer.as_bytes()).ok()?.to_owned())
    }

    /// The text, for the provider call only.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretText(redacted)")
    }
}

impl PartialEq for SecretText {
    fn eq(&self, other: &Self) -> bool {
        let (left, right) = (self.0.as_bytes(), other.0.as_bytes());
        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
                == 0
    }
}

impl Eq for SecretText {}

impl Serialize for SecretText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SecretText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(String::deserialize(deserializer)?)
            .ok_or_else(|| de::Error::custom("a secret text cannot be empty"))
    }
}

#[cfg(test)]
mod tests;

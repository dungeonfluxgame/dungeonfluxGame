//! Deterministic, allocation-free 64-bit FNV-1a hasher for replay, change detection, and keys.
//!
//! Not a cryptographic hash and not a security boundary; it is identical across runs and platforms.

use std::hash::Hasher;

/// 64-bit FNV-1a offset basis.
pub const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// 64-bit FNV-1a prime.
pub const PRIME: u64 = 0x0000_0100_0000_01b3;

/// Allocation-free 64-bit FNV-1a hasher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fnv1a64(u64);

impl Default for Fnv1a64 {
    fn default() -> Self {
        Self::new()
    }
}

impl Fnv1a64 {
    /// Creates a new hasher initialized to the 64-bit FNV-1a offset basis.
    #[must_use]
    pub const fn new() -> Self {
        Self(OFFSET_BASIS)
    }

    /// Mixes a single byte into the digest.
    pub const fn write_byte(&mut self, byte: u8) {
        self.0 = (self.0 ^ byte as u64).wrapping_mul(PRIME);
    }

    /// Mixes a byte slice into the digest.
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_byte(byte);
        }
    }

    /// Mixes a `u64` in little-endian byte order.
    pub fn write_u64_le(&mut self, value: u64) {
        self.write_bytes(&value.to_le_bytes());
    }

    /// Mixes a `usize` count as a saturating little-endian `u64`.
    pub fn write_len(&mut self, length: usize) {
        self.write_u64_le(u64::try_from(length).unwrap_or(u64::MAX));
    }

    /// Mixes a length-prefixed UTF-8 string so adjacent strings cannot collide.
    pub fn write_len_prefixed_str(&mut self, text: &str) {
        self.write_len(text.len());
        self.write_bytes(text.as_bytes());
    }

    /// Returns the current 64-bit digest value.
    #[must_use]
    pub const fn digest(self) -> u64 {
        self.0
    }
}

impl Hasher for Fnv1a64 {
    fn write(&mut self, bytes: &[u8]) {
        self.write_bytes(bytes);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use std::hash::Hasher;

    use super::{Fnv1a64, OFFSET_BASIS};

    #[test]
    fn matches_standard_fnv1a_64_test_vectors() {
        assert_eq!(Fnv1a64::new().digest(), OFFSET_BASIS);

        let mut foobar = Fnv1a64::new();
        foobar.write(b"foobar");
        assert_eq!(foobar.finish(), 0x8594_4171_f739_67e8);

        let mut left = Fnv1a64::new();
        left.write_len_prefixed_str("ab");
        left.write_len_prefixed_str("c");

        let mut right = Fnv1a64::new();
        right.write_len_prefixed_str("a");
        right.write_len_prefixed_str("bc");
        assert_ne!(left.digest(), right.digest());
    }
}

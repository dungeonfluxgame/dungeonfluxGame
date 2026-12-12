//! Canonical lowercase hexadecimal encoding and strict decoding shared across the workspace.

const LOWERCASE_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Appends the lowercase hexadecimal representation of `bytes` to `output`.
pub fn push_hex(output: &mut String, bytes: &[u8]) {
    output.reserve(bytes.len().saturating_mul(2));
    for byte in bytes {
        output.push(char::from(LOWERCASE_DIGITS[usize::from(byte >> 4)]));
        output.push(char::from(LOWERCASE_DIGITS[usize::from(byte & 0x0f)]));
    }
}

/// Encodes `bytes` as lowercase ASCII hexadecimal digits.
#[must_use]
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len().saturating_mul(2));
    push_hex(&mut output, bytes);
    output
}

/// Decodes one lowercase ASCII hexadecimal digit (`0-9`, `a-f`).
#[must_use]
pub const fn decode_lowercase_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// Decodes one ASCII hexadecimal digit (`0-9`, `a-f`, `A-F`).
#[must_use]
pub const fn decode_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decodes exactly `2 * N` lowercase ASCII hexadecimal digits into `[u8; N]`.
#[must_use]
pub fn decode_hex_lowercase_exact<const N: usize>(text: &str) -> Option<[u8; N]> {
    let encoded = text.as_bytes();
    if encoded.len() != N * 2 {
        return None;
    }
    let mut bytes = [0_u8; N];
    let (digit_pairs, _) = encoded.as_chunks::<2>();
    for (slot, [high, low]) in bytes.iter_mut().zip(digit_pairs) {
        let high = decode_lowercase_nibble(*high)?;
        let low = decode_lowercase_nibble(*low)?;
        *slot = (high << 4) | low;
    }
    Some(bytes)
}

/// Decodes exactly `2 * N` ASCII hexadecimal digits (case-insensitive) into `[u8; N]`.
#[must_use]
pub fn decode_hex_exact<const N: usize>(text: &str) -> Option<[u8; N]> {
    let encoded = text.as_bytes();
    if encoded.len() != N * 2 {
        return None;
    }
    let mut bytes = [0_u8; N];
    let (digit_pairs, _) = encoded.as_chunks::<2>();
    for (slot, [high, low]) in bytes.iter_mut().zip(digit_pairs) {
        let high = decode_nibble(*high)?;
        let low = decode_nibble(*low)?;
        *slot = (high << 4) | low;
    }
    Some(bytes)
}

/// Decodes an even-length ASCII hexadecimal string (case-insensitive) into raw bytes.
#[must_use]
pub fn decode_hex_bytes(text: &str) -> Option<Vec<u8>> {
    let encoded = text.as_bytes();
    if !encoded.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    let (digit_pairs, _) = encoded.as_chunks::<2>();
    for [high, low] in digit_pairs {
        let high = decode_nibble(*high)?;
        let low = decode_nibble(*low)?;
        bytes.push((high << 4) | low);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::{
        decode_hex_bytes, decode_hex_exact, decode_hex_lowercase_exact, encode_hex, push_hex,
    };

    #[test]
    fn encodes_and_decodes_hex_round_trip() {
        let sample = [0x00, 0x0f, 0x10, 0xab, 0xff];
        let encoded = encode_hex(&sample);
        assert_eq!(encoded, "000f10abff");
        assert_eq!(decode_hex_lowercase_exact::<5>(&encoded), Some(sample));
        assert_eq!(decode_hex_exact::<5>("000F10ABFF"), Some(sample));
        assert_eq!(decode_hex_lowercase_exact::<5>("000F10ABFF"), None);
        assert_eq!(decode_hex_bytes("000F10abFF"), Some(sample.to_vec()));
        assert_eq!(decode_hex_bytes("abc"), None);
        assert_eq!(decode_hex_bytes("zz"), None);

        let mut buffer = String::from("prefix:");
        push_hex(&mut buffer, &[0xde, 0xad]);
        assert_eq!(buffer, "prefix:dead");
    }
}

//! Authenticator-app codes for staff two-step sign-in (`planning/staff-access.md` section 2): RFC
//! 6238 TOTP over HMAC-SHA1, six digits, 30-second steps, one step of skew either way. A code is
//! accepted at most once: a step at or before the last one used is refused. Pure functions; the
//! caller supplies the time.

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;

/// Seconds per step.
pub const TOTP_STEP_SECONDS: u64 = 30;
/// Digits in a code.
pub const TOTP_DIGITS: usize = 6;
/// Bytes of secret (RFC 4226 recommends 160 bits).
pub const TOTP_SECRET_BYTES: usize = 20;
/// Steps accepted on either side of the current one (clock drift between phone and server).
const SKEW_STEPS: u64 = 1;

/// A staff member's authenticator secret. `Debug` prints nothing of it.
#[derive(Clone, Eq, PartialEq)]
pub struct TotpSecret([u8; TOTP_SECRET_BYTES]);

impl std::fmt::Debug for TotpSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TotpSecret(<redacted>)")
    }
}

/// The operating system's random source refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RandomUnavailable;

impl TotpSecret {
    /// A fresh secret from the operating system's random source.
    pub fn generate() -> Result<Self, RandomUnavailable> {
        let mut bytes = [0; TOTP_SECRET_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| RandomUnavailable)?;
        Ok(Self(bytes))
    }

    /// A secret read back from storage; `None` unless exactly `TOTP_SECRET_BYTES` long.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        bytes.try_into().ok().map(Self)
    }

    pub fn as_bytes(&self) -> &[u8; TOTP_SECRET_BYTES] {
        &self.0
    }

    /// The six-digit code an authenticator app shows at `now_ms` (the local preview's code helper
    /// and tests; the server only ever checks codes with `accepted_step`).
    pub fn code_at(&self, now_ms: u64) -> String {
        format!("{:06}", code_at(self, step_at(now_ms)))
    }

    /// RFC 4648 base32 without padding, as authenticator apps take it typed in.
    pub fn base32(&self) -> String {
        const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
        let mut out = String::with_capacity(32);
        let mut buffer: u32 = 0;
        let mut bits = 0;
        for byte in self.0 {
            buffer = (buffer << 8) | u32::from(byte);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                out.push(char::from(ALPHABET[((buffer >> bits) & 31) as usize]));
            }
        }
        if bits > 0 {
            out.push(char::from(ALPHABET[((buffer << (5 - bits)) & 31) as usize]));
        }
        out
    }

    /// The secret from its base32 text (as `base32` writes it; case and spaces ignored).
    pub fn from_base32(text: &str) -> Option<Self> {
        let mut bytes = Vec::with_capacity(TOTP_SECRET_BYTES);
        let mut buffer: u32 = 0;
        let mut bits = 0;
        for character in text.bytes().filter(|byte| !byte.is_ascii_whitespace()) {
            let value = match character.to_ascii_uppercase() {
                letter @ b'A'..=b'Z' => letter - b'A',
                digit @ b'2'..=b'7' => digit - b'2' + 26,
                _ => return None,
            };
            buffer = (buffer << 5) | u32::from(value);
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                bytes.push((buffer >> bits) as u8);
            }
        }
        Self::from_bytes(&bytes)
    }

    /// The `otpauth://` address an authenticator app scans: `issuer` and the account `label`.
    pub fn otpauth_uri(&self, issuer: &str, label: &str) -> String {
        format!(
            concat!(
                "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1",
                "&digits={digits}&period={period}"
            ),
            percent_encode(issuer),
            percent_encode(label),
            self.base32(),
            percent_encode(issuer),
            digits = TOTP_DIGITS,
            period = TOTP_STEP_SECONDS,
        )
    }
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A code as typed: exactly six digits once spaces are removed.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct TotpCode(u32);

impl std::fmt::Debug for TotpCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TotpCode(<redacted>)")
    }
}

impl TotpCode {
    pub fn parse(text: &str) -> Option<Self> {
        let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        if digits.len() != TOTP_DIGITS || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok().map(Self)
    }
}

/// The step that holds `now_ms`.
pub fn step_at(now_ms: u64) -> u64 {
    now_ms / 1_000 / TOTP_STEP_SECONDS
}

/// The code of `step` (RFC 4226 dynamic truncation).
fn code_at(secret: &TotpSecret, step: u64) -> u32 {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(secret.as_bytes())
        .expect("HMAC takes any key length");
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    let value = u32::from_be_bytes([
        digest[offset] & 0x7f,
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ]);
    value % 10u32.pow(TOTP_DIGITS as u32)
}

/// The step `code` matches within one step of `now_ms`, unless that step is at or before
/// `last_used_step` (each code works once). Every candidate is compared, in constant time.
pub fn accepted_step(
    secret: &TotpSecret,
    code: TotpCode,
    now_ms: u64,
    last_used_step: Option<u64>,
) -> Option<u64> {
    let now = step_at(now_ms);
    let mut accepted = None;
    for step in now.saturating_sub(SKEW_STEPS)..=now.saturating_add(SKEW_STEPS) {
        let matches: bool = code_at(secret, step)
            .to_be_bytes()
            .ct_eq(&code.0.to_be_bytes())
            .into();
        if matches && accepted.is_none() && last_used_step.is_none_or(|used| step > used) {
            accepted = Some(step);
        }
    }
    accepted
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 appendix B: the SHA-1 seed, times and eight-digit codes (six digits: their tail).
    const SEED: &[u8; 20] = b"12345678901234567890";
    const VECTORS: [(u64, u32); 6] = [
        (59, 94_287_082),
        (1_111_111_109, 7_081_804),
        (1_111_111_111, 14_050_471),
        (1_234_567_890, 89_005_924),
        (2_000_000_000, 69_279_037),
        (20_000_000_000, 65_353_130),
    ];

    fn secret() -> TotpSecret {
        TotpSecret::from_bytes(SEED).expect("20 bytes")
    }

    #[test]
    fn codes_match_the_rfc_6238_sha1_vectors() {
        for (seconds, eight_digits) in VECTORS {
            assert_eq!(
                code_at(&secret(), seconds / TOTP_STEP_SECONDS),
                eight_digits % 1_000_000,
                "{seconds}"
            );
        }
    }

    #[test]
    fn a_code_is_accepted_within_one_step_and_only_once() {
        let now_ms = 1_111_111_111_000;
        let step = step_at(now_ms);
        let code = TotpCode(code_at(&secret(), step));
        assert_eq!(accepted_step(&secret(), code, now_ms, None), Some(step));
        // The same code again is refused once its step is used.
        assert_eq!(accepted_step(&secret(), code, now_ms, Some(step)), None);
        // The previous and next steps' codes are accepted; two steps away is not.
        let previous = TotpCode(code_at(&secret(), step - 1));
        assert_eq!(
            accepted_step(&secret(), previous, now_ms, None),
            Some(step - 1)
        );
        let far = TotpCode(code_at(&secret(), step - 2));
        assert_eq!(accepted_step(&secret(), far, now_ms, None), None);
        // A code older than the last used step is refused even inside the window.
        assert_eq!(accepted_step(&secret(), previous, now_ms, Some(step)), None);
    }

    #[test]
    fn a_typed_code_is_six_digits_and_spaces_are_ignored() {
        assert!(TotpCode::parse("123 456").is_some());
        for refused in ["12345", "1234567", "12a456", "", "１２３４５６"] {
            assert!(TotpCode::parse(refused).is_none(), "{refused}");
        }
    }

    #[test]
    fn the_secret_is_base32_and_the_address_names_the_issuer() {
        assert_eq!(secret().base32(), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(
            TotpSecret::from_base32("gezd gnbv gy3t qojq gezd gnbv gy3t qojq"),
            Some(secret())
        );
        assert_eq!(TotpSecret::from_base32("GEZD"), None);
        let uri = secret().otpauth_uri("DungeonFlux", "a***@e***.test");
        assert!(uri.starts_with("otpauth://totp/DungeonFlux:a%2A%2A%2A%40e%2A%2A%2A.test?"));
        assert!(uri.contains("secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"));
        assert!(!format!("{:?}", secret()).contains("GEZD"));
    }
}

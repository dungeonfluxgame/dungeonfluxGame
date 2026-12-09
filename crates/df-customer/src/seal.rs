//! Sealing staff authenticator secrets at rest (`planning/staff-access.md` section 3). The port is
//! `SecretSealer`; the production adapter is `SealKeys` (ChaCha20-Poly1305 under configured keys).
//! The stored ciphertext is the 12-byte nonce, then the ciphertext and tag; the associated data
//! binds the account, the enrolment generation and the key id, so sealed material cannot be moved
//! to another row or generation.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};

use df_types::AccountId;

use crate::operator_contract::SealedOperatorSecret;
use crate::totp::TotpSecret;

const NONCE_BYTES: usize = 12;
const KEY_BYTES: usize = 32;
/// The current key and at most two previous ones.
const MAXIMUM_KEYS: usize = 3;

/// Why sealed material could not be made or opened. Never carries key or secret bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealError {
    RandomUnavailable,
    /// Sealed under a key id that is not configured: the staff member must re-enrol.
    UnknownKey,
    /// The material does not open under its key, account and generation.
    Corrupt,
}

/// Seals and opens staff authenticator secrets.
pub trait SecretSealer: Send + Sync + 'static {
    fn seal(
        &self,
        account: AccountId,
        generation: u64,
        secret: &TotpSecret,
    ) -> Result<SealedOperatorSecret, SealError>;

    fn open(
        &self,
        account: AccountId,
        generation: u64,
        sealed: &SealedOperatorSecret,
    ) -> Result<TotpSecret, SealError>;

    /// Whether `sealed` is under the current key (otherwise it is re-sealed at next use).
    fn is_current(&self, sealed: &SealedOperatorSecret) -> bool;
}

/// `DF_PORTAL_OPERATOR_SEAL_KEYS` could not be read. Never echoes key material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealKeyError {
    Empty,
    TooManyKeys,
    BadKeyId,
    DuplicateKeyId,
    BadKey,
}

/// The configured seal keys, current first. `Debug` prints only the key ids.
pub struct SealKeys {
    keys: Vec<(String, [u8; KEY_BYTES])>,
}

impl std::fmt::Debug for SealKeys {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_list()
            .entries(self.keys.iter().map(|(id, _)| id))
            .finish()
    }
}

fn is_key_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn hex_key(text: &str) -> Option<[u8; KEY_BYTES]> {
    if text.len() != KEY_BYTES * 2 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = [0; KEY_BYTES];
    for (index, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(key)
}

impl SealKeys {
    /// `id:hex64[,id:hex64[,id:hex64]]`, the current key first.
    pub fn parse(text: &str) -> Result<Self, SealKeyError> {
        let mut keys: Vec<(String, [u8; KEY_BYTES])> = Vec::new();
        for entry in text
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
        {
            let (id, hex) = entry.split_once(':').ok_or(SealKeyError::BadKey)?;
            if !is_key_id(id) {
                return Err(SealKeyError::BadKeyId);
            }
            if keys.iter().any(|(known, _)| known == id) {
                return Err(SealKeyError::DuplicateKeyId);
            }
            keys.push((id.to_owned(), hex_key(hex).ok_or(SealKeyError::BadKey)?));
        }
        if keys.is_empty() {
            return Err(SealKeyError::Empty);
        }
        if keys.len() > MAXIMUM_KEYS {
            return Err(SealKeyError::TooManyKeys);
        }
        Ok(Self { keys })
    }

    /// A fixed key, for tests and the local preview only; never built by the hosted composition.
    #[cfg(any(test, feature = "test-fakes"))]
    pub fn for_tests() -> Self {
        Self {
            keys: vec![("test".to_owned(), [7; KEY_BYTES])],
        }
    }

    fn key(&self, id: &str) -> Option<&[u8; KEY_BYTES]> {
        self.keys
            .iter()
            .find(|(known, _)| known == id)
            .map(|(_, key)| key)
    }
}

fn associated_data(account: AccountId, generation: u64, key_id: &str) -> Vec<u8> {
    let mut data = b"df-staff-totp/1".to_vec();
    data.extend_from_slice(account.as_bytes());
    data.extend_from_slice(&generation.to_be_bytes());
    data.extend_from_slice(key_id.as_bytes());
    data
}

impl SecretSealer for SealKeys {
    fn seal(
        &self,
        account: AccountId,
        generation: u64,
        secret: &TotpSecret,
    ) -> Result<SealedOperatorSecret, SealError> {
        let (key_id, key) = &self.keys[0];
        let mut nonce = [0; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| SealError::RandomUnavailable)?;
        let aad = associated_data(account, generation, key_id);
        let sealed = ChaCha20Poly1305::new(Key::from_slice(key))
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.as_bytes(),
                    aad: &aad,
                },
            )
            .map_err(|_| SealError::Corrupt)?;
        let mut ciphertext = nonce.to_vec();
        ciphertext.extend_from_slice(&sealed);
        Ok(SealedOperatorSecret {
            key_id: key_id.clone(),
            ciphertext,
        })
    }

    fn open(
        &self,
        account: AccountId,
        generation: u64,
        sealed: &SealedOperatorSecret,
    ) -> Result<TotpSecret, SealError> {
        let key = self.key(&sealed.key_id).ok_or(SealError::UnknownKey)?;
        if sealed.ciphertext.len() <= NONCE_BYTES {
            return Err(SealError::Corrupt);
        }
        let (nonce, body) = sealed.ciphertext.split_at(NONCE_BYTES);
        let aad = associated_data(account, generation, &sealed.key_id);
        let opened = ChaCha20Poly1305::new(Key::from_slice(key))
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: body,
                    aad: &aad,
                },
            )
            .map_err(|_| SealError::Corrupt)?;
        TotpSecret::from_bytes(&opened).ok_or(SealError::Corrupt)
    }

    fn is_current(&self, sealed: &SealedOperatorSecret) -> bool {
        sealed.key_id == self.keys[0].0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes(&[byte; 16]).expect("16 bytes")
    }

    fn secret() -> TotpSecret {
        TotpSecret::from_bytes(b"12345678901234567890").expect("20 bytes")
    }

    #[test]
    fn a_sealed_secret_opens_only_for_its_account_generation_and_a_known_key() {
        let keys = SealKeys::for_tests();
        let sealed = keys.seal(account(1), 3, &secret()).expect("sealed");
        assert_eq!(keys.open(account(1), 3, &sealed), Ok(secret()));
        assert_eq!(keys.open(account(2), 3, &sealed), Err(SealError::Corrupt));
        assert_eq!(keys.open(account(1), 4, &sealed), Err(SealError::Corrupt));
        let mut moved = sealed.clone();
        moved.key_id = "gone".to_owned();
        assert_eq!(keys.open(account(1), 3, &moved), Err(SealError::UnknownKey));
        let mut tampered = sealed.clone();
        let last = tampered.ciphertext.len() - 1;
        tampered.ciphertext[last] ^= 1;
        assert_eq!(keys.open(account(1), 3, &tampered), Err(SealError::Corrupt));
        // A fresh nonce each time: the same secret never seals to the same bytes.
        let again = keys.seal(account(1), 3, &secret()).expect("sealed");
        assert_ne!(again.ciphertext, sealed.ciphertext);
    }

    #[test]
    fn a_secret_sealed_under_a_previous_key_opens_and_is_not_current() {
        let old = SealKeys::parse(&format!("old:{}", "11".repeat(32))).expect("keys");
        let sealed = old.seal(account(1), 1, &secret()).expect("sealed");
        let rotated = SealKeys::parse(&format!("new:{},old:{}", "22".repeat(32), "11".repeat(32)))
            .expect("keys");
        assert_eq!(rotated.open(account(1), 1, &sealed), Ok(secret()));
        assert!(!rotated.is_current(&sealed));
        assert!(rotated.is_current(&rotated.seal(account(1), 1, &secret()).expect("sealed")));
    }

    #[test]
    fn the_key_setting_is_checked_and_never_printed() {
        let good = format!("a:{}", "ab".repeat(32));
        for (text, error) in [
            ("", SealKeyError::Empty),
            ("a:00", SealKeyError::BadKey),
            (&*format!("A:{}", "ab".repeat(32)), SealKeyError::BadKeyId),
            (&*format!("{good},{good}"), SealKeyError::DuplicateKeyId),
            (
                &*format!("a:{0},b:{0},c:{0},d:{0}", "ab".repeat(32)),
                SealKeyError::TooManyKeys,
            ),
        ] {
            assert_eq!(SealKeys::parse(text).err(), Some(error), "{text}");
        }
        let keys = SealKeys::parse(&good).expect("keys");
        assert!(!format!("{keys:?}").contains("abab"));
    }
}

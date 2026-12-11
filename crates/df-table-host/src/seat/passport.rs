//! Portable hero passport encoding/decoding (`DFHERO1:<base64url>`).
//!
//! Allows any player to export an owned hero (name, species, class, backstory, chronicle,
//! carry-over loot, build picks, look draft, and portrait/pack metadata) and import it on another
//! phone, account, or table host without external dependencies.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use df_playground::look::wire::{HeroPack, LookDraft};
use df_playground::pages::creation::HeroBackstory;
use df_playground::seat::wire::{
    CarriedItem, HeroCarryOver, HeroChronicleEntry, MAX_HERO_CHRONICLE_ENTRIES,
};

/// Prefix for version-1 portable hero passport codes.
pub(crate) const PASSPORT_PREFIX: &str = "DFHERO1:";
/// Environment variable holding the optional HMAC-SHA256 secret for signing hero passports.
pub(crate) const PASSPORT_SECRET_ENV: &str = "DF_PASSPORT_SECRET";
/// Minimum trimmed byte length required for [`PASSPORT_SECRET_ENV`].
pub(crate) const MIN_PASSPORT_SECRET_BYTES: usize = 16;
/// Domain separation prefix for hero passport HMAC-SHA256 authentication tags.
const PASSPORT_MAC_DOMAIN: &[u8] = b"DFHERO1-PASSPORT-MAC\0";
/// Domain separation prefix for deriving a 32-byte key from [`PASSPORT_SECRET_ENV`].
const PASSPORT_KEY_DOMAIN: &[u8] = b"DFHERO1-PASSPORT-KEY\0";
/// Maximum accepted passport code length (32 KiB) to bound decode memory.
pub(crate) const MAX_PASSPORT_CODE_BYTES: usize = 32 * 1024;
/// Maximum number of carried items accepted in a single passport.
pub(crate) const MAX_CARRIED_ITEMS: usize = 64;
/// Maximum number of persistent fears/scars retained per hero.
pub(crate) const MAX_HERO_FEARS: usize = 16;
/// Maximum character length accepted for passport name, species, and class labels.
pub(crate) const MAX_PASSPORT_LABEL_CHARS: usize = 64;

/// Server-held 256-bit HMAC-SHA256 key authenticating server-exported hero passports.
#[derive(Clone)]
pub(crate) struct PassportKey([u8; 32]);

impl Drop for PassportKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for PassportKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PassportKey([REDACTED])")
    }
}

impl Default for PassportKey {
    fn default() -> Self {
        Self::from_env_or_random()
    }
}

impl PassportKey {
    /// Derives a 256-bit passport key from `secret` when at least [`MIN_PASSPORT_SECRET_BYTES`]
    /// trimmed bytes are provided.
    pub(crate) fn from_secret(secret: &str) -> Option<Self> {
        let trimmed = secret.trim();
        if trimmed.len() < MIN_PASSPORT_SECRET_BYTES {
            return None;
        }
        let mut hasher = Sha256::new();
        hasher.update(PASSPORT_KEY_DOMAIN);
        hasher.update(trimmed.as_bytes());
        let digest = hasher.finalize();
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);
        Some(Self(key))
    }

    /// Loads the passport signing key from [`PASSPORT_SECRET_ENV`], or generates an ephemeral
    /// 256-bit OS CSPRNG key when unset or too short.
    pub(crate) fn from_env_or_random() -> Self {
        if let Ok(raw) = std::env::var(PASSPORT_SECRET_ENV)
            && let Some(key) = Self::from_secret(&raw)
        {
            return key;
        }
        let bytes = df_campaign::secrets::random_bytes::<32>()
            .expect("operating system CSPRNG must be available");
        Self(bytes)
    }

    fn mac_for_payload(&self, payload_b64: &str) -> [u8; 32] {
        let mut message = Vec::with_capacity(PASSPORT_MAC_DOMAIN.len() + payload_b64.len());
        message.extend_from_slice(PASSPORT_MAC_DOMAIN);
        message.extend_from_slice(payload_b64.as_bytes());
        hmac_sha256(&self.0, &message)
    }
}

/// Decoded hero passport together with whether its server HMAC-SHA256 tag verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecodedPassport {
    pub(crate) passport: HeroPassportV1,
    /// `true` only when the passport carried a valid HMAC-SHA256 tag for this server's key.
    pub(crate) authentic: bool,
}

/// Version-1 serialized hero passport payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HeroPassportV1 {
    pub(crate) version: u8,
    pub(crate) name: String,
    pub(crate) species: String,
    pub(crate) class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) portrait: Option<String>,
    #[serde(default)]
    pub(crate) pack: HeroPack,
    #[serde(default)]
    pub(crate) locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) look: Option<LookDraft>,
    #[serde(default)]
    pub(crate) backstory: HeroBackstory,
    #[serde(default)]
    pub(crate) base_backstory: HeroBackstory,
    #[serde(default)]
    pub(crate) base_picks: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) chronicle: Vec<HeroChronicleEntry>,
    #[serde(default)]
    pub(crate) carry_over: HeroCarryOver,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account_id: Option<String>,
    #[serde(default)]
    pub(crate) fears_and_scars: Vec<String>,
}

/// Encodes `passport` as an unsigned `DFHERO1:<base64url-no-pad>` code.
#[cfg(test)]
pub(crate) fn encode(passport: &HeroPassportV1) -> Result<String, String> {
    let payload_b64 = encode_payload_b64(passport)?;
    let mut out = String::with_capacity(PASSPORT_PREFIX.len() + payload_b64.len());
    out.push_str(PASSPORT_PREFIX);
    out.push_str(&payload_b64);
    if out.len() > MAX_PASSPORT_CODE_BYTES {
        return Err("hero passport exceeds maximum portable size".to_owned());
    }
    Ok(out)
}

/// Encodes `passport` with a domain-separated HMAC-SHA256 tag as
/// `DFHERO1:<base64url-no-pad>.<lower-hex-mac>`.
pub(crate) fn encode_signed(
    passport: &HeroPassportV1,
    key: &PassportKey,
) -> Result<String, String> {
    let payload_b64 = encode_payload_b64(passport)?;
    let mac = encode_lower_hex_32(&key.mac_for_payload(&payload_b64));
    let mut out = String::with_capacity(PASSPORT_PREFIX.len() + payload_b64.len() + 1 + mac.len());
    out.push_str(PASSPORT_PREFIX);
    out.push_str(&payload_b64);
    out.push('.');
    out.push_str(&mac);
    if out.len() > MAX_PASSPORT_CODE_BYTES {
        return Err("hero passport exceeds maximum portable size".to_owned());
    }
    Ok(out)
}

fn encode_payload_b64(passport: &HeroPassportV1) -> Result<String, String> {
    let json = serde_json::to_vec(passport).map_err(|error| error.to_string())?;
    let mut payload_b64 = String::with_capacity((json.len() * 4).div_ceil(3));
    encode_base64url(&json, &mut payload_b64);
    Ok(payload_b64)
}

/// Decodes and validates a `DFHERO1:<base64url>[.<mac>]` passport code without authenticating any
/// server signature.
#[cfg(test)]
pub(crate) fn decode(code: &str) -> Result<HeroPassportV1, String> {
    let (payload_b64, _sig) = split_passport_code(code)?;
    decode_payload(payload_b64)
}

/// Decodes and validates a `DFHERO1:<base64url>[.<mac>]` passport code and checks its HMAC-SHA256
/// tag in constant time against `key`.
pub(crate) fn decode_verified(code: &str, key: &PassportKey) -> Result<DecodedPassport, String> {
    let (payload_b64, sig) = split_passport_code(code)?;
    let passport = decode_payload(payload_b64)?;
    let authentic = sig
        .and_then(decode_lower_hex_32)
        .is_some_and(|provided| ct_eq_32(&key.mac_for_payload(payload_b64), &provided));
    Ok(DecodedPassport {
        passport,
        authentic,
    })
}

fn split_passport_code(code: &str) -> Result<(&str, Option<&str>), String> {
    let trimmed = code.trim();
    if trimmed.len() > MAX_PASSPORT_CODE_BYTES {
        return Err("hero passport is too large".to_owned());
    }
    let rest = trimmed
        .strip_prefix(PASSPORT_PREFIX)
        .ok_or_else(|| "hero passport must start with DFHERO1:".to_owned())?;
    Ok(match rest.split_once('.') {
        Some((payload_b64, sig_hex)) => (payload_b64, Some(sig_hex)),
        None => (rest, None),
    })
}

fn decode_payload(payload: &str) -> Result<HeroPassportV1, String> {
    let bytes = decode_base64url(payload)?;
    let mut passport: HeroPassportV1 = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid hero passport: {error}"))?;
    if passport.version != 1 {
        return Err(format!(
            "unsupported hero passport version {}",
            passport.version
        ));
    }
    passport.name = passport.name.trim().to_owned();
    passport.species = passport.species.trim().to_owned();
    passport.class = passport.class.trim().to_owned();
    if passport.name.is_empty() || passport.species.is_empty() || passport.class.is_empty() {
        return Err("hero passport must include name, species, and class".to_owned());
    }
    if !df_rules::local_journey::valid_character_name(&passport.name)
        || passport.name.chars().count() > MAX_PASSPORT_LABEL_CHARS
    {
        return Err("hero passport name is invalid".to_owned());
    }
    if passport.species.chars().count() > MAX_PASSPORT_LABEL_CHARS
        || passport.species.chars().any(char::is_control)
    {
        return Err("hero passport species is invalid".to_owned());
    }
    if passport.class.chars().count() > MAX_PASSPORT_LABEL_CHARS
        || passport.class.chars().any(char::is_control)
    {
        return Err("hero passport class is invalid".to_owned());
    }
    if passport.chronicle.len() > MAX_HERO_CHRONICLE_ENTRIES {
        let keep_from = passport.chronicle.len() - MAX_HERO_CHRONICLE_ENTRIES;
        passport.chronicle.drain(..keep_from);
    }
    passport
        .carry_over
        .items
        .retain(|item| !item.item_id.trim().is_empty() && item.qty > 0);
    passport.carry_over.items.truncate(MAX_CARRIED_ITEMS);
    passport
        .fears_and_scars
        .retain(|entry| !entry.trim().is_empty());
    passport.fears_and_scars.truncate(MAX_HERO_FEARS);
    Ok(passport)
}

/// Merges `incoming` fears/scars into `target`, deduplicating case-insensitively and capping at
/// `MAX_HERO_FEARS`.
pub(crate) fn merge_fears(target: &mut Vec<String>, incoming: &[String]) {
    for raw in incoming {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !target
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
            && target.len() < MAX_HERO_FEARS
        {
            target.push(trimmed.to_owned());
        }
    }
}

/// Merges `earned` carry-over rewards into `target`, combining duplicate `item_id` quantities and
/// enforcing `MAX_CARRIED_ITEMS`.
pub(crate) fn merge_carry_over(target: &mut HeroCarryOver, earned: HeroCarryOver) {
    target.gold_cp = target.gold_cp.saturating_add(earned.gold_cp);
    target.xp = target.xp.saturating_add(earned.xp);
    for incoming in earned.items {
        if incoming.item_id.trim().is_empty() || incoming.qty == 0 {
            continue;
        }
        if let Some(existing) = target
            .items
            .iter_mut()
            .find(|item| item.item_id == incoming.item_id)
        {
            existing.qty = existing.qty.saturating_add(incoming.qty);
        } else if target.items.len() < MAX_CARRIED_ITEMS {
            target.items.push(CarriedItem {
                item_id: incoming.item_id,
                name: incoming.name,
                qty: incoming.qty,
            });
        }
    }
}

const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn encode_base64url(input: &[u8], out: &mut String) {
    let (chunks, remainder) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(B64_URL[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_URL[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64_URL[((n >> 6) & 0x3f) as usize] as char);
        out.push(B64_URL[(n & 0x3f) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(B64_URL[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64_URL[((n >> 12) & 0x3f) as usize] as char);
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(B64_URL[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64_URL[((n >> 12) & 0x3f) as usize] as char);
            out.push(B64_URL[((n >> 6) & 0x3f) as usize] as char);
        }
        _ => {}
    }
}

fn decode_val(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

fn decode_base64url(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.trim_end_matches('=').as_bytes();
    if bytes.len() % 4 == 1 {
        return Err("invalid base64url length".to_owned());
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let (chunks, remainder) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let a = decode_val(chunk[0]).ok_or_else(|| "invalid base64url character".to_owned())?;
        let b = decode_val(chunk[1]).ok_or_else(|| "invalid base64url character".to_owned())?;
        let c = decode_val(chunk[2]).ok_or_else(|| "invalid base64url character".to_owned())?;
        let d = decode_val(chunk[3]).ok_or_else(|| "invalid base64url character".to_owned())?;
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
    }
    match remainder {
        [a, b] => {
            let a = decode_val(*a).ok_or_else(|| "invalid base64url character".to_owned())?;
            let b = decode_val(*b).ok_or_else(|| "invalid base64url character".to_owned())?;
            let n = (a << 18) | (b << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        [a, b, c] => {
            let a = decode_val(*a).ok_or_else(|| "invalid base64url character".to_owned())?;
            let b = decode_val(*b).ok_or_else(|| "invalid base64url character".to_owned())?;
            let c = decode_val(*c).ok_or_else(|| "invalid base64url character".to_owned())?;
            let n = (a << 18) | (b << 12) | (c << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => {}
    }
    Ok(out)
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK_LEN: usize = 64;
    let mut key_block = [0u8; BLOCK_LEN];
    if key.len() > BLOCK_LEN {
        let hashed = Sha256::digest(key);
        key_block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK_LEN];
    let mut opad = [0x5cu8; BLOCK_LEN];
    for ((i_byte, o_byte), &k_byte) in ipad.iter_mut().zip(opad.iter_mut()).zip(&key_block) {
        *i_byte ^= k_byte;
        *o_byte ^= k_byte;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let outer_digest = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer_digest);
    out
}

fn ct_eq_32(left: &[u8; 32], right: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&lhs, &rhs) in left.iter().zip(right.iter()) {
        diff |= lhs ^ rhs;
    }
    diff == 0
}

fn encode_lower_hex_32(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn decode_lower_hex_32(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let (pairs, _) = bytes.as_chunks::<2>();
    for (slot, pair) in out.iter_mut().zip(pairs) {
        let hi = decode_lower_hex_nibble(pair[0])?;
        let lo = decode_lower_hex_nibble(pair[1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn decode_lower_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use df_playground::seat::wire::{
        CarriedItem, HeroCarryOver, HeroChronicleEntry, MAX_HERO_CHRONICLE_ENTRIES,
    };

    use super::{HeroPassportV1, MAX_PASSPORT_CODE_BYTES, decode, encode, merge_carry_over};
    use crate::seat::book::{Books, Holder};
    use crate::seat::key::KeyHash;

    #[test]
    fn passport_round_trips_and_rejects_bad_inputs() {
        let passport = HeroPassportV1 {
            version: 1,
            name: "Lyra Dawn".to_owned(),
            species: "Elf".to_owned(),
            class: "Wizard".to_owned(),
            portrait: Some("lyra.png".to_owned()),
            pack: Default::default(),
            locked: true,
            look: None,
            backstory: Default::default(),
            base_backstory: Default::default(),
            base_picks: Default::default(),
            chronicle: vec![HeroChronicleEntry {
                adventure_id: "bell-before-dusk".to_owned(),
                title: "The Bell Before Dusk".to_owned(),
                summary: "Cleared Sylvi's name at the River Gate.".to_owned(),
                recorded_at_ms: 1_000,
                fears_and_scars: vec!["Dread of flooded catacombs".to_owned()],
            }],
            carry_over: HeroCarryOver {
                gold_cp: 10_000,
                xp: 300,
                items: vec![CarriedItem {
                    item_id: "healing-potion".to_owned(),
                    name: "Potion of Healing".to_owned(),
                    qty: 2,
                }],
            },
            account_id: Some("acct_123".to_owned()),
            fears_and_scars: vec!["Dread of flooded catacombs".to_owned()],
        };
        let code = encode(&passport).expect("encodes");
        assert!(code.starts_with("DFHERO1:"));
        let decoded = decode(&code).expect("decodes");
        assert_eq!(decoded, passport);

        assert!(decode("WRONG:abc").is_err());
        assert!(decode("DFHERO1:!!!").is_err());
        let oversized = format!("DFHERO1:{}", "A".repeat(MAX_PASSPORT_CODE_BYTES + 10));
        assert!(decode(&oversized).is_err());
    }

    #[test]
    fn chronicle_cap_carry_over_merge_management_and_cross_account_transfer() {
        let mut books = Books::default();
        let alice = KeyHash::of("alice-phone-key");
        let bob = KeyHash::of("bob-phone-key");
        books.seat(&alice, 1, Holder::Guest, "Alice", 10);
        books.seat(&bob, 2, Holder::Guest, "Bob", 20);

        let hero = books
            .add_hero(1, "Vix", "Elf", "Fighter")
            .expect("creates hero");

        // 1. Append more than MAX_HERO_CHRONICLE_ENTRIES and verify newest are kept + loot merges.
        for i in 0..(MAX_HERO_CHRONICLE_ENTRIES + 2) {
            let entry = HeroChronicleEntry {
                adventure_id: format!("adv-{i}"),
                title: format!("Adventure {i}"),
                summary: format!("Survived tale {i}."),
                recorded_at_ms: i as u64,
                fears_and_scars: vec![format!("Scar from tale {i}")],
            };
            let carry = Some(HeroCarryOver {
                gold_cp: 500,
                xp: 50,
                items: vec![CarriedItem {
                    item_id: "torch".to_owned(),
                    name: "Torch".to_owned(),
                    qty: 1,
                }],
            });
            let updated = books
                .append_chronicle(&alice, hero.id, entry, carry)
                .expect("appends chronicle");
            assert!(updated.chronicle.len() <= MAX_HERO_CHRONICLE_ENTRIES);
        }
        let alice_heroes = books.heroes_of(&alice).expect("lists alice heroes");
        assert_eq!(alice_heroes[0].chronicle.len(), MAX_HERO_CHRONICLE_ENTRIES);
        assert_eq!(alice_heroes[0].chronicle[0].adventure_id, "adv-2");
        assert_eq!(alice_heroes[0].carry_over.gold_cp, 5_000);
        assert_eq!(alice_heroes[0].carry_over.items[0].qty, 10);

        // 2. Rename & ownership enforcement.
        assert!(
            books
                .rename_hero(&bob, hero.id, "Stolen".to_owned())
                .is_err()
        );
        let renamed = books
            .rename_hero(&alice, hero.id, "Vix the Bold".to_owned())
            .expect("renames own hero");
        assert_eq!(renamed.name, "Vix the Bold");

        // 3. Export from Alice and import onto Bob's phone (cross-device / cross-account).
        let code = books
            .export_hero(&alice, hero.id)
            .expect("exports passport");
        let imported = books
            .import_hero(&bob, &code, 999)
            .expect("imports onto bob");
        assert_ne!(imported.id, hero.id);
        assert_eq!(imported.name, "Vix the Bold");
        assert_eq!(imported.chronicle.len(), MAX_HERO_CHRONICLE_ENTRIES);
        assert_eq!(imported.carry_over.gold_cp, 5_000);

        // 4. Cross-account linking: an unauthenticated guest cannot claim an arbitrary raw
        // account_id, while a signed DFACCT1 grant verifies and links Alice's hero so a second
        // device signed into the same account immediately sees and can choose that hero.
        const SECRET: &[u8] = b"passport-test-account-secret-0123456789";
        assert!(
            crate::seat::book::VerifiedAccountId::resolve(None, "acct_shared", Some(SECRET), 5_000)
                .is_err()
        );
        let grant_token = df_campaign::account_grant::mint(
            SECRET,
            &df_campaign::account_grant::AccountGrantClaims {
                account_id: "acct_shared".to_owned(),
                display_name: "Alice".to_owned(),
                role: df_campaign::account_grant::AccountRole::Player,
                table_id: None,
                account_balance_micro_usd: None,
                issued_at_ms: 1_000,
                expires_at_ms: 10_000,
            },
        )
        .expect("mints grant");
        let verified =
            crate::seat::book::VerifiedAccountId::resolve(None, &grant_token, Some(SECRET), 5_000)
                .expect("verifies grant");
        let linked = books
            .link_seat_hero_account(&alice, hero.id, &verified)
            .expect("links account");
        assert_eq!(linked.account_id.as_deref(), Some("acct_shared"));
        let alice_phone_2 = KeyHash::of("alice-second-phone");
        books.seat_with_account(&alice_phone_2, 3, "Alice", "acct_shared".to_owned(), 1_000);
        let synced = books
            .heroes_of(&alice_phone_2)
            .expect("lists cross-device heroes");
        assert_eq!(synced.len(), 1);
        assert_eq!(synced[0].id, hero.id);
        assert_eq!(synced[0].carry_over.gold_cp, 5_000);
        assert!(!synced[0].fears_and_scars.is_empty());
        books
            .choose_hero(&alice_phone_2, hero.id)
            .expect("second device can choose account hero");

        // 5. Delete enforcement: Bob cannot delete Alice's hero; Alice can delete her own.
        assert!(books.delete_hero(&bob, hero.id).is_err());
        books
            .delete_hero(&alice, hero.id)
            .expect("deletes own hero");
        assert!(books.heroes_of(&alice).expect("lists").is_empty());
    }

    #[test]
    fn import_strips_untrusted_media_and_account_id_and_decode_validates_labels() {
        use df_playground::look::wire::{HeroPack, PackStatus};

        let forged = HeroPassportV1 {
            version: 1,
            name: "Lyra Dawn".to_owned(),
            species: "Elf".to_owned(),
            class: "Wizard".to_owned(),
            portrait: Some("../secret-portrait.png".to_owned()),
            pack: HeroPack {
                sheet: PackStatus::Ready {
                    picture: "other-player-sheet.png".to_owned(),
                },
                headshot: PackStatus::Ready {
                    picture: "other-player-headshot.png".to_owned(),
                },
                portrait: PackStatus::Ready {
                    picture: "other-player-portrait.png".to_owned(),
                },
                ready: PackStatus::Ready {
                    picture: "other-player-ready.png".to_owned(),
                },
            },
            locked: true,
            look: None,
            backstory: Default::default(),
            base_backstory: Default::default(),
            base_picks: Default::default(),
            chronicle: Vec::new(),
            carry_over: Default::default(),
            account_id: Some("victim_acct".to_owned()),
            fears_and_scars: Vec::new(),
        };
        let code = encode(&forged).expect("encodes forged passport");

        let mut books = Books::default();
        let guest = KeyHash::of("guest-phone");
        let signed_in = KeyHash::of("signed-in-phone");
        books.seat(&guest, 1, Holder::Guest, "Guest", 10);
        books.seat_with_account(&signed_in, 2, "SignedIn", "acct_caller".to_owned(), 20);

        // Guest import strips portrait, pack, and forged account_id.
        let guest_hero = books
            .import_hero(&guest, &code, 100)
            .expect("guest imports");
        assert_eq!(guest_hero.portrait, None);
        assert_eq!(guest_hero.pack, HeroPack::default());
        assert_eq!(guest_hero.account_id, None);

        // Authenticated import binds strictly to caller's account_id, never decoded.account_id.
        let acct_hero = books
            .import_hero(&signed_in, &code, 200)
            .expect("signed-in imports");
        assert_eq!(acct_hero.portrait, None);
        assert_eq!(acct_hero.pack, HeroPack::default());
        assert_eq!(acct_hero.account_id.as_deref(), Some("acct_caller"));

        // Invalid name, oversized species, and oversized class are rejected by decode().
        let bad_name = encode(&HeroPassportV1 {
            name: "<script>alert(1)</script>".to_owned(),
            ..forged.clone()
        })
        .expect("encodes");
        assert!(decode(&bad_name).is_err());

        let long_species = encode(&HeroPassportV1 {
            species: "E".repeat(65),
            ..forged.clone()
        })
        .expect("encodes");
        assert!(decode(&long_species).is_err());

        let long_class = encode(&HeroPassportV1 {
            class: "W".repeat(65),
            ..forged
        })
        .expect("encodes");
        assert!(decode(&long_class).is_err());
    }

    #[test]
    fn merge_carry_over_combines_duplicate_items() {
        let mut target = HeroCarryOver::default();
        merge_carry_over(
            &mut target,
            HeroCarryOver {
                gold_cp: 250,
                xp: 100,
                items: vec![CarriedItem {
                    item_id: "rope".to_owned(),
                    name: "Hempen Rope".to_owned(),
                    qty: 1,
                }],
            },
        );
        merge_carry_over(
            &mut target,
            HeroCarryOver {
                gold_cp: 150,
                xp: 200,
                items: vec![CarriedItem {
                    item_id: "rope".to_owned(),
                    name: "Hempen Rope".to_owned(),
                    qty: 2,
                }],
            },
        );
        assert_eq!(target.gold_cp, 400);
        assert_eq!(target.xp, 300);
        assert_eq!(target.items.len(), 1);
        assert_eq!(target.items[0].qty, 3);
    }

    #[test]
    fn unsigned_and_tampered_passports_cannot_inject_carry_over_or_lock_state() {
        use super::{PassportKey, decode_verified, encode_signed};

        let mut books = Books::default();
        let alice = KeyHash::of("alice-signed-key");
        let bob = KeyHash::of("bob-import-key");
        books.seat(&alice, 1, Holder::Guest, "Alice", 10);
        books.seat(&bob, 2, Holder::Guest, "Bob", 20);

        // 1. Unsigned client-crafted passport claiming huge gold, XP, items, and locked=true.
        let forged = HeroPassportV1 {
            version: 1,
            name: "Midas Fraud".to_owned(),
            species: "Human".to_owned(),
            class: "Rogue".to_owned(),
            portrait: None,
            pack: Default::default(),
            locked: true,
            look: None,
            backstory: Default::default(),
            base_backstory: Default::default(),
            base_picks: Default::default(),
            chronicle: Vec::new(),
            carry_over: HeroCarryOver {
                gold_cp: 999_999_900,
                xp: 500_000,
                items: vec![CarriedItem {
                    item_id: "vorpal-sword".to_owned(),
                    name: "Vorpal Sword".to_owned(),
                    qty: 5,
                }],
            },
            account_id: None,
            fears_and_scars: Vec::new(),
        };
        let unsigned_code = encode(&forged).expect("encodes unsigned");
        let imported_unsigned = books
            .import_hero(&bob, &unsigned_code, 100)
            .expect("imports cosmetic build safely");
        assert_eq!(imported_unsigned.carry_over, HeroCarryOver::default());
        assert!(
            !books.hero(imported_unsigned.id).expect("stored").locked,
            "unsigned passport must reset locked=false"
        );

        // 2. Passport signed with a foreign key also strips carry_over and locked.
        let foreign_key = PassportKey::from_secret("foreign-server-secret-0123456789").unwrap();
        let foreign_code = encode_signed(&forged, &foreign_key).expect("encodes foreign signed");
        let imported_foreign = books
            .import_hero(&bob, &foreign_code, 101)
            .expect("imports foreign build safely");
        assert_eq!(imported_foreign.carry_over, HeroCarryOver::default());
        assert!(
            !books.hero(imported_foreign.id).expect("stored").locked,
            "foreign-signed passport must reset locked=false"
        );

        // 3. Legitimate server-exported hero preserves carry_over and locked state on round-trip.
        let earned_hero = books
            .add_hero(1, "Sera Vale", "Elf", "Ranger")
            .expect("adds hero");
        books
            .lock_hero(earned_hero.id, None, None)
            .expect("locks hero");
        books
            .append_chronicle(
                &alice,
                earned_hero.id,
                HeroChronicleEntry {
                    adventure_id: "adv-1".to_owned(),
                    title: "River Gate".to_owned(),
                    summary: "Held the bridge.".to_owned(),
                    recorded_at_ms: 50,
                    fears_and_scars: Vec::new(),
                },
                Some(HeroCarryOver {
                    gold_cp: 2_500,
                    xp: 450,
                    items: vec![CarriedItem {
                        item_id: "healing-potion".to_owned(),
                        name: "Potion of Healing".to_owned(),
                        qty: 2,
                    }],
                }),
            )
            .expect("records carry_over");
        let signed_code = books
            .export_hero(&alice, earned_hero.id)
            .expect("exports server-signed passport");
        assert!(signed_code.contains('.'));
        let imported_valid = books
            .import_hero(&bob, &signed_code, 200)
            .expect("imports validly signed passport");
        assert_eq!(imported_valid.carry_over.gold_cp, 2_500);
        assert_eq!(imported_valid.carry_over.xp, 450);
        assert_eq!(imported_valid.carry_over.items.len(), 1);
        assert_eq!(imported_valid.carry_over.items[0].qty, 2);
        assert!(
            books.hero(imported_valid.id).expect("stored").locked,
            "server-signed passport must preserve locked=true"
        );

        // 4. Tampering with the MAC or swapping payload under an existing MAC strips privileges.
        let mut tampered_mac = signed_code.clone();
        let replacement = if tampered_mac.ends_with('0') {
            '1'
        } else {
            '0'
        };
        tampered_mac.pop();
        tampered_mac.push(replacement);
        let imported_tampered_mac = books
            .import_hero(&bob, &tampered_mac, 201)
            .expect("imports tampered-mac build safely");
        assert_eq!(imported_tampered_mac.carry_over, HeroCarryOver::default());
        assert!(!books.hero(imported_tampered_mac.id).expect("stored").locked);

        let (_, valid_mac) = signed_code.split_once('.').expect("has mac");
        let swapped_payload = format!("{unsigned_code}.{valid_mac}");
        let imported_swapped = books
            .import_hero(&bob, &swapped_payload, 202)
            .expect("imports swapped-payload build safely");
        assert_eq!(imported_swapped.carry_over, HeroCarryOver::default());
        assert!(!books.hero(imported_swapped.id).expect("stored").locked);

        // Verify decode_verified directly distinguishes authentic vs forged codes.
        let key = PassportKey::from_secret("unit-test-passport-secret-0123456789").unwrap();
        let signed = encode_signed(&forged, &key).expect("signs");
        assert!(decode_verified(&signed, &key).expect("decodes").authentic);
        assert!(
            !decode_verified(&unsigned_code, &key)
                .expect("decodes")
                .authentic
        );
        assert!(
            !decode_verified(&signed, &foreign_key)
                .expect("decodes")
                .authentic
        );
    }
}

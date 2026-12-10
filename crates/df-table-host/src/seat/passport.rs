//! Portable hero passport encoding/decoding (`DFHERO1:<base64url>`).
//!
//! Allows any player to export an owned hero (name, species, class, backstory, chronicle,
//! carry-over loot, build picks, look draft, and portrait/pack metadata) and import it on another
//! phone, account, or table host without external dependencies.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use df_playground::look::wire::{HeroPack, LookDraft};
use df_playground::pages::creation::HeroBackstory;
use df_playground::seat::wire::{
    CarriedItem, HeroCarryOver, HeroChronicleEntry, MAX_HERO_CHRONICLE_ENTRIES,
};

/// Prefix for version-1 portable hero passport codes.
pub(crate) const PASSPORT_PREFIX: &str = "DFHERO1:";
/// Maximum accepted passport code length (32 KiB) to bound decode memory.
pub(crate) const MAX_PASSPORT_CODE_BYTES: usize = 32 * 1024;
/// Maximum number of carried items accepted in a single passport.
pub(crate) const MAX_CARRIED_ITEMS: usize = 64;
/// Maximum number of persistent fears/scars retained per hero.
pub(crate) const MAX_HERO_FEARS: usize = 16;
/// Maximum character length accepted for passport name, species, and class labels.
pub(crate) const MAX_PASSPORT_LABEL_CHARS: usize = 64;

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

/// Encodes `passport` as `DFHERO1:<base64url-no-pad>`.
pub(crate) fn encode(passport: &HeroPassportV1) -> Result<String, String> {
    let json = serde_json::to_vec(passport).map_err(|error| error.to_string())?;
    let mut out = String::with_capacity(PASSPORT_PREFIX.len() + (json.len() * 4).div_ceil(3));
    out.push_str(PASSPORT_PREFIX);
    encode_base64url(&json, &mut out);
    if out.len() > MAX_PASSPORT_CODE_BYTES {
        return Err("hero passport exceeds maximum portable size".to_owned());
    }
    Ok(out)
}

/// Decodes and validates a `DFHERO1:<base64url>` passport code.
pub(crate) fn decode(code: &str) -> Result<HeroPassportV1, String> {
    let trimmed = code.trim();
    if trimmed.len() > MAX_PASSPORT_CODE_BYTES {
        return Err("hero passport is too large".to_owned());
    }
    let payload = trimmed
        .strip_prefix(PASSPORT_PREFIX)
        .ok_or_else(|| "hero passport must start with DFHERO1:".to_owned())?;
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
    let mut chunks = input.chunks_exact(3);
    for chunk in chunks.by_ref() {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(B64_URL[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_URL[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64_URL[((n >> 6) & 0x3f) as usize] as char);
        out.push(B64_URL[(n & 0x3f) as usize] as char);
    }
    match chunks.remainder() {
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
    let mut chunks = bytes.chunks_exact(4);
    for chunk in chunks.by_ref() {
        let a = decode_val(chunk[0]).ok_or_else(|| "invalid base64url character".to_owned())?;
        let b = decode_val(chunk[1]).ok_or_else(|| "invalid base64url character".to_owned())?;
        let c = decode_val(chunk[2]).ok_or_else(|| "invalid base64url character".to_owned())?;
        let d = decode_val(chunk[3]).ok_or_else(|| "invalid base64url character".to_owned())?;
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
    }
    match chunks.remainder() {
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
}

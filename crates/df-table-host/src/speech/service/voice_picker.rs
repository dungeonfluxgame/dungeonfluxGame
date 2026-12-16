//! Deterministic NPC voice selection, stock voice metadata, age/gender fit scoring, and audit
//! redaction helpers.

use df_providers::SupplierVoice;

use super::profile::{VoiceAge, VoiceGender};
use crate::speech::voices::{VoiceBook, check_character, check_voice};

/// Optional environment override for a male child voice id when [`VoiceAge::Child`] is requested.
pub(in crate::speech) const CHILD_MALE_VOICE_VARIABLE: &str = "DF_ELEVENLABS_CHILD_MALE_VOICE";
/// Optional environment override for a female child voice id when [`VoiceAge::Child`] is requested.
pub(in crate::speech) const CHILD_FEMALE_VOICE_VARIABLE: &str = "DF_ELEVENLABS_CHILD_FEMALE_VOICE";

/// Curated ElevenLabs Voice Library male child voice ids, preferred when present in the
/// account's listed voices so fresh accounts never fail with 404.
const CURATED_CHILD_MALE_VOICE_IDS: &[&str] = &[
    "Xb3zeLrTi6F4ziIcXdwk", // Austin - Timid and Casual (young boy)
    "loY1uopAz31XyhAEhNSa", // Valf (very young playful boy)
    "XjGYkUkzth8BPs29fmcV", // Teddy Twinkle (little boy)
];

/// Curated ElevenLabs Voice Library female child voice ids, preferred when present in the
/// account's listed voices so fresh accounts never fail with 404.
const CURATED_CHILD_FEMALE_VOICE_IDS: &[&str] = &[
    "nDJIICjR9zfJExIFeSCN", // Emmaline - young British girl
    "MkTSSXNgnBULS6ek4pon", // Tilly (young high-pitched kid)
    "h5EerLZbdVHFXe9rEGjM", // Georgia K (young British child)
];

/// Curated ElevenLabs Voice Library neutral/youthful child voice ids, preferred when present in
/// the account's listed voices.
const CURATED_CHILD_NEUTRAL_VOICE_IDS: &[&str] = &[
    "emSmWzY0c0xtx5IFMCVv", // Sarah - Fun, Open-minded and Youthful
];

/// Built-in ElevenLabs stock female voice ids used when `GET /v1/voices` is unavailable or
/// returns unlabeled voices, so a female character is never assigned a male voice such as Brian.
const STOCK_FEMALE_VOICE_IDS: &[&str] = &[
    "EXAVITQu4vr4xnSDxMaL", // Sarah
    "Xb7hH8MSUJpSbSDYk0k2", // Alice
    "pFZP5JQG7iQjIQuC4Bku", // Lily
    "XrExE9yKIg1WjnnlVkGX", // Matilda
    "cgSgspJ2msm6clMCkdW9", // Jessica
    "FGY2WhTYpPnrIDTdsKH5", // Laura
    "hpp4J3VqNfWAUOO0d1Us", // Bella
    "21m00Tcm4TlvDq8ikWAM", // Rachel
    "AZnzlk1XvdvUeBnXmlld", // Domi
    "MF3mGyEYCl7XYWbV9V6O", // Elli
    "ThT5KcBeYPX3keUQqHPh", // Dorothy
    "jsCqWAovK2LkecY7zXl4", // Freya
];

/// Built-in ElevenLabs stock male voice ids used when `GET /v1/voices` is unavailable or returns
/// unlabeled voices, and to detect gender mismatches on persisted voices (e.g. Brian).
const STOCK_MALE_VOICE_IDS: &[&str] = &[
    "JBFqnCBsd6RMkjVDRZzb", // George
    "CwhRBWXzGAHq8TQ4Fs17", // Roger
    "N2lVS1w4EtoT3dr4eOWO", // Callum
    "TX3LPaxmHKxFdv7VOQHJ", // Liam
    "bIHbv24MWmeRgasZH58o", // Will
    "IKne3meq5aSn9XLyUdCD", // Charlie
    "SOYHLrjzK2X1ezoPC6cr", // Harry
    "iP95p4xoKVk53GoZ742B", // Chris
    "pqHfZKP75CvOlQylNhV4", // Bill
    "onwK4e9ZLuTAKqWW03F9", // Daniel
    "nPczCjzI2devNBz1zQrb", // Brian
    "cjVigY5qzO86Huf0OWal", // Eric
];

/// Built-in ElevenLabs stock neutral/non-binary voice ids.
const STOCK_NEUTRAL_VOICE_IDS: &[&str] = &[
    "SAz9YHcvj6GT2YYXdXww", // River
];

/// Premade ElevenLabs youthful male voice ids (always available on every account; used as a safe
/// fallback for [`VoiceAge::Child`] when no child voice is listed).
const STOCK_YOUNG_MALE_VOICE_IDS: &[&str] = &[
    "TX3LPaxmHKxFdv7VOQHJ", // Liam
    "bIHbv24MWmeRgasZH58o", // Will
    "SOYHLrjzK2X1ezoPC6cr", // Harry
];

/// Premade ElevenLabs youthful female voice ids (always available on every account; used as a
/// safe fallback for [`VoiceAge::Child`] when no child voice is listed).
const STOCK_YOUNG_FEMALE_VOICE_IDS: &[&str] = &[
    "EXAVITQu4vr4xnSDxMaL", // Sarah
    "cgSgspJ2msm6clMCkdW9", // Jessica
    "FGY2WhTYpPnrIDTdsKH5", // Laura
    "hpp4J3VqNfWAUOO0d1Us", // Bella
    "21m00Tcm4TlvDq8ikWAM", // Rachel
    "MF3mGyEYCl7XYWbV9V6O", // Elli
    "ThT5KcBeYPX3keUQqHPh", // Dorothy
    "jsCqWAovK2LkecY7zXl4", // Freya
];

/// Premade ElevenLabs older/mature male voice ids (fallback for [`VoiceAge::Elder`] when the
/// voice list is unavailable or unlabeled).
const STOCK_MATURE_MALE_VOICE_IDS: &[&str] = &[
    "pqHfZKP75CvOlQylNhV4", // Bill
    "JBFqnCBsd6RMkjVDRZzb", // George
    "CwhRBWXzGAHq8TQ4Fs17", // Roger
    "onwK4e9ZLuTAKqWW03F9", // Daniel
    "nPczCjzI2devNBz1zQrb", // Brian
];

/// Premade ElevenLabs mature female voice ids (fallback for [`VoiceAge::Elder`] when the voice
/// list is unavailable or unlabeled).
const STOCK_MATURE_FEMALE_VOICE_IDS: &[&str] = &[
    "Xb7hH8MSUJpSbSDYk0k2", // Alice
    "pFZP5JQG7iQjIQuC4Bku", // Lily
    "XrExE9yKIg1WjnnlVkGX", // Matilda
];

/// Normalizes an NPC display name into a valid `PersonaId` slug for per-session voice tracking.
pub(super) fn npc_voice_slug(name: &str) -> Option<String> {
    let mut slug = String::new();
    let mut prev_underscore = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !slug.is_empty() && !prev_underscore {
            slug.push('_');
            prev_underscore = true;
        }
        if slug.len() >= 40 {
            break;
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    if slug.is_empty() || check_character(&slug).is_err() {
        return None;
    }
    Some(slug)
}

/// Optional per-gender child voice id overrides read from environment variables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::speech) struct ChildVoiceOverrides {
    pub(in crate::speech) male: Option<String>,
    pub(in crate::speech) female: Option<String>,
}

impl ChildVoiceOverrides {
    pub(super) fn from_environment() -> Self {
        Self {
            male: env_voice(CHILD_MALE_VOICE_VARIABLE),
            female: env_voice(CHILD_FEMALE_VOICE_VARIABLE),
        }
    }

    fn for_gender(&self, gender: VoiceGender) -> Option<&str> {
        match gender {
            VoiceGender::Male => self.male.as_deref(),
            VoiceGender::Female => self.female.as_deref(),
            VoiceGender::Neutral => self.female.as_deref().or(self.male.as_deref()),
        }
    }
}

fn env_voice(variable: &str) -> Option<String> {
    let voice = crate::environment::text(variable)?;
    check_voice(&voice).ok()?;
    Some(voice)
}

/// Inputs for deterministic non-narrator NPC voice selection.
pub(in crate::speech) struct VoicePickContext<'a> {
    pub(in crate::speech) narrator_voice: Option<&'a str>,
    pub(in crate::speech) in_use: &'a [String],
    pub(in crate::speech) listed: &'a [SupplierVoice],
    pub(in crate::speech) book: &'a VoiceBook,
    pub(in crate::speech) child_overrides: &'a ChildVoiceOverrides,
}

/// Normalized `labels.age` band from the supplier's voice catalog metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SupplierAgeLabel {
    Child,
    Young,
    MiddleAged,
    Old,
}

fn supplier_label_age(voice: &SupplierVoice) -> Option<SupplierAgeLabel> {
    let raw = voice
        .labels()
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("age"))
        .map(|(_, value)| value.as_str())?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "child" | "kid" | "youth" => Some(SupplierAgeLabel::Child),
        "young" => Some(SupplierAgeLabel::Young),
        "middle_aged" | "middle aged" | "adult" => Some(SupplierAgeLabel::MiddleAged),
        "old" | "elder" | "elderly" | "senior" => Some(SupplierAgeLabel::Old),
        _ => None,
    }
}

fn is_any_curated_child_voice(voice_id: &str) -> bool {
    CURATED_CHILD_MALE_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_FEMALE_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_NEUTRAL_VOICE_IDS.contains(&voice_id)
}

fn is_curated_child_voice_for_gender(voice_id: &str, gender: VoiceGender) -> bool {
    match gender {
        VoiceGender::Male => CURATED_CHILD_MALE_VOICE_IDS.contains(&voice_id),
        VoiceGender::Female => CURATED_CHILD_FEMALE_VOICE_IDS.contains(&voice_id),
        VoiceGender::Neutral => is_any_curated_child_voice(voice_id),
    }
}

fn is_child_voice(voice_id: &str, listed: &[SupplierVoice]) -> bool {
    is_any_curated_child_voice(voice_id)
        || listed
            .iter()
            .find(|voice| voice.voice_id() == voice_id)
            .and_then(supplier_label_age)
            == Some(SupplierAgeLabel::Child)
}

fn stock_voice_gender(voice_id: &str) -> Option<VoiceGender> {
    if STOCK_FEMALE_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_FEMALE_VOICE_IDS.contains(&voice_id)
    {
        Some(VoiceGender::Female)
    } else if STOCK_MALE_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_MALE_VOICE_IDS.contains(&voice_id)
    {
        Some(VoiceGender::Male)
    } else if STOCK_NEUTRAL_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_NEUTRAL_VOICE_IDS.contains(&voice_id)
    {
        Some(VoiceGender::Neutral)
    } else {
        None
    }
}

fn supplier_label_gender(voice: &SupplierVoice) -> Option<VoiceGender> {
    let raw = voice
        .labels()
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("gender"))
        .map(|(_, value)| value.as_str())?;
    if let Some(gender) = VoiceGender::from_key(raw) {
        return Some(gender);
    }
    match raw.trim().to_ascii_lowercase().as_str() {
        "non-binary" | "nonbinary" => Some(VoiceGender::Neutral),
        _ => None,
    }
}

pub(super) fn known_voice_gender(voice_id: &str, listed: &[SupplierVoice]) -> Option<VoiceGender> {
    listed
        .iter()
        .find(|voice| voice.voice_id() == voice_id)
        .and_then(supplier_label_gender)
        .or_else(|| stock_voice_gender(voice_id))
}

fn stock_voices_for_gender(gender: VoiceGender) -> &'static [&'static str] {
    match gender {
        VoiceGender::Female => STOCK_FEMALE_VOICE_IDS,
        VoiceGender::Male => STOCK_MALE_VOICE_IDS,
        VoiceGender::Neutral => STOCK_NEUTRAL_VOICE_IDS,
    }
}

fn stock_young_voices_for_gender(gender: VoiceGender) -> &'static [&'static str] {
    match gender {
        VoiceGender::Female => STOCK_YOUNG_FEMALE_VOICE_IDS,
        VoiceGender::Male => STOCK_YOUNG_MALE_VOICE_IDS,
        VoiceGender::Neutral => STOCK_NEUTRAL_VOICE_IDS,
    }
}

fn stock_mature_voices_for_gender(gender: VoiceGender) -> &'static [&'static str] {
    match gender {
        VoiceGender::Female => STOCK_MATURE_FEMALE_VOICE_IDS,
        VoiceGender::Male => STOCK_MATURE_MALE_VOICE_IDS,
        VoiceGender::Neutral => STOCK_NEUTRAL_VOICE_IDS,
    }
}

pub(super) fn matches_profile_without_catalog(
    voice_id: &str,
    gender: VoiceGender,
    age: VoiceAge,
    child_overrides: &ChildVoiceOverrides,
) -> bool {
    let gender_ok = gender == VoiceGender::Neutral || stock_voice_gender(voice_id) == Some(gender);
    match age {
        VoiceAge::Adult => gender_ok && !is_any_curated_child_voice(voice_id),
        VoiceAge::Child => {
            child_overrides.for_gender(gender) == Some(voice_id)
                || is_curated_child_voice_for_gender(voice_id, gender)
        }
        VoiceAge::Elder => false,
    }
}

pub(super) fn target_age_fit(
    gender: VoiceGender,
    age: VoiceAge,
    child_overrides: &ChildVoiceOverrides,
) -> u8 {
    match age {
        VoiceAge::Child => {
            if child_overrides.for_gender(gender).is_some() {
                4
            } else {
                3
            }
        }
        VoiceAge::Elder => 3,
        VoiceAge::Adult => 2,
    }
}

pub(super) fn voice_age_fit(
    voice_id: &str,
    gender: VoiceGender,
    age: VoiceAge,
    listed: &[SupplierVoice],
    child_overrides: &ChildVoiceOverrides,
) -> u8 {
    let label_age = listed
        .iter()
        .find(|voice| voice.voice_id() == voice_id)
        .and_then(supplier_label_age);
    match age {
        VoiceAge::Child => {
            if child_overrides.for_gender(gender) == Some(voice_id) {
                4
            } else if is_curated_child_voice_for_gender(voice_id, gender)
                || label_age == Some(SupplierAgeLabel::Child)
            {
                3
            } else if label_age == Some(SupplierAgeLabel::Young)
                || (label_age.is_none()
                    && (STOCK_YOUNG_MALE_VOICE_IDS.contains(&voice_id)
                        || STOCK_YOUNG_FEMALE_VOICE_IDS.contains(&voice_id)))
            {
                2
            } else if matches!(
                label_age,
                Some(SupplierAgeLabel::MiddleAged | SupplierAgeLabel::Old)
            ) || STOCK_MATURE_MALE_VOICE_IDS.contains(&voice_id)
                || STOCK_MATURE_FEMALE_VOICE_IDS.contains(&voice_id)
            {
                0
            } else {
                1
            }
        }
        VoiceAge::Elder => {
            if is_child_voice(voice_id, listed) {
                0
            } else if label_age == Some(SupplierAgeLabel::Old) {
                3
            } else if label_age == Some(SupplierAgeLabel::MiddleAged)
                || (label_age.is_none()
                    && (STOCK_MATURE_MALE_VOICE_IDS.contains(&voice_id)
                        || STOCK_MATURE_FEMALE_VOICE_IDS.contains(&voice_id)))
            {
                2
            } else {
                1
            }
        }
        VoiceAge::Adult => {
            if is_child_voice(voice_id, listed) {
                0
            } else {
                2
            }
        }
    }
}

fn pick_hash(npc_id: &str, candidates: &[&str]) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    let index = (fnv1a_32(npc_id.as_bytes()) as usize) % candidates.len();
    Some(candidates[index].to_owned())
}

fn pick_unused_then_any(npc_id: &str, candidates: &[&str], in_use: &[String]) -> Option<String> {
    let unused: Vec<&str> = candidates
        .iter()
        .copied()
        .filter(|voice| !in_use.iter().any(|used| used == voice))
        .collect();
    pick_hash(npc_id, &unused).or_else(|| pick_hash(npc_id, candidates))
}

fn pick_child_voice(
    npc_id: &str,
    gender: VoiceGender,
    ctx: &VoicePickContext<'_>,
) -> Option<String> {
    let is_narrator = |voice: &str| ctx.narrator_voice == Some(voice);
    let is_listed = |voice: &str| ctx.listed.iter().any(|entry| entry.voice_id() == voice);
    let gender_ok = |voice: &str| {
        gender == VoiceGender::Neutral || known_voice_gender(voice, ctx.listed) == Some(gender)
    };

    // 1. Explicit gender-specific env override (operator-configured voice on their account).
    let direct_override = match gender {
        VoiceGender::Male => ctx.child_overrides.male.as_deref(),
        VoiceGender::Female => ctx.child_overrides.female.as_deref(),
        VoiceGender::Neutral => None,
    };
    if let Some(voice) = direct_override
        && !is_narrator(voice)
    {
        return Some(voice.to_owned());
    }

    // 2. Curated ElevenLabs child library voices that exist in the account's listed voices.
    let curated_primary: &[&str] = match gender {
        VoiceGender::Male => CURATED_CHILD_MALE_VOICE_IDS,
        VoiceGender::Female => CURATED_CHILD_FEMALE_VOICE_IDS,
        VoiceGender::Neutral => CURATED_CHILD_NEUTRAL_VOICE_IDS,
    };
    let listed_curated: Vec<&str> = curated_primary
        .iter()
        .copied()
        .filter(|voice| is_listed(voice) && !is_narrator(voice))
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &listed_curated, ctx.in_use) {
        return Some(picked);
    }
    if gender == VoiceGender::Neutral {
        let listed_any_curated: Vec<&str> = CURATED_CHILD_FEMALE_VOICE_IDS
            .iter()
            .chain(CURATED_CHILD_MALE_VOICE_IDS.iter())
            .copied()
            .filter(|voice| is_listed(voice) && !is_narrator(voice))
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &listed_any_curated, ctx.in_use) {
            return Some(picked);
        }
        if let Some(voice) = ctx.child_overrides.for_gender(VoiceGender::Neutral)
            && !is_narrator(voice)
        {
            return Some(voice.to_owned());
        }
    }

    // 3. Account-listed voices explicitly labeled as child/kid/youth.
    let child_labeled: Vec<&str> = ctx
        .listed
        .iter()
        .filter(|voice| {
            let id = voice.voice_id();
            !is_narrator(id)
                && gender_ok(id)
                && supplier_label_age(voice) == Some(SupplierAgeLabel::Child)
        })
        .map(SupplierVoice::voice_id)
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &child_labeled, ctx.in_use) {
        return Some(picked);
    }

    // 4. Account-listed youthful voices (`labels.age == "young"`) so fresh accounts without
    //    added library voices never 404 and still avoid deep middle-aged/old adult voices.
    let young_labeled: Vec<&str> = ctx
        .listed
        .iter()
        .filter(|voice| {
            let id = voice.voice_id();
            !is_narrator(id)
                && gender_ok(id)
                && supplier_label_age(voice) == Some(SupplierAgeLabel::Young)
        })
        .map(SupplierVoice::voice_id)
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &young_labeled, ctx.in_use) {
        return Some(picked);
    }

    // 5. Fallback to gender-matched listed voices, then premade youthful stock voices.
    if gender != VoiceGender::Neutral {
        let listed_matching: Vec<&str> = ctx
            .listed
            .iter()
            .map(SupplierVoice::voice_id)
            .filter(|voice| !is_narrator(voice) && gender_ok(voice))
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &listed_matching, ctx.in_use) {
            return Some(picked);
        }
        let young_stock: Vec<&str> = stock_young_voices_for_gender(gender)
            .iter()
            .copied()
            .filter(|voice| !is_narrator(voice))
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &young_stock, ctx.in_use) {
            return Some(picked);
        }
    }

    None
}

fn pick_elder_voice(
    npc_id: &str,
    gender: VoiceGender,
    ctx: &VoicePickContext<'_>,
) -> Option<String> {
    let is_narrator = |voice: &str| ctx.narrator_voice == Some(voice);
    let gender_ok = |voice: &str| {
        gender == VoiceGender::Neutral || known_voice_gender(voice, ctx.listed) == Some(gender)
    };

    for target_label in [SupplierAgeLabel::Old, SupplierAgeLabel::MiddleAged] {
        let matching: Vec<&str> = ctx
            .listed
            .iter()
            .filter(|voice| {
                let id = voice.voice_id();
                !is_narrator(id)
                    && gender_ok(id)
                    && !is_any_curated_child_voice(id)
                    && supplier_label_age(voice) == Some(target_label)
            })
            .map(SupplierVoice::voice_id)
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &matching, ctx.in_use) {
            return Some(picked);
        }
    }

    if gender != VoiceGender::Neutral {
        let listed_matching: Vec<&str> = ctx
            .listed
            .iter()
            .map(SupplierVoice::voice_id)
            .filter(|voice| {
                !is_narrator(voice) && gender_ok(voice) && !is_child_voice(voice, ctx.listed)
            })
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &listed_matching, ctx.in_use) {
            return Some(picked);
        }
        let mature_stock: Vec<&str> = stock_mature_voices_for_gender(gender)
            .iter()
            .copied()
            .filter(|voice| !is_narrator(voice))
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &mature_stock, ctx.in_use) {
            return Some(picked);
        }
    }

    None
}

/// Picks a deterministic non-narrator voice id for `npc_id`, matching `gender` and `age` first
/// (and falling back to gender-matched premade ElevenLabs voices before ever crossing genders or
/// emitting an unlisted Voice Library id).
pub(in crate::speech) fn pick_distinct_npc_voice(
    npc_id: &str,
    gender: VoiceGender,
    age: VoiceAge,
    ctx: &VoicePickContext<'_>,
) -> Option<String> {
    match age {
        VoiceAge::Child => {
            if let Some(picked) = pick_child_voice(npc_id, gender, ctx) {
                return Some(picked);
            }
        }
        VoiceAge::Elder => {
            if let Some(picked) = pick_elder_voice(npc_id, gender, ctx) {
                return Some(picked);
            }
        }
        VoiceAge::Adult => {}
    }

    let is_narrator = |voice: &str| ctx.narrator_voice == Some(voice);

    if gender != VoiceGender::Neutral {
        let listed_non_child: Vec<&str> = ctx
            .listed
            .iter()
            .map(SupplierVoice::voice_id)
            .filter(|voice| {
                !is_narrator(voice)
                    && !is_child_voice(voice, ctx.listed)
                    && known_voice_gender(voice, ctx.listed) == Some(gender)
            })
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &listed_non_child, ctx.in_use) {
            return Some(picked);
        }
        let stock: Vec<&str> = stock_voices_for_gender(gender)
            .iter()
            .copied()
            .filter(|voice| !is_narrator(voice))
            .collect();
        return pick_unused_then_any(npc_id, &stock, ctx.in_use);
    }

    let listed_non_child: Vec<&str> = ctx
        .listed
        .iter()
        .map(SupplierVoice::voice_id)
        .filter(|voice| !is_narrator(voice) && !is_child_voice(voice, ctx.listed))
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &listed_non_child, ctx.in_use) {
        return Some(picked);
    }
    let listed_any: Vec<&str> = ctx
        .listed
        .iter()
        .map(SupplierVoice::voice_id)
        .filter(|voice| !is_narrator(voice))
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &listed_any, ctx.in_use) {
        return Some(picked);
    }
    let mut pool: Vec<String> = Vec::new();
    for row in ctx.book.rows() {
        if row.character != "narrator" && !is_narrator(&row.voice) && !pool.contains(&row.voice) {
            pool.push(row.voice);
        }
    }
    if pool.is_empty()
        && let Some(default_voice) = ctx.book.default_voice()
        && !is_narrator(default_voice)
    {
        pool.push(default_voice.to_owned());
    }
    if pool.is_empty() {
        return None;
    }
    let index = (fnv1a_32(npc_id.as_bytes()) as usize) % pool.len();
    Some(pool.swap_remove(index))
}

/// Short non-reversible audit tag for a supplier voice id so logs distinguish voices without
/// printing raw opaque supplier ids.
pub(super) fn redact_voice_id(voice_id: &str) -> String {
    if voice_id.is_ascii() && voice_id.len() > 10 {
        format!("{}..{}", &voice_id[..4], &voice_id[voice_id.len() - 4..])
    } else {
        format!("v{:08x}", fnv1a_32(voice_id.as_bytes()))
    }
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    const OFFSET: u32 = 0x811c_9dc5;
    const PRIME: u32 = 0x0100_0193;
    bytes.iter().fold(OFFSET, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(PRIME)
    })
}

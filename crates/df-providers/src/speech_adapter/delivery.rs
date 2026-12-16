//! Expressive vocal delivery modes, emotional intensity, and ElevenLabs `eleven_v3` audio tags.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Minimum character count inside `[...]` for a valid ElevenLabs `eleven_v3` inline audio tag.
const MINIMUM_V3_AUDIO_TAG_CHARACTERS: usize = 2;
/// Maximum character count inside `[...]` for a valid ElevenLabs `eleven_v3` inline audio tag.
const MAXIMUM_V3_AUDIO_TAG_CHARACTERS: usize = 36;
/// Emotional intensity threshold (`0..=100`) at or above which `eleven_v3` uses Creative (`0.0`)
/// stability instead of Natural (`0.5`).
const CREATIVE_STABILITY_INTENSITY_THRESHOLD: u8 = 60;
/// Maximum emotional intensity value represented by [`VoiceExpression::intensity`].
const MAXIMUM_EXPRESSION_INTENSITY: u8 = 100;

/// Closed vocal delivery mode for ElevenLabs TTS (`eleven_v3` inline audio tags and stability).
/// `Neutral` uses `eleven_flash_v2_5` unchanged; expressive variants route to `eleven_v3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VoiceDelivery {
    #[default]
    Neutral,
    Whisper,
    Hushed,
    Urgent,
    Frightened,
    Angry,
    Shouting,
    Warm,
    Sarcastic,
    Solemn,
    Amused,
    Weary,
}

const VOICE_DELIVERY_VARIANTS: &[&str] = &[
    "neutral",
    "whisper",
    "hushed",
    "urgent",
    "frightened",
    "angry",
    "shouting",
    "warm",
    "sarcastic",
    "solemn",
    "amused",
    "weary",
];

impl VoiceDelivery {
    /// Every closed delivery mode in canonical order.
    pub const ALL: [Self; 12] = [
        Self::Neutral,
        Self::Whisper,
        Self::Hushed,
        Self::Urgent,
        Self::Frightened,
        Self::Angry,
        Self::Shouting,
        Self::Warm,
        Self::Sarcastic,
        Self::Solemn,
        Self::Amused,
        Self::Weary,
    ];

    /// Parses a schema-validated delivery label (case-insensitive, trimmed).
    pub fn parse_label(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "neutral" => Some(Self::Neutral),
            "whisper" => Some(Self::Whisper),
            "hushed" => Some(Self::Hushed),
            "urgent" => Some(Self::Urgent),
            "frightened" => Some(Self::Frightened),
            "angry" => Some(Self::Angry),
            "shouting" => Some(Self::Shouting),
            "warm" => Some(Self::Warm),
            "sarcastic" => Some(Self::Sarcastic),
            "solemn" => Some(Self::Solemn),
            "amused" => Some(Self::Amused),
            "weary" => Some(Self::Weary),
            _ => None,
        }
    }

    /// Closed `snake_case` key matching serde serialization and audit logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Whisper => "whisper",
            Self::Hushed => "hushed",
            Self::Urgent => "urgent",
            Self::Frightened => "frightened",
            Self::Angry => "angry",
            Self::Shouting => "shouting",
            Self::Warm => "warm",
            Self::Sarcastic => "sarcastic",
            Self::Solemn => "solemn",
            Self::Amused => "amused",
            Self::Weary => "weary",
        }
    }

    /// Closed `snake_case` key matching serde serialization and audit logs.
    pub const fn key(self) -> &'static str {
        self.as_str()
    }

    /// Parses a closed `snake_case` delivery key.
    pub fn from_key(raw: &str) -> Option<Self> {
        Self::parse_label(raw)
    }

    /// Whether this delivery routes through expressive `eleven_v3` synthesis.
    pub const fn is_expressive(self) -> bool {
        !matches!(self, Self::Neutral)
    }

    /// Inline ElevenLabs `eleven_v3` audio tag for expressive deliveries, or `None` for `Neutral`.
    pub const fn eleven_v3_tag(self) -> Option<&'static str> {
        match self {
            Self::Neutral => None,
            Self::Whisper => Some("[whispers]"),
            Self::Hushed => Some("[softly]"),
            Self::Urgent => Some("[urgently]"),
            Self::Frightened => Some("[nervously]"),
            Self::Angry => Some("[angrily]"),
            Self::Shouting => Some("[shouts]"),
            Self::Warm => Some("[warmly]"),
            Self::Sarcastic => Some("[sarcastically]"),
            Self::Solemn => Some("[solemnly]"),
            Self::Amused => Some("[laughs softly]"),
            Self::Weary => Some("[sighs]"),
        }
    }

    /// Discrete `eleven_v3` stability setting (`0.0` Creative or `0.5` Natural).
    /// ElevenLabs `eleven_v3` rejects arbitrary stability values outside `{0.0, 0.5, 1.0}`.
    pub const fn eleven_v3_stability(self) -> f64 {
        match self {
            Self::Whisper
            | Self::Frightened
            | Self::Angry
            | Self::Shouting
            | Self::Sarcastic
            | Self::Amused => 0.0,
            Self::Neutral
            | Self::Hushed
            | Self::Urgent
            | Self::Warm
            | Self::Solemn
            | Self::Weary => 0.5,
        }
    }

    /// Prefixes `clean_text` with the `eleven_v3` inline tag unless it already begins with a
    /// valid `eleven_v3` audio tag or already contains this delivery's tag.
    #[must_use]
    pub fn apply_v3_tag(self, clean_text: &str) -> String {
        let Some(tag) = self.eleven_v3_tag() else {
            return clean_text.to_owned();
        };
        let trimmed = clean_text.trim_start();
        if trimmed.is_empty()
            || has_leading_v3_audio_tag(trimmed)
            || contains_v3_audio_tag_ignore_ascii_case(trimmed, tag)
        {
            return clean_text.to_owned();
        }
        format!("{tag} {trimmed}")
    }
}

/// Vocal delivery paired with optional emotional intensity for ElevenLabs `eleven_v3` synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VoiceExpression {
    pub delivery: VoiceDelivery,
    /// Optional emotional intensity (0..=100). Values >= 60 select `eleven_v3` Creative
    /// stability (`0.0`) for richer vocal dynamics even on normally-Natural deliveries like
    /// `Warm`, `Solemn`, `Urgent`, `Hushed`, or `Weary`.
    pub intensity: Option<u8>,
}

impl VoiceExpression {
    /// Creates an expression from a closed [`VoiceDelivery`] with no intensity override.
    #[must_use]
    pub const fn from_delivery(delivery: VoiceDelivery) -> Self {
        Self {
            delivery,
            intensity: None,
        }
    }

    /// Creates an expression from a closed [`VoiceDelivery`] and an intensity clamped to `0..=100`.
    #[must_use]
    pub const fn with_intensity(delivery: VoiceDelivery, intensity: u8) -> Self {
        let clamped = if intensity > MAXIMUM_EXPRESSION_INTENSITY {
            MAXIMUM_EXPRESSION_INTENSITY
        } else {
            intensity
        };
        Self {
            delivery,
            intensity: Some(clamped),
        }
    }

    /// Discrete `eleven_v3` stability (`0.0` Creative or `0.5` Natural). Intensity `>= 60`
    /// elevates normally-Natural deliveries to Creative (`0.0`).
    #[must_use]
    pub const fn eleven_v3_stability(self) -> f64 {
        match self.intensity {
            Some(level) if level >= CREATIVE_STABILITY_INTENSITY_THRESHOLD => 0.0,
            _ => self.delivery.eleven_v3_stability(),
        }
    }
}

fn is_valid_v3_audio_tag_inner(inner: &str) -> bool {
    if !(MINIMUM_V3_AUDIO_TAG_CHARACTERS..=MAXIMUM_V3_AUDIO_TAG_CHARACTERS).contains(&inner.len()) {
        return false;
    }
    let trimmed = inner.trim();
    if trimmed.len() < MINIMUM_V3_AUDIO_TAG_CHARACTERS {
        return false;
    }
    let mut alphabetic_count = 0usize;
    for byte in inner.bytes() {
        if byte.is_ascii_alphabetic() {
            alphabetic_count += 1;
        } else if !matches!(byte, b' ' | b'-' | b'\'') {
            return false;
        }
    }
    alphabetic_count >= MINIMUM_V3_AUDIO_TAG_CHARACTERS
        && trimmed
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic())
}

fn v3_audio_tag_end_at(text: &str, open_index: usize) -> Option<usize> {
    let bytes = text.as_bytes().get(open_index..)?;
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let search_limit = bytes.len().min(MAXIMUM_V3_AUDIO_TAG_CHARACTERS + 2);
    let close_rel = bytes
        .get(1..search_limit)?
        .iter()
        .position(|&byte| byte == b']')?;
    let inner = text.get(open_index + 1..open_index + 1 + close_rel)?;
    if is_valid_v3_audio_tag_inner(inner) {
        Some(open_index + 1 + close_rel + 1)
    } else {
        None
    }
}

fn has_leading_v3_audio_tag(trimmed: &str) -> bool {
    v3_audio_tag_end_at(trimmed, 0).is_some()
}

fn contains_v3_audio_tag_ignore_ascii_case(text: &str, expected_tag: &str) -> bool {
    let mut index = 0;
    while let Some(rel) = text.get(index..).and_then(|slice| slice.find('[')) {
        let open = index + rel;
        if let Some(end) = v3_audio_tag_end_at(text, open) {
            if text
                .get(open..end)
                .is_some_and(|found| found.eq_ignore_ascii_case(expected_tag))
            {
                return true;
            }
            index = end;
        } else {
            index = open + 1;
        }
    }
    false
}

fn is_opening_delimiter(prefix: &str) -> bool {
    let mut chars = prefix.chars().rev();
    let Some(last) = chars.next() else {
        return false;
    };
    if matches!(last, '(' | '[' | '{' | '\u{201C}' | '\u{2018}') {
        return true;
    }
    if matches!(last, '"' | '\'') {
        return chars
            .next()
            .is_none_or(|prev| prev.is_whitespace() || matches!(prev, '(' | '[' | '{'));
    }
    false
}

fn is_attached_following_punctuation(rest: &str) -> bool {
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if matches!(
        first,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '\u{2026}' | '\u{201D}' | '\u{2019}'
    ) {
        return true;
    }
    if first == '"' {
        return chars.next().is_none_or(|next| {
            next.is_whitespace()
                || matches!(next, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
        });
    }
    false
}

fn skip_horizontal_spaces(text: &str, mut index: usize) -> usize {
    let bytes = text.as_bytes();
    while bytes
        .get(index)
        .is_some_and(|&byte| byte == b' ' || byte == b'\t')
    {
        index += 1;
    }
    index
}

/// Returns `true` when `text` contains at least one valid ElevenLabs `eleven_v3` inline
/// performance tag such as `[sighs]`, `[whispers]`, or `[voice trembling]`.
#[must_use]
pub fn has_v3_audio_tags(text: &str) -> bool {
    let mut index = 0;
    while let Some(rel) = text.get(index..).and_then(|slice| slice.find('[')) {
        let open = index + rel;
        if v3_audio_tag_end_at(text, open).is_some() {
            return true;
        }
        index = open + 1;
    }
    false
}

/// Strips valid ElevenLabs `eleven_v3` inline performance tags (such as `[whispers]` or
/// `[sighs]`) from `text` and normalizes whitespace at removed tag boundaries while leaving
/// regular text and non-tag brackets (such as `[12]` or `[HP: 5]`) untouched.
#[must_use]
pub fn strip_v3_audio_tags(text: &str) -> String {
    if !has_v3_audio_tags(text) {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(slice) = text.get(cursor..) {
        let Some(rel) = slice.find('[') else {
            output.push_str(slice);
            break;
        };
        let open = cursor + rel;
        let Some(tag_end) = v3_audio_tag_end_at(text, open) else {
            if let Some(chunk) = text.get(cursor..open + 1) {
                output.push_str(chunk);
            }
            cursor = open + 1;
            continue;
        };
        if let Some(before) = text.get(cursor..open) {
            output.push_str(before);
        }
        let len_before_trim = output.len();
        while output.ends_with([' ', '\t']) {
            output.pop();
        }
        let had_space_before = output.len() < len_before_trim;

        let mut next = tag_end;
        let mut had_space_in_or_after = false;
        loop {
            let after_spaces = skip_horizontal_spaces(text, next);
            if after_spaces > next {
                had_space_in_or_after = true;
            }
            if let Some(chained_end) = v3_audio_tag_end_at(text, after_spaces) {
                next = chained_end;
            } else {
                next = after_spaces;
                break;
            }
        }

        let rest = text.get(next..).unwrap_or_default();
        let prev_char = output.chars().last();
        let next_char = rest.chars().next();
        let needs_space = (had_space_before || had_space_in_or_after)
            && prev_char.is_some_and(|ch| ch != '\n' && ch != '\r')
            && next_char.is_some_and(|ch| ch != '\n' && ch != '\r')
            && !is_opening_delimiter(&output)
            && !is_attached_following_punctuation(rest);
        if needs_space {
            output.push(' ');
        }
        cursor = next;
    }
    output
}

impl Serialize for VoiceDelivery {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for VoiceDelivery {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct VoiceDeliveryVisitor;

        impl serde::de::Visitor<'_> for VoiceDeliveryVisitor {
            type Value = VoiceDelivery;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a snake_case voice delivery label")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                VoiceDelivery::ALL
                    .into_iter()
                    .find(|delivery| delivery.as_str() == value)
                    .ok_or_else(|| E::unknown_variant(value, VOICE_DELIVERY_VARIANTS))
            }
        }

        deserializer.deserialize_str(VoiceDeliveryVisitor)
    }
}

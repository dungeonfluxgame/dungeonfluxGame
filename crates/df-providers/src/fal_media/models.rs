//! FAL media families, supported video endpoints, and supplier request bounds.

use std::time::Duration;

use df_types::UsageUnit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FalMediaFamily {
    Video,
    Sound,
}

impl FalMediaFamily {
    pub(super) fn model(self) -> &'static str {
        match self {
            Self::Video => "fal-ai/wan-25-preview/image-to-video",
            Self::Sound => "fal-ai/stable-audio-25/text-to-audio",
        }
    }

    pub(super) fn unit(self) -> UsageUnit {
        match self {
            Self::Video => UsageUnit::VideoMillisecond,
            Self::Sound => UsageUnit::AudioMillisecond,
        }
    }
}

/// The video endpoints the adapter knows how to request and check.
pub const KLING_O1_IMAGE_TO_VIDEO: &str = "fal-ai/kling-video/o1/image-to-video";
/// Alibaba HappyWan Reference-to-Video on fal: up to 50 reference images (`Image 1`.. in the
/// prompt), 2..=45s, 480p/720p/1080p, native audio. Schema: fal's queue OpenAPI and `llms.txt`,
/// read 2026-12-10.
pub const HAPPY_WAN_REFERENCE_TO_VIDEO: &str = "alibaba/happy-wan/reference-to-video";
pub const HAPPY_WAN_PRIME_REFERENCE_TO_VIDEO: &str = "alibaba/happy-wan/prime/reference-to-video";
pub const HAPPY_WAN_US_PRIME_REFERENCE_TO_VIDEO: &str =
    "alibaba/happy-wan/us/prime/reference-to-video";
/// Alibaba Wan 3.0 Reference-to-Video on fal: up to 10 reference images (`Image 1`.. in the
/// prompt), 2..=30s, 480p/720p/1080p, native audio. Schema: fal's queue OpenAPI and `llms.txt`,
/// read 2026-12-10.
pub const WAN_3_REFERENCE_TO_VIDEO: &str = "alibaba/wan-3.0/reference-to-video";
pub const WAN_3_PRIME_REFERENCE_TO_VIDEO: &str = "alibaba/wan-3.0-prime/reference-to-video";
/// Wan 2.7 Reference-to-Video on fal: multi-image references (`Image 1`.. in the prompt),
/// 2..=10s, 720p/1080p. Schema: fal's queue OpenAPI and `llms.txt`, read 2026-12-10.
pub const WAN_27_REFERENCE_TO_VIDEO: &str = "fal-ai/wan/v2.7/reference-to-video";
/// ByteDance Seedance 2 on fal: a clip from a first frame (and an optional end frame), and the
/// same as the fast tier (480p or 720p only). Schema: fal's queue OpenAPI for each endpoint and
/// its `llms.txt`, read 2026-12-08.
pub const SEEDANCE_2_IMAGE_TO_VIDEO: &str = "bytedance/seedance-2.0/image-to-video";
pub const SEEDANCE_2_FAST_IMAGE_TO_VIDEO: &str = "bytedance/seedance-2.0/fast/image-to-video";
/// Seedance 2 from up to nine reference images (`@Image1`.. in the prompt), and its fast tier.
pub const SEEDANCE_2_REFERENCE_TO_VIDEO: &str = "bytedance/seedance-2.0/reference-to-video";
pub const SEEDANCE_2_FAST_REFERENCE_TO_VIDEO: &str =
    "bytedance/seedance-2.0/fast/reference-to-video";
/// ByteDance Seedance 2.5 on fal: up to 30 reference images (`@Image1`.. in the prompt),
/// 4..=30s, 480p/720p/1080p, native audio. Schema: fal's `llms.txt`, read 2026-12-10.
pub const SEEDANCE_25_REFERENCE_TO_VIDEO: &str = "bytedance/seedance-2.5/reference-to-video";
pub const SEEDANCE_25_US_REFERENCE_TO_VIDEO: &str = "bytedance/seedance-2.5/us/reference-to-video";
pub const SEEDANCE_25_FLASH_REFERENCE_TO_VIDEO: &str =
    "bytedance/seedance-2.5/flash/reference-to-video";
pub const SEEDANCE_25_IMAGE_TO_VIDEO: &str = "bytedance/seedance-2.5/image-to-video";

/// Which Wan multi-image reference-to-video family an endpoint belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WanReferenceFamily {
    /// HappyWan (standard, Prime, US Prime): up to 50 images, 2..=45s, 480p/720p/1080p.
    HappyWan,
    /// Wan 3.0 (standard, Prime): up to 10 images, 2..=30s, 480p/720p/1080p.
    Wan3,
    /// Wan 2.7 R2V: up to 10 images, 2..=10s, 720p/1080p only.
    Wan27,
}

impl WanReferenceFamily {
    pub(super) fn from_model(model: &str) -> Option<Self> {
        match model {
            HAPPY_WAN_REFERENCE_TO_VIDEO
            | HAPPY_WAN_PRIME_REFERENCE_TO_VIDEO
            | HAPPY_WAN_US_PRIME_REFERENCE_TO_VIDEO => Some(Self::HappyWan),
            WAN_3_REFERENCE_TO_VIDEO | WAN_3_PRIME_REFERENCE_TO_VIDEO => Some(Self::Wan3),
            WAN_27_REFERENCE_TO_VIDEO => Some(Self::Wan27),
            _ => None,
        }
    }

    pub(super) fn duration_ok(self, seconds: u32) -> bool {
        match self {
            Self::HappyWan => (2..=45).contains(&seconds),
            Self::Wan3 => (2..=30).contains(&seconds),
            Self::Wan27 => (2..=10).contains(&seconds),
        }
    }

    pub(super) fn resolution_ok(self, side: u32) -> bool {
        match self {
            Self::HappyWan | Self::Wan3 => matches!(side, 480 | 720 | 1080),
            Self::Wan27 => matches!(side, 720 | 1080),
        }
    }

    pub(super) const fn max_references(self) -> usize {
        match self {
            Self::HappyWan => 50,
            Self::Wan3 | Self::Wan27 => 10,
        }
    }

    pub(super) const fn max_prompt_characters(self) -> usize {
        match self {
            Self::HappyWan => 25_000,
            Self::Wan3 => 10_000,
            Self::Wan27 => 5_000,
        }
    }

    pub(super) fn aspect_ratios(self) -> &'static [(&'static str, u32, u32)] {
        match self {
            Self::HappyWan => &SEEDANCE_ASPECT_RATIOS,
            // Wan 3.0 and Wan 2.7 omit 21:9 in their OpenAPI aspect_ratio enum.
            Self::Wan3 | Self::Wan27 => &SEEDANCE_ASPECT_RATIOS[1..],
        }
    }
}

/// Whether `model` may emit an AAC audio track and omit `content_type` in its result object.
pub(super) fn allows_audio_track(model: &str) -> bool {
    seedance(model).is_some() || WanReferenceFamily::from_model(model).is_some()
}

/// How a Seedance 2 endpoint takes its pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SeedanceInput {
    /// `image_url`, and `end_image_url` for a second frame.
    FirstFrame,
    /// `image_urls`, one to [`MAXIMUM_SEEDANCE_REFERENCES`].
    References,
}

/// A Seedance endpoint's tier/generation: Seedance 2.0 Fast makes no 1080p; Seedance 2.5 takes
/// up to 30 references and 4..=30s clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SeedanceTier {
    Standard,
    Fast,
    V25,
}

/// The Seedance endpoint `model` names, when it is one.
pub(super) fn seedance(model: &str) -> Option<(SeedanceInput, SeedanceTier)> {
    match model {
        SEEDANCE_2_IMAGE_TO_VIDEO => Some((SeedanceInput::FirstFrame, SeedanceTier::Standard)),
        SEEDANCE_2_FAST_IMAGE_TO_VIDEO => Some((SeedanceInput::FirstFrame, SeedanceTier::Fast)),
        SEEDANCE_2_REFERENCE_TO_VIDEO => Some((SeedanceInput::References, SeedanceTier::Standard)),
        SEEDANCE_2_FAST_REFERENCE_TO_VIDEO => Some((SeedanceInput::References, SeedanceTier::Fast)),
        SEEDANCE_25_IMAGE_TO_VIDEO => Some((SeedanceInput::FirstFrame, SeedanceTier::V25)),
        SEEDANCE_25_REFERENCE_TO_VIDEO
        | SEEDANCE_25_US_REFERENCE_TO_VIDEO
        | SEEDANCE_25_FLASH_REFERENCE_TO_VIDEO => {
            Some((SeedanceInput::References, SeedanceTier::V25))
        }
        _ => None,
    }
}

/// Seedance 2.0's `duration` choices, in seconds (it also takes `auto`, which this adapter never
/// sends: usage is declared before the call).
pub(super) const SEEDANCE_SECONDS: std::ops::RangeInclusive<u32> = 4..=15;
/// Seedance 2.5's `duration` choices, in seconds.
pub(super) const SEEDANCE_25_SECONDS: std::ops::RangeInclusive<u32> = 4..=30;
/// The most reference images a Seedance 2.0 reference request takes.
pub(super) const MAXIMUM_SEEDANCE_REFERENCES: usize = 9;
/// The most reference images a Seedance 2.5 reference request takes.
pub(super) const MAXIMUM_SEEDANCE_25_REFERENCES: usize = 30;
/// The longest Seedance 2.5 prompt, in characters.
pub(super) const MAXIMUM_SEEDANCE_25_PROMPT_CHARACTERS: usize = 5_000;
/// Seedance 2's `aspect_ratio` choices, as width and height parts.
pub(super) const SEEDANCE_ASPECT_RATIOS: [(&str, u32, u32); 6] = [
    ("21:9", 21, 9),
    ("16:9", 16, 9),
    ("4:3", 4, 3),
    ("1:1", 1, 1),
    ("3:4", 3, 4),
    ("9:16", 9, 16),
];

// Request bounds from the queue endpoints' input contracts: supplier limits, not tuning knobs.
/// The largest reference frame the video endpoints take, in bytes.
pub(super) const MAXIMUM_REFERENCE_FRAME_BYTES: u64 = 10 * 1024 * 1024;
/// The largest inline (base64 data URI) reference frame, in bytes of base64 text.
pub(super) const MAXIMUM_INLINE_REFERENCE_BYTES: usize = 14 * 1024 * 1024;
/// The longest video prompt, in characters.
pub(super) const MAXIMUM_VIDEO_PROMPT_CHARACTERS: usize = 1500;
/// The longest sound prompt, in characters.
pub(super) const MAXIMUM_SOUND_PROMPT_CHARACTERS: usize = 10_000;
/// The most diffusion steps a sound request may ask for.
pub(super) const MAXIMUM_SOUND_STEPS: u32 = 250;
/// The longest clip either family may be asked for or accept.
pub(super) const MAXIMUM_CLIP_DURATION: Duration = Duration::from_secs(180);

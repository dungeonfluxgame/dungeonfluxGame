//! Canonical profit margin and model-call tariff pricing in exact integer micro-dollars
//! (`1_000_000` micro-USD = `$1.00`, `10_000` micro-USD = `$0.01`).
//!
//! All arithmetic uses `u128` intermediates and exact integer rounding so billed amounts never
//! overflow or lose precision. The default profit margin is `20.00%` (`2_000` basis points),
//! dynamically configurable up to `100.00%` (`10_000` basis points).

use serde::{Deserialize, Serialize};

/// Basis points representing 100.00% (the denominator for basis-point percentages).
pub const BASIS_POINTS_SCALE: u32 = 10_000;

/// Default profit margin: `20.00%` (`2_000` basis points).
pub const DEFAULT_PROFIT_MARGIN_BPS: u32 = 2_000;

/// Maximum configurable profit margin: `100.00%` (`10_000` basis points).
pub const MAX_PROFIT_MARGIN_BPS: u32 = 10_000;

/// One US dollar in micro-dollars.
pub const MICRO_USD_PER_DOLLAR: u64 = 1_000_000;

/// One US cent in micro-dollars.
pub const MICRO_USD_PER_CENT: u64 = 10_000;

/// Federal FinCEN closed-loop prepaid access ceiling (`$1,999.00`, strictly under `$2,000.00`).
pub const FINCEN_CLOSED_LOOP_MAX_MICRO_USD: u64 = 1_999 * MICRO_USD_PER_DOLLAR;

/// Default commercial pilot per-account and session-pool closed-loop balance cap (`$500.00`).
pub const DEFAULT_PILOT_BALANCE_CAP_MICRO_USD: u64 = 500 * MICRO_USD_PER_DOLLAR;

const _: () = assert!(DEFAULT_PILOT_BALANCE_CAP_MICRO_USD <= FINCEN_CLOSED_LOOP_MAX_MICRO_USD);
const _: () = assert!(FINCEN_CLOSED_LOOP_MAX_MICRO_USD < 2_000 * MICRO_USD_PER_DOLLAR);

/// Returns the effective closed-loop balance ceiling in micro-dollars, clamping any configured
/// cap to the hard federal FinCEN ceiling ([`FINCEN_CLOSED_LOOP_MAX_MICRO_USD`], strictly below
/// `$2,000.00`).
pub const fn clamped_balance_cap_micro_usd(configured_cap_micro_usd: u64) -> u64 {
    if configured_cap_micro_usd < FINCEN_CLOSED_LOOP_MAX_MICRO_USD {
        configured_cap_micro_usd
    } else {
        FINCEN_CLOSED_LOOP_MAX_MICRO_USD
    }
}

/// Default TTS supplier rate: `$0.15` per 1,000 characters (`150` micro-USD/character).
pub const DEFAULT_TTS_MICRO_USD_PER_CHAR: u64 = 150;

/// Default STT supplier rate: `$0.006` per minute (`100` micro-USD/second).
pub const DEFAULT_STT_MICRO_USD_PER_SECOND: u64 = 100;

/// Default music generation supplier rate: `$0.60` per minute (`10_000` micro-USD/second).
pub const DEFAULT_MUSIC_MICRO_USD_PER_SECOND: u64 = 10_000;

/// Default video generation supplier rate: `$0.10` per second (`100_000` micro-USD/second).
pub const DEFAULT_VIDEO_MICRO_USD_PER_SECOND: u64 = 100_000;

/// Default image generation supplier rate: `$0.04` per image (`40_000` micro-USD/image).
pub const DEFAULT_IMAGE_MICRO_USD: u64 = 40_000;

/// Model call categories billed through the canonical margin calculator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    Text,
    Image,
    Tts,
    Stt,
    Music,
    Video,
}

impl ModelKind {
    /// Stable lowercase key used in logs, metrics, and persisted ledgers.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Tts => "tts",
            Self::Stt => "stt",
            Self::Music => "music",
            Self::Video => "video",
        }
    }
}

/// Refusal returned when a profit margin or billed cost calculation is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarginError {
    /// Requested profit margin exceeds [`MAX_PROFIT_MARGIN_BPS`].
    MarginOutOfRange { margin_bps: u32, max_bps: u32 },
    /// Billed micro-dollar amount overflows `u64`.
    Overflow,
}

impl std::fmt::Display for MarginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MarginOutOfRange {
                margin_bps,
                max_bps,
            } => write!(
                f,
                "profit margin {margin_bps} bps exceeds maximum {max_bps} bps"
            ),
            Self::Overflow => f.write_str("billed micro-dollar calculation overflowed u64"),
        }
    }
}

impl std::error::Error for MarginError {}

/// Exact supplier cost, applied profit margin, and total billed amount in micro-dollars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BilledCost {
    pub supplier_micro_usd: u64,
    pub margin_bps: u32,
    pub margin_micro_usd: u64,
    pub billed_micro_usd: u64,
}

/// Validates that `margin_bps` is within `0..=MAX_PROFIT_MARGIN_BPS`.
pub const fn validate_margin_bps(margin_bps: u32) -> Result<u32, MarginError> {
    if margin_bps > MAX_PROFIT_MARGIN_BPS {
        return Err(MarginError::MarginOutOfRange {
            margin_bps,
            max_bps: MAX_PROFIT_MARGIN_BPS,
        });
    }
    Ok(margin_bps)
}

/// Applies `margin_bps` (in basis points, `0..=10_000`) to `supplier_micro_usd`:
///
/// `billed_micro_usd = ceil(supplier_micro_usd * (10_000 + margin_bps) / 10_000)`
/// `margin_micro_usd = billed_micro_usd - supplier_micro_usd`
///
/// Uses `u128` intermediates so intermediate multiplication never overflows.
pub fn apply_profit_margin(
    supplier_micro_usd: u64,
    margin_bps: u32,
) -> Result<BilledCost, MarginError> {
    validate_margin_bps(margin_bps)?;
    let scale = u128::from(BASIS_POINTS_SCALE);
    let factor = scale + u128::from(margin_bps);
    let numerator = u128::from(supplier_micro_usd) * factor;
    let billed_u128 = numerator.div_ceil(scale);
    let billed_micro_usd = u64::try_from(billed_u128).map_err(|_| MarginError::Overflow)?;
    let margin_micro_usd = billed_micro_usd.saturating_sub(supplier_micro_usd);
    Ok(BilledCost {
        supplier_micro_usd,
        margin_bps,
        margin_micro_usd,
        billed_micro_usd,
    })
}

/// Token tariff rates for a text model in micro-dollars per 1,000,000 tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextTariff {
    pub input_per_million_micro_usd: u64,
    pub cached_input_per_million_micro_usd: u64,
    pub output_per_million_micro_usd: u64,
}

/// Returns the canonical supplier tariff for `model` (matched against `content/pricing.json`
/// model families), falling back to the default `gpt-6-luna` tariff for unrecognized models.
pub fn text_tariff_for_model(model: &str) -> TextTariff {
    let normalized = model
        .rsplit_once(':')
        .map_or(model, |(_, suffix)| suffix)
        .trim()
        .to_ascii_lowercase();
    if normalized.contains("gpt-5.5") {
        TextTariff {
            input_per_million_micro_usd: 5_000_000,
            cached_input_per_million_micro_usd: 500_000,
            output_per_million_micro_usd: 30_000_000,
        }
    } else if normalized == "sol"
        || normalized.ends_with("-sol")
        || normalized.contains("gpt-6.1-sol")
    {
        TextTariff {
            input_per_million_micro_usd: 2_000_000,
            cached_input_per_million_micro_usd: 100_000,
            output_per_million_micro_usd: 10_000_000,
        }
    } else if normalized.contains("gpt-5.4-mini") {
        TextTariff {
            input_per_million_micro_usd: 750_000,
            cached_input_per_million_micro_usd: 75_000,
            output_per_million_micro_usd: 4_500_000,
        }
    } else if normalized.contains("text-embedding-3-small") {
        TextTariff {
            input_per_million_micro_usd: 20_000,
            cached_input_per_million_micro_usd: 20_000,
            output_per_million_micro_usd: 0,
        }
    } else if normalized.contains("jev") {
        TextTariff {
            input_per_million_micro_usd: 42_000,
            cached_input_per_million_micro_usd: 42_000,
            output_per_million_micro_usd: 0,
        }
    } else {
        // Default: gpt-6-luna ($0.10 / 1M input, $0.01 / 1M cached, $0.50 / 1M output).
        TextTariff {
            input_per_million_micro_usd: 100_000,
            cached_input_per_million_micro_usd: 10_000,
            output_per_million_micro_usd: 500_000,
        }
    }
}

/// Computes exact supplier cost in micro-dollars for a text/LLM call, rounding up to the nearest
/// micro-dollar when non-zero tokens were consumed.
///
/// `cached_input_tokens` is treated as the cached portion of `input_tokens` (capped at
/// `input_tokens`), so non-cached tokens are `input_tokens.saturating_sub(cached_input_tokens)`.
pub fn text_supplier_micro_usd(
    model: &str,
    input_tokens: u64,
    cached_input_tokens: u64,
    output_tokens: u64,
) -> u64 {
    let tariff = text_tariff_for_model(model);
    let cached = cached_input_tokens.min(input_tokens);
    let uncached = input_tokens.saturating_sub(cached);
    let exact_numerator: u128 = u128::from(uncached)
        * u128::from(tariff.input_per_million_micro_usd)
        + u128::from(cached) * u128::from(tariff.cached_input_per_million_micro_usd)
        + u128::from(output_tokens) * u128::from(tariff.output_per_million_micro_usd);
    let micro = exact_numerator.div_ceil(1_000_000);
    u64::try_from(micro).unwrap_or(u64::MAX)
}

/// Computes supplier cost in micro-dollars for one generated image based on backend/model and pixel
/// dimensions.
pub fn image_supplier_micro_usd(backend: &str, width_px: u32, height_px: u32) -> u64 {
    let normalized = backend.trim().to_ascii_lowercase();
    if normalized.contains("kontext") || normalized.contains("bfl") || normalized.contains("flux-3")
    {
        80_000
    } else if normalized.contains("ultra") {
        60_000
    } else if normalized.contains("schnell") {
        let pixels = u64::from(width_px).saturating_mul(u64::from(height_px));
        let megapixels = pixels.div_ceil(1_000_000).max(1);
        megapixels.saturating_mul(3_000)
    } else if normalized.contains("birefnet") {
        10_000
    } else {
        DEFAULT_IMAGE_MICRO_USD
    }
}

/// Computes supplier cost in micro-dollars for TTS synthesis of `characters` at
/// `micro_usd_per_char` (use [`DEFAULT_TTS_MICRO_USD_PER_CHAR`] for the standard rate).
pub const fn tts_supplier_micro_usd(characters: u64, micro_usd_per_char: u64) -> u64 {
    characters.saturating_mul(micro_usd_per_char)
}

/// Computes supplier cost in micro-dollars for STT transcription of `audio_ms` milliseconds of
/// audio, rounding up to whole seconds at `micro_usd_per_second` (use
/// [`DEFAULT_STT_MICRO_USD_PER_SECOND`] for the standard rate).
pub const fn stt_supplier_micro_usd(audio_ms: u64, micro_usd_per_second: u64) -> u64 {
    if audio_ms == 0 {
        return 0;
    }
    let seconds = audio_ms.div_ceil(1_000);
    seconds.saturating_mul(micro_usd_per_second)
}

/// Computes supplier cost in micro-dollars for music generation of `length_seconds` seconds at
/// `micro_usd_per_second` (use [`DEFAULT_MUSIC_MICRO_USD_PER_SECOND`] for the standard rate).
pub const fn music_supplier_micro_usd(length_seconds: u64, micro_usd_per_second: u64) -> u64 {
    length_seconds.saturating_mul(micro_usd_per_second)
}

/// Computes supplier cost in micro-dollars for video generation of `length_seconds` seconds at
/// `micro_usd_per_second` (use [`DEFAULT_VIDEO_MICRO_USD_PER_SECOND`] for the standard rate).
pub const fn video_supplier_micro_usd(length_seconds: u64, micro_usd_per_second: u64) -> u64 {
    length_seconds.saturating_mul(micro_usd_per_second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_margin_is_twenty_percent_and_cap_is_hundred_percent() {
        assert_eq!(DEFAULT_PROFIT_MARGIN_BPS, 2_000);
        assert_eq!(MAX_PROFIT_MARGIN_BPS, 10_000);
    }

    #[test]
    fn applies_exact_margins_across_standard_rates() {
        // 0% margin: billed equals supplier.
        let zero = apply_profit_margin(100_000, 0).expect("0%");
        assert_eq!(
            zero,
            BilledCost {
                supplier_micro_usd: 100_000,
                margin_bps: 0,
                margin_micro_usd: 0,
                billed_micro_usd: 100_000,
            }
        );

        // 20% default margin: $0.10 -> $0.12.
        let twenty = apply_profit_margin(100_000, DEFAULT_PROFIT_MARGIN_BPS).expect("20%");
        assert_eq!(
            twenty,
            BilledCost {
                supplier_micro_usd: 100_000,
                margin_bps: 2_000,
                margin_micro_usd: 20_000,
                billed_micro_usd: 120_000,
            }
        );

        // 25% margin: $0.04 -> $0.05.
        let twenty_five = apply_profit_margin(40_000, 2_500).expect("25%");
        assert_eq!(twenty_five.margin_micro_usd, 10_000);
        assert_eq!(twenty_five.billed_micro_usd, 50_000);

        // 50% margin: $0.10 -> $0.15.
        let fifty = apply_profit_margin(100_000, 5_000).expect("50%");
        assert_eq!(fifty.margin_micro_usd, 50_000);
        assert_eq!(fifty.billed_micro_usd, 150_000);

        // 100% max margin: $0.10 -> $0.20.
        let hundred = apply_profit_margin(100_000, MAX_PROFIT_MARGIN_BPS).expect("100%");
        assert_eq!(hundred.margin_micro_usd, 100_000);
        assert_eq!(hundred.billed_micro_usd, 200_000);
    }

    #[test]
    fn rounds_up_fractional_micro_dollars_and_handles_zero() {
        assert_eq!(
            apply_profit_margin(0, DEFAULT_PROFIT_MARGIN_BPS).expect("zero"),
            BilledCost {
                supplier_micro_usd: 0,
                margin_bps: 2_000,
                margin_micro_usd: 0,
                billed_micro_usd: 0,
            }
        );

        // 1 micro-usd * 1.20 = 1.2 -> ceil = 2 micro-usd (margin = 1).
        let one = apply_profit_margin(1, DEFAULT_PROFIT_MARGIN_BPS).expect("one");
        assert_eq!(one.billed_micro_usd, 2);
        assert_eq!(one.margin_micro_usd, 1);

        // 7 micro-usd * 1.20 = 8.4 -> ceil = 9 micro-usd (margin = 2).
        let seven = apply_profit_margin(7, DEFAULT_PROFIT_MARGIN_BPS).expect("seven");
        assert_eq!(seven.billed_micro_usd, 9);
        assert_eq!(seven.margin_micro_usd, 2);

        // 5 micro-usd * 1.20 = 6.0 -> exact 6 micro-usd (margin = 1).
        let five = apply_profit_margin(5, DEFAULT_PROFIT_MARGIN_BPS).expect("five");
        assert_eq!(five.billed_micro_usd, 6);
        assert_eq!(five.margin_micro_usd, 1);
    }

    #[test]
    fn rejects_out_of_range_margin_and_u64_overflow() {
        assert_eq!(
            apply_profit_margin(100, 10_001),
            Err(MarginError::MarginOutOfRange {
                margin_bps: 10_001,
                max_bps: 10_000,
            })
        );
        assert_eq!(apply_profit_margin(u64::MAX, 1), Err(MarginError::Overflow));
        // u64::MAX at 0% fits exactly without overflow.
        assert_eq!(
            apply_profit_margin(u64::MAX, 0)
                .expect("max at 0%")
                .billed_micro_usd,
            u64::MAX
        );
    }

    #[test]
    fn tariff_helpers_price_every_model_kind() {
        // Text: gpt-6-luna: 1_000_000 input ($0.10), 200_000 cached ($0.01/1M),
        // 100_000 output ($0.50/1M) => 80_000 + 2_000 + 50_000 = 132_000 micro-USD.
        assert_eq!(
            text_supplier_micro_usd("responses:gpt-6-luna", 1_000_000, 200_000, 100_000),
            132_000
        );
        // Text: gpt-6.1-sol: 1_000 input -> 2_000, 1_000 output -> 10_000 => 12_000
        assert_eq!(
            text_supplier_micro_usd("gpt-6.1-sol", 1_000, 0, 1_000),
            12_000
        );
        // Image: default vs bfl vs schnell
        assert_eq!(image_supplier_micro_usd("openai", 1024, 1024), 40_000);
        assert_eq!(image_supplier_micro_usd("bfl", 1024, 1024), 80_000);
        assert_eq!(image_supplier_micro_usd("fal-schnell", 1024, 1024), 6_000);
        // TTS: 100 chars * 150 = 15_000
        assert_eq!(
            tts_supplier_micro_usd(100, DEFAULT_TTS_MICRO_USD_PER_CHAR),
            15_000
        );
        // STT: 0 ms -> 0; 1 ms -> 1s -> 100; 2500 ms -> 3s -> 300
        assert_eq!(
            stt_supplier_micro_usd(0, DEFAULT_STT_MICRO_USD_PER_SECOND),
            0
        );
        assert_eq!(
            stt_supplier_micro_usd(1, DEFAULT_STT_MICRO_USD_PER_SECOND),
            100
        );
        assert_eq!(
            stt_supplier_micro_usd(2_500, DEFAULT_STT_MICRO_USD_PER_SECOND),
            300
        );
        // Music: 30s * 10_000 = 300_000
        assert_eq!(
            music_supplier_micro_usd(30, DEFAULT_MUSIC_MICRO_USD_PER_SECOND),
            300_000
        );
        // Video: 5s * 100_000 = 500_000
        assert_eq!(
            video_supplier_micro_usd(5, DEFAULT_VIDEO_MICRO_USD_PER_SECOND),
            500_000
        );
    }

    #[test]
    fn balance_cap_never_exceeds_fincen_closed_loop_ceiling() {
        assert_eq!(
            clamped_balance_cap_micro_usd(DEFAULT_PILOT_BALANCE_CAP_MICRO_USD),
            DEFAULT_PILOT_BALANCE_CAP_MICRO_USD
        );
        assert_eq!(
            clamped_balance_cap_micro_usd(FINCEN_CLOSED_LOOP_MAX_MICRO_USD),
            FINCEN_CLOSED_LOOP_MAX_MICRO_USD
        );
        assert_eq!(
            clamped_balance_cap_micro_usd(2_000 * MICRO_USD_PER_DOLLAR),
            FINCEN_CLOSED_LOOP_MAX_MICRO_USD
        );
        assert_eq!(
            clamped_balance_cap_micro_usd(u64::MAX),
            FINCEN_CLOSED_LOOP_MAX_MICRO_USD
        );
    }
}

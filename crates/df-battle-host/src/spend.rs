//! Canonical spend & profit-margin billing for `df-battle-host` model calls
//! (finisher video, battle narration, and battle music composition).
//!
//! Uses `df_commerce::margin` (default 20.00% = `2_000` bps), dynamically configurable via
//! `DF_PROFIT_MARGIN_BPS` or MCP (`pricing_margin_get` / `pricing_margin_set`).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use df_commerce::margin::{
    BilledCost, DEFAULT_PROFIT_MARGIN_BPS, MarginError, apply_profit_margin, validate_margin_bps,
};

/// Environment variable overriding the initial battle-host profit margin in basis points.
pub const PROFIT_MARGIN_BPS_VARIABLE: &str = "DF_PROFIT_MARGIN_BPS";

static LIVE_MARGIN_BPS: OnceLock<AtomicU32> = OnceLock::new();

fn margin_cell() -> &'static AtomicU32 {
    LIVE_MARGIN_BPS.get_or_init(|| {
        let initial = std::env::var(PROFIT_MARGIN_BPS_VARIABLE)
            .ok()
            .and_then(|raw| raw.trim().parse::<u32>().ok())
            .filter(|bps| validate_margin_bps(*bps).is_ok())
            .unwrap_or(DEFAULT_PROFIT_MARGIN_BPS);
        AtomicU32::new(initial)
    })
}

/// Current live profit margin in basis points (default `2_000` = 20.00%).
pub fn profit_margin_bps() -> u32 {
    margin_cell().load(Ordering::Relaxed)
}

/// Dynamically updates the battle-host profit margin (`0..=10_000` bps), returning the previous
/// value.
pub fn set_profit_margin_bps(margin_bps: u32) -> Result<u32, MarginError> {
    let validated = validate_margin_bps(margin_bps)?;
    Ok(margin_cell().swap(validated, Ordering::Relaxed))
}

/// Computes billed cost with the current live profit margin and emits a structured `SPEND` audit
/// line (`SPEND kind=video|narration|music ...`).
pub fn bill_and_log(
    kind: &str,
    provider: &str,
    model: &str,
    supplier_micro_usd: u64,
) -> BilledCost {
    let margin_bps = profit_margin_bps();
    let billed = apply_profit_margin(supplier_micro_usd, margin_bps).unwrap_or(BilledCost {
        supplier_micro_usd,
        margin_bps,
        margin_micro_usd: 0,
        billed_micro_usd: supplier_micro_usd,
    });
    df_observe::record_audit_line(
        "SPEND",
        format!(
            "SPEND kind={kind} provider={provider} model={model} supplier_micro_usd={} \
             margin_bps={} margin_micro_usd={} billed_micro_usd={}",
            billed.supplier_micro_usd,
            billed.margin_bps,
            billed.margin_micro_usd,
            billed.billed_micro_usd,
        ),
    );
    billed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_spend_applies_live_margin_and_updates_dynamically() {
        let previous = profit_margin_bps();
        assert_eq!(set_profit_margin_bps(2_000), Ok(previous));

        // Video: 5s @ $0.10/s = 500_000 supplier -> 600_000 billed at 20%.
        let video = bill_and_log("video", "fal", "seedance-2", 500_000);
        assert_eq!(video.supplier_micro_usd, 500_000);
        assert_eq!(video.margin_bps, 2_000);
        assert_eq!(video.margin_micro_usd, 100_000);
        assert_eq!(video.billed_micro_usd, 600_000);

        // Update live margin to 50% (5_000 bps) -> narration & music immediately bill at 50%.
        assert_eq!(set_profit_margin_bps(5_000), Ok(2_000));
        let narration = bill_and_log("narration", "elevenlabs", "eleven_flash_v2_5", 15_000);
        assert_eq!(narration.margin_bps, 5_000);
        assert_eq!(narration.billed_micro_usd, 22_500);

        let music = bill_and_log("music", "elevenlabs", "music_v2", 300_000);
        assert_eq!(music.margin_bps, 5_000);
        assert_eq!(music.billed_micro_usd, 450_000);

        // Out-of-range margin is rejected.
        assert!(set_profit_margin_bps(10_001).is_err());

        // Restore default margin for other tests.
        let _ = set_profit_margin_bps(DEFAULT_PROFIT_MARGIN_BPS);
    }
}

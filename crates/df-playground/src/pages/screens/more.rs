//! More sheet links, host controls, Shared Session Compute Authorization model, and Credits page.

use super::nav::{CREDITS_PAGE, GALLERY_PAGE, LOOK_PAGE};
use super::shared::{blocks, heading};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::nav::{CONFIRM_COMPUTE_ACTION, CONFIRM_LEAVE_ACTION, page_action};
use crate::phone_kit::page::Block;
use crate::phone_kit::shell::{MoreControlGroup, MoreLink, MorePillOption, MoreSection, MoreState};
use crate::scene::VisualDisplayMode;
use crate::seat::screen::SeatTap;
use crate::seat::wire::HostChoice;
use crate::sound_plan::MUTE_TOGGLE_ACTION;

/// Default Shared Session Compute Authorization increment in USD cents (`$5.00`).
pub const SESSION_COMPUTE_AUTH_CENTS: u64 = 500;
/// Default closed-loop per-session compute authorization cap in micro-USD (`$500.00`, strictly
/// below the `$2,000` FinCEN / Florida Ch. 560 ceiling).
pub const SESSION_COMPUTE_CAP_MICRO_USD: u64 = 500_000_000;

/// Single source of truth for the Shared Session Compute Authorization confirmation sheet across
/// both the More sheet and the Lobby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputeConfirmModel {
    pub amount_cents: u64,
    pub amount_text: String,
    pub balance_text: String,
    pub cap_text: String,
    pub authorize_label: String,
    pub can_authorize: bool,
    pub disabled_reason: Option<String>,
}

/// Computes the Shared Session Compute Authorization confirmation details and enforces the
/// configured per-session cap before allowing confirmation.
pub fn compute_confirm_model(
    amount_cents: u64,
    balance_micro_usd: u64,
    cap_micro_usd: u64,
) -> ComputeConfirmModel {
    let amount_micro = amount_cents.saturating_mul(10_000);
    let amount_text = format_pool_balance(amount_micro);
    let balance_text = format_pool_balance(balance_micro_usd);
    let cap_text = format_pool_balance(cap_micro_usd);
    let would_exceed = balance_micro_usd.saturating_add(amount_micro) > cap_micro_usd;
    let disabled_reason = would_exceed.then(|| {
        format!(
            "Authorizing {amount_text} would exceed the {cap_text} per-session cap \
             (current balance: {balance_text})."
        )
    });
    let authorize_label = format!("Authorize {amount_text}");
    ComputeConfirmModel {
        amount_cents,
        amount_text,
        balance_text,
        cap_text,
        authorize_label,
        can_authorize: !would_exceed,
        disabled_reason,
    }
}

/// Formats a micro-USD balance as dollars and cents (`$5.55`).
pub fn format_pool_balance(micro_usd: u64) -> String {
    let dollars = micro_usd / 1_000_000;
    let cents = (micro_usd % 1_000_000) / 10_000;
    format!("${dollars}.{cents:02}")
}

/// Inputs deciding what links and actions the live phone's "more" sheet offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveMoreInputs {
    pub has_paintings: bool,
    pub sound_on: bool,
    pub is_host: bool,
    pub in_game: bool,
    pub battle_active: bool,
    pub session_pool_micro_usd: Option<u64>,
}

fn more_link(label: &str, action: String, section: MoreSection, glyph: PhoneGlyph) -> MoreLink {
    MoreLink {
        label: label.to_owned(),
        action,
        section,
        glyph: Some(glyph),
        state: None,
        danger: false,
    }
}

/// The extra links and in-game controls listed inside the live phone's grouped "more" sheet.
/// Uses the mandated Shared Session Compute Authorization framing (never "pool"/"pot"), gives
/// every row an icon, shows typed state on Sound and balance, folds host controls here so no
/// floating 32px pill clutters the header, and marks Leave the table as danger-guarded behind
/// confirmation.
pub fn live_more_links(inputs: LiveMoreInputs) -> Vec<MoreLink> {
    let mut out = vec![more_link(
        "Look closer",
        page_action(LOOK_PAGE),
        MoreSection::Pages,
        PhoneGlyph::Look,
    )];
    if inputs.has_paintings {
        out.push(more_link(
            "Paintings",
            page_action(GALLERY_PAGE),
            MoreSection::Pages,
            PhoneGlyph::Story,
        ));
    }
    out.push(MoreLink {
        state: Some(if inputs.sound_on {
            MoreState::On
        } else {
            MoreState::Off
        }),
        ..more_link(
            "Sound",
            MUTE_TOGGLE_ACTION.to_owned(),
            MoreSection::Table,
            if inputs.sound_on {
                PhoneGlyph::SoundOn
            } else {
                PhoneGlyph::SoundOff
            },
        )
    });
    if inputs.in_game {
        out.push(MoreLink {
            state: inputs
                .session_pool_micro_usd
                .map(|micro| MoreState::Text(format!("Balance {}", format_pool_balance(micro)))),
            ..more_link(
                "Add session compute",
                CONFIRM_COMPUTE_ACTION.to_owned(),
                MoreSection::Table,
                PhoneGlyph::Compute,
            )
        });
    }
    if inputs.is_host {
        if inputs.in_game {
            out.push(MoreLink {
                danger: inputs.battle_active,
                ..more_link(
                    if inputs.battle_active {
                        "End 3D battle"
                    } else {
                        "Launch 3D battle"
                    },
                    if inputs.battle_active {
                        SeatTap::HostBattleFinish.action()
                    } else {
                        SeatTap::HostBattleLaunch.action()
                    },
                    MoreSection::Host,
                    PhoneGlyph::Roll,
                )
            });
        }
        out.push(more_link(
            HostChoice::PauseSave.label(),
            SeatTap::Host(HostChoice::PauseSave).action(),
            MoreSection::Host,
            PhoneGlyph::Pause,
        ));
    }
    out.push(more_link(
        "Credits & Legal",
        page_action(CREDITS_PAGE),
        MoreSection::Account,
        PhoneGlyph::Credits,
    ));
    if inputs.in_game {
        out.push(MoreLink {
            danger: true,
            ..more_link(
                "Leave the table",
                CONFIRM_LEAVE_ACTION.to_owned(),
                MoreSection::Account,
                PhoneGlyph::Leave,
            )
        });
    }
    out
}

/// Host-only segmented controls shown inside Phone **More -> Host controls** (returns empty for
/// non-host players).
pub fn live_more_host_controls(
    is_host: bool,
    visual_mode: VisualDisplayMode,
) -> Vec<MoreControlGroup> {
    if !is_host {
        return Vec::new();
    }
    let options = VisualDisplayMode::ALL
        .into_iter()
        .map(|mode| MorePillOption {
            label: mode.short_label().to_owned(),
            action: SeatTap::VisualMode(mode).action(),
            active: mode == visual_mode,
        })
        .collect();
    vec![MoreControlGroup {
        heading: "Host controls".to_owned(),
        label: "TV display mode".to_owned(),
        options,
    }]
}

/// The in-app Credits & Legal sheet containing the verbatim SRD 5.2.1 CC-BY-4.0 notice.
pub fn credits_page() -> PhonePanels {
    blocks(vec![
        heading(
            "Credits & Legal",
            Some("Rules & open-license attribution".to_owned()),
        ),
        Block::Caption {
            text: crate::copy::SRD_CREDITS_FOOTER_ARIA_LABEL.to_owned(),
        },
        Block::Paragraph {
            text: crate::copy::SRD_5_2_1_ATTRIBUTION.to_owned(),
        },
    ])
}

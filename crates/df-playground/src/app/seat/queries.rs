//! Read-only seat projections exposed to `phone_kit::draw::nav` and sibling browser modules.

use super::state::SEAT;
use crate::pages::screens::{CluesTabView, build_clues_tab};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::roll::{InitiativeCard, InitiativeState};
use crate::phone_kit::shell::{MoreLink, MoreSection, MoreState};
use crate::scene::VisualDisplayMode;
use crate::seat::screen::SeatTap;

/// Whether this phone currently holds the host seat.
pub(crate) fn is_host() -> bool {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|page| page.machine.is_host() || page.host_key.is_some())
    })
}

/// Whether this phone is currently in active gameplay (`view.story.is_some()`).
pub(crate) fn in_game() -> bool {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .is_some_and(|view| view.story.is_some())
    })
}

/// Builds the live Phone `Roll` tab's "Roll Initiative" CTA card model (`ALPHA-129`).
pub(crate) fn roll_initiative_card() -> Option<InitiativeCard> {
    SEAT.with(|cell| {
        let borrowed = cell.borrow();
        let page = borrowed.as_ref()?;
        let view = page.machine.view()?;
        let live = view.story.is_some();
        let state = if view.active_battle.is_some() {
            InitiativeState::InBattle
        } else if page.initiative_rolling {
            InitiativeState::Rolling
        } else if let Some(error) = &page.initiative_error {
            InitiativeState::Failed(error.clone())
        } else {
            InitiativeState::Ready
        };
        InitiativeCard::for_live_play(live, &state)
    })
}

/// Builds the live Phone `Clues` tab presentation view from the shared TV clue board and
/// client-local interactive clue UI state (`ALPHA-125` / `ALPHA-126` / `ALPHA-135`).
pub(crate) fn clues_tab_view() -> CluesTabView {
    let (board, on_table) = crate::app::state::try_with_app(|app| match app.shown.as_deref() {
        Some(Ok(fixture)) => (fixture.tv.clues.clone(), fixture.tv.shown_clue.clone()),
        _ => (None, None),
    })
    .unwrap_or_default();
    let ui = SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|page| page.clue_ui.clone())
            .unwrap_or_default()
    });
    build_clues_tab(board.as_ref(), on_table.as_deref(), &ui)
}

/// Active TV visual display mode reported by the host (defaults to `FullFrame`).
pub(crate) fn visual_mode() -> VisualDisplayMode {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .map(|view| view.visual_mode)
            .unwrap_or_default()
    })
}

/// Current session pool balance in micro-USD, if reported by the host.
pub(crate) fn session_pool_micro_usd() -> Option<u64> {
    session_pool_status().map(|(balance, _)| balance)
}

/// Current session pool `(balance_micro_usd, enforced)` reported by the host (`BL-02`).
pub(crate) fn session_pool_status() -> Option<(u64, bool)> {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .and_then(|view| view.session_pool.as_ref())
            .map(|pool| (pool.balance_micro_usd, pool.enforced))
    })
}

/// Whether a 3D tactical battle is currently active on the table.
pub(crate) fn battle_active() -> bool {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .is_some_and(|view| view.active_battle.is_some())
    })
}

/// Per-seat host management links folded into `More -> Host` during active play so no floating
/// 32px pill sits on top of the phone header.
pub(crate) fn host_seat_more_links() -> Vec<MoreLink> {
    SEAT.with(|cell| {
        let borrowed = cell.borrow();
        let Some(page) = borrowed.as_ref() else {
            return Vec::new();
        };
        let Some(view) = page.machine.view() else {
            return Vec::new();
        };
        if !view.is_host || view.story.is_none() {
            return Vec::new();
        }
        let mut links = Vec::new();
        for other in view.players.iter().filter(|p| !p.you && p.seat != 0) {
            let state = (!other.present).then(|| MoreState::Text("Away".to_owned()));
            links.push(MoreLink {
                label: format!("Skip {}'s turn", other.name),
                action: SeatTap::HostSkip(other.seat).action(),
                section: MoreSection::Host,
                glyph: Some(PhoneGlyph::Act),
                state,
                danger: false,
            });
            links.push(MoreLink {
                label: format!("Remove {}", other.name),
                action: SeatTap::HostKick(other.seat).action(),
                section: MoreSection::Host,
                glyph: Some(PhoneGlyph::Leave),
                state: None,
                danger: true,
            });
        }
        links
    })
}

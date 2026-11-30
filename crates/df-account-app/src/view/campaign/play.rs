//! The session page at `/app/sessions/:id/play`, the game launcher: what the table is doing, the
//! settings before the game starts, the television link and the phone QR code
//! (`planning/placement-slices/P0-session-page.md` section 6, #2021). The server decides every
//! state, link and offered action; this only draws them.

use super::{actions, lit_panel, panel, qr::qr_svg_data_url};
use crate::{
    copy,
    node::{Element, Node, el},
    route::Route,
    state::{Intent, PlayScreen, Remote, ReplayBlock, SLOW_START_POLLS, TableSync},
    view::{ButtonKind, button, error_summary, failed, link, loading, page_wide},
    wire::ErrorCode,
    wire_campaign::{
        GameLaunchView, PlacementAction, PlacementFailureKey, PlacementView, StartView, StopReason,
    },
};

pub(in crate::view) fn play(screen: &PlayScreen) -> Node {
    let view = match &screen.launch {
        Remote::Loading => {
            return page_wide("Game launcher", None)
                .child(loading("Getting your table ready"))
                .into();
        }
        Remote::Failed(error) => {
            if error.code == ErrorCode::NotFound {
                return page_wide("This game is no longer open", None)
                    .child(
                        el("p").text("This session may have ended or the link may be out of date."),
                    )
                    .child(back_to_games())
                    .into();
            }
            return page_wide("Game launcher", None)
                .child(failed(*error))
                .into();
        }
        Remote::Ready(view) => view,
    };
    let mut page =
        page_wide("Game launcher", Some(&view.campaign_name)).child(error_summary(screen.refusal));
    if screen.other_account_action {
        page = page.child(
            el("div")
                .class("hint")
                .attr("role", "status")
                .child(el("p").text("This action was started by another account on this device."))
                .child(actions(vec![button(
                    "Dismiss",
                    Some(Intent::DismissOtherAccountAction),
                    ButtonKind::Secondary,
                    false,
                )])),
        );
    }
    if screen.storage_failed {
        page = page.child(
            el("p")
                .class("hint")
                .attr("role", "alert")
                .text("We couldn't save this action on this device; try again."),
        );
    }
    if screen.reconnecting {
        page = page.child(
            el("p")
                .class("hint")
                .attr("role", "status")
                .text("Reconnecting..."),
        );
    }
    let body = if screen.polling_timed_out {
        lit_panel("We couldn't start your table")
            .child(el("p").text("Try again to check whether your table is ready."))
            .child(actions(vec![button(
                "Try again",
                Some(Intent::Retry),
                ButtonKind::Primary,
                false,
            )]))
    } else {
        table_panel(screen, view)
    };
    // What the table is doing is the page's one lit surface (every status panel is lit).
    let is_saving = screen
        .launcher
        .as_ref()
        .is_some_and(|launcher| launcher.save.is_sending());
    // Before the game starts the host sets it up, then opens the table; once it has started, what
    // the table is doing comes first and the settings follow.
    page = if view.has_started {
        page.child(body)
    } else {
        page.child(super::launcher::settings_panel(
            screen.launcher.as_deref(),
            false,
        ))
        .child(body)
    };
    if let TableSync::Unconfirmed(_) = screen.sync {
        let mut unconfirmed = panel("We couldn't confirm that.");
        if let Some(block) = screen.replay_block {
            unconfirmed = unconfirmed.child(el("p").text(match block {
                ReplayBlock::SignIn => "Sign in again, then check again.",
                ReplayBlock::AskHost => "Ask the host to check the table.",
                ReplayBlock::Wait => "Wait a moment, then check again.",
            }));
        }
        page = page.child(unconfirmed.child(actions(vec![button(
            "Check again",
            Some(Intent::CheckAgain),
            ButtonKind::Secondary,
            // Checking again drops the replies still out, a save's among them: it waits.
            is_saving,
        )])));
    }
    if view.table == PlacementView::Ready {
        page = page.child(start_panel(&view.start, view.is_simulated));
    }
    if view.has_started {
        page = page.child(super::launcher::settings_panel(
            screen.launcher.as_deref(),
            true,
        ));
    }
    page.into()
}

fn back_to_games() -> Node {
    actions(vec![link(
        "Back to your games",
        Route::Dashboard,
        "btn btn-gilt",
    )])
}

fn table_panel(screen: &PlayScreen, view: &GameLaunchView) -> Element {
    // One action at a time: while one is being kept, sent or unresolved, the offered action waits,
    // and the table is not opened while its settings are being saved.
    let is_busy = screen.sync != TableSync::Idle
        || screen.operation.ready().is_none()
        || screen
            .launcher
            .as_ref()
            .is_some_and(|launcher| launcher.save.is_sending());
    match &view.table {
        PlacementView::NotOpened => not_opened(screen, view, is_busy),
        PlacementView::Queued { position } => {
            lit_panel("Waiting for a free table").child(el("p").class("hint").text(format!(
                "You are number {position} in line. This page updates by itself."
            )))
        }
        PlacementView::Starting { stage, .. } => {
            let mut starting = lit_panel("Getting your table ready")
                .child(el("p").text(copy::start_stage(*stage)));
            if screen.waiting_polls >= SLOW_START_POLLS {
                starting = starting.child(el("p").class("hint").text("Taking longer than usual"));
            }
            starting.child(el("p").class("hint").text("This page updates by itself."))
        }
        PlacementView::Ready => links_panel(screen, view, lit_panel("Your table is ready")),
        PlacementView::Unresponsive { .. } => {
            let mut unresponsive =
                lit_panel("Your table is not answering").child(el("p").text(if view.can_manage {
                    "Give it a moment, or restart it."
                } else {
                    "The host can restart it."
                }));
            unresponsive = links_panel(screen, view, unresponsive);
            with_action(unresponsive, view, is_busy)
        }
        PlacementView::Failed { cause, .. } => {
            let mut failure = lit_panel("Your table did not start")
                .child(el("p").text(copy::table_failure(*cause)));
            if *cause == PlacementFailureKey::NotFunded && view.funding_needed {
                failure = failure.child(actions(vec![link(
                    "Set up funding",
                    Route::Lobby {
                        session_id: screen.session_id.clone(),
                    },
                    "btn btn-outline",
                )]));
            }
            with_action(failure, view, is_busy)
        }
        PlacementView::Asleep { .. } => {
            let asleep = lit_panel("Your table is asleep").child(el("p").text(concat!(
                "All phones have been away for a while, so the table was put away. ",
                "Your game is saved."
            )));
            let asleep = if view.can_manage {
                asleep
            } else {
                asleep.child(el("p").class("hint").text("Ask the host to wake it."))
            };
            with_action(asleep, view, is_busy)
        }
        PlacementView::Stopped { reason } => stopped(*reason, view, is_busy),
    }
}

fn not_opened(screen: &PlayScreen, view: &GameLaunchView, is_busy: bool) -> Element {
    if view.offered_action == Some(PlacementAction::OpenTable) {
        return with_action(lit_panel("This table is not open yet"), view, is_busy);
    }
    if view.can_manage && view.funding_needed {
        return lit_panel("Set up funding first").child(actions(vec![link(
            "Set up funding",
            Route::Lobby {
                session_id: screen.session_id.clone(),
            },
            "btn btn-gilt",
        )]));
    }
    let sentence = if !view.can_manage {
        "The host opens the table. This page updates by itself."
    } else if view.change_in_progress {
        "A change is in progress. This page updates by itself."
    } else {
        "Tables are not open for play yet."
    };
    lit_panel("This table is not open yet").child(el("p").class("hint").text(sentence))
}

fn stopped(reason: StopReason, view: &GameLaunchView, is_busy: bool) -> Element {
    match reason {
        StopReason::Ended => lit_panel("This game has ended").child(back_to_games()),
        StopReason::Abandoned => lit_panel("This game was put away after a long time")
            .child(el("p").text("Find it under your games."))
            .child(back_to_games()),
        StopReason::Crashed => with_action(
            lit_panel("Your table stopped unexpectedly").child(el("p").class("hint").text(
                if view.can_manage {
                    "Your game is saved."
                } else {
                    "The host can restart it."
                },
            )),
            view,
            is_busy,
        ),
        StopReason::Superseded => {
            lit_panel("This table was replaced by a newer one").child(back_to_games())
        }
    }
}

/// The one button the server offers, if any.
fn with_action(panel: Element, view: &GameLaunchView, is_busy: bool) -> Element {
    let Some(action) = view.offered_action else {
        return panel;
    };
    let (label, intent) = match (action, &view.table) {
        (PlacementAction::OpenTable, PlacementView::NotOpened) => {
            ("Open the table", Intent::OpenTable)
        }
        (PlacementAction::OpenTable, PlacementView::Asleep { .. }) => {
            ("Wake the table", Intent::OpenTable)
        }
        (PlacementAction::OpenTable, _) => ("Try again", Intent::OpenTable),
        (PlacementAction::RestartTable, _) => ("Restart the table", Intent::RestartTable),
    };
    panel.child(actions(vec![button(
        label,
        Some(intent),
        ButtonKind::Primary,
        is_busy,
    )]))
}

/// The television link for the manager, and the phone join for everyone, on a table that has them.
fn links_panel(screen: &PlayScreen, view: &GameLaunchView, panel: Element) -> Element {
    if screen.links_stale {
        return panel
            .child(match &view.display_url {
                // Unavailable while reconnecting: drawn as an unavailable control, not a lit one.
                Some(_) => el("span")
                    .class("btn btn-outline")
                    .attr("aria-disabled", "true")
                    .text("Open on your TV"),
                None => el("span"),
            })
            .child(
                el("p")
                    .class("hint")
                    .attr("role", "status")
                    .text("These links may be out of date. Reconnecting..."),
            );
    }
    let mut panel = panel;
    if let Some(display_url) = &view.display_url {
        panel = panel.child(actions(vec![
            el("a")
                .class("btn btn-gilt")
                .attr("href", display_url.as_str())
                .attr("target", "_blank")
                .attr("rel", "noopener noreferrer")
                .text("Open on your TV")
                .into(),
        ]));
    }
    if view.join_url.is_none() && view.room_code.is_none() {
        return panel;
    }
    // The phone join: the words (and the link for anyone who cannot scan), then the code to scan.
    let mut words = el("div")
        .class("phone-join-words")
        .child(el("h3").text("Players join from their phones"));
    if let Some(join_url) = &view.join_url {
        words = words.child(
            el("p").child(
                el("a")
                    .class("join-link")
                    .attr("href", join_url.as_str())
                    .attr("target", "_blank")
                    .attr("rel", "noopener noreferrer")
                    .text(join_url.as_str()),
            ),
        );
    }
    if let Some(code) = &view.room_code {
        words = words.child(el("p").class("room-code").text(format!("Room code {code}")));
    }
    let mut join = el("div").class("phone-join").child(words);
    if let Some(data_url) = view.join_qr.as_ref().and_then(qr_svg_data_url) {
        join = join.child(
            el("img")
                .class("qr")
                .attr("src", data_url)
                .attr("alt", "QR code for the phone join link"),
        );
    }
    panel.child(join)
}

/// One line about how the story's start is going, under a ready table.
fn start_panel(start: &StartView, is_simulated: bool) -> Element {
    let simulated = |panel: Element| {
        if is_simulated {
            panel.child(
                el("p")
                    .class("hint")
                    .text("Simulated start: this preview table does not run a game."),
            )
        } else {
            panel
        }
    };
    let line = match start {
        StartView::NotRequested => return el("div"),
        StartView::Preparing => "The host is getting the story ready",
        StartView::Granted | StartView::Starting => "The story is starting",
        StartView::Active => "The game is running",
        StartView::Refused { reasons } => {
            return simulated(
                panel("The game could not start yet:").child(
                    el("ul").children(
                        reasons
                            .iter()
                            .map(|reason| el("li").text(copy::start_reason(*reason)).into()),
                    ),
                ),
            );
        }
    };
    simulated(panel(line))
}

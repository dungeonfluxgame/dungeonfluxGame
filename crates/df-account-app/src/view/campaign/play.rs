//! The session page at `/app/sessions/:id/play`, the game launcher: what the table is doing, the
//! settings before the game starts, the television link and the phone QR code
//! (`planning/placement-slices/P0-session-page.md` section 6, #2021). The server decides every
//! state, link and offered action; this only draws them.

use super::{actions, lit_panel, panel, qr::qr_svg_data_url};
use crate::{
    copy::{self, launcher as words},
    node::{Element, Node, el},
    route::Route,
    state::{Intent, Model, PlayScreen, Remote, ReplayBlock, SLOW_START_POLLS, TableSync},
    view::{ButtonKind, button, error_summary, failed, link, loading, page_wide, safe_href},
    wire::ErrorCode,
    wire_campaign::{
        GameLaunchView, PlacementAction, PlacementFailureKey, PlacementView, StartView, StopReason,
    },
};

pub(in crate::view) fn play(screen: &PlayScreen, model: &Model, lang: copy::Lang) -> Node {
    let view = match &screen.launch {
        Remote::Loading => {
            return page_wide(copy::shell::GAME_LAUNCHER.get(lang), None)
                .child(loading(words::GETTING_YOUR_TABLE_READY.get(lang)))
                .into();
        }
        Remote::Failed(error) => {
            if error.code == ErrorCode::NotFound {
                return page_wide(words::GAME_NO_LONGER_OPEN.get(lang), None)
                    .child(el("p").text(words::SESSION_MAY_HAVE_ENDED.get(lang)))
                    .child(back_to_games(lang))
                    .into();
            }
            return page_wide(copy::shell::GAME_LAUNCHER.get(lang), None)
                .child(failed(*error))
                .into();
        }
        Remote::Ready(view) => view,
    };
    let mut page = page_wide(
        copy::shell::GAME_LAUNCHER.get(lang),
        Some(&view.campaign_name),
    )
    .child(error_summary(screen.refusal));
    if screen.other_account_action {
        page = page.child(
            el("div")
                .class("hint")
                .attr("role", "status")
                .child(el("p").text(words::OTHER_ACCOUNT_ACTION.get(lang)))
                .child(actions(vec![button(
                    words::DISMISS.get(lang),
                    Some(Intent::DismissOtherAccountAction),
                    ButtonKind::Secondary,
                    false,
                )])),
        );
    }
    if screen.storage_failed {
        // A problem message: it stays English, as the refusal messages do.
        page = page.child(
            el("p")
                .class("hint")
                .attr("role", "alert")
                .attr("lang", "en")
                .text("We couldn't save this action on this device; try again."),
        );
    }
    if screen.reconnecting {
        page = page.child(
            el("p")
                .class("hint")
                .attr("role", "status")
                .text(words::RECONNECTING.get(lang)),
        );
    }
    let body = if screen.polling_timed_out {
        lit_panel(words::COULD_NOT_START_TABLE.get(lang))
            .child(el("p").text(words::TRY_AGAIN_TO_CHECK.get(lang)))
            .child(actions(vec![button(
                copy::shell::TRY_AGAIN.get(lang),
                Some(Intent::Retry),
                ButtonKind::Primary,
                false,
            )]))
    } else {
        table_panel(screen, view, model, lang)
    };
    // What the table is doing is the page's one lit surface (every status panel is lit).
    let is_saving = screen
        .launcher
        .as_ref()
        .is_some_and(|launcher| launcher.save.is_sending());
    // What the table is doing is always the first lit surface on the launcher, so Open the table,
    // Getting your table ready, and Open on your TV + phone QR are visible immediately without
    // scrolling past settings; campaign settings follow directly below.
    page = page.child(body);
    if let TableSync::Unconfirmed(_) = screen.sync {
        let mut unconfirmed = panel(words::COULD_NOT_CONFIRM.get(lang));
        if let Some(block) = screen.replay_block {
            unconfirmed = unconfirmed.child(el("p").text(match block {
                ReplayBlock::SignIn => words::REPLAY_SIGN_IN.get(lang),
                ReplayBlock::AskHost => words::REPLAY_ASK_HOST.get(lang),
                ReplayBlock::Wait => words::REPLAY_WAIT.get(lang),
            }));
        }
        page = page.child(unconfirmed.child(actions(vec![button(
            copy::shell::CHECK_AGAIN.get(lang),
            Some(Intent::CheckAgain),
            ButtonKind::Secondary,
            // Checking again drops the replies still out, a save's among them: it waits.
            is_saving,
        )])));
    }
    if view.table == PlacementView::Ready {
        page = page.child(start_panel(&view.start, view.is_simulated, lang));
    }
    page = page.child(super::launcher::settings_panel(
        screen.launcher.as_deref(),
        view.has_started,
        lang,
    ));
    page.into()
}

fn back_to_games(lang: copy::Lang) -> Node {
    actions(vec![link(
        words::BACK_TO_GAMES.get(lang),
        Route::Dashboard,
        "btn btn-gilt",
    )])
}

fn table_panel(
    screen: &PlayScreen,
    view: &GameLaunchView,
    model: &Model,
    lang: copy::Lang,
) -> Element {
    // One action at a time: while one is being kept, sent or unresolved, the offered action waits,
    // and the table is not opened while its settings are being saved.
    let is_busy = screen.sync != TableSync::Idle
        || screen.operation.ready().is_none()
        || screen
            .launcher
            .as_ref()
            .is_some_and(|launcher| launcher.save.is_sending());
    match &view.table {
        PlacementView::NotOpened => not_opened(screen, view, model, is_busy, lang),
        PlacementView::Queued { position } => lit_panel(words::WAITING_FOR_FREE_TABLE.get(lang))
            .child(el("p").class("hint").text(words::in_line(lang, position))),
        PlacementView::Starting { stage, .. } => {
            let mut starting = lit_panel(words::GETTING_YOUR_TABLE_READY.get(lang))
                .child(el("p").text(words::start_stage(lang, *stage)));
            if screen.waiting_polls >= SLOW_START_POLLS {
                starting =
                    starting.child(el("p").class("hint").text(words::TAKING_LONGER.get(lang)));
            }
            starting.child(
                el("p")
                    .class("hint")
                    .text(copy::shell::UPDATES_BY_ITSELF.get(lang)),
            )
        }
        PlacementView::Ready => links_panel(
            screen,
            view,
            lit_panel(words::TABLE_IS_READY.get(lang)),
            lang,
        ),
        PlacementView::Unresponsive { .. } => {
            let mut unresponsive = lit_panel(words::TABLE_NOT_ANSWERING.get(lang)).child(
                el("p").text(if view.can_manage {
                    words::GIVE_IT_A_MOMENT.get(lang)
                } else {
                    words::THE_HOST_CAN_RESTART.get(lang)
                }),
            );
            unresponsive = links_panel(screen, view, unresponsive, lang);
            with_action(unresponsive, view, is_busy, lang)
        }
        PlacementView::Failed { cause, .. } => {
            let mut failure = lit_panel(words::TABLE_DID_NOT_START.get(lang))
                .child(el("p").text(words::table_failure(lang, *cause)));
            if *cause == PlacementFailureKey::NotFunded && view.funding_needed {
                failure = failure.child(actions(vec![link(
                    words::SET_UP_FUNDING.get(lang),
                    Route::Lobby {
                        session_id: screen.session_id.clone(),
                    },
                    "btn btn-outline",
                )]));
            }
            with_action(failure, view, is_busy, lang)
        }
        PlacementView::Asleep { .. } => {
            let asleep = lit_panel(words::TABLE_ASLEEP.get(lang)).child(el("p").text(format!(
                "{} {}",
                words::ASLEEP_TEXT.get(lang),
                words::YOUR_GAME_IS_SAVED.get(lang)
            )));
            let asleep = if view.can_manage {
                asleep
            } else {
                asleep.child(
                    el("p")
                        .class("hint")
                        .text(words::ASK_HOST_TO_WAKE.get(lang)),
                )
            };
            with_action(asleep, view, is_busy, lang)
        }
        PlacementView::Stopped { reason } => stopped(*reason, view, is_busy, lang),
    }
}

fn not_opened(
    screen: &PlayScreen,
    view: &GameLaunchView,
    model: &Model,
    is_busy: bool,
    lang: copy::Lang,
) -> Element {
    if view.offered_action == Some(PlacementAction::OpenTable) {
        return with_action(
            lit_panel(words::TABLE_NOT_OPEN_YET.get(lang)),
            view,
            is_busy,
            lang,
        );
    }
    if view.can_manage && view.funding_needed && !model.live_session_available() {
        return lit_panel(words::SET_UP_FUNDING_FIRST.get(lang)).child(actions(vec![link(
            words::SET_UP_FUNDING.get(lang),
            Route::Lobby {
                session_id: screen.session_id.clone(),
            },
            "btn btn-gilt",
        )]));
    }
    if view.can_manage
        && !view.change_in_progress
        && let Some(session) = model
            .live_session
            .as_ref()
            .filter(|live| live.session_id == screen.session_id)
    {
        return lit_panel(words::TABLE_IS_READY.get(lang)).child(
            crate::view::customer::live_session_links(session, model, lang),
        );
    }
    let sentence = if !view.can_manage {
        words::HOST_OPENS_TABLE.get(lang)
    } else if view.change_in_progress {
        words::CHANGE_IN_PROGRESS.get(lang)
    } else {
        words::TABLES_NOT_OPEN_YET.get(lang)
    };
    let mut panel =
        lit_panel(words::TABLE_NOT_OPEN_YET.get(lang)).child(el("p").class("hint").text(sentence));
    if view.can_manage && !view.change_in_progress {
        let starting = model.starting_live_session.is_sending();
        panel = panel
            .child(error_summary(model.starting_live_session.error()))
            .child(actions(vec![button(
                if starting {
                    copy::dashboard::STARTING_LIVE_SESSION.get(lang)
                } else {
                    copy::dashboard::START_LIVE_SESSION.get(lang)
                },
                Some(Intent::StartLiveSession {
                    session_id: Some(screen.session_id.clone()),
                    adventure_id: None,
                }),
                ButtonKind::Primary,
                starting,
            )]));
    }
    panel
}

fn stopped(reason: StopReason, view: &GameLaunchView, is_busy: bool, lang: copy::Lang) -> Element {
    match reason {
        StopReason::Ended => lit_panel(words::GAME_HAS_ENDED.get(lang)).child(back_to_games(lang)),
        StopReason::Abandoned => lit_panel(words::GAME_PUT_AWAY.get(lang))
            .child(el("p").text(words::FIND_IT_UNDER_GAMES.get(lang)))
            .child(back_to_games(lang)),
        StopReason::Crashed => with_action(
            lit_panel(words::TABLE_STOPPED.get(lang)).child(el("p").class("hint").text(
                if view.can_manage {
                    words::YOUR_GAME_IS_SAVED.get(lang)
                } else {
                    words::THE_HOST_CAN_RESTART.get(lang)
                },
            )),
            view,
            is_busy,
            lang,
        ),
        StopReason::Superseded => {
            lit_panel(words::TABLE_REPLACED.get(lang)).child(back_to_games(lang))
        }
    }
}

/// The one button the server offers, if any.
fn with_action(panel: Element, view: &GameLaunchView, is_busy: bool, lang: copy::Lang) -> Element {
    let Some(action) = view.offered_action else {
        return panel;
    };
    let (label, intent) = match (action, &view.table) {
        (PlacementAction::OpenTable, PlacementView::NotOpened) => {
            (words::OPEN_THE_TABLE.get(lang), Intent::OpenTable)
        }
        (PlacementAction::OpenTable, PlacementView::Asleep { .. }) => {
            (words::WAKE_THE_TABLE.get(lang), Intent::OpenTable)
        }
        (PlacementAction::OpenTable, _) => (copy::shell::TRY_AGAIN.get(lang), Intent::OpenTable),
        (PlacementAction::RestartTable, _) => {
            (words::RESTART_THE_TABLE.get(lang), Intent::RestartTable)
        }
    };
    panel.child(actions(vec![button(
        label,
        Some(intent),
        ButtonKind::Primary,
        is_busy,
    )]))
}

/// The television link for the manager, and the phone join for everyone, on a table that has them.
fn links_panel(
    screen: &PlayScreen,
    view: &GameLaunchView,
    panel: Element,
    lang: copy::Lang,
) -> Element {
    if screen.links_stale {
        return panel
            .child(match &view.display_url {
                // Unavailable while reconnecting: drawn as an unavailable control, not a lit one.
                Some(_) => el("span")
                    .class("btn btn-outline")
                    .attr("aria-disabled", "true")
                    .text(words::OPEN_ON_YOUR_TV.get(lang)),
                None => el("span"),
            })
            .child(
                el("p")
                    .class("hint")
                    .attr("role", "status")
                    .text(words::LINKS_MAY_BE_OLD.get(lang)),
            );
    }
    let mut panel = panel;
    if let Some(display_url) = view.display_url.as_deref().and_then(safe_href) {
        panel = panel.child(actions(vec![
            el("a")
                .class("btn btn-gilt")
                .attr("href", display_url)
                .attr("target", "_blank")
                .attr("rel", "noopener noreferrer")
                .text(words::OPEN_ON_YOUR_TV.get(lang))
                .into(),
        ]));
    }
    let safe_join_url = view.join_url.as_deref().and_then(safe_href);
    if safe_join_url.is_none() && view.room_code.is_none() {
        return panel;
    }
    // The phone join: the words (and the link for anyone who cannot scan), then the code to scan.
    let mut words_node = el("div")
        .class("phone-join-words")
        .child(el("h3").text(words::JOIN_FROM_PHONES.get(lang)));
    if let Some(join_url) = safe_join_url {
        words_node = words_node.child(
            el("p").child(
                el("a")
                    .class("join-link")
                    .attr("href", join_url)
                    .attr("target", "_blank")
                    .attr("rel", "noopener noreferrer")
                    .text(join_url),
            ),
        );
    }
    if let Some(code) = &view.room_code {
        words_node = words_node.child(
            el("p")
                .class("room-code")
                .text(words::room_code(lang, code)),
        );
    }
    let mut join = el("div").class("phone-join").child(words_node);
    if let Some(data_url) = view.join_qr.as_ref().and_then(qr_svg_data_url) {
        join = join.child(
            el("img")
                .class("qr")
                .attr("src", data_url)
                .attr("alt", words::PHONE_JOIN_QR_ALT.get(lang)),
        );
    }
    panel.child(join)
}

/// One line about how the story's start is going, under a ready table.
fn start_panel(start: &StartView, is_simulated: bool, lang: copy::Lang) -> Element {
    let simulated = |panel: Element| {
        if is_simulated {
            panel.child(el("p").class("hint").text(words::SIMULATED_START.get(lang)))
        } else {
            panel
        }
    };
    let line =
        match start {
            StartView::NotRequested => return el("div"),
            StartView::Preparing => words::HOST_GETTING_STORY_READY.get(lang),
            StartView::Granted | StartView::Starting => words::STORY_STARTING.get(lang),
            StartView::Active => words::GAME_RUNNING.get(lang),
            StartView::Refused { reasons } => {
                return simulated(
                    panel(words::START_NOT_YET.get(lang)).child(
                        el("ul").children(reasons.iter().map(|reason| {
                            el("li").text(words::start_reason(lang, *reason)).into()
                        })),
                    ),
                );
            }
        };
    simulated(panel(line))
}

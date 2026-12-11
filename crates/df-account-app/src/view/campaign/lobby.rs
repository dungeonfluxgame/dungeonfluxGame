//! Owner decision 2026-10-26: the website owns membership and funding; the game owns its room.

use super::{actions, is_busy, lit_panel, panel, pill};
#[cfg(test)]
#[path = "funding_tests.rs"]
mod funding_tests;
use crate::{
    copy, money,
    node::{Element, Node, el},
    route::Route,
    state::{Field, Form, Intent, LobbyScreen, Model, Remote},
    view::{ButtonKind, button, checkbox, error_summary, failed, link, loading, page_wide},
    wire_campaign::{FundingNote, LobbyMember, LobbyView, StartBlocker},
};

pub(in crate::view) fn lobby(screen: &LobbyScreen, model: &Model, lang: copy::Lang) -> Node {
    let lobby = match &screen.lobby {
        Remote::Loading => {
            return page_wide(copy::campaign::SESSION.get(lang), None)
                .child(loading(copy::campaign::OPENING_SESSION.get(lang)))
                .into();
        }
        Remote::Failed(error) => {
            return page_wide(copy::campaign::SESSION.get(lang), None)
                .child(failed(*error))
                .into();
        }
        Remote::Ready(lobby) => lobby,
    };
    let busy = is_busy(screen.action, &screen.operation);
    let standalone_live = model.live_session_available() && lobby.can_manage && is_open(lobby);
    let mut sections = el("div").class("stack");
    sections = sections.child(members_panel(lobby, lang));
    // The pre-start cost wording ("No charge until ...") is wrong once the session runs, and
    // standalone live sessions fund inside the table lobby without sponsor pre-approval.
    if is_open(lobby) && !standalone_live {
        sections = sections.child(funding_panel(lobby.funding_note, screen, busy, lang));
    }
    sections = sections.child(table_panel(lobby, &screen.session_id, model, busy, lang));
    page_wide(&lobby.campaign_name, None)
        .child(error_summary(screen.action.error()))
        .child(
            el("p")
                .class("hint")
                .text(copy::shell::UPDATES_BY_ITSELF.get(lang)),
        )
        .child(sections)
        .into()
}

/// The way on to the table page, open to everyone and never held back by a blocker (a table that
/// cannot open says why there); the host may also cancel a lobby that has not started.
fn table_panel(
    lobby: &LobbyView,
    session_id: &str,
    model: &Model,
    busy: bool,
    lang: copy::Lang,
) -> Element {
    let standalone_live = model.live_session_available() && lobby.can_manage && is_open(lobby);
    let mut table = lit_panel(copy::campaign::THE_TABLE.get(lang));
    if lobby.can_manage && is_open(lobby) {
        let blockers: Vec<StartBlocker> = lobby
            .start_blockers
            .iter()
            .copied()
            .filter(|blocker| !(standalone_live && *blocker == StartBlocker::FundingNotReady))
            .collect();
        if !blockers.is_empty() {
            table = table.child(blockers_list(&blockers, lang));
        }
    }
    if standalone_live {
        if let Some(session) = model
            .live_session
            .as_ref()
            .filter(|live| live.session_id == session_id)
        {
            table = table.child(crate::view::customer::live_session_links(
                session, model, lang,
            ));
        } else {
            let starting = model.starting_live_session.is_sending();
            table = table
                .child(error_summary(model.starting_live_session.error()))
                .child(actions(vec![button(
                    if starting {
                        copy::dashboard::STARTING_LIVE_SESSION.get(lang)
                    } else {
                        copy::dashboard::START_LIVE_SESSION.get(lang)
                    },
                    Some(Intent::StartLiveSession {
                        session_id: Some(session_id.to_owned()),
                        adventure_id: None,
                    }),
                    ButtonKind::Primary,
                    starting,
                )]));
        }
    }
    let mut buttons = vec![link(
        copy::campaign::GO_TO_TABLE.get(lang),
        Route::Play {
            session_id: session_id.to_owned(),
        },
        if standalone_live {
            "btn btn-outline"
        } else {
            "btn btn-gilt"
        },
    )];
    if can_cancel(lobby) {
        buttons.push(button(
            copy::shell::CANCEL.get(lang),
            Some(Intent::CancelLobby),
            ButtonKind::Secondary,
            busy,
        ));
    }
    table.child(actions(buttons))
}

/// A lobby that is still gathering: not started and not over (an ended session's lobby is the
/// `SessionNotInLobby` blocker alone).
fn is_open(lobby: &LobbyView) -> bool {
    !lobby.has_started
        && !lobby
            .start_blockers
            .contains(&StartBlocker::SessionNotInLobby)
}

/// Cancelling returns the sponsor's credit, so only the person whose credit it is is offered it:
/// the host, who alone is shown the credit note (a co-host would be refused).
fn can_cancel(lobby: &LobbyView) -> bool {
    lobby.can_manage && is_open(lobby) && matches!(lobby.funding_note, FundingNote::HostCredit(_))
}

fn members_panel(lobby: &LobbyView, lang: copy::Lang) -> Element {
    panel(copy::campaign::WHO_HAS_JOINED.get(lang)).child(
        el("ul")
            .class("rows")
            .children(lobby.members.iter().map(|member| member_row(member, lang))),
    )
}

fn member_row(member: &LobbyMember, lang: copy::Lang) -> Node {
    let mut title = el("span")
        .class("row-title")
        .text(member.display_name.clone());
    if member.is_me {
        title = title
            .text(" ")
            .child(pill(copy::campaign::YOU.get(lang), "pill-wait"));
    }
    el("li").child(title).into()
}

fn funding_panel(
    note: FundingNote,
    screen: &LobbyScreen,
    is_busy: bool,
    lang: copy::Lang,
) -> Element {
    let sentence = match note {
        FundingNote::NoChargeUntilHostStarts => {
            copy::campaign::NO_CHARGE_UNTIL_HOST_STARTS.get(lang)
        }
        FundingNote::WaitingForSponsor => copy::campaign::WAITING_FOR_SPONSOR.get(lang),
        FundingNote::HostCredit(quote) => {
            let mut cost = panel(copy::campaign::USE_YOUR_CREDIT.get(lang))
                .child(el("p").text(copy::campaign::table_price(
                    lang,
                    &money::charge(quote.hourly_micro_dollars),
                    &money::balance(quote.available_micro_dollars),
                )))
                .child(el("p").text(copy::campaign::NO_CHARGE_UNTIL_START.get(lang)));
            if quote.consented_at_ms.is_some() {
                cost = cost.child(el("p").text(copy::campaign::credit_approved_up_to(
                    lang,
                    &money::charge(quote.cap_micro_dollars),
                )));
            } else {
                cost = cost.child(
                    el("div")
                        .class("stack")
                        .child(checkbox(
                            Field::FundingChoice,
                            &copy::campaign::use_credit_up_to(
                                lang,
                                &money::charge(quote.cap_micro_dollars),
                            ),
                            screen.consent_checked,
                            screen.action.error(),
                        ))
                        .child(button(
                            copy::campaign::CONFIRM_CREDIT_USE.get(lang),
                            Some(Intent::Submit(Form::Action)),
                            ButtonKind::Primary,
                            is_busy || !screen.consent_checked,
                        )),
                );
            }
            if !quote.is_fundable && quote.available_micro_dollars < quote.cap_micro_dollars {
                cost = cost.child(el("p").text(copy::campaign::ADD_CREDIT_FIRST_HOUR.get(lang)));
            } else if quote.consented_at_ms.is_none() {
                cost =
                    cost.child(el("p").text(copy::campaign::APPROVE_CREDIT_BEFORE_START.get(lang)));
            }
            return cost;
        }
    };
    panel(copy::campaign::COST.get(lang)).child(el("p").text(sentence))
}

fn blockers_list(blockers: &[StartBlocker], lang: copy::Lang) -> Element {
    el("ul")
        .attr("id", "start-blockers")
        .children(blockers.iter().map(|blocker| {
            el("li")
                .text(copy::campaign::start_blocker(lang, *blocker))
                .into()
        }))
}

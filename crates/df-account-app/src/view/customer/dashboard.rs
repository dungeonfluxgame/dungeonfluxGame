//! The customer dashboard: what to play next, the adventures, your campaigns and a credit summary.
//! Everything else (activity, assets, numbers, account) has its own page in the nav.

use super::{empty, section};
use crate::view::{
    ButtonKind, button, error_summary, failed, launcher_link, link, new_tab_link, page_wide,
    remote, status_line,
};
use crate::{
    copy::{Lang, dashboard as text, shell},
    money,
    node::{Node, el},
    route::Route,
    state::{DashboardScreen, Intent, Model, Remote},
    wire::{OverviewView, TrialView},
    wire_campaign::{CampaignCard, CampaignRole, DashboardView, FundingNote, InvitePreview},
};

pub(in crate::view) fn dashboard(screen: &DashboardScreen, model: &Model, lang: Lang) -> Node {
    let mut content = page_wide(shell::YOUR_TABLES.get(lang), None);
    if let Some(account) = model.account().filter(|account| !account.is_verified) {
        content = content.child(verify_prompt(screen, &account.email, lang));
    }
    content
        .child(play_panel(screen, model, lang))
        .child(invitation_section(screen, model.offset_east_minutes, lang))
        .child(adventures_section(screen, model, lang))
        // Your campaigns and your credit side by side on a wide screen,
        // one after the other on a phone.
        .child(
            el("div")
                .class("cols cols-main dashboard-columns")
                .child(campaigns_section(
                    &screen.campaigns,
                    model.offset_east_minutes,
                    lang,
                ))
                .child(credit_section(&screen.overview, lang)),
        )
        .into()
}

/// The top of the page: the campaign to continue (its name first), or a new table, with the room
/// code beside. One primary action; the price and approval note sits next to the action it governs.
fn play_panel(screen: &DashboardScreen, model: &Model, lang: Lang) -> Node {
    let resumable = resumable_campaign(&screen.campaigns)
        .and_then(|card| card.live_session_id.as_ref().map(|id| (card, id)));
    let mut actions = el("div").class("actions play-actions");
    let mut heading = el("div").class("play-heading");
    match resumable {
        Some((card, session_id)) => {
            heading = heading
                .child(
                    el("p")
                        .class("play-context")
                        .text(text::CONTINUE_CAMPAIGN.get(lang)),
                )
                .child(
                    el("h2")
                        .attr("id", "play-title")
                        .class("play-name")
                        .text(card.name.clone()),
                );
            // The session's game launcher, in a tab of its own.
            actions = actions.child(
                new_tab_link(
                    text::RESUME.get(lang),
                    &Route::Play {
                        session_id: session_id.clone(),
                    }
                    .path(),
                    "btn btn-gilt",
                )
                .attr("aria-label", text::resume_aria(lang, &card.name)),
            );
        }
        None => {
            heading = heading
                .child(
                    el("h2")
                        .attr("id", "play-title")
                        .class("play-name")
                        .text(text::START_PLAYING.get(lang)),
                )
                .child(
                    el("p")
                        .class("play-lede")
                        .text(text::START_PLAYING_LEDE.get(lang)),
                );
        }
    }
    // Play now opens the game launcher in a new tab, which presses Play now with this page's key;
    // the price is approved in the lobby, never here.
    if resumable.is_none() {
        actions = actions.child(launcher_link(
            shell::PLAY_NOW.get(lang),
            shell::PLAY_NOW_ARIA.get(lang),
            None,
            model,
            "btn btn-gilt",
        ));
    }
    let is_verified = model.account().is_some_and(|account| account.is_verified);
    let session_target = resumable.map(|(_, id)| id.clone());
    if model.live_session.is_none() {
        actions = actions.child(button(
            if model.starting_live_session.is_sending() {
                text::STARTING_LIVE_SESSION.get(lang)
            } else {
                text::START_LIVE_SESSION.get(lang)
            },
            Some(Intent::StartLiveSession {
                session_id: session_target,
                adventure_id: None,
            }),
            ButtonKind::Secondary,
            !is_verified || model.starting_live_session.is_sending(),
        ));
    }
    actions = actions.child(link(
        text::JOIN_WITH_ROOM_CODE.get(lang),
        Route::Join { token: None },
        "btn btn-outline",
    ));
    let mut panel = el("section")
        .class("panel panel-lit play-panel")
        .attr("aria-labelledby", "play-title")
        .child(heading)
        .child(error_summary(
            model
                .starting_live_session
                .error()
                .or_else(|| model.entering_live_play.error()),
        ))
        .child(actions);
    if let Some(session) = &model.live_session {
        panel = panel.child(live_session_links(session, model, lang));
    }
    panel
        .child(
            el("div")
                .class("play-note")
                .child(play_now_price_line(screen, lang)),
        )
        .into()
}

/// Renders the active isolated session's TV link, player handset link, shareable join link, and
/// option to start a fresh session. Never links to bare `/tv` or `/play`.
pub(in crate::view) fn live_session_links(
    session: &crate::wire::LiveSessionView,
    model: &Model,
    lang: Lang,
) -> Node {
    let is_busy = model.starting_live_session.is_sending();
    el("div")
        .class("live-session-links")
        .attr("tabindex", "-1")
        .attr("data-df-focus", "live-session")
        .child(
            el("p")
                .class("hint")
                .text(text::LIVE_SESSION_READY.get(lang)),
        )
        .child(
            el("div")
                .class("actions play-actions")
                .child(
                    new_tab_link(
                        text::OPEN_TV_SCREEN.get(lang),
                        &session.tv_url,
                        "btn btn-gilt",
                    )
                    .attr("aria-label", text::OPEN_TV_SCREEN_ARIA.get(lang)),
                )
                .child(
                    new_tab_link(
                        text::OPEN_PLAYER_HANDSET.get(lang),
                        &session.play_url,
                        "btn btn-outline",
                    )
                    .attr("aria-label", text::OPEN_PLAYER_HANDSET_ARIA.get(lang)),
                )
                .child(button(
                    text::COPY_PLAYER_LINK.get(lang),
                    Some(Intent::CopyText(session.join_url.clone())),
                    ButtonKind::Secondary,
                    false,
                ))
                .child(button(
                    text::NEW_LIVE_SESSION.get(lang),
                    Some(Intent::StartLiveSession {
                        session_id: None,
                        adventure_id: None,
                    }),
                    ButtonKind::Quiet,
                    is_busy,
                )),
        )
        .child(
            el("p")
                .class("join-link")
                .child(el("code").text(session.join_url.clone())),
        )
        .into()
}

/// The catalog adventures, each with its picture and a button that starts that adventure. Nothing
/// is drawn until the dashboard has loaded; a catalog the service did not send draws no section.
fn adventures_section(screen: &DashboardScreen, model: &Model, lang: Lang) -> Node {
    let Some(view) = screen
        .campaigns
        .ready()
        .filter(|view| !view.adventures.is_empty())
    else {
        return Node::Text(String::new());
    };
    section("adventures-title", text::ADVENTURES.get(lang))
        // The disclosure once, above the cards: pressing Play never approves or spends credit
        // (only the table's own price approval does).
        .child(
            el("p")
                .class("section-lede adventure-disclosure")
                .text(text::ADVENTURE_DISCLOSURE.get(lang)),
        )
        .child(
            el("ul")
                .class("adventure-cards")
                .children(view.adventures.iter().map(|adventure| {
                    let seats = if adventure.min_seats == adventure.max_seats {
                        shell::players(lang, u32::from(adventure.max_seats))
                    } else {
                        text::players_range(lang, adventure.min_seats, adventure.max_seats)
                    };
                    el("li")
                        .class("adventure-card")
                        .child(
                            el("img")
                                .class("adventure-picture")
                                .attr("src", adventure.picture_url.clone())
                                .attr("alt", ""),
                        )
                        .child(
                            el("div")
                                .class("adventure-body")
                                // The adventure catalog is written in English.
                                .child(el("h3").attr("lang", "en").text(adventure.name.clone()))
                                .child(
                                    el("p")
                                        .class("adventure-summary")
                                        .attr("lang", "en")
                                        .text(adventure.summary.clone()),
                                )
                                .child(el("p").class("adventure-seats").text(seats)),
                        )
                        .child(launcher_link(
                            text::PLAY.get(lang),
                            &text::play_aria(lang, &adventure.name),
                            Some(adventure.adventure_id.clone()),
                            model,
                            "btn btn-outline",
                        ))
                        .into()
                })),
        )
        .into()
}

fn resumable_campaign(campaigns: &Remote<DashboardView>) -> Option<&CampaignCard> {
    campaigns.ready()?.campaigns.iter().find(|campaign| {
        campaign.role == CampaignRole::Host
            && !campaign.is_archived
            && campaign.live_session_id.is_some()
    })
}

fn play_now_price(screen: &DashboardScreen) -> Option<(u64, u64, bool)> {
    if resumable_campaign(&screen.campaigns).is_some() {
        match &screen.resume_lobby {
            Remote::Ready(lobby) => {
                if let FundingNote::HostCredit(quote) = lobby.funding_note {
                    return Some((quote.hourly_micro_dollars, quote.cap_micro_dollars, true));
                }
            }
            Remote::Loading | Remote::Failed(_) => {}
        }
    }
    None
}

/// Whether the open table's price and limit were already approved (the server records consent once
/// and skips it afterwards), so there is nothing left to approve.
fn is_price_approved(screen: &DashboardScreen) -> bool {
    matches!(
        &screen.resume_lobby,
        Remote::Ready(lobby)
            if matches!(
                lobby.funding_note,
                FundingNote::HostCredit(quote) if quote.consented_at_ms.is_some()
            )
    )
}

fn play_now_price_line(screen: &DashboardScreen, lang: Lang) -> Node {
    let Some((hourly_micro_dollars, limit_micro_dollars, is_session_limit)) =
        play_now_price(screen)
    else {
        if resumable_campaign(&screen.campaigns).is_none() {
            return el("p")
                .class("play-now-price")
                .text(text::PLAY_NOW_EXPLAINED.get(lang))
                .into();
        }
        if let Some(error) = play_now_price_error(screen) {
            return failed(error);
        }
        // A table that answered with no quote has no price to state; only an answer still on its
        // way is "checking".
        if matches!(&screen.resume_lobby, Remote::Ready(_)) {
            return Node::Text(String::new());
        }
        return el("p")
            .class("hint")
            .text(text::CHECKING_TABLE_PRICE.get(lang))
            .into();
    };
    let running = matches!(&screen.resume_lobby, Remote::Ready(lobby) if lobby.has_started);
    let limit = text::spending_limit(lang, &money::charge(limit_micro_dollars), is_session_limit);
    let approval = if running {
        text::APPROVAL_RUNNING.get(lang)
    } else if is_price_approved(screen) {
        text::APPROVAL_APPROVED.get(lang)
    } else {
        text::APPROVAL_PENDING.get(lang)
    };
    el("p")
        .class("play-now-price")
        .text(text::table_price(
            lang,
            &money::charge(hourly_micro_dollars),
            &limit,
            approval,
        ))
        .into()
}

fn play_now_price_error(screen: &DashboardScreen) -> Option<crate::wire::ApiError> {
    if resumable_campaign(&screen.campaigns).is_some()
        && let Remote::Failed(error) = &screen.resume_lobby
        && error.code != crate::wire::ErrorCode::NotFound
    {
        return Some(*error);
    }
    None
}

fn verify_prompt(screen: &DashboardScreen, email: &str, lang: Lang) -> Node {
    let mut prompt = el("section")
        .class("panel panel-warn verify-prompt")
        .attr("aria-labelledby", "verify-title")
        .child(
            el("h2")
                .attr("id", "verify-title")
                .text(text::VERIFY_TITLE.get(lang)),
        )
        .child(el("p").text(text::VERIFY_LEDE.get(lang)))
        .child(el("p").text(text::verify_link_sent(lang, email)))
        .child(error_summary(screen.resend.error()));
    prompt = if screen.is_resent {
        prompt.child(status_line(text::NEW_LINK_ON_WAY.get(lang)))
    } else {
        let is_sending = screen.resend.is_sending();
        prompt.child(button(
            if is_sending {
                text::SENDING_NEW_LINK.get(lang)
            } else {
                text::SEND_NEW_LINK.get(lang)
            },
            Some(Intent::ResendVerification),
            ButtonKind::Secondary,
            is_sending,
        ))
    };
    prompt.into()
}

/// A compact credit summary: what can be spent, one action to add more, one link to the activity.
fn credit_section(overview: &Remote<OverviewView>, lang: Lang) -> Node {
    section("credit-title", text::YOUR_CREDIT.get(lang))
        .child(remote(
            overview,
            shell::LOADING_CREDIT.get(lang),
            |overview| overview_content(lang, overview),
        ))
        .child(
            el("div")
                .class("actions")
                .child(link(
                    shell::ADD_CREDIT.get(lang),
                    Route::AddCredit,
                    "btn btn-gilt",
                ))
                .child(link(
                    text::CREDIT_AND_ACTIVITY.get(lang),
                    Route::Statements,
                    "btn btn-outline",
                )),
        )
        .into()
}

pub(super) fn overview_content(lang: Lang, overview: &OverviewView) -> Node {
    let balance = &overview.balance;
    let item = |label: &str, amount: String| {
        el("div")
            .class("ledger-item")
            .child(el("dt").text(label))
            .child(el("dd").text(amount))
    };
    let set_aside = balance.allocated_micro_dollars;
    let held = balance.reserved_micro_dollars;
    let mut content = el("div").child(
        el("dl")
            .class("ledger")
            .child(item(
                text::PURCHASED_CREDIT.get(lang),
                money::balance(balance.purchased_available_micro_dollars),
            ))
            .child(item(
                text::FREE_PLAY_CREDIT.get(lang),
                money::balance(balance.promotional_available_micro_dollars),
            ))
            .child(item(
                text::USED_THIS_MONTH.get(lang),
                money::charge(balance.consumed_this_month_micro_dollars),
            )),
    );
    if let Some(line) = trial_line(overview.trial, lang) {
        content = content.child(el("p").class("hint").text(line));
    }
    if set_aside > 0 || held > 0 {
        content = content.child(el("p").class("hint").text(text::set_aside_and_held(
            lang,
            &money::balance(set_aside),
            &money::balance(held),
        )));
    }
    content.into()
}

/// What to tell about the free play credit. An active trial is not repeated here: its remaining
/// amount is already on the "Free play credit" tile.
fn trial_line(trial: TrialView, lang: Lang) -> Option<String> {
    Some(match trial {
        TrialView::Active { .. } => return None,
        TrialView::AwaitingVerification {
            amount_micro_dollars,
        } => text::trial_arrives(lang, &money::balance(amount_micro_dollars)),
        TrialView::Spent {
            granted_micro_dollars,
        } => text::trial_spent(lang, &money::balance(granted_micro_dollars)),
        TrialView::Pending => text::TRIAL_PENDING.get(lang).to_owned(),
        TrialView::Delayed => text::TRIAL_DELAYED.get(lang).to_owned(),
        TrialView::NotEligible => text::TRIAL_NOT_ELIGIBLE.get(lang).to_owned(),
    })
}

fn invitation_section(screen: &DashboardScreen, offset_east_minutes: i32, lang: Lang) -> Node {
    remote(
        &screen.pending,
        text::CHECKING_INVITATION.get(lang),
        |pending| match &pending.preview {
            Some(preview) => invitation_panel(screen, preview, offset_east_minutes, lang),
            None => empty("invitation-slot"),
        },
    )
}

fn invitation_panel(
    screen: &DashboardScreen,
    preview: &InvitePreview,
    offset_east_minutes: i32,
    lang: Lang,
) -> Node {
    let details = preview.scheduled_at_ms.map(|at_ms| {
        text::planned_for(lang, &money::date_time_in(lang, at_ms, offset_east_minutes))
    });
    let is_sending = screen.join.is_sending();
    let join = match &screen.join_operation {
        Remote::Failed(error) => failed(*error),
        Remote::Loading => button(
            shell::JOIN_THIS_TABLE.get(lang),
            Some(Intent::AcceptPendingInvitation),
            ButtonKind::Primary,
            true,
        ),
        Remote::Ready(_) => button(
            if is_sending {
                text::JOINING_THIS_TABLE.get(lang)
            } else {
                shell::JOIN_THIS_TABLE.get(lang)
            },
            Some(Intent::AcceptPendingInvitation),
            ButtonKind::Primary,
            is_sending,
        ),
    };
    let mut panel = el("section")
        .class("panel panel-warn invitation")
        .attr("aria-labelledby", "invitation-title")
        .child(
            el("h2")
                .attr("id", "invitation-title")
                .text(text::INVITATION_TITLE.get(lang)),
        )
        .child(el("p").text(text::invitation_text(
            lang,
            &preview.campaign_name,
            &preview.host_name,
        )));
    if let Some(details) = details {
        panel = panel.child(el("p").class("row-meta").text(details));
    }
    panel
        .child(error_summary(screen.join.error()))
        .child(join)
        .into()
}

fn campaigns_section(
    campaigns: &Remote<DashboardView>,
    offset_east_minutes: i32,
    lang: Lang,
) -> Node {
    section("campaigns-title", text::CAMPAIGNS.get(lang))
        .child(remote(
            campaigns,
            text::LOADING_CAMPAIGNS.get(lang),
            |view| campaigns_content(view, offset_east_minutes, lang),
        ))
        .into()
}

fn campaigns_content(view: &DashboardView, offset_east_minutes: i32, lang: Lang) -> Node {
    let mut content = el("div");
    if view.campaigns.is_empty() {
        content = content.child(
            el("p")
                .class("empty")
                .text(text::NO_CAMPAIGNS_YET.get(lang)),
        );
    } else {
        content = content.child(
            el("ul").class("rows").children(
                view.campaigns
                    .iter()
                    .map(|card| campaign_row(card, offset_east_minutes, lang)),
            ),
        );
    }
    if !view.can_create {
        content = content.child(el("p").class("aside").text(text::CAN_CREATE_NOTE.get(lang)));
    }
    content.into()
}

fn campaign_row(card: &CampaignCard, offset_east_minutes: i32, lang: Lang) -> Node {
    let mut meta = vec![
        text::your_role(lang, crate::copy::campaign::role_name(lang, card.role)),
        text::host_is(lang, &card.host_name),
        format!("{}.", shell::players(lang, u32::from(card.party_size))),
    ];
    if let Some(at_ms) = card.last_played_at_ms {
        meta.push(text::last_played(
            lang,
            &money::date_time_in(lang, at_ms, offset_east_minutes),
        ));
    }
    if let Some(at_ms) = card.last_saved_at_ms {
        meta.push(text::last_saved(
            lang,
            &money::date_time_in(lang, at_ms, offset_east_minutes),
        ));
    }
    if card.last_played_at_ms.is_none() && card.last_saved_at_ms.is_none() {
        meta.push(text::NOT_PLAYED_YET.get(lang).to_owned());
    }
    let mut title = el("span").class("row-title").text(card.name.clone());
    if card.is_archived {
        title = title
            .text(" ")
            .child(el("span").class("pill").text(text::ARCHIVED.get(lang)));
    }
    // The top of the page already offers the host's open table; its row names what it opens
    // instead of offering a second way to resume. A table joined as a player opens its lobby.
    let details = || {
        row_link(
            text::CAMPAIGN_DETAILS.get(lang),
            text::campaign_details_for(lang, &card.name),
            Route::Campaign {
                campaign_id: card.campaign_id.clone(),
            },
            "btn btn-outline btn-small",
        )
    };
    let action = match &card.live_session_id {
        Some(session_id) if card.role != CampaignRole::Host || card.is_archived => row_link(
            text::OPEN_LOBBY.get(lang),
            text::open_lobby_of(lang, &card.name),
            Route::Lobby {
                session_id: session_id.clone(),
            },
            "btn btn-gilt btn-small",
        ),
        Some(_) | None => details(),
    };
    el("li")
        .child(
            el("div")
                .class("row-main")
                .child(title)
                .child(el("span").class("row-meta").text(meta.join(" "))),
        )
        .child(el("div").class("row-actions").child(action))
        .into()
}

/// A link whose accessible name says which row it belongs to.
fn row_link(label: &str, accessible_name: String, route: Route, class: &str) -> Node {
    el("a")
        .class(class)
        .attr("href", route.path())
        .attr("aria-label", accessible_name)
        .on_click(Intent::Go(route))
        .text(label)
        .into()
}

#[cfg(test)]
mod i18n_tests {
    use super::*;
    use crate::{
        state::Submit,
        wire_campaign::{CampaignCard, CampaignRole, DashboardView, PendingInvitation},
    };

    #[test]
    fn dashboard_renders_its_heading_and_parts_in_spanish() {
        let card = CampaignCard {
            campaign_id: "campaign-keep".to_owned(),
            name: "Keep".to_owned(),
            role: CampaignRole::Host,
            host_name: "Ana".to_owned(),
            party_size: 4,
            last_played_at_ms: None,
            last_saved_at_ms: None,
            live_session_id: Some("session-1".to_owned()),
            is_archived: false,
        };
        let screen = DashboardScreen {
            trial_polls: 0,
            overview: Remote::Loading,
            campaigns: Remote::Ready(DashboardView {
                adventures: Vec::new(),
                campaigns: vec![card],
                can_create: true,
            }),
            resume_lobby: Remote::Loading,
            pending: Remote::Ready(PendingInvitation { preview: None }),
            resend: Submit::Idle,
            is_resent: false,
            join_operation: Remote::Loading,
            join: Submit::Idle,
        };
        let text = dashboard(&screen, &Model::default(), Lang::Es).text_content();
        assert!(text.contains("Tus mesas"), "{text}");
        assert!(text.contains("Continúa tu campaña"), "{text}");
        assert!(text.contains("Cargando tu crédito"), "{text}");
        assert!(text.contains("Campañas"), "{text}");
        assert!(!text.contains("Your tables"), "{text}");
        assert!(!text.contains("Your credit"), "{text}");
    }
}

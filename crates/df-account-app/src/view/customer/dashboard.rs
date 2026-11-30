//! The customer dashboard: what to play next, the adventures, your campaigns and a credit summary.
//! Everything else (activity, assets, numbers, account) has its own page in the nav.

use super::{empty, plural, section};
use crate::view::{
    ButtonKind, button, button_named, error_summary, failed, link, page_wide, remote, status_line,
};
use crate::{
    copy, money,
    node::{Node, el},
    route::Route,
    state::{DashboardScreen, Intent, Model, Remote},
    wire::{OverviewView, TrialView},
    wire_campaign::{CampaignCard, CampaignRole, DashboardView, FundingNote, InvitePreview},
};

pub(in crate::view) fn dashboard(screen: &DashboardScreen, model: &Model) -> Node {
    let mut content = page_wide("Your tables", None);
    if let Some(account) = model.account().filter(|account| !account.is_verified) {
        content = content.child(verify_prompt(screen, &account.email));
    }
    content
        // An unconfirmed replacement has its own one-step recovery below (repeat it); the shared
        // "reload this page" advice would drop the pending replacement, so it is not shown.
        .child(error_summary(
            model
                .play_now
                .error()
                .filter(|_| !replacement_unconfirmed(model)),
        ))
        .child(play_panel(screen, model))
        .child(replace_offer(screen, model))
        .child(invitation_section(screen, model.offset_east_minutes))
        .child(adventures_section(screen, model))
        // Your campaigns and your credit side by side on a wide screen, one after the other on a phone.
        .child(
            el("div")
                .class("cols cols-main dashboard-columns")
                .child(campaigns_section(
                    &screen.campaigns,
                    model.offset_east_minutes,
                ))
                .child(credit_section(&screen.overview)),
        )
        .into()
}

/// The top of the page: the campaign to continue (its name first), or a new table, with the room
/// code beside. One primary action; the price and approval note sits next to the action it governs.
fn play_panel(screen: &DashboardScreen, model: &Model) -> Node {
    let resumable = resumable_campaign(&screen.campaigns)
        .and_then(|card| card.live_session_id.as_ref().map(|id| (card, id)));
    let is_blocked = model.play_now.is_sending()
        || model.play_operation.ready().is_none()
        || !model.account().is_some_and(|account| account.is_verified);
    // A table that is already running is continued, never started again: only Resume is offered.
    let is_running = matches!(&screen.resume_lobby, Remote::Ready(lobby) if lobby.has_started);
    let mut actions = el("div").class("actions play-actions");
    let mut heading = el("div").class("play-heading");
    match resumable {
        Some((card, session_id)) => {
            heading = heading
                .child(el("p").class("play-context").text(copy::CONTINUE_CAMPAIGN))
                .child(
                    el("h2")
                        .attr("id", "play-title")
                        .class("play-name")
                        .text(card.name.clone()),
                );
            actions = actions.child(row_link(
                "Resume",
                format!("Resume {}", card.name),
                Route::Play {
                    session_id: session_id.clone(),
                },
                "btn btn-gilt",
            ));
        }
        None => {
            heading = heading
                .child(
                    el("h2")
                        .attr("id", "play-title")
                        .class("play-name")
                        .text(copy::START_PLAYING),
                )
                .child(el("p").class("play-lede").text(copy::START_PLAYING_LEDE));
        }
    }
    // With a table already open the one other action is approving its loaded price: it names that
    // price, appears only while a valid quote is shown, and is never offered for a running table.
    if resumable.is_none() {
        actions = actions.child(button(
            "Play now",
            Some(Intent::PlayNow),
            ButtonKind::Primary,
            is_blocked,
        ));
    } else if !is_running
        && !is_price_approved(screen)
        && let Some((hourly_micro_dollars, _, _)) = play_now_price(screen)
    {
        actions = actions.child(button(
            &copy::approve_price(&money::charge(hourly_micro_dollars)),
            Some(Intent::PlayNow),
            ButtonKind::Secondary,
            is_blocked,
        ));
    }
    actions = actions.child(link(
        "Join with a room code",
        Route::Join { token: None },
        "btn btn-outline",
    ));
    el("section")
        .class("panel panel-lit play-panel")
        .attr("aria-labelledby", "play-title")
        .child(heading)
        .child(actions)
        .child(
            el("div")
                .class("play-note")
                .child(play_now_price_line(screen)),
        )
        .into()
}

/// The catalog adventures, each with its picture and a button that starts that adventure. Nothing
/// is drawn until the dashboard has loaded; a catalog the service did not send draws no section.
fn adventures_section(screen: &DashboardScreen, model: &Model) -> Node {
    let Some(view) = screen
        .campaigns
        .ready()
        .filter(|view| !view.adventures.is_empty())
    else {
        return Node::Text(String::new());
    };
    let is_blocked = model.play_now.is_sending()
        || model.play_operation.ready().is_none()
        || !model.account().is_some_and(|account| account.is_verified);
    section("adventures-title", "Adventures")
        // The disclosure once, above the cards: pressing Play never approves or spends credit
        // (only the table's own price approval does).
        .child(
            el("p")
                .class("section-lede adventure-disclosure")
                .text(copy::ADVENTURE_DISCLOSURE),
        )
        .child(
            el("ul")
                .class("adventure-cards")
                .children(view.adventures.iter().map(|adventure| {
                    let seats = if adventure.min_seats == adventure.max_seats {
                        plural(u32::from(adventure.max_seats), "player")
                    } else {
                        format!("{} to {} players", adventure.min_seats, adventure.max_seats)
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
                                .child(el("h3").text(adventure.name.clone()))
                                .child(
                                    el("p")
                                        .class("adventure-summary")
                                        .text(adventure.summary.clone()),
                                )
                                .child(el("p").class("adventure-seats").text(seats)),
                        )
                        .child(button_named(
                            "Play",
                            &format!("Play {}", adventure.name),
                            Some(Intent::PlayAdventure(adventure.adventure_id.clone())),
                            ButtonKind::Secondary,
                            is_blocked,
                        ))
                        .into()
                })),
        )
        .into()
}

/// Whether the last Play now was a replacement whose result is not known.
fn replacement_unconfirmed(model: &Model) -> bool {
    model.play_replace.is_some()
        && model.play_now.error().is_some_and(|error| {
            error.code == crate::wire::ErrorCode::UnknownOutcome && error.refusal.is_none()
        })
}

/// After a named Play button met an open table: the choice to close that table (when it has not
/// started) and start the named adventure. The resume link above stays the other choice.
fn replace_offer(screen: &DashboardScreen, model: &Model) -> Node {
    let conflict = model
        .play_now
        .error()
        .is_some_and(|error| error.refusal == Some(crate::wire::Refusal::TableAlreadyOpen));
    // Only a lobby that has not started, as re-read after the refusal, is offered for closing.
    let offered = matches!(&screen.resume_lobby, Remote::Ready(lobby) if !lobby.has_started);
    // After a replacement whose result is unknown the same confirmation is offered again, under
    // the same operation key, so the server finishes it instead of starting another.
    let unknown = replacement_unconfirmed(model);
    let Some(adventure_id) = model
        .play_adventure
        .clone()
        .filter(|_| unknown || (conflict && offered))
    else {
        return Node::Text(String::new());
    };
    let name = screen
        .campaigns
        .ready()
        .and_then(|view| {
            view.adventures
                .iter()
                .find(|adventure| adventure.adventure_id == adventure_id)
                .map(|adventure| adventure.name.clone())
        })
        .unwrap_or_else(|| "this adventure".to_owned());
    let repeat_note = if unknown {
        el("p")
            .class("play-now-repeat")
            .text(concat!(
                "We could not confirm whether the open table was closed. Repeat the same step ",
                "to finish it; nothing happens twice."
            ))
            .into()
    } else {
        Node::Text(String::new())
    };
    el("div")
        .child(repeat_note)
        .child(button(
            &format!(
                "{} {name}",
                if unknown {
                    "Repeat: close the open table and start"
                } else {
                    "Close the open table and start"
                }
            ),
            Some(Intent::ReplaceTableWith(adventure_id)),
            ButtonKind::Destructive,
            model.play_now.is_sending(),
        ))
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
            if matches!(lobby.funding_note, FundingNote::HostCredit(quote) if quote.consented_at_ms.is_some())
    )
}

fn play_now_price_line(screen: &DashboardScreen) -> Node {
    let Some((hourly_micro_dollars, limit_micro_dollars, is_session_limit)) =
        play_now_price(screen)
    else {
        if resumable_campaign(&screen.campaigns).is_none() {
            return el("p")
                .class("play-now-price")
                .text(copy::PLAY_NOW_EXPLAINED)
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
            .text("Checking the table price.")
            .into();
    };
    let running = matches!(&screen.resume_lobby, Remote::Ready(lobby) if lobby.has_started);
    let limit = if is_session_limit {
        format!(
            "Spending limit: {} for this session.",
            money::charge(limit_micro_dollars)
        )
    } else {
        format!(
            "Spending limit: {} per active hour.",
            money::charge(limit_micro_dollars)
        )
    };
    let approval = if running {
        concat!(
            "Charged only while the game runs. ",
            "This table is already running at this price and limit."
        )
    } else if is_price_approved(screen) {
        concat!(
            "Charged only while the game runs. ",
            "You have approved this price and spending limit."
        )
    } else {
        concat!(
            "Charged only while the game runs. ",
            "Approving uses your credit at this price and spending limit."
        )
    };
    let hourly = money::charge(hourly_micro_dollars);
    el("p")
        .class("play-now-price")
        .text(format!(
            "Table price: up to {hourly} per active hour. {limit} {approval}"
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

fn verify_prompt(screen: &DashboardScreen, email: &str) -> Node {
    let mut prompt = el("section")
        .class("panel panel-warn verify-prompt")
        .attr("aria-labelledby", "verify-title")
        .child(el("h2").attr("id", "verify-title").text("Verify your email"))
        .child(el("p").text("Verify your email to get $10 of free play."))
        .child(el("p").text(format!(
            "We sent a link to {email}. Open it to finish. If nothing arrived, check your spam folder or ask for a new link."
        )))
        .child(error_summary(screen.resend.error()));
    prompt = if screen.is_resent {
        prompt.child(status_line(
            "A new link is on its way. Older links no longer work.",
        ))
    } else {
        let is_sending = screen.resend.is_sending();
        prompt.child(button(
            if is_sending {
                "Sending a new link"
            } else {
                "Send a new link"
            },
            Some(Intent::ResendVerification),
            ButtonKind::Secondary,
            is_sending,
        ))
    };
    prompt.into()
}

/// A compact credit summary: what can be spent, one action to add more, one link to the activity.
fn credit_section(overview: &Remote<OverviewView>) -> Node {
    section("credit-title", "Your credit")
        .child(remote(overview, "Loading your credit", overview_content))
        .child(
            el("div")
                .class("actions")
                .child(link("Add credit", Route::AddCredit, "btn btn-gilt"))
                .child(link(
                    "Credit and activity",
                    Route::Statements,
                    "btn btn-outline",
                )),
        )
        .into()
}

/// The credit that can be spent now, as the server counts it (shared with the Credit page).
pub(super) fn overview_content(overview: &OverviewView) -> Node {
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
                "Purchased credit",
                money::balance(balance.purchased_available_micro_dollars),
            ))
            .child(item(
                "Free play credit",
                money::balance(balance.promotional_available_micro_dollars),
            ))
            .child(item(
                "Used this month",
                money::charge(balance.consumed_this_month_micro_dollars),
            )),
    );
    if let Some(line) = trial_line(overview.trial) {
        content = content.child(el("p").class("hint").text(line));
    }
    if set_aside > 0 || held > 0 {
        content = content.child(el("p").class("hint").text(format!(
            "Set aside for tables: {}. Held for pending work: {}.",
            money::balance(set_aside),
            money::balance(held)
        )));
    }
    content.into()
}

/// What to tell about the free play credit. An active trial is not repeated here: its remaining
/// amount is already on the "Free play credit" tile.
fn trial_line(trial: TrialView) -> Option<String> {
    Some(match trial {
        TrialView::Active { .. } => return None,
        TrialView::AwaitingVerification {
            amount_micro_dollars,
        } => format!(
            "Your {} of free play credit arrives when you verify your email.",
            money::balance(amount_micro_dollars)
        ),
        TrialView::Spent {
            granted_micro_dollars,
        } => format!(
            "You have used all {} of your free play credit.",
            money::balance(granted_micro_dollars)
        ),
        TrialView::Pending => "Your free play credit is being added.".to_owned(),
        TrialView::Delayed => "Your free play credit could not be added yet. \
                 If it does not appear soon, contact support."
            .to_owned(),
        TrialView::NotEligible => {
            "An email address this account has used already received free play credit, \
                 so none is added."
                .to_owned()
        }
    })
}

fn invitation_section(screen: &DashboardScreen, offset_east_minutes: i32) -> Node {
    remote(
        &screen.pending,
        "Checking for an invitation",
        |pending| match &pending.preview {
            Some(preview) => invitation_panel(screen, preview, offset_east_minutes),
            None => empty("invitation-slot"),
        },
    )
}

fn invitation_panel(
    screen: &DashboardScreen,
    preview: &InvitePreview,
    offset_east_minutes: i32,
) -> Node {
    let details = preview.scheduled_at_ms.map(|at_ms| {
        format!(
            "Planned for {}.",
            money::date_time(at_ms, offset_east_minutes)
        )
    });
    let is_sending = screen.join.is_sending();
    let join = match &screen.join_operation {
        Remote::Failed(error) => failed(*error),
        Remote::Loading => button(
            "Join this table",
            Some(Intent::AcceptPendingInvitation),
            ButtonKind::Primary,
            true,
        ),
        Remote::Ready(_) => button(
            if is_sending {
                "Joining the table"
            } else {
                "Join this table"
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
                .text("You have an invitation"),
        )
        .child(el("p").text(format!(
            "You were invited to {} by {}. Join?",
            preview.campaign_name, preview.host_name
        )));
    if let Some(details) = details {
        panel = panel.child(el("p").class("row-meta").text(details));
    }
    panel
        .child(error_summary(screen.join.error()))
        .child(join)
        .into()
}

fn campaigns_section(campaigns: &Remote<DashboardView>, offset_east_minutes: i32) -> Node {
    section("campaigns-title", "Campaigns")
        .child(remote(campaigns, "Loading your campaigns", |view| {
            campaigns_content(view, offset_east_minutes)
        }))
        .into()
}

fn campaigns_content(view: &DashboardView, offset_east_minutes: i32) -> Node {
    let mut content = el("div");
    if view.campaigns.is_empty() {
        content = content.child(el("p").class("empty").text(copy::NO_CAMPAIGNS_YET));
    } else {
        content = content.child(
            el("ul").class("rows").children(
                view.campaigns
                    .iter()
                    .map(|card| campaign_row(card, offset_east_minutes)),
            ),
        );
    }
    if !view.can_create {
        content = content.child(el("p").class("aside").text(
            "Creating a campaign needs a verified email address. You can still join a table with an invitation or a room code.",
        ));
    }
    content.into()
}

fn campaign_row(card: &CampaignCard, offset_east_minutes: i32) -> Node {
    let mut meta = vec![
        format!("Your role: {}.", copy::role_name(card.role)),
        format!("Host: {}.", card.host_name),
        format!("{}.", plural(u32::from(card.party_size), "player")),
    ];
    if let Some(at_ms) = card.last_played_at_ms {
        meta.push(format!(
            "Last played {}.",
            money::date_time(at_ms, offset_east_minutes)
        ));
    }
    if let Some(at_ms) = card.last_saved_at_ms {
        meta.push(format!(
            "Last saved {}.",
            money::date_time(at_ms, offset_east_minutes)
        ));
    }
    if card.last_played_at_ms.is_none() && card.last_saved_at_ms.is_none() {
        meta.push("Not played yet.".to_owned());
    }
    let mut title = el("span").class("row-title").text(card.name.clone());
    if card.is_archived {
        title = title
            .text(" ")
            .child(el("span").class("pill").text("Archived"));
    }
    // The top of the page already offers the host's open table; its row names what it opens
    // instead of offering a second way to resume. A table joined as a player opens its lobby.
    let details = || {
        row_link(
            "Campaign details",
            format!("Campaign details for {}", card.name),
            Route::Campaign {
                campaign_id: card.campaign_id.clone(),
            },
            "btn btn-outline btn-small",
        )
    };
    let action = match &card.live_session_id {
        Some(session_id) if card.role != CampaignRole::Host || card.is_archived => row_link(
            "Open lobby",
            format!("Open the lobby of {}", card.name),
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

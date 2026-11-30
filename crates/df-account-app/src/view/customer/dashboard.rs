//! The customer dashboard.

use super::{empty, plural, section};
use crate::view::{
    ButtonKind, button, error_summary, failed, link, page_wide, remote, status_line,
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
    if let Some(card) = resumable_campaign(&screen.campaigns) {
        content = content.child(resume_action(card));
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
        .child(button(
            "Play now",
            Some(Intent::PlayNow),
            if resumable_campaign(&screen.campaigns).is_some() {
                ButtonKind::Secondary
            } else {
                ButtonKind::Primary
            },
            model.play_now.is_sending()
                || model.play_operation.ready().is_none()
                || !model.account().is_some_and(|account| account.is_verified),
        ))
        .child(play_now_price_line(screen))
        .child(replace_offer(screen, model))
        .child(adventures_section(screen, model))
        .child(stats_section(screen))
        .child(credit_section(&screen.overview))
        .child(funds_section(screen))
        .child(assets_section(screen))
        .child(account_section_link())
        .child(invitation_section(screen, model.offset_east_minutes))
        .child(campaigns_section(
            &screen.campaigns,
            model.offset_east_minutes,
        ))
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
                        .child(el("h3").text(adventure.name.clone()))
                        .child(el("p").text(adventure.summary.clone()))
                        .child(el("p").class("hint").text(seats))
                        // The disclosure at the control that opens the table: this press never
                        // approves or spends credit (only Play now's own price line does).
                        .child(el("p").class("hint adventure-disclosure").text(
                            "Opens this table. No credit is used until you approve its price.",
                        ))
                        .child(button(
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

fn stats_section(screen: &DashboardScreen) -> Node {
    section("stats-title", "Your play in numbers")
        .child(remote(&screen.stats, "Loading your numbers", |stats| {
            let hours = |seconds: u64| format!("{:.1}", seconds as f64 / 3600.0);
            let item = |label: &str, value: String| {
                el("div")
                    .class("ledger-item")
                    .child(el("dt").text(label))
                    .child(el("dd").text(value))
            };
            el("dl")
                .class("ledger")
                .child(item("Hours played", hours(stats.played_seconds_total)))
                .child(item(
                    "Hours played this month",
                    hours(stats.played_seconds_this_month),
                ))
                .child(item("Play sessions", stats.play_sessions.to_string()))
                .child(item(
                    "Campaigns, active",
                    stats.campaigns_active.to_string(),
                ))
                .child(item(
                    "Campaigns, archived",
                    stats.campaigns_archived.to_string(),
                ))
                .child(item("Characters", stats.characters.to_string()))
                .child(item("Players hosted", stats.players_hosted.to_string()))
                .child(item("Assets generated", stats.assets_generated.to_string()))
                .child(item(
                    "Spent in total",
                    money::charge(stats.spent_lifetime_micro_dollars),
                ))
                .child(item(
                    "Average spend per table-hour",
                    money::charge(stats.average_spend_per_table_hour_micro_dollars),
                ))
                .into()
        }))
        .into()
}

fn resumable_campaign(campaigns: &Remote<DashboardView>) -> Option<&CampaignCard> {
    campaigns.ready()?.campaigns.iter().find(|campaign| {
        campaign.role == CampaignRole::Host
            && !campaign.is_archived
            && campaign.live_session_id.is_some()
    })
}

fn resume_action(card: &CampaignCard) -> Node {
    let Some(session_id) = &card.live_session_id else {
        return el("span").into();
    };
    el("p")
        .class("dashboard-resume")
        .child(row_link(
            &format!("Resume {}", card.name),
            format!("Resume {}", card.name),
            Route::Lobby {
                session_id: session_id.clone(),
            },
            "btn btn-gilt",
        ))
        .into()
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

fn play_now_price_line(screen: &DashboardScreen) -> Node {
    let Some((hourly_micro_dollars, limit_micro_dollars, is_session_limit)) =
        play_now_price(screen)
    else {
        if resumable_campaign(&screen.campaigns).is_none() {
            return el("p")
                .class("play-now-price")
                .text(concat!(
                    "Play now opens a table. Its price, spending limit and pace are on the ",
                    "table's Funds page, and credit is used only after you approve them there."
                ))
                .into();
        }
        if let Some(error) = play_now_price_error(screen) {
            return failed(error);
        }
        // A table that answered with no quote has none to show; only an answer still on its way
        // is "checking".
        let answered = matches!(&screen.resume_lobby, Remote::Ready(_));
        return el("p")
            .class("hint")
            .text(if answered {
                "This table has no price on record yet; it is shown on the table's Funds page."
            } else {
                "Checking the table price."
            })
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
    } else {
        concat!(
            "Charged only while the game runs. ",
            "Pressing Play now approves using your credit at this price and spending limit."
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

fn funds_section(screen: &DashboardScreen) -> Node {
    let mut body = section("funds-title", "Funds")
        .child(el("p").text(
            "Your available credit is above. Add more before a session so the table never stops for funding.",
        ))
        .child(
            el("p")
                .class("actions")
                .child(link("Top up", Route::AddCredit, "btn btn-gilt"))
                .child(link("Full history", Route::Statements, "btn btn-outline")),
        );
    body = match &screen.topups {
        Remote::Ready(lines) if !lines.is_empty() => {
            body.child(el("ul").class("rows").children(lines.iter().map(|line| {
                el("li")
                    .child(el("span").class("row-title").text(format!(
                        "{} {}",
                        copy::category_name(line.category),
                        money::balance(line.amount_micro_dollars)
                    )))
                    .into()
            })))
        }
        _ => body,
    };
    body.into()
}

fn assets_section(screen: &DashboardScreen) -> Node {
    section("dash-assets-title", "Latest assets")
        .child(remote(
            &screen.latest_assets,
            "Loading your assets",
            |view| {
                if view.assets.is_empty() {
                    el("p")
                        .class("empty")
                        .text("Nothing generated yet.")
                        .child(link(" See all assets.", Route::Assets, ""))
                        .into()
                } else {
                    super::assets_strip(&view.assets)
                }
            },
        ))
        .into()
}

fn account_section_link() -> Node {
    section("your-account-title", "Your account")
        .child(el("p").text(
            "Your email, sign-in methods, email choices, data download and closing your account.",
        ))
        .child(
            el("p")
                .class("actions")
                .child(link("Your account", Route::Settings, "btn btn-outline"))
                .child(link("Security", Route::Security, "btn btn-outline")),
        )
        .into()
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

fn credit_section(overview: &Remote<OverviewView>) -> Node {
    section("credit-title", "Your credit")
        .child(remote(overview, "Loading your credit", overview_content))
        .child(
            el("p")
                .class("actions")
                .child(link("Add credit", Route::AddCredit, "btn btn-gilt"))
                .child(link("Statements", Route::Statements, "btn btn-outline")),
        )
        .into()
}

fn overview_content(overview: &OverviewView) -> Node {
    let balance = &overview.balance;
    let item = |label: &str, amount: String, is_quiet: bool| {
        el("div")
            .class("ledger-item")
            .child(el("dt").text(label))
            .child(if is_quiet {
                el("dd").class("is-quiet").text(amount)
            } else {
                el("dd").text(amount)
            })
    };
    el("div")
        .child(el("p").class("trial-line").text(trial_line(overview.trial)))
        .child(
            el("dl")
                .class("ledger")
                .child(item(
                    "Available purchased credit",
                    money::balance(balance.purchased_available_micro_dollars),
                    false,
                ))
                .child(item(
                    "Free play credit",
                    money::balance(balance.promotional_available_micro_dollars),
                    false,
                ))
                .child(item(
                    "Set aside for tables",
                    money::balance(balance.allocated_micro_dollars),
                    true,
                ))
                .child(item(
                    "Held for pending work",
                    money::balance(balance.reserved_micro_dollars),
                    true,
                ))
                .child(item(
                    "Used this month",
                    money::charge(balance.consumed_this_month_micro_dollars),
                    true,
                )),
        )
        .into()
}

fn trial_line(trial: TrialView) -> String {
    match trial {
        TrialView::AwaitingVerification {
            amount_micro_dollars,
        } => format!(
            "Your {} of free play credit arrives when you verify your email.",
            money::balance(amount_micro_dollars)
        ),
        TrialView::Active {
            granted_micro_dollars,
            remaining_micro_dollars,
        } => format!(
            "Free play credit: {} left of {}.",
            money::balance(remaining_micro_dollars),
            money::balance(granted_micro_dollars)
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
    }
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
        content = content.child(
            el("div")
                .class("empty")
                .child(el("p").text("Your first adventure starts with a table."))
                .child(el("p").text("Invited already? ").child(link(
                    "Enter a room code.",
                    Route::Join { token: None },
                    "",
                ))),
        );
    } else {
        content = content.child(
            el("ul").class("rows").children(
                view.campaigns
                    .iter()
                    .map(|card| campaign_row(card, offset_east_minutes)),
            ),
        );
    }
    let mut actions = el("p").class("actions");
    if !view.campaigns.is_empty() {
        actions = actions.child(link(
            "Join with a room code",
            Route::Join { token: None },
            "btn btn-outline",
        ));
    }
    if !actions.children.is_empty() {
        content = content.child(actions);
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
    let action = match &card.live_session_id {
        Some(session_id) => row_link(
            "Resume lobby",
            format!("Resume lobby for {}", card.name),
            Route::Lobby {
                session_id: session_id.clone(),
            },
            "btn btn-gilt btn-small",
        ),
        None => row_link(
            "Open",
            format!("Open {}", card.name),
            Route::Campaign {
                campaign_id: card.campaign_id.clone(),
            },
            "btn btn-outline btn-small",
        ),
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

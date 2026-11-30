//! The customer credit activity screen: filters, totals, months and every charge and credit.

use super::{inline_problem, overview_content};
use crate::view::{
    ButtonKind, InputKind, TextField, button, credit_tabs, link, remote, tabbed_page, text_field,
    toggle_button,
};
use crate::{
    copy, money,
    node::{Node, el, text},
    route::Route,
    state::{Field, Intent, StatementsScreen, Submit},
    wire::{Direction, LineStatus, StatementFilter, StatementLine},
};

pub(in crate::view) fn statements(screen: &StatementsScreen, offset_east_minutes: i32) -> Node {
    tabbed_page(credit_tabs(&Route::Statements), "Credit", None)
        // What can be spent now comes first, apart from the activity and whatever period it shows.
        .child(
            el("section")
                .class("balance")
                .attr("aria-labelledby", "balance-title")
                .child(
                    el("h2")
                        .attr("id", "balance-title")
                        .text("Available to spend"),
                )
                .child(remote(
                    &screen.overview,
                    "Loading your credit",
                    overview_content,
                ))
                .child(el("div").class("actions").child(link(
                    "Add credit",
                    Route::AddCredit,
                    "btn btn-gilt",
                ))),
        )
        .child(
            el("section")
                .class("section activity")
                .attr("aria-labelledby", "activity-title")
                .child(el("h2").attr("id", "activity-title").text("Activity"))
                .child(el("p").class("section-lede").text(copy::CREDIT_LEDE))
                .child(filters(screen))
                .child(remote(&screen.lines, "Loading your activity", |lines| {
                    statement_content(screen, lines, offset_east_minutes)
                })),
        )
        .into()
}

/// What kind of lines, and from which date to which. Nothing is asked for until a button is
/// pressed, and a date that is not on the calendar is refused here instead of being ignored.
fn filters(screen: &StatementsScreen) -> Node {
    let chip = |label: &str, filter: StatementFilter| {
        toggle_button(
            label,
            Intent::SetStatementFilter(filter),
            screen.filter == filter,
        )
    };
    let date_field = |field: Field, label: &str, value: &str| {
        text_field(
            TextField {
                field,
                label,
                value,
                kind: InputKind::Date,
                autocomplete: "off",
                hint: None,
            },
            None,
        )
    };
    let mut dates = el("div")
        .class("filter-dates")
        .child(date_field(Field::StatementFrom, "From", &screen.from_text))
        .child(date_field(Field::StatementTo, "To", &screen.to_text))
        .child(button(
            "Apply",
            Some(Intent::SetStatementFilter(screen.filter)),
            ButtonKind::Secondary,
            false,
        ));
    if screen.is_filtered() {
        dates = dates.child(button(
            "Clear filters",
            Some(Intent::ClearStatementFilters),
            ButtonKind::Quiet,
            false,
        ));
    }
    let mut bar = el("div")
        .class("filter-bar")
        .child(
            el("div")
                .class("chips")
                .attr("role", "group")
                .attr("aria-label", "Show statement lines")
                .child(chip("All", StatementFilter::All))
                .child(chip("Top-ups", StatementFilter::TopUps))
                .child(chip("Spending", StatementFilter::Spend)),
        )
        .child(dates);
    if let Some(error) = screen.range_error {
        bar = bar.child(
            el("p")
                .class("field-error")
                .attr("role", "alert")
                .text(copy::range_error(error)),
        );
    }
    bar.into()
}

fn summaries(screen: &StatementsScreen) -> Node {
    let is_dated = screen.applied_from_day.is_some() || screen.applied_to_day.is_some();
    let mut content = el("div").class("summaries");
    // The server computed these over exactly the instants of the chosen local days, so they are
    // the period's own totals, and the period is named.
    if is_dated {
        content = content.child(el("h2").class("period").text(money::period(
            screen.applied_from_day,
            screen.applied_to_day,
        )));
    }
    if let Some(totals) = screen.totals {
        content = content.child(
            el("dl")
                .class("ledger")
                .child(summary_item(
                    "Topped up",
                    money::balance(totals.topped_up_micro_dollars),
                ))
                .child(summary_item(
                    "Free play credit granted",
                    money::balance(totals.promotional_granted_micro_dollars),
                ))
                .child(summary_item(
                    "Spent",
                    money::charge(totals.spent_micro_dollars),
                ))
                .child(summary_item(
                    "Refunded",
                    money::balance(totals.refunded_micro_dollars),
                )),
        );
    }
    // Months are UTC calendar months, which do not line up with chosen local days.
    if !screen.monthly.is_empty() && !is_dated {
        let header =
            |label: &str, class: &str| el("th").attr("scope", "col").class(class).text(label);
        let cell =
            |label: &str, text: String| el("td").class("num").attr("data-label", label).text(text);
        content = content.child(
            el("div").class("data-wrap").child(
                el("table")
                    .class("data data-stack")
                    .child(el("caption").text("By month"))
                    .child(
                        el("thead").child(
                            el("tr")
                                .child(header("Month", ""))
                                .child(header("Topped up", "num"))
                                .child(header("Free play", "num"))
                                .child(header("Spent", "num"))
                                .child(header("Refunded", "num")),
                        ),
                    )
                    .child(el("tbody").children(screen.monthly.iter().map(|month| {
                        el("tr")
                            .child(
                                el("td")
                                    .attr("data-label", "Month")
                                    .text(money::month_name(&month.month)),
                            )
                            .child(cell(
                                "Topped up",
                                money::balance(month.topped_up_micro_dollars),
                            ))
                            .child(cell(
                                "Free play",
                                money::balance(month.promotional_granted_micro_dollars),
                            ))
                            .child(cell("Spent", money::charge(month.spent_micro_dollars)))
                            .child(cell(
                                "Refunded",
                                money::balance(month.refunded_micro_dollars),
                            ))
                            .into()
                    }))),
            ),
        );
    }
    if !screen.per_campaign.is_empty() {
        content = content.child(
            el("div")
                .class("by-campaign")
                .child(el("h3").text("Spent by campaign"))
                .child(
                    el("ul")
                        .class("rows")
                        .children(screen.per_campaign.iter().map(|row| {
                            el("li")
                                .child(
                                    el("span")
                                        .class("row-title")
                                        .text(row.campaign_name.clone()),
                                )
                                .child(
                                    el("span")
                                        .class("row-amount")
                                        .text(money::charge(row.spent_micro_dollars)),
                                )
                                .into()
                        })),
                ),
        );
    }
    content.into()
}

fn summary_item(label: &str, value: String) -> Node {
    el("div")
        .class("ledger-item")
        .child(el("dt").text(label))
        .child(el("dd").text(value))
        .into()
}

fn statement_content(
    screen: &StatementsScreen,
    lines: &[StatementLine],
    offset_east_minutes: i32,
) -> Node {
    if lines.is_empty() {
        // A valid period with nothing in it still shows its name and its (zero) totals: the
        // reconciliation answer is "nothing happened on these days".
        if (screen.applied_from_day.is_some() || screen.applied_to_day.is_some())
            && screen.totals.is_some()
        {
            return el("div")
                .child(summaries(screen))
                .child(empty_statement(screen))
                .into();
        }
        return empty_statement(screen);
    }
    let mut content = el("div").child(summaries(screen));
    if lines
        .iter()
        .any(|line| line.status == LineStatus::Provisional)
    {
        content = content.child(el("p").class("fine").text(
            "Lines marked Provisional can only go down: the final amount is never higher than shown.",
        ));
    }
    let header = |label: &str, class: &str| el("th").attr("scope", "col").class(class).text(label);
    let table = el("table")
        .class("data data-stack")
        .child(el("caption").text("Charges and credits"))
        .child(
            el("thead").child(
                el("tr")
                    .child(header("When", ""))
                    .child(header("What", ""))
                    .child(header("Amount", "num")),
            ),
        )
        .child(
            el("tbody").children(
                lines
                    .iter()
                    .map(|line| statement_row(line, offset_east_minutes)),
            ),
        );
    content = content.child(el("div").class("data-wrap").child(table));
    if let Submit::Refused(error) = screen.more {
        content = content.child(inline_problem(error));
    }
    let mut actions = el("div").class("actions");
    if screen.next_cursor.is_some() {
        let is_sending = screen.more.is_sending();
        actions = actions.child(button(
            if is_sending {
                "Loading older lines"
            } else if matches!(screen.more, Submit::Refused(_)) {
                "Try again"
            } else {
                "Show older"
            },
            Some(Intent::LoadOlderStatements),
            ButtonKind::Secondary,
            is_sending,
        ));
    }
    actions = actions.child(button(
        "Download these rows (CSV)",
        Some(Intent::DownloadStatementsCsv),
        ButtonKind::Quiet,
        false,
    ));
    content
        .child(actions)
        .child(el("p").class("fine").text(copy::CSV_LOADED_ROWS_ONLY))
        .into()
}

/// First use and a filter that matches nothing are different: the second offers a way back.
fn empty_statement(screen: &StatementsScreen) -> Node {
    if screen.is_filtered() {
        let mut empty = el("div")
            .class("empty")
            .child(el("p").text(copy::NO_STATEMENT_MATCHES));
        // Rows may still be on older pages the page stopped asking for by itself.
        if screen.next_cursor.is_some() {
            empty = empty.child(button(
                "Show older",
                Some(Intent::LoadOlderStatements),
                ButtonKind::Secondary,
                screen.more.is_sending(),
            ));
        }
        return empty
            .child(button(
                "Clear filters",
                Some(Intent::ClearStatementFilters),
                ButtonKind::Secondary,
                false,
            ))
            .into();
    }
    el("p")
        .class("empty")
        .text("No charges yet. Your first session will appear here.")
        .into()
}

fn statement_row(line: &StatementLine, offset_east_minutes: i32) -> Node {
    let mut what = el("td")
        .attr("data-label", "What")
        .child(el("span").text(copy::category_name(line.category)));
    if let Some(campaign) = &line.campaign_name {
        what = what.child(
            el("span")
                .class("line-sub")
                .text(format!("Campaign: {campaign}")),
        );
    }
    if let Some(quantity) = copy::quantity(line.quantity) {
        what = what.child(el("span").class("line-sub").text(quantity));
    }
    // A settled line is the normal case and needs no badge; only the exceptions are marked.
    let status_class = match line.status {
        LineStatus::Settled => None,
        LineStatus::Provisional => Some("pill pill-warn"),
        LineStatus::Pending => Some("pill pill-wait"),
        LineStatus::Refunded => Some("pill"),
    };
    if let Some(class) = status_class {
        what = what.child(
            el("span")
                .class("line-sub")
                .child(el("span").class(class).text(copy::line_status(line.status))),
        );
    }
    // The sign says which way the money went; a charge rounds up and a credit rounds down
    // (plan 6.4).
    let amount: Node = match line.direction {
        Direction::Charge => text(format!("-{}", money::charge(line.amount_micro_dollars))),
        Direction::Credit => el("span")
            .class("amount-in")
            .text(format!("+{}", money::balance(line.amount_micro_dollars)))
            .into(),
    };
    el("tr")
        .child(
            el("td")
                .attr("data-label", "When")
                .text(money::date_time(line.at_ms, offset_east_minutes)),
        )
        .child(what)
        .child(
            el("td")
                .class("num")
                .attr("data-label", "Amount")
                .child(amount),
        )
        .into()
}

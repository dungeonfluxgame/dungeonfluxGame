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

pub(in crate::view) fn statements(
    screen: &StatementsScreen,
    offset_east_minutes: i32,
    lang: crate::copy::Lang,
) -> Node {
    tabbed_page(
        credit_tabs(&Route::Statements, lang),
        copy::shell::CREDIT.get(lang),
        None,
    )
    // What can be spent now comes first, apart from the activity and whatever period it shows.
    .child(
        el("section")
            .class("balance")
            .attr("aria-labelledby", "balance-title")
            .child(
                el("h2")
                    .attr("id", "balance-title")
                    .text(copy::history::AVAILABLE_TO_SPEND.get(lang)),
            )
            .child(remote(
                &screen.overview,
                copy::shell::LOADING_CREDIT.get(lang),
                |overview| overview_content(lang, overview),
            ))
            .child(el("div").class("actions").child(link(
                copy::shell::ADD_CREDIT.get(lang),
                Route::AddCredit,
                "btn btn-gilt",
            ))),
    )
    .child(
        el("section")
            .class("section activity")
            .attr("aria-labelledby", "activity-title")
            .child(
                el("h2")
                    .attr("id", "activity-title")
                    .text(copy::shell::ACTIVITY.get(lang)),
            )
            .child(
                el("p")
                    .class("section-lede")
                    .text(copy::history::CREDIT_LEDE.get(lang)),
            )
            .child(filters(screen, lang))
            .child(remote(
                &screen.lines,
                copy::history::LOADING_ACTIVITY.get(lang),
                |lines| statement_content(screen, lines, offset_east_minutes, lang),
            )),
    )
    .into()
}

/// What kind of lines, and from which date to which. Nothing is asked for until a button is
/// pressed, and a date that is not on the calendar is refused here instead of being ignored.
fn filters(screen: &StatementsScreen, lang: copy::Lang) -> Node {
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
        .child(date_field(
            Field::StatementFrom,
            copy::history::FROM.get(lang),
            &screen.from_text,
        ))
        .child(date_field(
            Field::StatementTo,
            copy::history::TO.get(lang),
            &screen.to_text,
        ))
        .child(button(
            copy::history::APPLY.get(lang),
            Some(Intent::SetStatementFilter(screen.filter)),
            ButtonKind::Secondary,
            false,
        ));
    if screen.is_filtered() {
        dates = dates.child(button(
            copy::history::CLEAR_FILTERS.get(lang),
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
                .attr("aria-label", copy::history::SHOW_STATEMENT_LINES.get(lang))
                .child(chip(copy::history::ALL.get(lang), StatementFilter::All))
                .child(chip(
                    copy::history::TOP_UPS.get(lang),
                    StatementFilter::TopUps,
                ))
                .child(chip(
                    copy::history::SPENDING.get(lang),
                    StatementFilter::Spend,
                )),
        )
        .child(dates);
    if let Some(error) = screen.range_error {
        bar = bar.child(
            el("p")
                .class("field-error")
                .attr("role", "alert")
                .text(copy::history::range_error(lang, error)),
        );
    }
    bar.into()
}

fn summaries(screen: &StatementsScreen, lang: copy::Lang) -> Node {
    let is_dated = screen.applied_from_day.is_some() || screen.applied_to_day.is_some();
    let mut content = el("div").class("summaries");
    // The server computed these over exactly the instants of the chosen local days, so they are
    // the period's own totals, and the period is named.
    if is_dated {
        content = content.child(el("h2").class("period").text(money::period_in(
            lang,
            screen.applied_from_day,
            screen.applied_to_day,
        )));
    }
    if let Some(totals) = screen.totals {
        content = content.child(
            el("dl")
                .class("ledger")
                .child(summary_item(
                    copy::history::TOPPED_UP.get(lang),
                    money::balance(totals.topped_up_micro_dollars),
                ))
                .child(summary_item(
                    copy::history::FREE_PLAY_CREDIT_GRANTED.get(lang),
                    money::balance(totals.promotional_granted_micro_dollars),
                ))
                .child(summary_item(
                    copy::history::SPENT.get(lang),
                    money::charge(totals.spent_micro_dollars),
                ))
                .child(summary_item(
                    copy::history::REFUNDED.get(lang),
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
                    .child(el("caption").text(copy::history::BY_MONTH.get(lang)))
                    .child(
                        el("thead").child(
                            el("tr")
                                .child(header(copy::history::MONTH.get(lang), ""))
                                .child(header(copy::history::TOPPED_UP.get(lang), "num"))
                                .child(header(copy::history::FREE_PLAY.get(lang), "num"))
                                .child(header(copy::history::SPENT.get(lang), "num"))
                                .child(header(copy::history::REFUNDED.get(lang), "num")),
                        ),
                    )
                    .child(el("tbody").children(screen.monthly.iter().map(|month| {
                        el("tr")
                            .child(
                                el("td")
                                    .attr("data-label", copy::history::MONTH.get(lang))
                                    .text(money::month_name_in(lang, &month.month)),
                            )
                            .child(cell(
                                copy::history::TOPPED_UP.get(lang),
                                money::balance(month.topped_up_micro_dollars),
                            ))
                            .child(cell(
                                copy::history::FREE_PLAY.get(lang),
                                money::balance(month.promotional_granted_micro_dollars),
                            ))
                            .child(cell(
                                copy::history::SPENT.get(lang),
                                money::charge(month.spent_micro_dollars),
                            ))
                            .child(cell(
                                copy::history::REFUNDED.get(lang),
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
                .child(el("h3").text(copy::history::SPENT_BY_CAMPAIGN.get(lang)))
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
    lang: copy::Lang,
) -> Node {
    if lines.is_empty() {
        // A valid period with nothing in it still shows its name and its (zero) totals: the
        // reconciliation answer is "nothing happened on these days".
        if (screen.applied_from_day.is_some() || screen.applied_to_day.is_some())
            && screen.totals.is_some()
        {
            return el("div")
                .child(summaries(screen, lang))
                .child(empty_statement(screen, lang))
                .into();
        }
        return empty_statement(screen, lang);
    }
    let mut content = el("div").child(summaries(screen, lang));
    if lines
        .iter()
        .any(|line| line.status == LineStatus::Provisional)
    {
        content = content.child(
            el("p")
                .class("fine")
                .text(copy::history::PROVISIONAL_NOTE.get(lang)),
        );
    }
    let header = |label: &str, class: &str| el("th").attr("scope", "col").class(class).text(label);
    let table = el("table")
        .class("data data-stack")
        .child(el("caption").text(copy::history::CHARGES_AND_CREDITS.get(lang)))
        .child(
            el("thead").child(
                el("tr")
                    .child(header(copy::history::WHEN.get(lang), ""))
                    .child(header(copy::history::WHAT.get(lang), ""))
                    .child(header(copy::history::AMOUNT.get(lang), "num")),
            ),
        )
        .child(
            el("tbody").children(
                lines
                    .iter()
                    .map(|line| statement_row(line, offset_east_minutes, lang)),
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
                copy::history::LOADING_OLDER_LINES.get(lang)
            } else if matches!(screen.more, Submit::Refused(_)) {
                copy::shell::TRY_AGAIN.get(lang)
            } else {
                copy::history::SHOW_OLDER.get(lang)
            },
            Some(Intent::LoadOlderStatements),
            ButtonKind::Secondary,
            is_sending,
        ));
    }
    actions = actions.child(button(
        copy::history::DOWNLOAD_ROWS_CSV.get(lang),
        Some(Intent::DownloadStatementsCsv),
        ButtonKind::Quiet,
        false,
    ));
    content
        .child(actions)
        .child(
            el("p")
                .class("fine")
                .text(copy::history::CSV_LOADED_ROWS_ONLY.get(lang)),
        )
        .into()
}

/// First use and a filter that matches nothing are different: the second offers a way back.
fn empty_statement(screen: &StatementsScreen, lang: copy::Lang) -> Node {
    if screen.is_filtered() {
        let mut empty = el("div")
            .class("empty")
            .child(el("p").text(copy::history::NO_STATEMENT_MATCHES.get(lang)));
        // Rows may still be on older pages the page stopped asking for by itself.
        if screen.next_cursor.is_some() {
            empty = empty.child(button(
                copy::history::SHOW_OLDER.get(lang),
                Some(Intent::LoadOlderStatements),
                ButtonKind::Secondary,
                screen.more.is_sending(),
            ));
        }
        return empty
            .child(button(
                copy::history::CLEAR_FILTERS.get(lang),
                Some(Intent::ClearStatementFilters),
                ButtonKind::Secondary,
                false,
            ))
            .into();
    }
    el("p")
        .class("empty")
        .text(copy::history::NO_CHARGES_YET.get(lang))
        .into()
}

fn statement_row(line: &StatementLine, offset_east_minutes: i32, lang: copy::Lang) -> Node {
    let mut what = el("td")
        .attr("data-label", copy::history::WHAT.get(lang))
        .child(el("span").text(copy::history::category_name(lang, line.category)));
    if let Some(campaign) = &line.campaign_name {
        what = what.child(
            el("span")
                .class("line-sub")
                .text(copy::history::campaign_line(lang, campaign)),
        );
    }
    if let Some(quantity) = copy::history::quantity(lang, line.quantity) {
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
            el("span").class("line-sub").child(
                el("span")
                    .class(class)
                    .text(copy::history::line_status(lang, line.status)),
            ),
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
                .attr("data-label", copy::history::WHEN.get(lang))
                .text(money::date_time_in(lang, line.at_ms, offset_east_minutes)),
        )
        .child(what)
        .child(
            el("td")
                .class("num")
                .attr("data-label", copy::history::AMOUNT.get(lang))
                .child(amount),
        )
        .into()
}

#[cfg(test)]
mod i18n_tests {
    use super::statements;
    use crate::{
        copy::Lang,
        state::{Remote, StatementsScreen, Submit},
        wire::StatementFilter,
    };

    #[test]
    fn statements_screen_is_in_spanish_when_asked() {
        let screen = StatementsScreen {
            lines: Remote::Ready(Vec::new()),
            next_cursor: None,
            more: Submit::Idle,
            filter: StatementFilter::All,
            from_text: String::new(),
            to_text: String::new(),
            applied_ranges: Vec::new(),
            applied_from_day: None,
            applied_to_day: None,
            range_error: None,
            totals: None,
            monthly: Vec::new(),
            per_campaign: Vec::new(),
            overview: Remote::Loading,
        };
        let text = statements(&screen, 0, Lang::Es).text_content();
        assert!(text.contains("Disponible para gastar"));
        assert!(text.contains("Aún no hay cargos"));
        assert!(!text.contains("Available to spend"));
        assert!(!text.contains("No charges yet"));
    }
}

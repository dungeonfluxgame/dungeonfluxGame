//! The operator console (plan 9.13, 7.2-7.3): a sub-navigation, who is signed in, and one screen
//! per area. Operators may see the full price breakdown (table fee, multiplier, provider).
//!
//! The console shows only the areas and controls the account's capabilities allow. That is
//! presentation: the server checks the capability again on every call.

mod accounts;
mod actions;
mod clock;
mod parts;
mod queues;
mod records;
mod tables;

use self::parts::{
    Column, can, column, data_table, empty, exact_dollars, last_result, number_column,
    operation_problem, plural, reason_hint,
};
use crate::{
    copy, money,
    node::{Node, el, text},
    route::{AdminRoute, Route},
    state::{AdminScreen, AuditScreen, Field, Form, Intent, Model, Remote, ReverseForm},
    view::{
        ButtonKind, InputKind, TextField, button, button_named, error_summary, form, link,
        message_page, page_wide, remote, submit_button, text_field,
    },
    wire::{AdminSummary, AuditRow, OperatorCapability, OperatorView, ReconciliationView},
};

pub(super) fn console(screen: &AdminScreen, model: &Model) -> Node {
    let Some(operator) = model
        .account()
        .and_then(|account| account.operator.as_ref())
    else {
        return message_page(
            "This page is for DungeonFlux operators",
            concat!(
                "Your account does not have operator access. ",
                "Your own tables and credit are on your dashboard.",
            ),
            Some(("Go to your dashboard", Route::Dashboard)),
        );
    };
    let body = if can(operator, required_capability(screen)) {
        area(screen, operator, model)
    } else {
        message_page(
            "Your operator access does not include this area",
            "Choose another area from the menu above, or ask an owner to widen your access.",
            None,
        )
    };
    el("div")
        .class("admin")
        .child(chrome(screen, operator))
        .child(body)
        .into()
}

fn required_capability(screen: &AdminScreen) -> OperatorCapability {
    match screen {
        AdminScreen::Disputes(_) => OperatorCapability::DisputeResponse,
        AdminScreen::Review(_) => OperatorCapability::ContentReview,
        AdminScreen::Summary(_)
        | AdminScreen::Accounts(_)
        | AdminScreen::Account(_)
        | AdminScreen::Reconciliation(_)
        | AdminScreen::Providers(_)
        | AdminScreen::Staff(_) => OperatorCapability::SupportInspect,
        AdminScreen::Records(_) => OperatorCapability::AccountRestriction,
        AdminScreen::Audit(_) => OperatorCapability::AuditInspect,
        AdminScreen::Tables(_) | AdminScreen::Table(_) => OperatorCapability::TableInspect,
    }
}

fn area(screen: &AdminScreen, operator: &OperatorView, model: &Model) -> Node {
    let offset = model.offset_east_minutes;
    match screen {
        AdminScreen::Summary(summary) => summary_screen(summary, operator),
        AdminScreen::Accounts(search) => accounts::search(search),
        AdminScreen::Account(account) => accounts::detail(account, operator, offset),
        AdminScreen::Disputes(disputes) => {
            queues::disputes(disputes, operator, model.now_ms, offset)
        }
        AdminScreen::Reconciliation(view) => reconciliation_screen(view, offset),
        AdminScreen::Providers(providers) => queues::providers(providers, operator),
        AdminScreen::Review(review) => queues::review(review, model.now_ms, offset),
        AdminScreen::Audit(audit) => audit_screen(audit, offset),
        AdminScreen::Staff(view) => staff_screen(view, offset),
        AdminScreen::Records(screen) => records::page(screen, operator, offset),
        AdminScreen::Tables(screen) => tables::list(screen, offset),
        AdminScreen::Table(screen) => tables::detail(screen, operator, offset),
    }
}

/// The sub-navigation entries, each with the capability that shows it.
const AREAS: [(&str, AdminRoute, OperatorCapability); 10] = [
    (
        "Summary",
        AdminRoute::Summary,
        OperatorCapability::SupportInspect,
    ),
    (
        "Live tables",
        AdminRoute::Tables,
        OperatorCapability::TableInspect,
    ),
    (
        "Accounts",
        AdminRoute::Accounts,
        OperatorCapability::SupportInspect,
    ),
    (
        "Disputes",
        AdminRoute::Disputes,
        OperatorCapability::DisputeResponse,
    ),
    (
        "Reconciliation",
        AdminRoute::Reconciliation,
        OperatorCapability::SupportInspect,
    ),
    (
        "Providers",
        AdminRoute::Providers,
        OperatorCapability::SupportInspect,
    ),
    (
        "Review queue",
        AdminRoute::Review,
        OperatorCapability::ContentReview,
    ),
    (
        "Audit log",
        AdminRoute::Audit,
        OperatorCapability::AuditInspect,
    ),
    (
        "Staff",
        AdminRoute::Staff,
        OperatorCapability::SupportInspect,
    ),
    (
        "Suspension records",
        AdminRoute::SuspensionRecords,
        OperatorCapability::AccountRestriction,
    ),
];

fn current_area(screen: &AdminScreen) -> AdminRoute {
    match screen {
        AdminScreen::Summary(_) => AdminRoute::Summary,
        AdminScreen::Tables(_) | AdminScreen::Table(_) => AdminRoute::Tables,
        AdminScreen::Accounts(_) | AdminScreen::Account(_) => AdminRoute::Accounts,
        AdminScreen::Disputes(_) => AdminRoute::Disputes,
        AdminScreen::Reconciliation(_) => AdminRoute::Reconciliation,
        AdminScreen::Providers(_) => AdminRoute::Providers,
        AdminScreen::Review(_) => AdminRoute::Review,
        AdminScreen::Audit(_) => AdminRoute::Audit,
        AdminScreen::Staff(_) => AdminRoute::Staff,
        AdminScreen::Records(_) => AdminRoute::SuspensionRecords,
    }
}

fn chrome(screen: &AdminScreen, operator: &OperatorView) -> Node {
    let capabilities = operator
        .capabilities
        .iter()
        .map(|capability| copy::capability_name(*capability))
        .collect::<Vec<_>>()
        .join(", ");
    let current = current_area(screen);
    let items = AREAS
        .into_iter()
        .filter(|(_, _, required)| can(operator, *required))
        .map(|(label, route, _)| {
            let is_current = route == current;
            let mut anchor = el("a")
                .class(if is_current {
                    "admin-link is-current"
                } else {
                    "admin-link"
                })
                .attr("href", Route::Admin(route.clone()).path())
                .on_click(Intent::Go(Route::Admin(route)))
                .text(label);
            if is_current {
                anchor = anchor.attr("aria-current", "page");
            }
            el("li").child(anchor).into()
        });
    el("div")
        .class("admin-chrome")
        .child(el("p").class("admin-who").text(format!(
            "Signed in as operator. Your access: {}.",
            if capabilities.is_empty() {
                "none"
            } else {
                capabilities.as_str()
            }
        )))
        .child(
            el("nav")
                .attr("aria-label", "Operator console")
                .child(el("ul").class("admin-nav").children(items)),
        )
        .into()
}

fn summary_screen(summary: &Remote<AdminSummary>, operator: &OperatorView) -> Node {
    page_wide(
        "Operator summary",
        Some("Totals across every account, and the work waiting in each area."),
    )
    .child(remote(summary, "Loading the summary", |summary| {
        summary_body(summary, operator)
    }))
    .into()
}

fn ledger_item(label: &str, value: String) -> Node {
    el("div")
        .class("ledger-item")
        .child(el("dt").text(label))
        .child(el("dd").text(value))
        .into()
}

fn summary_body(summary: &AdminSummary, operator: &OperatorView) -> Node {
    let areas = [
        (
            AdminRoute::Tables,
            "Live tables",
            OperatorCapability::TableInspect,
            "Fleet health, running tables, and staff recovery actions".to_owned(),
        ),
        (
            AdminRoute::Disputes,
            "Disputes",
            OperatorCapability::DisputeResponse,
            plural(summary.open_disputes, "open dispute", "open disputes"),
        ),
        (
            AdminRoute::Reconciliation,
            "Reconciliation",
            OperatorCapability::SupportInspect,
            plural(
                summary.reconciliation_differences,
                "difference at the last run",
                "differences at the last run",
            ),
        ),
        (
            AdminRoute::Providers,
            "Providers",
            OperatorCapability::SupportInspect,
            plural(
                summary.providers_degraded,
                "degraded provider",
                "degraded providers",
            ),
        ),
        (
            AdminRoute::Review,
            "Review queue",
            OperatorCapability::ContentReview,
            plural(summary.review_pending, "upload waiting", "uploads waiting"),
        ),
        (
            AdminRoute::Audit,
            "Audit log",
            OperatorCapability::AuditInspect,
            "Every operator action with its reason".to_owned(),
        ),
    ];
    let rows = areas
        .into_iter()
        .filter(|(_, _, required, _)| can(operator, *required))
        .map(|(route, label, _, count)| {
            el("li")
                .child(
                    el("div")
                        .class("row-main")
                        .child(link(label, Route::Admin(route), "row-title"))
                        .child(el("span").class("row-meta").text(count)),
                )
                .into()
        });
    el("div")
        .class("stack")
        .child(
            el("dl")
                .class("ledger")
                .child(ledger_item("Accounts", summary.accounts.to_string()))
                .child(ledger_item(
                    "Verified accounts",
                    summary.verified_accounts.to_string(),
                ))
                .child(ledger_item(
                    "Customer liability",
                    money::balance(summary.customer_liability_micro_dollars),
                )),
        )
        .child(
            el("section")
                .class("section")
                .child(el("h2").text("Areas"))
                .child(el("ul").class("rows").children(rows)),
        )
        .into()
}

fn reconciliation_screen(view: &Remote<ReconciliationView>, offset_east_minutes: i32) -> Node {
    page_wide(
        "Reconciliation",
        Some("Differences between our books and the processor, payouts and suppliers."),
    )
    .child(remote(view, "Loading reconciliation", |view| {
        reconciliation_body(view, offset_east_minutes)
    }))
    .into()
}

fn reconciliation_body(view: &ReconciliationView, offset_east_minutes: i32) -> Node {
    let Some(last_run_ms) = view.last_run_at_ms else {
        return empty("Reconciliation has not run yet.");
    };
    let last_run = el("p").text(format!(
        "Last run: {}.",
        money::date_time(last_run_ms, offset_east_minutes)
    ));
    if view.differences.is_empty() {
        return el("div")
            .class("stack")
            .child(last_run)
            .child(empty("No differences at the last run"))
            .into();
    }
    let columns: [Column; 4] = [
        column("Kind"),
        column("Reference"),
        number_column("Difference"),
        column("Found"),
    ];
    let rows = view
        .differences
        .iter()
        .map(|difference| {
            vec![
                text(copy::reconciliation_kind(difference.kind)),
                text(difference.reference.clone()),
                text(exact_dollars(difference.difference_micro_dollars)),
                text(money::date_time(
                    difference.found_at_ms,
                    offset_east_minutes,
                )),
            ]
        })
        .collect();
    el("div")
        .class("stack")
        .child(last_run)
        .child(data_table("Differences found", &columns, rows))
        .into()
}

fn audit_screen(audit: &AuditScreen, offset_east_minutes: i32) -> Node {
    let mut page = page_wide(
        "Audit log",
        Some("Every operator action, with the reason the operator gave."),
    );
    if let Some(last) = &audit.last {
        page = page.child(last_result(last));
    }
    if let Some(reverse) = &audit.reverse {
        page = page.child(reverse_step(reverse));
    }
    page.child(remote(&audit.rows, "Loading the audit log", |rows| {
        audit_body(rows, offset_east_minutes)
    }))
    .into()
}

fn audit_body(rows: &[AuditRow], offset_east_minutes: i32) -> Node {
    if rows.is_empty() {
        return empty("No operator actions have been recorded yet.");
    }
    let columns = [
        column("When"),
        column("Operator"),
        column("Action"),
        column("Target"),
        column("Reason"),
    ];
    let body = rows
        .iter()
        .map(|row| {
            vec![
                text(money::date_time(row.at_ms, offset_east_minutes)),
                text(row.operator.clone()),
                action_cell(row),
                text(row.target.clone()),
                text(row.reason.clone()),
            ]
        })
        .collect();
    data_table("Operator actions", &columns, body)
}

/// The Action cell: the action, "Reverses #N" under a row a reverse made, and Reverse under a
/// row that may be reversed (in the cell, so it stays in view on a narrow table).
fn action_cell(row: &AuditRow) -> Node {
    let mut cell = el("div").child(el("div").text(copy::audit_action(row.action)));
    if let Some(reverses) = &row.reverses {
        cell = cell.child(
            el("div")
                .class("hint")
                .text(format!("Reverses #{reverses}")),
        );
    }
    if row.reversible {
        cell = cell.child(button_named(
            "Reverse",
            &format!("Reverse audit row #{}", row.audit_id),
            Some(Intent::OpenReverse(row.audit_id.clone())),
            ButtonKind::Secondary,
            false,
        ));
    }
    cell.into()
}

/// The reverse confirm step: what the inverse does, what will not come back, a reason and a fresh
/// 6-digit code. The server decides whether the row can still be reversed.
fn reverse_step(reverse: &ReverseForm) -> Node {
    let (title, happens) = copy::reverse_words(reverse.action);
    let error = reverse.submit.error();
    let body = form(Form::Reverse, title)
        .child(error_summary(error))
        .child(text_field(
            TextField {
                field: Field::ReverseReason,
                label: "Reason",
                value: &reverse.reason,
                kind: InputKind::Text,
                autocomplete: "off",
                hint: Some(&format!(
                    "{} Do not enter personal data.",
                    reason_hint(&reverse.reason)
                )),
            },
            error,
        ))
        .child(text_field(
            TextField {
                field: Field::StaffCode,
                label: "6-digit code",
                value: &reverse.code,
                kind: InputKind::Digits,
                autocomplete: "one-time-code",
                hint: Some("From your authenticator app. Each action uses up the current code."),
            },
            error,
        ))
        .child(
            el("div")
                .class("actions")
                .child(submit_button(
                    "Reverse",
                    "Reversing",
                    reverse.submit.is_sending(),
                ))
                .child(button(
                    "Cancel",
                    Some(Intent::CancelEdit),
                    ButtonKind::Secondary,
                    false,
                )),
        );
    el("section")
        .class("panel panel-warn admin-action")
        .attr("aria-labelledby", "reverse-title")
        .child(
            el("h2")
                .attr("id", "reverse-title")
                .attr("tabindex", "-1")
                .attr("data-df-focus", "dialog")
                .text(title),
        )
        .child(el("p").text(happens))
        .children(operation_problem(&reverse.operation))
        .child(body)
        .into()
}

/// The read-only staff list: roles are granted and revoked only by the server command.
fn staff_screen(view: &Remote<crate::wire::StaffView>, offset_east_minutes: i32) -> Node {
    page_wide(
        "Staff",
        Some(concat!(
            "Who has staff access, what it allows and when it ends. ",
            "Roles are changed on the server, not here."
        )),
    )
    .child(remote(view, "Loading the staff list", |view| {
        staff_body(view, offset_east_minutes)
    }))
    .into()
}

fn staff_body(view: &crate::wire::StaffView, offset_east_minutes: i32) -> Node {
    use crate::wire::StaffTwoStep;
    if view.members.is_empty() {
        return empty("No one has staff access.");
    }
    let columns = [
        column("Staff member"),
        column("Role"),
        column("Allows"),
        column("Access ends"),
        column("Two-step sign-in"),
    ];
    let rows = view
        .members
        .iter()
        .map(|member| {
            let role = member.role.as_deref().unwrap_or("custom");
            let allows: Vec<&str> = member
                .capabilities
                .iter()
                .map(|capability| copy::capability_name(*capability))
                .collect();
            let ends = if member.is_revoked {
                "Revoked".to_owned()
            } else {
                money::date(member.expires_at_ms, offset_east_minutes)
            };
            let two_step = match member.two_step {
                StaffTwoStep::NotSetUp => "Not set up",
                StaffTwoStep::Pending => "Set-up link sent",
                StaffTwoStep::Active => "On",
                StaffTwoStep::Revoked => "Reset: needs a new set-up link",
            };
            vec![
                text(member.email.clone()),
                text(role),
                text(allows.join(", ")),
                text(ends),
                text(two_step),
            ]
        })
        .collect();
    data_table("Staff", &columns, rows)
}

#[cfg(test)]
mod admin_tests;

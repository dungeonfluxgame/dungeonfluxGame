//! The suspension records page (`planning/admin-controls.md` sections 7 and 8): one lookup by
//! address for access and erasure requests. Only dates are kept, so the page shows dates and never
//! an address or an account. The server checks the capability again on every call.

use super::parts::{can, last_result, operation_problem, reason_hint};
use crate::{
    money,
    node::{Node, el},
    state::{Field, Form, RecordsScreen},
    view::{InputKind, TextField, error_summary, form, page_wide, submit_button, text_field},
    wire::{OperatorCapability, OperatorView, SuspensionRecordView},
};

pub(super) fn page(
    screen: &RecordsScreen,
    operator: &OperatorView,
    offset_east_minutes: i32,
) -> Node {
    let mut page = page_wide(
        "Suspension records",
        Some(
            "Used for access and erasure requests. Only the dates are kept, never the address or \
             the account.",
        ),
    );
    if let Some(last) = &screen.last {
        page = page.child(last_result(last));
    }
    page = page.child(lookup_form(screen));
    if let Some(answer) = &screen.answer {
        page = page.child(answer_section(
            screen,
            answer,
            operator,
            offset_east_minutes,
        ));
    }
    page.into()
}

fn lookup_form(screen: &RecordsScreen) -> Node {
    let error = screen.lookup_submit.error();
    form(Form::SuspensionLookup, "Look up an address")
        .child(error_summary(error))
        .child(text_field(
            TextField {
                field: Field::SuspensionEmail,
                label: "Email address",
                value: &screen.email,
                kind: InputKind::Email,
                autocomplete: "email",
                hint: None,
            },
            error,
        ))
        .child(el("div").class("actions").child(submit_button(
            "Look up",
            "Looking up",
            screen.lookup_submit.is_sending(),
        )))
        .into()
}

fn answer_section(
    screen: &RecordsScreen,
    answer: &SuspensionRecordView,
    operator: &OperatorView,
    offset_east_minutes: i32,
) -> Node {
    let mut section = el("section")
        .class("section")
        .attr("aria-labelledby", "suspension-record-title")
        .child(
            el("h2")
                .attr("id", "suspension-record-title")
                .text("Result"),
        );
    if !answer.found {
        return section
            .child(el("p").text("No record is kept for this address."))
            .into();
    }
    section = section.child(el("p").text(format!(
        "A record is kept: suspended {}, account deleted {}.",
        date_or_unrecorded(answer.suspended_at_ms, offset_east_minutes),
        date_or_unrecorded(answer.deleted_at_ms, offset_east_minutes)
    )));
    if can(operator, OperatorCapability::AccountDeletion) {
        section = section.child(erase_form(screen));
    }
    section.into()
}

fn date_or_unrecorded(at_ms: Option<u64>, offset_east_minutes: i32) -> String {
    at_ms.map_or_else(
        || "not recorded".to_owned(),
        |at_ms| money::date(at_ms, offset_east_minutes),
    )
}

fn erase_form(screen: &RecordsScreen) -> Node {
    let error = screen.erase_submit.error();
    form(Form::SuspensionErase, "Erase this record")
        .child(el("h3").text("Erase this record"))
        .children(operation_problem(&screen.operation))
        .child(error_summary(error))
        .child(text_field(
            TextField {
                field: Field::SuspensionEraseReason,
                label: "Reason",
                value: &screen.erase_reason,
                kind: InputKind::Text,
                autocomplete: "off",
                hint: Some(&format!(
                    "{} Do not enter personal data.",
                    reason_hint(&screen.erase_reason)
                )),
            },
            error,
        ))
        .child(el("div").class("actions").child(submit_button(
            "Erase this record",
            "Erasing",
            screen.erase_submit.is_sending(),
        )))
        .into()
}

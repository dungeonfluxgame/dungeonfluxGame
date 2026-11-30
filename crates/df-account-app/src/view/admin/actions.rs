//! Staff actions on the account page (`planning/admin-controls.md` section 8): the suspension
//! banner, the actions the operator's capabilities allow, and the confirm step (what will happen,
//! what will not come back, a reason and a fresh 6-digit code). The server checks everything
//! again; hiding a control here is presentation.

use super::parts::{Tone, can, operation_problem, pill, reason_hint};
use crate::{
    money,
    node::{Node, el},
    state::{Field, Form, Intent, StaffActionForm, StaffActionKind},
    view::{
        ButtonKind, InputKind, TextField, button, button_named, checkbox, error_summary, form,
        submit_button, text_field,
    },
    wire::{AdminAccountDetail, OperatorCapability, OperatorView, Standing},
};

/// The banner of a suspended account: who, when and why.
pub(super) fn suspension_banner(
    detail: &AdminAccountDetail,
    operator: &OperatorView,
    offset_east_minutes: i32,
) -> Option<Node> {
    let suspension = detail.suspension.as_ref()?;
    let mut banner = el("div")
        .class("panel panel-warn")
        .attr("role", "status")
        .child(
            el("h2")
                .child(pill(Tone::Warn, "Suspended"))
                .child(crate::node::text(" This account cannot sign in")),
        )
        .child(el("p").text(format!(
            "Suspended by {} on {}.",
            suspension.suspended_by,
            money::date_time(suspension.suspended_at_ms, offset_east_minutes)
        )))
        .child(el("p").text(match &suspension.reason {
            Some(reason) => format!("Reason: {reason}"),
            None => "No reason was recorded.".to_owned(),
        }));
    if can(operator, OperatorCapability::AccountRestriction) {
        banner = banner.child(button(
            "End the suspension",
            Some(Intent::OpenStaffAction(StaffActionKind::Unsuspend {
                suspension: suspension.operation.clone(),
            })),
            ButtonKind::Secondary,
            false,
        ));
    }
    Some(banner.into())
}

/// The actions this operator may take on the account; nothing when none.
pub(super) fn actions_panel(detail: &AdminAccountDetail, operator: &OperatorView) -> Option<Node> {
    let mut buttons = Vec::new();
    if can(operator, OperatorCapability::AccountRestriction)
        && detail.account.standing != Standing::Suspended
    {
        buttons.push(button(
            "Suspend account",
            Some(Intent::OpenStaffAction(StaffActionKind::Suspend)),
            ButtonKind::Secondary,
            false,
        ));
    }
    if can(operator, OperatorCapability::SessionTerminate) {
        buttons.push(button(
            "Sign out everywhere",
            Some(Intent::OpenStaffAction(StaffActionKind::SignOutEverywhere)),
            ButtonKind::Secondary,
            false,
        ));
    }
    if can(operator, OperatorCapability::LinkResend) {
        if !detail.account.is_verified {
            buttons.push(button(
                "Send the verification link again",
                Some(Intent::OpenStaffAction(StaffActionKind::ResendVerification)),
                ButtonKind::Secondary,
                false,
            ));
        }
        buttons.push(button(
            "Send a password reset link",
            Some(Intent::OpenStaffAction(StaffActionKind::ResendReset)),
            ButtonKind::Secondary,
            false,
        ));
    }
    if buttons.is_empty() {
        return None;
    }
    Some(
        el("section")
            .class("section")
            .attr("aria-labelledby", "staff-actions-title")
            .child(
                el("h2")
                    .attr("id", "staff-actions-title")
                    .text("Staff actions"),
            )
            .child(el("p").class("hint").text(
                "Each action is recorded in the audit log with your reason. Actions that change \
                 the account need the code your authenticator app shows now.",
            ))
            .child(el("div").class("actions").children(buttons))
            .into(),
    )
}

/// A "Sign out" button for one sign-in session row, when the operator may.
pub(super) fn revoke_button(
    session_id: &str,
    device: &str,
    operator: &OperatorView,
) -> Option<Node> {
    can(operator, OperatorCapability::SessionTerminate).then(|| {
        button_named(
            "Sign out",
            &format!("Sign out the {device} session"),
            Some(Intent::OpenStaffAction(StaffActionKind::RevokeSession {
                session_id: session_id.to_owned(),
            })),
            ButtonKind::Secondary,
            false,
        )
    })
}

struct Words {
    title: &'static str,
    happens: &'static str,
    lost: Option<&'static str>,
    submit: &'static str,
    sending: &'static str,
}

const fn words(kind: &StaffActionKind) -> Words {
    match kind {
        StaffActionKind::Suspend => Words {
            title: "Suspend this account",
            happens: "Every session ends now and the account cannot sign in until a staff \
                      member ends the suspension. A table already running keeps its seated \
                      phones until it ends.",
            lost: Some("Ended sessions do not come back: the person signs in again afterwards."),
            submit: "Suspend account",
            sending: "Suspending",
        },
        StaffActionKind::Unsuspend { .. } => Words {
            title: "End the suspension",
            happens: "The account can sign in again. Its earlier sessions stay ended.",
            lost: None,
            submit: "End the suspension",
            sending: "Ending the suspension",
        },
        StaffActionKind::SignOutEverywhere => Words {
            title: "Sign out everywhere",
            happens: "Every session of this account ends now, on every device.",
            lost: Some("Ended sessions and emails already sent do not come back."),
            submit: "Sign out everywhere",
            sending: "Signing out",
        },
        StaffActionKind::RevokeSession { .. } => Words {
            title: "Sign out one session",
            happens: "This session ends now. The account's other sessions stay signed in.",
            lost: Some("The ended session does not come back."),
            submit: "Sign out the session",
            sending: "Signing out",
        },
        StaffActionKind::ResendVerification => Words {
            title: "Send the verification link again",
            happens: "A new verification link goes to the account's address. Earlier links stop \
                      working. The account's own sending limits apply.",
            lost: Some("An email already sent cannot be taken back."),
            submit: "Send the link",
            sending: "Sending",
        },
        StaffActionKind::ResendReset => Words {
            title: "Send a password reset link",
            happens: "The same reset email the person's own \"Forgot password\" sends goes to the \
                      account's address. The account's own sending limits apply.",
            lost: Some("An email already sent cannot be taken back."),
            submit: "Send the link",
            sending: "Sending",
        },
    }
}

/// The confirm step of the open action.
pub(super) fn confirm_step(action: &StaffActionForm) -> Node {
    let words = words(&action.kind);
    let error = action.submit.error();
    let mut body = form(Form::StaffAction, words.title)
        .child(error_summary(error))
        .child(text_field(
            TextField {
                field: Field::StaffActionReason,
                label: "Reason",
                value: &action.reason,
                kind: InputKind::Text,
                autocomplete: "off",
                hint: Some(&format!(
                    "{} Do not enter personal data.",
                    reason_hint(&action.reason)
                )),
            },
            error,
        ));
    if action.kind == StaffActionKind::SignOutEverywhere {
        body = body.child(checkbox(
            Field::StaffActionSendReset,
            "Also send a password reset link",
            action.send_reset,
            error,
        ));
    }
    if action.kind.needs_code() {
        body = body.child(text_field(
            TextField {
                field: Field::StaffCode,
                label: "6-digit code",
                value: &action.code,
                kind: InputKind::Digits,
                autocomplete: "one-time-code",
                hint: Some("From your authenticator app. Each action uses up the current code."),
            },
            error,
        ));
    }
    let mut panel = el("section")
        .class("panel panel-warn admin-action")
        .attr("aria-labelledby", "staff-action-title")
        .child(
            el("h2")
                .attr("id", "staff-action-title")
                .attr("tabindex", "-1")
                .attr("data-df-focus", "dialog")
                .text(words.title),
        )
        .child(el("p").text(words.happens));
    if let Some(lost) = words.lost {
        panel = panel.child(el("p").child(el("strong").text(lost)));
    }
    panel
        .children(operation_problem(&action.operation))
        .child(
            body.child(
                el("div")
                    .class("actions")
                    .child(submit_button(
                        words.submit,
                        words.sending,
                        action.submit.is_sending(),
                    ))
                    .child(button(
                        "Cancel",
                        Some(Intent::CancelEdit),
                        ButtonKind::Secondary,
                        false,
                    )),
            ),
        )
        .into()
}

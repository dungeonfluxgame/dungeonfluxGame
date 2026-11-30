//! Staff two-step pages (`planning/staff-access.md` section 7): the second step of each sign-in
//! and setting up the authenticator from the emailed link. Every refusal is the server's.

use crate::{
    copy,
    node::{Node, el},
    route::{AdminRoute, Route},
    state::{Field, Form, Intent, Remote, SecondStepForm, StaffEnrolScreen},
    view::{
        ButtonKind, InputKind, TextField, button, error_summary, form, form_page, link, loading,
        submit_button, text_field,
    },
};

fn code_field(value: &str, error: Option<crate::wire::ApiError>) -> Node {
    text_field(
        TextField {
            field: Field::StaffCode,
            label: "6-digit code",
            value,
            kind: InputKind::Digits,
            autocomplete: "one-time-code",
            hint: Some("From your authenticator app, under DungeonFlux."),
        },
        error,
    )
}

/// "Staff sign-in": the code for this sign-in session, before any console page.
pub(super) fn second_step(screen: &SecondStepForm) -> Node {
    let error = screen.submit.error();
    form_page(
        "Staff sign-in",
        Some(
            "Enter the code your authenticator app shows now. Each sign-in asks for its own code.",
        ),
    )
    .child(error_summary(error))
    .child(
        form(Form::StaffSecondStep, "Staff sign-in")
            .child(code_field(&screen.code, error))
            .child(submit_button(
                "Continue",
                "Checking",
                screen.submit.is_sending(),
            )),
    )
    .child(
        el("p").class("hint").text(
            "Lost your phone or locked out? Ask the account owner to reset your authenticator.",
        ),
    )
    .child(link(
        "Go to your dashboard",
        Route::Dashboard,
        "btn btn-outline",
    ))
    .into()
}

/// Groups a base32 secret in fours, as authenticator apps show it.
fn grouped(secret: &str) -> String {
    secret
        .as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// "Set up two-step sign-in" from the emailed link.
pub(super) fn staff_enrol(screen: &StaffEnrolScreen) -> Node {
    let page = form_page(
        "Set up two-step sign-in",
        Some(concat!(
            "Staff sign in with a code from an authenticator app on their phone, ",
            "as well as their password."
        )),
    );
    if screen.is_done {
        return page
            .child(
                el("p")
                    .attr("role", "status")
                    .class("status")
                    .text("Two-step sign-in is set up."),
            )
            .child(el("p").text(concat!(
                "Once your role is granted, open the operator console and enter the next ",
                "code your app shows."
            )))
            .child(link(
                "Open the operator console",
                Route::Admin(AdminRoute::Summary),
                "btn btn-gilt",
            ))
            .into();
    }
    let secret = match &screen.secret {
        Remote::Loading => return page.child(loading("Getting your set-up code")).into(),
        Remote::Failed(error) => {
            return page
                .child(error_summary(Some(*error)))
                .child(link(
                    "Go to your dashboard",
                    Route::Dashboard,
                    "btn btn-outline",
                ))
                .into();
        }
        Remote::Ready(secret) => secret,
    };
    let error = screen.submit.error();
    let mut steps = el("ol")
        .class("steps")
        .child(el("li").text("Open an authenticator app on your phone and add an account."));
    let mut scan = el("li").child(el("p").text("Scan this code, or type the key below."));
    if let Some(data_url) = super::campaign::qr_data_url(&secret.qr) {
        scan = scan.child(el("img").class("qr").attr("src", data_url).attr(
            "alt",
            "QR code to add DungeonFlux to your authenticator app",
        ));
    }
    scan = scan
        .child(el("p").class("staff-secret").text(grouped(&secret.secret)))
        .child(button(
            "Copy key",
            Some(Intent::CopyText(secret.secret.clone())),
            ButtonKind::Secondary,
            false,
        ));
    steps = steps
        .child(scan)
        .child(el("li").text("Enter the 6-digit code the app shows to finish."));
    page.child(error_summary(error))
        .child(steps)
        .child(
            form(Form::StaffConfirm, "Finish set-up")
                .child(code_field(&screen.code, error))
                .child(submit_button(
                    "Finish set-up",
                    "Checking",
                    screen.submit.is_sending(),
                )),
        )
        .child(el("p").class("hint").text(copy::STAFF_SECRET_NOTE))
        .into()
}

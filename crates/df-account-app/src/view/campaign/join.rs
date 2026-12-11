//! Joining a table at `/app/join`: an invitation link (its token lives in the screen's state and
//! is never printed) or a room code that ends in the host's approval (plan 9.6; S1 8.2, 8.3).

use super::{actions, is_busy, panel};
use crate::{
    copy, money,
    node::{Node, el},
    qr_scan::{QR_VIDEO_ID, QrScanProblem, QrScanState},
    route::Route,
    state::{Field, Form, Intent, JoinScreen, Model, Remote},
    view::{
        ButtonKind, InputKind, TextField, button, error_summary, fact, facts, failed, form, link,
        loading, page, status_line, submit_button, text_field,
    },
    wire::ApiError,
    wire_campaign::InvitePreview,
};

pub(in crate::view) fn join(screen: &JoinScreen, model: &Model, lang: crate::copy::Lang) -> Node {
    let shell = page(copy::shell::JOIN_TABLE.get(lang), None);
    if let Some(requested) = &screen.requested {
        return shell
            .child(status_line(copy::join::request_sent(
                lang,
                &requested.campaign_name,
            )))
            .child(actions(vec![link(
                copy::shell::GO_DASHBOARD.get(lang),
                Route::Dashboard,
                "btn btn-gilt",
            )]))
            .into();
    }
    let is_signed_in = model.account().is_some();
    let offset_east_minutes = model.offset_east_minutes;
    match &screen.preview {
        Some(Remote::Loading) => shell
            .child(loading(copy::join::CHECKING_INVITATION.get(lang)))
            .into(),
        Some(Remote::Failed(error)) => shell
            .child(refusal(*error))
            .child(actions(vec![leave_link(is_signed_in, lang)]))
            .into(),
        Some(Remote::Ready(preview)) => shell
            .child(invitation(
                screen,
                preview,
                model,
                offset_east_minutes,
                lang,
            ))
            .into(),
        None if !is_signed_in => shell.child(sign_in_for_code(lang)).into(),
        None => shell
            .child(room_code(
                screen,
                offset_east_minutes,
                is_busy(screen.submit, &screen.operation),
                lang,
            ))
            .into(),
    }
}

/// A refused invitation tells its holder why and nothing about the table.
fn refusal(error: ApiError) -> Node {
    if error.reason.is_none() {
        return failed(error);
    }
    let problem = copy::problem(error);
    el("div")
        .class("problem")
        .attr("role", "alert")
        .child(el("p").class("problem-what").text(problem.what))
        .child(el("p").text(problem.fix))
        .into()
}

fn leave_link(is_signed_in: bool, lang: crate::copy::Lang) -> Node {
    if is_signed_in {
        link(
            copy::shell::GO_DASHBOARD.get(lang),
            Route::Dashboard,
            "btn btn-outline",
        )
    } else {
        link(
            copy::shell::GO_START.get(lang),
            Route::Landing,
            "btn btn-outline",
        )
    }
}

fn preview_panel(
    preview: &InvitePreview,
    offset_east_minutes: i32,
    lang: crate::copy::Lang,
) -> Node {
    let mut rows = vec![
        fact(
            copy::join::TABLE_LABEL.get(lang),
            preview.campaign_name.clone(),
        ),
        fact(copy::join::HOST_LABEL.get(lang), preview.host_name.clone()),
    ];
    if let Some(at_ms) = preview.scheduled_at_ms {
        rows.push(fact(
            copy::join::PLANNED_FOR.get(lang),
            money::date_time_in(lang, at_ms, offset_east_minutes),
        ));
    }
    panel(&copy::join::invited_to(lang, &preview.campaign_name))
        .child(facts(rows))
        .into()
}

fn invitation(
    screen: &JoinScreen,
    preview: &InvitePreview,
    model: &Model,
    offset_east_minutes: i32,
    lang: crate::copy::Lang,
) -> Node {
    let error = screen.submit.error();
    let mut body = el("div")
        .class("stack")
        .child(preview_panel(preview, offset_east_minutes, lang))
        .child(error_summary(error));
    let Some(account) = model.account() else {
        let is_sending = screen.submit.is_sending();
        return body
            .child(el("p").text(copy::join::REMEMBER_INVITATION.get(lang)))
            .child(actions(vec![
                button(
                    copy::join::SIGN_IN_TO_JOIN.get(lang),
                    Some(Intent::HoldInvitation {
                        then: Route::SignIn,
                    }),
                    ButtonKind::Primary,
                    is_sending,
                ),
                button(
                    copy::join::CREATE_ACCOUNT_TO_JOIN.get(lang),
                    Some(Intent::HoldInvitation {
                        then: Route::SignUp,
                    }),
                    ButtonKind::Secondary,
                    is_sending,
                ),
            ]))
            .into();
    };
    let name = account.display_name.as_ref().unwrap_or(&account.email);
    body = body
        .child(el("p").text(copy::join::signed_in_as(lang, name)))
        .child(actions(vec![button(
            copy::shell::JOIN_THIS_TABLE.get(lang),
            Some(Intent::AcceptInvitation),
            ButtonKind::Primary,
            is_busy(screen.submit, &screen.operation),
        )]));
    body.into()
}

fn sign_in_for_code(lang: crate::copy::Lang) -> Node {
    el("div")
        .class("stack")
        .child(el("h2").text(copy::join::SIGN_IN_FOR_CODE_TITLE.get(lang)))
        .child(el("p").text(copy::join::SIGN_IN_FOR_CODE_BODY.get(lang)))
        .child(actions(vec![
            link(copy::join::SIGN_IN.get(lang), Route::SignIn, "btn btn-gilt"),
            link(
                copy::join::CREATE_FREE_ACCOUNT.get(lang),
                Route::SignUp,
                "btn btn-outline",
            ),
        ]))
        .into()
}

fn qr_problem_copy(problem: QrScanProblem, lang: crate::copy::Lang) -> &'static str {
    match problem {
        QrScanProblem::NoDetector => copy::join::QR_NO_DETECTOR.get(lang),
        QrScanProblem::NoCamera => copy::join::QR_NO_CAMERA.get(lang),
        QrScanProblem::CrossOrigin => copy::join::QR_CROSS_ORIGIN.get(lang),
        QrScanProblem::Unrecognized => copy::join::QR_UNRECOGNIZED.get(lang),
    }
}

fn qr_scanner_panel(state: QrScanState, lang: crate::copy::Lang) -> Option<Node> {
    match state {
        QrScanState::Closed => None,
        QrScanState::Scanning { problem } => {
            let mut panel = el("section")
                .class("qr-scanner")
                .child(
                    el("video")
                        .class("qr-scanner-video")
                        .attr("id", QR_VIDEO_ID)
                        .attr("playsinline", "")
                        .attr("muted", "")
                        .attr("autoplay", ""),
                )
                .child(
                    el("p")
                        .class("qr-scanner-hint")
                        .text(copy::join::QR_SCAN_HINT.get(lang)),
                );
            if let Some(problem) = problem {
                panel = panel.child(
                    el("div")
                        .class("problem")
                        .attr("role", "alert")
                        .child(el("p").text(qr_problem_copy(problem, lang))),
                );
            }
            Some(
                panel
                    .child(actions(vec![button(
                        copy::join::CANCEL_QR_SCAN.get(lang),
                        Some(Intent::CancelQrScanner),
                        ButtonKind::Secondary,
                        false,
                    )]))
                    .into(),
            )
        }
        QrScanState::Unavailable(problem) => Some(
            el("section")
                .class("qr-scanner")
                .child(
                    el("div")
                        .class("problem")
                        .attr("role", "alert")
                        .child(el("p").text(qr_problem_copy(problem, lang))),
                )
                .child(actions(vec![button(
                    copy::join::CANCEL_QR_SCAN.get(lang),
                    Some(Intent::CancelQrScanner),
                    ButtonKind::Secondary,
                    false,
                )]))
                .into(),
        ),
    }
}

fn room_code(
    screen: &JoinScreen,
    offset_east_minutes: i32,
    is_busy: bool,
    lang: crate::copy::Lang,
) -> Node {
    let error = screen.submit.error();
    let Some(preview) = &screen.code_preview else {
        let is_scanning = matches!(screen.qr_scan, QrScanState::Scanning { .. });
        let lookup_form = form(Form::CodeLookup, copy::join::LOOK_UP_ROOM_CODE.get(lang))
            .child(error_summary(error))
            .child(text_field(
                TextField {
                    field: Field::RoomCode,
                    label: copy::shell::ROOM_CODE.get(lang),
                    value: &screen.code,
                    kind: InputKind::Text,
                    autocomplete: "off",
                    hint: Some(copy::join::ROOM_CODE_HINT.get(lang)),
                },
                error,
            ))
            .child(actions(vec![
                submit_button(
                    copy::join::LOOK_UP_CODE.get(lang),
                    copy::join::LOOKING_UP.get(lang),
                    screen.submit.is_sending(),
                ),
                button(
                    copy::join::SCAN_QR_CODE.get(lang),
                    Some(Intent::OpenQrScanner),
                    ButtonKind::Secondary,
                    screen.submit.is_sending() || is_scanning,
                ),
            ]));
        let mut stack = el("div").class("stack").child(lookup_form);
        if let Some(scanner) = qr_scanner_panel(screen.qr_scan, lang) {
            stack = stack.child(scanner);
        }
        return stack.into();
    };
    el("div")
        .class("stack")
        .child(preview_panel(preview, offset_east_minutes, lang))
        .child(error_summary(error))
        .child(el("p").text(copy::join::HOST_APPROVES_EACH_PERSON.get(lang)))
        .child(actions(vec![
            button(
                copy::join::ASK_TO_JOIN.get(lang),
                Some(Intent::AskToJoin),
                ButtonKind::Primary,
                is_busy,
            ),
            button(
                copy::join::USE_ANOTHER_CODE.get(lang),
                Some(Intent::ClearCodeLookup),
                ButtonKind::Secondary,
                screen.submit.is_sending(),
            ),
        ]))
        .into()
}

#[cfg(test)]
mod i18n_tests {
    use super::*;
    use crate::{copy::Lang, state::Submit, wire::SessionView};

    #[test]
    fn the_join_screen_renders_in_spanish() {
        let mut model = Model::default();
        model.session = Remote::Ready(SessionView {
            google_enabled: false,
            csrf: "csrf".to_owned(),
            account: None,
            dev_sign_in: None,
            live_session_available: false,
        });
        let screen = JoinScreen {
            preview: None,
            token: None,
            code: String::new(),
            code_preview: None,
            operation: Remote::Ready("operation-1".to_owned()),
            submit: Submit::Idle,
            after_hold: None,
            requested: None,
            qr_scan: QrScanState::Closed,
        };
        let text = join(&screen, &model, Lang::Es).text_content();
        assert!(text.contains("Unirse a una mesa"));
        assert!(text.contains("Inicia sesión para usar un código de sala"));
        assert!(!text.contains("Join a table"));
        assert!(!text.contains("Sign in to use a room code"));
    }
}

//! Staff two-step pages (`planning/staff-access.md` section 7): setting up the authenticator from
//! the emailed link, the second step of each sign-in session, and (in the console) the read-only
//! Staff list. The server decides every refusal; the page shows it.

use super::{AdminScreen, Effect, Field, FocusTarget, Form, Model, Remote, Screen, Submit};
use crate::{
    api::{ApiCall, Reply},
    route::{AdminRoute, Route},
    wire::{StaffCodeRequest, StaffConfirmRequest, StaffEnrolmentRequest, StaffEnrolmentView},
};

/// The set-up page of `/app/staff/enrol#token=...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffEnrolScreen {
    /// The link's token, removed from the address once read.
    pub token: Option<String>,
    pub secret: Remote<StaffEnrolmentView>,
    pub code: String,
    pub submit: Submit,
    /// The first code was accepted.
    pub is_done: bool,
}

/// The second step of this sign-in, asked before any console page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondStepForm {
    pub code: String,
    pub submit: Submit,
    /// The console page asked for.
    pub then: AdminRoute,
}

impl Model {
    pub(super) fn enter_staff_enrol(&mut self, token: Option<String>) -> Vec<Effect> {
        let call = token
            .clone()
            .map(|token| ApiCall::StaffReveal(StaffEnrolmentRequest { token }));
        self.screen = Screen::StaffEnrol(StaffEnrolScreen {
            secret: if call.is_some() {
                Remote::Loading
            } else {
                Remote::Failed(crate::wire::ApiError::refused(
                    crate::wire::Refusal::StaffLinkInvalid,
                ))
            },
            token,
            code: String::new(),
            submit: Submit::Idle,
            is_done: false,
        });
        call.into_iter().map(|call| self.api(call)).collect()
    }

    pub(super) fn enter_second_step(&mut self, then: AdminRoute) {
        self.screen = Screen::SecondStep(SecondStepForm {
            code: String::new(),
            submit: Submit::Idle,
            then,
        });
    }

    pub(super) fn edit_staff(&mut self, field: Field, value: &str) -> bool {
        let slot = match (&mut self.screen, field) {
            (Screen::StaffEnrol(screen), Field::StaffCode) if !screen.submit.is_sending() => {
                &mut screen.code
            }
            (Screen::SecondStep(form), Field::StaffCode) if !form.submit.is_sending() => {
                &mut form.code
            }
            _ => return false,
        };
        value.clone_into(slot);
        true
    }

    pub(super) fn submit_staff(&mut self, form: Form) -> Vec<Effect> {
        let call = match (&mut self.screen, form) {
            (Screen::StaffEnrol(screen), Form::StaffConfirm) => {
                let Some(token) = screen.token.clone() else {
                    return Vec::new();
                };
                if screen.submit.is_sending() || screen.secret.ready().is_none() {
                    return Vec::new();
                }
                screen.submit = Submit::Sending;
                ApiCall::StaffConfirm(StaffConfirmRequest {
                    token,
                    code: screen.code.trim().to_owned(),
                })
            }
            (Screen::SecondStep(form), Form::StaffSecondStep) => {
                if form.submit.is_sending() {
                    return Vec::new();
                }
                form.submit = Submit::Sending;
                ApiCall::StaffSecondStep(StaffCodeRequest {
                    code: form.code.trim().to_owned(),
                })
            }
            _ => return Vec::new(),
        };
        vec![self.api(call)]
    }

    pub(super) fn staff_reply(&mut self, reply: Reply) -> Vec<Effect> {
        match (reply, &mut self.screen) {
            (Reply::StaffEnrolment(result), Screen::StaffEnrol(screen)) => {
                screen.secret = Remote::from_result(result);
                Vec::new()
            }
            (Reply::StaffAccepted(result), Screen::StaffEnrol(screen)) => match result {
                Ok(_) => {
                    screen.submit = Submit::Idle;
                    screen.is_done = true;
                    Vec::new()
                }
                Err(error) => {
                    screen.submit = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::StaffAccepted(result), Screen::SecondStep(form)) => match result {
                Ok(_) => {
                    // The session now carries the second step: read it again, then open the page.
                    self.route = Route::Admin(form.then.clone());
                    self.screen = Screen::Booting;
                    vec![self.api(ApiCall::Session)]
                }
                Err(error) => {
                    form.submit = Submit::Refused(error);
                    form.code.clear();
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::StaffList(result), Screen::Admin(AdminScreen::Staff(view))) => {
                *view = Remote::from_result(result);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

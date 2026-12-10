//! The free-play landing page and the sign-up, verification, sign-in and reset screens.

use super::{
    ButtonKind, InputKind, TextField, button, checkbox, error_summary, failed, form, form_page,
    heading, link, submit_button, text_field,
};
use crate::{
    copy::{self, AuthText, Lang},
    node::{Node, el},
    route::Route,
    state::{
        Field, ForgotForm, Form, Intent, Model, Remote, ResetForm, SignInForm, SignUpForm,
        VerifyConfirm, VerifyPending,
    },
    wire::VerifyOutcome,
};

pub(super) fn landing() -> Node {
    el("div")
        .class("landing")
        .child(
            el("section")
                .class("hero")
                .attr("aria-labelledby", "landing-title")
                .child(
                    el("img")
                        .class("hero-art")
                        .attr("src", "/app/assets/landing.webp")
                        .attr("alt", "")
                        .attr("width", "1600")
                        .attr("height", "900"),
                )
                .child(el("div").class("hero-scrim"))
                .child(
                    el("div")
                        .class("hero-inner")
                        .child(el("p").class("subtitle-who").text("Your Storyteller"))
                        .child(
                            heading("Get $10 of free play")
                                .attr("id", "landing-title")
                                .class("subtitle-line"),
                        )
                        .child(
                            el("span")
                                .class("subtitle-rule")
                                .attr("aria-hidden", "true"),
                        )
                        .child(el("p").class("hero-lede").text(
                            "Create a free account and verify your email, and we add $10 of play \
                             credit for your table. No card needed.",
                        ))
                        .child(
                            el("ul")
                                .class("choices-cta")
                                .child(el("li").child(link(
                                    "Create a free account",
                                    Route::SignUp,
                                    "choice-cta is-lit",
                                )))
                                .child(el("li").child(link(
                                    "I already have an account",
                                    Route::SignIn,
                                    "choice-cta",
                                ))),
                        )
                        .child(el("p").class("hero-fine").child(link(
                            "Invited to a table? Enter a room code",
                            Route::Join { token: None },
                            "hero-link",
                        ))),
                ),
        )
        .child(
            el("section")
                .class("page trial-steps")
                .attr("aria-labelledby", "trial-steps-title")
                .child(
                    el("h2")
                        .attr("id", "trial-steps-title")
                        .text("How the free play works"),
                )
                .child(
                    el("ol")
                        .class("steps")
                        .child(step(
                            "Create your account",
                            concat!(
                                "An email address and a password. Only the host of a table needs ",
                                "one to pay; invited players never do.",
                            ),
                        ))
                        .child(step(
                            "Verify your email",
                            "Open the link we send. That is when the $10 arrives, once per person.",
                        ))
                        .child(step(
                            "Set a pace and play",
                            concat!(
                                "Choose how much the table may spend in an hour. Free credit is ",
                                "spent first, and an empty balance never deletes your story.",
                            ),
                        )),
                )
                .child(el("p").class("fine").text(
                    "Free play credit has no cash value and cannot be refunded or transferred.",
                )),
        )
        .into()
}

fn step(title: &str, body: &str) -> Node {
    el("li")
        .class("step")
        .child(el("h3").text(title))
        .child(el("p").text(body))
        .into()
}

pub(super) fn sign_up(form_state: &SignUpForm, model: &Model) -> Node {
    let lang = model.language;
    let t = |text: AuthText| copy::auth(lang, text);
    let error = form_state.submit.error();
    let body = match &form_state.operation {
        Remote::Failed(error) => failed(*error),
        Remote::Loading | Remote::Ready(_) => form(Form::SignUp, t(AuthText::SignUpTitle))
            .child(error_summary(error))
            .child(text_field(
                TextField {
                    field: Field::Email,
                    label: t(AuthText::EmailLabel),
                    value: &form_state.email,
                    kind: InputKind::Email,
                    autocomplete: "email",
                    hint: Some(t(AuthText::EmailHintSignUp)),
                },
                error,
            ))
            .child(text_field(
                TextField {
                    field: Field::Password,
                    label: t(AuthText::PasswordLabel),
                    value: &form_state.password,
                    kind: InputKind::Password,
                    autocomplete: "new-password",
                    hint: Some(copy::auth(lang, AuthText::PasswordHint)),
                },
                error,
            ))
            .child(checkbox(
                Field::IsAdult,
                t(AuthText::AdultCheck),
                form_state.is_adult,
                error,
            ))
            .child(terms_checkbox(form_state.accepts_terms, error, lang))
            .child(submit_button(
                t(AuthText::CreateAccount),
                t(AuthText::CreatingAccount),
                form_state.submit.is_sending() || form_state.operation.ready().is_none(),
            ))
            .into(),
    };
    let mut section =
        form_page(t(AuthText::SignUpTitle), Some(t(AuthText::SignUpLede))).child(body);
    if super::google::enabled(model) {
        section = section.child(
            super::google::form(model, "sign_up", lang)
                .child(super::google::hidden(
                    "is_adult",
                    if form_state.is_adult { "true" } else { "false" },
                ))
                .child(super::google::hidden(
                    "is_us_resident",
                    if form_state.is_adult { "true" } else { "false" },
                ))
                .child(super::google::hidden(
                    "accepts_terms",
                    if form_state.accepts_terms {
                        "true"
                    } else {
                        "false"
                    },
                ))
                .child(super::google::hidden(
                    "terms_version",
                    crate::wire::CURRENT_TERMS_VERSION,
                ))
                .child(super::google::button(
                    !form_state.is_adult || !form_state.accepts_terms,
                    lang,
                )),
        );
    }
    section
        .child(
            el("p")
                .class("aside")
                .text(t(AuthText::HaveAccount))
                .child(link(t(AuthText::SignIn), Route::SignIn, "")),
        )
        .into()
}

/// The terms and privacy pages in the language of the screen (the public site has es, de and fr
/// copies under their language prefix).
fn legal_path(lang: Lang, page: &str) -> String {
    if lang == Lang::En {
        format!("/legal/{page}/")
    } else {
        format!("/{}/legal/{page}/", lang.code())
    }
}

fn terms_checkbox(is_checked: bool, error: Option<crate::wire::ApiError>, lang: Lang) -> Node {
    let t = |text: AuthText| copy::auth(lang, text);
    let base = checkbox(
        Field::AcceptsTerms,
        t(AuthText::TermsCheck),
        is_checked,
        error,
    );
    el("div")
        .class("terms")
        .child(base)
        .child(
            el("p")
                .class("hint")
                .text(t(AuthText::ReadThe))
                .child(
                    el("a")
                        .attr("href", legal_path(lang, "terms"))
                        .text(t(AuthText::TermsLink)),
                )
                .text(t(AuthText::AndThe))
                .child(
                    el("a")
                        .attr("href", legal_path(lang, "privacy"))
                        .text(t(AuthText::PrivacyLink)),
                )
                .text(t(AuthText::TermsDrafts)),
        )
        .into()
}

pub(super) fn sign_in(form_state: &SignInForm, model: &Model) -> Node {
    let lang = model.language;
    let t = |text: AuthText| copy::auth(lang, text);
    let error = form_state.submit.error();
    let mut section = form_page(t(AuthText::SignIn), None).child(
        form(Form::SignIn, t(AuthText::SignIn))
            .child(error_summary(error))
            .child(text_field(
                TextField {
                    field: Field::Email,
                    label: t(AuthText::EmailLabel),
                    value: &form_state.email,
                    kind: InputKind::Email,
                    autocomplete: "email",
                    hint: None,
                },
                error,
            ))
            .child(text_field(
                TextField {
                    field: Field::Password,
                    label: t(AuthText::PasswordLabel),
                    value: &form_state.password,
                    kind: InputKind::Password,
                    autocomplete: "current-password",
                    hint: None,
                },
                error,
            ))
            .child(submit_button(
                t(AuthText::SignIn),
                t(AuthText::SigningIn),
                form_state.submit.is_sending(),
            ))
            .child(el("p").class("aside").child(link(
                t(AuthText::ForgotLink),
                Route::ForgotPassword,
                "",
            ))),
    );
    if super::google::enabled(model) {
        section = section.child(
            super::google::form(model, "sign_in", lang).child(super::google::button(false, lang)),
        );
    }
    if !form_state.dev_sign_in.is_empty() {
        let choices = form_state
            .dev_sign_in
            .iter()
            .enumerate()
            .map(|(index, account)| {
                button(
                    &format!("Development: sign in as {}", account.label),
                    Some(Intent::UseDevSignIn(index)),
                    ButtonKind::Quiet,
                    form_state.selected_dev_sign_in == Some(index),
                )
            });
        section = section.child(
            el("div")
                .class("dev-sign-in")
                .attr("aria-label", "Development sign-in choices")
                .children(choices.collect::<Vec<Node>>()),
        );
    }
    section
        .child(
            el("p")
                .class("aside")
                .text(t(AuthText::NewHere))
                .child(link(t(AuthText::CreateFreeAccount), Route::SignUp, "")),
        )
        .into()
}

pub(super) fn verify_pending(screen: &VerifyPending, model: &Model) -> Node {
    let lang = model.language;
    let t = |text: AuthText| copy::auth(lang, text);
    let account = model.account();
    if account.is_some_and(|account| account.is_verified) {
        return form_page(
            t(AuthText::VerifiedTitle),
            Some(t(AuthText::VerifiedCredit)),
        )
        .child(el("p").class("actions").child(link(
            t(AuthText::GoDashboard),
            Route::Dashboard,
            "btn btn-gilt",
        )))
        .into();
    }
    let sent = match &screen.sent_to {
        Some(address) => copy::sent_to(lang, address),
        None => t(AuthText::SentUnknown).to_owned(),
    };
    let mut section =
        form_page(t(AuthText::CheckEmail), Some(&sent)).child(error_summary(screen.resend.error()));
    if model
        .session
        .ready()
        .is_some_and(|session| session.dev_sign_in.is_some())
        && screen.sent_to.is_some()
    {
        section = section.child(el("p").class("actions").child(button(
            "Open verification link (dev outbox)",
            Some(Intent::OpenDevVerifyLink),
            ButtonKind::Primary,
            screen.resend.is_sending(),
        )));
    }
    section = if account.is_some() {
        if screen.is_resent {
            section.child(super::status_line(t(AuthText::NewLinkOnWay)))
        } else {
            section.child(
                el("p")
                    .class("aside")
                    .text(t(AuthText::NothingArrived))
                    .child(button(
                        if screen.resend.is_sending() {
                            t(AuthText::SendingNewLink)
                        } else {
                            t(AuthText::SendNewLink)
                        },
                        Some(Intent::ResendVerification),
                        ButtonKind::Quiet,
                        screen.resend.is_sending(),
                    )),
            )
        }
    } else {
        section.child(
            el("p")
                .class("aside")
                .text(t(AuthText::NothingArrived))
                .child(link(t(AuthText::SignInWord), Route::SignIn, ""))
                .text(t(AuthText::AskNewLinkTail)),
        )
    };
    section.into()
}

pub(super) fn verify_confirm(screen: &VerifyConfirm, model: &Model) -> Node {
    let lang = model.language;
    let t = |text: AuthText| copy::auth(lang, text);
    let next = if model.account().is_some() {
        link(t(AuthText::GoDashboard), Route::Dashboard, "btn btn-gilt")
    } else {
        link(t(AuthText::SignIn), Route::SignIn, "btn btn-gilt")
    };
    match screen.outcome {
        Some(VerifyOutcome::Verified) => {
            form_page(t(AuthText::VerifiedTitle), Some(t(AuthText::VerifyReady)))
                .child(el("p").class("actions").child(next))
                .into()
        }
        Some(VerifyOutcome::AlreadyVerified) => form_page(
            t(AuthText::AlreadyVerifiedTitle),
            Some(t(AuthText::NothingMore)),
        )
        .child(el("p").class("actions").child(next))
        .into(),
        Some(VerifyOutcome::InvalidLink) => form_page(
            t(AuthText::LinkExpiredTitle),
            Some(t(AuthText::LinkExpiredLede)),
        )
        .child(el("p").class("actions").child(next))
        .into(),
        None => form_page(t(AuthText::VerifyTitle), Some(t(AuthText::VerifyLede)))
            .child(
                form(Form::VerifyEmail, t(AuthText::VerifyTitle))
                    .child(error_summary(screen.submit.error()))
                    .child(text_field(
                        TextField {
                            field: crate::state::Field::Password,
                            label: t(AuthText::NewPassword),
                            value: &screen.password,
                            kind: InputKind::Password,
                            autocomplete: "new-password",
                            hint: Some(copy::auth(lang, AuthText::PasswordHint)),
                        },
                        screen.submit.error(),
                    ))
                    .child(text_field(
                        TextField {
                            field: crate::state::Field::Confirmation,
                            label: t(AuthText::NewPasswordAgain),
                            value: &screen.confirmation,
                            kind: InputKind::Password,
                            autocomplete: "new-password",
                            hint: None,
                        },
                        screen.submit.error(),
                    ))
                    .child(submit_button(
                        t(AuthText::VerifyMyEmail),
                        t(AuthText::Verifying),
                        screen.submit.is_sending(),
                    )),
            )
            .into(),
    }
}

pub(super) fn forgot(form_state: &ForgotForm, lang: Lang) -> Node {
    let t = |text: AuthText| copy::auth(lang, text);
    if form_state.is_sent {
        return form_page(t(AuthText::CheckEmail), Some(t(AuthText::ForgotSentLede)))
            .child(el("p").class("actions").child(link(
                t(AuthText::BackToSignIn),
                Route::SignIn,
                "btn btn-outline",
            )))
            .into();
    }
    let error = form_state.submit.error();
    form_page(t(AuthText::ResetTitle), Some(t(AuthText::ResetLede)))
        .child(
            form(Form::Forgot, t(AuthText::ResetTitle))
                .child(error_summary(error))
                .child(text_field(
                    TextField {
                        field: Field::Email,
                        label: t(AuthText::EmailLabel),
                        value: &form_state.email,
                        kind: InputKind::Email,
                        autocomplete: "email",
                        hint: None,
                    },
                    error,
                ))
                .child(submit_button(
                    t(AuthText::EmailMeLink),
                    t(AuthText::Sending),
                    form_state.submit.is_sending(),
                )),
        )
        .into()
}

pub(super) fn reset(form_state: &ResetForm, lang: Lang) -> Node {
    let t = |text: AuthText| copy::auth(lang, text);
    if form_state.token.is_none() {
        return form_page(
            t(AuthText::ResetExpiredTitle),
            Some(t(AuthText::ResetExpiredLede)),
        )
        .child(el("p").class("actions").child(link(
            t(AuthText::AskNewLink),
            Route::ForgotPassword,
            "btn btn-gilt",
        )))
        .into();
    }
    let error = form_state.submit.error();
    form_page(
        t(AuthText::ChoosePasswordTitle),
        Some(t(AuthText::ChoosePasswordLede)),
    )
    .child(
        form(Form::Reset, t(AuthText::ChoosePasswordTitle))
            .child(error_summary(error))
            .child(text_field(
                TextField {
                    field: Field::Password,
                    label: t(AuthText::NewPassword),
                    value: &form_state.password,
                    kind: InputKind::Password,
                    autocomplete: "new-password",
                    hint: Some(copy::auth(lang, AuthText::PasswordHint)),
                },
                error,
            ))
            .child(text_field(
                TextField {
                    field: Field::Confirmation,
                    label: t(AuthText::NewPasswordAgain),
                    value: &form_state.confirmation,
                    kind: InputKind::Password,
                    autocomplete: "new-password",
                    hint: None,
                },
                error,
            ))
            .child(submit_button(
                t(AuthText::SaveNewPassword),
                t(AuthText::Saving),
                form_state.submit.is_sending(),
            )),
    )
    .into()
}

pub(super) fn signed_out(lang: Lang) -> Node {
    let t = |text: AuthText| copy::auth(lang, text);
    form_page(
        t(AuthText::SignedOutTitle),
        Some(t(AuthText::SignedOutLede)),
    )
    .child(
        el("p")
            .class("actions")
            .child(link(
                t(AuthText::SignInAgain),
                Route::SignIn,
                "btn btn-gilt",
            ))
            .child(
                el("a")
                    .class("btn btn-outline")
                    .attr("href", "/")
                    .text(t(AuthText::BackToSite)),
            ),
    )
    .into()
}

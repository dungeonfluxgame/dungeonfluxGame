//! The customer account screen: profile, sign-in methods, security, choices, data and closing.

use super::submit_control;
use crate::view::{
    ButtonKind, InputKind, TextField, button, checkbox, error_summary, fact, facts, failed, form,
    note_line, page_wide, remote, status_line, text_field,
};
use crate::{
    copy, money,
    node::{Element, Node, el},
    state::{Field, Form, Intent, Model, Remote, SettingsScreen},
    wire::{ApiError, Refusal, SettingsView},
};

pub(in crate::view) fn settings(
    screen: &SettingsScreen,
    model: &Model,
    lang: crate::copy::Lang,
) -> Node {
    page_wide(copy::shell::ACCOUNT.get(lang), None)
        .child(remote(
            &screen.settings,
            copy::settings::LOADING_SETTINGS.get(lang),
            |settings| settings_content(screen, settings, model, lang),
        ))
        .into()
}

/// One page for the account, one row per subject: what the row is about on the left, what you can
/// do on the right (stacked on a phone). Sign-in and security come first, so on a phone they are
/// not buried under preferences; the profile and choices follow, then the numbers, and closing the
/// account last.
fn settings_content(
    screen: &SettingsScreen,
    settings: &SettingsView,
    model: &Model,
    lang: crate::copy::Lang,
) -> Node {
    let has_password = settings
        .sign_in_methods
        .contains(&crate::wire::SignInMethod::Password);
    let mut rows = el("div")
        .class("settings")
        .child(sign_in_methods(settings, model, lang));
    if has_password {
        rows = rows.child(password_section(screen, lang));
    }
    rows = rows.child(devices_section(
        screen,
        settings,
        model.offset_east_minutes,
        lang,
    ));
    if has_password {
        rows = rows.child(email_section(screen, lang));
    }
    rows.child(profile_section(
        screen,
        settings,
        model.offset_east_minutes,
        lang,
    ))
    .child(preferences_section(screen, lang))
    .child(export_section(screen, settings, lang))
    .child(tokens_section(lang))
    .child(stats_section(screen, lang))
    .child(close_section(screen, settings, lang))
    .into()
}

/// One row of the account page: its title and an optional sentence about it, then `body`.
fn settings_section(
    class: &str,
    id: &str,
    title: &str,
    intro: Option<&str>,
    body: Element,
) -> Element {
    let mut about = el("div")
        .class("settings-about")
        .child(el("h2").attr("id", id.to_owned()).text(title));
    if let Some(intro) = intro {
        about = about.child(el("p").text(intro));
    }
    el("section")
        .class(class)
        .attr("aria-labelledby", id.to_owned())
        .child(about)
        .child(body)
}

fn settings_body() -> Element {
    el("div").class("settings-body")
}

/// A row's save button. The account page has a save in most rows, so none of them is gilt: no one
/// of them is the page's main action.
fn save_button(label: &str, sending_label: &str, is_sending: bool) -> Node {
    button(
        if is_sending { sending_label } else { label },
        None,
        ButtonKind::Secondary,
        is_sending,
    )
}

fn tokens_section(lang: crate::copy::Lang) -> Element {
    settings_section(
        "settings-section",
        "tokens-title",
        copy::settings::TOKENS_TITLE.get(lang),
        Some(copy::settings::TOKENS_INTRO.get(lang)),
        settings_body().child(crate::view::link(
            copy::settings::MANAGE_TOKENS.get(lang),
            crate::route::Route::DeveloperTokens,
            "btn btn-outline",
        )),
    )
}

/// The sign-in methods in plain words; the account is never described by a method it lacks.
fn sign_in_method_names(settings: &SettingsView, lang: crate::copy::Lang) -> String {
    if settings.sign_in_methods.is_empty() {
        return copy::settings::PASSWORD_METHOD.get(lang).to_owned();
    }
    settings
        .sign_in_methods
        .iter()
        .map(|method| match method {
            crate::wire::SignInMethod::Password => copy::settings::PASSWORD_METHOD.get(lang),
            crate::wire::SignInMethod::Google => "Google",
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Who the account is. Consent records and a normal account state are not listed unless there is
/// something to say, so a calm account shows no "Not recorded" rows.
fn account_facts(settings: &SettingsView, offset: i32, lang: crate::copy::Lang) -> Node {
    use copy::settings as words;
    let mut rows = vec![fact(words::EMAIL_ADDRESS.get(lang), settings.email.clone())];
    if settings.created_at_ms != 0 {
        rows.push(fact(
            words::ACCOUNT_CREATED.get(lang),
            money::date_time_in(lang, settings.created_at_ms, offset),
        ));
    }
    rows.push(fact(
        words::EMAIL_VERIFIED.get(lang),
        if settings.is_verified {
            words::YES.get(lang)
        } else {
            words::NOT_YET.get(lang)
        },
    ));
    match (
        settings.terms_version.as_deref(),
        settings.terms_accepted_at_ms,
    ) {
        (Some(version), Some(at)) => rows.push(fact(
            words::TERMS_ACCEPTED.get(lang),
            format!("{version}, {}", money::date_time_in(lang, at, offset)),
        )),
        (Some(version), None) => rows.push(fact(words::TERMS_ACCEPTED.get(lang), version)),
        _ => {}
    }
    if let Some(at) = settings.adult_attested_at_ms {
        rows.push(fact(
            words::ADULT_CONFIRMED.get(lang),
            money::date_time_in(lang, at, offset),
        ));
    }
    if settings.closure_state == crate::wire::ClosureState::Closing {
        rows.push(fact(
            words::ACCOUNT_STATE.get(lang),
            words::CLOSING.get(lang),
        ));
    }
    facts(rows)
}

fn sign_in_methods(settings: &SettingsView, model: &Model, lang: crate::copy::Lang) -> Element {
    use crate::view::google;
    use crate::wire::SignInMethod;
    use copy::settings as words;
    let linked = settings.sign_in_methods.contains(&SignInMethod::Google);
    let password = settings.sign_in_methods.contains(&SignInMethod::Password);
    let mut section = settings_body().child(facts(vec![fact(
        words::SIGN_IN_WITH.get(lang),
        sign_in_method_names(settings, lang),
    )]));
    if linked {
        section = section.child(el("p").text(words::GOOGLE_LINKED.get(lang)));
        if google::enabled(model) {
            section = section.child(
                google::form(model, "reauthenticate", lang)
                    .child(el("p").text(words::GOOGLE_REAUTHENTICATE.get(lang)))
                    .child(google::button(false, lang)),
            );
        }
        if password {
            section = section.child(
                el("details")
                    .class("reveal")
                    .child(
                        el("summary")
                            .class("btn btn-outline")
                            .text(words::UNLINK_GOOGLE.get(lang)),
                    )
                    .child(
                        el("form")
                            .class("form google-form")
                            .attr("method", "post")
                            .attr("action", "/app/api/oauth/google/unlink")
                            .attr("data-df-oauth", "google")
                            .attr("aria-label", words::UNLINK_GOOGLE.get(lang))
                            .child(google::hidden("csrf", model.csrf()))
                            .child(google::password("google-unlink-password", lang))
                            .child(
                                el("button")
                                    .class("btn btn-danger")
                                    .attr("type", "submit")
                                    .text(words::UNLINK_GOOGLE.get(lang)),
                            ),
                    ),
            );
        } else {
            section = section.child(el("p").text(words::GOOGLE_ONLY_METHOD.get(lang)));
        }
    } else if google::enabled(model) && password {
        section = section.child(
            el("details")
                .class("reveal")
                .child(
                    el("summary")
                        .class("btn btn-outline")
                        .text(words::LINK_GOOGLE.get(lang)),
                )
                .child(
                    google::form(model, "link", lang)
                        .child(el("p").text(words::LINK_GOOGLE_EXPLAINED.get(lang)))
                        .child(google::password("google-link-password", lang))
                        .child(google::button(false, lang)),
                ),
        );
    }
    settings_section(
        "settings-section",
        "sign-in-methods-title",
        words::SIGN_IN_TITLE.get(lang),
        None,
        section,
    )
}

fn form_section(
    id: &str,
    title: &str,
    intro: &str,
    success: Option<&str>,
    form_node: Node,
) -> Element {
    let mut body = settings_body();
    if let Some(success) = success {
        body = body.child(status_line(success));
    }
    settings_section(
        "settings-section",
        id,
        title,
        Some(intro),
        body.child(form_node),
    )
}

fn email_section(screen: &SettingsScreen, lang: crate::copy::Lang) -> Element {
    use copy::settings as words;
    form_section(
        "email-title",
        words::EMAIL_TITLE.get(lang),
        words::EMAIL_INTRO.get(lang),
        screen
            .is_email_change_sent
            .then_some(words::EMAIL_SENT.get(lang)),
        form(Form::ChangeEmail, words::EMAIL_TITLE.get(lang))
            .child(error_summary(screen.email_change.error()))
            .child(text_field(
                TextField {
                    field: Field::NewEmail,
                    label: words::NEW_EMAIL.get(lang),
                    value: &screen.new_email,
                    kind: InputKind::Email,
                    autocomplete: "email",
                    hint: None,
                },
                screen.email_change.error(),
            ))
            .child(text_field(
                TextField {
                    field: Field::EmailPassword,
                    label: words::YOUR_PASSWORD.get(lang),
                    value: &screen.email_password,
                    kind: InputKind::Password,
                    autocomplete: "current-password",
                    hint: Some(words::EMAIL_PASSWORD_HINT.get(lang)),
                },
                screen.email_change.error(),
            ))
            .child(save_button(
                words::SEND_CONFIRMATION.get(lang),
                words::SENDING_CONFIRMATION.get(lang),
                screen.email_change.is_sending(),
            ))
            .into(),
    )
}

fn password_section(screen: &SettingsScreen, lang: crate::copy::Lang) -> Element {
    use copy::settings as words;
    form_section(
        "password-title",
        words::PASSWORD_TITLE.get(lang),
        words::PASSWORD_INTRO.get(lang),
        screen
            .is_password_changed
            .then_some(words::PASSWORD_CHANGED.get(lang)),
        form(Form::ChangePassword, words::PASSWORD_TITLE.get(lang))
            .child(error_summary(screen.password_change.error()))
            .child(text_field(
                TextField {
                    field: Field::CurrentPassword,
                    label: words::CURRENT_PASSWORD.get(lang),
                    value: &screen.current_password,
                    kind: InputKind::Password,
                    autocomplete: "current-password",
                    hint: None,
                },
                screen.password_change.error(),
            ))
            .child(text_field(
                TextField {
                    field: Field::Password,
                    label: words::NEW_PASSWORD.get(lang),
                    value: &screen.new_password,
                    kind: InputKind::Password,
                    autocomplete: "new-password",
                    hint: Some(words::NEW_PASSWORD_HINT.get(lang)),
                },
                screen.password_change.error(),
            ))
            .child(text_field(
                TextField {
                    field: Field::Confirmation,
                    label: words::NEW_PASSWORD_AGAIN.get(lang),
                    value: &screen.new_confirmation,
                    kind: InputKind::Password,
                    autocomplete: "new-password",
                    hint: None,
                },
                screen.password_change.error(),
            ))
            .child(save_button(
                words::PASSWORD_TITLE.get(lang),
                words::CHANGING_PASSWORD.get(lang),
                screen.password_change.is_sending(),
            ))
            .into(),
    )
}

fn preferences_section(screen: &SettingsScreen, lang: crate::copy::Lang) -> Element {
    use copy::settings as words;
    form_section(
        "preferences-title",
        words::EMAIL_CHOICES_TITLE.get(lang),
        words::EMAIL_CHOICES_INTRO.get(lang),
        screen
            .is_preferences_saved
            .then_some(words::EMAIL_CHOICES_SAVED.get(lang)),
        form(Form::Preferences, words::EMAIL_CHOICES_TITLE.get(lang))
            .child(error_summary(screen.preferences.error()))
            .child(checkbox(
                Field::ProductNews,
                words::PRODUCT_NEWS.get(lang),
                screen.product_news,
                screen.preferences.error(),
            ))
            .child(checkbox(
                Field::SessionReminders,
                words::SESSION_REMINDERS.get(lang),
                screen.session_reminders,
                screen.preferences.error(),
            ))
            .child(save_button(
                words::SAVE_EMAIL_CHOICES.get(lang),
                words::SAVING_EMAIL_CHOICES.get(lang),
                screen.preferences.is_sending(),
            ))
            .into(),
    )
}

/// The account-data download in its three states: nothing asked for (ask), being prepared (say so;
/// the page checks by itself, with "Check again" once it has stopped), ready (re-prove, then save).
/// None of them is dressed as a completed action: they are notes, not successes.
fn export_section(
    screen: &SettingsScreen,
    settings: &SettingsView,
    lang: crate::copy::Lang,
) -> Element {
    use crate::state::ExportDownload;
    use crate::wire::ExportStatus;
    use copy::settings as words;
    let status = screen
        .export_view
        .as_ref()
        .map_or(ExportStatus::NotRequested, |view| view.status);
    let export_row = |body: Element| {
        settings_section(
            "settings-section",
            "export-title",
            words::EXPORT_TITLE.get(lang),
            Some(words::EXPORT_INTRO.get(lang)),
            body,
        )
    };
    let mut section = settings_body();
    if status == ExportStatus::Requested {
        if screen.export_check_failed {
            section = section.child(note_line(words::EXPORT_CHECK_FAILED.get(lang)));
        } else if screen.export_check_pending {
            section = section.child(note_line(words::EXPORT_PREPARING.get(lang)));
        } else {
            section = section.child(note_line(words::EXPORT_PREPARING_STOPPED.get(lang)));
        }
        if !screen.export_check_pending {
            section = section.child(el("div").class("actions").child(button(
                copy::shell::CHECK_AGAIN.get(lang),
                Some(Intent::Retry),
                ButtonKind::Secondary,
                false,
            )));
        }
        return export_row(section);
    }
    let password_check: Node = if settings
        .sign_in_methods
        .contains(&crate::wire::SignInMethod::Password)
    {
        text_field(
            TextField {
                field: Field::ExportPassword,
                label: words::YOUR_PASSWORD.get(lang),
                value: &screen.export_password,
                kind: InputKind::Password,
                autocomplete: "current-password",
                hint: None,
            },
            screen.export.error(),
        )
    } else {
        el("p").text(words::GOOGLE_FIRST.get(lang)).into()
    };
    let (kind, note, action, sending) = if status == ExportStatus::Ready {
        (
            Form::ExportDownload,
            words::EXPORT_READY.get(lang),
            words::EXPORT_TITLE.get(lang),
            words::PREPARING_FILE.get(lang),
        )
    } else {
        (
            Form::Export,
            words::EXPORT_NOT_REQUESTED.get(lang),
            words::REQUEST_DOWNLOAD.get(lang),
            words::REQUESTING_DOWNLOAD.get(lang),
        )
    };
    let mut download = form(kind, words::EXPORT_TITLE.get(lang))
        .child(error_summary(screen.export.error()))
        .child(password_check)
        .child(save_button(action, sending, screen.export.is_sending()));
    match screen.export_download {
        ExportDownload::Triggered => {
            download = download.child(note_line(words::EXPORT_DOWNLOAD_TRIGGERED.get(lang)));
        }
        ExportDownload::Refused => {
            download = download.child(
                el("p")
                    .class("field-error")
                    .attr("role", "alert")
                    .text(words::EXPORT_DOWNLOAD_REFUSED.get(lang)),
            );
        }
        ExportDownload::Idle | ExportDownload::Waiting => {}
    }
    export_row(section.child(note_line(note)).child(download))
}

fn profile_section(
    screen: &SettingsScreen,
    settings: &SettingsView,
    offset: i32,
    lang: crate::copy::Lang,
) -> Element {
    use copy::settings as words;
    let mut profile = settings_body().child(account_facts(settings, offset, lang));
    if screen.is_profile_saved {
        profile = profile.child(status_line(words::NAME_SAVED.get(lang)));
    }
    let profile = profile.child(
        form(Form::Profile, words::PROFILE_TITLE.get(lang))
            .child(error_summary(screen.profile.error()))
            .child(text_field(
                TextField {
                    field: Field::DisplayName,
                    label: words::DISPLAY_NAME.get(lang),
                    value: &screen.display_name,
                    kind: InputKind::Text,
                    autocomplete: "nickname",
                    hint: Some(words::DISPLAY_NAME_HINT.get(lang)),
                },
                screen.profile.error(),
            ))
            .child(submit_control(
                ButtonKind::Secondary,
                &screen.profile_operation,
                words::SAVE_DISPLAY_NAME.get(lang),
                words::SAVING_DISPLAY_NAME.get(lang),
                screen.profile.is_sending(),
            )),
    );
    settings_section(
        "settings-section",
        "profile-title",
        words::PROFILE_TITLE.get(lang),
        Some(words::PROFILE_INTRO.get(lang)),
        profile,
    )
}

fn devices_section(
    screen: &SettingsScreen,
    settings: &SettingsView,
    offset_east_minutes: i32,
    lang: crate::copy::Lang,
) -> Element {
    use copy::settings as words;
    let others = settings
        .sessions
        .iter()
        .filter(|device| !device.is_current)
        .count();
    let rows =
        settings.sessions.iter().map(|device| {
            let mut title = el("span")
                .class("row-title")
                .text(words::device_name(lang, device.device));
            if device.is_current {
                title = title.text(" ").child(
                    el("span")
                        .class("pill pill-ok")
                        .text(words::THIS_DEVICE.get(lang)),
                );
            }
            let sign_out_label = words::SIGN_OUT_THIS_DEVICE.get(lang);
            el("li")
                .child(
                    el("div").class("row-main").child(title).child(
                        el("span")
                            .class("row-meta")
                            .text(words::signed_in_last_seen(
                                lang,
                                &money::date_time_in(
                                    lang,
                                    device.signed_in_at_ms,
                                    offset_east_minutes,
                                ),
                                &money::date_time_in(
                                    lang,
                                    device.last_seen_at_ms,
                                    offset_east_minutes,
                                ),
                            )),
                    ),
                )
                .child(el("div").class("row-actions").child(button(
                    sign_out_label,
                    Some(Intent::RevokeSession {
                        session_id: device.session_id.clone(),
                    }),
                    ButtonKind::Destructive,
                    device.session_id.is_empty(),
                )))
                .into()
        });
    let mut devices = settings_body().child(error_summary(screen.revoke.error()));
    devices = if settings.sessions.is_empty() {
        devices.child(el("p").text(words::NO_DEVICES.get(lang)))
    } else {
        devices.child(el("ul").class("rows").children(rows.collect::<Vec<Node>>()))
    };
    if let Some(count) = screen.revoked {
        devices = devices.child(status_line(words::signed_out_others(lang, count)));
    }
    if others > 0 {
        let is_sending = screen.revoke.is_sending();
        devices = devices.child(
            el("p")
                .class("actions")
                .child(button(
                    if is_sending {
                        words::SIGNING_OUT_OTHER_DEVICES.get(lang)
                    } else {
                        words::SIGN_OUT_OTHER_DEVICES.get(lang)
                    },
                    Some(Intent::RevokeOtherSessions),
                    ButtonKind::Destructive,
                    is_sending,
                ))
                .child(button(
                    words::SIGN_OUT_EVERYWHERE.get(lang),
                    Some(Intent::RevokeAllSessions),
                    ButtonKind::Destructive,
                    is_sending,
                )),
        );
    }
    settings_section(
        "settings-section",
        "devices-title",
        words::DEVICES_TITLE.get(lang),
        None,
        devices,
    )
}

fn close_section(
    screen: &SettingsScreen,
    settings: &SettingsView,
    lang: crate::copy::Lang,
) -> Element {
    use copy::settings as words;
    let error = screen.close.error();
    let mut close = settings_body()
        .child(el("p").text(words::CLOSE_EXPLAINED.get(lang)))
        .child(
            el("ul")
                .class("plain-list")
                .child(el("li").text(words::CLOSE_SIGNS_OUT.get(lang)))
                .child(el("li").text(words::CLOSE_DELETION.get(lang)))
                .child(el("li").text(words::CLOSE_FORFEITS_CREDIT.get(lang)))
                .child(el("li").text(words::CLOSE_PURCHASED_CREDIT.get(lang))),
        );
    if !settings.closure_blockers.is_empty() {
        close = close
            .child(
                el("p")
                    .class("problem-what")
                    .text(words::CLOSE_BLOCKED.get(lang)),
            )
            .child(
                el("ul").class("plain-list blockers").children(
                    settings
                        .closure_blockers
                        .iter()
                        .map(|blocker| el("li").text(words::closure_blocker(lang, blocker)).into())
                        .collect::<Vec<Node>>(),
                ),
            );
    }
    let close = close.child(
        form(Form::Close, words::CLOSE_TITLE.get(lang))
            .child(close_summary(error))
            .child(checkbox(
                Field::CloseUnderstood,
                words::CLOSE_UNDERSTOOD.get(lang),
                screen.close_understood,
                error,
            ))
            .child(
                if settings
                    .sign_in_methods
                    .contains(&crate::wire::SignInMethod::Password)
                {
                    close_password_field(screen, error, lang)
                } else {
                    el("p")
                        .text(words::CLOSE_CONFIRM_WITH_GOOGLE.get(lang))
                        .into()
                },
            )
            .child(match &screen.close_operation {
                Remote::Failed(error) => failed(*error),
                Remote::Loading => button(
                    words::CLOSE_BUTTON.get(lang),
                    None,
                    ButtonKind::Destructive,
                    true,
                ),
                Remote::Ready(_) => {
                    let is_sending = screen.close.is_sending();
                    button(
                        if is_sending {
                            words::CLOSING_BUTTON.get(lang)
                        } else {
                            words::CLOSE_BUTTON.get(lang)
                        },
                        None,
                        ButtonKind::Destructive,
                        is_sending,
                    )
                }
            }),
    );
    settings_section(
        "settings-section settings-close",
        "close-title",
        words::CLOSE_TITLE.get(lang),
        None,
        close,
    )
}

fn is_wrong_password(error: Option<ApiError>) -> bool {
    error.is_some_and(|error| error.refusal == Some(Refusal::WrongPassword))
}

/// A wrong password is refused against the sign-in password field in `copy::refusal_field`, but
/// this form's field is `close-password`, so the link and the inline message are built here.
fn close_summary(error: Option<ApiError>) -> Node {
    let Some(refused) = error.filter(|error| is_wrong_password(Some(*error))) else {
        return error_summary(error);
    };
    let problem = copy::problem(refused);
    // Error words are English on every screen; a translated page marks them as such.
    el("div")
        .class("error-summary")
        .attr("lang", "en")
        .attr("role", "alert")
        .attr("tabindex", "-1")
        .attr("data-df-focus", "error-summary")
        .child(el("h2").text("There is a problem"))
        .child(
            el("p").child(
                el("a")
                    .attr("href", format!("#{}", Field::ClosePassword.name()))
                    .text(problem.what),
            ),
        )
        .into()
}

fn close_password_field(
    screen: &SettingsScreen,
    error: Option<ApiError>,
    lang: crate::copy::Lang,
) -> Node {
    let field = text_field(
        TextField {
            field: Field::ClosePassword,
            label: copy::settings::YOUR_PASSWORD.get(lang),
            value: &screen.close_password,
            kind: InputKind::Password,
            autocomplete: "current-password",
            hint: Some(copy::settings::CLOSE_PASSWORD_HINT.get(lang)),
        },
        error,
    );
    if !is_wrong_password(error) {
        return field;
    }
    el("div")
        .class("has-error")
        .child(field)
        .child(
            el("p")
                .class("field-error")
                .attr("lang", "en")
                .attr("id", "close-password-error")
                .text(copy::refusal_message(Refusal::WrongPassword)),
        )
        .into()
}

/// The play numbers a customer reads at a glance, with the rest behind a details disclosure.
fn stats_section(screen: &SettingsScreen, lang: crate::copy::Lang) -> Element {
    use copy::settings as words;
    let body = settings_body().child(remote(
        &screen.stats,
        words::LOADING_NUMBERS.get(lang),
        |stats| {
            let hours = |seconds: u64| {
                let text = format!("{:.1}", seconds as f64 / 3600.0);
                match lang {
                    crate::copy::Lang::En => text,
                    _ => text.replace('.', ","),
                }
            };
            let item = |label: &str, value: String| {
                el("div")
                    .class("ledger-item")
                    .child(el("dt").text(label))
                    .child(el("dd").text(value))
            };
            let more = el("dl")
                .class("ledger")
                .child(item(
                    words::HOURS_THIS_MONTH.get(lang),
                    hours(stats.played_seconds_this_month),
                ))
                .child(item(
                    words::ACTIVE_CAMPAIGNS.get(lang),
                    stats.campaigns_active.to_string(),
                ))
                .child(item(
                    words::ARCHIVED_CAMPAIGNS.get(lang),
                    stats.campaigns_archived.to_string(),
                ))
                .child(item(
                    words::CHARACTERS.get(lang),
                    stats.characters.to_string(),
                ))
                .child(item(
                    words::PLAYERS_HOSTED.get(lang),
                    stats.players_hosted.to_string(),
                ))
                .child(item(
                    words::ASSETS_GENERATED.get(lang),
                    stats.assets_generated.to_string(),
                ))
                .child(item(
                    words::AVERAGE_SPEND.get(lang),
                    money::charge(stats.average_spend_per_table_hour_micro_dollars),
                ));
            el("div")
                .child(
                    el("dl")
                        .class("ledger")
                        .child(item(
                            words::HOURS_PLAYED.get(lang),
                            hours(stats.played_seconds_total),
                        ))
                        .child(item(
                            words::PLAY_SESSIONS.get(lang),
                            stats.play_sessions.to_string(),
                        ))
                        .child(item(
                            words::SPENT_IN_TOTAL.get(lang),
                            money::charge(stats.spent_lifetime_micro_dollars),
                        )),
                )
                .child(
                    el("details")
                        .class("more-numbers")
                        .child(el("summary").text(words::MORE_NUMBERS.get(lang)))
                        .child(more),
                )
                .into()
        },
    ));
    settings_section(
        "settings-section",
        "stats-title",
        words::STATS_TITLE.get(lang),
        None,
        body,
    )
}

#[cfg(test)]
mod i18n_tests {
    use super::*;
    use crate::wire::{ClosureState, EmailPreferences, ExportStatus, SignInMethod};

    #[test]
    fn settings_page_is_in_spanish_when_asked() {
        let settings_view = SettingsView {
            email: "ana@example.com".to_owned(),
            display_name: Some("Ana".to_owned()),
            sessions: Vec::new(),
            closure_blockers: Vec::new(),
            created_at_ms: 0,
            is_verified: true,
            terms_version: None,
            terms_accepted_at_ms: None,
            adult_attested_at_ms: None,
            closure_state: ClosureState::Open,
            sign_in_methods: vec![SignInMethod::Password],
            email_preferences: EmailPreferences {
                product_news: false,
                session_reminders: true,
                transactional_always_on: true,
            },
            export_status: ExportStatus::NotRequested,
        };
        let screen = SettingsScreen {
            settings: Remote::Ready(settings_view),
            display_name: "Ana".to_owned(),
            profile_operation: Remote::Ready("op-profile".to_owned()),
            profile: crate::state::Submit::Idle,
            is_profile_saved: false,
            revoke: crate::state::Submit::Idle,
            revoked: None,
            close_password: String::new(),
            close_understood: false,
            close_operation: Remote::Ready("op-close".to_owned()),
            close: crate::state::Submit::Idle,
            new_email: String::new(),
            email_password: String::new(),
            email_operation: Remote::Ready("op-email".to_owned()),
            email_change: crate::state::Submit::Idle,
            is_email_change_sent: false,
            current_password: String::new(),
            new_password: String::new(),
            new_confirmation: String::new(),
            password_change: crate::state::Submit::Idle,
            is_password_changed: false,
            product_news: false,
            session_reminders: true,
            preferences_operation: Remote::Ready("op-preferences".to_owned()),
            preferences: crate::state::Submit::Idle,
            is_preferences_saved: false,
            export_password: String::new(),
            export_operation: Remote::Ready("op-export".to_owned()),
            export: crate::state::Submit::Idle,
            export_view: None,
            export_download: crate::state::ExportDownload::Idle,
            export_polls: 0,
            export_check_pending: false,
            export_check_failed: false,
            stats: Remote::Loading,
        };
        let text = settings(&screen, &Model::default(), crate::copy::Lang::Es).text_content();
        assert!(text.contains("Guardar nombre visible"), "{text}");
        assert!(text.contains("Dirección de correo"), "{text}");
        assert!(!text.contains("Save display name"), "{text}");
        assert!(!text.contains("Email address"), "{text}");
    }
}

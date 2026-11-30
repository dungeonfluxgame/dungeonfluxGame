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
    wire::{ApiError, ClosureBlocker, Refusal, SettingsView},
};

pub(in crate::view) fn settings(screen: &SettingsScreen, model: &Model) -> Node {
    page_wide(copy::ACCOUNT_TITLE, None)
        .child(remote(
            &screen.settings,
            "Loading your settings",
            |settings| settings_content(screen, settings, model),
        ))
        .into()
}

/// One page for the account, one row per subject: what the row is about on the left, what you can
/// do on the right (stacked on a phone). Sign-in and security come first, so on a phone they are
/// not buried under preferences; the profile and choices follow, then the numbers, and closing the
/// account last.
fn settings_content(screen: &SettingsScreen, settings: &SettingsView, model: &Model) -> Node {
    let has_password = settings
        .sign_in_methods
        .contains(&crate::wire::SignInMethod::Password);
    let mut rows = el("div")
        .class("settings")
        .child(sign_in_methods(settings, model));
    if has_password {
        rows = rows.child(password_section(screen));
    }
    rows = rows.child(devices_section(screen, settings, model.offset_east_minutes));
    if has_password {
        rows = rows.child(email_section(screen));
    }
    rows.child(profile_section(screen, settings, model.offset_east_minutes))
        .child(preferences_section(screen))
        .child(export_section(screen, settings))
        .child(tokens_section())
        .child(stats_section(screen))
        .child(close_section(screen, settings))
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

fn tokens_section() -> Element {
    settings_section(
        "settings-section",
        "tokens-title",
        "Developer tokens",
        Some(copy::DEVELOPER_TOKENS_INTRO),
        settings_body().child(crate::view::link(
            "Manage developer tokens",
            crate::route::Route::DeveloperTokens,
            "btn btn-outline",
        )),
    )
}

/// The sign-in methods in plain words; the account is never described by a method it lacks.
fn sign_in_method_names(settings: &SettingsView) -> String {
    if settings.sign_in_methods.is_empty() {
        return "Password".to_owned();
    }
    settings
        .sign_in_methods
        .iter()
        .map(|method| match method {
            crate::wire::SignInMethod::Password => "Password",
            crate::wire::SignInMethod::Google => "Google",
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Who the account is. Consent records and a normal account state are not listed unless there is
/// something to say, so a calm account shows no "Not recorded" rows.
fn account_facts(settings: &SettingsView, offset: i32) -> Node {
    let mut rows = vec![fact("Email address", settings.email.clone())];
    if settings.created_at_ms != 0 {
        rows.push(fact(
            "Account created",
            money::date_time(settings.created_at_ms, offset),
        ));
    }
    rows.push(fact(
        "Email verified",
        if settings.is_verified {
            "Yes"
        } else {
            "Not yet"
        },
    ));
    match (
        settings.terms_version.as_deref(),
        settings.terms_accepted_at_ms,
    ) {
        (Some(version), Some(at)) => rows.push(fact(
            "Terms accepted",
            format!("{version}, {}", money::date_time(at, offset)),
        )),
        (Some(version), None) => rows.push(fact("Terms accepted", version)),
        _ => {}
    }
    if let Some(at) = settings.adult_attested_at_ms {
        rows.push(fact("18 or older confirmed", money::date_time(at, offset)));
    }
    if settings.closure_state == crate::wire::ClosureState::Closing {
        rows.push(fact("Account state", "Closing"));
    }
    facts(rows)
}

fn sign_in_methods(settings: &SettingsView, model: &Model) -> Element {
    use crate::view::google;
    use crate::wire::SignInMethod;
    let linked = settings.sign_in_methods.contains(&SignInMethod::Google);
    let password = settings.sign_in_methods.contains(&SignInMethod::Password);
    let mut section = settings_body().child(facts(vec![fact(
        "You sign in with",
        sign_in_method_names(settings),
    )]));
    if linked {
        section = section.child(el("p").text("Google is linked to your account."));
        if google::enabled(model) {
            section = section.child(google::form(model, "reauthenticate")
                .child(el("p").text("Confirm with Google before exporting data or closing your account. Close within five minutes; leave the password field empty."))
                .child(google::button(false)));
        }
        if password {
            section = section.child(
                el("details")
                    .class("reveal")
                    .child(el("summary").class("btn btn-outline").text("Unlink Google"))
                    .child(
                        el("form")
                            .class("form google-form")
                            .attr("method", "post")
                            .attr("action", "/app/api/oauth/google/unlink")
                            .attr("data-df-oauth", "google")
                            .attr("aria-label", "Unlink Google")
                            .child(google::hidden("csrf", model.csrf()))
                            .child(google::password("google-unlink-password"))
                            .child(
                                el("button")
                                    .class("btn btn-danger")
                                    .attr("type", "submit")
                                    .text("Unlink Google"),
                            ),
                    ),
            );
        } else {
            section = section.child(
                el("p").text("Google is your only sign-in method, so it cannot be removed."),
            );
        }
    } else if google::enabled(model) && password {
        section = section.child(
            el("details").class("reveal").child(
                el("summary")
                    .class("btn btn-outline")
                    .text("Link Google"),
            ).child(
                google::form(model, "link")
                    .child(el("p").text(
                        "Enter your current password, then confirm your Google account to link it.",
                    ))
                    .child(google::password("google-link-password"))
                    .child(google::button(false)),
            ),
        );
    }
    settings_section(
        "settings-section",
        "sign-in-methods-title",
        "Sign-in methods",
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

fn email_section(screen: &SettingsScreen) -> Element {
    form_section(
        "email-title",
        "Change email address",
        "We send a confirmation to the new address. Your address changes only after you confirm it there.",
        screen
            .is_email_change_sent
            .then_some("Check the new address and confirm the change there."),
        form(Form::ChangeEmail, "Change email address")
            .child(error_summary(screen.email_change.error()))
            .child(text_field(
                TextField {
                    field: Field::NewEmail,
                    label: "New email address",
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
                    label: "Your password",
                    value: &screen.email_password,
                    kind: InputKind::Password,
                    autocomplete: "current-password",
                    hint: Some("We ask for it again so nobody else can change your address."),
                },
                screen.email_change.error(),
            ))
            .child(save_button(
                "Send confirmation",
                "Sending confirmation",
                screen.email_change.is_sending(),
            ))
            .into(),
    )
}

fn password_section(screen: &SettingsScreen) -> Element {
    form_section(
        "password-title",
        "Change password",
        "Changing your password signs out your other devices.",
        screen
            .is_password_changed
            .then_some("Password changed. Other devices are signed out."),
        form(Form::ChangePassword, "Change password")
            .child(error_summary(screen.password_change.error()))
            .child(text_field(
                TextField {
                    field: Field::CurrentPassword,
                    label: "Current password",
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
                    label: "New password",
                    value: &screen.new_password,
                    kind: InputKind::Password,
                    autocomplete: "new-password",
                    hint: Some(
                        "At least 12 characters. A short sentence you will remember works well.",
                    ),
                },
                screen.password_change.error(),
            ))
            .child(text_field(
                TextField {
                    field: Field::Confirmation,
                    label: "New password again",
                    value: &screen.new_confirmation,
                    kind: InputKind::Password,
                    autocomplete: "new-password",
                    hint: None,
                },
                screen.password_change.error(),
            ))
            .child(save_button(
                "Change password",
                "Changing password",
                screen.password_change.is_sending(),
            ))
            .into(),
    )
}

fn preferences_section(screen: &SettingsScreen) -> Element {
    form_section(
        "preferences-title",
        "Email choices",
        "Receipts, security and other transactional mail always arrives; you cannot turn it off.",
        screen
            .is_preferences_saved
            .then_some("Email choices saved."),
        form(Form::Preferences, "Email choices")
            .child(error_summary(screen.preferences.error()))
            .child(checkbox(
                Field::ProductNews,
                "Product news",
                screen.product_news,
                screen.preferences.error(),
            ))
            .child(checkbox(
                Field::SessionReminders,
                "Session reminders",
                screen.session_reminders,
                screen.preferences.error(),
            ))
            .child(save_button(
                "Save email choices",
                "Saving email choices",
                screen.preferences.is_sending(),
            ))
            .into(),
    )
}

/// The account-data download in its three states: nothing asked for (ask), being prepared (say so;
/// the page checks by itself, with "Check again" once it has stopped), ready (re-prove, then save).
/// None of them is dressed as a completed action: they are notes, not successes.
fn export_section(screen: &SettingsScreen, settings: &SettingsView) -> Element {
    use crate::state::ExportDownload;
    use crate::wire::ExportStatus;
    let status = screen
        .export_view
        .as_ref()
        .map_or(ExportStatus::NotRequested, |view| view.status);
    let export_row = |body: Element| {
        settings_section(
            "settings-section",
            "export-title",
            "Download my data",
            Some("We prepare a copy of your account data for you to download."),
            body,
        )
    };
    let mut section = settings_body();
    if status == ExportStatus::Requested {
        if screen.export_check_failed {
            section = section.child(note_line(copy::EXPORT_CHECK_FAILED));
        } else if screen.export_check_pending {
            section = section.child(note_line(copy::EXPORT_PREPARING));
        } else {
            section = section.child(note_line(copy::EXPORT_PREPARING_STOPPED));
        }
        if !screen.export_check_pending {
            section = section.child(el("div").class("actions").child(button(
                "Check again",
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
                label: "Your password",
                value: &screen.export_password,
                kind: InputKind::Password,
                autocomplete: "current-password",
                hint: None,
            },
            screen.export.error(),
        )
    } else {
        el("p").text(copy::GOOGLE_FIRST).into()
    };
    let (kind, note, action, sending) = if status == ExportStatus::Ready {
        (
            Form::ExportDownload,
            copy::EXPORT_READY,
            "Download my data",
            "Preparing your file",
        )
    } else {
        (
            Form::Export,
            copy::EXPORT_NOT_REQUESTED,
            "Request download",
            "Requesting download",
        )
    };
    let mut download = form(kind, "Download my data")
        .child(error_summary(screen.export.error()))
        .child(password_check)
        .child(save_button(action, sending, screen.export.is_sending()));
    match screen.export_download {
        ExportDownload::Triggered => {
            download = download.child(note_line(copy::EXPORT_DOWNLOAD_TRIGGERED));
        }
        ExportDownload::Refused => {
            download = download.child(
                el("p")
                    .class("field-error")
                    .attr("role", "alert")
                    .text(copy::EXPORT_DOWNLOAD_REFUSED),
            );
        }
        ExportDownload::Idle | ExportDownload::Waiting => {}
    }
    export_row(section.child(note_line(note)).child(download))
}

fn profile_section(screen: &SettingsScreen, settings: &SettingsView, offset: i32) -> Element {
    let mut profile = settings_body().child(account_facts(settings, offset));
    if screen.is_profile_saved {
        profile = profile.child(status_line("Display name saved."));
    }
    let profile = profile.child(
        form(Form::Profile, "Profile")
            .child(error_summary(screen.profile.error()))
            .child(text_field(
                TextField {
                    field: Field::DisplayName,
                    label: "Display name",
                    value: &screen.display_name,
                    kind: InputKind::Text,
                    autocomplete: "nickname",
                    hint: Some("The people at your tables see this name."),
                },
                screen.profile.error(),
            ))
            .child(submit_control(
                ButtonKind::Secondary,
                &screen.profile_operation,
                "Save display name",
                "Saving display name",
                screen.profile.is_sending(),
            )),
    );
    settings_section(
        "settings-section",
        "profile-title",
        "Profile",
        Some("Who you are to the people at your tables."),
        profile,
    )
}

fn devices_section(
    screen: &SettingsScreen,
    settings: &SettingsView,
    offset_east_minutes: i32,
) -> Element {
    let others = settings
        .sessions
        .iter()
        .filter(|device| !device.is_current)
        .count();
    let rows = settings.sessions.iter().map(|device| {
        let mut title = el("span")
            .class("row-title")
            .text(copy::device_name(device.device));
        if device.is_current {
            title = title
                .text(" ")
                .child(el("span").class("pill pill-ok").text("This device"));
        }
        let sign_out_label = "Sign out this device";
        el("li")
            .child(el("div").class("row-main").child(title).child(
                el("span").class("row-meta").text(format!(
                    "Signed in {}. Last seen {}.",
                    money::date_time(device.signed_in_at_ms, offset_east_minutes),
                    money::date_time(device.last_seen_at_ms, offset_east_minutes)
                )),
            ))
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
        devices.child(el("p").text("No devices are listed."))
    } else {
        devices.child(el("ul").class("rows").children(rows.collect::<Vec<Node>>()))
    };
    if let Some(count) = screen.revoked {
        devices = devices.child(status_line(match count {
            0 => "No other devices were signed in.".to_owned(),
            1 => "Signed out 1 other device.".to_owned(),
            count => format!("Signed out {count} other devices."),
        }));
    }
    if others > 0 {
        let is_sending = screen.revoke.is_sending();
        devices = devices.child(
            el("p")
                .class("actions")
                .child(button(
                    if is_sending {
                        "Signing out other devices"
                    } else {
                        "Sign out other devices"
                    },
                    Some(Intent::RevokeOtherSessions),
                    ButtonKind::Destructive,
                    is_sending,
                ))
                .child(button(
                    "Sign out everywhere",
                    Some(Intent::RevokeAllSessions),
                    ButtonKind::Destructive,
                    is_sending,
                )),
        );
    }
    settings_section(
        "settings-section",
        "devices-title",
        "Signed-in devices",
        None,
        devices,
    )
}

fn blocker_words(blocker: &ClosureBlocker) -> String {
    match blocker {
        ClosureBlocker::HostsActiveCampaign { campaign_name } => format!(
            "You host an active campaign: {campaign_name}. Hand it over or finish it first."
        ),
        ClosureBlocker::PurchasedBalance {
            amount_micro_dollars,
        } => format!(
            "You still have {} of purchased credit. Use it, or ask for a refund, first.",
            money::balance(*amount_micro_dollars)
        ),
        ClosureBlocker::PendingHolds {
            amount_micro_dollars,
        } => format!(
            "{} is held for pending work. Wait for it to settle first.",
            money::balance(*amount_micro_dollars)
        ),
        ClosureBlocker::OpenDispute => {
            "A payment dispute is open. It must be resolved first.".to_owned()
        }
    }
}

fn close_section(screen: &SettingsScreen, settings: &SettingsView) -> Element {
    let error = screen.close.error();
    let mut close = settings_body()
        .child(el("p").text("Before you decide, this is what closing does:"))
        .child(
            el("ul")
                .class("plain-list")
                .child(el("li").text("It signs you out on every device."))
                .child(el("li").text(
                    "Your personal data is deleted after a grace period. If you sign in before the deletion date, your account reopens.",
                ))
                .child(el("li").text("Any free play credit is forfeited."))
                .child(el("li").text(
                    "Purchased credit must be refunded or used before you can close.",
                )),
        );
    if !settings.closure_blockers.is_empty() {
        close = close
            .child(
                el("p")
                    .class("problem-what")
                    .text("Before you can close your account:"),
            )
            .child(
                el("ul").class("plain-list blockers").children(
                    settings
                        .closure_blockers
                        .iter()
                        .map(|blocker| el("li").text(blocker_words(blocker)).into())
                        .collect::<Vec<Node>>(),
                ),
            );
    }
    let close = close.child(
        form(Form::Close, "Close your account")
            .child(close_summary(error))
            .child(checkbox(
                Field::CloseUnderstood,
                "I understand that closing signs me out everywhere and starts the deletion of my personal data",
                screen.close_understood,
                error,
            ))
            .child(if settings.sign_in_methods.contains(&crate::wire::SignInMethod::Password) { close_password_field(screen, error) } else { el("p").text("Confirm with Google first (the Sign-in methods panel has the button), then close within five minutes.").into() })
            .child(match &screen.close_operation {
                Remote::Failed(error) => failed(*error),
                Remote::Loading => button("Close my account", None, ButtonKind::Destructive, true),
                Remote::Ready(_) => {
                    let is_sending = screen.close.is_sending();
                    button(
                        if is_sending {
                            "Closing your account"
                        } else {
                            "Close my account"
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
        "Close your account",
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
    el("div")
        .class("error-summary")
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

fn close_password_field(screen: &SettingsScreen, error: Option<ApiError>) -> Node {
    let field = text_field(
        TextField {
            field: Field::ClosePassword,
            label: "Your password",
            value: &screen.close_password,
            kind: InputKind::Password,
            autocomplete: "current-password",
            hint: Some("We ask for it again so nobody else can close your account."),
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
                .attr("id", "close-password-error")
                .text(copy::refusal_message(Refusal::WrongPassword)),
        )
        .into()
}

/// The play numbers a customer reads at a glance, with the rest behind a details disclosure.
fn stats_section(screen: &SettingsScreen) -> Element {
    let body = settings_body().child(remote(&screen.stats, "Loading your numbers", |stats| {
        let hours = |seconds: u64| format!("{:.1}", seconds as f64 / 3600.0);
        let item = |label: &str, value: String| {
            el("div")
                .class("ledger-item")
                .child(el("dt").text(label))
                .child(el("dd").text(value))
        };
        let more = el("dl")
            .class("ledger")
            .child(item(
                "Hours played this month",
                hours(stats.played_seconds_this_month),
            ))
            .child(item("Active campaigns", stats.campaigns_active.to_string()))
            .child(item(
                "Archived campaigns",
                stats.campaigns_archived.to_string(),
            ))
            .child(item("Characters", stats.characters.to_string()))
            .child(item("Players hosted", stats.players_hosted.to_string()))
            .child(item("Assets generated", stats.assets_generated.to_string()))
            .child(item(
                "Average spend per table-hour",
                money::charge(stats.average_spend_per_table_hour_micro_dollars),
            ));
        el("div")
            .child(
                el("dl")
                    .class("ledger")
                    .child(item("Hours played", hours(stats.played_seconds_total)))
                    .child(item("Play sessions", stats.play_sessions.to_string()))
                    .child(item(
                        "Spent in total",
                        money::charge(stats.spent_lifetime_micro_dollars),
                    )),
            )
            .child(
                el("details")
                    .class("more-numbers")
                    .child(el("summary").text("More numbers"))
                    .child(more),
            )
            .into()
    }));
    settings_section(
        "settings-section",
        "stats-title",
        "Your play in numbers",
        None,
        body,
    )
}

//! Account settings: profile, email/password change, preferences, data export, sessions, and
//! account closure (plan 9.11, J14).

use super::super::{
    Effect, Field, FocusTarget, Form, Intent, Model, Notice, OperationSlot, Remote, Screen, Submit,
};
use crate::{
    api::{ApiCall, Reply},
    route::Route,
    wire::{
        AccountStats, ApiError, ChangeEmailRequest, ChangePasswordRequest, CloseAccountRequest,
        EmailPreferencesRequest, ExportRequest, ExportView, ProfileRequest, Refusal,
        RevokeSessionRequest, SettingsView,
    },
};

/// Waits between status reads while a requested copy of the account's data is prepared. Bounded:
/// after these the page offers "Check again" instead of asking on.
pub const EXPORT_POLL_DELAYS_MS: [u32; 6] = [2_000, 3_000, 5_000, 8_000, 10_000, 10_000];

/// The prepared copy of the account's data, from the server toward the person's disk. A page cannot
/// see whether a browser saved a file, so `Triggered` means only that the browser was asked to and
/// did not refuse; the copy says "should start" and a refusal is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportDownload {
    Idle,
    /// The copy arrived and the browser has been asked to save it.
    Waiting,
    Triggered,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsScreen {
    pub settings: Remote<SettingsView>,
    pub display_name: String,
    pub profile_operation: Remote<String>,
    pub profile: Submit,
    pub is_profile_saved: bool,
    pub revoke: Submit,
    pub revoked: Option<u64>,
    pub close_password: String,
    pub close_understood: bool,
    pub close_operation: Remote<String>,
    pub close: Submit,
    pub new_email: String,
    pub email_password: String,
    pub email_operation: Remote<String>,
    pub email_change: Submit,
    pub is_email_change_sent: bool,
    pub current_password: String,
    pub new_password: String,
    pub new_confirmation: String,
    pub password_change: Submit,
    pub is_password_changed: bool,
    pub product_news: bool,
    pub session_reminders: bool,
    pub preferences_operation: Remote<String>,
    pub preferences: Submit,
    pub is_preferences_saved: bool,
    pub export_password: String,
    pub export_operation: Remote<String>,
    pub export: Submit,
    pub export_view: Option<ExportView>,
    /// Where the prepared copy is on its way to the person's disk.
    pub export_download: ExportDownload,
    /// Status reads made since the copy was last asked for (bounded by `EXPORT_POLL_DELAYS_MS`).
    pub export_polls: usize,
    /// A wait or a status read for the prepared copy is still to come: the page is checking by
    /// itself. False once the bounded checks have all finished.
    pub export_check_pending: bool,
    /// The last status read failed: the page says so and offers "Check again" instead of asking on
    /// by itself.
    pub export_check_failed: bool,
    pub stats: Remote<AccountStats>,
}

/// Whether a requested copy of the account's data is still being prepared.
pub(super) fn is_export_pending(screen: &SettingsScreen) -> bool {
    screen
        .export_view
        .as_ref()
        .is_some_and(|view| view.status == crate::wire::ExportStatus::Requested)
}

/// The next status read for a copy still being prepared: one more wait, until the bounded list of
/// waits is used up (then the page offers "Check again").
fn export_poll_effect(screen: &mut SettingsScreen, generation: u64) -> Vec<Effect> {
    if !is_export_pending(screen) {
        return Vec::new();
    }
    let Some(delay_ms) = EXPORT_POLL_DELAYS_MS.get(screen.export_polls).copied() else {
        screen.export_check_pending = false;
        return Vec::new();
    };
    screen.export_polls += 1;
    screen.export_check_pending = true;
    vec![Effect::After {
        generation,
        delay_ms,
    }]
}

impl Model {
    /// The browser's answer to a request to save a file: the account page says "started" only now.
    ///
    /// Only a started save uses up the export's operation id and asks for a new one. A refused one
    /// keeps it, so trying again asks the server for the same copy under the same operation id and
    /// spends no further slot.
    pub(in crate::state) fn file_save_attempted(&mut self, is_started: bool) -> Vec<Effect> {
        if let Screen::Settings(screen) = &mut self.screen
            && screen.export_download == ExportDownload::Waiting
        {
            if !is_started {
                screen.export_download = ExportDownload::Refused;
                return Vec::new();
            }
            screen.export_download = ExportDownload::Triggered;
            screen.export_operation = Remote::Loading;
            return vec![self.issue_operation(OperationSlot::Export)];
        }
        Vec::new()
    }

    pub(super) fn enter_settings(&mut self) -> Vec<Effect> {
        self.screen = Screen::Settings(SettingsScreen {
            settings: Remote::Loading,
            display_name: String::new(),
            profile_operation: Remote::Loading,
            profile: Submit::Idle,
            is_profile_saved: false,
            revoke: Submit::Idle,
            revoked: None,
            close_password: String::new(),
            close_understood: false,
            close_operation: Remote::Loading,
            close: Submit::Idle,
            new_email: String::new(),
            email_password: String::new(),
            email_operation: Remote::Loading,
            email_change: Submit::Idle,
            is_email_change_sent: false,
            current_password: String::new(),
            new_password: String::new(),
            new_confirmation: String::new(),
            password_change: Submit::Idle,
            is_password_changed: false,
            product_news: false,
            session_reminders: true,
            preferences_operation: Remote::Loading,
            preferences: Submit::Idle,
            is_preferences_saved: false,
            export_password: String::new(),
            export_operation: Remote::Loading,
            export: Submit::Idle,
            export_view: None,
            export_download: ExportDownload::Idle,
            export_polls: 0,
            export_check_pending: false,
            export_check_failed: false,
            stats: Remote::Loading,
        });
        vec![
            self.api(ApiCall::Settings),
            self.api(ApiCall::AccountStats),
            self.issue_operation(OperationSlot::Primary),
            self.issue_operation(OperationSlot::Secondary),
            self.issue_operation(OperationSlot::Export),
        ]
    }

    pub(super) fn settings_intent(&mut self, intent: Intent) -> Vec<Effect> {
        match (intent, &mut self.screen) {
            (Intent::RevokeSession { session_id }, Screen::Settings(screen)) => {
                if screen.revoke.is_sending() {
                    return Vec::new();
                }
                screen.revoke = Submit::Sending;
                vec![self.api(ApiCall::RevokeSession(RevokeSessionRequest { session_id }))]
            }
            (Intent::RevokeAllSessions, Screen::Settings(screen)) => {
                if screen.revoke.is_sending() {
                    return Vec::new();
                }
                screen.revoke = Submit::Sending;
                vec![self.api(ApiCall::RevokeAllSessions)]
            }
            (Intent::RevokeOtherSessions, Screen::Settings(screen)) => {
                if screen.revoke.is_sending() {
                    return Vec::new();
                }
                screen.revoke = Submit::Sending;
                vec![self.api(ApiCall::RevokeOtherSessions)]
            }
            (intent, _) => self.campaign_intent(intent),
        }
    }

    pub(super) fn edit_settings(&mut self, field: Field, value: &str) -> bool {
        match (&mut self.screen, field) {
            (Screen::Settings(screen), Field::DisplayName) => {
                value.clone_into(&mut screen.display_name);
                screen.is_profile_saved = false;
            }
            (Screen::Settings(screen), Field::NewEmail) => {
                value.clone_into(&mut screen.new_email);
                screen.is_email_change_sent = false;
            }
            (Screen::Settings(screen), Field::ClosePassword) => {
                value.clone_into(&mut screen.close_password);
            }
            (Screen::Settings(screen), Field::EmailPassword) => {
                value.clone_into(&mut screen.email_password);
            }
            (Screen::Settings(screen), Field::ExportPassword) => {
                value.clone_into(&mut screen.export_password);
            }
            (Screen::Settings(screen), Field::CurrentPassword) => {
                value.clone_into(&mut screen.current_password);
            }
            (Screen::Settings(screen), Field::Password) => {
                value.clone_into(&mut screen.new_password);
            }
            (Screen::Settings(screen), Field::Confirmation) => {
                value.clone_into(&mut screen.new_confirmation);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn submit_settings(&mut self, form: Form) -> Vec<Effect> {
        let generation = self.generation;
        let call = match (&mut self.screen, form) {
            (Screen::Settings(screen), Form::Profile) => {
                let Some(operation) = screen.profile_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.profile.is_sending() {
                    return Vec::new();
                }
                screen.profile = Submit::Sending;
                ApiCall::SaveProfile(ProfileRequest {
                    display_name: screen.display_name.clone(),
                    operation,
                })
            }
            (Screen::Settings(screen), Form::ChangeEmail) => {
                let Some(operation) = screen.email_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.email_change.is_sending() {
                    return Vec::new();
                }
                if screen.new_email.trim().is_empty() {
                    screen.email_change = Submit::Refused(ApiError::refused(Refusal::EmailEmpty));
                    return Vec::new();
                }
                screen.email_change = Submit::Sending;
                ApiCall::ChangeEmail(ChangeEmailRequest {
                    new_email: screen.new_email.trim().to_owned(),
                    password: screen.email_password.clone(),
                    operation,
                })
            }
            (Screen::Settings(screen), Form::ChangePassword) => {
                if screen.password_change.is_sending() {
                    return Vec::new();
                }
                if screen.new_password != screen.new_confirmation {
                    screen.password_change =
                        Submit::Refused(ApiError::refused(Refusal::PasswordMismatch));
                    return Vec::new();
                }
                if screen.new_password.is_empty() {
                    screen.password_change =
                        Submit::Refused(ApiError::refused(Refusal::PasswordTooShort));
                    return Vec::new();
                }
                screen.password_change = Submit::Sending;
                ApiCall::ChangePassword(ChangePasswordRequest {
                    current_password: screen.current_password.clone(),
                    password: screen.new_password.clone(),
                    confirmation: screen.new_confirmation.clone(),
                })
            }
            (Screen::Settings(screen), Form::Preferences) => {
                let Some(operation) = screen.preferences_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.preferences.is_sending() {
                    return Vec::new();
                }
                screen.preferences = Submit::Sending;
                ApiCall::SavePreferences(EmailPreferencesRequest {
                    product_news: screen.product_news,
                    session_reminders: screen.session_reminders,
                    operation,
                })
            }
            (Screen::Settings(screen), Form::Export) => {
                let Some(operation) = screen.export_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.export.is_sending() {
                    return Vec::new();
                }
                screen.export = Submit::Sending;
                ApiCall::RequestExport(ExportRequest {
                    password: screen.export_password.clone(),
                    operation,
                })
            }
            (Screen::Settings(screen), Form::ExportDownload) => {
                let Some(operation) = screen.export_operation.ready().cloned() else {
                    return Vec::new();
                };
                if !screen
                    .export_view
                    .as_ref()
                    .is_some_and(|view| view.status == crate::wire::ExportStatus::Ready)
                {
                    return Vec::new();
                }
                if screen.export.is_sending() {
                    return Vec::new();
                }
                screen.export = Submit::Sending;
                screen.export_download = ExportDownload::Idle;
                ApiCall::DownloadExport(ExportRequest {
                    password: screen.export_password.clone(),
                    operation,
                })
            }
            (Screen::Settings(screen), Form::Close) => {
                let Some(operation) = screen.close_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.close.is_sending() {
                    return Vec::new();
                }
                if !screen.close_understood {
                    screen.close =
                        Submit::Refused(ApiError::refused(Refusal::ConfirmationRequired));
                    return Vec::new();
                }
                screen.close = Submit::Sending;
                ApiCall::CloseAccount(CloseAccountRequest {
                    password: screen.close_password.clone(),
                    operation,
                })
            }
            _ => return Vec::new(),
        };
        vec![Effect::Api { generation, call }]
    }

    pub(super) fn settings_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let generation = self.generation;
        match (reply, &mut self.screen) {
            (Reply::AccountStats(result), Screen::Settings(screen)) => {
                screen.stats = Remote::from_result(result);
                Vec::new()
            }
            (Reply::Settings(result), Screen::Settings(screen)) => {
                let is_first_read = screen.settings.ready().is_none();
                // The read this check was waiting for has arrived (or failed).
                screen.export_check_pending = false;
                if let Ok(view) = &result {
                    if is_first_read {
                        screen.display_name = view.display_name.clone().unwrap_or_default();
                        screen.product_news = view.email_preferences.product_news;
                        screen.session_reminders = view.email_preferences.session_reminders;
                    }
                    if view.export_status != crate::wire::ExportStatus::NotRequested {
                        screen.export_view = Some(ExportView {
                            status: view.export_status,
                            requested_at_ms: screen
                                .export_view
                                .as_ref()
                                .and_then(|known| known.requested_at_ms),
                        });
                    }
                }
                // A read that fails after the page is up leaves the page as it is, says the status
                // could not be checked and stops asking by itself (no poll is spent unseen).
                let failed_refresh = result.is_err() && !is_first_read;
                if !failed_refresh {
                    screen.settings = Remote::from_result(result);
                }
                screen.export_check_failed = failed_refresh && is_export_pending(screen);
                if failed_refresh {
                    return Vec::new();
                }
                export_poll_effect(screen, generation)
            }
            (Reply::EmailChangeSent(result), Screen::Settings(screen)) => match result {
                Ok(_) => {
                    screen.email_change = Submit::Idle;
                    screen.is_email_change_sent = true;
                    screen.email_password.clear();
                    Vec::new()
                }
                Err(error) => {
                    screen.email_change = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::PasswordChanged(result), Screen::Settings(screen)) => match result {
                Ok(session) => {
                    screen.password_change = Submit::Idle;
                    screen.is_password_changed = true;
                    screen.current_password.clear();
                    screen.new_password.clear();
                    screen.new_confirmation.clear();
                    self.session = Remote::Ready(session);
                    Vec::new()
                }
                Err(error) => {
                    screen.password_change = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::PreferencesSaved(result), Screen::Settings(screen)) => match result {
                Ok(_) => {
                    screen.preferences = Submit::Idle;
                    screen.is_preferences_saved = true;
                    Vec::new()
                }
                Err(error) => {
                    screen.preferences = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::ExportRequested(result), Screen::Settings(screen)) => match result {
                Ok(view) => {
                    screen.export = Submit::Idle;
                    screen.export_view = Some(view);
                    screen.export_password.clear();
                    screen.export_polls = 0;
                    export_poll_effect(screen, generation)
                }
                Err(error) => {
                    screen.export = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::ExportDownloaded(result), Screen::Settings(screen)) => match result {
                Ok(document) => {
                    screen.export = Submit::Idle;
                    screen.export_download = ExportDownload::Waiting;
                    screen.export_password.clear();
                    // The operation id stays until the browser reports the link was created and
                    // clicked (`file_save_attempted`): if it cannot, trying again asks for this
                    // same copy under it and spends nothing.
                    vec![Effect::DownloadFile {
                        filename: document.filename,
                        content: document.document,
                    }]
                }
                Err(error) => {
                    screen.export = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::ProfileSaved(result), Screen::Settings(screen)) => match result {
                Ok(_) => {
                    screen.profile = Submit::Idle;
                    screen.is_profile_saved = true;
                    screen.profile_operation = Remote::Loading;
                    vec![
                        self.issue_operation(OperationSlot::Primary),
                        self.api(ApiCall::Session),
                    ]
                }
                Err(error) => {
                    screen.profile = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::Revoked(result), Screen::Settings(screen)) => match result {
                Ok(view) => {
                    screen.revoke = Submit::Idle;
                    screen.revoked = Some(view.revoked);
                    vec![self.api(ApiCall::Settings)]
                }
                Err(error) => {
                    screen.revoke = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::Closed(result), Screen::Settings(screen)) => match result {
                Ok(view) => {
                    self.notice = Some(Notice::AccountClosed {
                        delete_after_ms: view.delete_after_ms,
                    });
                    self.session = Remote::Loading;
                    self.route = Route::SignedOut;
                    self.screen = Screen::Booting;
                    vec![
                        Effect::CancelPending,
                        Effect::PushUrl(Route::SignedOut.path()),
                        self.api(ApiCall::Session),
                    ]
                }
                Err(error) => {
                    screen.close_password.clear();
                    screen.close = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (reply, _) => self.campaign_reply(reply),
        }
    }
}

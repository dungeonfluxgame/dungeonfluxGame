//! Top-level state transitions, message dispatch, session lifecycle, and route navigation.

use super::{
    Effect, ErrorCode, Field, FocusTarget, Form, History, IntegrationField, IntegrationScreen,
    Intent, Model, Msg, Notice, OperationSlot, Remote, Reply, Screen, Submit,
};
use crate::{
    api::ApiCall,
    route::{Audience, Route},
    wire::{ApiError, SessionView},
};

impl Model {
    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Started {
                route,
                offset_east_minutes,
            } => {
                self.offset_east_minutes = offset_east_minutes;
                // `entry::boot` already removed any token from the address bar.
                self.route = route;
                vec![self.api(ApiCall::Session)]
            }
            Msg::LocationChanged(route) => self.navigate(route, History::Keep),
            Msg::Clock { now_ms, elapsed_ms } => {
                self.now_ms = now_ms;
                self.elapsed_ms = elapsed_ms;
                Vec::new()
            }
            Msg::Intent(intent) => self.intent(intent),
            Msg::Edit(field, value) => {
                self.edit(field, value);
                Vec::new()
            }
            Msg::Toggle(field, is_on) => {
                self.toggle(field, is_on);
                Vec::new()
            }
            Msg::Replied { generation, reply } if generation == self.generation => {
                self.reply(reply)
            }
            Msg::OperationIssued {
                generation,
                slot,
                result,
            } if generation == self.generation => {
                self.operation_issued(slot, result.map(|view| view.operation));
                self.launcher_key_issued()
            }
            Msg::TimerFired { generation } if generation == self.generation => self.timer_fired(),
            Msg::ReferenceNotKept => {
                self.credit_reference_not_kept();
                Vec::new()
            }
            Msg::Recalled(pending) => self.credit_recalled(pending),
            Msg::TableActionKept {
                session_id,
                is_kept,
            } => self.table_action_kept(&session_id, is_kept),
            Msg::TableActionRecalled {
                session_id,
                own,
                has_other_account,
            } => self.table_action_recalled(&session_id, own, has_other_account),
            Msg::LanguageChosen(language) => {
                self.language = language;
                vec![
                    Effect::SetLanguage(crate::copy::page_language(&self.screen, language)),
                    Effect::Title(crate::copy::title_in(&self.screen, language)),
                ]
            }
            Msg::LauncherKeyChecked { operation, is_kept } => {
                self.launcher_key_checked(&operation, is_kept)
            }
            Msg::LeaveRefused => self.credit_leave_refused(),
            Msg::FileSaveAttempted { is_started } => self.file_save_attempted(is_started),
            Msg::QrScanOutcome {
                generation,
                outcome,
            } if generation == self.generation => self.qr_scan_outcome(outcome),
            Msg::Replied { .. }
            | Msg::OperationIssued { .. }
            | Msg::TimerFired { .. }
            | Msg::QrScanOutcome { .. } => Vec::new(),
        }
    }

    fn intent(&mut self, intent: Intent) -> Vec<Effect> {
        match intent {
            Intent::Integration(intent) => self.integration_intent(intent),
            Intent::Go(route) => {
                self.notice = None;
                self.navigate(route, History::Push)
            }
            Intent::PlayNow => self.press_play_now(None, false),
            Intent::PlayAdventure(adventure_id) => self.press_play_now(Some(adventure_id), false),
            Intent::ReplaceTableWith(adventure_id) => self.press_play_now(Some(adventure_id), true),
            Intent::LauncherOpened(operation) => self.launcher_opened(operation),
            Intent::Retry => {
                if let Some(effects) = self.retry_filtered_list() {
                    return effects;
                }
                if matches!(self.screen, Screen::BootFailed(_)) {
                    self.screen = Screen::Booting;
                    self.session = Remote::Loading;
                    return vec![self.api(ApiCall::Session)];
                }
                self.navigate(self.route.clone(), History::Keep)
            }
            Intent::SignOut => {
                self.notice = None;
                vec![self.api(ApiCall::SignOut)]
            }
            Intent::UseDevSignIn(index) => {
                self.use_dev_sign_in(index);
                Vec::new()
            }
            Intent::OpenDevVerifyLink => self.open_dev_verify_link(),
            Intent::EnterLivePlay => self.enter_live_play(),
            Intent::StartLiveSession {
                session_id,
                adventure_id,
            } => self.start_live_session(session_id, adventure_id),
            Intent::CopyText(text) => vec![Effect::CopyText(text)],
            Intent::Submit(form) => self.submit(form),
            Intent::ChooseLanguage(language) => {
                self.language = language;
                vec![
                    Effect::RememberLanguage(language),
                    Effect::SetLanguage(crate::copy::page_language(&self.screen, language)),
                    Effect::Title(crate::copy::title_in(&self.screen, language)),
                ]
            }
            other => match &self.screen {
                Screen::Admin(_) => self.admin_intent(other),
                _ => self.customer_intent(other),
            },
        }
    }

    fn submit(&mut self, form: Form) -> Vec<Effect> {
        let mut effects = match form {
            Form::SignUp | Form::SignIn | Form::VerifyEmail | Form::Forgot | Form::Reset => {
                self.submit_auth(form)
            }
            Form::Credit
            | Form::Pace
            | Form::Allocate
            | Form::Profile
            | Form::ChangeEmail
            | Form::ChangePassword
            | Form::Preferences
            | Form::Export
            | Form::ExportDownload
            | Form::Close => self.submit_customer(form),
            Form::Search
            | Form::Refund
            | Form::Goodwill
            | Form::Action
            | Form::StaffAction
            | Form::SuspensionLookup
            | Form::SuspensionErase
            | Form::Reverse
            | Form::CampaignSettings
            | Form::CodeLookup => self.submit_customer(form),
            Form::LauncherSettings => self.submit_launcher(form),
            Form::StaffConfirm | Form::StaffSecondStep => self.submit_staff(form),
            Form::TableSearch | Form::TableAction => self.submit_admin(form),
        };
        if effects.is_empty() && self.has_refused_form() {
            effects.push(Effect::Focus(FocusTarget::ErrorSummary));
        }
        effects
    }

    fn edit(&mut self, field: Field, value: String) {
        if self.edit_integration(field, &value)
            || self.edit_launcher(field, &value)
            || self.edit_staff(field, &value)
        {
            return;
        }
        if !self.edit_auth(field, &value) && !self.edit_customer(field, &value) {
            self.edit_admin(field, value);
        }
    }

    fn toggle(&mut self, field: Field, is_on: bool) {
        if self.toggle_launcher(field, is_on) {
            return;
        }
        if let (Screen::Integration(screen), Field::Integration(field)) = (&mut self.screen, field)
        {
            if let IntegrationScreen::Share(s) = &mut **screen {
                if s.submit.is_sending() {
                    return;
                }
                match field {
                    IntegrationField::Indexing => s.indexing = is_on,
                    IntegrationField::Embeds => s.embeds = is_on,
                    _ => {}
                }
            }
            return;
        }
        match (&mut self.screen, field) {
            (
                Screen::Admin(screen),
                field @ (Field::StaffActionSendReset
                | Field::StaffActionClearDisplayName
                | Field::StaffActionResetEmailPreferences
                | Field::StaffActionHoldPortraits
                | Field::StaffActionConfirmChild),
            ) => {
                screen.toggle_staff_field(field, is_on);
            }
            (Screen::SignUp(form), Field::IsAdult) => form.is_adult = is_on,
            (Screen::SignUp(form), Field::AcceptsTerms) => form.accepts_terms = is_on,
            (Screen::Settings(screen), Field::CloseUnderstood) => screen.close_understood = is_on,
            (Screen::Settings(screen), Field::ProductNews) => screen.product_news = is_on,
            (Screen::Settings(screen), Field::SessionReminders) => {
                screen.session_reminders = is_on;
            }
            (Screen::Funding(screen), Field::AllocateConsent) => {
                if let Some(edit) = screen.allocation.as_mut() {
                    edit.consents_to_host_spending = is_on;
                }
            }
            _ => self.toggle_campaign(field, is_on),
        }
    }

    fn operation_issued(&mut self, slot: OperationSlot, result: Result<String, ApiError>) {
        let operation = Remote::from_result(result);
        match (&mut self.screen, slot) {
            (Screen::SignUp(form), _) => form.operation = operation,
            // A resumed attempt keeps its remembered operation id; a fresh one would start a
            // second checkout.
            (Screen::AddCredit(form), _) if form.locked_cents.is_some() => {}
            (Screen::AddCredit(form), _) => form.operation = operation,
            (
                Screen::Dashboard(_) | Screen::PlaySessions(_) | Screen::LauncherNew(_),
                OperationSlot::Primary,
            ) => self.play_operation = operation,
            (Screen::Dashboard(screen), OperationSlot::Secondary) => {
                screen.join_operation = operation
            }
            (Screen::Campaign(screen), _) => screen.operation = operation,
            (Screen::Lobby(screen), _) => screen.operation = operation,
            (Screen::Play(screen), _) => screen.operation = operation,
            (Screen::Join(screen), _) => screen.operation = operation,
            (Screen::Funding(screen), OperationSlot::Primary) => {
                if let Some(edit) = screen.edit.as_mut() {
                    edit.operation = operation;
                }
            }
            (Screen::Funding(screen), OperationSlot::Secondary) => {
                if let Some(edit) = screen.allocation.as_mut() {
                    edit.operation = operation;
                }
            }
            (Screen::Settings(screen), OperationSlot::Primary) => {
                screen.profile_operation = operation.clone();
                screen.email_operation = operation.clone();
                screen.preferences_operation = operation;
            }
            (Screen::Settings(screen), OperationSlot::Export) => {
                screen.export_operation = operation;
            }
            (Screen::Settings(screen), OperationSlot::Secondary) => {
                screen.close_operation = operation;
            }
            (Screen::Admin(screen), slot) => screen.operation_issued(slot, operation),
            _ => {}
        }
    }

    fn reply(&mut self, reply: Reply) -> Vec<Effect> {
        if let Some(error) = reply_error(&reply)
            && error.code == ErrorCode::SignedOut
            && !matches!(reply, Reply::Session(_) | Reply::SignedIn(_))
        {
            return self.session_ended();
        }
        match reply {
            Reply::Integration(answer) => self.integration_reply(answer),
            Reply::Session(result) => self.session_loaded(result),
            Reply::SignedOut(result) => self.signed_out(result),
            reply @ (Reply::SignedUp(_)
            | Reply::SignedIn(_)
            | Reply::Verified(_)
            | Reply::DevVerifyLink(_)
            | Reply::Resent(_)
            | Reply::ForgotSent(_)
            | Reply::Reset(_)) => self.auth_reply(reply),
            Reply::TableToken(result) => self.live_play_token(result),
            Reply::LiveSession(result) => self.live_session_started(result),
            reply @ (Reply::StaffEnrolment(_) | Reply::StaffAccepted(_) | Reply::StaffList(_)) => {
                self.staff_reply(reply)
            }
            reply @ (Reply::AdminSummary(_)
            | Reply::AdminAccounts(_)
            | Reply::AdminAccount(_)
            | Reply::AdminAction(_)
            | Reply::SuspensionRecord(_)
            | Reply::Disputes(_)
            | Reply::Reconciliation(_)
            | Reply::Providers(_)
            | Reply::ReviewQueue(_)
            | Reply::Audit(_)
            | Reply::AdminTables(_)
            | Reply::AdminTable(_)) => self.admin_reply(reply),
            reply => self.customer_reply(reply),
        }
    }

    fn session_loaded(&mut self, result: Result<SessionView, ApiError>) -> Vec<Effect> {
        match result {
            Ok(session) => {
                self.session = Remote::Ready(session);
                if self.screen == Screen::Booting {
                    return self.navigate(self.route.clone(), History::Keep);
                }
                if matches!(
                    &self.screen,
                    Screen::VerifyConfirm(screen)
                        if screen.outcome == Some(crate::wire::VerifyOutcome::Verified)
                ) && self.account().is_some()
                {
                    self.notice = Some(Notice::EmailVerified);
                    return self.navigate(Route::Dashboard, History::Push);
                }
                // A refresh after a change (verification, profile): the screen stays.
                Vec::new()
            }
            Err(_error) if self.screen != Screen::Booting => Vec::new(),
            Err(error) => {
                self.session = Remote::Failed(error);
                self.screen = Screen::BootFailed(error);
                vec![Effect::Focus(FocusTarget::Heading)]
            }
        }
    }

    fn signed_out(&mut self, result: Result<SessionView, ApiError>) -> Vec<Effect> {
        match result {
            Ok(session) => {
                self.session = Remote::Ready(session);
                self.after_sign_in = None;
                self.live_session = None;
                self.starting_live_session = Submit::Idle;
                self.navigate(Route::SignedOut, History::Push)
            }
            Err(error) if error.code == ErrorCode::SignedOut => self.session_ended(),
            // The cookie may still be valid: stay put and say so, so the person tries again.
            Err(_) => {
                self.notice = Some(Notice::SignOutFailed);
                vec![Effect::Focus(FocusTarget::Notice)]
            }
        }
    }

    /// The server no longer accepts the session: reload it, then ask the person to sign in.
    fn session_ended(&mut self) -> Vec<Effect> {
        self.generation += 1;
        if self.route.audience() != Audience::Anyone {
            self.after_sign_in = Some(self.route.clone());
        }
        self.notice = Some(Notice::SessionEnded);
        self.live_session = None;
        self.starting_live_session = Submit::Idle;
        self.route = Route::SignIn;
        self.session = Remote::Loading;
        self.screen = Screen::Booting;
        vec![
            Effect::CancelPending,
            Effect::ReplaceUrl(Route::SignIn.path()),
            self.api(ApiCall::Session),
        ]
    }

    pub(super) fn navigate(&mut self, requested: Route, history: History) -> Vec<Effect> {
        if self.session.ready().is_none() {
            self.route = requested;
            return Vec::new();
        }
        self.generation += 1;
        self.entering_live_play = Submit::Idle;
        self.starting_live_session = Submit::Idle;
        let route = self.guard(requested.clone());
        let mut effects = vec![Effect::CancelPending];
        match history {
            History::Push => effects.push(Effect::PushUrl(route.path())),
            History::Replace => effects.push(Effect::ReplaceUrl(route.path())),
            History::Keep if route != requested || requested.carries_token() => {
                effects.push(Effect::ReplaceUrl(route.path()));
            }
            History::Keep => {}
        }
        self.route = route;
        effects.extend(self.enter());
        effects.push(Effect::Title(crate::copy::title_in(
            &self.screen,
            self.language,
        )));
        effects.push(Effect::SetLanguage(crate::copy::page_language(
            &self.screen,
            self.language,
        )));
        effects.push(Effect::Focus(FocusTarget::Heading));
        effects
    }

    /// Picks the screen a person may see here; access itself is the server's decision.
    fn guard(&mut self, route: Route) -> Route {
        let account = self.account();
        match (route.audience(), account) {
            (Audience::SignedOut, Some(_)) => Route::Dashboard,
            (Audience::Anyone, Some(_)) if route == Route::Landing => Route::Dashboard,
            (Audience::Customer | Audience::Operator, None) => {
                self.after_sign_in = Some(route);
                if self.notice.is_none() {
                    self.notice = Some(Notice::SignInToContinue);
                }
                Route::SignIn
            }
            _ => route,
        }
    }

    /// Builds the current route's screen and asks for what it needs.
    fn enter(&mut self) -> Vec<Effect> {
        let route = self.route.clone();
        match route {
            Route::DeveloperTokens | Route::Share { .. } => self.enter_integration(route),
            Route::GoogleWelcome => {
                self.notice = Some(Notice::EmailVerified);
                self.route = Route::Dashboard;
                self.enter_customer(Route::Dashboard)
            }
            Route::Landing => {
                self.screen = Screen::Landing;
                Vec::new()
            }
            Route::SignedOut => {
                self.screen = Screen::SignedOut;
                Vec::new()
            }
            Route::NotFound => {
                self.screen = Screen::NotFound;
                Vec::new()
            }
            Route::SignUp
            | Route::SignIn
            | Route::VerifyEmail { .. }
            | Route::ForgotPassword
            | Route::ResetPassword { .. } => self.enter_auth(route),
            Route::Admin(admin) => {
                let Some(operator) = self.account().and_then(|account| account.operator.as_ref())
                else {
                    self.screen = Screen::NotPermitted;
                    return Vec::new();
                };
                if !operator.has_second_factor {
                    self.enter_second_step(admin);
                    return Vec::new();
                }
                self.enter_admin(admin)
            }
            Route::StaffEnrol { token } => self.enter_staff_enrol(token),
            Route::Dashboard
            | Route::AddCredit
            | Route::CreditReturn { .. }
            | Route::Funding
            | Route::Statements
            | Route::PlaySessions
            | Route::Assets
            | Route::Settings
            | Route::Campaign { .. }
            | Route::Lobby { .. }
            | Route::Play { .. }
            | Route::LauncherNew(_)
            | Route::Join { .. } => self.enter_customer(route),
        }
    }

    fn has_refused_form(&self) -> bool {
        crate::copy::refused_form_error(self).is_some()
    }
}

fn reply_error(reply: &Reply) -> Option<ApiError> {
    fn of<T>(result: &Result<T, ApiError>) -> Option<ApiError> {
        result.as_ref().err().copied()
    }
    match reply {
        Reply::Integration(answer) => answer.error(),
        Reply::Session(result) | Reply::SignedIn(result) | Reply::SignedOut(result) => of(result),
        Reply::Operation(result) => of(result),
        Reply::SignedUp(result)
        | Reply::Resent(result)
        | Reply::ForgotSent(result)
        | Reply::ProfileSaved(result) => of(result),
        Reply::Verified(result) => of(result),
        Reply::DevVerifyLink(result) => of(result),
        Reply::Reset(result) => of(result),
        Reply::TableToken(result) => of(result),
        Reply::LiveSession(result) => of(result),
        Reply::Overview(result) => of(result),
        Reply::CreditOffers(result) => of(result),
        Reply::CheckoutCreated(result) => of(result),
        Reply::Checkout(result) => of(result),
        Reply::Funding(result) | Reply::PaceSaved(result) | Reply::Allocated(result) => of(result),
        Reply::Statements { result, .. } => of(result),
        Reply::AccountStats(result) => of(result),
        Reply::PlaySessions { result, .. } => of(result),
        Reply::Assets { result, .. } => of(result),
        Reply::EmailChangeSent(result) => of(result),
        Reply::PasswordChanged(result) => of(result),
        Reply::PreferencesSaved(result) => of(result),
        Reply::ExportRequested(result) => of(result),
        Reply::ExportDownloaded(result) => of(result),
        Reply::Settings(result) => of(result),
        Reply::Revoked(result) => of(result),
        Reply::Closed(result) => of(result),
        Reply::AdminSummary(result) => of(result),
        Reply::AdminAccounts(result) => of(result),
        Reply::AdminAccount(result) => of(result),
        Reply::AdminAction(result) => of(result),
        Reply::SuspensionRecord(result) => of(result),
        Reply::Disputes(result) => of(result),
        Reply::Reconciliation(result) => of(result),
        Reply::Providers(result) => of(result),
        Reply::ReviewQueue(result) => of(result),
        Reply::Audit(result) => of(result),
        Reply::Dashboard(result) => of(result),
        Reply::PlayNow(result) => of(result),
        Reply::CampaignSettings(result) => of(result),
        Reply::LauncherSettings(result) => of(result),
        Reply::StaffEnrolment(result) => of(result),
        Reply::StaffAccepted(result) => of(result),
        Reply::StaffList(result) => of(result),
        Reply::Campaign(result) => of(result),
        Reply::JoinPending(result) => of(result),
        Reply::InvitationCreated(result) => of(result),
        Reply::Left(result) | Reply::JoinHeld(result) => of(result),
        Reply::LobbyOpened(result) => of(result),
        Reply::Lobby(result) => of(result),
        Reply::GameLaunch(result) | Reply::Table(result) => of(result),
        Reply::TableSeen(result) => of(result),
        Reply::LobbyCancelled(result) => of(result),
        Reply::JoinPreview(result) => of(result),
        Reply::Joined(result) => of(result),
        Reply::CodeRequested(result) => of(result),
        Reply::AdminTables(result) => of(result),
        Reply::AdminTable(result) => of(result),
    }
}

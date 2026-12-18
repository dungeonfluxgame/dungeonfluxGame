//! The customer dashboard: balance and trial (with S1's campaign list), add credit and the payment
//! return, pace presets, statements and settings (plan 9.4, 9.7-9.11, J14; decision 26).

mod credit;
mod dashboard;
mod funding;
mod settings;
mod statements;

pub use credit::{AmountChoice, CHECKOUT_POLL_DELAYS_MS, CreditForm, CreditReturn};
#[cfg(test)]
pub use dashboard::TRIAL_POLL_DELAYS_MS;
pub use dashboard::{AssetsScreen, DashboardScreen, PlaySessionsScreen};
pub use funding::{AllocateEdit, FundingScreen, PaceEdit};
pub use settings::{EXPORT_POLL_DELAYS_MS, ExportDownload, SettingsScreen};
pub use statements::{MAXIMUM_STATEMENT_LINES, RangeError, StatementsScreen};
#[cfg(test)]
pub use statements::{civil_days, statement_range_in, statement_ranges_in, statements_csv};

use super::{Effect, Field, Form, Intent, Model, Remote, Screen};
use crate::{
    api::{ApiCall, Reply},
    route::Route,
};

impl Model {
    /// "Try again" on a list that failed to load: the same request, under the filter in force, not
    /// the page's default.
    pub(super) fn retry_filtered_list(&mut self) -> Option<Vec<Effect>> {
        if let Screen::Settings(screen) = &mut self.screen
            && settings::is_export_pending(screen)
        {
            // "Check again": read the status now and, if it is still being prepared, poll on.
            screen.export_polls = 0;
            screen.export_check_pending = true;
            screen.export_check_failed = false;
            return Some(vec![self.api(ApiCall::Settings)]);
        }
        match &self.screen {
            Screen::Assets(screen) if matches!(screen.assets, Remote::Failed(_)) => {
                let kind = screen.kind;
                Some(self.load_assets(kind))
            }
            Screen::Statements(screen) if matches!(screen.lines, Remote::Failed(_)) => {
                Some(self.retry_statements())
            }
            _ => None,
        }
    }

    pub(super) fn enter_customer(&mut self, route: Route) -> Vec<Effect> {
        match route {
            Route::Dashboard => self.enter_dashboard(),
            Route::AddCredit => self.enter_add_credit(),
            Route::CreditReturn { checkout } => self.enter_credit_return(checkout),
            Route::Funding => self.enter_funding(),
            Route::Statements => self.enter_statements(),
            Route::PlaySessions => self.enter_play_sessions(),
            Route::Assets => self.enter_assets(),
            Route::Settings => self.enter_settings(),
            Route::Campaign { .. }
            | Route::Lobby { .. }
            | Route::Play { .. }
            | Route::LauncherNew(_)
            | Route::Join { .. } => self.enter_campaign(route),
            _ => Vec::new(),
        }
    }

    pub(super) fn customer_intent(&mut self, intent: Intent) -> Vec<Effect> {
        if matches!(intent, Intent::ResendVerification) {
            return self.resend_verification();
        }
        match &self.screen {
            Screen::AddCredit(_) => self.credit_intent(intent),
            Screen::Funding(_) => self.funding_intent(intent),
            Screen::Statements(_) => self.statements_intent(intent),
            Screen::PlaySessions(_) | Screen::Assets(_) => self.dashboard_intent(intent),
            Screen::Settings(_) => self.settings_intent(intent),
            _ => self.campaign_intent(intent),
        }
    }

    pub(super) fn edit_customer(&mut self, field: Field, value: &str) -> bool {
        let handled = match &self.screen {
            Screen::AddCredit(_) => self.edit_credit(field, value),
            Screen::Funding(_) => self.edit_funding(field, value),
            Screen::Settings(_) => self.edit_settings(field, value),
            Screen::Statements(_) => self.edit_statements(field, value),
            Screen::Assets(_) => self.edit_assets(field, value),
            _ => false,
        };
        if handled {
            true
        } else {
            self.edit_campaign(field, value)
        }
    }

    pub(super) fn submit_customer(&mut self, form: Form) -> Vec<Effect> {
        match (&self.screen, form) {
            (Screen::AddCredit(_), Form::Credit) => self.submit_credit(),
            (Screen::Funding(_), Form::Pace | Form::Allocate) => self.submit_funding(form),
            (
                Screen::Settings(_),
                Form::Profile
                | Form::ChangeEmail
                | Form::ChangePassword
                | Form::Preferences
                | Form::Export
                | Form::ExportDownload
                | Form::Close,
            ) => self.submit_settings(form),
            (_, form) => self.submit_campaign(form),
        }
    }

    pub(super) fn customer_reply(&mut self, reply: Reply) -> Vec<Effect> {
        match &self.screen {
            Screen::Dashboard(_)
            | Screen::LauncherNew(_)
            | Screen::PlaySessions(_)
            | Screen::Assets(_) => self.dashboard_reply(reply),
            Screen::AddCredit(_) | Screen::CreditReturn(_) => self.credit_reply(reply),
            Screen::Funding(_) => self.funding_reply(reply),
            Screen::Statements(_) => self.statements_reply(reply),
            Screen::Settings(_) => self.settings_reply(reply),
            _ => self.campaign_reply(reply),
        }
    }

    pub(super) fn timer_fired(&mut self) -> Vec<Effect> {
        match &self.screen {
            Screen::Settings(screen) if settings::is_export_pending(screen) => {
                vec![self.api(ApiCall::Settings)]
            }
            Screen::CreditReturn(CreditReturn {
                checkout_id: Some(checkout_id),
                ..
            }) => vec![self.api(ApiCall::Checkout {
                checkout_id: checkout_id.clone(),
            })],
            Screen::Lobby(_) => self.refresh_lobby(),
            Screen::Play(_) => self.refresh_play(),
            Screen::Dashboard(screen) if dashboard::should_poll_overview(&screen.overview) => {
                vec![self.api(ApiCall::Overview)]
            }
            _ => Vec::new(),
        }
    }
}

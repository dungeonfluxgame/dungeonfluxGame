//! Verified-account trial credit granting, backoff retry accounting, and background worker.

use df_commerce::{finance_ids::PayerId, funding::TrialDecision, ledger::CurrencyTag};
use df_finance::service::TrialOutcome;
use df_portal::app_api::ports::{PortError, PortResult};
use df_types::AccountId;

use super::{Finance, PENDING_CHECKOUTS_MICRO_USD_SQL, port::finance_error};

/// Failed trial attempts after which the dashboard says the credit is delayed. The worker keeps
/// retrying, at a growing pause.
pub(super) const TRIAL_DELAYED_AFTER: u32 = 5;
/// The pause after an account's first failed trial attempt; it doubles per failure.
const TRIAL_RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(30);
/// The longest pause between attempts for one account.
const TRIAL_RETRY_LONGEST: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// One trial attempt, from the account read to the ledger commit, gives up after this long.
const TRIAL_ATTEMPT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// Accounts one worker pass attempts; the next pass continues after the last one, so a long
/// outage is worked through in fixed-size steps.
const TRIAL_BATCH: u32 = 50;

/// Why a trial attempt did not finish: the closed vocabulary of `hosted.trial_worker_failed`.
#[derive(Clone, Copy)]
pub(super) enum TrialFailure {
    Port(PortError),
    /// The attempt, including its wait for the finance connection, ran out of time.
    Deadline,
    /// The account store refused the claim and the account is not barred (it may be closing, or
    /// its address changed): the request stays and is tried again after a pause.
    AccountRefused,
}

impl TrialFailure {
    /// The audit value (`telemetry.rs` `TRIAL_ERRORS`).
    fn label(self) -> &'static str {
        match self {
            Self::Port(PortError::Unavailable) => "unavailable",
            Self::Port(PortError::UnknownOutcome) => "unknown_outcome",
            Self::Port(PortError::Forbidden) => "forbidden",
            Self::Port(PortError::NotFound) => "not_found",
            Self::Port(_) => "other",
            Self::Deadline => "deadline",
            Self::AccountRefused => "account_refused",
        }
    }
}

/// The running trial worker; dropping it stops the worker.
pub(crate) struct TrialWorker(tokio::task::JoinHandle<()>);

impl Drop for TrialWorker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Finance {
    /// Grants the account its trial in one ledger transaction (`grant_trial_decision`): the
    /// database admits the account in that same transaction, so the account's claim and the
    /// ledger rows commit or roll back together. The finance connection is held only for that
    /// transaction, never across the account reads or writes around it. The address key is first
    /// made current (a release that verified or changed the address without recording the key is
    /// repaired here; if one changes it again before the claim, the claim refuses and the request
    /// stays). A refusal because the address's key already received a trial bars the account for
    /// good. A claim refused for any other reason leaves the request in place: it may be closing,
    /// or have moved to another address, and a later attempt decides.
    async fn grant_trial(&self, account: AccountId) -> Result<(), TrialFailure> {
        let unavailable = |_| TrialFailure::Port(PortError::Unavailable);
        let Some(key) = self
            .inner
            .accounts
            .ensure_verified_email_key(account)
            .await
            .map_err(unavailable)?
        else {
            return Ok(());
        };
        let outcome = {
            let mut service = self.acquire().await.map_err(TrialFailure::Port)?;
            service
                .grant_trial_decision_with_reserved_query(
                    PayerId::from_array(*account.as_bytes()),
                    key,
                    CurrencyTag::USD,
                    Some(PENDING_CHECKOUTS_MICRO_USD_SQL),
                )
                .await
                .map_err(|error| TrialFailure::Port(finance_error(error)))?
        };
        df_observe::record_audit_line(
            "hosted.trial_decision",
            format!(
                "SPEND trial_decision account={} outcome={}",
                df_commerce::finance_ids::hex(account.as_bytes()),
                trial_outcome_label(&outcome)
            ),
        );
        let accounts = &self.inner.accounts;
        match outcome {
            // The claim recorded the grant and cleared the request in the posting transaction.
            TrialOutcome::Granted(_) => Ok(()),
            TrialOutcome::LedgerRefused(TrialDecision::AlreadyGrantedToEmail) => {
                accounts.bar_trial(account).await.map_err(unavailable)
            }
            // The ledger already holds this account's grant: record it on the account.
            TrialOutcome::LedgerRefused(TrialDecision::AlreadyGrantedToAccount) => accounts
                .settle_trial_from_ledger(account)
                .await
                .map_err(unavailable)?
                .then_some(())
                .ok_or(TrialFailure::Port(PortError::Unavailable)),
            TrialOutcome::LedgerRefused(_) => accounts
                .finish_trial_due(account, &key)
                .await
                .map_err(unavailable),
            TrialOutcome::AccountRefused => {
                accounts
                    .bar_trial_if_address_key_taken(account)
                    .await
                    .map_err(unavailable)?;
                if accounts
                    .is_trial_barred(account)
                    .await
                    .map_err(unavailable)?
                {
                    Ok(())
                } else {
                    Err(TrialFailure::AccountRefused)
                }
            }
        }
    }

    /// One bounded trial attempt for `account`. A failure is counted, paused and audited; the
    /// caller decides whether it matters.
    pub(super) async fn attempt_trial(&self, account: AccountId) -> Result<(), TrialFailure> {
        let accounts = &self.inner.accounts;
        // The failures the attempt begins with: its result applies only while they still stand.
        let seen = accounts
            .trial_standing(account)
            .await
            .map_or(0, |standing| standing.failures);
        let result = tokio::time::timeout(TRIAL_ATTEMPT_DEADLINE, self.grant_trial(account))
            .await
            .unwrap_or(Err(TrialFailure::Deadline));
        match result {
            Ok(()) => {
                let _ = accounts.clear_trial_failures(account, seen).await;
            }
            Err(failure) => {
                // The count and the pause are recorded on the account, so they outlast this
                // process and every replica agrees on them.
                let count = accounts
                    .record_trial_failure(
                        account,
                        seen,
                        df_customer::Clock::now_ms(&df_customer::SystemClock),
                        u64::try_from(TRIAL_RETRY_FIRST.as_millis()).unwrap_or(u64::MAX),
                        u64::try_from(TRIAL_RETRY_LONGEST.as_millis()).unwrap_or(u64::MAX),
                    )
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or(seen.saturating_add(1));
                df_observe::record_audit_line(
                    "hosted.trial_worker_failed",
                    format!(
                        "HOSTED trial_worker_failed account={} attempt={count} error={}",
                        df_commerce::finance_ids::hex(account.as_bytes()),
                        failure.label()
                    ),
                );
            }
        }
        result
    }

    /// The durable step after verification: grants the trial to the accounts the account store
    /// marked due, [`TRIAL_BATCH`] at a time, each pass continuing where the last stopped. One
    /// account's failure is counted and paused, never aborting the others, and never ending its
    /// retries (the pause grows to [`TRIAL_RETRY_LONGEST`]). Returns how many accounts got an
    /// answer.
    pub(crate) async fn grant_due_trials(&self) -> PortResult<usize> {
        let unavailable = |_| PortError::Unavailable;
        self.ensure_connected().await?;
        let now_ms = df_customer::Clock::now_ms(&df_customer::SystemClock);
        let after = self
            .inner
            .trial_cursor
            .lock()
            .map_or(None, |cursor| *cursor);
        let mut due = self
            .inner
            .accounts
            .accounts_due_for_trial(TRIAL_BATCH, after, now_ms)
            .await
            .map_err(unavailable)?;
        if due.is_empty() && after.is_some() {
            due = self
                .inner
                .accounts
                .accounts_due_for_trial(TRIAL_BATCH, None, now_ms)
                .await
                .map_err(unavailable)?;
        }
        if let Ok(mut cursor) = self.inner.trial_cursor.lock() {
            *cursor = (due.len() == TRIAL_BATCH as usize)
                .then(|| due.last().copied())
                .flatten();
        }
        let mut handled = 0;
        for account in due {
            if self.attempt_trial(account).await.is_ok() {
                handled += 1;
            }
        }
        Ok(handled)
    }

    /// Runs [`Self::grant_due_trials`] every `interval` until the handle is dropped.
    pub(crate) fn spawn_trial_worker(&self, interval: std::time::Duration) -> TrialWorker {
        let finance = self.clone();
        TrialWorker(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                if let Err(error) = finance.grant_due_trials().await {
                    df_observe::record_audit_line(
                        "hosted.trial_worker_failed",
                        format!(
                            "HOSTED trial_worker_failed pass error={}",
                            TrialFailure::Port(error).label()
                        ),
                    );
                }
            }
        }))
    }
}

/// The closed audit vocabulary of a trial decision (`telemetry.rs` `TRIAL_OUTCOMES`).
fn trial_outcome_label(outcome: &TrialOutcome) -> &'static str {
    match outcome {
        TrialOutcome::Granted(_) => "granted",
        TrialOutcome::LedgerRefused(TrialDecision::AlreadyGrantedToAccount) => {
            "ledger_refused_account"
        }
        TrialOutcome::LedgerRefused(TrialDecision::AlreadyGrantedToEmail) => "ledger_refused_email",
        TrialOutcome::LedgerRefused(_) => "ledger_refused_other",
        TrialOutcome::AccountRefused => "account_refused",
    }
}

//! `FinancePort` implementation for `Finance` and finance-to-port error mapping.

use df_account_app::{
    api::ProviderSwitch,
    wire::{
        AccountStats, ActionOutcome, BalanceView, ClosureBlocker, DisputeRow, FundingView,
        InstantRange, LedgerEntry, LedgerKind, LineStatus, OverviewView, PacePreset, ProviderRow,
        ReconciliationView, RefundableLot, StatementFilter, StatementsView, TrialView,
    },
};
use df_commerce::finance_ids::PayerId;
use df_customer::AccountStore;
use df_portal::app_api::ports::{
    AccountReviewSearch, AllocationReplay, FinancePort, FinanceSummary, FundingTarget, OperatorAct,
    PortError, PortResult,
};
use df_types::{AccountId, CampaignId, OperationId, SessionId};

use super::{Finance, trials::TRIAL_DELAYED_AFTER};

pub(super) fn finance_error(error: df_finance::service::FinanceError) -> PortError {
    use df_commerce::dispute::DisputeRefusal;
    use df_commerce::funding_flows::FundingRefusal;
    use df_commerce::settlement::SettleRefusal;
    match error {
        df_finance::service::FinanceError::Funding(
            FundingRefusal::BalanceCapExceeded | FundingRefusal::SessionPoolCapExceeded,
        )
        | df_finance::service::FinanceError::Dispute(DisputeRefusal::BalanceCapExceeded)
        | df_finance::service::FinanceError::Settle(SettleRefusal::BalanceCapExceeded) => {
            df_observe::record_audit_line(
                "hosted.finance_balance_cap_exceeded",
                "SPEND finance_balance_cap_exceeded".to_owned(),
            );
            PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange)
        }
        df_finance::service::FinanceError::Funding(_) => {
            df_observe::record_audit_line(
                "hosted.finance_unavailable",
                "HOSTED finance_unavailable".to_owned(),
            );
            PortError::Forbidden
        }
        _ => {
            df_observe::record_audit_line(
                "hosted.finance_unavailable",
                "HOSTED finance_unavailable".to_owned(),
            );
            PortError::UnknownOutcome
        }
    }
}

/// The port error of ending an unstarted lobby. A started table is `TableRunning`, a lobby that
/// ended without this cancellation is `TableAlreadyOpen` (the offer is stale), and not being the
/// host is `Forbidden`.
pub(super) fn cancel_lobby_error(error: df_finance::host_funding::Error) -> PortError {
    use df_account_app::wire::Refusal;
    match error {
        df_finance::host_funding::Error::NotHost => PortError::Forbidden,
        df_finance::host_funding::Error::NotInLobby => PortError::Refused(Refusal::TableRunning),
        df_finance::host_funding::Error::Closed => PortError::Refused(Refusal::TableAlreadyOpen),
        other => host_funding_error(other),
    }
}

pub(super) fn host_funding_error(error: df_finance::host_funding::Error) -> PortError {
    use df_finance::host_funding::Error;
    let (reason, refusal) = match error {
        Error::Finance(error) => return finance_error(error),
        Error::NotHost => ("not_host", PortError::NotFound),
        Error::RestrictedAccount => ("restricted_account", PortError::Forbidden),
        Error::PriceUnavailable => ("price_unavailable", PortError::Unavailable),
        Error::StalePriceVersion => (
            "stale_price",
            PortError::Because(
                df_account_app::wire::ErrorCode::StaleForm,
                df_account_app::wire_campaign::Reason::StaleRevision,
            ),
        ),
        Error::InvalidConsent | Error::ConsentRequired => (
            "consent_required",
            PortError::Refused(df_account_app::wire::Refusal::ConsentRequired),
        ),
        Error::InsufficientCredit => (
            "insufficient_credit",
            PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange),
        ),
        Error::NotInLobby | Error::Closed => ("session_closed", PortError::Forbidden),
    };
    df_observe::record_audit_line(
        "hosted.host_funding_refused",
        format!("SPEND host_funding_refused reason={reason}"),
    );
    refusal
}

impl FinancePort for Finance {
    async fn cancel_host_lobby(&self, account: AccountId, session: SessionId) -> PortResult<()> {
        let mut service = self.acquire().await?;
        // One transaction ends the session and releases its credit, so no failure strands credit.
        service
            .cancel_host_lobby(
                df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                PayerId::from_array(*account.as_bytes()),
            )
            .await
            .map_err(cancel_lobby_error)?;
        df_observe::record_audit_line(
            "hosted.session_cancelled_before_start",
            format!(
                "SESSION cancelled_before_start session={}",
                df_commerce::finance_ids::hex(session.as_bytes())
            ),
        );
        Ok(())
    }

    async fn host_credit(
        &self,
        account: AccountId,
        session: SessionId,
    ) -> PortResult<Option<df_account_app::wire_campaign::HostCreditView>> {
        let service = self.acquire().await?;
        match service
            .host_quote(
                df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                PayerId::from_array(*account.as_bytes()),
            )
            .await
        {
            Ok(quote) => Ok(Some(df_account_app::wire_campaign::HostCreditView {
                price_version: *quote.price_version.as_bytes(),
                hourly_micro_dollars: quote.hourly_micro_dollars,
                available_micro_dollars: quote.available_micro_dollars,
                cap_micro_dollars: quote.cap_micro_dollars,
                terms_version: df_finance::host_funding::CONSENT_TERMS_VERSION,
                consented_at_ms: quote.consented_at_ms,
                is_fundable: quote.is_fundable,
            })),
            Err(df_finance::host_funding::Error::NotHost) => Ok(None),
            Err(df_finance::host_funding::Error::PriceUnavailable) => {
                df_observe::record_audit_line(
                    "hosted.host_price_unavailable",
                    format!(
                        "SPEND host_price_unavailable session={}",
                        df_commerce::finance_ids::hex(session.as_bytes())
                    ),
                );
                Ok(None)
            }
            Err(error) => Err(host_funding_error(error)),
        }
    }

    async fn consent_host_credit(
        &self,
        account: AccountId,
        session: SessionId,
        request: df_account_app::wire_campaign::HostConsentRequest,
        operation: OperationId,
    ) -> PortResult<()> {
        self.acquire()
            .await?
            .record_host_consent(df_finance::host_funding::ConsentCommand {
                session: df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                account: PayerId::from_array(*account.as_bytes()),
                operation: df_commerce::finance_ids::OperationKey::from_array(
                    *operation.as_bytes(),
                ),
                price_version: df_commerce::finance_ids::PriceVersionId::from_array(
                    request.price_version,
                ),
                hourly_micro_dollars: request.hourly_micro_dollars,
                cap_micro_dollars: request.cap_micro_dollars,
                terms_version: request.terms_version,
            })
            .await
            .map_err(host_funding_error)
    }

    async fn overview(&self, account: AccountId, is_verified: bool) -> PortResult<OverviewView> {
        let record = self
            .inner
            .accounts
            .account(account)
            .await
            .map_err(|_| PortError::Unavailable)?
            .ok_or(PortError::NotFound)?;
        // Showing the balance never depends on the trial: an attempt that fails or times out is
        // recorded on the account and retried later by the worker, and the credit shows as
        // pending or delayed. The connection is repaired first, so a lost one is not counted as
        // the account's failure, and an attempt takes it only for its own ledger transaction.
        let now_ms = df_customer::Clock::now_ms(&df_customer::SystemClock);
        let standing = self.inner.accounts.trial_standing(account).await.ok();
        let connected = self.ensure_connected().await;
        if is_verified
            && record.is_verified
            && connected.is_ok()
            && standing.is_some_and(|standing| {
                !standing.is_settled && standing.retry_after_ms.is_none_or(|after| after <= now_ms)
            })
        {
            let _ = self.attempt_trial(account).await;
        }
        connected?;
        // Read again after the attempt; a failed read shows the credit as delayed, whichever
        // read it was.
        let standing = self.inner.accounts.trial_standing(account).await.ok();
        // One typed read, so the balance and the trial lot come from one snapshot.
        let overview = {
            let service = self.acquire().await?;
            service
                .account_overview(PayerId::from_array(*account.as_bytes()))
                .await
                .map_err(|_| PortError::Unavailable)?
        };
        let trial = match overview.trial_lot {
            Some(lot) if lot.remaining_micro_dollars == 0 => TrialView::Spent {
                granted_micro_dollars: lot.granted_micro_dollars,
            },
            Some(lot) => TrialView::Active {
                granted_micro_dollars: lot.granted_micro_dollars,
                remaining_micro_dollars: lot.remaining_micro_dollars,
            },
            None if !record.is_verified => TrialView::AwaitingVerification {
                amount_micro_dollars: df_commerce::funding::TrialPolicy::default()
                    .amount_micro_dollars,
            },
            None => match standing {
                Some(standing) if standing.is_barred => TrialView::NotEligible,
                Some(standing) if standing.failures >= TRIAL_DELAYED_AFTER => TrialView::Delayed,
                Some(standing) if standing.failures > 0 || standing.is_due => TrialView::Pending,
                _ => TrialView::Delayed,
            },
        };
        Ok(OverviewView {
            balance: BalanceView {
                purchased_available_micro_dollars: overview.purchased_available_micro_dollars,
                promotional_available_micro_dollars: overview.promotional_available_micro_dollars,
                allocated_micro_dollars: overview.allocated_micro_dollars,
                reserved_micro_dollars: overview.reserved_micro_dollars,
                consumed_this_month_micro_dollars: overview.consumed_this_month_micro_dollars,
            },
            trial,
        })
    }

    async fn funding(
        &self,
        account: AccountId,
        targets: &[FundingTarget],
    ) -> PortResult<FundingView> {
        self.funding_view(account, targets).await
    }

    async fn set_pace(
        &self,
        account: AccountId,
        campaign: CampaignId,
        preset: PacePreset,
        custom_ceiling_cents_per_hour: Option<u32>,
        operation: OperationId,
    ) -> PortResult<()> {
        self.change_pace(
            account,
            campaign,
            preset,
            custom_ceiling_cents_per_hour,
            operation,
        )
        .await
    }

    async fn allocation_replay(
        &self,
        account: AccountId,
        session: SessionId,
        operation: OperationId,
        amount_cents: u32,
    ) -> PortResult<AllocationReplay> {
        self.replay_of_allocation(account, session, operation, amount_cents)
            .await
    }

    async fn allocate(
        &self,
        account: AccountId,
        session: SessionId,
        amount_cents: u32,
        operation: OperationId,
    ) -> PortResult<()> {
        self.allocate_to_table(account, session, amount_cents, operation)
            .await
    }

    async fn statements(
        &self,
        account: AccountId,
        cursor: Option<&str>,
    ) -> PortResult<StatementsView> {
        self.statement_view(account, StatementFilter::All, &[], cursor)
            .await
    }

    async fn statements_filtered(
        &self,
        account: AccountId,
        filter: StatementFilter,
        ranges: &[InstantRange],
        cursor: Option<&str>,
    ) -> PortResult<StatementsView> {
        self.statement_view(account, filter, ranges, cursor).await
    }

    async fn account_stats(&self, account: AccountId, _now_ms: u64) -> PortResult<AccountStats> {
        self.money_stats(account).await
    }

    async fn operator_account_totals(
        &self,
        _account: AccountId,
    ) -> PortResult<(u64, u64, Option<u64>)> {
        crate::ports::unavailable("F")
    }

    async fn closure_blockers(&self, account: AccountId) -> PortResult<Vec<ClosureBlocker>> {
        self.money_closure_blockers(account).await
    }

    async fn operator_summary(&self) -> PortResult<FinanceSummary> {
        crate::ports::unavailable("F")
    }

    async fn operator_balance(&self, _account: AccountId) -> PortResult<u64> {
        crate::ports::unavailable("F")
    }

    /// The operator's view of one account's open reviews (#1974): each external refund the
    /// available credit could not cover shows as a pending refund line carrying its open
    /// shortfall. The journal lines and the refundable lots are not read yet, so that list is
    /// empty.
    async fn operator_ledger(
        &self,
        account: AccountId,
    ) -> PortResult<(Vec<LedgerEntry>, Vec<RefundableLot>)> {
        let service = self.acquire().await?;
        let reviews = service
            .open_account_reviews(PayerId::from_array(*account.as_bytes()))
            .await
            .map_err(|_| PortError::Unavailable)?;
        let entries = reviews
            .into_iter()
            .map(|review| {
                // A malformed row is refused, never shown with a wrapped or defaulted amount.
                let open = review.open_micro_dollars().ok_or(PortError::Unavailable)?;
                let at_ms =
                    u64::try_from(review.raised_at_ms).map_err(|_| PortError::Unavailable)?;
                Ok(LedgerEntry {
                    entry_id: format!("review:{}:{}", review.processor, review.refund_ref),
                    at_ms,
                    kind: LedgerKind::Refund,
                    campaign_name: None,
                    retail_micro_dollars: open,
                    table_fee_micro_dollars: 0,
                    multiplier_permille: 1000,
                    provider: Some(review.processor),
                    provider_cost_micro_dollars: 0,
                    price_version: String::new(),
                    status: LineStatus::Pending,
                })
            })
            .collect::<PortResult<Vec<_>>>()?;
        Ok((entries, Vec::new()))
    }

    async fn refund(
        &self,
        _act: OperatorAct,
        _account: AccountId,
        _lot_id: &str,
        _amount_cents: u32,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("F")
    }

    async fn goodwill_credit(
        &self,
        _act: OperatorAct,
        _account: AccountId,
        _amount_cents: u32,
        _support_case: &str,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("F")
    }

    async fn disputes(&self) -> PortResult<Vec<DisputeRow>> {
        crate::ports::unavailable("F")
    }

    /// Every account's review rows the search names (#1974), read on the finance connection
    /// (`df_finance` may read `finance.account_review`). A malformed row answers `Unavailable`.
    async fn account_reviews(
        &self,
        search: AccountReviewSearch,
    ) -> PortResult<Vec<df_account_app::wire::AccountReviewView>> {
        use df_account_app::wire::{AccountReviewReason, AccountReviewView};
        use df_commerce::hold_back::{ReviewReason, ReviewStatus};
        let after = match search.after {
            Some((at, processor, refund_ref)) => Some((
                i64::try_from(at).map_err(|_| PortError::Unavailable)?,
                processor,
                refund_ref,
            )),
            None => None,
        };
        let query = df_finance::refunds::ReviewQuery {
            payer: search
                .account
                .map(|account| PayerId::from_array(*account.as_bytes())),
            refund_ref: search.refund_ref,
            include_resolved: search.include_resolved,
            after,
            limit: search.limit,
        };
        let service = self.acquire().await?;
        let rows = service
            .account_reviews(&query)
            .await
            .map_err(|_| PortError::Unavailable)?;
        rows.into_iter()
            .map(|review| {
                Ok(AccountReviewView {
                    account_id: review.payer.hex(),
                    lot_id: review.lot.hex(),
                    reason: match review.reason {
                        ReviewReason::ExternalRefundOverAvailable => {
                            AccountReviewReason::ExternalRefundOverAvailable
                        }
                        ReviewReason::DisputeCorrectionUnbooked => {
                            AccountReviewReason::DisputeCorrectionUnbooked
                        }
                    },
                    shortfall_micro_dollars: review.shortfall_micro_dollars,
                    resolved_micro_dollars: review.resolved_micro_dollars,
                    open: review.status == ReviewStatus::Open,
                    raised_at_ms: u64::try_from(review.raised_at_ms)
                        .map_err(|_| PortError::Unavailable)?,
                    processor: review.processor,
                    refund_ref: review.refund_ref,
                    release_unavailable: Some(
                        df_account_app::wire::REVIEW_RELEASE_UNAVAILABLE.to_owned(),
                    ),
                })
            })
            .collect()
    }

    async fn dispute_evidence(
        &self,
        _act: OperatorAct,
        _dispute_id: &str,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("F")
    }

    async fn reconciliation(&self) -> PortResult<ReconciliationView> {
        crate::ports::unavailable("F")
    }

    async fn providers(&self) -> PortResult<Vec<ProviderRow>> {
        crate::ports::unavailable("F")
    }

    async fn switch_provider(
        &self,
        _act: OperatorAct,
        _provider_id: &str,
        _switch: ProviderSwitch,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("F")
    }
}

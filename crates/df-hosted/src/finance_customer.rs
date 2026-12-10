//! The customer's credit pages on the real ledger: the statement with its totals, the account's
//! spend, the closure blockers, the table pace and spending limits, and adding credit to a table.
//! The money reads are `df_finance::customer_reads`; campaign names and paces come from the
//! campaign owner, which also holds the pace a host chose.

use std::collections::{BTreeMap, HashMap};

use df_account_app::wire::{
    AccountStats, CampaignFunding, CampaignSpend, ClosureBlocker, Direction, FundingView,
    FundsState, InstantRange, LineStatus, MonthlySummary, PacePreset, PresetOffer, Quantity,
    Refusal, SessionFunding, StatementCategory, StatementFilter, StatementLine, StatementTotals,
    StatementsView,
};
use df_commerce::finance_ids::{OperationKey, PayerId, SessionKey, hex};
use df_finance::customer_reads as reads;
use df_portal::app_api::ports::{AllocationReplay, FundingTarget, PortError, PortResult};
use df_types::{AccountId, CampaignId, OperationId, SessionId};

use super::Finance;

/// Statement lines in one page.
const STATEMENT_PAGE_LINES: u32 = 50;
/// A customer cent is this many micro-dollars.
const MICRO_DOLLARS_PER_CENT: u64 = 10_000;
/// The smallest hourly maximum a host may set for a custom pace, in cents: one cent.
const CUSTOM_MINIMUM_CENTS_PER_HOUR: u32 = 1;

fn payer(account: AccountId) -> PayerId {
    PayerId::from_array(*account.as_bytes())
}

/// The whole spending page, the wait for the ledger connection included, answers within this.
const FUNDING_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// A read that failed leaves nothing changed, so it is `Unavailable`.
fn read_failed(error: reads::ReadError) -> PortError {
    let (cause, sqlstate) = match error {
        reads::ReadError::Unavailable {
            sqlstate: Some(code),
        } => ("database", code),
        reads::ReadError::Unavailable { sqlstate: None } => ("connection", "none".to_owned()),
        reads::ReadError::InvalidRecord => ("invalid_record", "none".to_owned()),
    };
    df_observe::record_audit_line(
        "hosted.finance_unavailable",
        format!("HOSTED finance_unavailable cause={cause} sqlstate={sqlstate}"),
    );
    PortError::Unavailable
}

/// The balance read of the ledger failed: nothing changed.
fn overview_failed(error: df_finance::service::FinanceError) -> PortError {
    read_failed(reads::ReadError::Unavailable {
        sqlstate: error.sqlstate().map(str::to_owned),
    })
}

fn cents(micro_dollars: u64) -> PortResult<u32> {
    u32::try_from(micro_dollars.div_ceil(MICRO_DOLLARS_PER_CENT))
        .map_err(|_| PortError::Unavailable)
}

const fn category(category: reads::StatementCategory) -> StatementCategory {
    match category {
        reads::StatementCategory::TableTime => StatementCategory::TableTime,
        reads::StatementCategory::Narration => StatementCategory::Narration,
        reads::StatementCategory::SceneImage => StatementCategory::SceneImage,
        reads::StatementCategory::Portrait => StatementCategory::Portrait,
        reads::StatementCategory::Music => StatementCategory::Music,
        reads::StatementCategory::Purchase => StatementCategory::Purchase,
        reads::StatementCategory::TrialCredit => StatementCategory::TrialCredit,
        reads::StatementCategory::GoodwillCredit => StatementCategory::GoodwillCredit,
        reads::StatementCategory::TechnicalCredit => StatementCategory::TechnicalCredit,
        reads::StatementCategory::Refund => StatementCategory::Refund,
    }
}

const fn line_status(status: reads::StatementStatus) -> LineStatus {
    match status {
        reads::StatementStatus::Settled => LineStatus::Settled,
        reads::StatementStatus::Pending => LineStatus::Pending,
        reads::StatementStatus::Refunded => LineStatus::Refunded,
    }
}

const fn direction(direction: reads::StatementDirection) -> Direction {
    match direction {
        reads::StatementDirection::Credit => Direction::Credit,
        reads::StatementDirection::Charge => Direction::Charge,
    }
}

/// Totals, months and spend per campaign from the sums of the whole filtered range.
fn summaries(
    sums: &[reads::StatementSum],
    names: &HashMap<[u8; 16], String>,
) -> (StatementTotals, Vec<MonthlySummary>, Vec<CampaignSpend>) {
    // Spend per campaign, by campaign: two campaigns with one name stay two entries.
    let mut totals = StatementTotals::default();
    let mut months: Vec<MonthlySummary> = Vec::new();
    let mut per_campaign: BTreeMap<[u8; 16], u64> = BTreeMap::new();
    for sum in sums {
        let mut month = MonthlySummary {
            month: sum.month.clone(),
            topped_up_micro_dollars: 0,
            promotional_granted_micro_dollars: 0,
            spent_micro_dollars: 0,
            refunded_micro_dollars: 0,
        };
        let amount = sum.micro_dollars;
        match (sum.category, sum.direction) {
            (reads::StatementCategory::Refund, _) => {
                totals.refunded_micro_dollars += amount;
                month.refunded_micro_dollars = amount;
            }
            (reads::StatementCategory::Purchase, reads::StatementDirection::Credit) => {
                totals.topped_up_micro_dollars += amount;
                month.topped_up_micro_dollars = amount;
            }
            (
                reads::StatementCategory::TrialCredit
                | reads::StatementCategory::GoodwillCredit
                | reads::StatementCategory::TechnicalCredit,
                reads::StatementDirection::Credit,
            ) => {
                totals.promotional_granted_micro_dollars += amount;
                month.promotional_granted_micro_dollars = amount;
            }
            (_, reads::StatementDirection::Charge) => {
                totals.spent_micro_dollars += amount;
                month.spent_micro_dollars = amount;
                if let Some(id) = sum.campaign.filter(|id| names.contains_key(id)) {
                    *per_campaign.entry(id).or_default() += amount;
                }
            }
            _ => {}
        }
        // The sums arrive newest month first, so a month is added to its entry in that order.
        match months.iter_mut().find(|entry| entry.month == month.month) {
            Some(entry) => {
                entry.topped_up_micro_dollars += month.topped_up_micro_dollars;
                entry.promotional_granted_micro_dollars += month.promotional_granted_micro_dollars;
                entry.spent_micro_dollars += month.spent_micro_dollars;
                entry.refunded_micro_dollars += month.refunded_micro_dollars;
            }
            None => months.push(month),
        }
    }
    let mut per_campaign: Vec<CampaignSpend> = per_campaign
        .into_iter()
        .filter_map(|(id, spent_micro_dollars)| {
            Some(CampaignSpend {
                campaign_name: names.get(&id)?.clone(),
                spent_micro_dollars,
            })
        })
        .collect();
    per_campaign.sort_by_key(|entry| std::cmp::Reverse(entry.spent_micro_dollars));
    (totals, months, per_campaign)
}

impl Finance {
    /// Whether the effective published price version (the one quotes use now) is approved, that
    /// is, not a proposed pilot. A new checkout is created only while this holds.
    pub(crate) async fn new_purchases_allowed(&self) -> PortResult<bool> {
        self.ensure_connected().await?;
        let service = self.inner.service.lock().await;
        Ok(service
            .published_presets()
            .await
            .map_err(read_failed)?
            .is_some_and(|presets| !presets.is_proposed_pilot))
    }

    fn campaign_owner(&self) -> PortResult<std::sync::Arc<crate::campaigns::Campaigns>> {
        self.inner
            .campaigns
            .get()
            .and_then(std::sync::Weak::upgrade)
            .ok_or(PortError::Unavailable)
    }

    /// What each of `sessions` cost the account, for the play history.
    pub(crate) async fn session_spends(
        &self,
        account: AccountId,
        sessions: &[SessionId],
    ) -> PortResult<Vec<(SessionId, u64)>> {
        if sessions.is_empty() {
            return Ok(Vec::new());
        }
        self.ensure_connected().await?;
        let keys: Vec<SessionKey> = sessions
            .iter()
            .map(|session| SessionKey::from_array(*session.as_bytes()))
            .collect();
        self.inner
            .service
            .lock()
            .await
            .session_spends(payer(account), &keys)
            .await
            .map_err(read_failed)?
            .into_iter()
            .map(|(session, spent)| {
                SessionId::from_bytes(session.as_bytes())
                    .map(|session| (session, spent))
                    .map_err(|_| PortError::Unavailable)
            })
            .collect()
    }

    /// One statement page and the sums of the whole filtered range.
    pub(super) async fn statement_view(
        &self,
        account: AccountId,
        filter: StatementFilter,
        ranges: &[InstantRange],
        cursor: Option<&str>,
    ) -> PortResult<StatementsView> {
        let after = cursor
            .map(|text| reads::StatementCursor::parse(text).ok_or(PortError::NotFound))
            .transpose()?;
        let filter = match filter {
            StatementFilter::All => reads::StatementFilter::All,
            StatementFilter::TopUps => reads::StatementFilter::TopUps,
            StatementFilter::Spend => reads::StatementFilter::Spend,
        };
        self.ensure_connected().await?;
        let page = self
            .inner
            .service
            .lock()
            .await
            .statement_page(
                payer(account),
                filter,
                &ranges
                    .iter()
                    .map(|range| {
                        (
                            i64::try_from(range.from_ms).unwrap_or(i64::MAX),
                            i64::try_from(range.to_ms).unwrap_or(i64::MAX),
                        )
                    })
                    .collect::<Vec<_>>(),
                after,
                STATEMENT_PAGE_LINES,
            )
            .await
            .map_err(read_failed)?;
        let mut campaigns: Vec<[u8; 16]> = page
            .rows
            .iter()
            .filter_map(|row| row.campaign)
            .chain(page.sums.iter().filter_map(|sum| sum.campaign))
            .collect();
        campaigns.sort_unstable();
        campaigns.dedup();
        let campaigns: Vec<CampaignId> = campaigns
            .iter()
            .filter_map(|id| CampaignId::from_bytes(id).ok())
            .collect();
        let names: HashMap<[u8; 16], String> = if campaigns.is_empty() {
            HashMap::new()
        } else {
            self.campaign_owner()?
                .campaign_labels(&campaigns)
                .await?
                .into_iter()
                .map(|label| (*label.campaign.as_bytes(), label.name))
                .collect()
        };
        let (totals, monthly, per_campaign) = summaries(&page.sums, &names);
        Ok(StatementsView {
            lines: page
                .rows
                .iter()
                .map(|row| StatementLine {
                    line_id: hex(&row.entry),
                    at_ms: row.at_ms,
                    category: category(row.category),
                    campaign_name: row.campaign.and_then(|id| names.get(&id).cloned()),
                    quantity: Quantity::None,
                    direction: direction(row.direction),
                    amount_micro_dollars: row.amount_micro_dollars,
                    status: line_status(row.status),
                })
                .collect(),
            next_cursor: page.next.map(|next| next.render()),
            totals,
            monthly,
            per_campaign,
        })
    }

    /// The money parts of the dashboard stats: this month's spend and the lifetime spend.
    pub(super) async fn money_stats(&self, account: AccountId) -> PortResult<AccountStats> {
        self.ensure_connected().await?;
        let spent = self
            .inner
            .service
            .lock()
            .await
            .spend_summary(payer(account))
            .await
            .map_err(read_failed)?;
        Ok(AccountStats {
            spent_this_month_micro_dollars: spent.this_month_micro_dollars,
            spent_lifetime_micro_dollars: spent.lifetime_micro_dollars,
            spent_at_tables_micro_dollars: spent.at_tables_micro_dollars,
            ..AccountStats::default()
        })
    }

    /// What the money side requires before the account can close: all live purchased liability
    /// (`2110`, `2120`, `2140`, `2150`, `2160`, `2500`), all active holds (`2130`, `2150`,
    /// `2230`), open disputes, and any open replayable Stripe/PayPal/development checkouts,
    /// read in one `finance.payer:<hex>`-locked transaction.
    pub(super) async fn money_closure_blockers(
        &self,
        account: AccountId,
    ) -> PortResult<Vec<ClosureBlocker>> {
        self.ensure_connected().await?;
        let mut service = self.inner.service.lock().await;
        let summary = service
            .closure_money_summary_with_pending_checkouts(
                payer(account),
                Some(super::PENDING_CHECKOUTS_MICRO_USD_SQL),
            )
            .await
            .map_err(overview_failed)?;
        Ok(closure_blockers_from_summary(summary))
    }

    /// The published preset prices, each campaign's pace and the pot of each live table, within
    /// [`FUNDING_DEADLINE`] altogether.
    ///
    /// A table with open funding shows the policy its funding was opened with (the pace and the
    /// hourly maximum of its pinned price version), which is what an allocation consents to. Only
    /// a campaign with no open funding shows the pace its host chose, the default for its next
    /// table.
    pub(super) async fn funding_view(
        &self,
        account: AccountId,
        targets: &[FundingTarget],
    ) -> PortResult<FundingView> {
        match tokio::time::timeout(FUNDING_DEADLINE, self.funding_view_now(account, targets)).await
        {
            Ok(view) => view,
            Err(_) => {
                df_observe::record_audit_line(
                    "hosted.finance_unavailable",
                    "HOSTED finance_unavailable cause=funding_deadline".to_owned(),
                );
                Err(PortError::Unavailable)
            }
        }
    }

    async fn funding_view_now(
        &self,
        account: AccountId,
        targets: &[FundingTarget],
    ) -> PortResult<FundingView> {
        let ids: Vec<CampaignId> = targets.iter().map(|target| target.campaign).collect();
        let labels: HashMap<[u8; 16], crate::campaign_sessions::CampaignLabel> = if ids.is_empty() {
            HashMap::new()
        } else {
            self.campaign_owner()?
                .campaign_labels(&ids)
                .await?
                .into_iter()
                .map(|label| (*label.campaign.as_bytes(), label))
                .collect()
        };
        let live: Vec<SessionKey> = targets
            .iter()
            .filter_map(|target| target.live_session)
            .map(|session| SessionKey::from_array(*session.as_bytes()))
            .collect();
        self.ensure_connected().await?;
        let (presets, pots) = {
            let service = self.inner.service.lock().await;
            let presets = service
                .published_presets()
                .await
                .map_err(read_failed)?
                .ok_or(PortError::Unavailable)?;
            let pots = if live.is_empty() {
                Vec::new()
            } else {
                service
                    .session_pots(&live, payer(account))
                    .await
                    .map_err(read_failed)?
            };
            (presets, pots)
        };
        let preset_cents = |preset: PacePreset| -> PortResult<Option<u32>> {
            Ok(match preset {
                PacePreset::Story => Some(cents(presets.story_micro_dollars)?),
                PacePreset::Immersive => Some(cents(presets.immersive_micro_dollars)?),
                PacePreset::Cinematic => Some(cents(presets.cinematic_micro_dollars)?),
                PacePreset::Custom => None,
            })
        };
        let mut campaigns = Vec::with_capacity(targets.len());
        for target in targets {
            let Some(label) = labels.get(target.campaign.as_bytes()) else {
                continue;
            };
            let pot = target.live_session.and_then(|session| {
                pots.iter()
                    .find(|(key, _)| key.as_bytes() == session.as_bytes())
                    .map(|(_, pot)| *pot)
            });
            let (preset, ceiling) = match (pot, label.spend_preset.as_str()) {
                // An open table is labelled by the pace it was opened at, which its funding
                // recorded.
                (Some(pot), _) => (
                    match pot.pace {
                        reads::PinnedPace::Story => PacePreset::Story,
                        reads::PinnedPace::Immersive => PacePreset::Immersive,
                        reads::PinnedPace::Cinematic => PacePreset::Cinematic,
                        reads::PinnedPace::Custom => PacePreset::Custom,
                    },
                    Some(cents(pot.hourly_ceiling_micro_dollars)?),
                ),
                (None, "story") => (PacePreset::Story, preset_cents(PacePreset::Story)?),
                (None, "immersive") => {
                    (PacePreset::Immersive, preset_cents(PacePreset::Immersive)?)
                }
                (None, "cinematic") => {
                    (PacePreset::Cinematic, preset_cents(PacePreset::Cinematic)?)
                }
                (None, "custom") => (
                    PacePreset::Custom,
                    label
                        .custom_hourly_micro_dollars
                        .and_then(|micro| u64::try_from(micro).ok())
                        .map(cents)
                        .transpose()?,
                ),
                _ => return Err(PortError::Unavailable),
            };
            let session = target
                .live_session
                .map(|session| session_funding(session, pot, ceiling.unwrap_or(0)));
            campaigns.push(CampaignFunding {
                campaign_id: hex(target.campaign.as_bytes()),
                name: target.name.clone(),
                can_choose_pace: target.can_choose_pace,
                preset,
                ceiling_cents_per_hour: ceiling.ok_or(PortError::Unavailable)?,
                session,
            });
        }
        Ok(FundingView {
            presets: [
                PacePreset::Story,
                PacePreset::Immersive,
                PacePreset::Cinematic,
                PacePreset::Custom,
            ]
            .into_iter()
            .map(|preset| {
                Ok(PresetOffer {
                    preset,
                    ceiling_cents_per_hour: preset_cents(preset)?,
                })
            })
            .collect::<PortResult<Vec<_>>>()?,
            is_proposed_pricing: presets.is_proposed_pilot,
            custom_minimum_cents_per_hour: CUSTOM_MINIMUM_CENTS_PER_HOUR,
            custom_maximum_cents_per_hour: custom_maximum_cents()?,
            campaigns,
        })
    }

    /// Changes the pace of a campaign the account hosts.
    pub(super) async fn change_pace(
        &self,
        account: AccountId,
        campaign: CampaignId,
        preset: PacePreset,
        custom_ceiling_cents_per_hour: Option<u32>,
        operation: OperationId,
    ) -> PortResult<()> {
        use df_campaign::draft::SpendPreset;
        let (spend_preset, custom_hourly_micro_dollars) = match preset {
            PacePreset::Story => (SpendPreset::Story, None),
            PacePreset::Immersive => (SpendPreset::Immersive, None),
            PacePreset::Cinematic => (SpendPreset::Cinematic, None),
            PacePreset::Custom => {
                let cents = custom_ceiling_cents_per_hour
                    .filter(|cents| {
                        (CUSTOM_MINIMUM_CENTS_PER_HOUR..=custom_maximum_cents().unwrap_or(0))
                            .contains(cents)
                    })
                    .ok_or(PortError::Refused(Refusal::CeilingOutOfRange))?;
                (
                    SpendPreset::Custom,
                    Some(u64::from(cents) * MICRO_DOLLARS_PER_CENT),
                )
            }
        };
        self.campaign_owner()?
            .set_table_pace(
                account,
                campaign,
                spend_preset,
                custom_hourly_micro_dollars,
                operation,
            )
            .await
    }

    /// Whether an allocation with this operation was applied, and if it was this table and amount.
    pub(super) async fn replay_of_allocation(
        &self,
        account: AccountId,
        session: SessionId,
        operation: OperationId,
        amount_cents: u32,
    ) -> PortResult<AllocationReplay> {
        self.ensure_connected().await?;
        Ok(
            match self
                .inner
                .service
                .lock()
                .await
                .applied_allocation(
                    payer(account),
                    SessionKey::from_array(*session.as_bytes()),
                    OperationKey::from_array(*operation.as_bytes()),
                    u64::from(amount_cents) * MICRO_DOLLARS_PER_CENT,
                )
                .await
                .map_err(read_failed)?
            {
                reads::AppliedAllocation::No => AllocationReplay::NotApplied,
                reads::AppliedAllocation::Same => AllocationReplay::Same,
                reads::AppliedAllocation::Different => AllocationReplay::Different,
            },
        )
    }

    /// Moves the account's own credit into a live table's pot, on the table's own spending limits.
    /// The ledger decides in one transaction (membership included); a repeat of an applied
    /// operation answers as the first did.
    pub(super) async fn allocate_to_table(
        &self,
        account: AccountId,
        session: SessionId,
        amount_cents: u32,
        operation: OperationId,
    ) -> PortResult<()> {
        use df_commerce::funding_flows::FundingRefusal;
        self.ensure_connected().await?;
        let outcome = self
            .inner
            .service
            .lock()
            .await
            .allocate_at_session_policy(
                payer(account),
                SessionKey::from_array(*session.as_bytes()),
                OperationKey::from_array(*operation.as_bytes()),
                u64::from(amount_cents) * MICRO_DOLLARS_PER_CENT,
            )
            .await;
        match outcome {
            Ok(reads::AllocateOutcome::Applied | reads::AllocateOutcome::Replayed) => Ok(()),
            Err(reads::AllocateError::NotMember) => Err(PortError::NotFound),
            // A table the account belongs to that has no funding yet: say so, as a refusal.
            Err(reads::AllocateError::SessionNotOpen) => Err(PortError::NOT_FUNDED),
            Err(reads::AllocateError::RequestConflict) => Err(PortError::OPERATION_REUSED),
            Err(reads::AllocateError::Refused(
                FundingRefusal::Draw(_)
                | FundingRefusal::NothingToAllocate
                | FundingRefusal::SessionPoolCapExceeded
                | FundingRefusal::BalanceCapExceeded
                | FundingRefusal::AmountOverflow,
            )) => Err(PortError::Refused(Refusal::AmountOutOfRange)),
            Err(reads::AllocateError::Refused(_)) => Err(PortError::Forbidden),
            Err(reads::AllocateError::Unavailable { sqlstate }) => {
                allocation_failed("allocate_unavailable", sqlstate);
                Err(PortError::Unavailable)
            }
            Err(reads::AllocateError::Unknown { sqlstate }) => {
                allocation_failed("allocate_unknown", sqlstate);
                Err(PortError::UnknownOutcome)
            }
        }
    }
}

fn allocation_failed(outcome: &str, sqlstate: Option<String>) {
    df_observe::record_audit_line(
        "hosted.finance_unavailable",
        format!(
            "HOSTED finance_unavailable cause={outcome} sqlstate={}",
            sqlstate.as_deref().unwrap_or("none")
        ),
    );
}

/// The table's pot for the account, from the pot read, or an empty pot that needs funding when the
/// session has no open funding. Funds are judged at the table's hourly maximum: its pinned one
/// when funded, else the campaign default (`ceiling_cents_per_hour`).
fn session_funding(
    session: SessionId,
    pot: Option<reads::SessionPot>,
    ceiling_cents_per_hour: u32,
) -> SessionFunding {
    let hourly = pot.map_or(
        u64::from(ceiling_cents_per_hour) * MICRO_DOLLARS_PER_CENT,
        |pot| pot.hourly_ceiling_micro_dollars,
    );
    let available = pot.map_or(0, |pot| pot.pot_available_micro_dollars);
    let (state, runway) = reads::funds_state(available, hourly);
    SessionFunding {
        session_id: hex(session.as_bytes()),
        pot_available_micro_dollars: available,
        open_holds_micro_dollars: pot.map_or(0, |pot| pot.open_holds_micro_dollars),
        spent_micro_dollars: pot.map_or(0, |pot| pot.spent_micro_dollars),
        own_allocation_micro_dollars: pot.map_or(0, |pot| pot.own_allocation_micro_dollars),
        own_remaining_micro_dollars: pot.map_or(0, |pot| pot.own_remaining_micro_dollars),
        runway_at_ceiling_minutes: runway,
        runway_at_recent_rate_minutes: None,
        funds: match state {
            reads::FundsState::Funded => FundsState::Funded,
            reads::FundsState::Low => FundsState::Low,
            reads::FundsState::FundingRequired => FundsState::FundingRequired,
        },
        contributions_visible: pot.is_some_and(|pot| pot.contributions_visible),
    }
}

/// Maps the authoritative closure money snapshot into the portal's closure blockers.
fn closure_blockers_from_summary(
    summary: df_finance::service::ClosureMoneySummary,
) -> Vec<ClosureBlocker> {
    let mut blockers = Vec::new();
    if summary.purchased_liability_micro_dollars > 0 {
        blockers.push(ClosureBlocker::PurchasedBalance {
            amount_micro_dollars: summary.purchased_liability_micro_dollars,
        });
    }
    let pending_holds = summary
        .active_holds_micro_dollars
        .saturating_add(summary.pending_checkouts_micro_dollars);
    if pending_holds > 0 {
        blockers.push(ClosureBlocker::PendingHolds {
            amount_micro_dollars: pending_holds,
        });
    }
    if summary.has_open_dispute {
        blockers.push(ClosureBlocker::OpenDispute);
    }
    blockers
}

/// The largest hourly maximum a host may set for a custom pace, in cents, as the campaign owner
/// accepts it.
fn custom_maximum_cents() -> PortResult<u32> {
    u32::try_from(df_campaign::draft::MAXIMUM_CUSTOM_HOURLY_MICRO_DOLLARS / MICRO_DOLLARS_PER_CENT)
        .map_err(|_| PortError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_finance::service::ClosureMoneySummary;

    #[test]
    fn closure_blockers_cover_all_purchased_liability_holds_disputes_and_open_checkouts() {
        assert!(closure_blockers_from_summary(ClosureMoneySummary::default()).is_empty());

        // Purchased liability in 2120/2150/2160/2500 surfaces as PurchasedBalance.
        let purchased_only = closure_blockers_from_summary(ClosureMoneySummary {
            purchased_liability_micro_dollars: 15_000_000,
            ..ClosureMoneySummary::default()
        });
        assert_eq!(
            purchased_only,
            vec![ClosureBlocker::PurchasedBalance {
                amount_micro_dollars: 15_000_000,
            }]
        );

        // Open replayable checkout with zero ledger balance still blocks closure.
        let open_checkout = closure_blockers_from_summary(ClosureMoneySummary {
            pending_checkouts_micro_dollars: 10_000_000,
            ..ClosureMoneySummary::default()
        });
        assert_eq!(
            open_checkout,
            vec![ClosureBlocker::PendingHolds {
                amount_micro_dollars: 10_000_000,
            }]
        );

        // Active holds + open checkout + open dispute emit all applicable blockers.
        let combined = closure_blockers_from_summary(ClosureMoneySummary {
            purchased_liability_micro_dollars: 5_000_000,
            active_holds_micro_dollars: 2_000_000,
            has_open_dispute: true,
            pending_checkouts_micro_dollars: 5_000_000,
        });
        assert_eq!(
            combined,
            vec![
                ClosureBlocker::PurchasedBalance {
                    amount_micro_dollars: 5_000_000,
                },
                ClosureBlocker::PendingHolds {
                    amount_micro_dollars: 7_000_000,
                },
                ClosureBlocker::OpenDispute,
            ]
        );

        // Pending-checkouts SQL inspects both Stripe and PayPal replayable rows.
        assert!(super::super::PENDING_CHECKOUTS_MICRO_USD_SQL.contains("hosted.stripe_checkout"));
        assert!(super::super::PENDING_CHECKOUTS_MICRO_USD_SQL.contains("hosted.paypal_checkout"));
        assert!(
            super::super::PENDING_CHECKOUTS_MICRO_USD_SQL
                .contains("WHERE account_id = $1 AND replayable")
        );
    }
}

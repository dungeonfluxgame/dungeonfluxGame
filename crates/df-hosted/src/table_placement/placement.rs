//! Queue entry, placement promotion, owner lease/claim, intent, release, and replacement methods.

use std::time::{Duration, SystemTime};

use df_campaign::table_link::PlacementId;
use df_types::{AccountId, CampaignId, MemberId, OperationId, SessionId, TenantId};

use super::client::{array16, entry, get, id16, millis, placement_of, secs, session_of};
use super::{
    Claimed, DesiredProcess, DirectoryError, EndedOutcome, EndedRecord, Entry, Expired, Intent,
    IntentOutcome, PlaceRequest, Placed, PlacementRecord, PlacerEpoch, QueueLimits, ReleaseCause,
    Replacement, Result, TablePlacementDirectory, TableState,
};

impl TablePlacementDirectory {
    /// Stage 0 entry: queue the session's table as `operation`. Idempotent.
    pub async fn enter(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        operation: OperationId,
        manager: MemberId,
        limits: QueueLimits,
    ) -> Result<Entry> {
        let max_waiting = i32::try_from(limits.max_waiting).map_err(|_| DirectoryError::Invalid)?;
        let (grace, ttl) = (secs(limits.legacy_grace)?, secs(limits.reservation_ttl)?);
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_queue_enter($1, $2, $3, $4, $5, $6, $7)",
                &[
                    &epoch.0,
                    &session.as_bytes().as_slice(),
                    &operation.as_bytes().as_slice(),
                    &manager.as_bytes().as_slice(),
                    &max_waiting,
                    &grace,
                    &ttl,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        entry(&row)
    }

    /// Withdraws the session from the queue (its queued operations end `cancelled`).
    pub async fn cancel_queued(&self, epoch: PlacerEpoch, session: SessionId) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_queue_cancel($1, $2) AS queued",
                &[&epoch.0, &session.as_bytes().as_slice()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "queued")
    }

    /// What became of an operation id, if it is known.
    pub async fn operation(
        &self,
        session: SessionId,
        operation: OperationId,
    ) -> Result<Option<Entry>> {
        self.one(
            "SELECT * FROM df_runtime.table_operation($1, $2)",
            &[
                &session.as_bytes().as_slice(),
                &operation.as_bytes().as_slice(),
            ],
        )
        .await?
        .map(|row| entry(&row))
        .transpose()
    }

    /// Promotes the first placeable queue entry into the lowest free slot, or `None`.
    pub async fn place(
        &self,
        epoch: PlacerEpoch,
        request: &PlaceRequest,
    ) -> Result<Option<Placed>> {
        let max_slots = i32::try_from(request.max_slots).map_err(|_| DirectoryError::Invalid)?;
        let (base, control) = (
            i32::from(request.base_port),
            i32::from(request.control_base_port),
        );
        let (lease, wait, ttl) = (
            secs(request.placing_lease)?,
            secs(request.wait_limit)?,
            secs(request.reservation_ttl)?,
        );
        let digest = request.token_digest.to_vec();
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_place(\
                 $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
                &[
                    &epoch.0,
                    &request.machine,
                    &max_slots,
                    &base,
                    &control,
                    &request.placement.as_bytes().as_slice(),
                    &digest,
                    &lease,
                    &request.revision,
                    &request.root_id,
                    &wait,
                    &ttl,
                ],
            )
            .await?
        else {
            return Ok(None);
        };
        let slot: i32 = get(&row, "out_slot")?;
        let port: i32 = get(&row, "out_port")?;
        let control_port: i32 = get(&row, "out_control_port")?;
        let generation: i64 = get(&row, "out_generation")?;
        Ok(Some(Placed {
            session: id16(get(&row, "out_session_id")?, session_of)?,
            placement: id16(get(&row, "out_placement_id")?, placement_of)?,
            tenant: TenantId::from_bytes(&get::<Vec<u8>>(&row, "out_tenant_id")?)
                .map_err(|_| DirectoryError::Unexpected)?,
            campaign: CampaignId::from_bytes(&get::<Vec<u8>>(&row, "out_campaign_id")?)
                .map_err(|_| DirectoryError::Unexpected)?,
            account: AccountId::from_bytes(&get::<Vec<u8>>(&row, "out_account_id")?)
                .map_err(|_| DirectoryError::Unexpected)?,
            slot: u32::try_from(slot).map_err(|_| DirectoryError::Unexpected)?,
            port: u16::try_from(port).map_err(|_| DirectoryError::Unexpected)?,
            control_port: u16::try_from(control_port).map_err(|_| DirectoryError::Unexpected)?,
            generation: u64::try_from(generation).map_err(|_| DirectoryError::Unexpected)?,
        }))
    }

    /// The owner claim, idempotent per placement (see `table_claim`). `token` is the placement
    /// token whose digest `place` stored. `None` when there is no fence to give.
    pub async fn claim(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        token: &str,
        lease: Duration,
        reconstruction: [u8; 16],
    ) -> Result<Option<Claimed>> {
        let lease = secs(lease)?;
        let reconstruction = array16(reconstruction);
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_claim($1, $2, $3, $4, $5)",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &token,
                    &lease,
                    &reconstruction,
                ],
            )
            .await?
        else {
            return Ok(None);
        };
        let money: String = get(&row, "out_money_state")?;
        Ok(Some(Claimed {
            recovery_epoch: get(&row, "out_recovery_epoch")?,
            claim_seq: get(&row, "out_claim_seq")?,
            lease_until_ms: millis(get(&row, "out_lease_until")?)?,
            replayed: get(&row, "out_replayed")?,
            money_needs_reconstruction: money != "reconciled",
        }))
    }

    /// Renews the owner lease (never opens or rolls a meter segment) and returns its new end in
    /// milliseconds since the Unix epoch on the database clock; `None` when refused.
    pub async fn renew(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        token: &str,
        lease: Duration,
    ) -> Result<Option<i64>> {
        let lease = secs(lease)?;
        let row = self
            .one(
                "SELECT df_runtime.table_renew($1, $2, $3, $4) AS lease_until",
                &[&epoch.0, &placement.as_bytes().as_slice(), &token, &lease],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get::<Option<SystemTime>>(&row, "lease_until")?
            .map(millis)
            .transpose()
    }

    /// Moves a row to `to` (`Routing`, `Ready`, `Draining`, `Releasing`); `None` when that is not
    /// an edge of the state machine.
    pub async fn advance(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        to: TableState,
    ) -> Result<Option<TableState>> {
        let row = self
            .one(
                "SELECT df_runtime.table_advance($1, $2, $3) AS state",
                &[&epoch.0, &placement.as_bytes().as_slice(), &to.key()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get::<Option<String>>(&row, "state")?
            .map(|key| TableState::try_from(key.as_str()))
            .transpose()
    }

    /// Records what the loop saw of the unit and the host.
    pub async fn observe(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        invocation: Option<&str>,
        heartbeat: bool,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_observe($1, $2, $3, $4) AS seen",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &invocation,
                    &heartbeat,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "seen")
    }

    /// Sets what the loop wants of the process; the sequence rises only on a change.
    pub async fn set_desired(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        desired: DesiredProcess,
    ) -> Result<Option<i64>> {
        let row = self
            .one(
                "SELECT df_runtime.table_set_desired($1, $2, $3) AS seq",
                &[&epoch.0, &placement.as_bytes().as_slice(), &desired.key()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "seq")
    }

    /// The durable intent compare-and-set.
    pub async fn begin_intent(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        intent: Intent,
        intent_id: OperationId,
    ) -> Result<IntentOutcome> {
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_begin_intent($1, $2, $3, $4)",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &intent.key(),
                    &intent_id.as_bytes().as_slice(),
                ],
            )
            .await?
        else {
            return Ok(IntentOutcome::NoLiveRow);
        };
        let applied: bool = get(&row, "out_applied")?;
        let refusal: Option<String> = get(&row, "out_refusal")?;
        match (applied, refusal.as_deref()) {
            (true, None) => Ok(IntentOutcome::Applied),
            (false, Some("start_in_progress")) => Ok(IntentOutcome::StartInProgress),
            (false, Some("lower_priority")) => Ok(IntentOutcome::LowerPriority),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// Drops an intent the host did not act on (only the same id, before any outcome).
    pub async fn clear_intent(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        intent_id: OperationId,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_clear_intent($1, $2, $3) AS cleared",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &intent_id.as_bytes().as_slice(),
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "cleared")
    }

    /// The host's committed `ended` outcome.
    pub async fn record_ended(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        outcome: EndedOutcome,
    ) -> Result<EndedRecord> {
        let row = self
            .one(
                "SELECT df_runtime.table_record_ended($1, $2, $3) AS result",
                &[&epoch.0, &placement.as_bytes().as_slice(), &outcome.key()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        match get::<String>(&row, "result")?.as_str() {
            "recorded" => Ok(EndedRecord::Recorded),
            "replayed" => Ok(EndedRecord::Replayed),
            "refused" => Ok(EndedRecord::Refused),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// A drained path's release: the owner is released cleanly. Needs the placement token.
    pub async fn release_clean(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        token: &str,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_release_clean($1, $2, $3) AS released",
                &[&epoch.0, &placement.as_bytes().as_slice(), &token],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "released")
    }

    /// The release on an observed `gone`, with a typed cause (never `Clean`).
    pub async fn confirm_released(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        cause: ReleaseCause,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_confirm_released($1, $2, $3) AS released",
                &[&epoch.0, &placement.as_bytes().as_slice(), &cause.key()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "released")
    }

    /// The runtime's one money move: `reconstructing` to `frozen` for the owner of this placement,
    /// when the reconstruction deadline passed. False when the owner is not reconstructing.
    pub async fn freeze_money(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        token: &str,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_reconstruction_deadline($1, $2, $3) AS frozen",
                &[&epoch.0, &placement.as_bytes().as_slice(), &token],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "frozen")
    }

    /// Every live placement in full, for a new placer to rebuild its loop from after a takeover.
    pub async fn live(&self, epoch: PlacerEpoch) -> Result<Vec<PlacementRecord>> {
        self.rows("SELECT * FROM df_runtime.table_live($1)", &[&epoch.0])
            .await?
            .iter()
            .map(|row| {
                let fence = (
                    get::<Option<i64>>(row, "out_claimed_recovery_epoch")?,
                    get::<Option<i64>>(row, "out_claimed_claim_seq")?,
                );
                let intent: String = get(row, "out_intent")?;
                let port: i32 = get(row, "out_port")?;
                let control: i32 = get(row, "out_control_port")?;
                let slot: i32 = get(row, "out_slot")?;
                let generation: i64 = get(row, "out_generation")?;
                Ok(PlacementRecord {
                    placement: id16(get(row, "out_placement_id")?, placement_of)?,
                    session: id16(get(row, "out_session_id")?, session_of)?,
                    tenant: TenantId::from_bytes(&get::<Vec<u8>>(row, "out_tenant_id")?)
                        .map_err(|_| DirectoryError::Unexpected)?,
                    campaign: CampaignId::from_bytes(&get::<Vec<u8>>(row, "out_campaign_id")?)
                        .map_err(|_| DirectoryError::Unexpected)?,
                    account: AccountId::from_bytes(&get::<Vec<u8>>(row, "out_account_id")?)
                        .map_err(|_| DirectoryError::Unexpected)?,
                    slot: u32::try_from(slot).map_err(|_| DirectoryError::Unexpected)?,
                    port: u16::try_from(port).map_err(|_| DirectoryError::Unexpected)?,
                    control_port: u16::try_from(control).map_err(|_| DirectoryError::Unexpected)?,
                    generation: u64::try_from(generation)
                        .map_err(|_| DirectoryError::Unexpected)?,
                    revision: get(row, "out_revision")?,
                    root_id: get(row, "out_root_id")?,
                    state: TableState::try_from(get::<String>(row, "out_state")?.as_str())?,
                    desired: DesiredProcess::try_from(
                        get::<String>(row, "out_desired_process")?.as_str(),
                    )?,
                    desired_seq: get(row, "out_desired_seq")?,
                    intent: match intent.as_str() {
                        "none" => None,
                        key => Some(Intent::try_from(key)?),
                    },
                    intent_id: get::<Option<Vec<u8>>>(row, "out_intent_id")?
                        .map(|bytes| {
                            OperationId::from_bytes(&bytes).map_err(|_| DirectoryError::Unexpected)
                        })
                        .transpose()?,
                    restart_pending: get(row, "out_restart_pending")?,
                    fence: match fence {
                        (Some(recovery_epoch), Some(claim_seq)) => {
                            Some((recovery_epoch, claim_seq))
                        }
                        _ => None,
                    },
                    invocation: get(row, "out_invocation_id")?,
                })
            })
            .collect()
    }

    /// Rows whose owner lease lapsed while they are not released.
    pub async fn expired(&self, epoch: PlacerEpoch) -> Result<Vec<Expired>> {
        self.rows("SELECT * FROM df_runtime.table_expired($1)", &[&epoch.0])
            .await?
            .iter()
            .map(|row| {
                Ok(Expired {
                    placement: id16(get(row, "out_placement_id")?, placement_of)?,
                    session: id16(get(row, "out_session_id")?, session_of)?,
                    state: TableState::try_from(get::<String>(row, "out_state")?.as_str())?,
                })
            })
            .collect()
    }

    /// Queues a released table's session again, within the restart budget.
    pub async fn replace(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        operation: OperationId,
        budget: u32,
        window: Duration,
        limits: QueueLimits,
    ) -> Result<Replacement> {
        let budget = i32::try_from(budget).map_err(|_| DirectoryError::Invalid)?;
        let max_waiting = i32::try_from(limits.max_waiting).map_err(|_| DirectoryError::Invalid)?;
        let (window, grace, ttl) = (
            secs(window)?,
            secs(limits.legacy_grace)?,
            secs(limits.reservation_ttl)?,
        );
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_replace($1, $2, $3, $4, $5, $6, $7, $8)",
                &[
                    &epoch.0,
                    &session.as_bytes().as_slice(),
                    &operation.as_bytes().as_slice(),
                    &budget,
                    &window,
                    &max_waiting,
                    &grace,
                    &ttl,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        match get::<Option<String>>(&row, "out_refusal")?.as_deref() {
            Some("not_released") => Ok(Replacement::NotReleased),
            Some("budget") => Ok(Replacement::BudgetExhausted),
            None => Ok(Replacement::Entered(entry(&row)?)),
            Some(_) => Err(DirectoryError::Unexpected),
        }
    }
}

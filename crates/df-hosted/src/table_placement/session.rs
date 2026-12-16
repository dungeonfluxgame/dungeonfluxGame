//! Session funding commands, Start decisions, activation, session end, presence, sweeper, and view.

use std::time::Duration;

use df_campaign::table_link::PlacementId;
use df_types::SessionId;

use super::client::{array16, get, id16, members, placement_of, secs, session_of};
use super::{
    AbortReason, Activation, DecisionState, DesiredProcess, DirectoryError, Due, DueKind,
    EndAnswer, EndRefusal, EndedOutcome, FundingAnswer, FundingCommand, FundingOp, FundingRecord,
    FundingState, Intent, LinkKind, PartyCheck, PlacerEpoch, ReleaseCause, Result, SessionEnd,
    StartAnswer, StartRefusal, StartRequest, TablePlacementDirectory, TableState, TableView,
};

impl TablePlacementDirectory {
    /// The only command commerce may be sent for the session now.
    pub async fn next_funding(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
    ) -> Result<Option<FundingCommand>> {
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_funding_next($1, $2)",
                &[&epoch.0, &session.as_bytes().as_slice()],
            )
            .await?
        else {
            return Ok(None);
        };
        let grant: Option<Vec<u8>> = get(&row, "out_grant_id")?;
        Ok(Some(FundingCommand {
            seq: get(&row, "out_seq")?,
            op: FundingOp::try_from(get::<String>(&row, "out_op")?.as_str())?,
            grant: grant
                .map(|bytes| bytes.try_into().map_err(|_| DirectoryError::Unexpected))
                .transpose()?,
            ttl_seconds: get(&row, "out_ttl_seconds")?,
            attempts: get(&row, "out_attempts")?,
        }))
    }

    /// Records commerce's answer for command `seq`.
    pub async fn record_funding(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        seq: i64,
        answer: FundingAnswer,
        refusal: Option<&str>,
    ) -> Result<FundingRecord> {
        let answer = match answer {
            FundingAnswer::Applied => "applied",
            FundingAnswer::Refused => "refused",
        };
        let row = self
            .one(
                "SELECT df_runtime.table_funding_result($1, $2, $3, $4, $5) AS result",
                &[
                    &epoch.0,
                    &session.as_bytes().as_slice(),
                    &seq,
                    &answer,
                    &refusal,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        match get::<String>(&row, "result")?.as_str() {
            "applied" => Ok(FundingRecord::Applied),
            "refused" => Ok(FundingRecord::Refused),
            "retry" => Ok(FundingRecord::Retry),
            "replayed" => Ok(FundingRecord::Replayed),
            "conflict" => Ok(FundingRecord::Conflict),
            "out_of_order" => Ok(FundingRecord::OutOfOrder),
            "unknown" => Ok(FundingRecord::Unknown),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// The portal's decision on `start_requested` for the present party.
    pub async fn start(&self, epoch: PlacerEpoch, request: &StartRequest) -> Result<StartAnswer> {
        let StartRequest {
            placement,
            session,
            outbox,
            prepared_digest,
            present,
            grant,
        } = request;
        let present: Vec<Vec<u8>> = present
            .iter()
            .map(|member| member.as_bytes().to_vec())
            .collect();
        let (digest, grant_bytes) = (prepared_digest.to_vec(), array16(*grant));
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_start($1, $2, $3, $4, $5, $6, $7)",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &session.as_bytes().as_slice(),
                    &outbox.as_bytes().as_slice(),
                    &digest,
                    &present,
                    &grant_bytes,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let result: String = get(&row, "out_result")?;
        let reason: Option<String> = get(&row, "out_reason")?;
        let stored: Option<Vec<u8>> = get(&row, "out_grant_id")?;
        let attempt: i32 = get(&row, "out_attempt")?;
        let stored = stored
            .map(|bytes| <[u8; 16]>::try_from(bytes).map_err(|_| DirectoryError::Unexpected))
            .transpose()?;
        match (result.as_str(), reason, stored) {
            ("pending", None, Some(grant)) => Ok(StartAnswer::Pending { grant, attempt }),
            ("granted", None, Some(grant)) => Ok(StartAnswer::Granted {
                grant,
                attempt,
                roster: members(get::<Vec<Vec<u8>>>(&row, "out_roster")?)?,
            }),
            ("refused", Some(reason), _) => Ok(StartAnswer::Refused(StartRefusal::try_from(
                reason.as_str(),
            )?)),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// `activated{grant}`: `preparing -> active`, the party validated in the same transaction.
    pub async fn activate(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        session: SessionId,
        grant: [u8; 16],
    ) -> Result<Activation> {
        let grant = array16(grant);
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_session_activate($1, $2, $3, $4)",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &session.as_bytes().as_slice(),
                    &grant,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let reason: Option<String> = get(&row, "out_reason")?;
        match (
            get::<String>(&row, "out_result")?.as_str(),
            reason.as_deref(),
        ) {
            ("activated", None) => Ok(Activation::Activated),
            ("replayed", None) => Ok(Activation::Replayed),
            ("refused", Some("not_granted")) => Ok(Activation::NotGranted),
            ("refused", Some(reason)) => Ok(Activation::Refused(StartRefusal::try_from(reason)?)),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// `start_aborted{grant}`: the compare-and-set abort. True when aborted now or before.
    pub async fn abort_start(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        session: SessionId,
        grant: [u8; 16],
        reason: AbortReason,
    ) -> Result<bool> {
        let grant = array16(grant);
        let row = self
            .one(
                "SELECT df_runtime.table_abort_start($1, $2, $3, $4, $5) AS result",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &session.as_bytes().as_slice(),
                    &grant,
                    &reason.key(),
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        Ok(matches!(
            get::<String>(&row, "result")?.as_str(),
            "aborted" | "replayed"
        ))
    }

    /// Checks a live Start decision against the party; aborts it when it no longer holds.
    pub async fn check_party(&self, epoch: PlacerEpoch, session: SessionId) -> Result<PartyCheck> {
        let row = self
            .one(
                "SELECT df_runtime.table_check_party($1, $2) AS result",
                &[&epoch.0, &session.as_bytes().as_slice()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        match get::<String>(&row, "result")?.as_str() {
            "none" => Ok(PartyCheck::None),
            "ok" => Ok(PartyCheck::Ok),
            "aborted" => Ok(PartyCheck::Aborted),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// Ends the session. `End` and `Cancel` need the live `placement` of this session, under its
    /// fence, after `record_ended` stored the same outcome; `Abandoned` needs the placement
    /// `None` and the abandon window, which the database re-checks against fresh presence and a
    /// queued wake under the lock.
    pub async fn end_session(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        cause: SessionEnd,
        placement: Option<PlacementId>,
        abandon_after: Option<Duration>,
    ) -> Result<EndAnswer> {
        let placement = placement.map(|placement| placement.as_bytes().to_vec());
        let window = abandon_after.map(secs).transpose()?;
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_session_end($1, $2, $3, $4, $5)",
                &[
                    &epoch.0,
                    &session.as_bytes().as_slice(),
                    &cause.key(),
                    &placement,
                    &window,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let reason: Option<String> = get(&row, "out_reason")?;
        match (get::<String>(&row, "out_result")?.as_str(), reason) {
            ("ended", None) => Ok(EndAnswer::Ended),
            ("replayed", None) => Ok(EndAnswer::Replayed),
            ("refused", Some(reason)) => {
                Ok(EndAnswer::Refused(EndRefusal::try_from(reason.as_str())?))
            }
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// Rotates the link generation or the join epoch; returns both after.
    pub async fn new_links(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        kind: LinkKind,
    ) -> Result<Option<(i64, i64)>> {
        self.one(
            "SELECT * FROM df_runtime.table_new_links($1, $2, $3)",
            &[&epoch.0, &session.as_bytes().as_slice(), &kind.key()],
        )
        .await?
        .map(|row| {
            Ok((
                get(&row, "out_link_generation")?,
                get(&row, "out_join_epoch")?,
            ))
        })
        .transpose()
    }

    /// What the heartbeat said about phones (coalesced to a minute in the database).
    pub async fn presence(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        phones: bool,
    ) -> Result<()> {
        self.rows(
            "SELECT df_runtime.table_presence($1, $2, $3)",
            &[&epoch.0, &session.as_bytes().as_slice(), &phones],
        )
        .await
        .map(|_| ())
    }

    /// Tables the idle, abandon and End clocks say are due now.
    pub async fn due(
        &self,
        epoch: PlacerEpoch,
        wake_grace: Duration,
        idle_after: Duration,
        abandon_after: Duration,
    ) -> Result<Vec<Due>> {
        let (wake, idle, abandon) = (secs(wake_grace)?, secs(idle_after)?, secs(abandon_after)?);
        self.rows(
            "SELECT * FROM df_runtime.table_idle_due($1, $2, $3, $4)",
            &[&epoch.0, &wake, &idle, &abandon],
        )
        .await?
        .iter()
        .map(|row| {
            let placement: Option<Vec<u8>> = get(row, "out_placement_id")?;
            Ok(Due {
                session: id16(get(row, "out_session_id")?, session_of)?,
                placement: placement
                    .map(|bytes| id16(bytes, placement_of))
                    .transpose()?,
                kind: DueKind::try_from(get::<String>(row, "out_kind")?.as_str())?,
            })
        })
        .collect()
    }

    /// The sweeper: sessions with unapplied funding, and a repair of ended sessions that never
    /// got their close command.
    pub async fn sweep(&self, epoch: PlacerEpoch, limit: u32) -> Result<Vec<SessionId>> {
        let limit = i32::try_from(limit).map_err(|_| DirectoryError::Invalid)?;
        self.rows(
            "SELECT * FROM df_runtime.table_sweep($1, $2)",
            &[&epoch.0, &limit],
        )
        .await?
        .iter()
        .map(|row| id16(get(row, "out_session_id")?, session_of))
        .collect()
    }

    /// The facts about the session's newest table, or `None` for an unknown session.
    pub async fn view(&self, session: SessionId) -> Result<Option<TableView>> {
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_view($1)",
                &[&session.as_bytes().as_slice()],
            )
            .await?
        else {
            return Ok(None);
        };
        let placement: Option<Vec<u8>> = get(&row, "out_placement_id")?;
        let generation: Option<i64> = get(&row, "out_generation")?;
        let state: Option<String> = get(&row, "out_state")?;
        let intent: Option<String> = get(&row, "out_intent")?;
        let desired: Option<String> = get(&row, "out_desired_process")?;
        let cause: Option<String> = get(&row, "out_release_cause")?;
        let outcome: Option<String> = get(&row, "out_ended_outcome")?;
        let funding: Option<String> = get(&row, "out_funding_state")?;
        let decision: Option<String> = get(&row, "out_decision_state")?;
        let position: i32 = get(&row, "out_queue_position")?;
        Ok(Some(TableView {
            placement: placement
                .map(|bytes| id16(bytes, placement_of))
                .transpose()?,
            generation: generation
                .map(|value| u64::try_from(value).map_err(|_| DirectoryError::Unexpected))
                .transpose()?,
            state: state.as_deref().map(TableState::try_from).transpose()?,
            intent: match intent.as_deref() {
                None | Some("none") => None,
                Some(key) => Some(Intent::try_from(key)?),
            },
            desired: desired
                .as_deref()
                .map(DesiredProcess::try_from)
                .transpose()?,
            restart_pending: get::<Option<bool>>(&row, "out_restart_pending")?.unwrap_or(false),
            release_cause: cause.as_deref().map(ReleaseCause::try_from).transpose()?,
            ended_outcome: outcome.as_deref().map(EndedOutcome::try_from).transpose()?,
            queue_position: u32::try_from(position).map_err(|_| DirectoryError::Unexpected)?,
            session_phase: get(&row, "out_session_phase")?,
            funding: funding.as_deref().map(FundingState::try_from).transpose()?,
            decision: decision
                .as_deref()
                .map(DecisionState::try_from)
                .transpose()?,
            decision_reason: get::<Option<String>>(&row, "out_decision_reason")?
                .as_deref()
                .map(AbortReason::try_from)
                .transpose()?,
            queue_blocked: get(&row, "out_queue_blocked")?,
        }))
    }
}

//! PostgreSQL session records. O1 replaces this adapter with its runtime-command facade.
//! Starting requires the real current owner fence; these records never manufacture a lease.

use tokio_postgres::Row;

use df_campaign::{
    errors::{StoreError, StoreResult},
    lobby_state::SeatedMember,
    store::{HostTable, SessionDirectory, SessionFacts, SessionPhase},
};
use df_types::{CampaignId, SessionId};

#[cfg(test)]
use crate::database::Connection;
use crate::database::Pool;

#[derive(Clone)]
pub(super) struct Sessions(Pool);

impl Sessions {
    pub(super) fn new(connection: impl Into<Pool>) -> Self {
        Self(connection.into())
    }

    /// Both opens, in one transaction: the campaign's live session, else a new lobby, unless
    /// `first_only` and the campaign already had a session (decided under the campaign row lock
    /// that every session insert of the campaign takes), when nothing is opened.
    async fn open(
        &self,
        campaign: CampaignId,
        first_only: bool,
    ) -> StoreResult<Option<(SessionId, SessionPhase)>> {
        let token =
            df_customer::SecretToken::generate().map_err(|_| StoreError::RandomUnavailable)?;
        let id =
            SessionId::from_hex(&token.text()[..32]).map_err(|_| StoreError::RandomUnavailable)?;
        let mut connection = self
            .0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?;
        let tx = connection.client.transaction().await.map_err(query_error)?;
        // Lock order, the same on every campaign path (`CampaignStore` docs): 1. the host's account
        // status row (share), 2. the host's advisory lock, 3. campaign rows, 4. runtime session
        // rows. One table at a time per host is enforced under (2), so two concurrent requests
        // cannot both open one and the loser sees the winner's lobby.
        // The rule keys on the campaign's HOST (its active `host` member, which differs from the
        // owner after a host transfer): the same account the dashboard, Play now and the finance
        // cancel treat as "the host", so a host cannot have two tables whoever owns them.
        let owner: Vec<u8> = tx
            .query_opt(
                "SELECT account_id FROM campaigns.campaign_member \
                 WHERE campaign_id = $1 AND role = 'host' AND status = 'active'",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?
            .ok_or(StoreError::InvalidRecord)?
            .try_get(0)
            .map_err(|_| StoreError::InvalidRecord)?;
        tx.execute(
            "SELECT 1 FROM accounts.account WHERE account_id = $1 FOR SHARE",
            &[&owner],
        )
        .await
        .map_err(query_error)?;
        tx.execute(crate::campaign_store::open_table::LOCK_SQL, &[&owner])
            .await
            .map_err(query_error)?;
        let other_open: bool = tx
            .query_one(
                crate::campaign_store::open_table::OTHER_TABLE_SQL,
                &[&owner, &campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?
            .try_get(0)
            .map_err(|_| StoreError::InvalidRecord)?;
        if other_open {
            return Err(StoreError::TableOpen);
        }
        // (3) The campaign row, before any session row: an INSERT that references the campaign
        // would first take a weaker lock on it and then wait to upgrade, which deadlocks against
        // any path holding or waiting for the row lock.
        let active = tx
            .query_opt(
                "SELECT campaign_id FROM campaigns.campaign \
                 WHERE campaign_id = $1 AND status = 'active' FOR UPDATE",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?;
        if active.is_none() {
            return Err(StoreError::InvalidRecord);
        }
        // The host is read again under the campaign lock: a host change that committed since the
        // first read means the lock taken above was the wrong host's, so nothing is opened and the
        // call may be repeated.
        let host_now = tx
            .query_opt(
                "SELECT account_id FROM campaigns.campaign_member \
                 WHERE campaign_id = $1 AND role = 'host' AND status = 'active'",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?;
        if host_now.as_ref().map(|row| row.get::<_, &[u8]>(0)) != Some(owner.as_slice()) {
            return Err(StoreError::Retryable);
        }
        // (4) An existing live session is returned untouched; a session is inserted only when
        // there is none, so this path never takes a session row lock Start holds.
        let existing = tx
            .query_opt(
                "SELECT session_id, campaign_id, phase FROM df_runtime.table_sessions \
                 WHERE campaign_id = $1 AND phase <> 'ended'",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?;
        let row = match existing {
            Some(row) => row,
            None => {
                // Every session insert of the campaign holds the campaign row lock taken above, so
                // whether it had a session cannot change before this transaction ends.
                if first_only {
                    let had_session: bool = tx
                        .query_one(
                            crate::campaign_store::open_table::CAMPAIGN_HAS_SESSION_SQL,
                            &[&campaign.as_bytes().as_slice()],
                        )
                        .await
                        .map_err(query_error)?
                        .try_get(0)
                        .map_err(|_| StoreError::InvalidRecord)?;
                    if had_session {
                        return Ok(None);
                    }
                }
                tx.query_opt(
                    "INSERT INTO df_runtime.table_sessions \
                     (tenant_id, campaign_id, session_id, phase, created_at) \
                     SELECT tenant_id, campaign_id, $2, 'lobby', clock_timestamp() \
                     FROM campaigns.campaign WHERE campaign_id = $1 AND status = 'active' \
                     RETURNING session_id, campaign_id, phase",
                    &[&campaign.as_bytes().as_slice(), &id.as_bytes().as_slice()],
                )
                .await
                .map_err(query_error)?
                .ok_or(StoreError::InvalidRecord)?
            }
        };
        let (id, facts) = facts(row)?;
        tx.commit().await.map_err(|error| {
            query_error(error);
            StoreError::Unknown
        })?;
        Ok(Some((id, facts.phase)))
    }
}

fn query_error(error: tokio_postgres::Error) -> StoreError {
    df_observe::record_audit_line(
        "hosted.session_store_failed",
        format!(
            "SESSION store_failed sqlstate={}",
            error.code().map_or("connection", |code| code.code())
        ),
    );
    StoreError::Unavailable
}

fn phase(value: &str) -> StoreResult<SessionPhase> {
    Ok(match value {
        "scheduled" | "lobby" => SessionPhase::Lobby,
        "preparing" => SessionPhase::PreparingFundingOpen,
        "active" | "paused" | "settling" => SessionPhase::Playing,
        "ended" => SessionPhase::Ended,
        _ => return Err(StoreError::InvalidRecord),
    })
}

fn facts(row: Row) -> StoreResult<(SessionId, SessionFacts)> {
    let session: &[u8] = row
        .try_get("session_id")
        .map_err(|_| StoreError::InvalidRecord)?;
    let campaign: &[u8] = row
        .try_get("campaign_id")
        .map_err(|_| StoreError::InvalidRecord)?;
    let state: &str = row
        .try_get("phase")
        .map_err(|_| StoreError::InvalidRecord)?;
    Ok((
        SessionId::from_bytes(session).map_err(|_| StoreError::InvalidRecord)?,
        SessionFacts {
            campaign: CampaignId::from_bytes(campaign).map_err(|_| StoreError::InvalidRecord)?,
            phase: phase(state)?,
        },
    ))
}

impl SessionDirectory for Sessions {
    async fn session(&self, session: SessionId) -> StoreResult<Option<SessionFacts>> {
        self.0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?
            .client
            .query_opt(
                "SELECT session_id, campaign_id, phase FROM df_runtime.table_sessions \
                 WHERE session_id = $1",
                &[&session.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?
            .map(facts)
            .transpose()
            .map(|value| value.map(|(_, facts)| facts))
    }

    async fn live_session_of(
        &self,
        campaign: CampaignId,
    ) -> StoreResult<Option<(SessionId, SessionPhase)>> {
        self.0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?
            .client
            .query_opt(
                "SELECT session_id, campaign_id, phase FROM df_runtime.table_sessions \
                 WHERE campaign_id = $1 AND phase <> 'ended'",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?
            .map(facts)
            .transpose()
            .map(|value| value.map(|(id, facts)| (id, facts.phase)))
    }

    async fn host_live_table(&self, host: df_types::AccountId) -> StoreResult<Option<HostTable>> {
        // One query over the host's own campaigns, a started table before an open lobby; it never
        // goes through a capped list. The same joins as the open-table check in `open_session`.
        self.0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?
            .client
            .query_opt(
                "SELECT s.session_id, s.campaign_id, s.phase FROM df_runtime.table_sessions s \
                 JOIN campaigns.campaign_member m \
                 ON m.campaign_id = s.campaign_id AND m.role = 'host' AND m.status = 'active' \
                 JOIN campaigns.campaign c \
                 ON c.campaign_id = s.campaign_id AND c.status = 'active' \
                 WHERE m.account_id = $1 AND s.phase <> 'ended' \
                 ORDER BY (s.phase IN ('scheduled', 'lobby')), s.created_at DESC LIMIT 1",
                &[&host.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?
            .map(facts)
            .transpose()
            .map(|found| {
                found.map(|(session, facts)| HostTable {
                    campaign: facts.campaign,
                    session,
                    phase: facts.phase,
                })
            })
    }

    async fn open_session(&self, campaign: CampaignId) -> StoreResult<(SessionId, SessionPhase)> {
        self.open(campaign, false)
            .await?
            .ok_or(StoreError::InvalidRecord)
    }

    async fn open_first_session(
        &self,
        campaign: CampaignId,
    ) -> StoreResult<Option<(SessionId, SessionPhase)>> {
        self.open(campaign, true).await
    }

    async fn start_session(
        &self,
        session: SessionId,
        campaign: CampaignId,
        roster: &[SeatedMember],
    ) -> StoreResult<()> {
        // This connection serializes one bounded transaction; cancellation rolls it back on drop.
        let mut connection = self
            .0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?;
        let tx = connection.client.transaction().await.map_err(query_error)?;
        tx.batch_execute("SELECT df_runtime.enter_service()")
            .await
            .map_err(query_error)?;
        // The one lock order (`campaign_store::open_table` module doc): account rows in id order,
        // the campaign row, then the session row. Host cancellation follows it too (migration
        // 0062 locks the campaign before the session). The campaign's host account is locked with
        // the seated accounts, so a seatless host's own cancellation waits here, not between the
        // campaign and session rows.
        let host: Vec<u8> = tx
            .query_opt(
                "SELECT account_id FROM campaigns.campaign_member \
                 WHERE campaign_id = $1 AND role = 'host' AND status = 'active'",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?
            .ok_or(StoreError::InvalidRecord)?
            .try_get(0)
            .map_err(|_| StoreError::InvalidRecord)?;
        let mut accounts: Vec<Vec<u8>> = roster
            .iter()
            .map(|member| member.account.as_bytes().to_vec())
            .collect();
        if !accounts.contains(&host) {
            accounts.push(host.clone());
        }
        let locked = tx
            .query(
                "SELECT account_id FROM accounts.account \
                 WHERE account_id = ANY($1) AND status = 'active' ORDER BY account_id FOR UPDATE",
                &[&accounts],
            )
            .await
            .map_err(query_error)?;
        if locked.len() != accounts.len() || roster.is_empty() {
            return Err(StoreError::InvalidRecord);
        }
        // (2) the campaign row before the session row (see `open_session`).
        tx.query_opt(
            "SELECT campaign_id FROM campaigns.campaign \
             WHERE campaign_id = $1 AND status = 'active' FOR UPDATE",
            &[&campaign.as_bytes().as_slice()],
        )
        .await
        .map_err(query_error)?;
        // The host read above is checked again under the campaign lock: a transfer that committed
        // in between means the account locked was the old host's, so nothing starts and the call
        // may be repeated.
        let host_now = tx
            .query_opt(
                "SELECT account_id FROM campaigns.campaign_member \
                 WHERE campaign_id = $1 AND role = 'host' AND status = 'active'",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?;
        if host_now.as_ref().map(|row| row.get::<_, &[u8]>(0)) != Some(host.as_slice()) {
            return Err(StoreError::Retryable);
        }
        let current = tx
            .query_opt(
                "SELECT s.tenant_id, o.recovery_epoch, o.claim_seq, o.placement_id \
                 FROM df_runtime.table_sessions s \
                 JOIN df_runtime.campaign_owners o \
                 ON o.tenant_id = s.tenant_id AND o.campaign_id = s.campaign_id \
                 WHERE s.session_id = $1 AND s.campaign_id = $2 AND s.phase = 'lobby' \
                 AND df_runtime.fence_current(o.tenant_id, o.campaign_id, o.recovery_epoch, \
                 o.claim_seq, o.placement_id, 'game') FOR UPDATE OF s",
                &[
                    &session.as_bytes().as_slice(),
                    &campaign.as_bytes().as_slice(),
                ],
            )
            .await
            .map_err(query_error)?
            .ok_or(StoreError::FenceStale)?;
        let tenant: Vec<u8> = current.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
        let active = tx
            .query_opt(
                "SELECT campaign_id FROM campaigns.campaign \
                 WHERE campaign_id = $1 AND tenant_id = $2 AND status = 'active' FOR UPDATE",
                &[&campaign.as_bytes().as_slice(), &tenant],
            )
            .await
            .map_err(query_error)?;
        if active.is_none() {
            return Err(StoreError::InvalidRecord);
        }
        let rows = tx
            .query(
                "SELECT m.member_id, m.account_id FROM campaigns.campaign_member m \
                 JOIN accounts.account b ON b.account_id = m.account_id \
                 WHERE m.campaign_id = $1 AND m.status = 'active' AND m.holds_seat \
                 AND b.status = 'active' ORDER BY m.member_id",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?;
        let total = tx
            .query_one(
                "SELECT count(*) FROM campaigns.campaign_member m \
                 JOIN accounts.account b USING (account_id) \
                 WHERE m.campaign_id = $1 AND m.status = 'active' AND m.holds_seat \
                 AND b.status = 'active'",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?;
        let total: i64 = total.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
        if rows.len() != roster.len() || usize::try_from(total) != Ok(roster.len()) {
            return Err(StoreError::InvalidRecord);
        }
        for row in rows {
            let member: &[u8] = row.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
            let account: &[u8] = row.try_get(1).map_err(|_| StoreError::InvalidRecord)?;
            if !roster.iter().any(|seat| {
                seat.member.as_bytes().as_slice() == member
                    && seat.account.as_bytes().as_slice() == account
            }) {
                return Err(StoreError::InvalidRecord);
            }
        }
        tx.execute(
            "UPDATE campaigns.lobby_member \
             SET frozen_at_ms = (extract(epoch FROM clock_timestamp()) * 1000)::bigint \
             WHERE session_id = $1 AND campaign_id = $2",
            &[
                &session.as_bytes().as_slice(),
                &campaign.as_bytes().as_slice(),
            ],
        )
        .await
        .map_err(query_error)?;
        tx.execute(
            "UPDATE df_runtime.table_sessions SET phase = 'preparing' \
             WHERE tenant_id = $1 AND session_id = $2",
            &[&tenant, &session.as_bytes().as_slice()],
        )
        .await
        .map_err(query_error)?;
        // The durable record of who sat at this table and when it started, for the play history:
        // lobby rows are cleared when a member leaves, this record never changes.
        let players: Vec<Vec<u8>> = roster
            .iter()
            .map(|member| member.account.as_bytes().to_vec())
            .collect();
        tx.execute(
            "INSERT INTO hosted.session_start (session_id, campaign_id, started_at_ms, players) \
             VALUES ($1, $2, (extract(epoch FROM clock_timestamp()) * 1000)::bigint, $3) \
             ON CONFLICT (session_id) DO NOTHING",
            &[
                &session.as_bytes().as_slice(),
                &campaign.as_bytes().as_slice(),
                &players,
            ],
        )
        .await
        .map_err(query_error)?;
        tx.commit().await.map_err(|error| {
            query_error(error);
            StoreError::Unknown
        })?;
        df_observe::record_audit_line(
            "hosted.session_record_started",
            format!(
                "SESSION record_started campaign={} session={}",
                df_commerce::finance_ids::hex(campaign.as_bytes()),
                df_commerce::finance_ids::hex(session.as_bytes())
            ),
        );
        Ok(())
    }
}

/// One session the account played, as the play history shows it.
pub(super) struct PlayedSession {
    pub(super) session: SessionId,
    pub(super) campaign: CampaignId,
    pub(super) campaign_name: String,
    pub(super) started_at_ms: i64,
    pub(super) ended_at_ms: Option<i64>,
    pub(super) players: i64,
}

/// What the account pages show of a campaign: its name and its table pace as the host chose it.
pub(super) struct CampaignLabel {
    pub(super) campaign: CampaignId,
    pub(super) name: String,
    pub(super) spend_preset: String,
    pub(super) custom_hourly_micro_dollars: Option<i64>,
}

/// A campaign the account belongs to, with what the spending page needs to know about it.
pub(super) struct FundingCampaign {
    pub(super) campaign: CampaignId,
    pub(super) name: String,
    pub(super) is_host: bool,
    /// The campaign's open lobby or running session.
    pub(super) live_session: Option<SessionId>,
}

impl Sessions {
    /// The sessions the account played in, newest first (started at, then session id), strictly
    /// after `after`, at most `limit`. They come from the durable start record
    /// (`hosted.session_start`, written when the roster froze), so leaving or being removed from
    /// the campaign later changes neither the sessions nor their start and player count; a lobby
    /// that was cancelled or never started has no record and is not play.
    pub(super) async fn played_sessions(
        &self,
        account: df_types::AccountId,
        after: Option<(i64, SessionId)>,
        limit: i64,
    ) -> StoreResult<Vec<PlayedSession>> {
        let after_at = after.map(|(at, _)| at);
        let after_session = after
            .as_ref()
            .map(|(_, session)| session.as_bytes().as_slice());
        let rows = self
            .0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?
            .client
            .query(
                "SELECT ss.session_id, ss.campaign_id, c.name, ss.started_at_ms, \
               t.ended_at_ms, cardinality(ss.players)::bigint \
               FROM hosted.session_start ss \
               JOIN campaigns.campaign c ON c.campaign_id = ss.campaign_id \
               LEFT JOIN LATERAL df_runtime.portal_session_ends(ARRAY[ss.session_id]) t ON true \
              WHERE ss.players @> ARRAY[$1::bytea] AND c.status <> 'draft' \
                AND ($2::bigint IS NULL \
                     OR (ss.started_at_ms, ss.session_id) < ($2::bigint, $3::bytea)) \
              ORDER BY ss.started_at_ms DESC, ss.session_id DESC LIMIT $4",
                &[
                    &account.as_bytes().as_slice(),
                    &after_at,
                    &after_session,
                    &limit,
                ],
            )
            .await
            .map_err(query_error)?;
        rows.iter()
            .map(|row| {
                let session: &[u8] = row.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
                let campaign: &[u8] = row.try_get(1).map_err(|_| StoreError::InvalidRecord)?;
                Ok(PlayedSession {
                    session: SessionId::from_bytes(session)
                        .map_err(|_| StoreError::InvalidRecord)?,
                    campaign: CampaignId::from_bytes(campaign)
                        .map_err(|_| StoreError::InvalidRecord)?,
                    campaign_name: row.try_get(2).map_err(|_| StoreError::InvalidRecord)?,
                    started_at_ms: row.try_get(3).map_err(|_| StoreError::InvalidRecord)?,
                    ended_at_ms: row.try_get(4).map_err(|_| StoreError::InvalidRecord)?,
                    players: row.try_get(5).map_err(|_| StoreError::InvalidRecord)?,
                })
            })
            .collect()
    }

    /// The active campaigns the account is an active member of, most recently active first, at
    /// most `limit`, each with its open session, in one read; narrowed to one campaign or to one
    /// open session when given (the narrowing is applied before the limit, so a target is found
    /// however many campaigns the account belongs to).
    pub(super) async fn funding_campaigns(
        &self,
        account: df_types::AccountId,
        limit: i64,
        only_campaign: Option<CampaignId>,
        only_session: Option<SessionId>,
    ) -> StoreResult<Vec<FundingCampaign>> {
        let campaign_filter = only_campaign.map(|id| id.as_bytes().to_vec());
        let session_filter = only_session.map(|id| id.as_bytes().to_vec());
        let rows = self
            .0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?
            .client
            .query(
                "SELECT c.campaign_id, c.name, m.role = 'host', live.session_id \
               FROM campaigns.campaign_member m \
               JOIN campaigns.campaign c ON c.campaign_id = m.campaign_id \
               LEFT JOIN LATERAL (SELECT t.session_id \
                                    FROM df_runtime.portal_live_sessions(ARRAY[c.campaign_id]) t \
                                   LIMIT 1) live ON true \
              WHERE m.account_id = $1 AND m.status = 'active' AND c.status = 'active' \
                AND ($3::bytea IS NULL OR c.campaign_id = $3) \
                AND ($4::bytea IS NULL OR live.session_id = $4) \
              ORDER BY c.last_event_at_ms DESC, c.campaign_id LIMIT $2",
                &[
                    &account.as_bytes().as_slice(),
                    &limit,
                    &campaign_filter,
                    &session_filter,
                ],
            )
            .await
            .map_err(query_error)?;
        rows.iter()
            .map(|row| {
                let campaign: Vec<u8> = row.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
                let live: Option<Vec<u8>> =
                    row.try_get(3).map_err(|_| StoreError::InvalidRecord)?;
                Ok(FundingCampaign {
                    campaign: CampaignId::from_bytes(&campaign)
                        .map_err(|_| StoreError::InvalidRecord)?,
                    name: row.try_get(1).map_err(|_| StoreError::InvalidRecord)?,
                    is_host: row.try_get(2).map_err(|_| StoreError::InvalidRecord)?,
                    live_session: live
                        .map(|id| SessionId::from_bytes(&id).map_err(|_| StoreError::InvalidRecord))
                        .transpose()?,
                })
            })
            .collect()
    }

    /// The names of the active campaigns the account hosts, for the closure blockers.
    pub(super) async fn hosted_campaign_names(
        &self,
        account: df_types::AccountId,
    ) -> StoreResult<Vec<String>> {
        let rows = self
            .0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?
            .client
            .query(
                "SELECT c.name FROM campaigns.campaign c \
               JOIN campaigns.campaign_member m ON m.campaign_id = c.campaign_id \
              WHERE m.account_id = $1 AND m.role = 'host' AND m.status = 'active' \
                AND c.status = 'active' ORDER BY c.name, c.campaign_id",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .map_err(query_error)?;
        rows.iter()
            .map(|row| row.try_get(0).map_err(|_| StoreError::InvalidRecord))
            .collect()
    }

    /// The name and table pace of each of the campaigns that exist.
    pub(super) async fn campaign_labels(
        &self,
        campaigns: &[CampaignId],
    ) -> StoreResult<Vec<CampaignLabel>> {
        let ids: Vec<Vec<u8>> = campaigns.iter().map(|id| id.as_bytes().to_vec()).collect();
        let rows = self
            .0
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?
            .client
            .query(
                "SELECT campaign_id, name, spend_preset, custom_hourly_micro_dollars \
               FROM campaigns.campaign WHERE campaign_id = ANY($1)",
                &[&ids],
            )
            .await
            .map_err(query_error)?;
        rows.iter()
            .map(|row| {
                let campaign: Vec<u8> = row.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
                Ok(CampaignLabel {
                    campaign: CampaignId::from_bytes(&campaign)
                        .map_err(|_| StoreError::InvalidRecord)?,
                    name: row.try_get(1).map_err(|_| StoreError::InvalidRecord)?,
                    spend_preset: row.try_get(2).map_err(|_| StoreError::InvalidRecord)?,
                    custom_hourly_micro_dollars: row
                        .try_get(3)
                        .map_err(|_| StoreError::InvalidRecord)?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod fundingwire_tests {
    use df_persistence::{account_closure::TimeoutPolicy, account_store::PostgresAccountStore};
    use df_portal::app_api::ports::FinancePort;

    use super::*;

    /// Opens the session's funding through the finance owner's handle, on its own connection in
    /// the finance role.
    async fn open_funding(
        config: &tokio_postgres::Config,
        transport: &df_persistence::postgres_tls::PostgresTransport,
        campaign: df_commerce::finance_ids::CampaignKey,
        session: df_commerce::finance_ids::SessionKey,
        now_ms: i64,
    ) -> Result<(), df_finance::host_funding::Error> {
        let connection = Connection::open(config, transport).await.unwrap();
        connection
            .client
            .batch_execute("SET ROLE df_finance")
            .await
            .unwrap();
        let mut funding = df_finance::host_funding::HostFunding::new(connection.client);
        funding.open(campaign, session, now_ms).await
    }

    #[tokio::test]
    async fn fundingwire_real_hosted_migrations_publish_prices_and_cancel_returns_reserved_credit()
    {
        let transport = df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly;
        let config: tokio_postgres::Config =
            "host=127.0.0.1 port=55911 user=postgres dbname=postgres"
                .parse()
                .unwrap();
        let admin = Connection::open(&config, &transport).await.unwrap();
        let token = df_customer::SecretToken::generate().unwrap();
        let database = format!("fundingwire_{}", &token.text()[..16]);
        admin
            .client
            .batch_execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
            .await
            .unwrap();
        let mut config = config;
        config.dbname(&database);
        let accounts = PostgresAccountStore::open(
            config.clone(),
            transport.clone(),
            1,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [7; 32],
        )));
        let mut db = Connection::open(&config, &transport).await.unwrap();
        crate::database::migrate(&mut db).await.unwrap();
        crate::database::migrate(&mut db).await.unwrap();
        assert!(
            db.client
                .query_one(
                    "SELECT EXISTS (SELECT 1 FROM accounts.schema_migration WHERE version = 30)",
                    &[],
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        );

        let prices: serde_json::Value = serde_json::from_str(
            &db.client
                .query_one("SELECT presets::text FROM finance.price_version", &[])
                .await
                .unwrap()
                .get::<_, String>(0),
        )
        .unwrap();
        assert_eq!(prices["story"]["hourly_ceiling_micro_dollars"], 3_000_000);
        assert_eq!(
            prices["immersive"]["hourly_ceiling_micro_dollars"],
            8_000_000
        );
        assert_eq!(
            prices["cinematic"]["hourly_ceiling_micro_dollars"],
            20_000_000
        );
        let account = df_types::AccountId::from_bytes(&[0x91; 16]).unwrap();
        let campaign = CampaignId::from_bytes(&[0x92; 16]).unwrap();
        db.client
            .execute(
                "INSERT INTO accounts.account \
                 (account_id,email_normalized,email_display,email_verified_at_ms,status,\
                  credential_generation,created_at_ms) \
                 VALUES ($1,'fundingwire@example.test','fundingwire@example.test',1,'active',1,1)",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        let tenant: Vec<u8> = db
            .client
            .query_one(
                "INSERT INTO accounts.tenant (owner_account_id) VALUES ($1) RETURNING tenant_id",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        db.client
            .execute(
                "INSERT INTO campaigns.campaign \
                 (campaign_id,tenant_id,owner_account_id,name,seat_count,status,created_at_ms,\
                  last_event_at_ms,feed_epoch) \
                 VALUES ($1,$3,$2,'Funding test',1,'active',1,1,$1)",
                &[
                    &campaign.as_bytes().as_slice(),
                    &account.as_bytes().as_slice(),
                    &tenant,
                ],
            )
            .await
            .unwrap();
        db.client
            .execute(
                "INSERT INTO campaigns.campaign_member \
                 (member_id,campaign_id,account_id,role,holds_seat,status,joined_at_ms) \
                 VALUES ($1,$1,$2,'host',true,'active',1)",
                &[
                    &campaign.as_bytes().as_slice(),
                    &account.as_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();
        let sessions = Sessions::new(Connection::open(&config, &transport).await.unwrap());
        let (session, _) = sessions.open_session(campaign).await.unwrap();
        let finance_connection = Connection::open(&config, &transport).await.unwrap();
        finance_connection
            .client
            .batch_execute("SET ROLE df_finance")
            .await
            .unwrap();
        let finance = crate::finance::Finance::new(finance_connection, accounts.clone()).unwrap();
        finance
            .purchase(account, 300, "fundingwire-cancel")
            .await
            .unwrap();
        let quote = finance
            .host_credit(account, session)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(quote.available_micro_dollars, 3_000_000);
        let operation = df_types::OperationId::from_bytes(&[0x93; 16]).unwrap();
        finance
            .consent_host_credit(
                account,
                session,
                df_account_app::wire_campaign::HostConsentRequest {
                    operation: df_commerce::finance_ids::hex(operation.as_bytes()),
                    price_version: quote.price_version,
                    hourly_micro_dollars: quote.hourly_micro_dollars,
                    cap_micro_dollars: quote.cap_micro_dollars,
                    terms_version: quote.terms_version,
                },
                operation,
            )
            .await
            .unwrap();
        open_funding(
            &config,
            &transport,
            df_commerce::finance_ids::CampaignKey::from_array(*campaign.as_bytes()),
            df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
            i64::try_from(df_customer::Clock::now_ms(&df_customer::SystemClock)).unwrap(),
        )
        .await
        .unwrap();
        finance.cancel_host_lobby(account, session).await.unwrap();
        finance.cancel_host_lobby(account, session).await.unwrap();
        assert_eq!(
            sessions.session(session).await.unwrap().unwrap().phase,
            SessionPhase::Ended
        );
        assert_eq!(
            finance
                .overview(account, false)
                .await
                .unwrap()
                .balance
                .purchased_available_micro_dollars,
            3_000_000
        );
        assert_eq!(
            db.client
                .query_one("SELECT status FROM finance.session_funding", &[])
                .await
                .unwrap()
                .get::<_, String>(0),
            "closed"
        );
        drop(finance);
        drop(accounts);
        drop(sessions);
        drop(db);
        admin
            .client
            .batch_execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
    }

    /// Start and cancellations by the host and by another account run together over one lobby
    /// whose host holds no seat, each on its own connection and so its own transaction. This
    /// checks the outcome (one winner, a clean refusal for the rest, nobody chosen as a deadlock
    /// victim, within a deadline) over six repetitions; it cannot force the transactions into one
    /// exact lock window. The lock order itself is fixed by migration 0062.
    #[tokio::test]
    async fn start_and_two_cancellations_of_a_seatless_hosts_lobby_finish_with_one_winner() {
        let transport = df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly;
        let config: tokio_postgres::Config =
            "host=127.0.0.1 port=55911 user=postgres dbname=postgres"
                .parse()
                .unwrap();
        let admin = Connection::open(&config, &transport).await.unwrap();
        let token = df_customer::SecretToken::generate().unwrap();
        let database = format!("fundingwire_{}", &token.text()[..16]);
        admin
            .client
            .batch_execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
            .await
            .unwrap();
        let mut config = config;
        config.dbname(&database);
        let accounts = PostgresAccountStore::open(
            config.clone(),
            transport.clone(),
            1,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [7; 32],
        )));
        let mut db = Connection::open(&config, &transport).await.unwrap();
        crate::database::migrate(&mut db).await.unwrap();
        let sessions = Sessions::new(Connection::open(&config, &transport).await.unwrap());
        let finance_connection = Connection::open(&config, &transport).await.unwrap();
        finance_connection
            .client
            .batch_execute("SET ROLE df_finance")
            .await
            .unwrap();
        let finance = crate::finance::Finance::new(finance_connection, accounts.clone()).unwrap();
        // The other account's cancellation runs on its own finance connection, so the two
        // cancellations are separate transactions that can overlap the Start.
        let other_connection = Connection::open(&config, &transport).await.unwrap();
        other_connection
            .client
            .batch_execute("SET ROLE df_finance")
            .await
            .unwrap();
        let other_finance =
            crate::finance::Finance::new(other_connection, accounts.clone()).unwrap();
        for number in 0_u8..6 {
            let host = df_types::AccountId::from_bytes(&[0xA0 + number; 16]).unwrap();
            let player = df_types::AccountId::from_bytes(&[0xB0 + number; 16]).unwrap();
            let campaign = CampaignId::from_bytes(&[0xC0 + number; 16]).unwrap();
            let member = df_types::MemberId::from_bytes(&[0xE0 + number; 16]).unwrap();
            let former = df_types::AccountId::from_bytes(&[0xF0 + number; 16]).unwrap();
            for (account, email) in [(host, "host"), (player, "player"), (former, "former")] {
                db.client
                    .execute(
                        "INSERT INTO accounts.account \
                         (account_id,email_normalized,email_display,email_verified_at_ms,status,\
                          credential_generation,created_at_ms) \
                         VALUES ($1,$2,$2,1,'active',1,1)",
                        &[
                            &account.as_bytes().as_slice(),
                            &format!("{email}{number}@example.test"),
                        ],
                    )
                    .await
                    .unwrap();
            }
            let tenant: Vec<u8> = db
                .client
                .query_one(
                    "INSERT INTO accounts.tenant (owner_account_id) \
                     VALUES ($1) RETURNING tenant_id",
                    &[&host.as_bytes().as_slice()],
                )
                .await
                .unwrap()
                .get(0);
            db.client
                .execute(
                    "INSERT INTO campaigns.campaign \
                     (campaign_id,tenant_id,owner_account_id,name,seat_count,status,\
                      created_at_ms,last_event_at_ms,feed_epoch) \
                     VALUES ($1,$3,$2,'Seatless',2,'active',1,1,$1)",
                    &[
                        &campaign.as_bytes().as_slice(),
                        &host.as_bytes().as_slice(),
                        &tenant,
                    ],
                )
                .await
                .unwrap();
            db.client
                .execute(
                    "INSERT INTO campaigns.campaign_member \
                     (member_id,campaign_id,account_id,role,holds_seat,status,joined_at_ms) \
                     VALUES ($1,$1,$2,'host',false,'active',1)",
                    &[&campaign.as_bytes().as_slice(), &host.as_bytes().as_slice()],
                )
                .await
                .unwrap();
            db.client
                .execute(
                    "INSERT INTO campaigns.campaign_member \
                     (member_id,campaign_id,account_id,role,holds_seat,status,joined_at_ms) \
                     VALUES ($1,$2,$3,'player',true,'active',1)",
                    &[
                        &member.as_bytes().as_slice(),
                        &campaign.as_bytes().as_slice(),
                        &player.as_bytes().as_slice(),
                    ],
                )
                .await
                .unwrap();
            db.client
                .execute(
                    "INSERT INTO df_runtime.campaign_owners \
                     (tenant_id, campaign_id, recovery_epoch, claim_seq, state, placement_id, \
                      lease_until) \
                     SELECT tenant_id, campaign_id, 1, 1, 'serving', $2, \
                            clock_timestamp() + interval '1 hour' \
                     FROM campaigns.campaign WHERE campaign_id = $1",
                    &[&campaign.as_bytes().as_slice(), &vec![13_u8; 16]],
                )
                .await
                .unwrap();
            let (session, _) = sessions.open_session(campaign).await.unwrap();
            finance
                .purchase(host, 300, &format!("seatless-{number}"))
                .await
                .unwrap();
            let quote = finance.host_credit(host, session).await.unwrap().unwrap();
            let operation = df_types::OperationId::from_bytes(&[0x93 + number; 16]).unwrap();
            finance
                .consent_host_credit(
                    host,
                    session,
                    df_account_app::wire_campaign::HostConsentRequest {
                        operation: df_commerce::finance_ids::hex(operation.as_bytes()),
                        price_version: quote.price_version,
                        hourly_micro_dollars: quote.hourly_micro_dollars,
                        cap_micro_dollars: quote.cap_micro_dollars,
                        terms_version: quote.terms_version,
                    },
                    operation,
                )
                .await
                .unwrap();
            open_funding(
                &config,
                &transport,
                df_commerce::finance_ids::CampaignKey::from_array(*campaign.as_bytes()),
                df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                i64::try_from(df_customer::Clock::now_ms(&df_customer::SystemClock)).unwrap(),
            )
            .await
            .unwrap();
            let roster = [SeatedMember {
                member,
                account: player,
            }];
            // Three different requesting accounts at once: the host's Start, the host's own
            // cancellation, and a cancellation by an account that is not (any longer) the host.
            let (started, cancelled, by_former) =
                tokio::time::timeout(std::time::Duration::from_secs(30), async {
                    tokio::join!(
                        sessions.start_session(session, campaign, &roster),
                        finance.cancel_host_lobby(host, session),
                        other_finance.cancel_host_lobby(former, session)
                    )
                })
                .await
                .expect("no side waits on another forever");
            assert!(
                matches!(
                    by_former,
                    Err(df_portal::app_api::ports::PortError::Forbidden)
                ),
                "{by_former:?}"
            );
            // Whichever won, the loser was refused cleanly: a deadlock aborts one with
            // `Unavailable`/`UnknownOutcome`, which neither answer here is.
            match (&started, &cancelled) {
                (Ok(()), Err(df_portal::app_api::ports::PortError::Refused(_))) => {}
                (Err(StoreError::FenceStale), Ok(())) => {}
                other => panic!("one winner and one clean refusal expected, got {other:?}"),
            }
        }
        drop(finance);
        drop(accounts);
        drop(sessions);
        drop(db);
        admin
            .client
            .batch_execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
    }
}

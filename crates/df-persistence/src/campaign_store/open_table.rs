//! The one-table-per-host rule and the host-change guards. The lobby opener (`df-hosted`
//! `Sessions::open_session`) and unarchive use the per-host lock and the other-table check; host
//! transfer and account-closure handover refuse while the campaign itself has a live table.
//!
//! THE lock order, the only one, for every path that locks account, campaign or session rows
//! (Start, host cancellation in finance, lobby opening, host transfer, closure handover,
//! unarchive):
//! 1. account rows (id order; the host's share lock), 2. [`LOCK_SQL`] for that host,
//! 3. the campaign row, 4. the runtime session row, 5. the campaign's child rows.

use df_campaign::errors::{Failure, Outcome, StoreError, StoreResult};
use df_types::{AccountId, CampaignId};

use super::conn::Tx;

/// Takes the open-table lock of the host account `$1` until the transaction ends.
pub const LOCK_SQL: &str =
    "SELECT pg_advisory_xact_lock(hashtextextended('df-open-table:' || encode($1, 'hex'), 0))";

/// `true` when the account `$1` hosts a live table in an active campaign other than campaign `$2`
/// (migration 0061; the store's role reads no runtime table, so it asks through this function).
pub const OTHER_TABLE_SQL: &str = "SELECT df_runtime.host_has_other_live_table($1, $2)";

/// `true` when campaign `$1` has a live (not ended) session (migration 0062).
pub const LIVE_SESSION_SQL: &str = "SELECT df_runtime.campaign_has_live_session($1)";

/// `true` when campaign `$1`'s session is past the lobby: preparing or playing (migration 0070).
pub const PAST_LOBBY_SQL: &str = "SELECT df_runtime.campaign_session_past_lobby($1)";

/// `true` when campaign `$1` has had a session in any phase (migration 0061).
pub const CAMPAIGN_HAS_SESSION_SQL: &str = "SELECT df_runtime.campaign_has_session($1)";

/// Waits for the host's open-table lock.
pub(super) async fn lock(tx: &Tx<'_>, host: AccountId) -> StoreResult<()> {
    tx.query(LOCK_SQL, &[&host.as_bytes().as_slice()]).await?;
    Ok(())
}

/// Whether the host already has a live table in a campaign other than `campaign`. The caller
/// holds the host's lock.
pub(super) async fn hosts_another(
    tx: &Tx<'_>,
    host: AccountId,
    campaign: CampaignId,
) -> StoreResult<bool> {
    let row = tx
        .query_one(
            OTHER_TABLE_SQL,
            &[&host.as_bytes().as_slice(), &campaign.as_bytes().as_slice()],
        )
        .await?;
    row.try_get(0).map_err(|_| StoreError::InvalidRecord)
}

/// Whether the campaign has a live (not ended) session. The caller holds the campaign lock, so a
/// lobby cannot open or end between this check and the change it guards.
pub(super) async fn has_live_session(tx: &Tx<'_>, campaign: CampaignId) -> StoreResult<bool> {
    let row = tx
        .query_one(LIVE_SESSION_SQL, &[&campaign.as_bytes().as_slice()])
        .await?;
    row.try_get(0).map_err(|_| StoreError::InvalidRecord)
}

/// Whether the campaign's session is past the lobby (preparing or playing). An idle lobby is not:
/// the owner, who may not be the host and cannot end a lobby, is never locked out of archive and
/// delete by one. The caller holds the campaign lock.
pub(super) async fn session_past_lobby(tx: &Tx<'_>, campaign: CampaignId) -> StoreResult<bool> {
    let row = tx
        .query_one(PAST_LOBBY_SQL, &[&campaign.as_bytes().as_slice()])
        .await?;
    row.try_get(0).map_err(|_| StoreError::InvalidRecord)
}

/// Whether the campaign has ever had a session. The caller holds the campaign lock.
pub(super) async fn has_session(tx: &Tx<'_>, campaign: CampaignId) -> StoreResult<bool> {
    let row = tx
        .query_one(CAMPAIGN_HAS_SESSION_SQL, &[&campaign.as_bytes().as_slice()])
        .await?;
    row.try_get(0).map_err(|_| StoreError::InvalidRecord)
}

/// Refuses with [`StoreError::TableOpen`] when the host already has another live table.
pub(super) async fn require_free(
    tx: &Tx<'_>,
    host: AccountId,
    campaign: CampaignId,
) -> Outcome<()> {
    if hosts_another(tx, host, campaign).await? {
        return Err(Failure::Store(StoreError::TableOpen));
    }
    Ok(())
}

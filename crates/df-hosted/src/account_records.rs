//! The account page's own records on the hosted database: the customer's email choices and data
//! export requests, and the assets the media catalog holds for them. Each adapter owns one
//! connection and opens nothing the catalog or the account service owns; the media catalog is
//! read, never written.

use std::sync::Arc;

use df_account_app::wire::{
    ActionOutcome, AssetHoldState, AssetKind, AssetRow, AssetsView, EmailPreferences, ExportStatus,
};
use df_customer::{DataQuota, ExportCampaignExcerpt, ExportCharacter, ExportUpload};
use df_portal::app_api::ports::*;
use df_types::{AccountId, CampaignId, OperationId};
use tokio::sync::Mutex;

use crate::database::Connection;

/// Assets in one page of the account's asset list.
const ASSET_PAGE_ROWS: i64 = 50;

/// What a customer who never saved a choice has: product news off, session reminders on.
const DEFAULT_PREFERENCES: EmailPreferences = EmailPreferences {
    product_news: false,
    session_reminders: true,
    transactional_always_on: true,
};

fn audit_failed(error: &tokio_postgres::Error) {
    df_observe::record_audit_line(
        "hosted.account_records_failed",
        format!(
            "HOSTED account_records_failed cause={} sqlstate={}",
            if error.code().is_some() {
                "database"
            } else {
                "connection"
            },
            error.code().map_or("none", |code| code.code())
        ),
    );
}

/// A read that failed changed nothing.
fn read_failed(error: &tokio_postgres::Error) -> PortError {
    audit_failed(error);
    PortError::Unavailable
}

/// A write the database refused changed nothing; a write whose answer was lost (no database error:
/// the connection broke) may or may not have been applied, which only a retry can settle.
fn write_failed(error: &tokio_postgres::Error) -> PortError {
    audit_failed(error);
    if error.as_db_error().is_some() {
        PortError::Unavailable
    } else {
        PortError::UnknownOutcome
    }
}

/// Email choices (`hosted.email_preference`) and data-export requests
/// (`hosted.data_export_request`). The copy of the data is built on demand when it is
/// downloaded, so a recorded request is ready.
#[derive(Clone)]
pub(crate) struct Extras(Arc<Mutex<Connection>>);

impl Extras {
    pub(crate) fn new(connection: Connection) -> Self {
        Self(Arc::new(Mutex::new(connection)))
    }
}

impl AccountExtrasPort for Extras {
    async fn preferences(&self, account: AccountId) -> PortResult<EmailPreferences> {
        let row = self
            .0
            .lock()
            .await
            .client
            .query_opt(
                "SELECT product_news, session_reminders FROM hosted.email_preference \
                  WHERE account_id = $1",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        let Some(row) = row else {
            return Ok(DEFAULT_PREFERENCES);
        };
        Ok(EmailPreferences {
            product_news: row.try_get(0).map_err(|error| read_failed(&error))?,
            session_reminders: row.try_get(1).map_err(|error| read_failed(&error))?,
            transactional_always_on: true,
        })
    }

    /// An operation applies once, in the order operations arrive: a retry of an operation already
    /// applied only reports it, so an older retry can never undo a newer choice. The same
    /// operation with other choices is `OPERATION_REUSED`.
    async fn save_preferences(
        &self,
        account: AccountId,
        preferences: EmailPreferences,
        operation: OperationId,
    ) -> PortResult<()> {
        let mut connection = self.0.lock().await;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(|error| write_failed(&error))?;
        let first = transaction
            .execute(
                "INSERT INTO hosted.email_preference_operation \
                    (account_id, operation_id, product_news, session_reminders, applied_at_ms) \
                 VALUES ($1, $2, $3, $4, (extract(epoch FROM clock_timestamp()) * 1000)::bigint) \
                 ON CONFLICT (account_id, operation_id) DO NOTHING",
                &[
                    &account.as_bytes().as_slice(),
                    &operation.as_bytes().as_slice(),
                    &preferences.product_news,
                    &preferences.session_reminders,
                ],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        if first == 0 {
            let applied = transaction
                .query_one(
                    "SELECT product_news, session_reminders \
                       FROM hosted.email_preference_operation \
                      WHERE account_id = $1 AND operation_id = $2",
                    &[
                        &account.as_bytes().as_slice(),
                        &operation.as_bytes().as_slice(),
                    ],
                )
                .await
                .map_err(|error| write_failed(&error))?;
            let same = applied.try_get::<_, bool>(0).ok() == Some(preferences.product_news)
                && applied.try_get::<_, bool>(1).ok() == Some(preferences.session_reminders);
            transaction
                .rollback()
                .await
                .map_err(|error| write_failed(&error))?;
            return if same {
                Ok(())
            } else {
                Err(PortError::OPERATION_REUSED)
            };
        }
        transaction
            .execute(
                "INSERT INTO hosted.email_preference \
                    (account_id, product_news, session_reminders, updated_at_ms) \
                 VALUES ($1, $2, $3, (extract(epoch FROM clock_timestamp()) * 1000)::bigint) \
                 ON CONFLICT (account_id) DO UPDATE SET product_news = EXCLUDED.product_news, \
                    session_reminders = EXCLUDED.session_reminders, \
                    updated_at_ms = EXCLUDED.updated_at_ms",
                &[
                    &account.as_bytes().as_slice(),
                    &preferences.product_news,
                    &preferences.session_reminders,
                ],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        transaction
            .commit()
            .await
            .map_err(|error| write_failed(&error))
    }

    async fn export_status(&self, account: AccountId) -> PortResult<(ExportStatus, Option<u64>)> {
        let row = self
            .0
            .lock()
            .await
            .client
            .query_opt(
                "SELECT requested_at_ms, prepared_at_ms FROM hosted.data_export_request \
                  WHERE account_id = $1",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        let Some(row) = row else {
            return Ok((ExportStatus::NotRequested, None));
        };
        // A plain read: a job is ready only if it was prepared (when it was asked for, or when it
        // was asked for again); reading its status prepares nothing.
        let job = job_of(&row)?;
        Ok((job.status, job.requested_at_ms))
    }

    async fn export_allowance(&self, account: AccountId, quota: DataQuota) -> PortResult<u32> {
        let connection = self.0.lock().await;
        let spent = spent_in_window(&connection.client, account, quota)
            .await
            .map_err(|error| read_failed(&error))?;
        Ok(quota.limit.saturating_sub(spent))
    }

    /// One transaction, under the account's lock for data actions: an existing job is answered as
    /// it stands with nothing recorded; otherwise the actions in the window are counted, and at the
    /// limit nothing is recorded; otherwise the spend and the job are inserted together. The
    /// account is the job's primary key, so two requests can never both create one. A new job is
    /// prepared at once; if that cannot be done it stays requested.
    async fn admit_export_request(
        &self,
        account: AccountId,
        operation: OperationId,
        quota: DataQuota,
    ) -> PortResult<ExportAdmission> {
        let mut connection = self.0.lock().await;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(|error| write_failed(&error))?;
        lock_data_actions(&transaction, account)
            .await
            .map_err(|error| write_failed(&error))?;
        let existing = transaction
            .query_opt(
                "SELECT requested_at_ms, prepared_at_ms FROM hosted.data_export_request \
                  WHERE account_id = $1",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        if let Some(row) = existing {
            let job = job_of(&row)?;
            transaction
                .rollback()
                .await
                .map_err(|error| write_failed(&error))?;
            drop(connection);
            return Ok(ExportAdmission::Existing(
                self.prepared_or_waiting(account, job).await,
            ));
        }
        let spent = spent_in_window(&transaction, account, quota)
            .await
            .map_err(|error| write_failed(&error))?;
        if spent >= quota.limit {
            transaction
                .rollback()
                .await
                .map_err(|error| write_failed(&error))?;
            return Ok(ExportAdmission::QuotaExhausted);
        }
        let _ = record_action(&transaction, account, "request")
            .await
            .map_err(|error| write_failed(&error))?;
        let created = transaction
            .query_one(
                "INSERT INTO hosted.data_export_request \
                    (account_id, operation_id, requested_at_ms) \
                 VALUES ($1, $2, (extract(epoch FROM clock_timestamp()) * 1000)::bigint) \
                 RETURNING requested_at_ms, prepared_at_ms",
                &[
                    &account.as_bytes().as_slice(),
                    &operation.as_bytes().as_slice(),
                ],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        let job = job_of(&created)?;
        transaction
            .commit()
            .await
            .map_err(|error| write_failed(&error))?;
        drop(connection);
        Ok(ExportAdmission::Created(
            self.prepared_or_waiting(account, job).await,
        ))
    }

    /// Gives back the one data action `reservation` took (its row id), in one statement, and no
    /// other; a reservation already released, or an id that names none of the account's, changes
    /// nothing.
    async fn release_export_download(
        &self,
        account: AccountId,
        reservation: &ExportReservation,
    ) -> PortResult<()> {
        let Ok(action) = reservation.id.parse::<i64>() else {
            return Ok(());
        };
        self.0
            .lock()
            .await
            .client
            .execute(
                "DELETE FROM hosted.data_action \
                  WHERE action_id = $2 AND account_id = $1 AND kind = 'download'",
                &[&account.as_bytes().as_slice(), &action],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        Ok(())
    }

    /// Counts the data actions in the window and, with room, records one for a download in the
    /// same transaction, under the same account lock as a request.
    async fn admit_export_download(
        &self,
        account: AccountId,
        quota: DataQuota,
    ) -> PortResult<Option<ExportReservation>> {
        let mut connection = self.0.lock().await;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(|error| write_failed(&error))?;
        lock_data_actions(&transaction, account)
            .await
            .map_err(|error| write_failed(&error))?;
        let spent = spent_in_window(&transaction, account, quota)
            .await
            .map_err(|error| write_failed(&error))?;
        if spent >= quota.limit {
            transaction
                .rollback()
                .await
                .map_err(|error| write_failed(&error))?;
            return Ok(None);
        }
        let action = record_action(&transaction, account, "download")
            .await
            .map_err(|error| write_failed(&error))?;
        transaction
            .commit()
            .await
            .map_err(|error| write_failed(&error))?;
        Ok(Some(ExportReservation {
            id: action.to_string(),
        }))
    }

    /// The character templates the account owns (not deleted), as the library stores them: the
    /// stored identity record (a JSON object with the character's `name`) in `details`. A record
    /// that is not that is not a template this adapter can read, and refuses the whole copy.
    async fn character_templates(&self, account: AccountId) -> PortResult<Vec<ExportCharacter>> {
        let rows = self
            .0
            .lock()
            .await
            .client
            .query(
                "SELECT t.template_id, r.identity_record, r.provenance, r.rules_version, \
                        to_char(to_timestamp(t.created_at_ms / 1000.0) AT TIME ZONE 'UTC', \
                                'YYYY-MM-DD'), t.archived_at_ms IS NOT NULL \
                   FROM library.character_template t \
                   JOIN library.template_revision r \
                     ON r.template_id = t.template_id AND r.revision = t.current_revision \
                  WHERE t.account_id = $1 AND t.deleted_at_ms IS NULL \
                  ORDER BY t.created_at_ms, t.template_id",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        rows.iter()
            .map(|row| {
                let id: Vec<u8> = row.try_get(0).map_err(|error| read_failed(&error))?;
                let record: Vec<u8> = row.try_get(1).map_err(|error| read_failed(&error))?;
                let how: String = row.try_get(2).map_err(|error| read_failed(&error))?;
                let rules: String = row.try_get(3).map_err(|error| read_failed(&error))?;
                let made: String = row.try_get(4).map_err(|error| read_failed(&error))?;
                let archived: bool = row.try_get(5).map_err(|error| read_failed(&error))?;
                let details = String::from_utf8(record).ok();
                let name = details
                    .as_deref()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                    .and_then(|value| value.get("name")?.as_str().map(str::to_owned));
                let (Some(details), Some(name)) = (details, name) else {
                    df_observe::record_audit_line(
                        "hosted.account_records_failed",
                        "HOSTED account_records_failed cause=template_record_unreadable".to_owned(),
                    );
                    return Err(PortError::Unavailable);
                };
                Ok(ExportCharacter {
                    template_id: df_commerce::finance_ids::hex(&id),
                    name,
                    summary: format!(
                        "{} on {made}, rules {rules}{}",
                        how.replace('_', " "),
                        if archived { ", archived" } else { "" }
                    ),
                    details,
                })
            })
            .collect()
    }

    /// The entries of each campaign's record the account's own audience may read. The hosted
    /// database keeps no campaign-scoped record that carries an audience (the story memory is not
    /// scoped to a campaign here, and its private entries name a hero, not an account), so there is
    /// nothing to filter and an excerpt cannot be made honestly: an account that belongs to or
    /// played in any campaign is refused, and an account with none has nothing to take.
    async fn campaign_excerpts(
        &self,
        account: AccountId,
    ) -> PortResult<Vec<ExportCampaignExcerpt>> {
        let belongs: bool = self
            .0
            .lock()
            .await
            .client
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM campaigns.campaign_member \
                                 WHERE account_id = $1 AND status = 'active') \
                     OR EXISTS (SELECT 1 FROM hosted.session_start \
                                 WHERE players @> ARRAY[$1::bytea])",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .map_err(|error| read_failed(&error))?
            .try_get(0)
            .map_err(|error| read_failed(&error))?;
        if belongs {
            df_observe::record_audit_line(
                "hosted.account_records_failed",
                "HOSTED account_records_failed cause=no_audience_scoped_campaign_record".to_owned(),
            );
            return Err(PortError::Unavailable);
        }
        Ok(Vec::new())
    }

    /// The files the account uploaded: `media.upload` rows whose asset is ready or archived. Media
    /// the service generated is not an upload and is listed with the assets.
    async fn owned_uploads(&self, account: AccountId) -> PortResult<Vec<ExportUpload>> {
        let rows = self
            .0
            .lock()
            .await
            .client
            .query(
                "SELECT u.upload_id, u.purpose, a.created_at_ms, \
                        coalesce(a.byte_length, u.declared_bytes) \
                   FROM media.upload u JOIN media.asset a ON a.asset_id = u.asset_id \
                  WHERE u.account_id = $1 AND a.state IN ('ready', 'archived') \
                  ORDER BY a.created_at_ms, u.upload_id",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        rows.iter()
            .map(|row| {
                let id: Vec<u8> = row.try_get(0).map_err(|error| read_failed(&error))?;
                let created: i64 = row.try_get(2).map_err(|error| read_failed(&error))?;
                let size: i64 = row.try_get(3).map_err(|error| read_failed(&error))?;
                Ok(ExportUpload {
                    upload_id: df_commerce::finance_ids::hex(&id),
                    kind: row.try_get(1).map_err(|error| read_failed(&error))?,
                    uploaded_at_ms: u64::try_from(created).map_err(|_| PortError::Unavailable)?,
                    size_bytes: u64::try_from(size).map_err(|_| PortError::Unavailable)?,
                })
            })
            .collect()
    }
}

impl Extras {
    /// Marks the account's job prepared once every section the account's own records supply can be
    /// read, and answers the job: ready when prepared, otherwise still requested.
    async fn prepared_or_waiting(&self, account: AccountId, job: ExportJob) -> ExportJob {
        let prepared = self.prepare(account).await;
        ExportJob {
            status: if prepared || job.status == ExportStatus::Ready {
                ExportStatus::Ready
            } else {
                ExportStatus::Requested
            },
            requested_at_ms: job.requested_at_ms,
        }
    }
}

impl Extras {
    /// Marks the account's job prepared once every section the account's own records supply can be
    /// read; true when it is prepared. A job whose sections cannot be read stays requested.
    async fn prepare(&self, account: AccountId) -> bool {
        let sections_read = self.character_templates(account).await.is_ok()
            && self.campaign_excerpts(account).await.is_ok()
            && self.owned_uploads(account).await.is_ok();
        sections_read
            && self
                .0
                .lock()
                .await
                .client
                .execute(
                    "UPDATE hosted.data_export_request \
                        SET prepared_at_ms = greatest(requested_at_ms, \
                            (extract(epoch FROM clock_timestamp()) * 1000)::bigint) \
                      WHERE account_id = $1 AND prepared_at_ms IS NULL",
                    &[&account.as_bytes().as_slice()],
                )
                .await
                .is_ok()
    }

    /// Prepares the oldest jobs still waiting (a job whose preparation failed when it was asked
    /// for, or whose sections have changed since); the number prepared.
    pub(crate) async fn prepare_waiting(&self) -> PortResult<usize> {
        let waiting = self
            .0
            .lock()
            .await
            .client
            .query(
                "SELECT account_id FROM hosted.data_export_request \
                  WHERE prepared_at_ms IS NULL ORDER BY requested_at_ms LIMIT 50",
                &[],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        let mut prepared = 0;
        for row in waiting {
            let id: Vec<u8> = row.try_get(0).map_err(|error| read_failed(&error))?;
            let account = AccountId::from_bytes(&id).map_err(|_| PortError::Unavailable)?;
            if self.prepare(account).await {
                prepared += 1;
            }
        }
        Ok(prepared)
    }

    /// Starts the task that prepares waiting jobs every `interval`; dropping the handle stops it.
    pub(crate) fn spawn_preparer(&self, interval: std::time::Duration) -> ExportPreparer {
        let extras = self.clone();
        ExportPreparer(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                let _ = extras.prepare_waiting().await;
            }
        }))
    }
}

/// The running preparer of waiting export jobs; dropping it stops it.
pub(crate) struct ExportPreparer(tokio::task::JoinHandle<()>);

impl Drop for ExportPreparer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The advisory-lock namespace for one account's data actions.
const DATA_ACTION_LOCK: i32 = 113;

/// Serializes the account's data actions (requests and downloads) until the transaction ends, so
/// the count and the insert that follow it cannot interleave with another.
async fn lock_data_actions(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
) -> Result<(), tokio_postgres::Error> {
    transaction
        .execute(
            "SELECT pg_advisory_xact_lock($1, hashtext($2))",
            &[
                &DATA_ACTION_LOCK,
                &df_commerce::finance_ids::hex(account.as_bytes()),
            ],
        )
        .await
        .map(drop)
}

/// The account's data actions inside the quota's window.
async fn spent_in_window(
    client: &impl tokio_postgres::GenericClient,
    account: AccountId,
    quota: DataQuota,
) -> Result<u32, tokio_postgres::Error> {
    let window = i64::try_from(quota.window_ms).unwrap_or(i64::MAX);
    let spent: i64 = client
        .query_one(
            "SELECT count(*) FROM hosted.data_action WHERE account_id = $1 \
                AND at_ms > (extract(epoch FROM clock_timestamp()) * 1000)::bigint - $2",
            &[&account.as_bytes().as_slice(), &window],
        )
        .await?
        .try_get(0)?;
    Ok(u32::try_from(spent).unwrap_or(u32::MAX))
}

async fn record_action(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
    kind: &str,
) -> Result<i64, tokio_postgres::Error> {
    transaction
        .query_one(
            "INSERT INTO hosted.data_action (account_id, kind, at_ms) \
             VALUES ($1, $2, (extract(epoch FROM clock_timestamp()) * 1000)::bigint) \
             RETURNING action_id",
            &[&account.as_bytes().as_slice(), &kind],
        )
        .await?
        .try_get(0)
}

/// The job a (requested, prepared) row of `hosted.data_export_request` describes: ready only once
/// it is prepared.
fn job_of(row: &tokio_postgres::Row) -> PortResult<ExportJob> {
    let read = |error: tokio_postgres::Error| read_failed(&error);
    let requested: i64 = row.try_get(0).map_err(read)?;
    let prepared: Option<i64> = row.try_get(1).map_err(read)?;
    Ok(ExportJob {
        status: if prepared.is_some() {
            ExportStatus::Ready
        } else {
            ExportStatus::Requested
        },
        requested_at_ms: Some(u64::try_from(requested).map_err(|_| PortError::Unavailable)?),
    })
}

/// The account's pictures, music and video from the media catalog (`media.asset`): the assets the
/// account originated that are ready or archived **and whose current audience includes the
/// account**. Being the originator is not enough: an asset whose audience was narrowed to others,
/// withheld, or tied to a campaign the account has left is not listed (nor counted), and a
/// campaign's name and id are shown only while the account is an active member of it. The catalog
/// has no thumbnail route for the account pages and serves no asset bytes to them yet, so a row
/// carries no thumbnail and no media link, and the page keeps its fallback icon and offers nothing
/// to open.
pub(crate) struct Assets(Arc<Mutex<Connection>>);

impl Assets {
    pub(crate) fn new(connection: Connection) -> Self {
        Self(Arc::new(Mutex::new(connection)))
    }
}

/// The wire kind a catalog asset shows as: a picture made for a character is a portrait, any
/// other picture a scene.
const KIND_SQL: &str = "CASE WHEN a.kind = 'image' AND a.template_id IS NOT NULL THEN 'portrait' \
                             WHEN a.kind = 'image' THEN 'scene' \
                             WHEN a.kind = 'audio' THEN 'music' \
                             ELSE 'video' END";

/// The assets of the account the page may list: media the service generated for it (not its
/// uploads, which `Extras::owned_uploads` lists), ready or archived, that its current audience
/// includes (`$1` is the account; `a` is `media.asset`, `mm` the account's active membership of
/// the asset's campaign, if any).
const LISTABLE_SQL: &str = "a.origin_account = $1 AND a.provenance = 'generated' \
    AND a.state IN ('ready', 'archived') \
    AND a.kind IN ('image', 'audio', 'video') \
    AND (a.audience_kind = 'public_static' \
         OR (a.audience_kind = 'owner_private' AND a.audience_account = $1) \
         OR (a.audience_kind IN ('campaign_shared', 'host', 'members') AND EXISTS ( \
              SELECT 1 FROM campaigns.campaign_member am \
               WHERE am.campaign_id = a.audience_campaign AND am.account_id = $1 \
                 AND am.status = 'active' \
                 AND (a.audience_kind = 'campaign_shared' \
                      OR (a.audience_kind = 'host' AND am.role = 'host') \
                      OR (a.audience_kind = 'members' \
                          AND am.member_id = ANY(a.audience_members)))))) ";

/// The account's active membership of the asset's campaign.
const MEMBERSHIP_JOIN_SQL: &str = "LEFT JOIN campaigns.campaign_member mm \
         ON mm.campaign_id = a.campaign_id AND mm.account_id = $1 AND mm.status = 'active'";

fn kind_name(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Portrait => "portrait",
        AssetKind::Scene => "scene",
        AssetKind::Music => "music",
        AssetKind::Video => "video",
    }
}

fn parse_kind(text: &str) -> PortResult<AssetKind> {
    Ok(match text {
        "portrait" => AssetKind::Portrait,
        "scene" => AssetKind::Scene,
        "music" => AssetKind::Music,
        "video" => AssetKind::Video,
        _ => return Err(PortError::Unavailable),
    })
}

impl AssetsPort for Assets {
    async fn list(
        &self,
        account: AccountId,
        kind: Option<AssetKind>,
        campaign_id: Option<&str>,
        cursor: Option<&str>,
    ) -> PortResult<AssetsView> {
        let campaign = campaign_id
            .map(|text| CampaignId::from_hex(text).map_err(|_| PortError::NotFound))
            .transpose()?;
        let campaign = campaign.map(|id| id.as_bytes().to_vec());
        let after = cursor
            .map(|text| {
                let (at, id) = text.split_once('.').ok_or(PortError::NotFound)?;
                let id: [u8; 16] = df_commerce::finance_ids::unhex(id)
                    .and_then(|id| id.try_into().ok())
                    .ok_or(PortError::NotFound)?;
                Ok::<_, PortError>((
                    at.parse::<i64>().map_err(|_| PortError::NotFound)?,
                    id.to_vec(),
                ))
            })
            .transpose()?;
        let (after_at, after_id) = match after {
            Some((at, id)) => (Some(at), Some(id)),
            None => (None, None),
        };
        let kind = kind.map(kind_name);
        let connection = self.0.lock().await;
        let total: i64 = connection
            .client
            .query_one(
                &format!(
                    "SELECT count(*) FROM media.asset a {MEMBERSHIP_JOIN_SQL} \
                      WHERE {LISTABLE_SQL} AND ($2::text IS NULL OR {KIND_SQL} = $2) \
                        AND ($3::bytea IS NULL \
                             OR (mm.member_id IS NOT NULL AND a.campaign_id = $3))"
                ),
                &[&account.as_bytes().as_slice(), &kind, &campaign],
            )
            .await
            .map_err(|error| read_failed(&error))?
            .try_get(0)
            .map_err(|error| read_failed(&error))?;
        let rows = connection
            .client
            .query(
                &format!(
                    "SELECT a.asset_id, {KIND_SQL}, \
                            CASE WHEN mm.member_id IS NOT NULL THEN a.campaign_id END, \
                            CASE WHEN mm.member_id IS NOT NULL THEN c.name END, \
                            a.created_at_ms, coalesce(a.byte_length, 0), a.state \
                       FROM media.asset a {MEMBERSHIP_JOIN_SQL} \
                       LEFT JOIN campaigns.campaign c ON c.campaign_id = a.campaign_id \
                      WHERE {LISTABLE_SQL} AND ($2::text IS NULL OR {KIND_SQL} = $2) \
                        AND ($3::bytea IS NULL \
                             OR (mm.member_id IS NOT NULL AND a.campaign_id = $3)) \
                        AND ($4::bigint IS NULL \
                             OR (a.created_at_ms, a.asset_id) < ($4::bigint, $5::bytea)) \
                      ORDER BY a.created_at_ms DESC, a.asset_id DESC LIMIT $6"
                ),
                &[
                    &account.as_bytes().as_slice(),
                    &kind,
                    &campaign,
                    &after_at,
                    &after_id,
                    &(ASSET_PAGE_ROWS + 1),
                ],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        drop(connection);
        let has_more = rows.len() > ASSET_PAGE_ROWS as usize;
        let mut assets = Vec::with_capacity(rows.len());
        let mut next_cursor = None;
        for row in rows.iter().take(ASSET_PAGE_ROWS as usize) {
            let asset: Vec<u8> = row.try_get(0).map_err(|error| read_failed(&error))?;
            let created: i64 = row.try_get(4).map_err(|error| read_failed(&error))?;
            let campaign: Option<Vec<u8>> = row.try_get(2).map_err(|error| read_failed(&error))?;
            let state: String = row.try_get(6).map_err(|error| read_failed(&error))?;
            let kind: String = row.try_get(1).map_err(|error| read_failed(&error))?;
            next_cursor = Some(format!(
                "{created}.{}",
                df_commerce::finance_ids::hex(&asset)
            ));
            assets.push(AssetRow {
                asset_id: df_commerce::finance_ids::hex(&asset),
                kind: parse_kind(&kind)?,
                campaign_id: campaign.as_deref().map(df_commerce::finance_ids::hex),
                campaign_name: row.try_get(3).map_err(|error| read_failed(&error))?,
                created_at_ms: u64::try_from(created).map_err(|_| PortError::Unavailable)?,
                size_bytes: u64::try_from(
                    row.try_get::<_, i64>(5)
                        .map_err(|error| read_failed(&error))?,
                )
                .map_err(|_| PortError::Unavailable)?,
                thumbnail_url: None,
                media_url: None,
                hold_state: if state == "archived" {
                    AssetHoldState::Retained
                } else {
                    AssetHoldState::Ready
                },
            });
        }
        Ok(AssetsView {
            assets,
            next_cursor: next_cursor.filter(|_| has_more),
            total: u64::try_from(total).map_err(|_| PortError::Unavailable)?,
        })
    }

    async fn set_hold(
        &self,
        _act: OperatorAct,
        _account: AccountId,
        _asset_id: &str,
        _held: bool,
    ) -> PortResult<ActionOutcome> {
        // The catalog has no hold state to set (owner O2).
        crate::ports::unavailable("O2")
    }
}

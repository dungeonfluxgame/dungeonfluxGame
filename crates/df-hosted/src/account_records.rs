//! The account page's own records on the hosted database: the customer's email choices and data
//! export requests, and the assets the media catalog holds for them. Each adapter owns one
//! connection and opens nothing the catalog or the account service owns; the media catalog is
//! read, never written.

use std::sync::Arc;

use df_account_app::wire::{
    ActionOutcome, AssetHoldState, AssetKind, AssetRow, AssetsView, EmailPreferences, ExportStatus,
};
use df_customer::{
    DataQuota, ExportCampaignExcerpt, ExportCharacter, ExportExcerptEntry, ExportPage,
    ExportPageRequest, ExportUpload,
};
use df_portal::app_api::ports::{
    AccountExtrasPort, AssetsPort, DownloadAdmission, EXPORT_BUILD_DEADLINE_MS, ExportAdmission,
    ExportJob, ExportReservation, MAXIMUM_DOWNLOAD_REPLAYS, OperatorAct, PortError, PortResult,
};
use df_types::{AccountId, CampaignId, OperationId};

use crate::database::Pool;

/// Assets in one page of the account's asset list.
const ASSET_PAGE_ROWS: i64 = 50;

/// What a customer who never saved a choice has: product news off, session reminders on.
const DEFAULT_PREFERENCES: EmailPreferences = EmailPreferences::DEFAULT;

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
pub(crate) struct Extras(Pool, Arc<std::sync::OnceLock<SectionReaders>>);

/// The owners of the sections of a copy that are not the account's own records: the ledger's
/// usage statements and the generated media. A copy is ready only when these can be read too.
struct SectionReaders {
    finance: crate::finance::Finance,
    assets: Assets,
}

impl Extras {
    pub(crate) fn new(connection: impl Into<Pool>) -> Self {
        Self(connection.into(), Arc::new(std::sync::OnceLock::new()))
    }

    /// Gives the adapter the other owners' sections to read when it prepares a copy. Called once
    /// at composition; without it a copy is never reported prepared.
    pub(crate) fn connect_readers(&self, finance: crate::finance::Finance, assets: Assets) {
        let _ = self.1.set(SectionReaders { finance, assets });
    }
}

impl AccountExtrasPort for Extras {
    async fn preferences(&self, account: AccountId) -> PortResult<EmailPreferences> {
        let row = self
            .0
            .acquire()
            .await
            .map_err(|_| PortError::Unavailable)?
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
        let mut connection = self.0.acquire().await.map_err(|_| PortError::Unavailable)?;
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
            .acquire()
            .await
            .map_err(|_| PortError::Unavailable)?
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
        let connection = self.0.acquire().await.map_err(|_| PortError::Unavailable)?;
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
        let mut connection = self.0.acquire().await.map_err(|_| PortError::Unavailable)?;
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
            .acquire()
            .await
            .map_err(|_| PortError::Unavailable)?
            .client
            .execute(
                "DELETE FROM hosted.data_action \
                  WHERE action_id = $2 AND account_id = $1 AND kind = 'download' \
                    AND confirmed_at_ms IS NULL",
                &[&account.as_bytes().as_slice(), &action],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        Ok(())
    }

    /// The delivery gate, in one transaction under the account's data-action lock. A reservation
    /// that is missing, or unconfirmed past the build deadline (given back here), is `NotFound`:
    /// its slot is not spent, so its copy must not be delivered. An unconfirmed one within the
    /// deadline becomes delivered. A delivered one counts one repeat while fewer than
    /// `MAXIMUM_DOWNLOAD_REPLAYS` were delivered, and is `Throttled` after, so concurrent repeats
    /// cannot deliver more than the bound.
    async fn confirm_export_download(
        &self,
        account: AccountId,
        reservation: &ExportReservation,
    ) -> PortResult<()> {
        let Ok(action) = reservation.id.parse::<i64>() else {
            return Err(PortError::NotFound);
        };
        let mut connection = self.0.acquire().await.map_err(|_| PortError::Unavailable)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(|error| write_failed(&error))?;
        lock_data_actions(&transaction, account)
            .await
            .map_err(|error| write_failed(&error))?;
        let account_id = account.as_bytes().as_slice();
        let deadline = i64::try_from(EXPORT_BUILD_DEADLINE_MS).unwrap_or(i64::MAX);
        let row = transaction
            .query_opt(
                "SELECT confirmed_at_ms IS NOT NULL, \
                        at_ms < (extract(epoch FROM clock_timestamp()) * 1000)::bigint - $3 \
                   FROM hosted.data_action \
                  WHERE action_id = $2 AND account_id = $1 AND kind = 'download'",
                &[&account_id, &action, &deadline],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        let answer = match row {
            None => Err(PortError::NotFound),
            Some(row) => {
                let delivered: bool = row.try_get(0).map_err(|error| read_failed(&error))?;
                let expired: bool = row.try_get(1).map_err(|error| read_failed(&error))?;
                if !delivered && expired {
                    transaction
                        .execute(
                            "DELETE FROM hosted.data_action WHERE action_id = $1",
                            &[&action],
                        )
                        .await
                        .map_err(|error| write_failed(&error))?;
                    Err(PortError::NotFound)
                } else if !delivered {
                    transaction
                        .execute(
                            "UPDATE hosted.data_action \
                                SET confirmed_at_ms = (extract(epoch FROM clock_timestamp()) \
                                                       * 1000)::bigint \
                              WHERE action_id = $1",
                            &[&action],
                        )
                        .await
                        .map_err(|error| write_failed(&error))?;
                    Ok(())
                } else {
                    let counted = transaction
                        .execute(
                            "UPDATE hosted.data_action SET replays = replays + 1 \
                              WHERE action_id = $1 AND replays < $2",
                            &[
                                &action,
                                &i32::try_from(MAXIMUM_DOWNLOAD_REPLAYS).unwrap_or(0),
                            ],
                        )
                        .await
                        .map_err(|error| write_failed(&error))?;
                    if counted == 1 {
                        Ok(())
                    } else {
                        Err(PortError::Throttled)
                    }
                }
            }
        };
        transaction
            .commit()
            .await
            .map_err(|error| write_failed(&error))?;
        answer
    }

    /// Whether this operation id holds a download that was delivered, or one still being prepared
    /// within the build deadline.
    async fn export_download_held(
        &self,
        account: AccountId,
        operation: df_types::OperationId,
    ) -> PortResult<bool> {
        Ok(self
            .0
            .acquire()
            .await
            .map_err(|_| PortError::Unavailable)?
            .client
            .query_opt(
                "SELECT 1 FROM hosted.data_action WHERE account_id = $1 AND operation_id = $2 \
                    AND kind = 'download' AND (confirmed_at_ms IS NOT NULL \
                         OR at_ms >= (extract(epoch FROM clock_timestamp()) * 1000)::bigint - $3)",
                &[
                    &account.as_bytes().as_slice(),
                    &operation.as_bytes().as_slice(),
                    &i64::try_from(EXPORT_BUILD_DEADLINE_MS).unwrap_or(i64::MAX),
                ],
            )
            .await
            .map_err(|error| read_failed(&error))?
            .is_some())
    }

    /// Reserves one data action for a download under its operation id, in one transaction under the
    /// account's data-action lock. A repeat of an operation that holds a reservation is served
    /// again without spending (`confirm_export_download` counts the repeats); a new one is recorded
    /// when the quota has room.
    async fn admit_export_download(
        &self,
        account: AccountId,
        operation: df_types::OperationId,
        quota: DataQuota,
    ) -> PortResult<DownloadAdmission> {
        let mut connection = self.0.acquire().await.map_err(|_| PortError::Unavailable)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(|error| write_failed(&error))?;
        lock_data_actions(&transaction, account)
            .await
            .map_err(|error| write_failed(&error))?;
        let operation_id = operation.as_bytes().as_slice();
        // Reservations never confirmed within the build deadline were abandoned: give them back.
        transaction
            .execute(
                "DELETE FROM hosted.data_action \
                  WHERE account_id = $1 AND kind = 'download' AND confirmed_at_ms IS NULL \
                    AND at_ms < (extract(epoch FROM clock_timestamp()) * 1000)::bigint - $2",
                &[
                    &account.as_bytes().as_slice(),
                    &i64::try_from(EXPORT_BUILD_DEADLINE_MS).unwrap_or(i64::MAX),
                ],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        let held = transaction
            .query_opt(
                "SELECT action_id, replays, confirmed_at_ms IS NOT NULL FROM hosted.data_action \
                  WHERE account_id = $1 AND operation_id = $2",
                &[&account.as_bytes().as_slice(), &operation_id],
            )
            .await
            .map_err(|error| write_failed(&error))?;
        let answer = if let Some(row) = held {
            let action: i64 = row.try_get(0).map_err(|error| read_failed(&error))?;
            let replays: i32 = row.try_get(1).map_err(|error| read_failed(&error))?;
            let delivered: bool = row.try_get(2).map_err(|error| read_failed(&error))?;
            if !delivered {
                DownloadAdmission::InProgress
            } else if u32::try_from(replays).unwrap_or(u32::MAX) >= MAXIMUM_DOWNLOAD_REPLAYS {
                DownloadAdmission::QuotaExhausted
            } else {
                DownloadAdmission::Replayed(ExportReservation {
                    id: action.to_string(),
                })
            }
        } else {
            let spent = spent_in_window(&transaction, account, quota)
                .await
                .map_err(|error| write_failed(&error))?;
            if spent >= quota.limit {
                DownloadAdmission::QuotaExhausted
            } else {
                let action: i64 = transaction
                    .query_one(
                        "INSERT INTO hosted.data_action (account_id, kind, at_ms, operation_id) \
                         VALUES ($1, 'download', \
                                 (extract(epoch FROM clock_timestamp()) * 1000)::bigint, $2) \
                         RETURNING action_id",
                        &[&account.as_bytes().as_slice(), &operation_id],
                    )
                    .await
                    .map_err(|error| write_failed(&error))?
                    .try_get(0)
                    .map_err(|error| read_failed(&error))?;
                DownloadAdmission::Reserved(ExportReservation {
                    id: action.to_string(),
                })
            }
        };
        transaction
            .commit()
            .await
            .map_err(|error| write_failed(&error))?;
        Ok(answer)
    }

    /// The character templates the account owns (not deleted), as the library stores them: the
    /// stored identity record (a JSON object with the character's `name`) in `details`. A record
    /// that is not that is not a template this adapter can read, and refuses the whole copy.
    async fn character_templates(
        &self,
        account: AccountId,
        request: ExportPageRequest<'_>,
    ) -> PortResult<ExportPage<ExportCharacter>> {
        let limit = request.limit;
        let (offset, fetch) = page_window(request.cursor, limit)?;
        let rows = self
            .0
            .acquire()
            .await
            .map_err(|_| PortError::Unavailable)?
            .client
            .query(
                "SELECT t.template_id, r.identity_record, r.provenance, r.rules_version, \
                        to_char(to_timestamp(t.created_at_ms / 1000.0) AT TIME ZONE 'UTC', \
                                'YYYY-MM-DD'), t.archived_at_ms IS NOT NULL \
                   FROM library.character_template t \
                   JOIN library.template_revision r \
                     ON r.template_id = t.template_id AND r.revision = t.current_revision \
                  WHERE t.account_id = $1 AND t.deleted_at_ms IS NULL \
                  ORDER BY t.created_at_ms, t.template_id LIMIT $2 OFFSET $3",
                &[&account.as_bytes().as_slice(), &fetch, &offset],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        let records = rows
            .iter()
            .take(limit)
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
            .collect::<PortResult<Vec<_>>>()?;
        Ok(next_page(
            records,
            rows.len() > limit,
            offset,
            request.max_bytes,
            ExportCharacter::estimated_bytes,
        ))
    }

    /// What the account may take from each campaign it belongs to or belonged to, as entries:
    ///
    /// - its own membership history (joined, left, role changes: the campaign's events about its
    ///   own member row), which survives its leaving;
    /// - the campaign-wide events every member could see (archiving, deletion, settings), only
    ///   from when it joined to when it left (to now while it is a member);
    /// - each session it played in, from the durable start record.
    ///
    /// Never another member's events, hidden game-master state or invitation codes: the feed's
    /// member-scoped and display events are not read unless they are the account's own member
    /// row's. The story memory is not scoped to a campaign in the hosted database, so it is not
    /// read. A history longer than the bound refuses the whole copy rather than cutting it.
    async fn campaign_excerpts(
        &self,
        account: AccountId,
        request: ExportPageRequest<'_>,
    ) -> PortResult<ExportPage<ExportCampaignExcerpt>> {
        let connection = self.0.acquire().await.map_err(|_| PortError::Unavailable)?;
        let account_id = account.as_bytes().as_slice();
        let memberships = connection
            .client
            .query(
                "SELECT m.campaign_id, c.name, m.role \
                   FROM campaigns.campaign_member m \
                   JOIN campaigns.campaign c ON c.campaign_id = m.campaign_id \
                  WHERE m.account_id = $1 AND c.status IN ('active', 'archived') \
                  ORDER BY c.created_at_ms, c.campaign_id",
                &[&account_id],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        let events = connection
            .client
            .query(
                "SELECT e.campaign_id, e.event_seq, e.at_ms, e.kind \
                   FROM campaigns.campaign_member m \
                   JOIN campaigns.campaign c ON c.campaign_id = m.campaign_id \
                   JOIN campaigns.campaign_event e ON e.campaign_id = m.campaign_id \
                  WHERE m.account_id = $1 AND c.status IN ('active', 'archived') \
                    AND e.at_ms >= m.joined_at_ms \
                    AND (m.ended_at_ms IS NULL OR e.at_ms <= m.ended_at_ms) \
                    AND (e.scope = 'campaign' \
                         OR (e.scope = 'member' AND e.member_id = m.member_id)) \
                  ORDER BY e.campaign_id, e.event_seq LIMIT $2",
                &[&account_id, &(EXCERPT_ENTRY_LIMIT + 1)],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        let sessions = connection
            .client
            .query(
                "SELECT s.campaign_id, s.session_id, s.started_at_ms, cardinality(s.players) \
                   FROM hosted.session_start s WHERE s.players @> ARRAY[$1::bytea] \
                  ORDER BY s.started_at_ms, s.session_id LIMIT $2",
                &[&account_id, &(EXCERPT_ENTRY_LIMIT + 1)],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        drop(connection);
        if events.len() > EXCERPT_ENTRY_LIMIT as usize
            || sessions.len() > EXCERPT_ENTRY_LIMIT as usize
        {
            df_observe::record_audit_line(
                "hosted.account_records_failed",
                "HOSTED account_records_failed cause=excerpt_history_too_long".to_owned(),
            );
            return Err(PortError::Unavailable);
        }
        let mut excerpts: Vec<(Vec<u8>, ExportCampaignExcerpt)> = Vec::new();
        for row in &memberships {
            let campaign: Vec<u8> = row.try_get(0).map_err(|error| read_failed(&error))?;
            excerpts.push((
                campaign.clone(),
                ExportCampaignExcerpt {
                    campaign_id: df_commerce::finance_ids::hex(&campaign),
                    campaign_name: row.try_get(1).map_err(|error| read_failed(&error))?,
                    role: row.try_get(2).map_err(|error| read_failed(&error))?,
                    entries: Vec::new(),
                },
            ));
        }
        let entries_of = |excerpts: &mut Vec<(Vec<u8>, ExportCampaignExcerpt)>,
                          campaign: &[u8]|
         -> PortResult<usize> {
            excerpts
                .iter()
                .position(|(id, _)| id == campaign)
                .ok_or(PortError::Unavailable)
        };
        for row in &events {
            let campaign: Vec<u8> = row.try_get(0).map_err(|error| read_failed(&error))?;
            let seq: i64 = row.try_get(1).map_err(|error| read_failed(&error))?;
            let at: i64 = row.try_get(2).map_err(|error| read_failed(&error))?;
            let kind: String = row.try_get(3).map_err(|error| read_failed(&error))?;
            let index = entries_of(&mut excerpts, &campaign)?;
            excerpts[index].1.entries.push(ExportExcerptEntry {
                entry_id: format!("event-{seq}"),
                at_ms: u64::try_from(at).map_err(|_| PortError::Unavailable)?,
                text: event_text(&kind),
            });
        }
        for row in &sessions {
            let campaign: Vec<u8> = row.try_get(0).map_err(|error| read_failed(&error))?;
            let session: Vec<u8> = row.try_get(1).map_err(|error| read_failed(&error))?;
            let at: i64 = row.try_get(2).map_err(|error| read_failed(&error))?;
            let players: i32 = row.try_get(3).map_err(|error| read_failed(&error))?;
            // A session of a campaign the account can no longer read (deleted) has no excerpt.
            let Ok(index) = entries_of(&mut excerpts, &campaign) else {
                continue;
            };
            excerpts[index].1.entries.push(ExportExcerptEntry {
                entry_id: format!("session-{}", df_commerce::finance_ids::hex(&session)),
                at_ms: u64::try_from(at).map_err(|_| PortError::Unavailable)?,
                text: format!("You played a session with {players} player(s)."),
            });
        }
        // One row per entry (a campaign with none is one row), paged by row as the port says.
        let mut rows: Vec<(ExportCampaignExcerpt, Option<ExportExcerptEntry>)> = Vec::new();
        for (_, mut excerpt) in excerpts {
            excerpt.entries.sort_by(|left, right| {
                (left.at_ms, &left.entry_id).cmp(&(right.at_ms, &right.entry_id))
            });
            let entries = std::mem::take(&mut excerpt.entries);
            if entries.is_empty() {
                rows.push((excerpt.clone(), None));
            }
            rows.extend(
                entries
                    .into_iter()
                    .map(|entry| (excerpt.clone(), Some(entry))),
            );
        }
        let limit = request.limit;
        let (start, _) = page_window(request.cursor, limit)?;
        let start = usize::try_from(start).map_err(|_| PortError::Unavailable)?;
        let mut end = start.saturating_add(limit).min(rows.len());
        // Stop at the row that takes the page's estimated bytes to the bound (at least one row).
        let mut bytes = 0_usize;
        for (index, (header, entry)) in rows
            .iter()
            .enumerate()
            .skip(start)
            .take(end - start.min(end))
        {
            let one = ExportCampaignExcerpt {
                entries: entry.iter().cloned().collect(),
                ..header.clone()
            };
            bytes = bytes.saturating_add(one.estimated_bytes());
            if bytes >= request.max_bytes {
                end = index + 1;
                break;
            }
        }
        let more = end < rows.len();
        let mut joined: Vec<ExportCampaignExcerpt> = Vec::new();
        for (header, entry) in rows.into_iter().skip(start).take(end.saturating_sub(start)) {
            match joined.last_mut() {
                Some(last) if last.campaign_id == header.campaign_id => last.entries.extend(entry),
                _ => joined.push(ExportCampaignExcerpt {
                    entries: entry.into_iter().collect(),
                    ..header
                }),
            }
        }
        Ok(ExportPage {
            records: joined,
            next_cursor: more.then(|| end.to_string()),
        })
    }

    /// The files the account uploaded: `media.upload` rows whose asset is ready or archived. Media
    /// the service generated is not an upload and is listed with the assets.
    async fn owned_uploads(
        &self,
        account: AccountId,
        request: ExportPageRequest<'_>,
    ) -> PortResult<ExportPage<ExportUpload>> {
        let limit = request.limit;
        let (offset, fetch) = page_window(request.cursor, limit)?;
        let rows = self
            .0
            .acquire()
            .await
            .map_err(|_| PortError::Unavailable)?
            .client
            .query(
                "SELECT u.upload_id, u.purpose, a.created_at_ms, \
                        coalesce(a.byte_length, u.declared_bytes) \
                   FROM media.upload u JOIN media.asset a ON a.asset_id = u.asset_id \
                  WHERE u.account_id = $1 AND a.provenance = 'uploaded' \n\
                    AND a.state IN ('ready', 'archived') \
                  ORDER BY a.created_at_ms, u.upload_id LIMIT $2 OFFSET $3",
                &[&account.as_bytes().as_slice(), &fetch, &offset],
            )
            .await
            .map_err(|error| read_failed(&error))?;
        let records = rows
            .iter()
            .take(limit)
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
            .collect::<PortResult<Vec<_>>>()?;
        Ok(next_page(
            records,
            rows.len() > limit,
            offset,
            request.max_bytes,
            ExportUpload::estimated_bytes,
        ))
    }
}

impl Extras {
    /// Prepares the job now when it is due (a failed preparation waits out its backoff), and
    /// answers the job: ready when prepared, otherwise still requested.
    async fn prepared_or_waiting(&self, account: AccountId, job: ExportJob) -> ExportJob {
        let prepared = job.status == ExportStatus::Ready
            || (self.due(account).await && self.prepare(account).await);
        ExportJob {
            status: if prepared {
                ExportStatus::Ready
            } else {
                ExportStatus::Requested
            },
            requested_at_ms: job.requested_at_ms,
        }
    }

    /// Whether the account's waiting job may be tried now (its backoff has passed).
    async fn due(&self, account: AccountId) -> bool {
        let Ok(connection) = self.0.acquire().await else {
            return false;
        };
        connection
            .client
            .query_opt(
                "SELECT 1 FROM hosted.data_export_request WHERE account_id = $1 \
                    AND next_prepare_at_ms \
                        <= (extract(epoch FROM clock_timestamp()) * 1000)::bigint",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .is_ok_and(|row| row.is_some())
    }

    /// Reads every section of the copy as the download will (the account's own records, every
    /// page of usage statements and of generated media, within the export's page limit) and marks
    /// the job prepared only if all of it could be read and the job was really updated. A failure
    /// is recorded with a growing wait before the next try. True when the job is prepared.
    async fn prepare(&self, account: AccountId) -> bool {
        let readable = self.sections_readable(account).await;
        let sql = if readable {
            "UPDATE hosted.data_export_request \
                SET prepared_at_ms = greatest(requested_at_ms, \
                        (extract(epoch FROM clock_timestamp()) * 1000)::bigint), \
                    prepare_failures = 0 \
              WHERE account_id = $1 AND prepared_at_ms IS NULL"
        } else {
            // 30 s, doubling per failure, at most an hour.
            "UPDATE hosted.data_export_request \
                SET prepare_failures = prepare_failures + 1, \
                    next_prepare_at_ms = (extract(epoch FROM clock_timestamp()) * 1000)::bigint \
                        + least(30000::bigint * (1::bigint << least(prepare_failures, 7)), \
                            3600000) \
              WHERE account_id = $1 AND prepared_at_ms IS NULL"
        };
        let Ok(connection) = self.0.acquire().await else {
            return false;
        };
        let touched = connection
            .client
            .execute(sql, &[&account.as_bytes().as_slice()])
            .await;
        let Ok(touched) = touched else {
            return false;
        };
        if touched == 1 {
            return readable;
        }
        // Nothing was updated: the job is gone, or someone else prepared it. It counts as prepared
        // only if it is.
        connection
            .client
            .query_opt(
                "SELECT 1 FROM hosted.data_export_request \
                  WHERE account_id = $1 AND prepared_at_ms IS NOT NULL",
                &[&account.as_bytes().as_slice()],
            )
            .await
            .is_ok_and(|row| row.is_some())
    }

    /// Reads every page of the account's own sections, as the download does.
    async fn sections_pages_readable(&self, account: AccountId) -> bool {
        use df_portal::app_api::ports::AccountExtrasPort;
        const PAGE: usize = 500;
        fn page_request(cursor: Option<&str>) -> ExportPageRequest<'_> {
            ExportPageRequest {
                cursor,
                limit: PAGE,
                max_bytes: usize::MAX,
            }
        }
        macro_rules! walk {
            ($call:expr) => {{
                let mut cursor: Option<String> = None;
                let mut complete = false;
                for _ in 0..(df_customer::MAXIMUM_SECTION_RECORDS / PAGE + 1) {
                    let Ok(page) = $call(cursor.take()).await else {
                        return false;
                    };
                    cursor = page.next_cursor;
                    if cursor.is_none() {
                        complete = true;
                        break;
                    }
                }
                complete
            }};
        }
        walk!(|cursor: Option<String>| async move {
            self.character_templates(account, page_request(cursor.as_deref()))
                .await
        }) && walk!(|cursor: Option<String>| async move {
            self.campaign_excerpts(account, page_request(cursor.as_deref()))
                .await
        }) && walk!(|cursor: Option<String>| async move {
            self.owned_uploads(account, page_request(cursor.as_deref()))
                .await
        })
    }

    async fn sections_readable(&self, account: AccountId) -> bool {
        use df_portal::app_api::ports::{AssetsPort, EXPORT_PAGE_LIMIT, FinancePort};
        let Some(readers) = self.1.get() else {
            return false;
        };
        if !self.sections_pages_readable(account).await {
            return false;
        }
        let mut cursor: Option<String> = None;
        let mut complete = false;
        for _ in 0..EXPORT_PAGE_LIMIT {
            let Ok(page) = readers
                .finance
                .statements_filtered(
                    account,
                    df_account_app::wire::StatementFilter::All,
                    &[],
                    cursor.as_deref(),
                )
                .await
            else {
                return false;
            };
            cursor = page.next_cursor;
            if cursor.is_none() {
                complete = true;
                break;
            }
        }
        if !complete {
            return false;
        }
        let mut cursor: Option<String> = None;
        for _ in 0..EXPORT_PAGE_LIMIT {
            let Ok(page) = readers
                .assets
                .list(account, None, None, cursor.as_deref())
                .await
            else {
                return false;
            };
            cursor = page.next_cursor;
            if cursor.is_none() {
                return true;
            }
        }
        false
    }

    /// Prepares the jobs that are waiting and due, the longest-waiting first, passing over those
    /// still in their backoff; the number prepared. A job that keeps failing waits longer each
    /// time, so it cannot keep later jobs from being tried.
    pub(crate) async fn prepare_waiting(&self) -> PortResult<usize> {
        let waiting = self
            .0
            .acquire()
            .await
            .map_err(|_| PortError::Unavailable)?
            .client
            .query(
                "SELECT account_id FROM hosted.data_export_request \
                  WHERE prepared_at_ms IS NULL \
                    AND next_prepare_at_ms \
                        <= (extract(epoch FROM clock_timestamp()) * 1000)::bigint \
                  ORDER BY next_prepare_at_ms, requested_at_ms LIMIT 50",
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

/// The row offset a cursor names, and how many rows to fetch (one more than the page, to know
/// whether there is a next page).
fn page_window(cursor: Option<&str>, limit: usize) -> PortResult<(i64, i64)> {
    let offset = match cursor {
        None => 0,
        Some(text) => text.parse::<i64>().map_err(|_| PortError::Unavailable)?,
    };
    let fetch = i64::try_from(limit.saturating_add(1)).map_err(|_| PortError::Unavailable)?;
    Ok((offset.max(0), fetch))
}

/// The page of `records` (already at most the limit) that stops at the first record taking the
/// page's estimated bytes to `max_bytes` or past it (always at least one record), with the cursor
/// of the record after it.
fn next_page<T>(
    mut records: Vec<T>,
    more: bool,
    offset: i64,
    max_bytes: usize,
    size: fn(&T) -> usize,
) -> ExportPage<T> {
    let mut bytes = 0_usize;
    let keep = records
        .iter()
        .position(|record| {
            bytes = bytes.saturating_add(size(record));
            bytes >= max_bytes
        })
        .map_or(records.len(), |index| index + 1);
    let cut = keep < records.len();
    records.truncate(keep);
    let next = offset.saturating_add(i64::try_from(keep).unwrap_or(i64::MAX));
    ExportPage {
        records,
        next_cursor: (more || cut).then(|| next.to_string()),
    }
}

/// The most events, and the most sessions, one copy reads of a person's campaign history.
const EXCERPT_ENTRY_LIMIT: i64 = 5_000;

/// What a campaign event says to a member who may read it, from its closed kind.
fn event_text(kind: &str) -> String {
    match kind {
        "joined" => "You joined the campaign.".to_owned(),
        "rejoined" => "You rejoined the campaign.".to_owned(),
        "left" => "You left the campaign.".to_owned(),
        "removed" => "You were removed from the campaign.".to_owned(),
        "rejoin_allowed" => "You were allowed to rejoin the campaign.".to_owned(),
        "role_changed" => "Your role in the campaign changed.".to_owned(),
        "delegations_changed" => "Your co-host permissions changed.".to_owned(),
        "seat_changed" => "Your seat in the campaign changed.".to_owned(),
        "host_transferred" => "Hosting the campaign was handed over.".to_owned(),
        "ownership_transferred" => "Ownership of the campaign was handed over.".to_owned(),
        "invitations_revoked" => "The campaign's invitations were revoked.".to_owned(),
        "archived" => "The campaign was archived.".to_owned(),
        "unarchived" => "The campaign was brought back from the archive.".to_owned(),
        "delete_requested" => "Deleting the campaign was requested.".to_owned(),
        "delete_scheduled" => "Deleting the campaign was scheduled.".to_owned(),
        "delete_cancelled" => "Deleting the campaign was cancelled.".to_owned(),
        "settings_changed" => "The campaign's settings were changed.".to_owned(),
        other => format!("The campaign's record changed ({other})."),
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
                AND at_ms > (extract(epoch FROM clock_timestamp()) * 1000)::bigint - $2 \
                AND NOT (kind = 'download' AND confirmed_at_ms IS NULL \
                AND at_ms < (extract(epoch FROM clock_timestamp()) * 1000)::bigint - $3)",
            &[
                &account.as_bytes().as_slice(),
                &window,
                &i64::try_from(EXPORT_BUILD_DEADLINE_MS).unwrap_or(i64::MAX),
            ],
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
#[derive(Clone)]
pub(crate) struct Assets(Pool);

impl Assets {
    pub(crate) fn new(connection: impl Into<Pool>) -> Self {
        Self(connection.into())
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
        let connection = self.0.acquire().await.map_err(|_| PortError::Unavailable)?;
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

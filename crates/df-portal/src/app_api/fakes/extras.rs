//! Fake email preferences and data-export state (TODO(B): replaced by B's account service).
//!
//! The export part models what a real store must: one atomic admission (quota and job together),
//! an allowance that counts requests and downloads, a job that becomes ready when next read, and a
//! campaign record with an audience on every entry, so a test can prove what a player's copy holds
//! and what it must not.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use df_account_app::wire::{EmailPreferences, ExportStatus};
use df_customer::{
    Clock, DataQuota, ExportCampaignExcerpt, ExportCharacter, ExportExcerptEntry, ExportPage,
    ExportPageRequest, ExportUpload,
};
use df_types::{AccountId, OperationId};

use super::lock;
use crate::app_api::ports::{
    AccountExtrasPort, DownloadAdmission, EXPORT_BUILD_DEADLINE_MS, ExportAdmission, ExportJob,
    ExportReservation, MAXIMUM_DOWNLOAD_REPLAYS, PortError, PortResult,
};

/// Who may read one entry of a campaign's record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryAudience {
    /// Everyone at the table.
    Everyone,
    /// One player's own private note: only that player.
    Private(AccountId),
    /// The game master's own records (secrets, plans): only the host.
    GameMasterOnly,
    /// Hidden game state nobody at the table reads.
    Hidden,
}

/// One entry of a seeded campaign record.
#[derive(Clone, Debug)]
pub struct SeededEntry {
    pub entry_id: String,
    pub at_ms: u64,
    pub text: String,
    pub audience: EntryAudience,
}

/// A seeded campaign: who belongs to it (and as what) and its record.
#[derive(Clone, Debug)]
pub struct SeededCampaign {
    pub campaign_id: String,
    pub name: String,
    pub members: Vec<(AccountId, String)>,
    pub entries: Vec<SeededEntry>,
}

/// One data action spent: when, and the reservation that took it (a request has none to release).
#[derive(Clone, Debug)]
struct Spend {
    at_ms: u64,
    reservation: Option<u64>,
    /// The operation id of a download's reservation, and how many times its copy was delivered
    /// again.
    operation: Option<OperationId>,
    replays: u32,
    /// A download's copy was prepared: its slot is spent for good.
    confirmed: bool,
}

#[derive(Default)]
struct ExtrasState {
    preferences: HashMap<AccountId, EmailPreferences>,
    exports: HashMap<AccountId, (ExportStatus, Option<u64>)>,
    /// When each data action (a request or a download) of an account was spent.
    spends: HashMap<AccountId, Vec<Spend>>,
    /// The next reservation id.
    next_reservation: u64,
    characters: HashMap<AccountId, Vec<ExportCharacter>>,
    uploads: HashMap<AccountId, Vec<ExportUpload>>,
    campaigns: Vec<SeededCampaign>,
}

pub struct FakeExtras {
    clock: Arc<dyn Clock>,
    state: Mutex<ExtrasState>,
    reads: std::sync::atomic::AtomicUsize,
    excerpt_reads: std::sync::atomic::AtomicUsize,
    upload_reads: std::sync::atomic::AtomicUsize,
    fail_writes: AtomicBool,
    fail_releases: AtomicBool,
    block_character_reads: AtomicBool,
    /// Signalled when a character read starts waiting (`block_character_reads`).
    character_read_blocked: tokio::sync::Notify,
    /// Wakes the waiting character reads when `block_character_reads(false)` lets them go.
    character_reads_unblocked: tokio::sync::Notify,
    /// Signalled when a release has given a reservation back.
    release_finished: tokio::sync::Notify,
}

impl FakeExtras {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            state: Mutex::new(ExtrasState::default()),
            fail_writes: AtomicBool::new(false),
            fail_releases: AtomicBool::new(false),
            block_character_reads: AtomicBool::new(false),
            character_read_blocked: tokio::sync::Notify::new(),
            character_reads_unblocked: tokio::sync::Notify::new(),
            release_finished: tokio::sync::Notify::new(),
            reads: std::sync::atomic::AtomicUsize::new(0),
            excerpt_reads: std::sync::atomic::AtomicUsize::new(0),
            upload_reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Gives an account character templates to be exported.
    pub fn seed_characters(&self, account: AccountId, characters: Vec<ExportCharacter>) {
        lock(&self.state).characters.insert(account, characters);
    }

    /// Gives an account uploaded files to be exported.
    pub fn seed_uploads(&self, account: AccountId, uploads: Vec<ExportUpload>) {
        lock(&self.state).uploads.insert(account, uploads);
    }

    /// Adds a campaign with its record; what an account's copy holds is decided by audience.
    pub fn seed_campaign(&self, campaign: SeededCampaign) {
        lock(&self.state).campaigns.push(campaign);
    }

    /// Makes the next export writes fail before they change anything, as a failed database write
    /// would (nothing recorded, nothing spent).
    pub fn fail_export_writes(&self, fail: bool) {
        self.fail_writes.store(fail, Ordering::SeqCst);
    }

    /// Makes releases fail, as a database that went away between the reservation and the
    /// give-back would.
    pub fn fail_releases(&self, fail: bool) {
        self.fail_releases.store(fail, Ordering::SeqCst);
    }

    /// Makes reading the character templates wait until this is called with `false`, so a test
    /// can cancel a request in the middle of collecting, or let it finish late.
    pub fn block_character_reads(&self, block: bool) {
        self.block_character_reads.store(block, Ordering::SeqCst);
        if !block {
            self.character_reads_unblocked.notify_waiters();
        }
    }

    /// Returns once a character read is waiting under `block_character_reads`: the request that
    /// made it was admitted and is collecting.
    pub async fn character_read_blocked(&self) {
        self.character_read_blocked.notified().await;
    }

    /// Returns once a release has given a reservation back.
    pub async fn release_finished(&self) {
        self.release_finished.notified().await;
    }

    /// How many times the character-template source has been read (the first read of an export).
    pub fn section_reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    /// How many pages of campaign excerpts and of uploads have been read: a copy that stopped at
    /// the character templates reads neither.
    pub fn later_section_reads(&self) -> usize {
        self.excerpt_reads.load(Ordering::SeqCst) + self.upload_reads.load(Ordering::SeqCst)
    }

    /// The data actions an account has spent in a quota's window.
    pub fn spent_in_window(&self, account: AccountId, quota: DataQuota) -> usize {
        let now = self.clock.now_ms();
        lock(&self.state)
            .spends
            .get(&account)
            .map_or(0, |spends| in_window(spends, now, quota))
    }
}

fn in_window(spends: &[Spend], now_ms: u64, quota: DataQuota) -> usize {
    spends
        .iter()
        .filter(|spend| now_ms.saturating_sub(spend.at_ms) < quota.window_ms)
        .filter(|spend| is_live(spend, now_ms))
        .count()
}

/// Delivered, or still being prepared within `EXPORT_BUILD_DEADLINE_MS`: not abandoned.
fn is_live(spend: &Spend, now_ms: u64) -> bool {
    spend.confirmed || now_ms.saturating_sub(spend.at_ms) < EXPORT_BUILD_DEADLINE_MS
}

impl AccountExtrasPort for FakeExtras {
    async fn preferences(&self, account: AccountId) -> PortResult<EmailPreferences> {
        Ok(lock(&self.state)
            .preferences
            .get(&account)
            .copied()
            .unwrap_or(EmailPreferences {
                product_news: false,
                session_reminders: true,
                transactional_always_on: true,
            }))
    }

    async fn save_preferences(
        &self,
        account: AccountId,
        preferences: EmailPreferences,
        _operation: OperationId,
    ) -> PortResult<()> {
        lock(&self.state).preferences.insert(
            account,
            EmailPreferences {
                transactional_always_on: true,
                ..preferences
            },
        );
        Ok(())
    }

    /// A requested copy is prepared by the time it is next asked about, so a journey that asks and
    /// then reloads reaches `Ready`, as the real store's job would.
    async fn export_status(&self, account: AccountId) -> PortResult<(ExportStatus, Option<u64>)> {
        let mut state = lock(&self.state);
        let Some(status) = state.exports.get_mut(&account) else {
            return Ok((ExportStatus::NotRequested, None));
        };
        if status.0 == ExportStatus::Requested {
            status.0 = ExportStatus::Ready;
        }
        Ok(*status)
    }

    async fn export_allowance(&self, account: AccountId, quota: DataQuota) -> PortResult<u32> {
        let now = self.clock.now_ms();
        let spent = lock(&self.state)
            .spends
            .get(&account)
            .map_or(0, |spends| in_window(spends, now, quota));
        Ok(quota
            .limit
            .saturating_sub(u32::try_from(spent).unwrap_or(u32::MAX)))
    }

    /// One decision under one lock: an existing job is returned untouched; otherwise the quota is
    /// checked and, with room, the spend and the job are recorded together; otherwise nothing.
    async fn admit_export_request(
        &self,
        account: AccountId,
        _operation: OperationId,
        quota: DataQuota,
    ) -> PortResult<ExportAdmission> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(PortError::Unavailable);
        }
        let now = self.clock.now_ms();
        let mut state = lock(&self.state);
        if let Some((status, requested_at_ms)) = state.exports.get(&account).copied()
            && status != ExportStatus::NotRequested
        {
            return Ok(ExportAdmission::Existing(ExportJob {
                status,
                requested_at_ms,
            }));
        }
        let spends = state.spends.entry(account).or_default();
        spends.retain(|spend| now.saturating_sub(spend.at_ms) < quota.window_ms);
        if spends.len() >= usize::try_from(quota.limit).unwrap_or(usize::MAX) {
            return Ok(ExportAdmission::QuotaExhausted);
        }
        spends.push(Spend {
            at_ms: now,
            reservation: None,
            operation: None,
            replays: 0,
            confirmed: true,
        });
        let job = (ExportStatus::Requested, Some(now));
        state.exports.insert(account, job);
        Ok(ExportAdmission::Created(ExportJob {
            status: job.0,
            requested_at_ms: job.1,
        }))
    }

    async fn export_download_held(
        &self,
        account: AccountId,
        operation: OperationId,
    ) -> PortResult<bool> {
        let now = self.clock.now_ms();
        Ok(lock(&self.state)
            .spends
            .get(&account)
            .is_some_and(|spends| {
                spends
                    .iter()
                    .any(|spend| spend.operation == Some(operation) && is_live(spend, now))
            }))
    }

    async fn admit_export_download(
        &self,
        account: AccountId,
        operation: OperationId,
        quota: DataQuota,
    ) -> PortResult<DownloadAdmission> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(PortError::Unavailable);
        }
        let now = self.clock.now_ms();
        let mut state = lock(&self.state);
        let spends = state.spends.entry(account).or_default();
        spends.retain(|spend| now.saturating_sub(spend.at_ms) < quota.window_ms);
        // An unconfirmed reservation past its deadline was abandoned (a cancelled request, a
        // failed cleanup): its slot is given back here, in the same step.
        spends.retain(|spend| is_live(spend, now));
        if let Some(spend) = spends
            .iter()
            .find(|spend| spend.operation == Some(operation))
        {
            if !spend.confirmed {
                return Ok(DownloadAdmission::InProgress);
            }
            // A repeat is counted when its copy is delivered (`confirm_export_download`), not here.
            if spend.replays >= MAXIMUM_DOWNLOAD_REPLAYS {
                return Ok(DownloadAdmission::QuotaExhausted);
            }
            let id = spend.reservation.unwrap_or_default();
            return Ok(DownloadAdmission::Replayed(ExportReservation {
                id: id.to_string(),
            }));
        }
        if spends.len() >= usize::try_from(quota.limit).unwrap_or(usize::MAX) {
            return Ok(DownloadAdmission::QuotaExhausted);
        }
        state.next_reservation += 1;
        let id = state.next_reservation;
        state.spends.entry(account).or_default().push(Spend {
            at_ms: now,
            reservation: Some(id),
            operation: Some(operation),
            replays: 0,
            confirmed: false,
        });
        Ok(DownloadAdmission::Reserved(ExportReservation {
            id: id.to_string(),
        }))
    }

    async fn confirm_export_download(
        &self,
        account: AccountId,
        reservation: &ExportReservation,
    ) -> PortResult<()> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(PortError::Unavailable);
        }
        let id = reservation
            .id
            .parse::<u64>()
            .map_err(|_| PortError::NotFound)?;
        let now = self.clock.now_ms();
        let mut state = lock(&self.state);
        let spends = state.spends.entry(account).or_default();
        // An abandoned reservation is given back here too: its copy must not be delivered.
        spends.retain(|spend| spend.reservation != Some(id) || is_live(spend, now));
        let Some(spend) = spends
            .iter_mut()
            .find(|spend| spend.reservation == Some(id))
        else {
            return Err(PortError::NotFound);
        };
        if !spend.confirmed {
            spend.confirmed = true;
            return Ok(());
        }
        if spend.replays >= MAXIMUM_DOWNLOAD_REPLAYS {
            return Err(PortError::Throttled);
        }
        spend.replays += 1;
        Ok(())
    }

    /// Deletes the one unconfirmed reservation named, and nothing else: another request's slot is
    /// never returned by a late failure, and a delivered copy keeps its slot.
    async fn release_export_download(
        &self,
        account: AccountId,
        reservation: &ExportReservation,
    ) -> PortResult<()> {
        if self.fail_releases.load(Ordering::SeqCst) {
            return Err(PortError::Unavailable);
        }
        let Ok(id) = reservation.id.parse::<u64>() else {
            return Ok(());
        };
        if let Some(spends) = lock(&self.state).spends.get_mut(&account) {
            spends.retain(|spend| spend.reservation != Some(id) || spend.confirmed);
        }
        self.release_finished.notify_one();
        Ok(())
    }

    async fn character_templates(
        &self,
        account: AccountId,
        request: ExportPageRequest<'_>,
    ) -> PortResult<ExportPage<ExportCharacter>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.block_character_reads.load(Ordering::SeqCst) {
            // Registered before the read says it waits, so a release right after is not missed.
            let unblocked = self.character_reads_unblocked.notified();
            self.character_read_blocked.notify_one();
            unblocked.await;
        }
        let state = lock(&self.state);
        let all = state
            .characters
            .get(&account)
            .map_or(&[][..], Vec::as_slice);
        let page = page_of(all.iter(), request, |record| record.estimated_bytes())?;
        Ok(owned(page))
    }

    /// Only what the account's own audience may read: everyone's entries, the account's own
    /// private notes, and (for the host) the game master's records. Another player's private note
    /// and hidden state are never in the answer. Paged by entry, as the port says.
    async fn campaign_excerpts(
        &self,
        account: AccountId,
        request: ExportPageRequest<'_>,
    ) -> PortResult<ExportPage<ExportCampaignExcerpt>> {
        self.excerpt_reads.fetch_add(1, Ordering::SeqCst);
        let state = lock(&self.state);
        // One row of references per readable entry, produced lazily in order (a campaign with
        // none is one row with no entry), so the read stops at the page's bound: nothing past it
        // is visited, and only the rows of the page are cloned.
        let rows = state
            .campaigns
            .iter()
            .filter_map(|campaign| {
                let (_, role) = campaign
                    .members
                    .iter()
                    .find(|(member, _)| *member == account)?;
                Some((campaign, role.as_str()))
            })
            .flat_map(|(campaign, role)| {
                let is_host = role == "Host";
                let mut readable = campaign
                    .entries
                    .iter()
                    .filter(move |entry| match entry.audience {
                        EntryAudience::Everyone => true,
                        EntryAudience::Private(owner) => owner == account,
                        EntryAudience::GameMasterOnly => is_host,
                        EntryAudience::Hidden => false,
                    })
                    .peekable();
                let is_empty = readable.peek().is_none();
                readable
                    .map(Some)
                    .chain(is_empty.then_some(None))
                    .map(move |entry| (campaign, role, entry))
            });
        let piece = |(campaign, role, entry): &(&SeededCampaign, &str, Option<&SeededEntry>)| {
            ExportCampaignExcerpt {
                campaign_id: campaign.campaign_id.clone(),
                campaign_name: campaign.name.clone(),
                role: (*role).to_owned(),
                entries: entry
                    .iter()
                    .map(|entry| ExportExcerptEntry {
                        entry_id: entry.entry_id.clone(),
                        at_ms: entry.at_ms,
                        text: entry.text.clone(),
                    })
                    .collect(),
            }
        };
        let page = page_of(rows, request, |row| piece(row).estimated_bytes())?;
        Ok(ExportPage {
            records: page.records.iter().map(piece).collect(),
            next_cursor: page.next_cursor,
        })
    }

    async fn owned_uploads(
        &self,
        account: AccountId,
        request: ExportPageRequest<'_>,
    ) -> PortResult<ExportPage<ExportUpload>> {
        self.upload_reads.fetch_add(1, Ordering::SeqCst);
        let state = lock(&self.state);
        let all = state.uploads.get(&account).map_or(&[][..], Vec::as_slice);
        let page = page_of(all.iter(), request, |record| record.estimated_bytes())?;
        Ok(owned(page))
    }
}

/// The page `request` asks for from `rows`, a section read lazily in its stable order: rows from
/// the cursor (an index) until `limit` rows, or until the estimated bytes reach `max_bytes` (the
/// row that crosses is kept, so an oversized record is seen). At least one row is returned while
/// any is left, even with no room (`max_bytes` zero), so the caller always sees the record that
/// cannot fit and the cursor always moves. Nothing past the bound is read.
fn page_of<T>(
    rows: impl Iterator<Item = T>,
    request: ExportPageRequest<'_>,
    size: impl Fn(&T) -> usize,
) -> PortResult<ExportPage<T>> {
    let start = match request.cursor {
        None => 0,
        Some(text) => text.parse::<usize>().map_err(|_| PortError::Unavailable)?,
    };
    let mut rows = rows.skip(start).peekable();
    let mut records = Vec::new();
    let mut bytes = 0_usize;
    while records.len() < request.limit && (records.is_empty() || bytes < request.max_bytes) {
        let Some(row) = rows.next() else {
            break;
        };
        bytes = bytes.saturating_add(size(&row));
        records.push(row);
    }
    let end = start + records.len();
    Ok(ExportPage {
        records,
        next_cursor: rows.peek().is_some().then(|| end.to_string()),
    })
}

/// A page of borrowed records as owned ones: only the records of the page are cloned.
fn owned<T: Clone>(page: ExportPage<&T>) -> ExportPage<T> {
    ExportPage {
        records: page.records.into_iter().cloned().collect(),
        next_cursor: page.next_cursor,
    }
}

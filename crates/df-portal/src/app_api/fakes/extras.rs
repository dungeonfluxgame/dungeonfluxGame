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
    Clock, DataQuota, ExportCampaignExcerpt, ExportCharacter, ExportExcerptEntry, ExportUpload,
};
use df_types::{AccountId, OperationId};

use super::lock;
use crate::app_api::ports::{
    AccountExtrasPort, ExportAdmission, ExportJob, ExportReservation, PortError, PortResult,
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
    fail_writes: AtomicBool,
}

impl FakeExtras {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            state: Mutex::new(ExtrasState::default()),
            fail_writes: AtomicBool::new(false),
            reads: std::sync::atomic::AtomicUsize::new(0),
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

    /// How many times the character-template source has been read (the first read of an export).
    pub fn section_reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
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
        .count()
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
        });
        let job = (ExportStatus::Requested, Some(now));
        state.exports.insert(account, job);
        Ok(ExportAdmission::Created(ExportJob {
            status: job.0,
            requested_at_ms: job.1,
        }))
    }

    async fn admit_export_download(
        &self,
        account: AccountId,
        quota: DataQuota,
    ) -> PortResult<Option<ExportReservation>> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(PortError::Unavailable);
        }
        let now = self.clock.now_ms();
        let mut state = lock(&self.state);
        state.next_reservation += 1;
        let id = state.next_reservation;
        let spends = state.spends.entry(account).or_default();
        spends.retain(|spend| now.saturating_sub(spend.at_ms) < quota.window_ms);
        if spends.len() >= usize::try_from(quota.limit).unwrap_or(usize::MAX) {
            return Ok(None);
        }
        spends.push(Spend {
            at_ms: now,
            reservation: Some(id),
        });
        Ok(Some(ExportReservation { id: id.to_string() }))
    }

    /// Deletes the one reservation named, and nothing else: another request's slot is never
    /// returned by a late failure.
    async fn release_export_download(
        &self,
        account: AccountId,
        reservation: &ExportReservation,
    ) -> PortResult<()> {
        let Ok(id) = reservation.id.parse::<u64>() else {
            return Ok(());
        };
        if let Some(spends) = lock(&self.state).spends.get_mut(&account) {
            spends.retain(|spend| spend.reservation != Some(id));
        }
        Ok(())
    }

    async fn character_templates(&self, account: AccountId) -> PortResult<Vec<ExportCharacter>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(lock(&self.state)
            .characters
            .get(&account)
            .cloned()
            .unwrap_or_default())
    }

    /// Only what the account's own audience may read: everyone's entries, the account's own
    /// private notes, and (for the host) the game master's records. Another player's private note
    /// and hidden state are never in the answer.
    async fn campaign_excerpts(
        &self,
        account: AccountId,
    ) -> PortResult<Vec<ExportCampaignExcerpt>> {
        let state = lock(&self.state);
        Ok(state
            .campaigns
            .iter()
            .filter_map(|campaign| {
                let (_, role) = campaign
                    .members
                    .iter()
                    .find(|(member, _)| *member == account)?;
                let is_host = role == "Host";
                Some(ExportCampaignExcerpt {
                    campaign_id: campaign.campaign_id.clone(),
                    campaign_name: campaign.name.clone(),
                    role: role.clone(),
                    entries: campaign
                        .entries
                        .iter()
                        .filter(|entry| match entry.audience {
                            EntryAudience::Everyone => true,
                            EntryAudience::Private(owner) => owner == account,
                            EntryAudience::GameMasterOnly => is_host,
                            EntryAudience::Hidden => false,
                        })
                        .map(|entry| ExportExcerptEntry {
                            entry_id: entry.entry_id.clone(),
                            at_ms: entry.at_ms,
                            text: entry.text.clone(),
                        })
                        .collect(),
                })
            })
            .collect())
    }

    async fn owned_uploads(&self, account: AccountId) -> PortResult<Vec<ExportUpload>> {
        Ok(lock(&self.state)
            .uploads
            .get(&account)
            .cloned()
            .unwrap_or_default())
    }
}

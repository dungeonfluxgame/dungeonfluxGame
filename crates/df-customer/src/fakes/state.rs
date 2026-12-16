//! Core in-memory state, row types, campaign seeding, and shared mutation helpers for
//! `MemoryAccountStore`.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use df_types::{AccountId, CampaignId, TenantId, WebSessionId, saturating_millis};

use crate::{
    closure::{BlockReason, BlockingCampaign, ClosureCheck, OwnedArchivedCampaign},
    ports::{ResetPolicy, StoreResult},
    provider::IdentityProviderKind,
    records::{
        AccountEvent, AccountRecord, AccountStatus, DeviceLabel, EmailAddress, EventKind,
        NewSession, NewToken, OperationKey, ReceiptOutcome, ResetOutcome, ResetSnapshot,
        RevokeScope, SessionRecord, TokenPurpose,
    },
    tokens::{PasswordHash, TokenDigest},
};

pub(crate) struct TokenRow {
    pub(crate) token: NewToken,
    pub(crate) is_consumed: bool,
    pub(crate) attempts: u32,
}

pub(crate) struct SessionRow {
    pub(crate) record: SessionRecord,
    pub(crate) digest: TokenDigest,
    pub(crate) absolute_expires_at_ms: u64,
    pub(crate) revoked_at_ms: Option<u64>,
}

pub(crate) struct ChangeRow {
    pub(crate) account: AccountId,
    pub(crate) new_email: EmailAddress,
    pub(crate) is_old_confirmed: bool,
    pub(crate) is_new_confirmed: bool,
    pub(crate) is_open: bool,
    pub(crate) expires_at_ms: u64,
}

pub(crate) struct ReceiptRow {
    pub(crate) fingerprint: [u8; 32],
    pub(crate) outcome: Option<ReceiptOutcome>,
    pub(crate) created_at_ms: u64,
}

/// A deletion claim in the fake store.
pub(crate) struct FakeClaim {
    pub(crate) claimant: Option<AccountId>,
    pub(crate) at_ms: u64,
    pub(crate) generation: u64,
    pub(crate) is_confirmed: bool,
}

/// One staff suspension row (`planning/admin-controls.md` section 4).
#[derive(Clone)]
pub(crate) struct SuspensionRow {
    pub(crate) account: AccountId,
    pub(crate) open: crate::Suspension,
    /// When it ended: the ending operation.
    pub(crate) ended_by: Option<df_types::OperationId>,
}

/// A campaign the memory store's closure model knows (what the campaign owner's participant
/// would answer from its own tables).
#[derive(Debug, Clone)]
pub struct CampaignSeed {
    pub campaign: CampaignId,
    pub name: String,
    pub owner: AccountId,
    pub host: AccountId,
    pub archived: bool,
    pub members: Vec<AccountId>,
}

pub(crate) struct SeededCampaign {
    pub(crate) seed: CampaignSeed,
    pub(crate) scheduled_delete_at_ms: Option<u64>,
}

pub(crate) struct SeededProposal {
    pub(crate) from: AccountId,
    pub(crate) is_open: bool,
}

/// What the closure scenarios need from a store's campaign model, so the memory store and the
/// PostgreSQL store (with a test participant) are driven by the same scenarios.
pub trait CampaignSeeding {
    fn seed_campaign(&self, seed: CampaignSeed) -> impl Future<Output = ()> + Send;
    fn seed_outgoing_proposal(&self, from: AccountId) -> impl Future<Output = ()> + Send;
    fn archive_campaign(&self, campaign: CampaignId) -> impl Future<Output = ()> + Send;
    /// The campaign's scheduled deletion time, if any.
    fn scheduled_deletion(&self, campaign: CampaignId) -> impl Future<Output = Option<u64>> + Send;
    fn open_proposals_from(&self, from: AccountId) -> impl Future<Output = usize> + Send;
    /// Whether the campaign still lists `account` as a member.
    fn is_member(
        &self,
        campaign: CampaignId,
        account: AccountId,
    ) -> impl Future<Output = bool> + Send;
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) claim_generations: u64,
    pub(crate) oauth_attempts: HashMap<TokenDigest, crate::OAuthAttempt>,
    pub(crate) google_links: HashMap<String, AccountId>,
    pub(crate) google_proofs: HashMap<WebSessionId, Option<u64>>,
    pub(crate) google_consents: HashMap<AccountId, (u64, String, u64)>,
    pub(crate) identities: HashMap<(IdentityProviderKind, String), AccountId>,
    pub(crate) deleting: HashMap<(IdentityProviderKind, String), FakeClaim>,
    /// Accounts whose closure completion has begun; they never reopen.
    pub(crate) completing: HashSet<AccountId>,
    pub(crate) accounts: HashMap<AccountId, AccountRecord>,
    pub(crate) tenants: HashMap<AccountId, TenantId>,
    pub(crate) by_email: HashMap<String, AccountId>,
    pub(crate) tokens: HashMap<TokenDigest, TokenRow>,
    pub(crate) sessions: HashMap<WebSessionId, SessionRow>,
    pub(crate) changes: HashMap<[u8; 16], ChangeRow>,
    pub(crate) events: HashMap<AccountId, Vec<AccountEvent>>,
    pub(crate) receipts: HashMap<(&'static str, [u8; 32], [u8; 16]), ReceiptRow>,
    pub(crate) campaigns: Vec<SeededCampaign>,
    pub(crate) proposals: Vec<SeededProposal>,
    pub(crate) suspensions: Vec<SuspensionRow>,
    /// The staff operation each closing account was closed under (section 13's pin).
    pub(crate) closing_operations: HashMap<AccountId, df_types::OperationId>,
    /// The operator reason store (`accounts.operator_reason`), kept here so purging an account
    /// redacts its reasons in the same step, as the PostgreSQL purge does.
    pub(crate) operator_reasons:
        HashMap<df_types::OperationId, (AccountId, crate::operator_contract::StoredReason)>,
    /// Suspension records by normalized address (the memory store has no service key, so it
    /// keeps the address where PostgreSQL keeps its keyed digest; never shown, only matched).
    pub(crate) suspension_records: HashMap<String, crate::SuspensionRecord>,
    /// Cleared sign-up flags: the account and the clearing operation.
    pub(crate) cleared_signup_flags: HashMap<AccountId, df_types::OperationId>,
}

impl State {
    pub(crate) fn issue_tenant(&mut self, account: AccountId, tenant: TenantId) {
        self.tenants.entry(account).or_insert(tenant);
    }

    pub(crate) fn closure_check(&self, account: AccountId) -> ClosureCheck {
        let mut check = ClosureCheck::default();
        for entry in &self.campaigns {
            let seed = &entry.seed;
            if seed.archived {
                if seed.owner == account {
                    check.owned_archived.push(OwnedArchivedCampaign {
                        campaign: seed.campaign,
                        name: seed.name.clone(),
                    });
                }
                continue;
            }
            let reason = match (seed.owner == account, seed.host == account) {
                (true, true) => BlockReason::OwnsAndHosts,
                (true, false) => BlockReason::Owns,
                (false, true) => BlockReason::Hosts,
                (false, false) => continue,
            };
            check.blocking.push(BlockingCampaign {
                campaign: seed.campaign,
                name: seed.name.clone(),
                reason,
            });
        }
        check
    }

    pub(crate) fn event(
        &mut self,
        account: AccountId,
        kind: EventKind,
        at_ms: u64,
        device: DeviceLabel,
    ) {
        self.events.entry(account).or_default().push(AccountEvent {
            kind,
            at_ms,
            device,
        });
    }

    /// The memory store keeps no revocation reason: no port method reads it back.
    pub(crate) fn revoke(&mut self, account: AccountId, scope: RevokeScope, now_ms: u64) -> u64 {
        let mut revoked = 0;
        for row in self.sessions.values_mut() {
            let in_scope = match scope {
                RevokeScope::One(id) => row.record.id == id,
                RevokeScope::AllExcept(id) => row.record.id != id,
                RevokeScope::All => true,
            };
            if row.record.account == account && in_scope && row.revoked_at_ms.is_none() {
                row.revoked_at_ms = Some(now_ms);
                row.record.is_revoked = true;
                revoked += 1;
            }
        }
        revoked
    }

    pub(crate) fn revoke_open_tokens(&mut self, account: AccountId) {
        for change in self.changes.values_mut() {
            if change.account == account && change.is_open {
                change.is_open = false;
            }
        }
        for row in self.tokens.values_mut() {
            if row.token.account == account && !row.is_consumed {
                row.is_consumed = true;
            }
        }
    }

    pub(crate) fn insert_session(&mut self, session: NewSession) {
        self.sessions.insert(
            session.id,
            SessionRow {
                record: SessionRecord {
                    id: session.id,
                    account: session.account,
                    credential_generation: session.credential_generation,
                    created_at_ms: session.created_at_ms,
                    last_seen_at_ms: session.created_at_ms,
                    is_revoked: false,
                    csrf_secret: session.csrf_secret,
                    device: session.device,
                },
                digest: session.digest,
                absolute_expires_at_ms: session.absolute_expires_at_ms,
                revoked_at_ms: None,
            },
        );
    }

    pub(crate) fn insert_token(&mut self, token: NewToken) {
        self.tokens.insert(
            token.digest,
            TokenRow {
                token,
                is_consumed: false,
                attempts: 0,
            },
        );
    }

    pub(crate) fn open_token(&self, digest: &TokenDigest, now_ms: u64) -> Option<&TokenRow> {
        self.tokens
            .get(digest)
            .filter(|row| !row.is_consumed && now_ms < row.token.expires_at_ms)
    }

    pub(crate) fn is_account_active_and_unsuspended(&self, account: AccountId) -> bool {
        self.accounts
            .get(&account)
            .is_some_and(|record| record.status == AccountStatus::Active && !record.is_suspended)
    }

    pub(crate) fn is_closure_due(&self, account: AccountId, now_ms: u64) -> bool {
        self.accounts.get(&account).is_some_and(|record| {
            record.status == AccountStatus::Closing
                && record.delete_after_ms.is_some_and(|at| at <= now_ms)
        })
    }

    /// The shared reset transaction: policy over the token's snapshot, then (on success) the
    /// replacement hash if any, the generation bump, every session revoked and the event.
    pub(crate) fn apply_reset(
        &mut self,
        digest: TokenDigest,
        now_ms: u64,
        policy: ResetPolicy,
        new_hash: Option<PasswordHash>,
        tenant: TenantId,
    ) -> ResetOutcome {
        let Some(row) = self.tokens.get(&digest) else {
            return ResetOutcome::Invalid;
        };
        let account_id = row.token.account;
        let Some(account) = self.accounts.get(&account_id) else {
            return ResetOutcome::Invalid;
        };
        let mut snapshot = ResetSnapshot {
            account: account_id,
            purpose_is_reset: row.token.purpose == TokenPurpose::PasswordReset,
            expires_at_ms: row.token.expires_at_ms,
            attempts: row.attempts,
            attempt_limit: row.token.attempt_limit,
            is_consumed: row.is_consumed,
            credential_generation: account.credential_generation,
            is_account_active: account.status == AccountStatus::Active,
        };
        let decision = policy(&mut snapshot);
        if let Some(row) = self.tokens.get_mut(&digest) {
            row.attempts = snapshot.attempts;
            row.is_consumed = snapshot.is_consumed;
        }
        if let Err(refusal) = decision {
            return ResetOutcome::Refused(refusal);
        }
        if let Some(account) = self.accounts.get_mut(&account_id) {
            account.credential_generation = snapshot.credential_generation;
            if new_hash.is_some() {
                account.password_hash = new_hash;
            }
            // Holding the emailed link proves control of the address.
            account.is_verified = true;
        }
        self.issue_tenant(account_id, tenant);
        self.revoke(account_id, RevokeScope::All, now_ms);
        self.event(
            account_id,
            EventKind::PasswordReset,
            now_ms,
            DeviceLabel::Unknown,
        );
        ResetOutcome::Reset(account_id)
    }

    pub(crate) fn consume_change_tokens(&mut self, change: [u8; 16]) {
        for row in self.tokens.values_mut() {
            if row.token.email_change == Some(change) {
                row.is_consumed = true;
            }
        }
    }
}

pub(crate) fn random_tenant() -> StoreResult<TenantId> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| crate::StoreError::Unavailable)?;
    TenantId::from_bytes(&bytes).map_err(|_| crate::StoreError::InvalidRecord)
}

pub(crate) fn receipt_key(key: &OperationKey) -> (&'static str, [u8; 32], [u8; 16]) {
    (
        key.namespace.label(),
        key.principal,
        *key.operation.as_bytes(),
    )
}

/// The in-memory `AccountStore`. Clones share one state.
#[derive(Clone, Default)]
pub struct MemoryAccountStore {
    state: Arc<Mutex<State>>,
    event_write_delay_ms: Arc<AtomicU64>,
    link_gate: Option<Arc<tokio::sync::Barrier>>,
}

impl MemoryAccountStore {
    /// Makes every `link_identity` call wait until `parties` calls have arrived, so a test can
    /// hold concurrent sign-ins at the instant before they link and release them together.
    pub fn with_link_barrier(mut self, parties: usize) -> Self {
        self.link_gate = Some(Arc::new(tokio::sync::Barrier::new(parties)));
        self
    }

    /// Delays account-event writes so timing behavior can be tested against a slow store.
    pub fn set_event_write_delay(&self, delay: Duration) {
        let millis = saturating_millis(delay);
        self.event_write_delay_ms.store(millis, Ordering::Relaxed);
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn link_gate(&self) -> Option<Arc<tokio::sync::Barrier>> {
        self.link_gate.clone()
    }

    pub(crate) fn event_write_delay_ms(&self) -> u64 {
        self.event_write_delay_ms.load(Ordering::Relaxed)
    }

    /// Raises the account's credential generation, as a password or email change does.
    pub fn bump_credential_generation(&self, account: AccountId) {
        if let Some(record) = self.state().accounts.get_mut(&account) {
            record.credential_generation += 1;
        }
    }

    /// Keeps a staff reason under its operation id; a repeat keeps the first (the operator store's
    /// reason store).
    pub(crate) fn keep_operator_reason(
        &self,
        operation: df_types::OperationId,
        target: AccountId,
        text: &str,
    ) {
        self.state()
            .operator_reasons
            .entry(operation)
            .or_insert_with(|| {
                (
                    target,
                    crate::operator_contract::StoredReason {
                        text: text.to_owned(),
                        is_redacted: false,
                    },
                )
            });
    }

    /// The staff reason kept for an operation.
    pub(crate) fn operator_reason(
        &self,
        operation: df_types::OperationId,
    ) -> Option<crate::operator_contract::StoredReason> {
        self.state()
            .operator_reasons
            .get(&operation)
            .map(|(_, reason)| reason.clone())
    }

    /// Every stored session token digest, so tests can show no raw token is kept.
    pub fn stored_session_digests(&self) -> Vec<TokenDigest> {
        self.state()
            .sessions
            .values()
            .map(|row| row.digest)
            .collect()
    }
}

impl CampaignSeeding for MemoryAccountStore {
    async fn seed_campaign(&self, seed: CampaignSeed) {
        self.state().campaigns.push(SeededCampaign {
            seed,
            scheduled_delete_at_ms: None,
        });
    }

    async fn seed_outgoing_proposal(&self, from: AccountId) {
        self.state().proposals.push(SeededProposal {
            from,
            is_open: true,
        });
    }

    async fn archive_campaign(&self, campaign: CampaignId) {
        for entry in &mut self.state().campaigns {
            if entry.seed.campaign == campaign {
                entry.seed.archived = true;
            }
        }
    }

    async fn scheduled_deletion(&self, campaign: CampaignId) -> Option<u64> {
        self.state()
            .campaigns
            .iter()
            .find(|entry| entry.seed.campaign == campaign)
            .and_then(|entry| entry.scheduled_delete_at_ms)
    }

    async fn open_proposals_from(&self, from: AccountId) -> usize {
        self.state()
            .proposals
            .iter()
            .filter(|proposal| proposal.from == from && proposal.is_open)
            .count()
    }

    async fn is_member(&self, campaign: CampaignId, account: AccountId) -> bool {
        self.state()
            .campaigns
            .iter()
            .find(|entry| entry.seed.campaign == campaign)
            .is_some_and(|entry| entry.seed.members.contains(&account))
    }
}

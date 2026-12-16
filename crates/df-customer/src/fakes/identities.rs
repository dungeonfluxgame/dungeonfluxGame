//! Account creation, lookup, tenant resolution, and external identity linking state methods.

use df_types::{AccountId, TenantId};

use super::state::{FakeClaim, State};
use crate::{
    ports::StoreResult,
    provider::IdentityProviderKind,
    records::{
        AccountRecord, AccountStatus, CreateOutcome, DeviceLabel, EventKind, IdentityDeletion,
        LinkOutcome, NewAccount, NewIdentityAccount,
    },
};

impl State {
    pub(crate) fn create_account(&mut self, account: NewAccount) -> CreateOutcome {
        if self.by_email.contains_key(account.email.normalized()) {
            return CreateOutcome::EmailTaken;
        }
        self.by_email
            .insert(account.email.normalized().to_owned(), account.id);
        self.accounts.insert(
            account.id,
            AccountRecord {
                id: account.id,
                email: Some(account.email),
                is_verified: false,
                display_name: None,
                status: AccountStatus::Active,
                credential_generation: 1,
                password_hash: Some(account.password_hash),
                created_at_ms: account.created_at_ms,
                delete_after_ms: None,
                is_suspended: false,
            },
        );
        self.insert_token(account.verification);
        self.event(
            account.id,
            EventKind::SignedUp,
            account.created_at_ms,
            DeviceLabel::Unknown,
        );
        CreateOutcome::Created
    }

    pub(crate) fn create_identity_account(
        &mut self,
        account: NewIdentityAccount,
        tenant: TenantId,
    ) -> StoreResult<CreateOutcome> {
        if self.by_email.contains_key(account.email.normalized()) {
            return Ok(CreateOutcome::EmailTaken);
        }
        let subject = (account.provider, account.subject);
        // The real store refuses a subject that is linked or being deleted.
        if self.identities.contains_key(&subject) || self.deleting.contains_key(&subject) {
            return Err(crate::StoreError::Unavailable);
        }
        self.by_email
            .insert(account.email.normalized().to_owned(), account.id);
        self.identities.insert(subject, account.id);
        if account.is_verified {
            self.issue_tenant(account.id, tenant);
        }
        if let Some(token) = account.verification {
            self.insert_token(token);
        }
        self.accounts.insert(
            account.id,
            AccountRecord {
                id: account.id,
                email: Some(account.email),
                is_verified: account.is_verified,
                display_name: None,
                status: AccountStatus::Active,
                credential_generation: 1,
                password_hash: None,
                created_at_ms: account.created_at_ms,
                delete_after_ms: None,
                is_suspended: false,
            },
        );
        self.event(
            account.id,
            EventKind::SignedUp,
            account.created_at_ms,
            DeviceLabel::Unknown,
        );
        Ok(CreateOutcome::Created)
    }

    pub(crate) fn account_for_identity(
        &self,
        provider: IdentityProviderKind,
        subject: &str,
    ) -> Option<AccountRecord> {
        self.identities
            .get(&(provider, subject.to_owned()))
            .and_then(|id| self.accounts.get(id))
            .cloned()
    }

    pub(crate) fn identity_for_account(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
    ) -> Option<String> {
        self.identities
            .iter()
            .find(|((kind, _), linked)| *kind == provider && **linked == account)
            .map(|((_, subject), _)| subject.clone())
    }

    pub(crate) fn identities_of(&self, account: AccountId) -> Vec<(IdentityProviderKind, String)> {
        let mut found: Vec<(IdentityProviderKind, String)> = self
            .identities
            .iter()
            .filter(|(_, linked)| **linked == account)
            .map(|((provider, subject), _)| (*provider, subject.clone()))
            .collect();
        found.sort_by(|a, b| a.1.cmp(&b.1));
        found
    }

    pub(crate) fn claim_identity_deletion(
        &mut self,
        account: Option<AccountId>,
        provider: IdentityProviderKind,
        subject: &str,
        now_ms: u64,
    ) -> IdentityDeletion {
        let key = (provider, subject.to_owned());
        if let Some(account) = account
            && !self.is_closure_due(account, now_ms)
        {
            return IdentityDeletion::NotDue;
        }
        let recorded = self.identities.get(&key).copied();
        let is_ours = match account {
            Some(account) => recorded == Some(account),
            None => recorded.is_none(),
        };
        if !is_ours {
            return IdentityDeletion::HeldByAnother;
        }
        if let Some(held) = self.deleting.get(&key)
            && (held.is_confirmed
                || held.claimant != account
                || held.at_ms.saturating_add(crate::IDENTITY_CLAIM_LEASE_MS) > now_ms)
        {
            return IdentityDeletion::Busy;
        }
        // Generations never repeat, as the real store's sequence guarantees.
        self.claim_generations += 1;
        let generation = self.claim_generations;
        self.deleting.insert(
            key,
            FakeClaim {
                claimant: account,
                at_ms: now_ms,
                generation,
                is_confirmed: false,
            },
        );
        IdentityDeletion::Ours { generation }
    }

    pub(crate) fn lapsed_orphan_claims(
        &self,
        now_ms: u64,
        limit: u32,
    ) -> Vec<(IdentityProviderKind, String)> {
        let mut lapsed: Vec<_> = self
            .deleting
            .iter()
            .filter(|(_, held)| {
                held.claimant.is_none()
                    && !held.is_confirmed
                    && held.at_ms.saturating_add(crate::IDENTITY_CLAIM_LEASE_MS) <= now_ms
            })
            .map(|((provider, subject), held)| (held.at_ms, *provider, subject.clone()))
            .collect();
        lapsed.sort_by_key(|entry| (entry.0, entry.2.clone()));
        lapsed.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        lapsed
            .into_iter()
            .map(|(_, provider, subject)| (provider, subject))
            .collect()
    }

    pub(crate) fn confirm_identity_deletion(
        &mut self,
        provider: IdentityProviderKind,
        subject: &str,
        generation: u64,
    ) -> bool {
        let key = (provider, subject.to_owned());
        self.deleting.get_mut(&key).is_some_and(|held| {
            let ours = held.claimant.is_none() && held.generation == generation;
            held.is_confirmed |= ours;
            ours
        })
    }

    pub(crate) fn unlink_identity(
        &mut self,
        account: AccountId,
        provider: IdentityProviderKind,
        subject: &str,
        claim: Option<u64>,
    ) -> bool {
        let key = (provider, subject.to_owned());
        if let Some(generation) = claim {
            let Some(held) = self.deleting.get_mut(&key) else {
                return false;
            };
            if held.claimant != Some(account) || held.generation != generation || held.is_confirmed
            {
                return false;
            }
            // A tombstone: the provider user is gone and the subject stays unlinkable.
            held.claimant = None;
            held.is_confirmed = true;
        }
        if self.identities.get(&key) == Some(&account) {
            self.identities.remove(&key);
        }
        true
    }

    pub(crate) fn link_identity(
        &mut self,
        account: AccountId,
        provider: IdentityProviderKind,
        subject: &str,
        verified_email: &str,
    ) -> LinkOutcome {
        let still_verified = self.accounts.get(&account).is_some_and(|record| {
            record.is_verified
                && record.status == AccountStatus::Active
                && record
                    .email
                    .as_ref()
                    .is_some_and(|email| email.normalized() == verified_email)
        });
        if !still_verified {
            return LinkOutcome::Stale;
        }
        let key = (provider, subject.to_owned());
        if self.deleting.contains_key(&key) {
            return LinkOutcome::Conflict;
        }
        match self.identities.get(&key) {
            Some(linked) if *linked == account => return LinkOutcome::Linked,
            Some(_) => return LinkOutcome::Conflict,
            None => {}
        }
        if self
            .identities
            .iter()
            .any(|((kind, _), linked)| *kind == provider && *linked == account)
        {
            return LinkOutcome::Conflict;
        }
        self.identities.insert(key, account);
        LinkOutcome::Linked
    }

    pub(crate) fn account_by_email(&self, normalized_email: &str) -> Option<AccountRecord> {
        self.by_email
            .get(normalized_email)
            .and_then(|id| self.accounts.get(id))
            .cloned()
    }

    pub(crate) fn tenant_for(&self, account: AccountId) -> Option<TenantId> {
        self.accounts
            .get(&account)
            .filter(|record| record.is_verified && record.status == AccountStatus::Active)
            .and_then(|_| self.tenants.get(&account).copied())
    }
}

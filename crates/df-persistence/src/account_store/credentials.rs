//! Account creation, lookups, email verification, password updates, email changes, and profile.

use df_customer::{
    AccountEvent, AccountRecord, AccountStatus, ConfirmChangeOutcome, CreateOutcome, DeviceLabel,
    DisplayName, EmailAddress, EmailChangeDecision, EmailChangeOutcome, EmailChangeRequest,
    EventKind, NewAccount, NewToken, PasswordChange, PasswordChangeOutcome, PasswordHash,
    RevokeReason, RevokeScope, StoreError, StoreResult, TokenDigest, TokenPurpose,
    VerificationTarget, VerifyOutcome,
};
use df_types::{AccountId, TenantId};

use super::{
    PostgresAccountStore, issue_tenant,
    pool::{UNIQUE_VIOLATION, begin_transaction, with_client},
    rows::{
        ACCOUNT_COLUMNS, account_from_row, account_id, commit, insert_event, insert_session,
        insert_token, revoke, to_i64, unavailable,
    },
};

pub(super) async fn create_account(
    store: &PostgresAccountStore,
    account: NewAccount,
) -> StoreResult<CreateOutcome> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        let inserted = transaction
            .execute(
                "INSERT INTO account (account_id, email_normalized, email_display, status, \
                 credential_generation, created_at_ms, adult_attested_at, terms_version, \
                 terms_accepted_at) VALUES ($1, $2, $3, 'active', 1, $4, $5, $6, $7) \
                 ON CONFLICT (email_normalized) DO NOTHING",
                &[
                    &&account.id.as_bytes()[..],
                    &account.email.normalized(),
                    &account.email.display(),
                    &to_i64(account.created_at_ms)?,
                    &to_i64(account.adult_attested_at)?,
                    &account.terms_version,
                    &to_i64(account.terms_accepted_at)?,
                ],
            )
            .await
            .map_err(unavailable)?;
        if inserted == 0 {
            return Ok(CreateOutcome::EmailTaken);
        }
        transaction
            .execute(
                "INSERT INTO password_credential (account_id, phc_hash, updated_at_ms) \
                 VALUES ($1, $2, $3)",
                &[
                    &&account.id.as_bytes()[..],
                    &account.password_hash.phc(),
                    &to_i64(account.created_at_ms)?,
                ],
            )
            .await
            .map_err(unavailable)?;
        insert_token(&transaction, &account.verification).await?;
        insert_event(
            &transaction,
            account.id,
            AccountEvent {
                kind: EventKind::SignedUp,
                at_ms: account.created_at_ms,
                device: DeviceLabel::Unknown,
            },
        )
        .await?;
        commit(transaction).await?;
        Ok(CreateOutcome::Created)
    })
}

pub(super) async fn account_by_email(
    store: &PostgresAccountStore,
    normalized_email: &str,
) -> StoreResult<Option<AccountRecord>> {
    with_client!(store, client => {
        let row = client
            .query_opt(
                &format!(
                    "SELECT {ACCOUNT_COLUMNS} FROM account a \
                     LEFT JOIN password_credential p USING (account_id) \
                     WHERE a.email_normalized = $1"
                ),
                &[&normalized_email],
            )
            .await
            .map_err(unavailable)?;
        row.map(|row| account_from_row(&row, 0)).transpose()
    })
}

pub(super) async fn account(
    store: &PostgresAccountStore,
    id: AccountId,
) -> StoreResult<Option<AccountRecord>> {
    with_client!(store, client => {
        let row = client
            .query_opt(
                &format!(
                    "SELECT {ACCOUNT_COLUMNS} FROM account a \
                     LEFT JOIN password_credential p USING (account_id) \
                     WHERE a.account_id = $1"
                ),
                &[&&id.as_bytes()[..]],
            )
            .await
            .map_err(unavailable)?;
        row.map(|row| account_from_row(&row, 0)).transpose()
    })
}

pub(super) async fn tenant_for(
    store: &PostgresAccountStore,
    account: AccountId,
) -> StoreResult<Option<TenantId>> {
    with_client!(store, client => {
        let row = client
            .query_opt(
                "SELECT t.tenant_id FROM tenant t \
                 JOIN account a ON a.account_id = t.owner_account_id \
                 WHERE a.account_id = $1 AND a.email_verified_at_ms IS NOT NULL \
                 AND a.status = 'active' AND t.standing = 'active'",
                &[&&account.as_bytes()[..]],
            )
            .await
            .map_err(unavailable)?;
        row.map(|row| {
            let bytes: Vec<u8> = row.try_get(0).map_err(unavailable)?;
            TenantId::from_bytes(&bytes).map_err(|_| StoreError::InvalidRecord)
        })
        .transpose()
    })
}

pub(super) async fn issue_token(store: &PostgresAccountStore, token: NewToken) -> StoreResult<()> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        transaction
            .execute(
                "UPDATE account_token SET consumed_at_ms = $3 WHERE account_id = $1 \
                 AND purpose = $2 AND consumed_at_ms IS NULL",
                &[
                    &&token.account.as_bytes()[..],
                    &token.purpose.label(),
                    &to_i64(token.created_at_ms)?,
                ],
            )
            .await
            .map_err(unavailable)?;
        insert_token(&transaction, &token).await?;
        commit(transaction).await
    })
}

pub(super) async fn verification_target(
    store: &PostgresAccountStore,
    digest: TokenDigest,
    now_ms: u64,
) -> StoreResult<Option<VerificationTarget>> {
    with_client!(store, client => {
        let Some(row) = client
            .query_opt(
                "SELECT t.account_id, t.purpose, t.expires_at_ms, t.consumed_at_ms, \
                 a.email_verified_at_ms, a.status, EXISTS (SELECT 1 FROM account_suspension s \
                 WHERE s.account_id = a.account_id AND s.ended_at_ms IS NULL) \
                 FROM account_token t JOIN account a USING (account_id) \
                 WHERE t.token_digest = $1",
                &[&&digest.as_bytes()[..]],
            )
            .await
            .map_err(unavailable)?
        else {
            return Ok(None);
        };
        let account = account_id(&row.try_get::<_, Vec<u8>>(0).map_err(unavailable)?)?;
        let purpose: String = row.try_get(1).map_err(unavailable)?;
        let expires: i64 = row.try_get(2).map_err(unavailable)?;
        let consumed: Option<i64> = row.try_get(3).map_err(unavailable)?;
        let verified: Option<i64> = row.try_get(4).map_err(unavailable)?;
        let status_text: String = row.try_get(5).map_err(unavailable)?;
        let status = AccountStatus::parse(&status_text).ok_or(StoreError::InvalidRecord)?;
        let is_suspended: bool = row.try_get(6).map_err(unavailable)?;
        if TokenPurpose::parse(&purpose) != Some(TokenPurpose::VerifyEmail)
            || status != AccountStatus::Active
            || is_suspended
        {
            return Ok(None);
        }
        let is_open = consumed.is_none() && to_i64(now_ms)? < expires;
        Ok((verified.is_some() || is_open).then_some(VerificationTarget {
            account,
            already_verified: verified.is_some(),
            status,
            is_suspended,
        }))
    })
}

pub(super) async fn verify_email(
    store: &PostgresAccountStore,
    digest: TokenDigest,
    now_ms: u64,
    replacement: Option<PasswordHash>,
) -> StoreResult<VerifyOutcome> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        let Some(row) = transaction
            .query_opt(
                "SELECT t.account_id, t.purpose, t.expires_at_ms, t.consumed_at_ms, \
                 a.email_verified_at_ms, a.status, EXISTS (SELECT 1 FROM account_suspension s \
                 WHERE s.account_id = a.account_id AND s.ended_at_ms IS NULL) \
                 FROM account_token t JOIN account a USING (account_id) \
                 WHERE t.token_digest = $1 FOR UPDATE OF t, a",
                &[&&digest.as_bytes()[..]],
            )
            .await
            .map_err(unavailable)?
        else {
            return Ok(VerifyOutcome::Invalid);
        };
        let account = account_id(&row.try_get::<_, Vec<u8>>(0).map_err(unavailable)?)?;
        let purpose: String = row.try_get(1).map_err(unavailable)?;
        let expires: i64 = row.try_get(2).map_err(unavailable)?;
        let consumed: Option<i64> = row.try_get(3).map_err(unavailable)?;
        let verified: Option<i64> = row.try_get(4).map_err(unavailable)?;
        let status_text: String = row.try_get(5).map_err(unavailable)?;
        let status = AccountStatus::parse(&status_text).ok_or(StoreError::InvalidRecord)?;
        let is_suspended: bool = row.try_get(6).map_err(unavailable)?;
        if TokenPurpose::parse(&purpose) != Some(TokenPurpose::VerifyEmail)
            || status != AccountStatus::Active
            || is_suspended
        {
            return Ok(VerifyOutcome::Invalid);
        }
        if verified.is_some() {
            return Ok(VerifyOutcome::AlreadyVerified(account));
        }
        if consumed.is_some() || to_i64(now_ms)? >= expires {
            return Ok(VerifyOutcome::Invalid);
        }
        let now = to_i64(now_ms)?;
        transaction
            .execute(
                "UPDATE account_token SET consumed_at_ms = $2 WHERE token_digest = $1",
                &[&&digest.as_bytes()[..], &now],
            )
            .await
            .map_err(unavailable)?;
        // Proof of the mailbox ends every session made before it.
        transaction
            .execute(
                "UPDATE account SET email_verified_at_ms = $2, \
                 credential_generation = credential_generation + 1 WHERE account_id = $1",
                &[&&account.as_bytes()[..], &now],
            )
            .await
            .map_err(unavailable)?;
        issue_tenant(&transaction, account).await?;
        store.record_verified_address(&transaction, account).await?;
        if let Some(hash) = &replacement {
            transaction
                .execute(
                    "UPDATE password_credential SET phc_hash = $2, updated_at_ms = $3 \
                     WHERE account_id = $1",
                    &[&&account.as_bytes()[..], &hash.phc(), &now],
                )
                .await
                .map_err(unavailable)?;
        }
        revoke(
            &transaction,
            account,
            RevokeScope::All,
            RevokeReason::PasswordReset,
            now_ms,
        )
        .await?;
        insert_event(
            &transaction,
            account,
            AccountEvent {
                kind: EventKind::Verified,
                at_ms: now_ms,
                device: DeviceLabel::Unknown,
            },
        )
        .await?;
        commit(transaction).await?;
        Ok(VerifyOutcome::Verified(account))
    })
}

pub(super) async fn change_password(
    store: &PostgresAccountStore,
    change: PasswordChange,
) -> StoreResult<PasswordChangeOutcome> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        let account = &change.account.as_bytes()[..];
        let locked = transaction
            .query_opt(
                "SELECT credential_generation, status FROM account \
                 WHERE account_id = $1 FOR UPDATE",
                &[&account],
            )
            .await
            .map_err(unavailable)?;
        let Some(row) = locked else {
            return Ok(PasswordChangeOutcome::StaleGeneration);
        };
        let current: i64 = row.try_get(0).map_err(unavailable)?;
        let status: String = row.try_get(1).map_err(unavailable)?;
        let is_suspended: bool = transaction
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM account_suspension s \
                 WHERE s.account_id = $1 AND s.ended_at_ms IS NULL)",
                &[&account],
            )
            .await
            .map_err(unavailable)?
            .try_get(0)
            .map_err(unavailable)?;
        if status != "active"
            || is_suspended
            || current != to_i64(change.expected_generation)?
        {
            return Ok(PasswordChangeOutcome::StaleGeneration);
        }
        transaction
            .execute(
                "UPDATE account SET credential_generation = credential_generation + 1 \
                 WHERE account_id = $1",
                &[&account],
            )
            .await
            .map_err(unavailable)?;
        transaction
            .execute(
                "UPDATE password_credential SET phc_hash = $2, updated_at_ms = $3 \
                 WHERE account_id = $1",
                &[&account, &change.new_hash.phc(), &to_i64(change.at_ms)?],
            )
            .await
            .map_err(unavailable)?;
        revoke(
            &transaction,
            change.account,
            RevokeScope::All,
            RevokeReason::PasswordChanged,
            change.at_ms,
        )
        .await?;
        insert_session(&transaction, &change.replacement).await?;
        insert_event(
            &transaction,
            change.account,
            AccountEvent {
                kind: EventKind::PasswordChanged,
                at_ms: change.at_ms,
                device: change.replacement.device,
            },
        )
        .await?;
        commit(transaction).await?;
        Ok(PasswordChangeOutcome::Changed)
    })
}

pub(super) async fn rehash_password(
    store: &PostgresAccountStore,
    account: AccountId,
    expected_generation: u64,
    new_hash: PasswordHash,
) -> StoreResult<()> {
    with_client!(store, client => {
        client
            .execute(
                "UPDATE password_credential p SET phc_hash = $3 FROM account a \
                 WHERE p.account_id = $1 AND a.account_id = p.account_id \
                 AND a.credential_generation = $2",
                &[
                    &&account.as_bytes()[..],
                    &to_i64(expected_generation)?,
                    &new_hash.phc(),
                ],
            )
            .await
            .map_err(|_| StoreError::Unknown)?;
        Ok(())
    })
}

pub(super) async fn request_email_change(
    store: &PostgresAccountStore,
    request: EmailChangeRequest,
    now_ms: u64,
) -> StoreResult<EmailChangeOutcome> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        let account = &request.account.as_bytes()[..];
        transaction
            .execute(
                "SELECT 1 FROM account WHERE account_id = $1 FOR UPDATE",
                &[&account],
            )
            .await
            .map_err(unavailable)?;
        let taken = transaction
            .query_opt(
                "SELECT 1 FROM account WHERE email_normalized = $1",
                &[&request.new_email.normalized()],
            )
            .await
            .map_err(unavailable)?
            .is_some();
        if taken {
            return Ok(EmailChangeOutcome::AddressTaken);
        }
        let now = to_i64(now_ms)?;
        transaction
            .execute(
                "UPDATE account_token SET consumed_at_ms = $2 WHERE consumed_at_ms IS NULL \
                 AND email_change_id IN (SELECT email_change_id FROM email_change \
                 WHERE account_id = $1 AND is_open)",
                &[&account, &now],
            )
            .await
            .map_err(unavailable)?;
        transaction
            .execute(
                "UPDATE email_change SET is_open = false WHERE account_id = $1 AND is_open",
                &[&account],
            )
            .await
            .map_err(unavailable)?;
        transaction
            .execute(
                "INSERT INTO email_change (email_change_id, account_id, \
                 new_email_normalized, new_email_display, expires_at_ms) \
                 VALUES ($1, $2, $3, $4, $5)",
                &[
                    &&request.id[..],
                    &account,
                    &request.new_email.normalized(),
                    &request.new_email.display(),
                    &to_i64(request.expires_at_ms)?,
                ],
            )
            .await
            .map_err(unavailable)?;
        insert_token(&transaction, &request.old_address_token).await?;
        insert_token(&transaction, &request.new_address_token).await?;
        insert_event(
            &transaction,
            request.account,
            AccountEvent {
                kind: EventKind::EmailChangeRequested,
                at_ms: now_ms,
                device: DeviceLabel::Unknown,
            },
        )
        .await?;
        commit(transaction).await?;
        Ok(EmailChangeOutcome::Requested)
    })
}

pub(super) async fn confirm_email_change(
    store: &PostgresAccountStore,
    digest: TokenDigest,
    decision: EmailChangeDecision,
    now_ms: u64,
) -> StoreResult<ConfirmChangeOutcome> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        let now = to_i64(now_ms)?;
        let Some(row) = transaction
            .query_opt(
                "SELECT t.purpose, c.email_change_id, c.account_id, c.new_email_normalized, \
                 c.new_email_display, c.old_confirmed, c.new_confirmed \
                 FROM account_token t JOIN email_change c USING (email_change_id) \
                 JOIN account a ON a.account_id = c.account_id \
                 WHERE t.token_digest = $1 AND t.consumed_at_ms IS NULL \
                 AND t.expires_at_ms > $2 AND c.is_open AND c.expires_at_ms > $2 \
                 AND a.status = 'active' AND NOT EXISTS \
                 (SELECT 1 FROM account_suspension s \
                  WHERE s.account_id = a.account_id AND s.ended_at_ms IS NULL) \
                 FOR UPDATE OF a, t, c",
                &[&&digest.as_bytes()[..], &now],
            )
            .await
            .map_err(unavailable)?
        else {
            return Ok(ConfirmChangeOutcome::Invalid);
        };
        let purpose: String = row.try_get(0).map_err(unavailable)?;
        let change: Vec<u8> = row.try_get(1).map_err(unavailable)?;
        let account = account_id(&row.try_get::<_, Vec<u8>>(2).map_err(unavailable)?)?;
        let new_email = EmailAddress::from_stored(
            row.try_get(3).map_err(unavailable)?,
            row.try_get(4).map_err(unavailable)?,
        );
        let mut old_confirmed: bool = row.try_get(5).map_err(unavailable)?;
        let mut new_confirmed: bool = row.try_get(6).map_err(unavailable)?;
        match TokenPurpose::parse(&purpose) {
            Some(TokenPurpose::EmailChangeOld) => old_confirmed = true,
            Some(TokenPurpose::EmailChangeNew) => new_confirmed = true,
            _ => return Ok(ConfirmChangeOutcome::Invalid),
        }
        if decision == EmailChangeDecision::Cancel {
            transaction
                .execute(
                    "UPDATE email_change SET is_open = false WHERE email_change_id = $1",
                    &[&change],
                )
                .await
                .map_err(unavailable)?;
            transaction
                .execute(
                    "UPDATE account_token SET consumed_at_ms = $2 \
                     WHERE email_change_id = $1 AND consumed_at_ms IS NULL",
                    &[&change, &now],
                )
                .await
                .map_err(unavailable)?;
            commit(transaction).await?;
            return Ok(ConfirmChangeOutcome::Cancelled { account });
        }
        transaction
            .execute(
                "UPDATE account_token SET consumed_at_ms = $2 WHERE token_digest = $1",
                &[&&digest.as_bytes()[..], &now],
            )
            .await
            .map_err(unavailable)?;
        let is_complete = old_confirmed && new_confirmed;
        transaction
            .execute(
                "UPDATE email_change SET old_confirmed = $2, new_confirmed = $3, \
                 is_open = NOT $4 WHERE email_change_id = $1",
                &[&change, &old_confirmed, &new_confirmed, &is_complete],
            )
            .await
            .map_err(unavailable)?;
        if !is_complete {
            commit(transaction).await?;
            return Ok(ConfirmChangeOutcome::AwaitingOtherAddress);
        }
        let Some(old_row) = transaction
            .query_opt(
                "SELECT a.email_normalized, a.email_display FROM account a \
                 WHERE a.account_id = $1 AND a.status = 'active' AND NOT EXISTS \
                 (SELECT 1 FROM account_suspension s \
                  WHERE s.account_id = a.account_id AND s.ended_at_ms IS NULL) \
                 FOR UPDATE OF a",
                &[&&account.as_bytes()[..]],
            )
            .await
            .map_err(unavailable)?
        else {
            return Ok(ConfirmChangeOutcome::Invalid);
        };
        let (Some(old_normalized), Some(old_display)) = (
            old_row.try_get::<_, Option<String>>(0).map_err(unavailable)?,
            old_row.try_get::<_, Option<String>>(1).map_err(unavailable)?,
        ) else {
            return Ok(ConfirmChangeOutcome::Invalid);
        };
        let changed = transaction
            .execute(
                "UPDATE account SET email_normalized = $2, email_display = $3, \
                 credential_generation = credential_generation + 1, \
                 email_verified_at_ms = $4 WHERE account_id = $1",
                &[
                    &&account.as_bytes()[..],
                    &new_email.normalized(),
                    &new_email.display(),
                    &now,
                ],
            )
            .await;
        if let Err(error) = changed {
            if error.code().map(|code| code.code()) == Some(UNIQUE_VIOLATION) {
                // Another account took the address meanwhile; the whole change rolls back.
                return Ok(ConfirmChangeOutcome::AddressTaken);
            }
            return Err(StoreError::Unavailable);
        }
        store.record_verified_address(&transaction, account).await?;
        revoke(
            &transaction,
            account,
            RevokeScope::All,
            RevokeReason::EmailChanged,
            now_ms,
        )
        .await?;
        insert_event(
            &transaction,
            account,
            AccountEvent {
                kind: EventKind::EmailChanged,
                at_ms: now_ms,
                device: DeviceLabel::Unknown,
            },
        )
        .await?;
        commit(transaction).await?;
        Ok(ConfirmChangeOutcome::Completed {
            account,
            old_email: EmailAddress::from_stored(old_normalized, old_display),
            new_email,
        })
    })
}

pub(super) async fn update_profile(
    store: &PostgresAccountStore,
    account: AccountId,
    display_name: Option<DisplayName>,
) -> StoreResult<()> {
    with_client!(store, client => {
        client
            .execute(
                "UPDATE account SET display_name = $2 WHERE account_id = $1",
                &[
                    &&account.as_bytes()[..],
                    &display_name.as_ref().map(DisplayName::as_str),
                ],
            )
            .await
            .map_err(|_| StoreError::Unknown)?;
        Ok(())
    })
}

pub(super) async fn expedite_closure(
    store: &PostgresAccountStore,
    account: AccountId,
    now_ms: u64,
) -> StoreResult<bool> {
    with_client!(store, client => {
        let changed = client
            .execute(
                "UPDATE account SET delete_after_ms = LEAST(delete_after_ms, $2) \
                 WHERE account_id = $1 AND status = 'closing'",
                &[&&account.as_bytes()[..], &to_i64(now_ms)?],
            )
            .await
            .map_err(unavailable)?;
        Ok(changed == 1)
    })
}

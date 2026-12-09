//! The staff two-step rows of `planning/staff-access.md` section 4 over `0035_operator_access.sql`
//! (`operator_mfa`, `operator_enrolment_ticket`, `operator_session_proof`), each method one
//! transaction with its audit row. Codes and secrets are the service's; nothing here unseals.

use tokio_postgres::{GenericClient, Row};

use df_customer::TokenDigest;
use df_customer::operator_contract::*;
use df_types::{AccountId, WebSessionId};

use super::{
    GRANT_COLUMNS, append_operator_audit, decode_grant, operation_id, signed, storage_error,
    unsigned,
};

const MFA_COLUMNS: &str = "m.account_id, m.generation, m.credential_generation, m.state, \
    m.seal_key_id, m.sealed_secret, m.created_at_ms, m.confirmed_at_ms, m.last_used_step, \
    a.credential_generation";

fn decode_state(text: &str) -> Result<OperatorMfaState, OperatorError> {
    match text {
        "pending" => Ok(OperatorMfaState::Pending),
        "active" => Ok(OperatorMfaState::Active),
        "revoked" => Ok(OperatorMfaState::Revoked),
        _ => Err(OperatorError::InvalidRecord),
    }
}

/// A row selected with `MFA_COLUMNS` starting at `at`.
fn decode_mfa(row: &Row, at: usize) -> Result<StaffMfa, OperatorError> {
    let account: Vec<u8> = row.try_get(at).map_err(storage_error)?;
    let state: String = row.try_get(at + 3).map_err(storage_error)?;
    Ok(StaffMfa {
        record: OperatorMfaRecord {
            account: AccountId::from_bytes(&account).map_err(|_| OperatorError::InvalidRecord)?,
            generation: unsigned(row.try_get(at + 1).map_err(storage_error)?)?,
            credential_generation: unsigned(row.try_get(at + 2).map_err(storage_error)?)?,
            state: decode_state(&state)?,
            sealed: SealedOperatorSecret {
                key_id: row.try_get(at + 4).map_err(storage_error)?,
                ciphertext: row.try_get(at + 5).map_err(storage_error)?,
            },
            created_at_ms: unsigned(row.try_get(at + 6).map_err(storage_error)?)?,
            confirmed_at_ms: row
                .try_get::<_, Option<i64>>(at + 7)
                .map_err(storage_error)?
                .map(unsigned)
                .transpose()?,
            last_used_step: row
                .try_get::<_, Option<i64>>(at + 8)
                .map_err(storage_error)?
                .map(unsigned)
                .transpose()?,
        },
        account_credential_generation: unsigned(row.try_get(at + 9).map_err(storage_error)?)?,
    })
}

/// The account's row (locked when `lock`) and credential generation.
async fn read_mfa(
    client: &(impl GenericClient + Sync),
    account: AccountId,
    lock: bool,
) -> Result<Option<StaffMfa>, OperatorError> {
    let row = client
        .query_opt(
            &format!(
                "SELECT {MFA_COLUMNS} FROM accounts.operator_mfa m \
                JOIN accounts.account a ON a.account_id = m.account_id \
                WHERE m.account_id = $1{}",
                if lock { " FOR UPDATE OF m" } else { "" }
            ),
            &[&&account.as_bytes()[..]],
        )
        .await
        .map_err(storage_error)?;
    row.as_ref().map(|row| decode_mfa(row, 0)).transpose()
}

/// The account's credential generation while it is active and verified (locked for share).
async fn eligible(
    client: &(impl GenericClient + Sync),
    account: AccountId,
    now_ms: u64,
) -> Result<Option<u64>, OperatorError> {
    let row = client
        .query_opt(
            "SELECT credential_generation FROM accounts.account \
            WHERE account_id = $1 AND status = 'active' AND email_verified_at_ms <= $2 FOR SHARE",
            &[&&account.as_bytes()[..], &signed(now_ms)?],
        )
        .await
        .map_err(storage_error)?;
    row.map(|row| unsigned(row.try_get(0).map_err(storage_error)?))
        .transpose()
}

/// The account's current global grants under its active row's generation.
async fn current_grants(
    client: &(impl GenericClient + Sync),
    account: AccountId,
    now_ms: u64,
) -> Result<Vec<OperatorGrant>, OperatorError> {
    client
        .query(
            &format!(
                "SELECT {GRANT_COLUMNS} FROM accounts.operator_grant g \
                JOIN accounts.operator_mfa m ON m.account_id = g.account_id \
                WHERE g.account_id = $1 AND g.scope_kind = 0 AND m.state = 'active' \
                AND m.generation = g.enrolment_generation \
                AND g.issued_at_ms <= $2 AND g.expires_at_ms > $2 AND g.revoked_at_ms IS NULL"
            ),
            &[&&account.as_bytes()[..], &signed(now_ms)?],
        )
        .await
        .map_err(storage_error)?
        .iter()
        .map(decode_grant)
        .collect()
}

pub(super) async fn staff_mfa(
    client: &(impl GenericClient + Sync),
    account: AccountId,
) -> Result<Option<StaffMfa>, OperatorError> {
    read_mfa(client, account, false).await
}

pub(super) async fn begin_enrolment(
    transaction: &tokio_postgres::Transaction<'_>,
    enrolment: &BeginEnrolment,
    now_ms: u64,
) -> Result<(), OperatorError> {
    let Some(credential_generation) = eligible(transaction, enrolment.account, now_ms).await?
    else {
        return Err(OperatorError::AccountNotVerified);
    };
    let current = read_mfa(transaction, enrolment.account, true).await?;
    if current.as_ref().map(|mfa| mfa.record.generation) != enrolment.expected_generation
        || credential_generation != enrolment.credential_generation
        || enrolment.generation != enrolment.expected_generation.unwrap_or(0) + 1
    {
        return Err(OperatorError::StaleVersion);
    }
    if current.as_ref().is_some_and(|mfa| {
        mfa.record.state == OperatorMfaState::Active
            && mfa.record.credential_generation == credential_generation
    }) {
        return Err(OperatorError::AlreadyEnrolled);
    }
    let parameters: [&(dyn tokio_postgres::types::ToSql + Sync); 6] = [
        &&enrolment.account.as_bytes()[..],
        &signed(enrolment.generation)?,
        &signed(credential_generation)?,
        &enrolment.sealed.key_id,
        &enrolment.sealed.ciphertext,
        &signed(now_ms)?,
    ];
    if current.is_some() {
        transaction
            .execute(
                "UPDATE accounts.operator_mfa SET generation = $2, credential_generation = $3, \
                state = 'pending', seal_key_id = $4, sealed_secret = $5, created_at_ms = $6, \
                confirmed_at_ms = NULL, last_used_step = NULL WHERE account_id = $1",
                &parameters,
            )
            .await
            .map_err(storage_error)?;
    } else {
        transaction
            .execute(
                "INSERT INTO accounts.operator_mfa (account_id, generation, credential_generation, \
                state, seal_key_id, sealed_secret, created_at_ms) \
                VALUES ($1, $2, $3, 'pending', $4, $5, $6)",
                &parameters,
            )
            .await
            .map_err(storage_error)?;
    }
    transaction
        .execute(
            "INSERT INTO accounts.operator_enrolment_ticket (digest, account_id, \
            enrolment_generation, credential_generation, issued_at_ms, expires_at_ms) \
            VALUES ($1, $2, $3, $4, $5, $6)",
            &[
                &&enrolment.ticket.as_bytes()[..],
                &&enrolment.account.as_bytes()[..],
                &signed(enrolment.generation)?,
                &signed(credential_generation)?,
                &signed(now_ms)?,
                &signed(enrolment.ticket_expires_at_ms)?,
            ],
        )
        .await
        .map_err(storage_error)?;
    append_operator_audit(transaction, enrolment.account, &enrolment.audit).await?;
    Ok(())
}

pub(super) async fn reset_enrolment(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
    audit: &NewOperatorAudit,
) -> Result<u64, OperatorError> {
    let row = transaction
        .query_opt(
            "UPDATE accounts.operator_mfa SET generation = generation + 1, state = 'revoked' \
            WHERE account_id = $1 RETURNING generation",
            &[&&account.as_bytes()[..]],
        )
        .await
        .map_err(storage_error)?
        .ok_or(OperatorError::NotFound)?;
    let generation = unsigned(row.try_get(0).map_err(storage_error)?)?;
    append_operator_audit(transaction, account, audit).await?;
    Ok(generation)
}

pub(super) async fn enrolment_ticket(
    client: &(impl GenericClient + Sync),
    ticket: TokenDigest,
) -> Result<Option<(OperatorEnrolmentTicket, StaffMfa)>, OperatorError> {
    let row = client
        .query_opt(
            &format!(
                "SELECT t.digest, t.account_id, t.enrolment_generation, t.credential_generation, \
                t.issued_at_ms, t.expires_at_ms, t.consumed_at_ms, {MFA_COLUMNS} \
                FROM accounts.operator_enrolment_ticket t \
                JOIN accounts.operator_mfa m ON m.account_id = t.account_id \
                JOIN accounts.account a ON a.account_id = t.account_id WHERE t.digest = $1"
            ),
            &[&&ticket.as_bytes()[..]],
        )
        .await
        .map_err(storage_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let digest: Vec<u8> = row.try_get(0).map_err(storage_error)?;
    let account: Vec<u8> = row.try_get(1).map_err(storage_error)?;
    let ticket = OperatorEnrolmentTicket {
        digest: TokenDigest::from_bytes(
            digest
                .try_into()
                .map_err(|_| OperatorError::InvalidRecord)?,
        ),
        account: AccountId::from_bytes(&account).map_err(|_| OperatorError::InvalidRecord)?,
        enrolment_generation: unsigned(row.try_get(2).map_err(storage_error)?)?,
        credential_generation: unsigned(row.try_get(3).map_err(storage_error)?)?,
        issued_at_ms: unsigned(row.try_get(4).map_err(storage_error)?)?,
        expires_at_ms: unsigned(row.try_get(5).map_err(storage_error)?)?,
        consumed_at_ms: row
            .try_get::<_, Option<i64>>(6)
            .map_err(storage_error)?
            .map(unsigned)
            .transpose()?,
    };
    Ok(Some((ticket, decode_mfa(&row, 7)?)))
}

pub(super) async fn confirm_enrolment(
    transaction: &tokio_postgres::Transaction<'_>,
    confirm: &ConfirmEnrolment,
    now_ms: u64,
) -> Result<(), OperatorError> {
    let mfa = read_mfa(transaction, confirm.account, true).await?;
    let row_ok = mfa.as_ref().is_some_and(|mfa| {
        mfa.record.state == OperatorMfaState::Pending
            && mfa.record.generation == confirm.generation
            && mfa.record.credential_generation == mfa.account_credential_generation
            && mfa.account_credential_generation == confirm.credential_generation
    });
    let consumed = transaction
        .execute(
            "UPDATE accounts.operator_enrolment_ticket SET consumed_at_ms = $5 \
            WHERE digest = $1 AND account_id = $2 AND enrolment_generation = $3 \
            AND credential_generation = $4 AND consumed_at_ms IS NULL AND expires_at_ms > $5",
            &[
                &&confirm.ticket.as_bytes()[..],
                &&confirm.account.as_bytes()[..],
                &signed(confirm.generation)?,
                &signed(confirm.credential_generation)?,
                &signed(now_ms)?,
            ],
        )
        .await
        .map_err(storage_error)?;
    if !row_ok || consumed != 1 {
        return Err(OperatorError::StaleVersion);
    }
    transaction
        .execute(
            "UPDATE accounts.operator_mfa SET state = 'active', confirmed_at_ms = $2, \
            last_used_step = $3 WHERE account_id = $1",
            &[
                &&confirm.account.as_bytes()[..],
                &signed(now_ms)?,
                &signed(confirm.step)?,
            ],
        )
        .await
        .map_err(storage_error)?;
    append_operator_audit(transaction, confirm.account, &confirm.audit).await?;
    Ok(())
}

pub(super) async fn prove_session(
    transaction: &tokio_postgres::Transaction<'_>,
    proof: &NewSessionProof,
    now_ms: u64,
) -> Result<OperatorSessionBasis, OperatorError> {
    let Some(credential_generation) = eligible(transaction, proof.account, now_ms).await? else {
        return Err(OperatorError::AccountNotVerified);
    };
    let mfa = read_mfa(transaction, proof.account, true).await?;
    let row_ok = mfa.as_ref().is_some_and(|mfa| {
        mfa.record.state == OperatorMfaState::Active
            && mfa.record.generation == proof.generation
            && mfa.record.credential_generation == credential_generation
            && credential_generation == proof.credential_generation
            && mfa
                .record
                .last_used_step
                .is_none_or(|used| proof.step > used)
    });
    if !row_ok {
        return Err(OperatorError::CodeRefused);
    }
    let grants = current_grants(transaction, proof.account, now_ms).await?;
    let [grant] = grants.as_slice() else {
        return Err(OperatorError::NoSingleGrant);
    };
    match &proof.resealed {
        Some(sealed) => transaction
            .execute(
                "UPDATE accounts.operator_mfa SET last_used_step = $2, seal_key_id = $3, \
                sealed_secret = $4 WHERE account_id = $1",
                &[
                    &&proof.account.as_bytes()[..],
                    &signed(proof.step)?,
                    &sealed.key_id,
                    &sealed.ciphertext,
                ],
            )
            .await
            .map_err(storage_error)?,
        None => transaction
            .execute(
                "UPDATE accounts.operator_mfa SET last_used_step = $2 WHERE account_id = $1",
                &[&&proof.account.as_bytes()[..], &signed(proof.step)?],
            )
            .await
            .map_err(storage_error)?,
    };
    transaction
        .execute(
            "INSERT INTO accounts.operator_session_proof (proof_id, session_id, account_id, \
            credential_generation, enrolment_generation, grant_id, grant_version, verified_at_ms, \
            last_seen_at_ms, expires_at_ms) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8, $9)",
            &[
                &&proof.proof.as_bytes()[..],
                &&proof.session.as_bytes()[..],
                &&proof.account.as_bytes()[..],
                &signed(credential_generation)?,
                &signed(proof.generation)?,
                &&grant.id.0.as_bytes()[..],
                &signed(grant.version)?,
                &signed(now_ms)?,
                &signed(proof.expires_at_ms)?,
            ],
        )
        .await
        .map_err(storage_error)?;
    let basis = OperatorSessionBasis {
        account: proof.account,
        session: proof.session,
        credential_generation,
        enrolment_generation: proof.generation,
        proof: proof.proof,
        verified_at_ms: now_ms,
        grant: grant.id,
        grant_version: grant.version,
    };
    // The second step's audit row rests on the proof it records.
    let mut audit = proof.audit.clone();
    audit.basis = OperatorAuditBasis::Session(basis);
    append_operator_audit(transaction, proof.account, &audit).await?;
    Ok(basis)
}

pub(super) async fn session_grant(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
    session: WebSessionId,
    credential_generation: u64,
    now_ms: u64,
) -> Result<Option<(OperatorGrant, OperatorSessionBasis)>, OperatorError> {
    if eligible(transaction, account, now_ms).await? != Some(credential_generation) {
        return Ok(None);
    }
    let grants = current_grants(transaction, account, now_ms).await?;
    let [grant] = grants.as_slice() else {
        return Ok(None);
    };
    let row = transaction
        .query_opt(
            "SELECT p.proof_id, p.verified_at_ms FROM accounts.operator_session_proof p \
            JOIN accounts.operator_mfa m ON m.account_id = p.account_id \
            WHERE p.account_id = $1 AND p.session_id = $2 AND p.revoked_at_ms IS NULL \
            AND p.expires_at_ms > $3 AND p.last_seen_at_ms > $3 - $4 \
            AND p.credential_generation = $5 AND m.credential_generation = $5 \
            AND m.state = 'active' AND m.generation = p.enrolment_generation \
            AND p.grant_id = $6 AND p.grant_version = $7 \
            ORDER BY p.verified_at_ms DESC LIMIT 1 FOR UPDATE OF p",
            &[
                &&account.as_bytes()[..],
                &&session.as_bytes()[..],
                &signed(now_ms)?,
                &signed(STAFF_PROOF_IDLE_MS)?,
                &signed(credential_generation)?,
                &&grant.id.0.as_bytes()[..],
                &signed(grant.version)?,
            ],
        )
        .await
        .map_err(storage_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let proof = operation_id(&row, 0)?;
    transaction
        .execute(
            "UPDATE accounts.operator_session_proof SET last_seen_at_ms = $2 \
            WHERE proof_id = $1 AND last_seen_at_ms < $2::bigint - 60000",
            &[&&proof.as_bytes()[..], &signed(now_ms)?],
        )
        .await
        .map_err(storage_error)?;
    let enrolment_generation = transaction
        .query_one(
            "SELECT generation FROM accounts.operator_mfa WHERE account_id = $1",
            &[&&account.as_bytes()[..]],
        )
        .await
        .map_err(storage_error)?;
    Ok(Some((
        grant.clone(),
        OperatorSessionBasis {
            account,
            session,
            credential_generation,
            enrolment_generation: unsigned(
                enrolment_generation.try_get(0).map_err(storage_error)?,
            )?,
            proof,
            verified_at_ms: unsigned(row.try_get(1).map_err(storage_error)?)?,
            grant: grant.id,
            grant_version: grant.version,
        },
    )))
}

pub(super) async fn refusals_since(
    client: &(impl GenericClient + Sync),
    account: AccountId,
    action: OperatorAuditAction,
    since_ms: u64,
) -> Result<u32, OperatorError> {
    let row = client
        .query_one(
            "SELECT count(*) FROM accounts.operator_audit WHERE account_id = $1 AND action = $2 \
            AND outcome = $3 AND at_ms >= $4",
            &[
                &&account.as_bytes()[..],
                &(action as i16),
                &(OperatorAuditOutcome::Refused as i16),
                &signed(since_ms)?,
            ],
        )
        .await
        .map_err(storage_error)?;
    let count: i64 = row.try_get(0).map_err(storage_error)?;
    u32::try_from(count).map_err(|_| OperatorError::InvalidRecord)
}

pub(super) async fn staff(
    client: &(impl GenericClient + Sync),
    since_ms: u64,
    limit: OperatorPageSize,
) -> Result<Vec<StaffMember>, OperatorError> {
    client
        .query(
            &format!(
                "SELECT DISTINCT ON (g.account_id) {GRANT_COLUMNS}, a.email_display, m.state \
                FROM accounts.operator_grant g \
                JOIN accounts.account a ON a.account_id = g.account_id \
                LEFT JOIN accounts.operator_mfa m ON m.account_id = g.account_id \
                WHERE g.issued_at_ms >= $1 ORDER BY g.account_id, g.issued_at_ms DESC LIMIT $2"
            ),
            &[&signed(since_ms)?, &i64::from(limit.get())],
        )
        .await
        .map_err(storage_error)?
        .iter()
        .map(|row| {
            let grant = decode_grant(row)?;
            let email: Option<String> = row.try_get(10).map_err(storage_error)?;
            let mfa: Option<String> = row.try_get(11).map_err(storage_error)?;
            Ok(StaffMember {
                account: grant.account,
                email: email.unwrap_or_default(),
                grant,
                mfa: mfa.as_deref().map(decode_state).transpose()?,
            })
        })
        .collect()
}

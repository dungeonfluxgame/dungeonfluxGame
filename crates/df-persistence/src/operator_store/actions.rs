//! Staff action rows of `planning/admin-controls.md` section 3 over `0035_operator_access.sql` and
//! `0087_admin_controls.sql`: action proofs (the step each used up), finishing an action (proof
//! consumed, audit row and reason in one transaction) and the reads a replay and the console need.

use tokio_postgres::{GenericClient, Row, Transaction};

use df_customer::operator_contract::*;
use df_types::{AccountId, OperationId, WebSessionId};

use super::{
    append_operator_audit, decode_audit, decode_target, encode_target, operation_id, signed,
    storage_error, unsigned,
};

const AUDIT_COLUMNS: &str = "audit_id, basis::text, action, target::text, reason, operation_id, \
    fingerprint, outcome, correlation_id, at_ms, reverses";

pub(super) async fn record_action_proof(
    transaction: &Transaction<'_>,
    proof: &NewActionProof,
    now_ms: u64,
) -> Result<(), OperatorError> {
    let account = &proof.basis.account.as_bytes()[..];
    let row = transaction
        .query_opt(
            "SELECT state, generation, last_used_step FROM accounts.operator_mfa \
            WHERE account_id = $1 FOR UPDATE",
            &[&account],
        )
        .await
        .map_err(storage_error)?
        .ok_or(OperatorError::CodeRefused)?;
    let state: String = row.try_get(0).map_err(storage_error)?;
    let generation = unsigned(row.try_get(1).map_err(storage_error)?)?;
    let last_used: Option<i64> = row.try_get(2).map_err(storage_error)?;
    let used = last_used.map(unsigned).transpose()?;
    if state != "active"
        || generation != proof.basis.enrolment_generation
        || used.is_some_and(|used| proof.step <= used)
    {
        return Err(OperatorError::CodeRefused);
    }
    let taken = transaction
        .query_opt(
            "SELECT 1 FROM accounts.operator_action_proof WHERE operation_id = $1",
            &[&&proof.operation.as_bytes()[..]],
        )
        .await
        .map_err(storage_error)?;
    if taken.is_some() {
        return Err(OperatorError::PayloadConflict);
    }
    transaction
        .execute(
            "UPDATE accounts.operator_mfa SET last_used_step = $2 WHERE account_id = $1",
            &[&account, &signed(proof.step)?],
        )
        .await
        .map_err(storage_error)?;
    let target = encode_target(&proof.target).to_string();
    transaction
        .execute(
            "INSERT INTO accounts.operator_action_proof (proof_id, session_proof_id, \
            operation_id, action, target, fingerprint, verified_at_ms, expires_at_ms) \
            VALUES ($1, $2, $3, $4, $5::text::jsonb, $6, $7, $8)",
            &[
                &&proof.proof.as_bytes()[..],
                &&proof.basis.proof.as_bytes()[..],
                &&proof.operation.as_bytes()[..],
                &(proof.action as i16),
                &target,
                &&proof.fingerprint.0[..],
                &signed(now_ms)?,
                &signed(proof.expires_at_ms.max(now_ms + 1))?,
            ],
        )
        .await
        .map_err(storage_error)?;
    insert_reason(
        transaction,
        proof.operation,
        proof.target_account,
        &proof.reason,
        now_ms,
    )
    .await
}

/// Keeps an action's reason under its operation id; a repeat keeps the first.
async fn insert_reason(
    transaction: &Transaction<'_>,
    operation: OperationId,
    target_account: AccountId,
    reason: &OperatorReason,
    now_ms: u64,
) -> Result<(), OperatorError> {
    transaction
        .execute(
            "INSERT INTO accounts.operator_reason (operation_id, target_account, reason, \
            recorded_at_ms) VALUES ($1, $2, $3, $4) ON CONFLICT (operation_id) DO NOTHING",
            &[
                &&operation.as_bytes()[..],
                &&target_account.as_bytes()[..],
                &reason.as_str(),
                &signed(now_ms)?,
            ],
        )
        .await
        .map_err(storage_error)?;
    Ok(())
}

fn decode_proof(row: &Row) -> Result<OperatorActionProof, OperatorError> {
    let target: String = row.try_get(3).map_err(storage_error)?;
    let fingerprint: Vec<u8> = row.try_get(4).map_err(storage_error)?;
    let account: Vec<u8> = row.try_get(7).map_err(storage_error)?;
    let session: Vec<u8> = row.try_get(8).map_err(storage_error)?;
    Ok(OperatorActionProof {
        id: operation_id(row, 0)?,
        operation: operation_id(row, 1)?,
        action: OperatorAuditAction::from_code(row.try_get(2).map_err(storage_error)?)
            .ok_or(OperatorError::InvalidRecord)?,
        target: decode_target(
            &serde_json::from_str(&target).map_err(|_| OperatorError::InvalidRecord)?,
        )?,
        fingerprint: OperatorFingerprint(
            fingerprint
                .try_into()
                .map_err(|_| OperatorError::InvalidRecord)?,
        ),
        expires_at_ms: unsigned(row.try_get(5).map_err(storage_error)?)?,
        consumed_at_ms: row
            .try_get::<_, Option<i64>>(6)
            .map_err(storage_error)?
            .map(unsigned)
            .transpose()?,
        basis: OperatorSessionBasis {
            account: AccountId::from_bytes(&account).map_err(|_| OperatorError::InvalidRecord)?,
            session: WebSessionId::from_bytes(&session)
                .map_err(|_| OperatorError::InvalidRecord)?,
            credential_generation: unsigned(row.try_get(9).map_err(storage_error)?)?,
            enrolment_generation: unsigned(row.try_get(10).map_err(storage_error)?)?,
            proof: operation_id(row, 11)?,
            verified_at_ms: unsigned(row.try_get(12).map_err(storage_error)?)?,
            grant: OperatorGrantId(operation_id(row, 13)?),
            grant_version: unsigned(row.try_get(14).map_err(storage_error)?)?,
        },
    })
}

pub(super) async fn action_proof(
    client: &(impl GenericClient + Sync),
    operation: OperationId,
) -> Result<Option<OperatorActionProof>, OperatorError> {
    client
        .query_opt(
            "SELECT a.proof_id, a.operation_id, a.action, a.target::text, a.fingerprint, \
            a.expires_at_ms, a.consumed_at_ms, p.account_id, p.session_id, \
            p.credential_generation, p.enrolment_generation, p.proof_id, p.verified_at_ms, \
            p.grant_id, p.grant_version FROM accounts.operator_action_proof a \
            JOIN accounts.operator_session_proof p ON p.proof_id = a.session_proof_id \
            WHERE a.operation_id = $1",
            &[&&operation.as_bytes()[..]],
        )
        .await
        .map_err(storage_error)?
        .as_ref()
        .map(decode_proof)
        .transpose()
}

pub(super) async fn audit_for_operation(
    client: &(impl GenericClient + Sync),
    operation: OperationId,
) -> Result<Option<OperatorAuditRecord>, OperatorError> {
    client
        .query_opt(
            &format!(
                "SELECT {AUDIT_COLUMNS} FROM accounts.operator_audit WHERE operation_id = $1 \
                ORDER BY audit_id LIMIT 1"
            ),
            &[&&operation.as_bytes()[..]],
        )
        .await
        .map_err(storage_error)?
        .as_ref()
        .map(decode_audit)
        .transpose()
}

pub(super) async fn finish_action(
    transaction: &Transaction<'_>,
    finish: &FinishAction,
    now_ms: u64,
) -> Result<OperatorAuditRecord, OperatorError> {
    let operation = &finish.audit.operation.as_bytes()[..];
    // Two finishes of one operation queue here; the second returns the first row.
    transaction
        .execute(
            "SELECT pg_advisory_xact_lock(hashtextextended(encode($1, 'hex'), 87))",
            &[&operation],
        )
        .await
        .map_err(storage_error)?;
    if let Some(first) = audit_for_operation(transaction, finish.audit.operation).await? {
        return Ok(first);
    }
    transaction
        .execute(
            "UPDATE accounts.operator_action_proof SET consumed_at_ms = $2 \
            WHERE operation_id = $1 AND consumed_at_ms IS NULL",
            &[&operation, &signed(now_ms)?],
        )
        .await
        .map_err(storage_error)?;
    insert_reason(
        transaction,
        finish.audit.operation,
        finish.target_account,
        &finish.reason,
        now_ms,
    )
    .await?;
    let id = append_operator_audit(transaction, finish.operator, &finish.audit).await?;
    Ok(OperatorAuditRecord {
        id,
        event: finish.audit.clone(),
    })
}

pub(super) async fn action_proofs_since(
    client: &(impl GenericClient + Sync),
    account: AccountId,
    actions: &[OperatorAuditAction],
    since_ms: u64,
) -> Result<u32, OperatorError> {
    let codes: Vec<i16> = actions.iter().map(|action| *action as i16).collect();
    let row = client
        .query_one(
            "SELECT count(*) FROM accounts.operator_action_proof a \
            JOIN accounts.operator_session_proof p ON p.proof_id = a.session_proof_id \
            WHERE p.account_id = $1 AND a.action = ANY($2) AND a.verified_at_ms >= $3",
            &[&&account.as_bytes()[..], &codes, &signed(since_ms)?],
        )
        .await
        .map_err(storage_error)?;
    let count: i64 = row.try_get(0).map_err(storage_error)?;
    u32::try_from(count).map_err(|_| OperatorError::InvalidRecord)
}

pub(super) async fn recent_audit(
    client: &(impl GenericClient + Sync),
    limit: OperatorPageSize,
) -> Result<Vec<(AccountId, OperatorAuditRecord)>, OperatorError> {
    client
        .query(
            &format!(
                "SELECT {AUDIT_COLUMNS}, account_id FROM accounts.operator_audit \
                ORDER BY audit_id DESC LIMIT $1"
            ),
            &[&i64::from(limit.get())],
        )
        .await
        .map_err(storage_error)?
        .iter()
        .map(|row| {
            let account: Vec<u8> = row.try_get(11).map_err(storage_error)?;
            Ok((
                AccountId::from_bytes(&account).map_err(|_| OperatorError::InvalidRecord)?,
                decode_audit(row)?,
            ))
        })
        .collect()
}

pub(super) async fn audit_entry(
    client: &(impl GenericClient + Sync),
    id: OperatorAuditId,
) -> Result<Option<OperatorAuditRecord>, OperatorError> {
    client
        .query_opt(
            &format!("SELECT {AUDIT_COLUMNS} FROM accounts.operator_audit WHERE audit_id = $1"),
            &[&signed(id.0)?],
        )
        .await
        .map_err(storage_error)?
        .as_ref()
        .map(decode_audit)
        .transpose()
}

/// A reverse of `id` that applied or may have (`Unknown`).
pub(super) async fn reverse_of(
    client: &(impl GenericClient + Sync),
    id: OperatorAuditId,
) -> Result<Option<OperatorAuditId>, OperatorError> {
    client
        .query_opt(
            "SELECT audit_id FROM accounts.operator_audit WHERE reverses = $1 \
            AND outcome IN ($2, $3) ORDER BY audit_id LIMIT 1",
            &[
                &signed(id.0)?,
                &(OperatorAuditOutcome::Applied as i16),
                &(OperatorAuditOutcome::Unknown as i16),
            ],
        )
        .await
        .map_err(storage_error)?
        .map(|row| {
            Ok(OperatorAuditId(unsigned(
                row.try_get(0).map_err(storage_error)?,
            )?))
        })
        .transpose()
}

pub(super) async fn reason(
    client: &(impl GenericClient + Sync),
    operation: OperationId,
) -> Result<Option<StoredReason>, OperatorError> {
    let row = client
        .query_opt(
            "SELECT reason, redacted_at_ms FROM accounts.operator_reason WHERE operation_id = $1",
            &[&&operation.as_bytes()[..]],
        )
        .await
        .map_err(storage_error)?;
    row.map(|row| {
        let redacted: Option<i64> = row.try_get(1).map_err(storage_error)?;
        Ok(StoredReason {
            text: row.try_get(0).map_err(storage_error)?,
            is_redacted: redacted.is_some(),
        })
    })
    .transpose()
}

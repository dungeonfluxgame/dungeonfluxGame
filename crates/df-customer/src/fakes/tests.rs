//! Unit tests for `MemoryAccountStore` edge cases.

use df_types::{AccountId, OperationId, WebSessionId};

use super::MemoryAccountStore;
use crate::{
    AccountStore, CsrfSecret, DeviceLabel, NewSession, PasswordChange, PasswordChangeOutcome,
    PasswordHash, SecretToken,
};

fn make_change(account: AccountId, expected_generation: u64, tag: u8) -> PasswordChange {
    let token = SecretToken::generate().expect("token");
    PasswordChange {
        account,
        expected_generation,
        new_hash: PasswordHash::from_phc(format!(
            "$argon2id$v=19$m=19456,t=2,p=1$salt{tag}$hash{tag}"
        )),
        replacement: NewSession {
            id: WebSessionId::from_bytes(&[tag; 16]).expect("session id"),
            digest: token.digest(),
            account,
            credential_generation: expected_generation + 1,
            created_at_ms: 2_000,
            absolute_expires_at_ms: 86_402_000,
            csrf_secret: CsrfSecret::generate().expect("csrf"),
            device: DeviceLabel::Desktop,
        },
        at_ms: 2_000,
    }
}

#[tokio::test]
async fn change_password_refuses_suspended_and_closing_accounts_without_minting_session() {
    let store = MemoryAccountStore::default();
    let harness = crate::contract::Harness::start(store.clone()).await;
    let (staff, _) = harness.verified_account("staff-l2@example.test").await;

    // 1. Suspended account cannot update password or mint a replacement session.
    let (suspended_user, _) = harness.verified_account("suspended-l2@example.test").await;
    let suspend_op = OperationId::from_bytes(&[0x61; 16]).expect("op");
    harness
        .service
        .staff_suspend(
            suspended_user.account.id,
            suspend_op,
            staff.account.id,
            None,
        )
        .await
        .expect("suspended");
    let after_suspend = store
        .account(suspended_user.account.id)
        .await
        .expect("read")
        .expect("account");
    let suspended_change = make_change(after_suspend.id, after_suspend.credential_generation, 0x71);
    let suspended_digest = suspended_change.replacement.digest;
    assert_eq!(
        store
            .change_password(suspended_change)
            .await
            .expect("checked"),
        PasswordChangeOutcome::StaleGeneration
    );
    assert!(
        store
            .session_by_digest(suspended_digest)
            .await
            .expect("read")
            .is_none(),
        "suspended account must not mint a replacement session via change_password"
    );

    // 2. Closing account cannot update password or mint a replacement session.
    let (closing_user, _) = harness.verified_account("closing-l2@example.test").await;
    let close_op = OperationId::from_bytes(&[0x62; 16]).expect("op");
    harness
        .service
        .staff_close(closing_user.account.id, close_op, staff.account.id)
        .await
        .expect("closing");
    let after_close = store
        .account(closing_user.account.id)
        .await
        .expect("read")
        .expect("account");
    let closing_change = make_change(after_close.id, after_close.credential_generation, 0x72);
    let closing_digest = closing_change.replacement.digest;
    assert_eq!(
        store
            .change_password(closing_change)
            .await
            .expect("checked"),
        PasswordChangeOutcome::StaleGeneration
    );
    assert!(
        store
            .session_by_digest(closing_digest)
            .await
            .expect("read")
            .is_none(),
        "closing account must not mint a replacement session via change_password"
    );
}

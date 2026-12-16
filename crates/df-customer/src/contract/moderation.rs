//! Staff suspension, deletion suspension records, signup flags, and reverse-pin contract scenarios.

use df_types::OperationId;

use super::harness::{DAY_MS, Harness, PASSWORD, client};
use crate::{AccountStore, LoginOutcome};

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes(&[byte; 16]).unwrap()
}

/// Staff suspension (`planning/admin-controls.md` section 4): every session ends at once, sign-in
/// is refused as suspended (only after the right password), retries are idempotent, unsuspend is
/// bound to the open row, and revoked sessions do not come back.
pub async fn a_suspended_account_is_signed_out_and_cannot_sign_in_until_unsuspended<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (staff, _) = harness.verified_account("staff@example.test").await;
    let (robin, cookie) = harness.verified_account("robin@example.test").await;
    let suspend = op(0x51);
    let outcome = harness
        .service
        .staff_suspend(robin.account.id, suspend, staff.account.id, None)
        .await
        .unwrap();
    assert_eq!(outcome, crate::SuspendOutcome::Suspended { revoked: 1 });
    assert!(!harness.is_signed_in(&cookie).await);
    // A retry of the same operation changes nothing; another suspension is refused.
    assert_eq!(
        harness
            .service
            .staff_suspend(robin.account.id, suspend, staff.account.id, None)
            .await
            .unwrap(),
        crate::SuspendOutcome::Replayed
    );
    let other = op(0x52);
    assert_eq!(
        harness
            .service
            .staff_suspend(robin.account.id, other, staff.account.id, None)
            .await
            .unwrap(),
        crate::SuspendOutcome::AlreadySuspended
    );
    let open = harness
        .service
        .staff_suspension(robin.account.id)
        .await
        .unwrap()
        .expect("open suspension");
    assert_eq!(open.operation, suspend);
    assert_eq!(open.suspended_by, staff.account.id);
    // The right password is told the account is suspended; a wrong one learns nothing.
    assert_eq!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(3))
            .await
            .err(),
        Some(crate::ServiceError::Suspended)
    );
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", "not the password at all", client(3))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
    // Unsuspend names the open row; another id changes nothing.
    let end = op(0x53);
    assert_eq!(
        harness
            .service
            .staff_unsuspend(robin.account.id, other, end, staff.account.id)
            .await
            .unwrap(),
        crate::UnsuspendOutcome::NotOpen
    );
    assert_eq!(
        harness
            .service
            .staff_unsuspend(robin.account.id, suspend, end, staff.account.id)
            .await
            .unwrap(),
        crate::UnsuspendOutcome::Unsuspended
    );
    assert_eq!(
        harness
            .service
            .staff_unsuspend(robin.account.id, suspend, end, staff.account.id)
            .await
            .unwrap(),
        crate::UnsuspendOutcome::Replayed
    );
    assert!(!harness.is_signed_in(&cookie).await);
    harness.log_in("robin@example.test", PASSWORD).await;
}

/// A suspended account's deletion leaves only a suspension record (`planning/admin-controls.md`
/// section 7): a new sign-up at the same address is flagged for review, never refused; staff
/// clear the flag, find the record by address and erase it.
pub async fn a_deleted_suspended_account_leaves_a_record_that_flags_a_new_sign_up<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (staff, _) = harness.verified_account("staff@example.test").await;
    let (robin, _) = harness.verified_account("robin@example.test").await;
    let suspend = op(0x61);
    harness
        .service
        .staff_suspend(robin.account.id, suspend, staff.account.id, None)
        .await
        .unwrap();
    assert!(matches!(
        harness
            .service
            .staff_close(robin.account.id, harness.operation(), staff.account.id)
            .await
            .unwrap(),
        crate::CloseOutcome::Closed { .. }
    ));
    harness.clock.advance_ms(31 * DAY_MS);
    harness.service.run_retention_pass().await;
    let record = harness
        .service
        .staff_suspension_record("Robin@Example.test")
        .await
        .unwrap()
        .expect("a suspension record");
    assert!(record.deleted_at_ms > record.suspended_at_ms);
    // The address signs up again: created, and flagged for review.
    let (again, _) = harness.verified_account("robin@example.test").await;
    assert_ne!(again.account.id, robin.account.id);
    assert!(
        harness
            .service
            .staff_signup_flag(again.account.id)
            .await
            .unwrap()
            .is_some()
    );
    let clear = op(0x62);
    assert!(
        harness
            .service
            .staff_clear_signup_flag(again.account.id, clear, staff.account.id)
            .await
            .unwrap()
    );
    assert!(
        harness
            .service
            .staff_signup_flag(again.account.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        harness
            .service
            .staff_erase_suspension_record("robin@example.test", staff.account.id)
            .await
            .unwrap()
    );
    assert!(
        harness
            .service
            .staff_suspension_record("robin@example.test")
            .await
            .unwrap()
            .is_none()
    );
}

/// A suspension record that goes (erased at the data subject's request, or expired) takes the
/// open sign-up flag it raised with it.
pub async fn a_suspension_record_that_goes_takes_its_open_sign_up_flag<S: AccountStore + Clone>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (staff, _) = harness.verified_account("staff@example.test").await;
    for (index, address) in ["sam@example.test", "kim@example.test"]
        .into_iter()
        .enumerate()
    {
        let (holder, _) = harness.verified_account(address).await;
        let suspend = op(0x70 + index as u8);
        harness
            .service
            .staff_suspend(holder.account.id, suspend, staff.account.id, None)
            .await
            .unwrap();
        harness
            .service
            .staff_close(holder.account.id, harness.operation(), staff.account.id)
            .await
            .unwrap();
    }
    harness.clock.advance_ms(31 * DAY_MS);
    harness.service.run_retention_pass().await;
    let (sam, _) = harness.verified_account("sam@example.test").await;
    let (kim, _) = harness.verified_account("kim@example.test").await;
    for account in [sam.account.id, kim.account.id] {
        assert!(
            harness
                .service
                .staff_signup_flag(account)
                .await
                .unwrap()
                .is_some()
        );
    }
    assert!(
        harness
            .service
            .staff_erase_suspension_record("sam@example.test", staff.account.id)
            .await
            .unwrap()
    );
    assert!(
        harness
            .service
            .staff_signup_flag(sam.account.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        harness
            .service
            .staff_signup_flag(kim.account.id)
            .await
            .unwrap()
            .is_some()
    );
    // Past the record's retention period the pass deletes it and the flag it raised.
    harness.clock.advance_ms(731 * DAY_MS);
    harness.service.run_retention_pass().await;
    assert!(
        harness
            .service
            .staff_suspension_record("kim@example.test")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        harness
            .service
            .staff_signup_flag(kim.account.id)
            .await
            .unwrap()
            .is_none()
    );
}

/// The pins a staff reverse depends on (`planning/admin-controls.md` section 13): a re-suspend
/// follows only the unsuspend that ended the newest suspension, and a pinned reopen finds only
/// an account still closing under that staff closure, never the holder's own.
pub async fn staff_reverse_pins_refuse_a_superseded_state<S: AccountStore + Clone>(store: S) {
    let harness = Harness::start(store.clone()).await;
    let (staff, _) = harness.verified_account("staff@example.test").await;
    let (robin, _) = harness.verified_account("robin@example.test").await;
    let (by, robin) = (staff.account.id, robin.account.id);
    let service = &harness.service;
    service
        .staff_suspend(robin, op(0x81), by, None)
        .await
        .unwrap();
    service
        .staff_unsuspend(robin, op(0x81), op(0x82), by)
        .await
        .unwrap();
    // Re-suspend pinned to an operation that ended nothing: superseded.
    assert_eq!(
        service
            .staff_suspend(robin, op(0x83), by, Some(op(0x99)))
            .await
            .unwrap(),
        crate::SuspendOutcome::Superseded
    );
    assert!(matches!(
        service
            .staff_suspend(robin, op(0x84), by, Some(op(0x82)))
            .await
            .unwrap(),
        crate::SuspendOutcome::Suspended { .. }
    ));
    service
        .staff_unsuspend(robin, op(0x84), op(0x85), by)
        .await
        .unwrap();
    // The first unsuspend no longer ended the newest suspension.
    assert_eq!(
        service
            .staff_suspend(robin, op(0x86), by, Some(op(0x82)))
            .await
            .unwrap(),
        crate::SuspendOutcome::Superseded
    );
    // A staff closure pins its reopening; once reopened, the pin is gone.
    assert!(matches!(
        service.staff_close(robin, op(0x87), by).await.unwrap(),
        crate::CloseOutcome::Closed { .. }
    ));
    assert!(
        !service
            .staff_reopen(robin, by, Some(op(0x99)))
            .await
            .unwrap()
    );
    assert!(
        service
            .staff_reopen(robin, by, Some(op(0x87)))
            .await
            .unwrap()
    );
    assert!(
        !service
            .staff_reopen(robin, by, Some(op(0x87)))
            .await
            .unwrap()
    );
    // The holder's own closure records no staff operation: a pinned reopen finds nothing.
    let now = harness.service.now_ms();
    assert!(matches!(
        store
            .close_account(robin, now, now + DAY_MS, None)
            .await
            .unwrap(),
        crate::CloseOutcome::Closed { .. }
    ));
    assert!(
        !service
            .staff_reopen(robin, by, Some(op(0x87)))
            .await
            .unwrap()
    );
    assert!(service.staff_reopen(robin, by, None).await.unwrap());
}

//! Account closure, reopening, retention batching, and campaign-blocker contract scenarios.

use super::harness::{DAY_MS, Harness, MINUTE_MS, PASSWORD, START_MS, client};
use crate::{
    AccountStore, BlockReason, ExportResult, LoginOutcome, MailPurpose, SignupOutcome,
    fakes::{CampaignSeed, CampaignSeeding},
    lifecycle::CloseResult,
};

pub async fn closing_an_account_signs_out_and_logging_in_within_the_window_reopens_it<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (caller, cookie) = harness.verified_account("robin@example.test").await;
    let CloseResult::Closed { delete_after_ms } = harness
        .service
        .close(&caller, crate::Reauthentication::Password(PASSWORD))
        .await
        .unwrap()
    else {
        panic!("closure refused");
    };
    assert_eq!(delete_after_ms, START_MS + 30 * DAY_MS);
    assert!(!harness.is_signed_in(&cookie).await);
    let (reopened, _) = harness.log_in("robin@example.test", PASSWORD).await;
    assert_eq!(reopened.account.status, crate::AccountStatus::Active);
}

pub async fn retention_deletes_a_closed_accounts_personal_data_after_the_window<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store.clone()).await;
    let (caller, _) = harness.verified_account("robin@example.test").await;
    harness
        .service
        .close(&caller, crate::Reauthentication::Password(PASSWORD))
        .await
        .unwrap();
    harness.clock.advance_ms(30 * DAY_MS);
    harness.service.run_retention_pass().await;
    let account = store.account(caller.account.id).await.unwrap().unwrap();
    assert!(account.email.is_none() && account.password_hash.is_none());
    assert_eq!(account.status, crate::AccountStatus::Closed);
    assert!(
        store
            .events(caller.account.id, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(10))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
    assert_eq!(
        harness.sign_up("robin@example.test").await,
        SignupOutcome::CheckYourEmail,
        "a sign-up for the deleted address looks like any other"
    );
    let fresh = store
        .account_by_email("robin@example.test")
        .await
        .unwrap()
        .expect("the deleted address can register a new account");
    assert_ne!(fresh.id, caller.account.id, "the old record is not revived");
    assert_eq!(fresh.status, crate::AccountStatus::Active);
    assert!(!fresh.is_verified);
}

pub async fn a_login_after_the_closing_window_does_not_reopen_the_account<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (caller, _) = harness.verified_account("robin@example.test").await;
    harness
        .service
        .close(&caller, crate::Reauthentication::Password(PASSWORD))
        .await
        .unwrap();
    harness.clock.advance_ms(30 * DAY_MS);
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(7))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
    assert_eq!(
        harness.service.dev_summary().await.unwrap().closing,
        1,
        "the late login changed nothing"
    );
}

/// A login that read the clock inside the window but reaches the store only after completion
/// began (campaigns left, provider users about to go) never reopens the account.
pub async fn a_login_that_read_the_clock_in_the_window_cannot_reopen_a_completing_account<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store.clone()).await;
    let (caller, _) = harness.verified_account("robin@example.test").await;
    let account = caller.account.id;
    harness
        .service
        .close(&caller, crate::Reauthentication::Password(PASSWORD))
        .await
        .unwrap();
    let read_in_window = crate::Clock::now_ms(&harness.clock) + MINUTE_MS;
    harness.clock.advance_ms(30 * DAY_MS);
    assert!(matches!(
        store
            .complete_closure(account, crate::Clock::now_ms(&harness.clock))
            .await
            .unwrap(),
        crate::CompletionOutcome::Completed
    ));
    assert!(
        !store
            .reopen_account(account, read_in_window, None)
            .await
            .unwrap(),
        "a completing account came back"
    );
    assert_eq!(harness.service.dev_summary().await.unwrap().closing, 1);
}

pub async fn closing_needs_a_fresh_proof_within_five_minutes<S: AccountStore + Clone>(store: S) {
    let harness = Harness::start(store).await;
    let (caller, _) = harness.verified_account("robin@example.test").await;
    harness.clock.advance_ms(6 * MINUTE_MS);
    assert!(matches!(
        harness
            .service
            .close(&caller, crate::Reauthentication::RecentSignIn)
            .await
            .unwrap(),
        CloseResult::NotReauthenticated
    ));
    // An export accepts a sign-in up to ten minutes old; closing does not.
    assert!(matches!(
        harness
            .service
            .export(&caller, crate::Reauthentication::RecentSignIn, client(2))
            .await
            .unwrap(),
        ExportResult::Document(_)
    ));
    let (fresh, _) = harness.log_in("robin@example.test", PASSWORD).await;
    assert!(matches!(
        harness
            .service
            .close(&fresh, crate::Reauthentication::RecentSignIn)
            .await
            .unwrap(),
        CloseResult::Closed { .. }
    ));
}

pub async fn a_pass_closes_out_a_bounded_batch_and_the_next_pass_continues<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let total = 22;
    for index in 0..total {
        if index % 4 == 0 {
            // The per-address-and-IP limits are per hour.
            harness.clock.advance_ms(61 * MINUTE_MS);
        }
        let email = format!("closer{index}@example.test");
        let (caller, _) = harness.verified_account(&email).await;
        harness
            .service
            .close(&caller, crate::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
    }
    harness.clock.advance_ms(31 * DAY_MS);
    harness.service.run_retention_pass().await;
    let after_one = harness.service.dev_summary().await.unwrap();
    assert_eq!(after_one.closed, 20, "one pass closes out a bounded batch");
    assert_eq!(after_one.closing, 2);
    harness.service.run_retention_pass().await;
    let after_two = harness.service.dev_summary().await.unwrap();
    assert_eq!((after_two.closing, after_two.closed), (0, 22));
}

// ---- Account closure (J14) ----

fn id(byte: u8) -> df_types::CampaignId {
    df_types::CampaignId::from_bytes(&[byte; 16]).expect("campaign id")
}

fn seed(
    campaign: u8,
    name: &str,
    owner: df_types::AccountId,
    host: df_types::AccountId,
    archived: bool,
    members: &[df_types::AccountId],
) -> CampaignSeed {
    CampaignSeed {
        campaign: id(campaign),
        name: name.to_owned(),
        owner,
        host,
        archived,
        members: members.to_vec(),
    }
}

pub async fn closing_is_blocked_while_the_account_owns_or_hosts_an_active_campaign<
    S: AccountStore + Clone + CampaignSeeding,
>(
    store: S,
) {
    let harness = Harness::start(store.clone()).await;
    let (robin, cookie) = harness.verified_account("robin@example.test").await;
    let (marian, _) = harness.verified_account("marian@example.test").await;
    store
        .seed_campaign(seed(
            1,
            "Owned",
            robin.account.id,
            robin.account.id,
            false,
            &[],
        ))
        .await;
    store
        .seed_campaign(seed(
            2,
            "Hosted",
            marian.account.id,
            robin.account.id,
            false,
            &[],
        ))
        .await;
    let CloseResult::Blocked(check) = harness
        .service
        .close(&robin, crate::Reauthentication::Password(PASSWORD))
        .await
        .unwrap()
    else {
        panic!("closure not blocked");
    };
    let mut reasons: Vec<_> = check
        .blocking
        .iter()
        .map(|blocker| (blocker.name.as_str(), blocker.reason))
        .collect();
    reasons.sort();
    assert_eq!(
        reasons,
        [
            ("Hosted", BlockReason::Hosts),
            ("Owned", BlockReason::OwnsAndHosts)
        ]
    );
    assert!(
        harness.is_signed_in(&cookie).await,
        "a blocked closure changes nothing: the person stays signed in"
    );
    let still = harness
        .service
        .authenticate(&cookie)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still.account.status, crate::AccountStatus::Active);
}

pub async fn closing_schedules_archived_deletions_cancels_proposals_and_reopening_undoes_them<
    S: AccountStore + Clone + CampaignSeeding,
>(
    store: S,
) {
    let harness = Harness::start(store.clone()).await;
    let (robin, _) = harness.verified_account("robin@example.test").await;
    let (marian, _) = harness.verified_account("marian@example.test").await;
    store
        .seed_campaign(seed(
            3,
            "Old tales",
            robin.account.id,
            robin.account.id,
            true,
            &[robin.account.id, marian.account.id],
        ))
        .await;
    store.seed_outgoing_proposal(robin.account.id).await;
    let sent = harness.mail.messages().len();
    let CloseResult::Closed { delete_after_ms } = harness
        .service
        .close(&robin, crate::Reauthentication::Password(PASSWORD))
        .await
        .unwrap()
    else {
        panic!("closure refused");
    };
    assert_eq!(store.scheduled_deletion(id(3)).await, Some(delete_after_ms));
    assert_eq!(store.open_proposals_from(robin.account.id).await, 0);
    harness.mail.wait_for(sent + 2).await;
    let notices: Vec<_> = harness
        .mail
        .messages()
        .into_iter()
        .filter(|message| message.purpose == MailPurpose::CampaignDeletionScheduled)
        .collect();
    assert!(
        notices
            .iter()
            .any(|message| message.to == "marian@example.test")
    );
    assert!(notices[0].body.contains("Old tales"));
    assert!(notices[0].body.contains(&crate::utc_date(delete_after_ms)));
    harness.log_in("robin@example.test", PASSWORD).await;
    assert_eq!(
        store.scheduled_deletion(id(3)).await,
        None,
        "reopening cancels the scheduled deletion"
    );
}

pub async fn a_completed_closure_leaves_campaigns_and_new_blockers_keep_the_account_closing<
    S: AccountStore + Clone + CampaignSeeding,
>(
    store: S,
) {
    let harness = Harness::start(store.clone()).await;
    let (robin, _) = harness.verified_account("robin@example.test").await;
    let (marian, _) = harness.verified_account("marian@example.test").await;
    store
        .seed_campaign(seed(
            4,
            "Marian's table",
            marian.account.id,
            marian.account.id,
            false,
            &[robin.account.id, marian.account.id],
        ))
        .await;
    assert!(matches!(
        harness
            .service
            .close(&robin, crate::Reauthentication::Password(PASSWORD))
            .await
            .unwrap(),
        CloseResult::Closed { .. }
    ));
    // Robin becomes host after closing (a transfer the owner made): the window must not
    // complete the closure over it.
    store
        .seed_campaign(seed(
            5,
            "Handed over",
            marian.account.id,
            robin.account.id,
            false,
            &[],
        ))
        .await;
    harness.clock.advance_ms(31 * DAY_MS);
    harness.service.run_retention_pass().await;
    assert_eq!(harness.service.dev_summary().await.unwrap().closing, 1);
    assert!(store.is_member(id(4), robin.account.id).await);
    store.archive_campaign(id(5)).await;
    harness.service.run_retention_pass().await;
    let summary = harness.service.dev_summary().await.unwrap();
    assert_eq!((summary.closing, summary.closed), (0, 1));
    assert!(
        !store.is_member(id(4), robin.account.id).await,
        "completion leaves the campaigns the account only played in"
    );
}

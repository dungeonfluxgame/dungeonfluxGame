//! Core credential, verification, email-change, and session contract scenarios.

use super::harness::{Harness, MINUTE_MS, NEW_PASSWORD, PASSWORD, client, signup_form};
use crate::{
    AccountStore, EmailChangeDecision, EmailChangeResult, EmailConfirmResult, LoginOutcome,
    MailPurpose, PasswordChangeResult, ResetConfirmOutcome, RevokeScope, SignupOutcome,
    VerifyWithPasswordOutcome,
};

pub async fn signup_verify_login_and_logout_work_end_to_end<S: AccountStore + Clone>(store: S) {
    let harness = Harness::start(store).await;
    let (caller, cookie) = harness.verified_account("robin@example.test").await;
    assert!(caller.account.is_verified);
    harness.service.logout(&caller, client(2)).await.unwrap();
    assert!(!harness.is_signed_in(&cookie).await);
}

pub async fn a_double_submitted_signup_creates_one_account_and_one_message<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let operation = harness.operation();
    for _ in 0..2 {
        let outcome = harness
            .service
            .signup(signup_form("robin@example.test", operation), client(1))
            .await
            .unwrap();
        assert_eq!(outcome, SignupOutcome::CheckYourEmail);
    }
    harness.mail.wait_for(1).await;
    let summary = harness.service.dev_summary().await.unwrap();
    assert_eq!(summary.active, 1);
    assert_eq!(harness.mail.messages().len(), 1);
    assert_eq!(harness.mail.messages()[0].purpose, MailPurpose::VerifyEmail);
}

pub async fn signing_up_with_a_registered_address_looks_the_same_and_warns_its_owner<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let first = harness.sign_up("robin@example.test").await;
    let second = harness.sign_up("Robin@Example.test").await;
    assert_eq!(first, second);
    harness.mail.wait_for(2).await;
    let purposes: Vec<MailPurpose> = harness
        .mail
        .messages()
        .iter()
        .map(|message| message.purpose)
        .collect();
    assert_eq!(
        purposes,
        [MailPurpose::VerifyEmail, MailPurpose::SignupAttempt]
    );
    assert_eq!(harness.service.dev_summary().await.unwrap().active, 1);
}

pub async fn a_password_change_signs_out_other_devices_and_rotates_this_one<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (caller, cookie) = harness.verified_account("robin@example.test").await;
    let (_other, other_cookie) = harness.log_in("robin@example.test", PASSWORD).await;
    let PasswordChangeResult::Changed(issued) = harness
        .service
        .change_password(&caller, PASSWORD, NEW_PASSWORD, NEW_PASSWORD, client(2))
        .await
        .unwrap()
    else {
        panic!("password change refused");
    };
    assert!(!harness.is_signed_in(&cookie).await);
    assert!(!harness.is_signed_in(&other_cookie).await);
    assert!(harness.is_signed_in(&issued.token.text()).await);
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(3))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
    harness.log_in("robin@example.test", NEW_PASSWORD).await;
}

pub async fn a_reset_link_works_once_within_fifteen_minutes_and_signs_out_everywhere<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (_caller, cookie) = harness.verified_account("robin@example.test").await;
    let sent = harness.mail.messages().len();
    harness
        .service
        .request_password_reset("robin@example.test", client(4))
        .await
        .unwrap();
    harness.mail.wait_for(sent + 1).await;
    let token = harness
        .mail
        .last_token("robin@example.test", MailPurpose::PasswordReset)
        .expect("reset link");
    harness.clock.advance_ms(14 * MINUTE_MS);
    assert_eq!(
        harness
            .service
            .confirm_password_reset(&token, NEW_PASSWORD, NEW_PASSWORD, client(4))
            .await
            .unwrap(),
        ResetConfirmOutcome::Reset
    );
    assert!(!harness.is_signed_in(&cookie).await);
    assert_eq!(
        harness
            .service
            .confirm_password_reset(&token, PASSWORD, PASSWORD, client(4))
            .await
            .unwrap(),
        ResetConfirmOutcome::InvalidLink,
        "a used link is refused"
    );
    harness.log_in("robin@example.test", NEW_PASSWORD).await;

    let sent = harness.mail.messages().len();
    harness
        .service
        .request_password_reset("robin@example.test", client(5))
        .await
        .unwrap();
    harness.mail.wait_for(sent + 1).await;
    let late = harness
        .mail
        .last_token("robin@example.test", MailPurpose::PasswordReset)
        .unwrap();
    harness.clock.advance_ms(15 * MINUTE_MS);
    assert_eq!(
        harness
            .service
            .confirm_password_reset(&late, PASSWORD, PASSWORD, client(5))
            .await
            .unwrap(),
        ResetConfirmOutcome::InvalidLink,
        "a link is refused at fifteen minutes"
    );
}

pub async fn a_reset_for_an_unknown_address_sends_nothing<S: AccountStore + Clone>(store: S) {
    let harness = Harness::start(store).await;
    harness.verified_account("robin@example.test").await;
    let sent = harness.mail.messages().len();
    harness
        .service
        .request_password_reset("nobody@example.test", client(6))
        .await
        .unwrap();
    // A known address afterwards proves the worker has drained the unknown one first.
    harness
        .service
        .request_password_reset("robin@example.test", client(6))
        .await
        .unwrap();
    harness.mail.wait_for(sent + 1).await;
    let messages = harness.mail.messages();
    assert_eq!(messages.len(), sent + 1);
    assert_eq!(messages[sent].to, "robin@example.test");
}

pub async fn an_email_change_needs_both_addresses_to_confirm<S: AccountStore + Clone>(store: S) {
    let harness = Harness::start(store).await;
    let (caller, cookie) = harness.verified_account("robin@example.test").await;
    let sent = harness.mail.messages().len();
    assert_eq!(
        harness
            .service
            .request_email_change(&caller, PASSWORD, "hood@example.test", harness.operation())
            .await
            .unwrap(),
        EmailChangeResult::ConfirmationSent
    );
    harness.mail.wait_for(sent + 2).await;
    let old = harness
        .mail
        .last_token("robin@example.test", MailPurpose::EmailChangeOld)
        .unwrap();
    let new = harness
        .mail
        .last_token("hood@example.test", MailPurpose::EmailChangeNew)
        .unwrap();
    assert_eq!(
        harness
            .service
            .confirm_email_change(&new, EmailChangeDecision::Confirm, client(7))
            .await
            .unwrap(),
        EmailConfirmResult::AwaitingOtherAddress
    );
    assert!(
        harness.is_signed_in(&cookie).await,
        "one confirmation changes nothing"
    );
    assert_eq!(
        harness
            .service
            .confirm_email_change(&old, EmailChangeDecision::Confirm, client(7))
            .await
            .unwrap(),
        EmailConfirmResult::Changed
    );
    assert!(!harness.is_signed_in(&cookie).await);
    harness.log_in("hood@example.test", PASSWORD).await;
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(8))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
}

pub async fn the_old_address_can_cancel_an_email_change<S: AccountStore + Clone>(store: S) {
    let harness = Harness::start(store).await;
    let (caller, _cookie) = harness.verified_account("robin@example.test").await;
    let sent = harness.mail.messages().len();
    harness
        .service
        .request_email_change(&caller, PASSWORD, "hood@example.test", harness.operation())
        .await
        .unwrap();
    harness.mail.wait_for(sent + 2).await;
    let old = harness
        .mail
        .last_token("robin@example.test", MailPurpose::EmailChangeOld)
        .unwrap();
    let new = harness
        .mail
        .last_token("hood@example.test", MailPurpose::EmailChangeNew)
        .unwrap();
    assert_eq!(
        harness
            .service
            .confirm_email_change(&old, EmailChangeDecision::Cancel, client(9))
            .await
            .unwrap(),
        EmailConfirmResult::Cancelled
    );
    assert_eq!(
        harness
            .service
            .confirm_email_change(&new, EmailChangeDecision::Confirm, client(9))
            .await
            .unwrap(),
        EmailConfirmResult::InvalidLink
    );
    harness.log_in("robin@example.test", PASSWORD).await;
}

pub async fn signing_out_other_devices_keeps_this_one<S: AccountStore + Clone>(store: S) {
    let harness = Harness::start(store).await;
    let (caller, cookie) = harness.verified_account("robin@example.test").await;
    let (_, other) = harness.log_in("robin@example.test", PASSWORD).await;
    let revoked = harness
        .service
        .revoke_sessions(&caller, RevokeScope::AllExcept(caller.session), client(2))
        .await
        .unwrap();
    assert_eq!(revoked, 1);
    assert!(harness.is_signed_in(&cookie).await);
    assert!(!harness.is_signed_in(&other).await);
    harness
        .service
        .revoke_sessions(&caller, RevokeScope::All, client(2))
        .await
        .unwrap();
    assert!(!harness.is_signed_in(&cookie).await);
}

pub async fn one_account_cannot_revoke_or_see_another_accounts_sessions<S: AccountStore + Clone>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (robin, _) = harness.verified_account("robin@example.test").await;
    let (marian, marian_cookie) = harness.verified_account("marian@example.test").await;
    let revoked = harness
        .service
        .revoke_sessions(&robin, RevokeScope::One(marian.session), client(2))
        .await
        .unwrap();
    assert_eq!(revoked, 0);
    assert!(harness.is_signed_in(&marian_cookie).await);
    let overview = harness.service.security_overview(&robin).await.unwrap();
    assert!(
        overview
            .sessions
            .iter()
            .all(|session| session.id != marian.session)
    );
}

/// PostgreSQL suites retain this established name for the same verification scenario.
pub async fn verifying_replaces_the_sign_up_password_and_ends_earlier_sessions<
    S: AccountStore + Clone,
>(
    store: S,
) {
    verifying_replaces_the_sign_up_password_issues_a_session_and_revokes_earlier_sessions(store)
        .await;
}

pub async fn verifying_replaces_the_sign_up_password_issues_a_session_and_revokes_earlier_sessions<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    // Someone signs up with an address that is not theirs, and signs in.
    harness.sign_up("victim@example.test").await;
    let (attacker, attacker_cookie) = harness.log_in("victim@example.test", PASSWORD).await;
    assert!(!attacker.account.is_verified);
    let (_, another_old_cookie) = harness.log_in("victim@example.test", PASSWORD).await;
    // The address's owner opens the emailed link and chooses their own password.
    harness.mail.wait_for(1).await;
    let token = harness
        .mail
        .last_token("victim@example.test", MailPurpose::VerifyEmail)
        .unwrap();
    assert!(matches!(
        harness
            .service
            .verify_email_and_set_password(
                &token,
                NEW_PASSWORD,
                "another password entirely",
                client(5)
            )
            .await
            .unwrap(),
        VerifyWithPasswordOutcome::Mismatch
    ));
    let VerifyWithPasswordOutcome::Verified(issued) = harness
        .service
        .verify_email_and_set_password(&token, NEW_PASSWORD, NEW_PASSWORD, client(5))
        .await
        .unwrap()
    else {
        panic!("the mailbox owner receives a new session");
    };
    let owner_cookie = issued.token.text();
    let owner = harness
        .service
        .authenticate(&owner_cookie)
        .await
        .unwrap()
        .expect("the verification session is live");
    assert_eq!(owner.account.id, attacker.account.id);
    assert!(owner.account.is_verified);
    assert!(
        !harness.is_signed_in(&attacker_cookie).await,
        "every earlier session is revoked"
    );
    assert!(!harness.is_signed_in(&another_old_cookie).await);
    assert!(matches!(
        harness
            .service
            .login("victim@example.test", PASSWORD, client(6))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
    harness.log_in("victim@example.test", NEW_PASSWORD).await;
    assert!(
        matches!(
            harness
                .service
                .verify_email_and_set_password(&token, NEW_PASSWORD, NEW_PASSWORD, client(5))
                .await
                .unwrap(),
            VerifyWithPasswordOutcome::AlreadyVerified
        ),
        "the link works once"
    );
}

//! Identity provider mode (decision 28) and identity-linking contract scenarios.

use std::time::Duration;

use super::harness::{
    DAY_MS, Harness, MINUTE_MS, NEW_PASSWORD, PASSWORD, START_MS, client, provider_harness,
    signup_form,
};
use crate::{
    AccountStore, EmailChangeResult, EventKind, HostConfig, IdentitySource, LoginOutcome,
    MailPurpose, PasswordChangeResult, ResetConfirmOutcome, SignupOutcome,
    VerifyWithPasswordOutcome, fakes::FakeIdentityProvider, lifecycle::CloseResult,
};

/// Contract scenario for [`AccountStore::link_identity`]: two links for one account and
/// provider started together yield exactly one winner, repeating the winner is idempotent, an
/// identity cannot move to another account, and a link naming an address the account no longer
/// has is [`LinkOutcome::Stale`].
pub async fn a_provider_identity_links_once_per_account_and_provider_even_when_linked_at_once<
    S: AccountStore + Clone,
>(
    store: S,
) {
    use crate::{IdentityProviderKind::WorkOs, LinkOutcome};
    let harness = Harness::start(store.clone()).await;
    let (first, _) = harness.verified_account("robin@example.test").await;
    let (second, _) = harness.verified_account("sam@example.test").await;
    let (first, second) = (first.account.id, second.account.id);
    let now = START_MS;
    let robin = "robin@example.test";
    let rival = store.clone();
    let (one, other) = tokio::join!(
        store.link_identity(first, WorkOs, "subject-one", robin, now),
        rival.link_identity(first, WorkOs, "subject-two", robin, now),
    );
    let outcomes = [one.unwrap(), other.unwrap()];
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| **outcome == LinkOutcome::Linked)
            .count(),
        1,
        "exactly one of two concurrent links wins: {outcomes:?}"
    );
    let linked = store.identity_for_account(first, WorkOs).await.unwrap();
    let winner = linked.expect("the winner is linked");
    assert_eq!(
        store
            .link_identity(first, WorkOs, &winner, robin, now)
            .await
            .unwrap(),
        LinkOutcome::Linked,
        "linking the same pair again is idempotent"
    );
    assert_eq!(
        store
            .link_identity(second, WorkOs, &winner, "sam@example.test", now)
            .await
            .unwrap(),
        LinkOutcome::Conflict,
        "an identity belongs to one account"
    );
    assert_eq!(
        store
            .link_identity(second, WorkOs, "subject-three", robin, now)
            .await
            .unwrap(),
        LinkOutcome::Stale,
        "the account does not have the address the sign-in verified"
    );
    assert_eq!(store.identities_of(first).await.unwrap().len(), 1);
    assert!(store.identities_of(second).await.unwrap().is_empty());
}

pub async fn provider_signup_verify_login_and_logout_work_end_to_end<S: AccountStore + Clone>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    let (caller, cookie) = harness.verified_account("robin@example.test").await;
    assert!(caller.account.is_verified);
    assert!(
        caller.account.password_hash.is_none(),
        "the provider holds the password"
    );
    assert!(provider.is_verified("robin@example.test"));
    assert_eq!(
        provider.open_sessions(),
        0,
        "no provider session outlives its sign-in"
    );
    let message = &harness.mail.messages()[0];
    assert!(message.body.contains("/app/verify-email#token="));
    assert_eq!(message.from, "DungeonFlux <accounts@mail.example.test>");
    assert_eq!(message.reply_to, "support@example.test");
    harness.service.logout(&caller, client(2)).await.unwrap();
    assert!(!harness.is_signed_in(&cookie).await);
}

pub async fn a_registered_address_signs_up_like_a_new_one_and_warns_its_owner_at_the_provider<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    harness.verified_account("robin@example.test").await;
    let before = harness.mail.messages().len();
    assert_eq!(
        harness.sign_up("Robin@Example.test").await,
        SignupOutcome::CheckYourEmail
    );
    harness.mail.wait_for(before + 1).await;
    let messages = harness.mail.messages();
    assert_eq!(messages[before].purpose, MailPurpose::SignupAttempt);
    assert_eq!(messages[before].to, "robin@example.test");
    assert_eq!(harness.service.dev_summary().await.unwrap().active, 1);
    assert!(provider.has_user("robin@example.test"));
}

pub async fn a_wrong_password_and_an_unknown_address_look_alike_at_the_provider<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, _provider) = provider_harness(store).await;
    harness.verified_account("robin@example.test").await;
    let wrong = harness
        .service
        .login("robin@example.test", "not the right words here", client(3))
        .await
        .unwrap();
    let unknown = harness
        .service
        .login("nobody@example.test", PASSWORD, client(3))
        .await
        .unwrap();
    assert!(matches!(wrong, LoginOutcome::Refused));
    assert!(matches!(unknown, LoginOutcome::Refused));
    let events = harness
        .service
        .security_overview(&harness.log_in("robin@example.test", PASSWORD).await.0)
        .await
        .unwrap()
        .events;
    assert!(
        events
            .iter()
            .any(|event| event.kind == EventKind::LoginRefused)
    );
}

pub async fn a_provider_that_requires_its_own_verification_is_a_refused_sign_in_like_any_other<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    provider.require_verified(true);
    assert_eq!(
        harness.sign_up("robin@example.test").await,
        SignupOutcome::CheckYourEmail
    );
    // The provider refuses an address it has not verified: the same refusal as a wrong password,
    // counted as a failure, with no session and nothing that says the account exists.
    let refused = harness
        .service
        .login("robin@example.test", PASSWORD, client(2))
        .await
        .unwrap();
    let unknown = harness
        .service
        .login("nobody@example.test", PASSWORD, client(2))
        .await
        .unwrap();
    assert!(matches!(refused, LoginOutcome::Refused));
    assert!(matches!(unknown, LoginOutcome::Refused));
    for _ in 0..5 {
        let attempt = harness
            .service
            .login("robin@example.test", PASSWORD, client(2))
            .await
            .unwrap();
        assert!(!matches!(attempt, LoginOutcome::SignedIn(_)));
    }
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(2))
            .await
            .unwrap(),
        LoginOutcome::Throttled
    ));
}

pub async fn a_provider_that_does_not_require_verification_signs_an_unverified_person_in<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    provider.require_verified(false);
    harness.sign_up("robin@example.test").await;
    let (caller, _) = harness.log_in("robin@example.test", PASSWORD).await;
    assert!(
        !caller.account.is_verified,
        "only our emailed link verifies an address"
    );
}

pub async fn a_provider_reset_works_once_and_signs_out_everywhere<S: AccountStore + Clone>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    let (_caller, cookie) = harness.verified_account("robin@example.test").await;
    let sent = harness.mail.messages().len();
    harness
        .service
        .request_password_reset("robin@example.test", client(4))
        .await
        .unwrap();
    harness.mail.wait_for(sent + 1).await;
    let message = harness.mail.messages().pop().unwrap();
    assert_eq!(message.purpose, MailPurpose::PasswordReset);
    assert!(message.body.contains("/app/reset-password#token="));
    let token = harness
        .mail
        .last_token("robin@example.test", MailPurpose::PasswordReset)
        .unwrap();
    // The provider's own policy refuses this password. The link is spent either way (sessions
    // are revoked before the provider is asked), so the person asks for a new one.
    provider.reject_password("a password the provider dislikes");
    assert_eq!(
        harness
            .service
            .confirm_password_reset(
                &token,
                "a password the provider dislikes",
                "a password the provider dislikes",
                client(4)
            )
            .await
            .unwrap(),
        ResetConfirmOutcome::ProviderRejectedPassword
    );
    assert!(
        !harness.is_signed_in(&cookie).await,
        "the sessions were revoked before the provider was asked"
    );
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
        .unwrap();
    assert_eq!(
        harness
            .service
            .confirm_password_reset(&token, NEW_PASSWORD, NEW_PASSWORD, client(4))
            .await
            .unwrap(),
        ResetConfirmOutcome::Reset
    );
    assert_eq!(
        harness
            .service
            .confirm_password_reset(&token, NEW_PASSWORD, NEW_PASSWORD, client(4))
            .await
            .unwrap(),
        ResetConfirmOutcome::InvalidLink,
        "a reset token works once"
    );
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(2))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
    harness.log_in("robin@example.test", NEW_PASSWORD).await;
}

pub async fn a_provider_reset_for_an_unknown_address_sends_nothing<S: AccountStore + Clone>(
    store: S,
) {
    let (harness, _provider) = provider_harness(store).await;
    harness
        .service
        .request_password_reset("nobody@example.test", client(4))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(harness.mail.messages().is_empty());
}

pub async fn a_leftover_provider_user_is_replaced_and_a_verified_one_is_not<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    // A sign-up that failed between the provider and us left an unverified user behind.
    provider.add_user("robin@example.test", "someone elses old password", false);
    assert_eq!(
        harness.sign_up("robin@example.test").await,
        SignupOutcome::CheckYourEmail
    );
    harness.mail.wait_for(1).await;
    assert_eq!(
        harness.mail.messages()[0].purpose,
        MailPurpose::VerifyEmail,
        "the person who owns the mailbox gets a working sign-up"
    );
    harness.verify_and_log_in("robin@example.test").await;
    // A verified user an operator made is not taken over: its owner is told, and signing in
    // with its password creates the account.
    provider.add_user("marian@example.test", "marian has a long password", true);
    let sent = harness.mail.messages().len();
    harness.sign_up("marian@example.test").await;
    harness.mail.wait_for(sent + 1).await;
    assert_eq!(
        harness.mail.messages()[sent].purpose,
        MailPurpose::SignupAttempt
    );
    let LoginOutcome::SignedIn(_) = harness
        .service
        .login(
            "marian@example.test",
            "marian has a long password",
            client(2),
        )
        .await
        .unwrap()
    else {
        panic!("operator-made user refused");
    };
}

pub async fn a_provider_outage_is_unavailable_and_a_lost_sign_up_answer_is_unknown<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    provider.fail_next(crate::IdentityFailure::Unavailable);
    assert_eq!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(2))
            .await
            .err(),
        Some(crate::ServiceError::Unavailable)
    );
    provider.fail_next(crate::IdentityFailure::Unknown);
    assert_eq!(
        harness
            .service
            .signup(
                signup_form("robin@example.test", harness.operation()),
                client(1)
            )
            .await
            .err(),
        Some(crate::ServiceError::Unknown)
    );
}

pub async fn the_provider_checks_the_password_for_sensitive_actions_and_closing_deletes_its_user<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    let (caller, _) = harness.verified_account("robin@example.test").await;
    assert!(matches!(
        harness
            .service
            .close(
                &caller,
                crate::Reauthentication::Password("wrong words here!")
            )
            .await
            .unwrap(),
        CloseResult::NotReauthenticated
    ));
    assert!(matches!(
        harness
            .service
            .close(&caller, crate::Reauthentication::Password(PASSWORD))
            .await
            .unwrap(),
        CloseResult::Closed { .. }
    ));
    harness.clock.advance_ms(31 * DAY_MS);
    harness.service.run_retention_pass().await;
    assert!(
        !provider.has_user("robin@example.test"),
        "the provider's user is deleted"
    );
    let summary = harness.service.dev_summary().await.unwrap();
    assert_eq!((summary.closing, summary.closed), (0, 1));
}

pub async fn password_and_email_changes_are_not_offered_while_the_provider_holds_them<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, _provider) = provider_harness(store).await;
    let (caller, _) = harness.verified_account("robin@example.test").await;
    assert!(matches!(
        harness
            .service
            .change_password(&caller, PASSWORD, NEW_PASSWORD, NEW_PASSWORD, client(2))
            .await
            .unwrap(),
        PasswordChangeResult::ProviderManaged
    ));
    assert_eq!(
        harness
            .service
            .request_email_change(&caller, PASSWORD, "new@example.test", harness.operation())
            .await
            .unwrap(),
        EmailChangeResult::ProviderManaged
    );
}

pub async fn verifying_at_the_provider_replaces_its_password_and_a_refused_password_leaves_the_link<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    harness.sign_up("victim@example.test").await;
    harness.mail.wait_for(1).await;
    let token = harness
        .mail
        .last_token("victim@example.test", MailPurpose::VerifyEmail)
        .unwrap();
    provider.reject_password("a password the provider dislikes");
    assert!(matches!(
        harness
            .service
            .verify_email_and_set_password(
                &token,
                "a password the provider dislikes",
                "a password the provider dislikes",
                client(5)
            )
            .await
            .unwrap(),
        VerifyWithPasswordOutcome::ProviderRejectedPassword
    ));
    assert!(
        matches!(
            harness
                .service
                .verify_email_and_set_password(&token, NEW_PASSWORD, NEW_PASSWORD, client(5))
                .await
                .unwrap(),
            VerifyWithPasswordOutcome::Verified(_)
        ),
        "the link was not spent by the refusal"
    );
    // The password the sign-up set at the provider no longer works; the chosen one does.
    assert!(matches!(
        harness
            .service
            .login("victim@example.test", PASSWORD, client(6))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
    harness.log_in("victim@example.test", NEW_PASSWORD).await;
}

pub async fn a_provider_failure_keeps_one_account_and_the_pass_goes_on<S: AccountStore + Clone>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    for email in ["a-first@example.test", "b-second@example.test"] {
        let (caller, _) = harness.verified_account(email).await;
        harness
            .service
            .close(&caller, crate::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        harness.clock.advance_ms(61 * MINUTE_MS);
    }
    harness.clock.advance_ms(31 * DAY_MS);
    // The provider is down for the first delete only.
    provider.fail_next(crate::IdentityFailure::Unavailable);
    harness.service.run_retention_pass().await;
    let after_one = harness.service.dev_summary().await.unwrap();
    assert_eq!(
        (after_one.closing, after_one.closed),
        (1, 1),
        "the failing account is kept, the other one is closed out"
    );
    // No provider answer proves the user is still there, so the subject stays fenced until the
    // claim's lease has passed; then the same cleanup runs again.
    harness.service.run_retention_pass().await;
    let waiting = harness.service.dev_summary().await.unwrap();
    assert_eq!((waiting.closing, waiting.closed), (1, 1));
    harness.clock.advance_ms(crate::IDENTITY_CLAIM_LEASE_MS);
    harness.service.run_retention_pass().await;
    let after_two = harness.service.dev_summary().await.unwrap();
    assert_eq!((after_two.closing, after_two.closed), (0, 2));
    assert!(!provider.has_user("a-first@example.test"));
    assert!(!provider.has_user("b-second@example.test"));
}

pub async fn provider_sign_up_takes_the_same_time_for_a_new_and_a_registered_address<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let provider = FakeIdentityProvider::default();
    let hosts = HostConfig::local("http://127.0.0.1:8099").expect("hosts");
    let floor = Duration::from_millis(400);
    let harness =
        Harness::start_configured(store, IdentitySource::provider(provider), hosts, floor)
            .await
            .expect("service starts");
    let started = std::time::Instant::now();
    harness.sign_up("robin@example.test").await;
    let new_address = started.elapsed();
    harness.mail.wait_for(1).await;
    let started = std::time::Instant::now();
    harness.sign_up("robin@example.test").await;
    let registered = started.elapsed();
    assert!(new_address >= floor && registered >= floor);
    assert!(
        new_address.abs_diff(registered) < Duration::from_millis(300),
        "{new_address:?} against {registered:?}"
    );
}

pub async fn a_second_provider_user_with_the_same_address_cannot_take_over_a_linked_account<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    let (_caller, _) = harness.verified_account("robin@example.test").await;
    // Another provider user with the same, verified, address (made at the provider, outside any
    // sign-up of ours) knows its own password.
    provider.add_user("robin@example.test", "a different long password", true);
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", "a different long password", client(9))
            .await
            .unwrap(),
        LoginOutcome::Refused
    ));
    assert_eq!(harness.service.dev_summary().await.unwrap().active, 1);
}

pub async fn a_slow_provider_reset_does_not_hold_up_the_mail_behind_it<S: AccountStore + Clone>(
    store: S,
) {
    let (harness, provider) = provider_harness(store).await;
    harness.verified_account("robin@example.test").await;
    let sent = harness.mail.messages().len();
    provider.delay_next_reset(Duration::from_millis(600));
    harness
        .service
        .request_password_reset("robin@example.test", client(4))
        .await
        .unwrap();
    harness.sign_up("marian@example.test").await;
    harness.mail.wait_for(sent + 1).await;
    let first = harness.mail.messages().remove(sent);
    assert_eq!(
        first.purpose,
        MailPurpose::VerifyEmail,
        "the verification mail does not wait for the slow reset"
    );
    harness.mail.wait_for(sent + 2).await;
    assert_eq!(
        harness.mail.messages().remove(sent + 1).purpose,
        MailPurpose::PasswordReset
    );
}

//! The store contract: scenarios every `AccountStore` must pass, driven through the real service
//! with the fake clock and the recording mail sender. `store_contract_tests!` turns them into
//! tests for one store; this crate runs them on the memory store, `df-persistence` on PostgreSQL.

use std::{future::Future, net::IpAddr, sync::Arc, time::Duration};

use df_types::OperationId;

use crate::{
    AccountStore, Authenticated, BlockReason, BuiltInCommonPasswords, Client, CustomerConfig,
    CustomerService, DeviceLabel, EmailChangeDecision, EmailChangeResult, EmailConfirmResult,
    EventKind, ExportResult, HashingParameters, HostConfig, IdentitySource, LoginOutcome,
    MailPurpose, PasswordChangeResult, ResetConfirmOutcome, RevokeScope, ServiceTasks, SignupForm,
    SignupOutcome, Tunables, VerifyWithPasswordOutcome,
    clock::FakeClock,
    fakes::{CampaignSeed, CampaignSeeding, FakeIdentityProvider, RecordingMail},
    lifecycle::CloseResult,
};

/// A store under test and how to dispose of it.
pub trait Fixture: Sized {
    type Store: AccountStore + Clone;
    fn store(&self) -> Self::Store;
    fn finish(self) -> impl Future<Output = ()>;
}

/// A start time well inside the operation-id lifetime.
pub const START_MS: u64 = 1_800_000_000_000;
pub const PASSWORD: &str = "lantern under the old mill";
pub const NEW_PASSWORD: &str = "the miller keeps a second key";
const MINUTE_MS: u64 = 60_000;

/// The service with fakes around one store.
pub struct Harness<S> {
    pub service: CustomerService<S, RecordingMail>,
    pub mail: RecordingMail,
    pub clock: FakeClock,
    _tasks: ServiceTasks,
}

pub fn client(last_octet: u8) -> Client {
    Client {
        ip: Some(IpAddr::from([192, 0, 2, last_octet])),
        device: DeviceLabel::Desktop,
    }
}

impl<S: AccountStore + Clone> Harness<S> {
    pub async fn start(store: S) -> Self {
        let hosts = HostConfig::local("http://127.0.0.1:8099").expect("hosts");
        Self::start_with(store, IdentitySource::local_passwords(), hosts).await
    }

    pub async fn start_with(store: S, identity: IdentitySource, hosts: HostConfig) -> Self {
        Self::start_configured(store, identity, hosts, Duration::ZERO)
            .await
            .expect("service starts")
    }

    /// Like `start_with`, with the configured auth timing floor and the start error visible.
    pub async fn start_configured(
        store: S,
        identity: IdentitySource,
        hosts: HostConfig,
        provider_signup_floor: Duration,
    ) -> Result<Self, crate::StartError> {
        let clock = FakeClock::at(START_MS);
        let mail = RecordingMail::default();
        let mut tunables = Tunables::default();
        tunables.sign_in_failure_floor = Duration::ZERO;
        let (service, tasks) = CustomerService::start(
            CustomerConfig {
                hosts,
                identity,
                tunables,
                hashing: HashingParameters::TEST,
                maximum_concurrent_hashes: 4,
                hash_permit_wait: Duration::from_secs(5),
                provider_signup_floor,
                dev_allow_local_passwords_on_https: false,
            },
            store,
            mail.clone(),
            Arc::new(clock.clone()),
            Arc::new(BuiltInCommonPasswords),
        )
        .await?;
        service.connect_money_hold(Arc::new(crate::fakes::NoMoneyHeld));
        Ok(Self {
            service,
            mail,
            clock,
            _tasks: tasks,
        })
    }

    pub fn operation(&self) -> OperationId {
        self.service.new_operation().expect("operation id")
    }

    pub async fn sign_up(&self, email: &str) -> SignupOutcome {
        self.service
            .signup(
                SignupForm {
                    email,
                    password: PASSWORD,
                    operation: self.operation(),
                    adult_attested: true,
                    terms_version: "terms-2026-10".to_owned(),
                },
                client(1),
            )
            .await
            .expect("signup runs")
    }

    /// Signs up and returns the session issued by email verification.
    pub async fn verified_account(&self, email: &str) -> (Authenticated, String) {
        let sent = self.mail.messages().len();
        assert_eq!(self.sign_up(email).await, SignupOutcome::CheckYourEmail);
        self.mail.wait_for(sent + 1).await;
        let token = self
            .mail
            .last_token(email, MailPurpose::VerifyEmail)
            .expect("verification link");
        let VerifyWithPasswordOutcome::Verified(issued) = self
            .service
            .verify_email_and_set_password(&token, PASSWORD, PASSWORD, client(1))
            .await
            .unwrap()
        else {
            panic!("verification issues a session");
        };
        let cookie = issued.token.text();
        let caller = self
            .service
            .authenticate(&cookie)
            .await
            .unwrap()
            .expect("verification session authenticates");
        (caller, cookie)
    }

    pub async fn log_in(&self, email: &str, password: &str) -> (Authenticated, String) {
        let LoginOutcome::SignedIn(issued) = self
            .service
            .login(email, password, client(2))
            .await
            .expect("login runs")
        else {
            panic!("login refused for {email}");
        };
        let text = issued.token.text();
        let caller = self
            .service
            .authenticate(&text)
            .await
            .unwrap()
            .expect("fresh session authenticates");
        (caller, text)
    }

    /// Verifies through the newest emailed link, then logs in.
    pub async fn verify_and_log_in(&self, email: &str) -> (Authenticated, String) {
        self.mail.wait_for(1).await;
        let token = self
            .mail
            .last_token(email, MailPurpose::VerifyEmail)
            .expect("verification link");
        let VerifyWithPasswordOutcome::Verified(issued) = self
            .service
            .verify_email_and_set_password(&token, PASSWORD, PASSWORD, client(1))
            .await
            .unwrap()
        else {
            panic!("verification issues a session");
        };
        let cookie = issued.token.text();
        let caller = self
            .service
            .authenticate(&cookie)
            .await
            .unwrap()
            .expect("verification session authenticates");
        (caller, cookie)
    }

    pub async fn is_signed_in(&self, cookie: &str) -> bool {
        self.service.authenticate(cookie).await.unwrap().is_some()
    }
}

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
            .signup(
                SignupForm {
                    email: "robin@example.test",
                    password: PASSWORD,
                    operation,
                    adult_attested: true,
                    terms_version: "terms-2026-10".to_owned(),
                },
                client(1),
            )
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
    let suspend = OperationId::from_bytes(&[0x51; 16]).unwrap();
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
    let other = OperationId::from_bytes(&[0x52; 16]).unwrap();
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
    let end = OperationId::from_bytes(&[0x53; 16]).unwrap();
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
    let suspend = OperationId::from_bytes(&[0x61; 16]).unwrap();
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
    harness.clock.advance_ms(31 * 24 * 60 * MINUTE_MS);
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
    let clear = OperationId::from_bytes(&[0x62; 16]).unwrap();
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
        let suspend = OperationId::from_bytes(&[0x70 + index as u8; 16]).unwrap();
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
    harness.clock.advance_ms(31 * 24 * 60 * MINUTE_MS);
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
    harness.clock.advance_ms(731 * 24 * 60 * MINUTE_MS);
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
    let op = |byte: u8| OperationId::from_bytes(&[byte; 16]).unwrap();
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
            .close_account(robin, now, now + 24 * 60 * MINUTE_MS, None)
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
    assert_eq!(delete_after_ms, START_MS + 30 * 24 * 60 * MINUTE_MS);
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
    harness.clock.advance_ms(30 * 24 * 60 * MINUTE_MS);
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

pub async fn an_export_holds_the_account_and_its_security_history_and_no_secrets<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (caller, cookie) = harness.verified_account("robin@example.test").await;
    let ExportResult::Document(document) = harness
        .service
        .export(
            &caller,
            crate::Reauthentication::Password(PASSWORD),
            client(2),
        )
        .await
        .unwrap()
    else {
        panic!("export refused");
    };
    assert!(document.contains("\"email\": \"robin@example.test\""));
    assert!(document.contains(EventKind::LoggedIn.label()));
    assert!(!document.contains(&cookie), "no session token");
    assert!(!document.contains("argon2"), "no password hash");
    assert!(!document.contains(PASSWORD));
    assert!(matches!(
        harness
            .service
            .export(
                &caller,
                crate::Reauthentication::Password("wrong password here"),
                client(2)
            )
            .await
            .unwrap(),
        ExportResult::NotReauthenticated
    ));
}

// ---- Identity provider mode (decision 28) ----

/// A harness whose credentials live at the fake provider; links point at the account app.
pub async fn provider_harness<S: AccountStore + Clone>(
    store: S,
) -> (Harness<S>, FakeIdentityProvider) {
    let provider = FakeIdentityProvider::default();
    let hosts = HostConfig::parse(
        r#"{"schema": "dungeonflux.hosts/1", "origin": "http://127.0.0.1:8099",
            "mail": {"from_name": "DungeonFlux", "from_address": "accounts@mail.example.test",
                     "reply_to": "support@example.test"}}"#,
    )
    .expect("hosts");
    let harness =
        Harness::start_with(store, IdentitySource::provider(provider.clone()), hosts).await;
    (harness, provider)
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
                SignupForm {
                    email: "robin@example.test",
                    password: PASSWORD,
                    operation: harness.operation(),
                    adult_attested: true,
                    terms_version: "terms-2026-10".to_owned(),
                },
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
    harness.clock.advance_ms(31 * 24 * 60 * MINUTE_MS);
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
    harness.clock.advance_ms(30 * 24 * 60 * MINUTE_MS);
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
    harness.clock.advance_ms(30 * 24 * 60 * MINUTE_MS);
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

pub async fn two_sign_ins_for_an_address_run_at_once_and_a_third_waits<S: AccountStore + Clone>(
    store: S,
) {
    let harness = Harness::start(store).await;
    harness.verified_account("robin@example.test").await;
    let throttles = &harness.service.shared.throttles;
    let first = throttles.enter_sign_in("robin@example.test").unwrap();
    let _second = throttles.enter_sign_in("robin@example.test").unwrap();
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(8))
            .await
            .unwrap(),
        LoginOutcome::Throttled
    ));
    drop(first);
    assert!(matches!(
        harness
            .service
            .login("robin@example.test", PASSWORD, client(8))
            .await
            .unwrap(),
        LoginOutcome::SignedIn(_)
    ));
}

/// With one password attempt left, a check that is already running holds it: a second check, of
/// either kind (an export proof or a sign-in), is refused while the first is held at the verifier
/// gate, and the first still completes. The gate fixes the order, so no scheduler decides it.
pub async fn a_data_check_holding_the_last_password_attempt_keeps_it_until_it_ends<
    S: AccountStore + Clone,
>(
    store: S,
) {
    use crate::DataProofResult;
    let harness = Harness::start(store).await;
    let (caller, _) = harness.verified_account("robin@example.test").await;
    // Four wrong passwords: one attempt left before the ceiling of five.
    for _ in 0..4 {
        let result = harness
            .service
            .verify_data_proof(
                &caller,
                crate::Reauthentication::Password("wrong words here!"),
            )
            .await
            .unwrap();
        assert!(matches!(result, DataProofResult::NotReauthenticated));
    }
    let gate = harness.service.hold_next_verification();
    let first = harness
        .service
        .verify_data_proof(&caller, crate::Reauthentication::Password(PASSWORD));
    let others = async {
        gate.wait_until_held().await;
        let second = harness
            .service
            .verify_data_proof(&caller, crate::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        assert!(matches!(second, DataProofResult::Throttled));
        let sign_in = harness
            .service
            .login("robin@example.test", PASSWORD, client(8))
            .await
            .unwrap();
        assert!(matches!(sign_in, LoginOutcome::Throttled));
        gate.release();
    };
    let (first, ()) = tokio::join!(first, others);
    assert!(matches!(first.unwrap(), DataProofResult::Verified(_)));
    // The right password gave its attempt back: another check may run.
    let third = harness
        .service
        .verify_data_proof(&caller, crate::Reauthentication::Password(PASSWORD))
        .await
        .unwrap();
    assert!(matches!(third, DataProofResult::Verified(_)));
}

/// The same for sign-in: with one attempt left, a sign-in held at the verifier gate keeps it, so a
/// second sign-in and an export proof against the same address are both refused, and the first
/// still signs in.
pub async fn a_sign_in_holding_the_last_password_attempt_keeps_it_until_it_ends<
    S: AccountStore + Clone,
>(
    store: S,
) {
    use crate::DataProofResult;
    let harness = Harness::start(store).await;
    let (caller, _) = harness.verified_account("robin@example.test").await;
    for _ in 0..4 {
        let wrong = harness
            .service
            .login("robin@example.test", "wrong words here!", client(8))
            .await
            .unwrap();
        assert!(matches!(wrong, LoginOutcome::Refused));
    }
    let gate = harness.service.hold_next_verification();
    let first = harness
        .service
        .login("robin@example.test", PASSWORD, client(8));
    let others = async {
        gate.wait_until_held().await;
        let second = harness
            .service
            .login("robin@example.test", PASSWORD, client(9))
            .await
            .unwrap();
        assert!(matches!(second, LoginOutcome::Throttled));
        let proof = harness
            .service
            .verify_data_proof(&caller, crate::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        assert!(matches!(proof, DataProofResult::Throttled));
        gate.release();
    };
    let (first, ()) = tokio::join!(first, others);
    assert!(matches!(first.unwrap(), LoginOutcome::SignedIn(_)));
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
    harness.clock.advance_ms(31 * 24 * 60 * MINUTE_MS);
    harness.service.run_retention_pass().await;
    let after_one = harness.service.dev_summary().await.unwrap();
    assert_eq!(after_one.closed, 20, "one pass closes out a bounded batch");
    assert_eq!(after_one.closing, 2);
    harness.service.run_retention_pass().await;
    let after_two = harness.service.dev_summary().await.unwrap();
    assert_eq!((after_two.closing, after_two.closed), (0, 22));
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
    harness.clock.advance_ms(31 * 24 * 60 * MINUTE_MS);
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

pub async fn local_passwords_are_refused_on_a_public_https_origin_unless_a_dev_flag_says_otherwise<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let hosts = HostConfig::parse(
        r#"{"schema": "dungeonflux.hosts/1", "origin": "https://dungeonfluxdnd.com",
            "mail": {"from_name": "DungeonFlux", "from_address": "accounts@mail.dungeonfluxdnd.com",
                     "reply_to": "support@dungeonfluxdnd.com"}}"#,
    )
    .expect("hosts");
    let refused = Harness::start_configured(
        store,
        IdentitySource::local_passwords(),
        hosts,
        Duration::ZERO,
    )
    .await;
    assert!(matches!(
        refused.err(),
        Some(crate::StartError::LocalPasswordsOnHostedOrigin)
    ));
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

pub async fn an_operator_lookup_finds_an_account_by_exact_address_or_id_only<
    S: AccountStore + Clone,
>(
    store: S,
) {
    let harness = Harness::start(store).await;
    let (robin, _) = harness.verified_account("robin@example.test").await;
    let by_address = harness
        .service
        .find_account(" Robin@Example.test ")
        .await
        .unwrap()
        .expect("found by address");
    assert_eq!(by_address.id, robin.account.id);
    let id_text = robin
        .account
        .id
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let by_id = harness.service.find_account(&id_text).await.unwrap();
    assert_eq!(by_id.map(|account| account.id), Some(robin.account.id));
    for query in ["robin", "robin@example", "rob*", "", "0000"] {
        assert!(
            harness.service.find_account(query).await.unwrap().is_none(),
            "{query}"
        );
    }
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
    harness.clock.advance_ms(31 * 24 * 60 * MINUTE_MS);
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

/// The closure scenarios, for stores that also model the campaign owner's participant
/// (`fakes::CampaignSeeding`).
#[macro_export]
macro_rules! closure_contract_tests {
    ($make:path) => {
        $crate::store_contract_tests!(@each $make;
            closing_is_blocked_while_the_account_owns_or_hosts_an_active_campaign,
            closing_schedules_archived_deletions_cancels_proposals_and_reopening_undoes_them,
            a_completed_closure_leaves_campaigns_and_new_blockers_keep_the_account_closing
        );
    };
}

/// Generates one `#[test]` per contract scenario for the fixture `$make` (an async function
/// returning a `contract::Fixture`).
#[macro_export]
macro_rules! store_contract_tests {
    ($make:path) => {
        $crate::store_contract_tests!(@each $make;
            signup_verify_login_and_logout_work_end_to_end,
            a_double_submitted_signup_creates_one_account_and_one_message,
            signing_up_with_a_registered_address_looks_the_same_and_warns_its_owner,
            a_password_change_signs_out_other_devices_and_rotates_this_one,
            a_reset_link_works_once_within_fifteen_minutes_and_signs_out_everywhere,
            a_reset_for_an_unknown_address_sends_nothing,
            an_email_change_needs_both_addresses_to_confirm,
            the_old_address_can_cancel_an_email_change,
            signing_out_other_devices_keeps_this_one,
            one_account_cannot_revoke_or_see_another_accounts_sessions,
            closing_an_account_signs_out_and_logging_in_within_the_window_reopens_it,
            a_suspended_account_is_signed_out_and_cannot_sign_in_until_unsuspended,
            a_deleted_suspended_account_leaves_a_record_that_flags_a_new_sign_up,
            a_suspension_record_that_goes_takes_its_open_sign_up_flag,
            staff_reverse_pins_refuse_a_superseded_state,
            retention_deletes_a_closed_accounts_personal_data_after_the_window,
            a_provider_identity_links_once_per_account_and_provider_even_when_linked_at_once,
            an_export_holds_the_account_and_its_security_history_and_no_secrets,
            provider_signup_verify_login_and_logout_work_end_to_end,
            a_registered_address_signs_up_like_a_new_one_and_warns_its_owner_at_the_provider,
            a_wrong_password_and_an_unknown_address_look_alike_at_the_provider,
            a_provider_that_requires_its_own_verification_is_a_refused_sign_in_like_any_other,
            a_provider_that_does_not_require_verification_signs_an_unverified_person_in,
            a_provider_reset_works_once_and_signs_out_everywhere,
            a_provider_reset_for_an_unknown_address_sends_nothing,
            a_leftover_provider_user_is_replaced_and_a_verified_one_is_not,
            a_provider_outage_is_unavailable_and_a_lost_sign_up_answer_is_unknown,
            the_provider_checks_the_password_for_sensitive_actions_and_closing_deletes_its_user,
            password_and_email_changes_are_not_offered_while_the_provider_holds_them,
            an_operator_lookup_finds_an_account_by_exact_address_or_id_only,
        verifying_replaces_the_sign_up_password_issues_a_session_and_revokes_earlier_sessions,
            verifying_at_the_provider_replaces_its_password_and_a_refused_password_leaves_the_link,
            a_login_after_the_closing_window_does_not_reopen_the_account,
            a_login_that_read_the_clock_in_the_window_cannot_reopen_a_completing_account,
            closing_needs_a_fresh_proof_within_five_minutes,
            two_sign_ins_for_an_address_run_at_once_and_a_third_waits,
            a_data_check_holding_the_last_password_attempt_keeps_it_until_it_ends,
            a_sign_in_holding_the_last_password_attempt_keeps_it_until_it_ends,
            a_pass_closes_out_a_bounded_batch_and_the_next_pass_continues,
            a_provider_failure_keeps_one_account_and_the_pass_goes_on,
            provider_sign_up_takes_the_same_time_for_a_new_and_a_registered_address,
            local_passwords_are_refused_on_a_public_https_origin_unless_a_dev_flag_says_otherwise,
            a_second_provider_user_with_the_same_address_cannot_take_over_a_linked_account,
            a_slow_provider_reset_does_not_hold_up_the_mail_behind_it
        );
    };
    (@each $make:path; $($scenario:ident),+) => {
        $(
            #[test]
            fn $scenario() {
                let runtime = ::tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("test runtime");
                runtime.block_on(async {
                    let fixture = $make().await;
                    $crate::contract::$scenario(
                        $crate::contract::Fixture::store(&fixture),
                    )
                    .await;
                    $crate::contract::Fixture::finish(fixture).await;
                });
            }
        )+
    };
}

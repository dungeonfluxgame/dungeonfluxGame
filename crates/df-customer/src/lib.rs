//! Customer accounts: signup, email verification, login and sessions, password change and
//! reset, email change, profile, data export and closure (planning/account-service-research.md).
//! The credentials live either in the account store (development and self-hosting) or at an
//! identity provider (`IdentitySource`; hosted production).
//!
//! Owns the account rules' native side: hashing, tokens, throttles, mail and retention. It does
//! not own storage (the `AccountStore` port, implemented in `df-persistence`), HTTP (`df-portal`)
//! or any game state; it never runs on the game owner thread. Store and mail failures are typed
//! `ServiceError`s; an uncertain mutation is `Unknown`, never reported as failed or done.
#![forbid(unsafe_code)]
#![cfg(not(target_arch = "wasm32"))]

mod access;
mod clock;
mod closure;
mod common_passwords;
mod credentials;
mod dev_outbox;
mod email;
mod export;
mod hosts;
mod lifecycle;
mod mail_worker;
mod oauth;
mod oauth_provider;
mod oauth_store;
pub mod operator_contract;
pub mod operator_ports;
mod operators;
mod password_hashing;
mod ports;
mod provider;
mod provider_flows;
mod records;
mod reset_authority;
mod retention;
pub mod seal;
mod service;
pub mod staff;
pub mod staff_actions;
mod staff_effects;
mod throttle;
mod tokens;
pub mod totp;
mod tunables;

#[cfg(any(test, feature = "test-fakes"))]
pub mod fakes;

#[cfg(any(test, feature = "test-fakes"))]
pub mod contract;

#[cfg(test)]
mod staff_tests;

#[cfg(any(test, feature = "test-fakes"))]
pub mod oauth_contract;

#[cfg(any(test, feature = "test-fakes"))]
pub mod tenant_contract;

pub use access::{
    Authenticated, IssuedSession, LoginOutcome, ResendOutcome, SignupForm, SignupOutcome,
    SignupRefusal, VerifyEmailOutcome, VerifyWithPasswordOutcome,
};
#[cfg(any(test, feature = "test-fakes"))]
pub use clock::FakeClock;
pub use clock::{Clock, SystemClock};
pub use closure::{
    BlockReason, BlockingCampaign, CloseOutcome, ClosureCheck, CompletionOutcome, LeaveChunk,
    OwnedArchivedCampaign, ScheduledDeletion,
};
pub use common_passwords::{BuiltInCommonPasswords, CommonPasswords};
pub use credentials::{
    EmailChangeResult, EmailConfirmResult, PasswordChangeResult, ResetConfirmOutcome,
    ResetRequestOutcome,
};
pub use dev_outbox::{DevOutbox, MAXIMUM_OUTBOX_MESSAGES, OutboxEntry};
pub use df_auth::password_policy::PasswordRefusal;
pub use email::{LinkStyle, MailPurpose, Message, MessageBuilder, utc_date};
pub use export::{
    DataProofResult, DataQuota, ExportBudget, ExportCampaignExcerpt, ExportCharacter,
    ExportDirection, ExportExcerptEntry, ExportGeneratedMedia, ExportJson, ExportPage,
    ExportPageRequest, ExportQuantity, ExportSections, ExportUpload, ExportUsageLine,
    MAXIMUM_RECORD_TEXT_BYTES, MAXIMUM_SECTION_RECORDS, SectionError, VerifiedDataProof,
};
pub use hosts::{
    HOSTS_SCHEMA, HexId, HostConfig, HostsRefusal, MailIdentity, OriginRefusal, PublicOrigin,
};
pub use lifecycle::{
    CLOSURE_REAUTHENTICATION_MS, CloseResult, EXPORT_SECTIONS, ExportResult, ProfileResult,
    RECENT_SIGN_IN_MS, Reauthentication, SecurityOverview,
};
pub use oauth::{OAuthOutcome, OAuthStart, OAuthStartForm};
pub use oauth_provider::{
    OAuthAuthorize, OAuthCall, OAuthExchange, OAuthFailure, OAuthIdentity, OAuthProvider,
    OAuthSecret, pkce_challenge,
};
pub use oauth_store::{
    GoogleResolution, GoogleResolved, GoogleSession, GoogleStore, GoogleStoreCall, OAuthAttempt,
    OAuthIntent, OAuthRefusal,
};
pub use operator_ports::OperatorStore;
pub use operators::OperatorService;
pub use password_hashing::HashingParameters;
#[cfg(any(test, feature = "test-fakes"))]
pub use password_hashing::VerifierGate;
pub use ports::{
    AccountStore, EmailError, EmailSender, MoneyHold, ResetPolicy, StoreError, StoreResult,
};
pub use provider::{
    Authentication, CallerContext, CreateUser, IdentityFailure, IdentityProvider,
    IdentityProviderKind, IdentitySource, ProviderUser, ResetFinish, ResetStart, SetPassword,
};
pub use records::{
    AccountEvent, AccountRecord, AccountStatus, AccountsSummary, ConfirmChangeOutcome,
    CreateOutcome, DeviceLabel, DisplayName, DisplayNameRefusal, EmailAddress, EmailChangeDecision,
    EmailChangeOutcome, EmailChangeRequest, EmailRefusal, EventKind, IDENTITY_CLAIM_LEASE_MS,
    IdentityDeletion, LinkOutcome, NewAccount, NewIdentityAccount, NewSession, NewToken,
    OperationClaim, OperationKey, OperationNamespace, PasswordChange, PasswordChangeOutcome,
    PurgeCounts, ReceiptOutcome, RecentAccount, ResetOutcome, ResetSnapshot, RetentionCutoffs,
    RevokeReason, RevokeScope, SessionRecord, SessionSummary, SignupFlag, SuspendOutcome,
    Suspension, SuspensionRecord, TokenPurpose, UnsuspendOutcome, VerificationTarget,
    VerifyOutcome,
};
pub use service::{
    Client, CustomerConfig, CustomerService, ServiceError, ServiceTasks, StartError,
};
pub use staff_effects::{StaffDeletion, StaffLink, StaffResend};
pub use throttle::ThrottleScope;
pub use tokens::{CsrfSecret, EmailGrantKey, PasswordHash, SecretToken, TokenDigest};
pub use tunables::{PORTAL_SCHEMA, Tunables};

#[cfg(test)]
mod memory_contract {
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    use crate::{
        AccountStore, BuiltInCommonPasswords, CustomerConfig, CustomerService, EventKind,
        HashingParameters, HostConfig, IdentitySource, LoginOutcome, SignupForm, SignupOutcome,
        Tunables,
        clock::FakeClock,
        contract::{Fixture, START_MS, client},
        fakes::{FakeIdentityProvider, MemoryAccountStore, RecordingMail},
    };

    struct MemoryFixture(MemoryAccountStore);

    impl Fixture for MemoryFixture {
        type Store = MemoryAccountStore;

        fn store(&self) -> MemoryAccountStore {
            self.0.clone()
        }

        async fn finish(self) {}
    }

    async fn memory_fixture() -> MemoryFixture {
        MemoryFixture(MemoryAccountStore::default())
    }

    crate::store_contract_tests!(memory_fixture);
    crate::closure_contract_tests!(memory_fixture);

    #[test]
    fn mistyped_password_refusals_finish_near_the_short_floor_for_known_and_unknown_addresses() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test runtime");
        runtime.block_on(async {
            for identity in [
                IdentitySource::local_passwords(),
                IdentitySource::provider(FakeIdentityProvider::default()),
            ] {
                let store = MemoryAccountStore::default();
                let clock = FakeClock::at(START_MS);
                let mail = RecordingMail::default();
                let floor = Duration::from_millis(750);
                let mut tunables = Tunables::default();
                tunables.sign_in_failure_floor = floor;
                let (service, _tasks) = CustomerService::start(
                    CustomerConfig {
                        hosts: HostConfig::local("http://127.0.0.1:8099").expect("hosts"),
                        identity,
                        tunables,
                        hashing: HashingParameters::TEST,
                        maximum_concurrent_hashes: 2,
                        hash_permit_wait: Duration::from_secs(5),
                        provider_signup_floor: floor,
                        dev_allow_local_passwords_on_https: false,
                    },
                    store.clone(),
                    mail,
                    Arc::new(clock),
                    Arc::new(BuiltInCommonPasswords),
                )
                .await
                .expect("service starts");
                let operation = service.new_operation().expect("operation");
                assert_eq!(
                    service
                        .signup(
                            SignupForm {
                                email: "known@example.test",
                                password: "lantern under the old mill",
                                operation,
                                adult_attested: true,
                                terms_version: service.current_terms_version().to_owned(),
                            },
                            client(1),
                        )
                        .await
                        .expect("signup"),
                    SignupOutcome::CheckYourEmail
                );
                store.set_event_write_delay(Duration::from_millis(1_200));

                let known_started = Instant::now();
                let known = service
                    .login("known@example.test", "wrong password", client(2))
                    .await
                    .expect("known failure");
                let known_elapsed = known_started.elapsed();
                let unknown_started = Instant::now();
                let unknown = service
                    .login("unknown@example.test", "wrong password", client(3))
                    .await
                    .expect("unknown failure");
                let unknown_elapsed = unknown_started.elapsed();

                assert!(matches!(known, LoginOutcome::Refused));
                assert!(matches!(unknown, LoginOutcome::Refused));
                let maximum_response = floor + Duration::from_millis(250);
                assert!(known_elapsed <= maximum_response, "known={known_elapsed:?}");
                assert!(
                    unknown_elapsed <= maximum_response,
                    "unknown={unknown_elapsed:?}"
                );
                assert!(known_elapsed < Duration::from_secs(2));
                assert!(unknown_elapsed < Duration::from_secs(2));
                assert!(
                    known_elapsed.abs_diff(unknown_elapsed) <= Duration::from_millis(100),
                    "known={known_elapsed:?}, unknown={unknown_elapsed:?}"
                );
                tokio::time::timeout(Duration::from_secs(3), async {
                    loop {
                        let account = store
                            .account_by_email("known@example.test")
                            .await
                            .expect("account lookup")
                            .expect("known account");
                        let events = store.events(account.id, 10).await.expect("events");
                        if events
                            .iter()
                            .any(|event| event.kind == EventKind::LoginRefused)
                        {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("owned worker records the known account refusal");
            }
        });
    }

    /// Two provider users with the same verified address sign in together, each past every check
    /// and held at the instant before it links; only one may take the account.
    #[tokio::test]
    async fn two_provider_sign_ins_held_before_linking_cannot_both_take_one_account() {
        let store = MemoryAccountStore::default().with_link_barrier(2);
        let plain = crate::contract::Harness::start(store.clone()).await;
        let (_, _) = plain.verified_account("robin@example.test").await;
        let sessions_before = store.stored_session_digests().len();
        let (harness, provider) = crate::contract::provider_harness(store.clone()).await;
        provider.add_user("robin@example.test", "the first long password", true);
        provider.add_user("robin@example.test", "the second long password", true);
        let (first, second) = tokio::join!(
            harness
                .service
                .login("robin@example.test", "the first long password", client(1)),
            harness
                .service
                .login("robin@example.test", "the second long password", client(2)),
        );
        let outcomes = [first.unwrap(), second.unwrap()];
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, LoginOutcome::SignedIn(_)))
                .count(),
            1,
            "exactly one sign-in wins the account"
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, LoginOutcome::Refused))
                .count(),
            1
        );
        assert_eq!(store.stored_session_digests().len(), sessions_before + 1);
        let account = store
            .account_by_email("robin@example.test")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(store.identities_of(account.id).await.unwrap().len(), 1);
    }

    #[test]
    fn signup_requires_current_terms_and_adult_attestation() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        runtime.block_on(async {
            let store = MemoryAccountStore::default();
            let harness = crate::contract::Harness::start(store.clone()).await;
            let operation = harness.service.new_operation().expect("operation");
            let missing_adult = harness
                .service
                .signup(
                    SignupForm {
                        email: "first@example.test",
                        password: "lantern under the old mill",
                        operation,
                        adult_attested: false,
                        terms_version: harness.service.current_terms_version().to_owned(),
                    },
                    client(1),
                )
                .await
                .expect("missing adult attestation");
            assert_eq!(
                missing_adult,
                SignupOutcome::Refused(crate::SignupRefusal::AdultAttestationRequired)
            );
            let outdated = harness
                .service
                .signup(
                    SignupForm {
                        email: "second@example.test",
                        password: "lantern under the old mill",
                        operation: harness.service.new_operation().expect("operation"),
                        adult_attested: true,
                        terms_version: "terms-old".to_owned(),
                    },
                    client(1),
                )
                .await
                .expect("outdated terms");
            assert_eq!(
                outdated,
                SignupOutcome::Refused(crate::SignupRefusal::TermsVersionChanged)
            );
            assert_eq!(
                harness.service.dev_summary().await.expect("summary").active,
                0
            );
        });
    }

    #[tokio::test]
    async fn suspended_and_closing_accounts_cannot_verify_confirm_email_or_mint_sessions() {
        use df_types::{AccountId, OperationId, WebSessionId};

        use crate::{
            AccountEvent, CsrfSecret, DeviceLabel, EmailAddress, EmailChangeDecision,
            EmailChangeResult, EmailConfirmResult, GoogleResolution, GoogleResolved, GoogleSession,
            GoogleStore, MailPurpose, NewSession, NewToken, OAuthIntent, SecretToken, StoreError,
            TokenPurpose, VerifyOutcome, VerifyWithPasswordOutcome,
            contract::{NEW_PASSWORD, PASSWORD},
        };

        let store = MemoryAccountStore::default();
        let harness = crate::contract::Harness::start(store.clone()).await;
        let (staff, _) = harness.verified_account("staff@example.test").await;

        // 1. Unverified account suspended before verification: pending token is revoked and
        //    verify_email_and_set_password refuses without verifying or minting a session.
        let before = harness.mail.messages().len();
        assert_eq!(
            harness.sign_up("unverified@example.test").await,
            SignupOutcome::CheckYourEmail
        );
        harness.mail.wait_for(before + 1).await;
        let verify_token = harness
            .mail
            .last_token("unverified@example.test", MailPurpose::VerifyEmail)
            .expect("verify token");
        let unverified = store
            .account_by_email("unverified@example.test")
            .await
            .expect("read")
            .expect("account");
        let suspend_op = OperationId::from_bytes(&[0x31; 16]).expect("op");
        harness
            .service
            .staff_suspend(unverified.id, suspend_op, staff.account.id, None)
            .await
            .expect("suspended");
        let verify_result = harness
            .service
            .verify_email_and_set_password(&verify_token, NEW_PASSWORD, NEW_PASSWORD, client(2))
            .await
            .expect("checked");
        assert!(matches!(
            verify_result,
            VerifyWithPasswordOutcome::InvalidLink
        ));
        assert!(
            !store
                .account(unverified.id)
                .await
                .expect("read")
                .expect("account")
                .is_verified
        );
        // Even with a fresh unconsumed token inserted directly in the store, verification_target,
        // verify_email, and create_session all refuse a suspended account.
        let fresh = SecretToken::generate().expect("token");
        store
            .issue_token(NewToken {
                id: [0x41; 16],
                digest: fresh.digest(),
                account: unverified.id,
                purpose: TokenPurpose::VerifyEmail,
                email_change: None,
                credential_generation: unverified.credential_generation,
                created_at_ms: START_MS,
                expires_at_ms: START_MS + 3_600_000,
                attempt_limit: 5,
            })
            .await
            .expect("issued");
        assert!(
            store
                .verification_target(fresh.digest(), START_MS)
                .await
                .expect("target")
                .is_none()
        );
        assert_eq!(
            store
                .verify_email(fresh.digest(), START_MS, None)
                .await
                .expect("verify"),
            VerifyOutcome::Invalid
        );
        let session_digest = SecretToken::generate().expect("session token").digest();
        let suspended_session = store
            .create_session(
                NewSession {
                    id: WebSessionId::from_bytes(&[0x51; 16]).expect("sid"),
                    digest: session_digest,
                    account: unverified.id,
                    credential_generation: unverified.credential_generation,
                    created_at_ms: START_MS,
                    absolute_expires_at_ms: START_MS + 3_600_000,
                    csrf_secret: CsrfSecret::from_bytes([0x61; 32]),
                    device: DeviceLabel::Desktop,
                },
                None,
            )
            .await;
        assert_eq!(suspended_session, Err(StoreError::Unavailable));
        assert!(
            store
                .session_by_digest(session_digest)
                .await
                .expect("read")
                .is_none()
        );

        // 2. Verified account with an open email change: suspension revokes the change and tokens.
        let (robin, _) = harness.verified_account("robin@example.test").await;
        let mail_before = harness.mail.messages().len();
        let requested = harness
            .service
            .request_email_change(&robin, PASSWORD, "robin2@example.test", harness.operation())
            .await
            .expect("requested");
        assert_eq!(requested, EmailChangeResult::ConfirmationSent);
        harness.mail.wait_for(mail_before + 2).await;
        let old_tok = harness
            .mail
            .last_token("robin@example.test", MailPurpose::EmailChangeOld)
            .expect("old token");
        let new_tok = harness
            .mail
            .last_token("robin2@example.test", MailPurpose::EmailChangeNew)
            .expect("new token");
        harness
            .service
            .staff_suspend(
                robin.account.id,
                OperationId::from_bytes(&[0x32; 16]).expect("op"),
                staff.account.id,
                None,
            )
            .await
            .expect("suspended");
        for tok in [&old_tok, &new_tok] {
            let outcome = harness
                .service
                .confirm_email_change(tok, EmailChangeDecision::Confirm, client(3))
                .await
                .expect("checked");
            assert_eq!(outcome, EmailConfirmResult::InvalidLink);
        }
        assert_eq!(
            store
                .account(robin.account.id)
                .await
                .expect("read")
                .expect("account")
                .email
                .expect("email")
                .normalized(),
            "robin@example.test"
        );

        // 3. Closing account: open email change, verification, and session creation are refused.
        let (closing_user, _) = harness.verified_account("closing@example.test").await;
        let mail_before = harness.mail.messages().len();
        assert_eq!(
            harness
                .service
                .request_email_change(
                    &closing_user,
                    PASSWORD,
                    "closing2@example.test",
                    harness.operation(),
                )
                .await
                .expect("requested"),
            EmailChangeResult::ConfirmationSent
        );
        harness.mail.wait_for(mail_before + 2).await;
        let close_new_tok = harness
            .mail
            .last_token("closing2@example.test", MailPurpose::EmailChangeNew)
            .expect("new token");
        store
            .close_account(
                closing_user.account.id,
                START_MS,
                START_MS + 86_400_000,
                None,
            )
            .await
            .expect("closed");
        assert_eq!(
            harness
                .service
                .confirm_email_change(&close_new_tok, EmailChangeDecision::Confirm, client(4))
                .await
                .expect("checked"),
            EmailConfirmResult::InvalidLink
        );
        let closing_session = store
            .create_session(
                NewSession {
                    id: WebSessionId::from_bytes(&[0x52; 16]).expect("sid"),
                    digest: SecretToken::generate().expect("tok").digest(),
                    account: closing_user.account.id,
                    credential_generation: closing_user.account.credential_generation,
                    created_at_ms: START_MS,
                    absolute_expires_at_ms: START_MS + 3_600_000,
                    csrf_secret: CsrfSecret::from_bytes([0x62; 32]),
                    device: DeviceLabel::Desktop,
                },
                None,
            )
            .await;
        assert_eq!(closing_session, Err(StoreError::Unavailable));

        // 4. R5-29: create_google_session refuses a suspended Google-linked account.
        let google_account = AccountId::from_bytes(&[0x77; 16]).expect("account");
        let resolved = store
            .resolve(GoogleResolution {
                subject: "google-sub-77".to_owned(),
                email: EmailAddress::parse("google77@example.test").expect("email"),
                intent: OAuthIntent::SignUp,
                account: None,
                credential_generation: None,
                originating_session: None,
                idle_before_ms: START_MS,
                new_account: google_account,
                terms_version: Some("terms-2026-10".to_owned()),
                accepted_at_ms: START_MS,
                now_ms: START_MS,
            })
            .await
            .expect("resolved");
        let created = match resolved {
            GoogleResolved::Created(record) => record,
            _ => panic!("expected GoogleResolved::Created"),
        };
        harness
            .service
            .staff_suspend(
                created.id,
                OperationId::from_bytes(&[0x33; 16]).expect("op"),
                staff.account.id,
                None,
            )
            .await
            .expect("suspended");
        let google_created = store
            .create_google_session(GoogleSession {
                session: NewSession {
                    id: WebSessionId::from_bytes(&[0x53; 16]).expect("sid"),
                    digest: SecretToken::generate().expect("tok").digest(),
                    account: created.id,
                    credential_generation: created.credential_generation,
                    created_at_ms: START_MS,
                    absolute_expires_at_ms: START_MS + 3_600_000,
                    csrf_secret: CsrfSecret::from_bytes([0x63; 32]),
                    device: DeviceLabel::Desktop,
                },
                subject: "google-sub-77".to_owned(),
                reauthentication_expires_at_ms: None,
                originating_session: None,
                idle_before_ms: START_MS,
                event: AccountEvent {
                    kind: EventKind::LoggedIn,
                    at_ms: START_MS,
                    device: DeviceLabel::Desktop,
                },
            })
            .await
            .expect("checked");
        assert!(!google_created);
    }
}

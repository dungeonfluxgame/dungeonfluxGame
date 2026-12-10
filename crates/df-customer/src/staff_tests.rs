//! Staff two-step and role grants over the in-memory fakes (`planning/staff-access.md` section 10).

use std::sync::Arc;

use df_types::{AccountId, WebSessionId};

use crate::fakes::{MemoryAccountStore, MemoryOperatorStore};
use crate::operator_contract::{
    OperatorCapability, OperatorError, OperatorMfaState, OperatorReason, STAFF_PROOF_IDLE_MS,
    STAFF_RECENT_SIGN_IN_MS, StaffRoles, StaffRolesError,
};
use crate::operator_ports::OperatorStore;
use crate::seal::SealKeys;
use crate::staff::StaffCaller;
use crate::totp::{TOTP_STEP_SECONDS, TotpSecret};
use crate::{
    AccountStore, CreateOutcome, EmailAddress, FakeClock, IdentityProviderKind, NewIdentityAccount,
    OperatorService, SecretToken,
};

const NOW_MS: u64 = 1_790_000_000_000;
const STEP_MS: u64 = TOTP_STEP_SECONDS * 1_000;

struct Fixture {
    accounts: MemoryAccountStore,
    store: MemoryOperatorStore,
    clock: FakeClock,
    service: OperatorService<MemoryAccountStore, MemoryOperatorStore>,
}

/// The shipped roles file.
fn roles() -> StaffRoles {
    StaffRoles::parse(include_str!("../../../content/staff-roles.json")).expect("roles file")
}

fn role(name: &str) -> crate::operator_contract::OperatorCapabilities {
    roles().capabilities(name).expect("role").clone()
}

fn reason(text: &str) -> OperatorReason {
    OperatorReason::parse(text).expect("reason")
}

fn session(byte: u8) -> WebSessionId {
    WebSessionId::from_bytes(&[byte; 16]).expect("session")
}

impl Fixture {
    fn new() -> Self {
        let accounts = MemoryAccountStore::default();
        let store = MemoryOperatorStore::new(accounts.clone());
        let clock = FakeClock::at(NOW_MS);
        let service =
            OperatorService::new(accounts.clone(), store.clone(), Arc::new(clock.clone()))
                .with_sealer(Arc::new(SealKeys::for_tests()));
        Self {
            accounts,
            store,
            clock,
            service,
        }
    }

    async fn account(&self, byte: u8) -> AccountId {
        let id = AccountId::from_bytes(&[byte; 16]).expect("account");
        let created = self
            .accounts
            .create_identity_account(NewIdentityAccount {
                id,
                email: EmailAddress::parse(&format!("staff{byte}@example.test")).expect("email"),
                is_verified: true,
                provider: IdentityProviderKind::Fake,
                subject: format!("staff-{byte}"),
                created_at_ms: NOW_MS,
                adult_attested_at: Some(NOW_MS),
                terms_version: Some("test".to_owned()),
                terms_accepted_at: Some(NOW_MS),
                verification: None,
            })
            .await
            .expect("created");
        assert_eq!(created, CreateOutcome::Created);
        id
    }

    async fn generation(&self, account: AccountId) -> u64 {
        self.accounts
            .account(account)
            .await
            .expect("read")
            .expect("account")
            .credential_generation
    }

    async fn caller(&self, account: AccountId, session_byte: u8) -> StaffCaller {
        StaffCaller {
            account,
            session: session(session_byte),
            signed_in_at_ms: self.clock_now(),
            credential_generation: self.generation(account).await,
        }
    }

    fn clock_now(&self) -> u64 {
        use crate::Clock;
        self.clock.now_ms()
    }

    /// Enrols `account` through the link and returns its secret.
    async fn enrol(&self, account: AccountId) -> TotpSecret {
        let token = self
            .service
            .begin_enrolment(account, reason("new support hire"))
            .await
            .expect("begun");
        let caller = self.caller(account, 1).await;
        let shown = self
            .service
            .reveal_enrolment(&token, caller, "s***@e***.test")
            .await
            .expect("revealed");
        let secret = TotpSecret::from_base32(&shown.base32).expect("base32");
        self.service
            .confirm_enrolment(&token, caller, &secret.code_at(self.clock_now()))
            .await
            .expect("confirmed");
        // The confirming code used up this step: the next code is a step later.
        self.clock.advance_ms(STEP_MS);
        secret
    }
}

#[tokio::test]
async fn a_staff_member_enrols_is_granted_a_role_and_proves_each_session() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    // A grant needs a confirmed authenticator first.
    assert_eq!(
        fixture
            .service
            .grant_capabilities(account, role("support"), 30, reason("hire"))
            .await
            .err(),
        Some(OperatorError::ConfirmedMfaRequired)
    );
    let secret = fixture.enrol(account).await;
    fixture
        .service
        .grant_capabilities(account, role("support"), 30, reason("hire"))
        .await
        .expect("granted");
    let caller = fixture.caller(account, 1).await;
    // No proof yet: the session can do nothing.
    assert!(
        fixture
            .service
            .session_grant(caller)
            .await
            .expect("read")
            .is_none()
    );
    let code = secret.code_at(fixture.clock_now());
    fixture
        .service
        .prove_session(caller, &code)
        .await
        .expect("proved");
    let (grant, _) = fixture
        .service
        .session_grant(caller)
        .await
        .expect("read")
        .expect("live");
    assert!(
        grant
            .capabilities
            .contains(OperatorCapability::GoodwillCredit)
    );
    assert!(!grant.capabilities.contains(OperatorCapability::Refund));
    // The same code is never accepted twice, even for another session.
    let other = fixture.caller(account, 2).await;
    assert_eq!(
        fixture.service.prove_session(other, &code).await.err(),
        Some(OperatorError::CodeRefused)
    );
    // Another session needs its own second step.
    assert!(
        fixture
            .service
            .session_grant(other)
            .await
            .expect("read")
            .is_none()
    );
}

#[tokio::test]
async fn an_older_link_never_reveals_a_newer_secret_and_needs_a_recent_sign_in() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    let first = fixture
        .service
        .begin_enrolment(account, reason("hire"))
        .await
        .expect("begun");
    let second = fixture
        .service
        .begin_enrolment(account, reason("lost the first email"))
        .await
        .expect("begun again");
    let caller = fixture.caller(account, 1).await;
    assert_eq!(
        fixture
            .service
            .reveal_enrolment(&first, caller, "label")
            .await
            .err(),
        Some(OperatorError::NotFound)
    );
    assert!(
        fixture
            .service
            .reveal_enrolment(&second, caller, "label")
            .await
            .is_ok()
    );
    // Shown again until confirmed (a reload), but only to a recent sign-in.
    assert!(
        fixture
            .service
            .reveal_enrolment(&second, caller, "label")
            .await
            .is_ok()
    );
    let stale = StaffCaller {
        signed_in_at_ms: fixture.clock_now() - STAFF_RECENT_SIGN_IN_MS - 1,
        ..caller
    };
    assert_eq!(
        fixture
            .service
            .reveal_enrolment(&second, stale, "label")
            .await
            .err(),
        Some(OperatorError::SignInTooOld)
    );
    // Another account's session cannot use the link.
    let stranger = fixture.account(2).await;
    let stranger = fixture.caller(stranger, 3).await;
    assert_eq!(
        fixture
            .service
            .reveal_enrolment(&second, stranger, "label")
            .await
            .err(),
        Some(OperatorError::NotFound)
    );
    // An unknown token is the same answer.
    let unknown = SecretToken::generate().expect("token");
    assert_eq!(
        fixture
            .service
            .reveal_enrolment(&unknown, caller, "label")
            .await
            .err(),
        Some(OperatorError::NotFound)
    );
}

#[tokio::test]
async fn a_password_change_ends_staff_access_until_reset_and_re_enrolment() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    let secret = fixture.enrol(account).await;
    fixture
        .service
        .grant_capabilities(account, role("billing"), 30, reason("finance hire"))
        .await
        .expect("granted");
    let caller = fixture.caller(account, 1).await;
    fixture
        .service
        .prove_session(caller, &secret.code_at(fixture.clock_now()))
        .await
        .expect("proved");
    fixture.accounts.bump_credential_generation(account);
    let after = fixture.caller(account, 1).await;
    assert!(
        fixture
            .service
            .session_grant(after)
            .await
            .expect("read")
            .is_none()
    );
    fixture.clock.advance_ms(STEP_MS);
    assert_eq!(
        fixture
            .service
            .prove_session(after, &secret.code_at(fixture.clock_now()))
            .await
            .err(),
        Some(OperatorError::ConfirmedMfaRequired)
    );
    // A stale active row does not block a new enrolment; reset first ends the old grants too.
    fixture
        .service
        .reset_enrolment(account, reason("password changed"))
        .await
        .expect("reset");
    let renewed = fixture.enrol(account).await;
    // The old grant belonged to the old authenticator: a new grant is needed.
    assert_eq!(
        fixture
            .service
            .prove_session(after, &renewed.code_at(fixture.clock_now()))
            .await
            .err(),
        Some(OperatorError::NoSingleGrant)
    );
}

async fn prove(
    fixture: &Fixture,
    secret: &TotpSecret,
    caller: StaffCaller,
) -> Result<crate::operator_contract::OperatorSessionBasis, OperatorError> {
    let code = secret.code_at(fixture.clock_now());
    fixture.service.prove_session(caller, &code).await
}

#[tokio::test]
async fn a_new_grant_revoke_or_idle_time_ends_the_second_step() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    let secret = fixture.enrol(account).await;
    fixture
        .service
        .grant_capabilities(account, role("support"), 30, reason("hire"))
        .await
        .expect("granted");
    let caller = fixture.caller(account, 1).await;
    prove(&fixture, &secret, caller).await.expect("proved");
    // A new grant (one current grant per person) needs a new second step.
    fixture
        .service
        .grant_capabilities(account, role("billing"), 30, reason("moved to billing"))
        .await
        .expect("granted");
    assert!(
        fixture
            .service
            .session_grant(caller)
            .await
            .expect("read")
            .is_none()
    );
    fixture.clock.advance_ms(STEP_MS);
    prove(&fixture, &secret, caller)
        .await
        .expect("proved again");
    // Idle past 15 minutes ends it.
    fixture.clock.advance_ms(STAFF_PROOF_IDLE_MS);
    assert!(
        fixture
            .service
            .session_grant(caller)
            .await
            .expect("read")
            .is_none()
    );
    fixture.clock.advance_ms(STEP_MS);
    prove(&fixture, &secret, caller)
        .await
        .expect("proved after idle");
    // Revoking every grant ends it.
    assert_eq!(
        fixture.service.revoke_all(account, reason("left")).await,
        Ok(1)
    );
    assert!(
        fixture
            .service
            .session_grant(caller)
            .await
            .expect("read")
            .is_none()
    );
}

#[tokio::test]
async fn refused_codes_wait_after_five_and_lock_after_twenty_in_a_day() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    fixture.enrol(account).await;
    fixture
        .service
        .grant_capabilities(account, role("support"), 30, reason("hire"))
        .await
        .expect("granted");
    let caller = fixture.caller(account, 1).await;
    let mut seen = Vec::new();
    for _ in 0..20 {
        let answer = fixture.service.prove_session(caller, "000000").await.err();
        seen.push(answer);
        if answer == Some(OperatorError::Throttled) {
            // Wait out the short window and keep failing.
            fixture.clock.advance_ms(16 * 60 * 1_000);
        }
    }
    assert!(seen.contains(&Some(OperatorError::Throttled)));
    let mut answer = None;
    for _ in 0..10 {
        answer = fixture.service.prove_session(caller, "000000").await.err();
        if answer == Some(OperatorError::Locked) {
            break;
        }
        if answer == Some(OperatorError::Throttled) {
            fixture.clock.advance_ms(16 * 60 * 1_000);
        }
    }
    assert_eq!(answer, Some(OperatorError::Locked));
    // Locked means reset: the authenticator is revoked and the grant no longer counts.
    let mfa = fixture
        .store
        .staff_mfa(account)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(mfa.record.state, OperatorMfaState::Revoked);
}

#[tokio::test]
async fn the_staff_list_masks_emails_and_names_the_role() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    fixture.enrol(account).await;
    fixture
        .service
        .grant_capabilities(account, role("billing"), 30, reason("finance hire"))
        .await
        .expect("granted");
    let staff = fixture.service.staff().await.expect("list");
    let [member] = staff.as_slice() else {
        panic!("one member: {staff:?}");
    };
    assert_eq!(member.email, "s***@e***.test");
    assert_eq!(
        roles().matching(&member.grant.capabilities),
        Some("billing")
    );
    assert_eq!(member.mfa, Some(OperatorMfaState::Active));
}

#[tokio::test]
async fn without_seal_keys_staff_steps_are_unavailable() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    let off = OperatorService::new(
        fixture.accounts.clone(),
        fixture.store.clone(),
        Arc::new(fixture.clock.clone()),
    );
    assert_eq!(
        off.begin_enrolment(account, reason("hire")).await.err(),
        Some(OperatorError::Unavailable)
    );
    let caller = fixture.caller(account, 1).await;
    assert!(off.session_grant(caller).await.expect("read").is_none());
}

#[tokio::test]
async fn parallel_wrong_codes_are_checked_one_at_a_time_so_the_wait_holds() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    fixture.enrol(account).await;
    fixture
        .service
        .grant_capabilities(account, role("support"), 30, reason("hire"))
        .await
        .expect("granted");
    let caller = fixture.caller(account, 1).await;
    let guess = || fixture.service.prove_session(caller, "000000");
    let (a, b, c, d, e, f, g, h, i, j) = tokio::join!(
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
        guess()
    );
    let answers = [a, b, c, d, e, f, g, h, i, j];
    let refused = answers
        .iter()
        .filter(|answer| answer.as_ref().err() == Some(&OperatorError::CodeRefused))
        .count();
    let waiting = answers
        .iter()
        .filter(|answer| answer.as_ref().err() == Some(&OperatorError::Throttled))
        .count();
    assert_eq!((refused, waiting), (5, 5), "{answers:?}");
}

#[tokio::test]
async fn a_locked_account_recovers_after_reset_and_a_new_enrolment() {
    let fixture = Fixture::new();
    let account = fixture.account(1).await;
    fixture.enrol(account).await;
    fixture
        .service
        .grant_capabilities(account, role("support"), 30, reason("hire"))
        .await
        .expect("granted");
    let caller = fixture.caller(account, 1).await;
    let mut answer = None;
    for _ in 0..40 {
        answer = fixture.service.prove_session(caller, "000000").await.err();
        match answer {
            Some(OperatorError::Locked) => break,
            Some(OperatorError::Throttled) => fixture.clock.advance_ms(16 * 60 * 1_000),
            _ => {}
        }
    }
    assert_eq!(answer, Some(OperatorError::Locked));
    // The owner resets and sends a new link: the old refusals no longer count.
    fixture
        .service
        .reset_enrolment(account, reason("locked out"))
        .await
        .expect("reset");
    let secret = fixture.enrol(account).await;
    fixture
        .service
        .grant_capabilities(account, role("support"), 30, reason("restored"))
        .await
        .expect("granted again");
    let caller = fixture.caller(account, 1).await;
    fixture
        .service
        .prove_session(caller, &secret.code_at(fixture.clock_now()))
        .await
        .expect("proved after recovery");
}

#[test]
fn the_roles_file_is_checked() {
    let shipped = roles();
    assert_eq!(
        shipped.names().collect::<Vec<_>>(),
        ["admin", "billing", "support"]
    );
    assert_eq!(
        role("admin").as_slice().len(),
        OperatorCapability::ALL.len()
    );
    assert_eq!(
        StaffRoles::parse("not json"),
        Err(StaffRolesError::Malformed)
    );
    assert_eq!(
        StaffRoles::parse(r#"{"schema":2,"roles":{"a":["refund"]}}"#),
        Err(StaffRolesError::UnsupportedSchema)
    );
    assert_eq!(
        StaffRoles::parse(r#"{"schema":1,"roles":{}}"#),
        Err(StaffRolesError::Empty)
    );
    assert_eq!(
        StaffRoles::parse(r#"{"schema":1,"roles":{"Admin":["refund"]}}"#),
        Err(StaffRolesError::BadName("Admin".to_owned()))
    );
    assert_eq!(
        StaffRoles::parse(r#"{"schema":1,"roles":{"a":["ban_everyone"]}}"#),
        Err(StaffRolesError::UnknownCapability(
            "ban_everyone".to_owned()
        ))
    );
    assert_eq!(
        StaffRoles::parse(r#"{"schema":1,"roles":{"a":[]}}"#),
        Err(StaffRolesError::EmptyRole("a".to_owned()))
    );
    assert_eq!(
        StaffRoles::parse(r#"{"schema":1,"roles":{"a":["refund"]},"extra":1}"#),
        Err(StaffRolesError::Malformed)
    );
}

// ---- Staff actions (`planning/admin-controls.md` section 3).

mod actions {
    use df_types::OperationId;

    use super::*;
    use crate::operator_contract::{
        OperatorAuditAction, OperatorAuditOutcome, OperatorAuditTarget, OperatorTargetReference,
        STAFF_ACTION_PROOF_MS, STAFF_DESTRUCTIVE_PER_HOUR,
    };
    use crate::staff_actions::{
        ActionStart, ActionTicket, ConsoleAuditOutcome, StaffActionRequest,
    };

    fn operation(byte: u8) -> OperationId {
        OperationId::from_bytes(&[byte; 16]).expect("operation")
    }

    fn suspend(target: AccountId, operation: OperationId, why: &str) -> StaffActionRequest {
        StaffActionRequest {
            action: OperatorAuditAction::RestrictAccount,
            capability: OperatorCapability::AccountRestriction,
            target,
            operation,
            reason: reason(why),
            inputs: Vec::new(),
            reverses: None,
        }
    }

    /// An admin with a live second step, and the secret for later codes.
    async fn admin(fixture: &Fixture) -> (StaffCaller, TotpSecret) {
        let account = fixture.account(1).await;
        let secret = fixture.enrol(account).await;
        fixture
            .service
            .grant_capabilities(account, role("admin"), 30, reason("admin hire"))
            .await
            .expect("granted");
        let caller = fixture.caller(account, 1).await;
        fixture
            .service
            .prove_session(caller, &secret.code_at(fixture.clock_now()))
            .await
            .expect("proved");
        fixture.clock.advance_ms(STEP_MS);
        (caller, secret)
    }

    fn ready(start: ActionStart) -> ActionTicket {
        match start {
            ActionStart::Ready(ticket) => ticket,
            ActionStart::Replayed(record) => panic!("replayed: {record:?}"),
        }
    }

    #[tokio::test]
    async fn an_action_needs_a_fresh_code_and_a_retry_returns_the_first_outcome() {
        let fixture = Fixture::new();
        let (caller, secret) = admin(&fixture).await;
        let target = fixture.account(2).await;
        let request = suspend(target, operation(9), "abuse report 41");
        assert_eq!(
            fixture
                .service
                .begin_action(caller, request.clone(), Some("000000"))
                .await
                .err(),
            Some(OperatorError::CodeRefused)
        );
        let code = secret.code_at(fixture.clock_now());
        let ticket = ready(
            fixture
                .service
                .begin_action(caller, request.clone(), Some(&code))
                .await
                .expect("admitted"),
        );
        let first = fixture
            .service
            .finish_action(ticket, OperatorAuditOutcome::Applied)
            .await
            .expect("finished");
        // The retry needs no code and returns the first row.
        match fixture
            .service
            .begin_action(caller, request.clone(), None)
            .await
            .expect("replayed")
        {
            ActionStart::Replayed(record) => assert_eq!(record.id, first.id),
            ActionStart::Ready(_) => panic!("ran twice"),
        }
        // The same id with another reason is another request.
        assert_eq!(
            fixture
                .service
                .begin_action(caller, suspend(target, operation(9), "changed"), None)
                .await
                .err(),
            Some(OperatorError::PayloadConflict)
        );
        // The code is used up: the next action needs the next one.
        assert_eq!(
            fixture
                .service
                .begin_action(caller, suspend(target, operation(10), "again"), Some(&code))
                .await
                .err(),
            Some(OperatorError::CodeRefused)
        );
        let kept = fixture
            .store
            .reason(operation(9))
            .await
            .expect("read")
            .expect("reason kept");
        assert_eq!(kept.text, "abuse report 41");
        assert!(first.event.reason.as_str().contains("reason store"));
    }

    #[tokio::test]
    async fn an_action_admitted_but_not_finished_finishes_on_retry_without_a_code() {
        let fixture = Fixture::new();
        let (caller, secret) = admin(&fixture).await;
        let target = fixture.account(2).await;
        let request = suspend(target, operation(9), "abuse report 41");
        ready(
            fixture
                .service
                .begin_action(
                    caller,
                    request.clone(),
                    Some(&secret.code_at(fixture.clock_now())),
                )
                .await
                .expect("admitted"),
        );
        // Crash before the audit: the retry is ready again, without a new code.
        let ticket = ready(
            fixture
                .service
                .begin_action(caller, request, None)
                .await
                .expect("ready again"),
        );
        fixture
            .service
            .finish_action(ticket, OperatorAuditOutcome::Applied)
            .await
            .expect("finished");
        let proof = fixture
            .store
            .action_proof(operation(9))
            .await
            .expect("read")
            .expect("proof");
        assert!(proof.consumed_at_ms.is_some());
    }

    #[tokio::test]
    async fn self_staff_and_missing_capability_targets_are_refused_before_the_code() {
        let fixture = Fixture::new();
        let (caller, _) = admin(&fixture).await;
        assert_eq!(
            fixture
                .service
                .begin_action(caller, suspend(caller.account, operation(1), "me"), None)
                .await
                .err(),
            Some(OperatorError::SelfTarget)
        );
        let colleague = fixture.account(3).await;
        fixture.enrol(colleague).await;
        fixture
            .service
            .grant_capabilities(colleague, role("support"), 30, reason("hire"))
            .await
            .expect("granted");
        assert_eq!(
            fixture
                .service
                .begin_action(caller, suspend(colleague, operation(2), "staff"), None)
                .await
                .err(),
            Some(OperatorError::StaffTarget)
        );
        // Support may not suspend.
        let support = fixture.account(4).await;
        let secret = fixture.enrol(support).await;
        fixture
            .service
            .grant_capabilities(support, role("support"), 30, reason("hire"))
            .await
            .expect("granted");
        let support_caller = fixture.caller(support, 4).await;
        fixture
            .service
            .prove_session(support_caller, &secret.code_at(fixture.clock_now()))
            .await
            .expect("proved");
        let target = fixture.account(5).await;
        assert_eq!(
            fixture
                .service
                .begin_action(support_caller, suspend(target, operation(3), "no"), None)
                .await
                .err(),
            Some(OperatorError::ConfirmedMfaRequired)
        );
    }

    #[tokio::test]
    async fn destructive_actions_stop_at_the_hourly_cap() {
        let fixture = Fixture::new();
        let (caller, secret) = admin(&fixture).await;
        for index in 0..STAFF_DESTRUCTIVE_PER_HOUR {
            let byte = u8::try_from(index).expect("small");
            let target = fixture.account(10 + byte).await;
            ready(
                fixture
                    .service
                    .begin_action(
                        caller,
                        suspend(target, operation(100 + byte), "spam wave"),
                        Some(&secret.code_at(fixture.clock_now())),
                    )
                    .await
                    .expect("admitted"),
            );
            fixture.clock.advance_ms(STEP_MS);
        }
        let target = fixture.account(60).await;
        assert_eq!(
            fixture
                .service
                .begin_action(
                    caller,
                    suspend(target, operation(200), "one more"),
                    Some(&secret.code_at(fixture.clock_now())),
                )
                .await
                .err(),
            Some(OperatorError::HourlyLimit)
        );
    }

    #[tokio::test]
    async fn expired_consumed_cross_session_re_enrolled_or_staff_target_proof_cannot_replay() {
        // 1. Expired proof (past STAFF_ACTION_PROOF_MS) cannot be replayed.
        let fixture = Fixture::new();
        let (caller, secret) = admin(&fixture).await;
        let target = fixture.account(2).await;
        let req_expired = suspend(target, operation(20), "expire test");
        ready(
            fixture
                .service
                .begin_action(
                    caller,
                    req_expired.clone(),
                    Some(&secret.code_at(fixture.clock_now())),
                )
                .await
                .expect("admitted"),
        );
        fixture.clock.advance_ms(STAFF_ACTION_PROOF_MS);
        assert_eq!(
            fixture
                .service
                .begin_action(caller, req_expired, None)
                .await
                .err(),
            Some(OperatorError::CodeRefused)
        );

        // 2. Consumed proof (without an audit row) cannot be replayed.
        fixture.clock.advance_ms(STEP_MS);
        let req_consumed = suspend(target, operation(21), "consumed test");
        ready(
            fixture
                .service
                .begin_action(
                    caller,
                    req_consumed.clone(),
                    Some(&secret.code_at(fixture.clock_now())),
                )
                .await
                .expect("admitted"),
        );
        fixture
            .store
            .mark_action_proof_consumed(operation(21), fixture.clock_now());
        assert_eq!(
            fixture
                .service
                .begin_action(caller, req_consumed, None)
                .await
                .err(),
            Some(OperatorError::CodeRefused)
        );

        // 3. Proof bound to session 1 cannot be replayed from session 2.
        fixture.clock.advance_ms(STEP_MS);
        let req_session = suspend(target, operation(22), "session bind test");
        ready(
            fixture
                .service
                .begin_action(
                    caller,
                    req_session.clone(),
                    Some(&secret.code_at(fixture.clock_now())),
                )
                .await
                .expect("admitted"),
        );
        fixture.clock.advance_ms(STEP_MS);
        let other_session = fixture.caller(caller.account, 9).await;
        fixture
            .service
            .prove_session(other_session, &secret.code_at(fixture.clock_now()))
            .await
            .expect("proved session 2");
        assert_eq!(
            fixture
                .service
                .begin_action(other_session, req_session, None)
                .await
                .err(),
            Some(OperatorError::ConfirmedMfaRequired)
        );

        // 4. Proof recorded before target became staff is refused on replay.
        fixture.clock.advance_ms(STEP_MS);
        let promoted = fixture.account(7).await;
        let req_promoted = suspend(promoted, operation(23), "promoted test");
        ready(
            fixture
                .service
                .begin_action(
                    caller,
                    req_promoted.clone(),
                    Some(&secret.code_at(fixture.clock_now())),
                )
                .await
                .expect("admitted"),
        );
        fixture.enrol(promoted).await;
        fixture
            .service
            .grant_capabilities(promoted, role("support"), 30, reason("promoted"))
            .await
            .expect("granted");
        assert_eq!(
            fixture
                .service
                .begin_action(caller, req_promoted, None)
                .await
                .err(),
            Some(OperatorError::StaffTarget)
        );

        // 5. Proof recorded under enrolment generation 1 cannot be replayed under generation 2.
        let fixture = Fixture::new();
        let (caller, secret) = admin(&fixture).await;
        let target = fixture.account(2).await;
        let req_gen = suspend(target, operation(24), "mfa generation test");
        ready(
            fixture
                .service
                .begin_action(
                    caller,
                    req_gen.clone(),
                    Some(&secret.code_at(fixture.clock_now())),
                )
                .await
                .expect("admitted"),
        );
        fixture
            .service
            .reset_enrolment(caller.account, reason("re-enrol"))
            .await
            .expect("reset");
        let new_secret = fixture.enrol(caller.account).await;
        fixture
            .service
            .grant_capabilities(caller.account, role("admin"), 30, reason("re-granted"))
            .await
            .expect("granted");
        let refreshed = fixture.caller(caller.account, 1).await;
        fixture
            .service
            .prove_session(refreshed, &new_secret.code_at(fixture.clock_now()))
            .await
            .expect("proved under gen 2");
        assert_eq!(
            fixture
                .service
                .begin_action(refreshed, req_gen, None)
                .await
                .err(),
            Some(OperatorError::ConfirmedMfaRequired)
        );
    }

    #[tokio::test]
    async fn record_console_event_outcome_rejects_payload_conflicts_and_marks_replays() {
        let fixture = Fixture::new();
        let (caller, _) = admin(&fixture).await;
        let target_a = OperatorAuditTarget::Content(
            OperatorTargetReference::parse("pricing_margin:2000->3500").expect("ref"),
        );
        let target_b = OperatorAuditTarget::Content(
            OperatorTargetReference::parse("pricing_margin:3500->5000").expect("ref"),
        );
        let op = operation(30);

        let first = fixture
            .service
            .record_console_event_outcome(
                caller,
                OperatorAuditAction::InspectAudit,
                target_a.clone(),
                reason("holiday promo"),
                op,
            )
            .await
            .expect("recorded");
        let first_id = match first {
            ConsoleAuditOutcome::Recorded(record) => record.id,
            ConsoleAuditOutcome::Replayed(other) => panic!("expected Recorded, got {other:?}"),
        };

        // Identical repeat returns Replayed with the same audit id.
        let repeat = fixture
            .service
            .record_console_event_outcome(
                caller,
                OperatorAuditAction::InspectAudit,
                target_a.clone(),
                reason("holiday promo"),
                op,
            )
            .await
            .expect("replayed");
        match repeat {
            ConsoleAuditOutcome::Replayed(record) => assert_eq!(record.id, first_id),
            ConsoleAuditOutcome::Recorded(other) => panic!("expected Replayed, got {other:?}"),
        }

        // Differing target, reason, or action under the same operation is PayloadConflict.
        assert_eq!(
            fixture
                .service
                .record_console_event_outcome(
                    caller,
                    OperatorAuditAction::InspectAudit,
                    target_b,
                    reason("holiday promo"),
                    op,
                )
                .await
                .err(),
            Some(OperatorError::PayloadConflict)
        );
        assert_eq!(
            fixture
                .service
                .record_console_event_outcome(
                    caller,
                    OperatorAuditAction::InspectAudit,
                    target_a.clone(),
                    reason("different reason"),
                    op,
                )
                .await
                .err(),
            Some(OperatorError::PayloadConflict)
        );
        assert_eq!(
            fixture
                .service
                .record_console_event_outcome(
                    caller,
                    OperatorAuditAction::ProviderPaused,
                    target_a,
                    reason("holiday promo"),
                    op,
                )
                .await
                .err(),
            Some(OperatorError::PayloadConflict)
        );

        // Account-targeted console events also enforce reason equality from the reason store.
        let customer = fixture.account(9).await;
        let op_acct = operation(31);
        let acct_first = fixture
            .service
            .record_console_event_outcome(
                caller,
                OperatorAuditAction::GoodwillCredit,
                OperatorAuditTarget::Account(customer),
                reason("service outage"),
                op_acct,
            )
            .await
            .expect("recorded");
        assert!(matches!(acct_first, ConsoleAuditOutcome::Recorded(_)));
        let acct_replay = fixture
            .service
            .record_console_event_outcome(
                caller,
                OperatorAuditAction::GoodwillCredit,
                OperatorAuditTarget::Account(customer),
                reason("service outage"),
                op_acct,
            )
            .await
            .expect("replayed");
        assert!(matches!(acct_replay, ConsoleAuditOutcome::Replayed(_)));
        assert_eq!(
            fixture
                .service
                .record_console_event_outcome(
                    caller,
                    OperatorAuditAction::GoodwillCredit,
                    OperatorAuditTarget::Account(customer),
                    reason("tampered reason"),
                    op_acct,
                )
                .await
                .err(),
            Some(OperatorError::PayloadConflict)
        );
    }
}

#[tokio::test]
async fn staff_locks_reclaims_idle_entries_and_skips_non_staff_accounts() {
    let fixture = Fixture::new();
    let unknown_token = SecretToken::generate().expect("token");

    // Non-staff customers hitting enrolment or second-step endpoints must not populate staff_locks.
    for byte in 10..90_u8 {
        let customer = fixture.account(byte).await;
        let caller = fixture.caller(customer, 1).await;
        assert_eq!(
            fixture
                .service
                .reveal_enrolment(&unknown_token, caller, "label")
                .await
                .err(),
            Some(OperatorError::NotFound)
        );
        assert_eq!(
            fixture
                .service
                .confirm_enrolment(&unknown_token, caller, "000000")
                .await
                .err(),
            Some(OperatorError::NotFound)
        );
        assert_eq!(
            fixture.service.prove_session(caller, "000000").await.err(),
            Some(OperatorError::ConfirmedMfaRequired)
        );
    }
    assert!(
        fixture.service.staff_locks.lock().unwrap().is_empty(),
        "non-staff callers must not leave entries in staff_locks"
    );

    // Real staff calls serialize while active and leave no pinned entries once complete.
    let staff = fixture.account(1).await;
    let secret = fixture.enrol(staff).await;
    fixture
        .service
        .grant_capabilities(staff, role("support"), 30, reason("hire"))
        .await
        .expect("granted");
    let caller = fixture.caller(staff, 1).await;
    fixture
        .service
        .prove_session(caller, &secret.code_at(fixture.clock_now()))
        .await
        .expect("proved");
    assert!(
        fixture.service.staff_locks.lock().unwrap().is_empty(),
        "staff_locks entry must be reclaimed after prove_session finishes"
    );

    // Dead weak entries above the prune threshold are swept on the next lock acquisition.
    {
        let mut locks = fixture.service.staff_locks.lock().unwrap();
        for byte in 100..170_u8 {
            let id = AccountId::from_bytes(&[byte; 16]).expect("id");
            locks.insert(id, std::sync::Weak::new());
        }
        assert_eq!(locks.len(), 70);
    }
    {
        let _guard = fixture.service.account_lock(staff).await;
        let locks = fixture.service.staff_locks.lock().unwrap();
        assert_eq!(locks.len(), 1);
    }
    assert!(fixture.service.staff_locks.lock().unwrap().is_empty());
}

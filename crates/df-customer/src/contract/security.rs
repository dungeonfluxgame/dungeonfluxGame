//! Export, password-attempt gating, origin safety, and operator-lookup contract scenarios.

use std::time::Duration;

use super::harness::{Harness, PASSWORD, client};
use crate::{
    AccountStore, DataProofResult, EventKind, ExportResult, HostConfig, IdentitySource,
    LoginOutcome,
};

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

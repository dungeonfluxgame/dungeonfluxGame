//! The staff routes end to end over the fake directory running the real staff service
//! (`planning/staff-access.md` sections 6 and 10).

use axum::http::StatusCode;
use df_customer::Clock;
use df_customer::operator_contract::StaffRole;
use df_customer::totp::{TOTP_STEP_SECONDS, TotpSecret};
use serde_json::json;

use super::fixtures::Harness;

const STEP_MS: u64 = TOTP_STEP_SECONDS * 1_000;

async fn credential_generation(harness: &Harness, account: df_types::AccountId) -> u64 {
    use df_customer::AccountStore;
    harness
        .accounts
        .account(account)
        .await
        .unwrap()
        .unwrap()
        .credential_generation
}

#[tokio::test]
async fn a_staff_session_needs_its_own_second_step_before_any_console_route() {
    let harness = Harness::new().await;
    harness
        .ports
        .operators
        .enable_staff(harness.accounts.clone());
    let mut staff = harness.browser();
    staff.sign_up_verified("staff@example.test").await;
    let account = staff.account_id().await;
    let generation = credential_generation(&harness, account).await;
    harness
        .ports
        .operators
        .seed_staff(account, generation, StaffRole::Billing.capabilities())
        .await
        .unwrap();
    harness.clock.advance_ms(STEP_MS);
    // Staff, but this session has not passed its second step: the console refuses.
    let session = staff.session().await;
    assert_eq!(session["account"]["operator"]["has_second_factor"], false);
    assert_eq!(
        staff.get("/app/api/admin/audit").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        staff.get("/app/api/staff").await.status,
        StatusCode::FORBIDDEN
    );
    // A wrong code is refused as such.
    let wrong = staff
        .post("/app/api/staff/second-step", &json!({"code": "000000"}))
        .await;
    assert_eq!(
        wrong.json()["refusal"],
        json!("staff_code_refused"),
        "{}",
        wrong.body
    );
    let code = harness
        .ports
        .operators
        .preview_code(account)
        .await
        .unwrap()
        .unwrap();
    let passed = staff
        .post("/app/api/staff/second-step", &json!({"code": code}))
        .await;
    assert_eq!(passed.status, StatusCode::OK, "{}", passed.body);
    assert_eq!(
        staff.session().await["account"]["operator"]["has_second_factor"],
        true
    );
    // Billing reads the audit log; the staff list masks emails.
    assert_eq!(
        staff.get("/app/api/admin/audit").await.status,
        StatusCode::OK
    );
    let list = staff.get("/app/api/staff").await.json();
    assert_eq!(list["members"][0]["email"], "s***@e***.test");
    assert_eq!(list["members"][0]["role"], "billing");
    assert_eq!(list["members"][0]["two_step"], "active");
    // A different sign-in of the same account starts without it.
    let mut other = harness.browser();
    other
        .sign_in("staff@example.test", super::fixtures::PASSWORD)
        .await;
    assert_eq!(
        other.session().await["account"]["operator"]["has_second_factor"],
        false
    );
}

#[tokio::test]
async fn a_new_staff_member_sets_up_the_authenticator_from_the_emailed_link() {
    let harness = Harness::new().await;
    harness
        .ports
        .operators
        .enable_staff(harness.accounts.clone());
    let mut staff = harness.browser();
    staff.sign_up_verified("newstaff@example.test").await;
    let account = staff.account_id().await;
    let token = harness
        .ports
        .operators
        .seed_enrolment(account)
        .await
        .unwrap();
    // Someone else's session cannot use the link.
    let mut stranger = harness.browser();
    stranger.sign_up_verified("stranger@example.test").await;
    let refused = stranger
        .post("/app/api/staff/enrolment", &json!({"token": token}))
        .await;
    assert_eq!(refused.json()["refusal"], json!("staff_link_invalid"));
    let shown = staff
        .post("/app/api/staff/enrolment", &json!({"token": token}))
        .await
        .json();
    let uri = shown["otpauth_uri"].as_str().unwrap();
    assert!(uri.starts_with("otpauth://totp/DungeonFlux:"), "{uri}");
    assert!(!uri.contains("newstaff@"), "the label is masked: {uri}");
    let secret = TotpSecret::from_base32(shown["secret"].as_str().unwrap()).unwrap();
    let confirmed = staff
        .post(
            "/app/api/staff/enrolment/confirm",
            &json!({"token": token, "code": secret.code_at(harness.clock.now_ms())}),
        )
        .await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.body);
    // The link worked once.
    let again = staff
        .post("/app/api/staff/enrolment", &json!({"token": token}))
        .await;
    assert_eq!(again.json()["refusal"], json!("staff_link_invalid"));
    // Enrolled, but no role yet: still no console.
    assert_eq!(staff.session().await["account"]["operator"], json!(null));
}

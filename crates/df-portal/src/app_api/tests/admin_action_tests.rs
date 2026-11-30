//! Staff actions on customer accounts end to end (`planning/admin-controls.md` sections 3 to 5),
//! over the fake directory running the real staff service: each needs a fresh code, replays by
//! operation id, and changes the real account store.

use axum::http::StatusCode;
use df_customer::MailPurpose;
use df_customer::operator_contract::StaffRoles;
use df_customer::totp::TOTP_STEP_SECONDS;
use df_types::AccountId;
use serde_json::{Value, json};

use super::fixtures::{Browser, Harness, PASSWORD};
use crate::app_api::ids::account_text;

const STEP_MS: u64 = TOTP_STEP_SECONDS * 1_000;

fn roles() -> StaffRoles {
    StaffRoles::parse(include_str!("../../../../../content/staff-roles.json")).unwrap()
}

struct Console<'h> {
    harness: &'h Harness,
    staff: Browser<'h>,
    staff_account: AccountId,
    customer: Browser<'h>,
    customer_id: String,
}

impl Console<'_> {
    /// The code the staff authenticator shows at the next step (each action uses one up).
    async fn code(&self) -> String {
        self.harness.clock.advance_ms(STEP_MS);
        self.harness
            .ports
            .operators
            .preview_code(self.staff_account)
            .await
            .unwrap()
            .unwrap()
    }

    async fn act(&mut self, action: &str, body: Value) -> super::fixtures::Reply {
        let path = format!("/app/api/admin/accounts/{}/{action}", self.customer_id);
        self.staff.post(&path, &body).await
    }

    async fn detail(&mut self) -> Value {
        let path = format!("/app/api/admin/accounts/{}", self.customer_id);
        self.staff.get(&path).await.json()
    }
}

/// A staff member of `role` with a live second step, and a signed-in customer.
async fn console<'h>(harness: &'h Harness, role: &str) -> Console<'h> {
    harness
        .ports
        .operators
        .enable_staff(harness.accounts.clone(), Some(roles()));
    let mut staff = harness.browser();
    staff.sign_up_verified("admin@example.test").await;
    let staff_account = staff.account_id().await;
    harness
        .ports
        .operators
        .seed_staff(staff_account, roles().capabilities(role).unwrap().clone())
        .await
        .unwrap();
    let mut customer = harness.browser();
    customer.sign_up_verified("robin@example.test").await;
    let customer_id = account_text(customer.account_id().await);
    let mut console = Console {
        harness,
        staff,
        staff_account,
        customer,
        customer_id,
    };
    let code = console.code().await;
    let passed = console
        .staff
        .post("/app/api/staff/second-step", &json!({"code": code}))
        .await;
    assert_eq!(passed.status, StatusCode::OK, "{}", passed.body);
    console
}

#[tokio::test]
async fn suspending_signs_the_customer_out_blocks_sign_in_and_unsuspending_restores_it() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.staff.operation().await;
    // A wrong code changes nothing.
    let wrong = console
        .act(
            "suspend",
            json!({"operation": operation, "reason": "Chargeback fraud ring", "code": "000000"}),
        )
        .await;
    assert_eq!(wrong.json()["refusal"], json!("staff_code_refused"));
    assert_eq!(
        console.customer.session().await["account"]["email"],
        "robin@example.test"
    );
    let code = console.code().await;
    let body = json!({"operation": operation, "reason": "Chargeback fraud ring", "code": code});
    let done = console.act("suspend", body.clone()).await;
    assert_eq!(done.json()["outcome"], json!("done"), "{}", done.body);
    // The same request again returns the first outcome without a new code.
    let again = console
        .act(
            "suspend",
            json!({"operation": operation, "reason": "Chargeback fraud ring", "code": ""}),
        )
        .await;
    assert_eq!(again.json()["audit_id"], done.json()["audit_id"]);
    // The customer is signed out at once and cannot sign back in.
    assert_eq!(console.customer.session().await["account"], Value::Null);
    let refused = console
        .customer
        .post(
            "/app/api/sign-in",
            &json!({"email": "robin@example.test", "password": PASSWORD}),
        )
        .await;
    assert_eq!(
        refused.json()["refusal"],
        json!("account_suspended"),
        "{}",
        refused.body
    );
    let detail = console.detail().await;
    assert_eq!(detail["account"]["standing"], json!("suspended"));
    assert_eq!(
        detail["suspension"]["reason"],
        json!("Chargeback fraud ring")
    );
    assert_eq!(
        detail["suspension"]["suspended_by"],
        json!("a***@e***.test")
    );
    let suspension = detail["suspension"]["operation"]
        .as_str()
        .unwrap()
        .to_owned();
    // Unsuspend names the open suspension.
    let operation = console.staff.operation().await;
    let not_the_open_one = console.staff.operation().await;
    let code = console.code().await;
    let stale = console
        .act(
            "unsuspend",
            json!({"operation": operation, "reason": "Cleared", "code": code,
                   "suspension": not_the_open_one}),
        )
        .await;
    assert_eq!(stale.json()["refusal"], json!("suspension_changed"));
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let lifted = console
        .act(
            "unsuspend",
            json!({"operation": operation, "reason": "Cleared after review", "code": code,
                   "suspension": suspension}),
        )
        .await;
    assert_eq!(lifted.json()["outcome"], json!("done"), "{}", lifted.body);
    console
        .customer
        .sign_in("robin@example.test", PASSWORD)
        .await;
    let log = console.staff.get("/app/api/admin/audit").await.json();
    let actions: Vec<&str> = log
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["action"].as_str())
        .collect();
    assert!(actions.contains(&"suspended"), "{actions:?}");
    assert!(actions.contains(&"unsuspended"), "{actions:?}");
    let suspended_row = log
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["action"] == "suspended")
        .unwrap();
    assert_eq!(suspended_row["reason"], json!("Chargeback fraud ring"));
    assert_eq!(suspended_row["target"], json!(console.customer_id));
}

#[tokio::test]
async fn signing_out_everywhere_ends_every_session_and_mails_a_reset() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let before = harness.mail.messages().len();
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let done = console
        .act(
            "sign-out-everywhere",
            json!({"operation": operation, "reason": "Account takeover report", "code": code,
                   "send_reset": true}),
        )
        .await;
    assert_eq!(done.json()["outcome"], json!("done"), "{}", done.body);
    assert_eq!(console.customer.session().await["account"], Value::Null);
    harness.mail.wait_for(before + 1).await;
    assert!(
        harness
            .mail
            .last_token("robin@example.test", MailPurpose::PasswordReset)
            .is_some()
    );
}

#[tokio::test]
async fn a_session_is_revoked_and_a_portrait_held_only_with_a_code() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let detail = console.detail().await;
    let session_id = detail["sessions"][0]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let operation = console.staff.operation().await;
    let missing_code = console
        .act(
            "sessions/revoke",
            json!({"session_id": session_id, "operation": operation,
                   "reason": "Lost phone", "code": ""}),
        )
        .await;
    assert_eq!(missing_code.json()["refusal"], json!("staff_code_refused"));
    let code = console.code().await;
    let revoked = console
        .act(
            "sessions/revoke",
            json!({"session_id": session_id, "operation": operation,
                   "reason": "Lost phone", "code": code}),
        )
        .await;
    assert_eq!(revoked.json()["outcome"], json!("done"), "{}", revoked.body);
    assert_eq!(console.customer.session().await["account"], Value::Null);
    harness.ports.assets.seed_asset(
        df_types::AccountId::from_hex(&console.customer_id).unwrap(),
        df_account_app::wire::AssetRow {
            asset_id: "asset-9".to_owned(),
            kind: df_account_app::wire::AssetKind::Portrait,
            campaign_id: None,
            campaign_name: None,
            created_at_ms: 1,
            size_bytes: 10,
            thumbnail_url: None,
            media_url: None,
            hold_state: df_account_app::wire::AssetHoldState::Ready,
        },
    );
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let held = console
        .act(
            "assets/asset-9/hold",
            json!({"held": true, "operation": operation, "reason": "Reported portrait",
                   "code": code}),
        )
        .await;
    assert_eq!(held.json()["outcome"], json!("done"), "{}", held.body);
    assert_eq!(
        console.detail().await["assets"][0]["hold_state"],
        json!("held")
    );
}

#[tokio::test]
async fn self_staff_and_unallowed_actions_are_refused_and_links_resend_without_a_code() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "support").await;
    // Support may re-send links (no code) but not suspend.
    let operation = console.staff.operation().await;
    let verified = console
        .act(
            "resend-link",
            json!({"operation": operation, "reason": "Customer asked", "link": "verification"}),
        )
        .await;
    assert_eq!(
        verified.json()["refusal"],
        json!("already_verified_address")
    );
    let operation = console.staff.operation().await;
    let before = harness.mail.messages().len();
    let sent = console
        .act(
            "resend-link",
            json!({"operation": operation, "reason": "Customer asked", "link": "password_reset"}),
        )
        .await;
    assert_eq!(sent.json()["outcome"], json!("done"), "{}", sent.body);
    harness.mail.wait_for(before + 1).await;
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let forbidden = console
        .act(
            "suspend",
            json!({"operation": operation, "reason": "Nope", "code": code}),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    // Nobody acts on their own account.
    let own = account_text(console.staff_account);
    let operation = console.staff.operation().await;
    let mine = console
        .staff
        .post(
            &format!("/app/api/admin/accounts/{own}/resend-link"),
            &json!({"operation": operation, "reason": "Me", "link": "password_reset"}),
        )
        .await;
    assert_eq!(mine.json()["refusal"], json!("staff_action_on_self"));
}

#[tokio::test]
async fn a_refused_action_is_recorded_and_its_retry_is_not_run_without_a_code() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let first = console.staff.operation().await;
    let code = console.code().await;
    let done = console
        .act(
            "suspend",
            json!({"operation": first, "reason": "Spam", "code": code}),
        )
        .await;
    assert_eq!(done.json()["outcome"], json!("done"), "{}", done.body);
    // A second suspension (another page) is refused: already suspended.
    let second = console.staff.operation().await;
    let code = console.code().await;
    let body = json!({"operation": second, "reason": "Spam again", "code": code});
    let refused = console.act("suspend", body).await;
    assert_eq!(refused.json()["refusal"], json!("suspension_changed"));
    // Its retry without a code does not run again.
    let retry = console
        .act(
            "suspend",
            json!({"operation": second, "reason": "Spam again", "code": ""}),
        )
        .await;
    assert_eq!(
        retry.json()["refusal"],
        json!("staff_action_refused_before"),
        "{}",
        retry.body
    );
    let log = console.staff.get("/app/api/admin/audit").await.json();
    assert!(
        log.as_array()
            .unwrap()
            .iter()
            .any(|row| row["reason"] == "Spam again")
    );
}

#[tokio::test]
async fn a_session_revoke_admitted_before_a_crash_finishes_on_retry() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let detail = console.detail().await;
    let session_id = detail["sessions"][0]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let body = json!({"session_id": session_id, "operation": operation,
                      "reason": "Lost phone", "code": code});
    let done = console.act("sessions/revoke", body).await;
    assert_eq!(done.json()["outcome"], json!("done"), "{}", done.body);
    // The same request again (as after a lost answer) returns the first row, without a code.
    let again = console
        .act(
            "sessions/revoke",
            json!({"session_id": session_id, "operation": operation,
                   "reason": "Lost phone", "code": ""}),
        )
        .await;
    assert_eq!(again.json()["audit_id"], done.json()["audit_id"]);
}

#[tokio::test]
async fn the_account_page_works_without_billing_data_and_says_so() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    harness.ports.finance.fail_operator_reads(true);
    let detail = console.detail().await;
    assert_eq!(detail["billing_unavailable"], json!(true), "{detail}");
    assert_eq!(detail["account"]["billing_unavailable"], json!(true));
    assert_eq!(detail["account"]["standing"], json!("active"));
    // Staff actions still work.
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let done = console
        .act(
            "suspend",
            json!({"operation": operation, "reason": "Spam", "code": code}),
        )
        .await;
    assert_eq!(done.json()["outcome"], json!("done"), "{}", done.body);
}

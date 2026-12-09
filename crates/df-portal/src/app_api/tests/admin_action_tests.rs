//! Staff actions on customer accounts end to end (`planning/admin-controls.md` sections 3 to 5),
//! over the fake directory running the real staff service: each needs a fresh code, replays by
//! operation id, and changes the real account store.

use axum::http::StatusCode;
use serde_json::{Value, json};

use df_customer::MailPurpose;
use df_customer::operator_contract::StaffRoles;
use df_customer::totp::TOTP_STEP_SECONDS;
use df_types::AccountId;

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

// ---- Phase B (`planning/admin-controls.md` section 5): reset profile, delete, restore.

/// Today's date (UTC) in the harness clock, as the request-date field takes it.
fn today(harness: &Harness) -> String {
    use df_customer::Clock;
    let days = harness.clock.now_ms() / 86_400_000;
    let shifted = i64::try_from(days).unwrap() + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[tokio::test]
async fn a_profile_reset_clears_the_chosen_parts_and_holds_portraits() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.customer.operation().await;
    console
        .customer
        .post(
            "/app/api/settings/profile",
            &json!({"display_name": "Rude Name", "operation": operation}),
        )
        .await;
    let customer = df_types::AccountId::from_hex(&console.customer_id).unwrap();
    // More portraits than one page of the assets list: every one is held.
    for index in 0..25_u64 {
        harness.ports.assets.seed_asset(
            customer,
            df_account_app::wire::AssetRow {
                asset_id: format!("portrait-{index}"),
                kind: df_account_app::wire::AssetKind::Portrait,
                campaign_id: None,
                campaign_name: None,
                created_at_ms: index + 1,
                size_bytes: 10,
                thumbnail_url: None,
                media_url: None,
                hold_state: df_account_app::wire::AssetHoldState::Ready,
            },
        );
    }
    let operation = console.staff.operation().await;
    let nothing = console
        .act(
            "reset-profile",
            json!({"operation": operation, "reason": "Report", "code": "123456",
                   "clear_display_name": false, "reset_email_preferences": false,
                   "hold_portraits": false}),
        )
        .await;
    assert_eq!(
        nothing.json()["refusal"],
        json!("profile_reset_nothing_chosen")
    );
    let code = console.code().await;
    let done = console
        .act(
            "reset-profile",
            json!({"operation": operation, "reason": "Offensive name report", "code": code,
                   "clear_display_name": true, "reset_email_preferences": true,
                   "hold_portraits": true}),
        )
        .await;
    assert_eq!(done.json()["outcome"], json!("done"), "{}", done.body);
    assert_eq!(
        console.customer.session().await["account"]["display_name"],
        Value::Null
    );
    let mut cursor: Option<String> = None;
    let mut held = 0;
    loop {
        let page = crate::app_api::ports::AssetsPort::list(
            &harness.ports.assets,
            customer,
            None,
            None,
            cursor.as_deref(),
        )
        .await
        .unwrap();
        for row in &page.assets {
            assert_eq!(row.hold_state, df_account_app::wire::AssetHoldState::Held);
            held += 1;
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(held, 25);
}

#[tokio::test]
async fn a_deletion_uses_the_window_and_a_restore_inside_it_reopens_the_account() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let bad_date = console
        .act(
            "delete",
            json!({"operation": operation, "reason": "Holder asked", "code": code,
                   "requested_on": "2026-02-30", "checked_by": "reply_from_email_of_record"}),
        )
        .await;
    assert_eq!(bad_date.json()["refusal"], json!("request_date_invalid"));
    let date = today(&harness);
    let no_reason = console
        .act(
            "delete",
            json!({"operation": operation, "reason": "  ", "code": code,
                   "requested_on": date, "checked_by": "reply_from_email_of_record"}),
        )
        .await;
    assert_eq!(no_reason.json()["refusal"], json!("reason_required"));
    let deleted = console
        .act(
            "delete",
            json!({"operation": operation, "reason": "Holder asked by email", "code": code,
                   "requested_on": date, "checked_by": "reply_from_email_of_record"}),
        )
        .await;
    assert_eq!(deleted.json()["outcome"], json!("done"), "{}", deleted.body);
    let detail = console.detail().await;
    assert_eq!(detail["closure_state"], json!("closing"));
    assert!(detail["delete_after_ms"].as_u64().is_some());
    assert_eq!(console.customer.session().await["account"], Value::Null);
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let restored = console
        .act(
            "restore",
            json!({"operation": operation, "reason": "Holder changed their mind", "code": code,
                   "requested_on": date, "checked_by": "reply_from_email_of_record"}),
        )
        .await;
    assert_eq!(
        restored.json()["outcome"],
        json!("done"),
        "{}",
        restored.body
    );
    assert_eq!(console.detail().await["closure_state"], json!("open"));
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let again = console
        .act(
            "restore",
            json!({"operation": operation, "reason": "Twice", "code": code,
                   "requested_on": date, "checked_by": "reply_from_email_of_record"}),
        )
        .await;
    assert_eq!(again.json()["refusal"], json!("account_not_closing"));
    let log = console.staff.get("/app/api/admin/audit").await.json();
    let deleted_row = log
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["action"] == "account_closed")
        .unwrap();
    assert!(
        deleted_row["reason"]
            .as_str()
            .unwrap()
            .contains("holder confirmed by reply from the email of record"),
        "{deleted_row}"
    );
}

#[tokio::test]
async fn money_on_the_account_blocks_a_deletion() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    harness.ports.finance.credit_purchase(
        df_types::AccountId::from_hex(&console.customer_id).unwrap(),
        2_000,
        "seed",
    );
    let detail = console.detail().await;
    assert!(
        !detail["closure_blockers"].as_array().unwrap().is_empty(),
        "{detail}"
    );
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let date = today(&harness);
    let blocked = console
        .act(
            "delete",
            json!({"operation": operation, "reason": "Holder asked", "code": code,
                   "requested_on": date, "checked_by": "reply_from_email_of_record"}),
        )
        .await;
    assert_eq!(blocked.json()["refusal"], json!("closure_blocked"));
    assert_eq!(console.detail().await["closure_state"], json!("open"));
}

#[tokio::test]
async fn reasons_about_an_account_are_redacted_when_its_data_is_purged() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let date = today(&harness);
    let deleted = console
        .act(
            "delete",
            json!({"operation": operation, "reason": "Holder asked by email", "code": code,
                   "requested_on": date, "checked_by": "reply_from_email_of_record"}),
        )
        .await;
    assert_eq!(deleted.json()["outcome"], json!("done"), "{}", deleted.body);
    harness.clock.advance_ms(31 * 86_400_000);
    harness.service.run_retention_pass().await;
    // The account's data is gone, and so is the staff reason about it.
    use crate::app_api::ports::OperatorDirectory;
    let kept = harness
        .ports
        .operators
        .reason(df_types::OperationId::from_hex(&operation).unwrap())
        .await
        .unwrap();
    assert_eq!(kept.as_deref(), Some("[redacted after deletion]"));
}

#[tokio::test]
async fn a_child_account_is_deleted_at_once_after_a_second_confirmation() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.staff.operation().await;
    let unconfirmed = console
        .act(
            "delete-child",
            json!({"operation": operation, "reason": "Under 13, parent asked", "code": "123456",
                   "confirm_child": false}),
        )
        .await;
    assert_eq!(
        unconfirmed.json()["refusal"],
        json!("child_deletion_not_confirmed")
    );
    let code = console.code().await;
    let deleted = console
        .act(
            "delete-child",
            json!({"operation": operation, "reason": "Under 13, parent asked", "code": code,
                   "confirm_child": true}),
        )
        .await;
    assert_eq!(deleted.json()["outcome"], json!("done"), "{}", deleted.body);
    // The data is gone now, not in 30 days: no sign-in, no address left.
    let refused = console
        .customer
        .post(
            "/app/api/sign-in",
            &json!({"email": "robin@example.test", "password": PASSWORD}),
        )
        .await;
    assert_ne!(refused.status, StatusCode::OK);
    let detail = console.detail().await;
    assert_eq!(
        detail["account"]["email_masked"],
        json!("closed"),
        "{detail}"
    );
}

#[tokio::test]
async fn a_deleted_suspended_account_flags_a_new_sign_up_and_its_record_can_be_found_and_erased() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let suspended = console
        .act(
            "suspend",
            json!({"operation": operation, "reason": "Fraud ring", "code": code}),
        )
        .await;
    assert_eq!(
        suspended.json()["outcome"],
        json!("done"),
        "{}",
        suspended.body
    );
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let deleted = console
        .act(
            "delete-child",
            json!({"operation": operation, "reason": "Under 13", "code": code,
                   "confirm_child": true}),
        )
        .await;
    assert_eq!(deleted.json()["outcome"], json!("done"), "{}", deleted.body);
    let found = console
        .staff
        .post(
            "/app/api/admin/suspension-records/lookup",
            &json!({"email": "robin@example.test"}),
        )
        .await
        .json();
    assert_eq!(found["found"], json!(true), "{found}");
    // An address that does not parse is invalid, never "no record".
    let typo = console
        .staff
        .post(
            "/app/api/admin/suspension-records/lookup",
            &json!({"email": "robin at example"}),
        )
        .await;
    assert_eq!(typo.code(), "invalid");
    // The address signs up again: created, then flagged for review on its account page.
    let mut again = harness.browser();
    again.sign_up_verified("robin@example.test").await;
    let again_id = account_text(again.account_id().await);
    let path = format!("/app/api/admin/accounts/{again_id}");
    let detail = console.staff.get(&path).await.json();
    assert!(
        detail["signup_flagged_at_ms"].as_u64().is_some(),
        "{detail}"
    );
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let cleared = console
        .staff
        .post(
            &format!("{path}/clear-signup-flag"),
            &json!({"operation": operation, "reason": "Different person, checked", "code": code}),
        )
        .await;
    assert_eq!(cleared.json()["outcome"], json!("done"), "{}", cleared.body);
    assert_eq!(
        console.staff.get(&path).await.json()["signup_flagged_at_ms"],
        Value::Null
    );
    let operation = console.staff.operation().await;
    let erased = console
        .staff
        .post(
            "/app/api/admin/suspension-records/erase",
            &json!({"email": "robin@example.test", "reason": "Erasure request upheld",
                   "operation": operation}),
        )
        .await;
    assert_eq!(erased.json()["outcome"], json!("done"), "{}", erased.body);
    let gone = console
        .staff
        .post(
            "/app/api/admin/suspension-records/lookup",
            &json!({"email": "robin@example.test"}),
        )
        .await
        .json();
    assert_eq!(gone["found"], json!(false));
    let log = console.staff.get("/app/api/admin/audit").await.json();
    let actions: Vec<&str> = log
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["action"].as_str())
        .collect();
    for expected in [
        "signup_flag_cleared",
        "suspension_record_viewed",
        "suspension_record_erased",
        "child_account_deleted",
    ] {
        assert!(actions.contains(&expected), "{expected}: {actions:?}");
    }
}

#[tokio::test]
async fn money_that_appears_during_the_window_keeps_the_account_closing() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let date = today(&harness);
    let deleted = console
        .act(
            "delete",
            json!({"operation": operation, "reason": "Holder asked by email", "code": code,
                   "requested_on": date, "checked_by": "reply_from_email_of_record"}),
        )
        .await;
    assert_eq!(deleted.json()["outcome"], json!("done"), "{}", deleted.body);
    // A late payment lands on the closing account (a dispute or hold would do the same).
    let customer = df_types::AccountId::from_hex(&console.customer_id).unwrap();
    harness
        .ports
        .finance
        .credit_purchase(customer, 1_000, "late");
    harness.clock.advance_ms(31 * 86_400_000);
    harness.service.run_retention_pass().await;
    use df_customer::AccountStore;
    let record = harness.accounts.account(customer).await.unwrap().unwrap();
    assert_eq!(record.status, df_customer::AccountStatus::Closing);
    assert!(record.email.is_some(), "the data was not deleted");
}

/// Reverses an audit row with a fresh operation, reason and code.
async fn reverse(
    console: &mut Console<'_>,
    audit_id: &Value,
    code: &str,
) -> super::fixtures::Reply {
    let operation = console.staff.operation().await;
    let path = format!(
        "/app/api/admin/audit/{}/reverse",
        audit_id.as_str().unwrap()
    );
    console
        .staff
        .post(
            &path,
            &json!({"operation": operation, "reason": "Wrong account, undone", "code": code}),
        )
        .await
}

/// The audit row with this id, as the console log shows it.
async fn audit_row(console: &mut Console<'_>, audit_id: &Value) -> Value {
    let log = console.staff.get("/app/api/admin/audit").await.json();
    log.as_array()
        .unwrap()
        .iter()
        .find(|row| &row["audit_id"] == audit_id)
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_suspension_reverses_once_and_its_reverse_reverses_back() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let suspended = console
        .act(
            "suspend",
            json!({"operation": operation, "reason": "Chargeback fraud ring", "code": code}),
        )
        .await
        .json();
    let first = suspended["audit_id"].clone();
    assert_eq!(
        audit_row(&mut console, &first).await["reversible"],
        json!(true)
    );
    let code = console.code().await;
    let reversed = reverse(&mut console, &first, &code).await;
    assert_eq!(
        reversed.json()["outcome"],
        json!("done"),
        "{}",
        reversed.body
    );
    assert_eq!(console.detail().await["suspension"], Value::Null);
    let undo = reversed.json()["audit_id"].clone();
    let row = audit_row(&mut console, &undo).await;
    assert_eq!(row["action"], json!("unsuspended"));
    assert_eq!(row["reverses"], first);
    assert_eq!(
        audit_row(&mut console, &first).await["reversible"],
        json!(false)
    );
    // A second reverse of the same row is refused before any code.
    let again = reverse(&mut console, &first, "").await;
    assert_eq!(again.json()["refusal"], json!("reverse_superseded"));
    // The reverse is itself reversible: the account is suspended again.
    let code = console.code().await;
    let back = reverse(&mut console, &undo, &code).await;
    assert_eq!(back.json()["outcome"], json!("done"), "{}", back.body);
    assert!(console.detail().await["suspension"].is_object());
}

#[tokio::test]
async fn a_staff_deletion_reverses_to_open_and_a_sign_out_cannot_be_reversed() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let date = today(&harness);
    let deleted = console
        .act(
            "delete",
            json!({"operation": operation, "reason": "Holder asked by email", "code": code,
                   "requested_on": date, "checked_by": "reply_from_email_of_record"}),
        )
        .await
        .json();
    let code = console.code().await;
    let reopened = reverse(&mut console, &deleted["audit_id"], &code).await;
    assert_eq!(
        reopened.json()["outcome"],
        json!("done"),
        "{}",
        reopened.body
    );
    assert_eq!(console.detail().await["delete_after_ms"], Value::Null);
    let operation = console.staff.operation().await;
    let code = console.code().await;
    let signed_out = console
        .act(
            "sign-out-everywhere",
            json!({"operation": operation, "reason": "Account takeover", "code": code}),
        )
        .await
        .json();
    assert_eq!(
        audit_row(&mut console, &signed_out["audit_id"]).await["reversible"],
        json!(false)
    );
    let code = console.code().await;
    let refused = reverse(&mut console, &signed_out["audit_id"], &code).await;
    assert_eq!(refused.json()["refusal"], json!("not_reversible"));
}

#[tokio::test]
async fn reversing_needs_the_reverse_capability() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "support").await;
    let refused = reverse(&mut console, &json!("1"), "123456").await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
}

#[tokio::test]
async fn a_lost_reverse_reply_replays_under_its_own_operation_and_nothing_else() {
    let harness = Harness::new().await;
    let mut console = console(&harness, "admin").await;
    let mut suspend_and_unsuspend = Vec::new();
    for reason in ["First mistake", "Second mistake"] {
        let operation = console.staff.operation().await;
        let code = console.code().await;
        let done = console
            .act(
                "suspend",
                json!({"operation": operation, "reason": reason, "code": code}),
            )
            .await
            .json();
        suspend_and_unsuspend.push(done["audit_id"].clone());
        if suspend_and_unsuspend.len() == 1 {
            let code = console.code().await;
            reverse(&mut console, &done["audit_id"], &code).await;
        }
    }
    let first = suspend_and_unsuspend[1].clone();
    let operation = console.staff.operation().await;
    let path = format!("/app/api/admin/audit/{}/reverse", first.as_str().unwrap());
    let body = |code: &str| json!({"operation": operation, "reason": "Undo", "code": code});
    let code = console.code().await;
    let applied = console.staff.post(&path, &body(&code)).await.json();
    assert_eq!(applied["outcome"], json!("done"), "{applied}");
    // The reply was lost: the same request again replays the first outcome without a code.
    let replayed = console.staff.post(&path, &body("")).await.json();
    assert_eq!(replayed["audit_id"], applied["audit_id"], "{replayed}");
    assert_eq!(replayed["outcome"], json!("done"));
    // The same operation on another row is not a replay: nothing runs.
    let other = format!(
        "/app/api/admin/audit/{}/reverse",
        suspend_and_unsuspend[0].as_str().unwrap()
    );
    let reused = console.staff.post(&other, &body("")).await;
    assert_ne!(reused.status, StatusCode::OK, "{}", reused.body);
}

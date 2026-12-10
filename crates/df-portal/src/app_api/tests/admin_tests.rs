use axum::http::StatusCode;
use serde_json::{Value, json};

use df_account_app::wire::{
    OperatorCapability, ProviderHealth, Quantity, ReconciliationKind, ReviewFlag, StatementCategory,
};

use super::fixtures::{Browser, Harness};
use crate::app_api::{
    ids::account_text,
    ports::{FinancePort, OperatorGrant},
};

struct Console<'h> {
    operator: Browser<'h>,
    customer_id: String,
    customer: df_types::AccountId,
}

/// An operator with every capability and a customer who bought $20 of credit.
async fn console(harness: &Harness) -> Console<'_> {
    let mut customer = harness.browser();
    customer.sign_up_verified("robin@example.test").await;
    let account = customer.account_id().await;
    customer.get("/app/api/overview").await;
    harness
        .ports
        .finance
        .credit_purchase(account, 2_000, "seed");
    let mut operator = harness.browser();
    operator.become_operator("ops@example.test").await;
    Console {
        operator,
        customer_id: account_text(account),
        customer: account,
    }
}

async fn lot_of(console: &mut Console<'_>) -> String {
    let detail = console
        .operator
        .get(&format!("/app/api/admin/accounts/{}", console.customer_id))
        .await
        .json();
    detail["refundable_lots"][0]["lot_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn refund(
    console: &mut Console<'_>,
    lot: &str,
    cents: u32,
    reason: &str,
    operation: &str,
) -> Value {
    console
        .operator
        .post(
            "/app/api/admin/refunds",
            &json!({"account_id": console.customer_id, "lot_id": lot, "amount_cents": cents,
                "reason": reason, "operation": operation}),
        )
        .await
        .json()
}

#[tokio::test]
async fn account_search_shows_masked_addresses_and_balances_to_operators() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    let rows = console
        .operator
        .get("/app/api/admin/accounts?q=robin")
        .await
        .json();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["email_masked"], json!("r***@e***.test"));
    assert_eq!(rows[0]["balance_micro_dollars"], json!(30_000_000));
    assert!(!rows.to_string().contains("robin@example.test"));
    let none = console
        .operator
        .get("/app/api/admin/accounts?q=nobody")
        .await
        .json();
    assert_eq!(none, json!([]));
}

#[tokio::test]
async fn the_operator_ledger_keeps_the_full_breakdown_a_customer_never_sees() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    harness.ports.finance.seed_charge(
        console.customer,
        StatementCategory::Narration,
        "The Lantern Road",
        Quantity::Seconds { seconds: 120 },
        300_000,
    );
    let detail = console
        .operator
        .get(&format!("/app/api/admin/accounts/{}", console.customer_id))
        .await
        .json();
    let usage = detail["ledger"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == json!("usage"))
        .unwrap();
    assert_eq!(usage["multiplier_permille"], json!(1_500));
    assert!(usage["table_fee_micro_dollars"].as_u64().unwrap() > 0);
    assert!(usage["provider"].is_string());
}

#[tokio::test]
async fn an_unknown_or_malformed_account_id_is_not_found_to_an_operator() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    for path in [
        format!("/app/api/admin/accounts/{}", "ab".repeat(16)),
        "/app/api/admin/accounts/nope".to_owned(),
    ] {
        assert_eq!(
            console.operator.get(&path).await.code(),
            "not_found",
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_refund_needs_the_refund_capability_even_for_an_operator() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    let lot = lot_of(&mut console).await;
    let id = console.operator.account_id().await;
    harness.ports.operators.set_grant(
        id,
        OperatorGrant {
            capabilities: vec![OperatorCapability::SupportInspect],
            has_second_factor: true,
        },
    );
    let operation = console.operator.operation().await;
    let reply = refund(&mut console, &lot, 100, "Customer asked", &operation).await;
    assert_eq!(reply["code"], json!("forbidden"));
    assert_eq!(
        harness
            .ports
            .finance
            .operator_balance(console.customer)
            .await
            .unwrap(),
        30_000_000
    );
}

#[tokio::test]
async fn an_operator_reason_must_be_between_one_and_five_hundred_characters() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    let lot = lot_of(&mut console).await;
    for (reason, refusal) in [
        (String::new(), "reason_required"),
        ("   ".to_owned(), "reason_required"),
        ("x".repeat(501), "reason_too_long"),
    ] {
        let operation = console.operator.operation().await;
        let reply = refund(&mut console, &lot, 100, &reason, &operation).await;
        assert_eq!(reply["refusal"], json!(refusal), "{}", reason.len());
    }
    let operation = console.operator.operation().await;
    let reply = refund(&mut console, &lot, 100, &"x".repeat(500), &operation).await;
    assert_eq!(reply["outcome"], json!("pending"));
}

#[tokio::test]
async fn a_refund_cannot_exceed_the_refundable_lot() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    let lot = lot_of(&mut console).await;
    let operation = console.operator.operation().await;
    let too_much = refund(&mut console, &lot, 2_500, "Customer asked", &operation).await;
    assert_eq!(too_much["refusal"], json!("amount_out_of_range"));
    let operation = console.operator.operation().await;
    assert_eq!(
        refund(&mut console, &lot, 1_500, "Customer asked", &operation).await["outcome"],
        json!("pending")
    );
    let operation = console.operator.operation().await;
    let rest = refund(&mut console, &lot, 600, "Customer asked", &operation).await;
    assert_eq!(rest["refusal"], json!("amount_out_of_range"));
    let balance = harness
        .ports
        .finance
        .operator_balance(console.customer)
        .await
        .unwrap();
    assert_eq!(balance, 30_000_000 - 15_000_000);
}

#[tokio::test]
async fn a_repeated_operation_id_does_not_repeat_a_refund_or_its_audit_entry() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    let lot = lot_of(&mut console).await;
    let operation = console.operator.operation().await;
    let first = refund(&mut console, &lot, 500, "Customer asked", &operation).await;
    let again = refund(&mut console, &lot, 500, "Customer asked", &operation).await;
    assert_eq!(first, again);
    assert_eq!(
        harness
            .ports
            .finance
            .operator_balance(console.customer)
            .await
            .unwrap(),
        30_000_000 - 5_000_000
    );
    let audit = console.operator.get("/app/api/admin/audit").await.json();
    let refunds: Vec<&Value> = audit
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["action"] == json!("refund"))
        .collect();
    assert_eq!(refunds.len(), 1, "{audit}");
    assert_eq!(refunds[0]["reason"], json!("Customer asked"));
}

#[tokio::test]
async fn a_goodwill_credit_needs_a_support_case_and_applies_once_per_operation() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    let operation = console.operator.operation().await;
    let body = |case: &str, operation: &str| {
        json!({"account_id": console.customer_id, "amount_cents": 250, "reason": "Apology",
            "support_case": case, "operation": operation})
    };
    let missing = console
        .operator
        .post("/app/api/admin/credits", &body("  ", &operation))
        .await;
    assert_eq!(missing.json()["refusal"], json!("support_case_required"));
    let first = console
        .operator
        .post("/app/api/admin/credits", &body("CASE-7", &operation))
        .await;
    assert_eq!(first.json()["outcome"], json!("done"));
    let again = console
        .operator
        .post("/app/api/admin/credits", &body("CASE-7", &operation))
        .await;
    assert_eq!(again.json(), first.json());
    assert_eq!(
        harness
            .ports
            .finance
            .operator_balance(console.customer)
            .await
            .unwrap(),
        30_000_000 + 2_500_000
    );
}

#[tokio::test]
async fn disputes_reconciliation_and_providers_are_listed_and_acted_on_with_an_audit_entry() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    let dispute = harness.ports.finance.seed_dispute(console.customer, 2_000);
    harness.ports.finance.seed_reconciliation_difference(
        ReconciliationKind::ProcessorCapture,
        "ch_1",
        5_000,
    );
    harness.ports.finance.seed_provider(
        "voice-a",
        "Aurora Speech",
        ProviderHealth::Degraded,
        80,
        1_000_000,
    );
    let summary = console.operator.get("/app/api/admin/summary").await.json();
    assert_eq!(summary["open_disputes"], json!(1));
    assert_eq!(summary["reconciliation_differences"], json!(1));
    assert_eq!(summary["providers_degraded"], json!(1));
    assert_eq!(
        console.operator.get("/app/api/admin/disputes").await.json()[0]["status"],
        json!("needs_response")
    );

    let operation = console.operator.operation().await;
    let evidence = console
        .operator
        .post(
            &format!("/app/api/admin/disputes/{dispute}/evidence"),
            &json!({"reason": "Receipt and usage attached", "operation": operation}),
        )
        .await;
    assert_eq!(evidence.json()["outcome"], json!("done"));
    assert_eq!(
        console.operator.get("/app/api/admin/disputes").await.json()[0]["status"],
        json!("under_review")
    );

    let operation = console.operator.operation().await;
    let paused = console
        .operator
        .post(
            "/app/api/admin/providers/voice-a/pause",
            &json!({"reason": "Error rate is high", "operation": operation}),
        )
        .await;
    assert_eq!(paused.status, StatusCode::OK);
    let providers = console
        .operator
        .get("/app/api/admin/providers")
        .await
        .json();
    assert_eq!(providers[0]["health"], json!("paused"));
    let operation = console.operator.operation().await;
    console
        .operator
        .post(
            "/app/api/admin/providers/voice-a/resume",
            &json!({"reason": "Recovered", "operation": operation}),
        )
        .await;
    assert_eq!(
        console
            .operator
            .get("/app/api/admin/providers")
            .await
            .json()[0]["health"],
        json!("healthy")
    );
    let operation = console.operator.operation().await;
    let missing = console
        .operator
        .post(
            "/app/api/admin/providers/nope/pause",
            &json!({"reason": "x", "operation": operation}),
        )
        .await;
    assert_eq!(missing.code(), "not_found");
    let audit = console.operator.get("/app/api/admin/audit").await.json();
    let actions: Vec<&str> = audit
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        ["provider_resumed", "provider_paused", "dispute_evidence"]
    );
    assert_eq!(audit[0]["operator"], json!("o***@e***.test"));
}

#[tokio::test]
async fn a_review_decision_removes_the_item_and_is_audited() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    harness.ports.review.seed_item(
        "portrait-1",
        "The Lantern Road",
        ReviewFlag::PossibleRealPerson,
    );
    let queue = console.operator.get("/app/api/admin/review").await.json();
    assert_eq!(queue[0]["item_id"], json!("portrait-1"));
    assert!(
        queue[0]["review_deadline_ms"].as_u64().unwrap()
            > queue[0]["submitted_at_ms"].as_u64().unwrap()
    );
    let operation = console.operator.operation().await;
    let decided = console
        .operator
        .post(
            "/app/api/admin/review/portrait-1/decision",
            &json!({
                "decision": "reject",
                "reason": "Looks like a real person",
                "operation": operation,
            }),
        )
        .await;
    assert_eq!(decided.json()["outcome"], json!("done"));
    assert_eq!(
        console.operator.get("/app/api/admin/review").await.json(),
        json!([])
    );
    let audit = console.operator.get("/app/api/admin/audit").await.json();
    assert_eq!(audit[0]["action"], json!("review_rejected"));
}

#[tokio::test]
async fn account_search_filters_and_sorts_and_detail_has_every_section() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    // Filters and sorting.
    let verified = console
        .operator
        .get("/app/api/admin/accounts?q=robin&verified=yes&has_balance=yes&sort=balance")
        .await
        .json();
    assert_eq!(verified.as_array().unwrap().len(), 1);
    assert_eq!(
        verified[0]["lifetime_topups_micro_dollars"],
        json!(20_000_000)
    );
    let unverified = console
        .operator
        .get("/app/api/admin/accounts?q=robin&verified=no")
        .await
        .json();
    assert_eq!(unverified, json!([]));
    let bad = console
        .operator
        .get("/app/api/admin/accounts?q=robin&sort=nope")
        .await;
    assert_eq!(bad.code(), "invalid");
    // The full record: unmasked email, balances, funding, history totals, audit.
    let detail = console
        .operator
        .get(&format!("/app/api/admin/accounts/{}", console.customer_id))
        .await
        .json();
    assert_eq!(detail["email"], json!("robin@example.test"));
    assert_eq!(detail["account"]["email_masked"], json!("r***@e***.test"));
    assert!(detail["balance"].is_object());
    assert!(detail["statement_totals"].is_object());
    // Viewing the unmasked email wrote an audit entry naming the account.
    let audit = console.operator.get("/app/api/admin/audit").await.json();
    assert!(
        audit
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["action"] == json!("email_viewed")
                && row["target"] == json!(console.customer_id)),
        "{audit}"
    );
    // A customer is refused everywhere in the console.
    let mut customer = harness.browser();
    customer
        .sign_in("robin@example.test", super::fixtures::PASSWORD)
        .await;
    assert_eq!(
        customer
            .get(&format!("/app/api/admin/accounts/{}", console.customer_id))
            .await
            .code(),
        "forbidden"
    );
}

#[tokio::test]
async fn account_reviews_are_listed_and_searched_for_any_account_not_only_recent_ones() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    // An account no recent-accounts list shows: the review list still finds it.
    let unlisted = df_types::AccountId::from_bytes(&[0x7e; 16]).unwrap();
    harness
        .ports
        .finance
        .seed_account_review(console.customer, "pay_1:re_1", 7_000_000);
    harness
        .ports
        .finance
        .seed_account_review(unlisted, "pay_9:re_9", 3_000_000);
    let every = console
        .operator
        .get("/app/api/admin/account-reviews")
        .await
        .json();
    assert_eq!(every.as_array().map(Vec::len), Some(2));
    let found = console
        .operator
        .get(&format!(
            "/app/api/admin/account-reviews?account={}",
            account_text(unlisted)
        ))
        .await
        .json();
    assert_eq!(found[0]["refund_ref"], json!("pay_9:re_9"));
    assert_eq!(found[0]["shortfall_micro_dollars"], json!(3_000_000));
    assert_eq!(found[0]["reason"], json!("external_refund_over_available"));
    assert_eq!(
        found[0]["release_unavailable"],
        json!("release requires an operator with database authority — not available yet")
    );
    let by_refund = console
        .operator
        .get("/app/api/admin/account-reviews?refund=pay_1:re_1")
        .await
        .json();
    assert_eq!(by_refund[0]["account_id"], json!(console.customer_id));
    let bad_cursor = console
        .operator
        .get("/app/api/admin/account-reviews?after_at_ms=1")
        .await;
    assert_eq!(bad_cursor.code(), "invalid");
}

#[tokio::test]
async fn pricing_margin_requires_operator_authorization_and_updates_dynamically() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;

    // Non-admin customer is refused with 403 Forbidden on both GET and POST.
    let mut customer = harness.browser();
    customer.sign_up_verified("player@example.test").await;
    let denied_get = customer.get("/app/api/admin/pricing/margin").await;
    assert_eq!(denied_get.status, StatusCode::FORBIDDEN);
    let denied_post = customer
        .post(
            "/app/api/admin/pricing/margin",
            &json!({"profit_margin_bps": 2500}),
        )
        .await;
    assert_eq!(denied_post.status, StatusCode::FORBIDDEN);

    // Operator without ProviderControl can read, but cannot update.
    let mut read_only_op = harness.browser();
    read_only_op.sign_up_verified("readonly@example.test").await;
    let read_only_id = read_only_op.account_id().await;
    harness.ports.operators.set_grant(
        read_only_id,
        OperatorGrant {
            capabilities: vec![OperatorCapability::SupportInspect],
            has_second_factor: true,
        },
    );
    let initial = read_only_op
        .get("/app/api/admin/pricing/margin")
        .await
        .json();
    assert_eq!(initial["profit_margin_bps"], json!(2_000));
    assert_eq!(initial["default_margin_bps"], json!(2_000));
    assert_eq!(initial["max_margin_bps"], json!(10_000));
    let denied_write = read_only_op
        .post(
            "/app/api/admin/pricing/margin",
            &json!({"profit_margin_bps": 3_000}),
        )
        .await;
    assert_eq!(denied_write.status, StatusCode::FORBIDDEN);

    // Missing or blank reason and missing operation are rejected without mutating margin.
    let op_missing_reason = console.operator.operation().await;
    let missing_reason = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({"profit_margin_bps": 3_500, "operation": op_missing_reason}),
        )
        .await;
    assert_eq!(missing_reason.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(missing_reason.json()["refusal"], json!("reason_required"));

    let op_blank_reason = console.operator.operation().await;
    let blank_reason = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 3_500,
                "reason": "   ",
                "operation": op_blank_reason,
            }),
        )
        .await;
    assert_eq!(blank_reason.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(blank_reason.json()["refusal"], json!("reason_required"));

    let missing_op = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({"profit_margin_bps": 3_500, "reason": "holiday promotion adjustment"}),
        )
        .await;
    assert_eq!(missing_op.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(missing_op.code(), "invalid");
    assert_eq!(
        console
            .operator
            .get("/app/api/admin/pricing/margin")
            .await
            .json()["profit_margin_bps"],
        json!(2_000)
    );

    // Full operator updates margin dynamically, sees the new value, and writes a durable audit row.
    let op_update = console.operator.operation().await;
    let updated = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 3_500,
                "reason": "holiday promotion adjustment",
                "operation": op_update,
            }),
        )
        .await
        .json();
    assert_eq!(updated["profit_margin_bps"], json!(3_500));

    let audit = console.operator.get("/app/api/admin/audit").await.json();
    assert!(
        audit.as_array().unwrap().iter().any(|row| {
            row["target"] == json!("pricing_margin:3500")
                && row["reason"] == json!("holiday promotion adjustment")
        }),
        "expected durable pricing margin audit entry: {audit}"
    );

    let confirmed = console
        .operator
        .get("/app/api/admin/pricing/margin")
        .await
        .json();
    assert_eq!(confirmed["profit_margin_bps"], json!(3_500));

    // Boundary values 0 and 10_000 succeed; 10_001 is rejected.
    let op_zero = console.operator.operation().await;
    let zero = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 0,
                "reason": "zero margin pilot",
                "operation": op_zero,
            }),
        )
        .await
        .json();
    assert_eq!(zero["profit_margin_bps"], json!(0));

    let op_max = console.operator.operation().await;
    let max = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 10_000,
                "reason": "upper bound test",
                "operation": op_max,
            }),
        )
        .await
        .json();
    assert_eq!(max["profit_margin_bps"], json!(10_000));

    let op_too_high = console.operator.operation().await;
    let too_high = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 10_001,
                "reason": "above cap",
                "operation": op_too_high,
            }),
        )
        .await;
    assert_eq!(too_high.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(too_high.code(), "invalid");
}

#[tokio::test]
async fn pricing_margin_rejects_operation_reuse_with_different_payload_without_mutating() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;

    let op_first = console.operator.operation().await;
    let updated = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 3_500,
                "reason": "holiday promotion adjustment",
                "operation": op_first,
            }),
        )
        .await;
    assert_eq!(updated.status, StatusCode::OK);
    assert_eq!(updated.json()["profit_margin_bps"], json!(3_500));

    // Reusing the same operation id with a different margin returns 409 Conflict and never mutates.
    let diff_margin = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 5_000,
                "reason": "holiday promotion adjustment",
                "operation": op_first,
            }),
        )
        .await;
    assert_eq!(diff_margin.status, StatusCode::CONFLICT);
    assert_eq!(diff_margin.code(), "stale_form");
    assert_eq!(diff_margin.json()["reason"], json!("operation_reused"));
    assert_eq!(
        console
            .operator
            .get("/app/api/admin/pricing/margin")
            .await
            .json()["profit_margin_bps"],
        json!(3_500)
    );

    // Reusing the same operation id with a different reason also returns 409 Conflict.
    let diff_reason = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 3_500,
                "reason": "altered audit reason",
                "operation": op_first,
            }),
        )
        .await;
    assert_eq!(diff_reason.status, StatusCode::CONFLICT);
    assert_eq!(diff_reason.code(), "stale_form");
    assert_eq!(
        console
            .operator
            .get("/app/api/admin/pricing/margin")
            .await
            .json()["profit_margin_bps"],
        json!(3_500)
    );

    // Exact replay of a same-value operation succeeds idempotently without adding another row.
    let op_noop = console.operator.operation().await;
    let noop_first = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 3_500,
                "reason": "confirm current margin",
                "operation": op_noop,
            }),
        )
        .await;
    assert_eq!(noop_first.status, StatusCode::OK);
    let audit_before = console
        .operator
        .get("/app/api/admin/audit")
        .await
        .json()
        .as_array()
        .unwrap()
        .len();
    let noop_replay = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 3_500,
                "reason": "confirm current margin",
                "operation": op_noop,
            }),
        )
        .await;
    assert_eq!(noop_replay.status, StatusCode::OK);
    let audit_after = console
        .operator
        .get("/app/api/admin/audit")
        .await
        .json()
        .as_array()
        .unwrap()
        .len();
    assert_eq!(audit_before, audit_after);
}

#[tokio::test]
async fn pricing_margin_replay_is_idempotent_immediately_and_never_rolls_back_newer_changes() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;

    // 1. op1 updates margin from default 2_000 -> 3_500.
    let op1 = console.operator.operation().await;
    let op1_body = json!({
        "profit_margin_bps": 3_500,
        "reason": "holiday promotion adjustment",
        "operation": op1,
    });
    let first = console
        .operator
        .post("/app/api/admin/pricing/margin", &op1_body)
        .await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(first.json()["profit_margin_bps"], json!(3_500));

    let audit_after_op1 = console
        .operator
        .get("/app/api/admin/audit")
        .await
        .json()
        .as_array()
        .unwrap()
        .len();

    // 2. Immediate retry of op1 succeeds as a replay (not 409) without adding another audit row.
    let immediate_replay = console
        .operator
        .post("/app/api/admin/pricing/margin", &op1_body)
        .await;
    assert_eq!(immediate_replay.status, StatusCode::OK);
    assert_eq!(immediate_replay.json()["profit_margin_bps"], json!(3_500));
    let audit_after_replay = console
        .operator
        .get("/app/api/admin/audit")
        .await
        .json()
        .as_array()
        .unwrap()
        .len();
    assert_eq!(audit_after_op1, audit_after_replay);

    // 3. op2 changes margin back to 2_000 (the original margin before op1).
    let op2 = console.operator.operation().await;
    let second = console
        .operator
        .post(
            "/app/api/admin/pricing/margin",
            &json!({
                "profit_margin_bps": 2_000,
                "reason": "restore baseline margin",
                "operation": op2,
            }),
        )
        .await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(second.json()["profit_margin_bps"], json!(2_000));

    // 4. Replaying op1 after op2 must NOT overwrite op2's margin back to 3_500.
    let late_replay = console
        .operator
        .post("/app/api/admin/pricing/margin", &op1_body)
        .await;
    assert_eq!(late_replay.status, StatusCode::OK);
    assert_eq!(late_replay.json()["profit_margin_bps"], json!(2_000));
    assert_eq!(
        console
            .operator
            .get("/app/api/admin/pricing/margin")
            .await
            .json()["profit_margin_bps"],
        json!(2_000)
    );
}

#[tokio::test]
async fn refund_and_goodwill_credit_reject_self_target_and_enforce_closed_loop_cap() {
    let harness = Harness::new().await;
    let mut console = console(&harness).await;
    let operator_account = console.operator.account_id().await;
    let operator_id = account_text(operator_account);
    harness
        .ports
        .finance
        .credit_purchase(operator_account, 2_000, "self-seed");
    let operator_detail = console
        .operator
        .get(&format!("/app/api/admin/accounts/{operator_id}"))
        .await
        .json();
    let operator_lot = operator_detail["refundable_lots"][0]["lot_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let operator_balance_before = harness
        .ports
        .finance
        .operator_balance(operator_account)
        .await
        .unwrap();

    // Self-target refund is forbidden.
    let op_self_refund = console.operator.operation().await;
    let self_refund = console
        .operator
        .post(
            "/app/api/admin/refunds",
            &json!({
                "account_id": operator_id,
                "lot_id": operator_lot,
                "amount_cents": 500,
                "reason": "self refund attempt",
                "operation": op_self_refund,
            }),
        )
        .await;
    assert_eq!(self_refund.status, StatusCode::FORBIDDEN);
    assert_eq!(self_refund.code(), "forbidden");
    assert_eq!(self_refund.json()["refusal"], json!("staff_action_on_self"));

    // Self-target goodwill credit is forbidden.
    let op_self_credit = console.operator.operation().await;
    let self_credit = console
        .operator
        .post(
            "/app/api/admin/credits",
            &json!({
                "account_id": operator_id,
                "amount_cents": 500,
                "reason": "self credit attempt",
                "support_case": "CASE-SELF",
                "operation": op_self_credit,
            }),
        )
        .await;
    assert_eq!(self_credit.status, StatusCode::FORBIDDEN);
    assert_eq!(self_credit.code(), "forbidden");
    assert_eq!(self_credit.json()["refusal"], json!("staff_action_on_self"));
    assert_eq!(
        harness
            .ports
            .finance
            .operator_balance(operator_account)
            .await
            .unwrap(),
        operator_balance_before
    );

    // Goodwill credit exceeding the $500 closed-loop pilot cap (50_000 cents) is refused.
    let customer_balance_before = harness
        .ports
        .finance
        .operator_balance(console.customer)
        .await
        .unwrap();
    let op_over_cap = console.operator.operation().await;
    let over_cap = console
        .operator
        .post(
            "/app/api/admin/credits",
            &json!({
                "account_id": console.customer_id,
                "amount_cents": 50_001,
                "reason": "over pilot cap",
                "support_case": "CASE-CAP",
                "operation": op_over_cap,
            }),
        )
        .await;
    assert_eq!(over_cap.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(over_cap.json()["refusal"], json!("amount_out_of_range"));

    // Cumulative balance push over $500 (customer already has $30; +$480 = $510) is also refused.
    let op_cumulative = console.operator.operation().await;
    let cumulative = console
        .operator
        .post(
            "/app/api/admin/credits",
            &json!({
                "account_id": console.customer_id,
                "amount_cents": 48_000,
                "reason": "cumulative cap test",
                "support_case": "CASE-CUMULATIVE",
                "operation": op_cumulative,
            }),
        )
        .await;
    assert_eq!(cumulative.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(cumulative.json()["refusal"], json!("amount_out_of_range"));
    assert_eq!(
        harness
            .ports
            .finance
            .operator_balance(console.customer)
            .await
            .unwrap(),
        customer_balance_before
    );
}

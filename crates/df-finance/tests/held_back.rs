#![cfg(not(target_arch = "wasm32"))]

//! Credit kept back after an external refund larger than the available credit (#1974;
//! planning/finance-ledger-research.md 14.4 and 16.14): every path that returns credit to the
//! lot's available key holds it back, an operator (only through the operator role) or a dispute
//! loss ends it, a corrected loss gives it back, and the database refuses an absorbed refund
//! without its debt. Also the lock order, the cumulative refund keys, the idempotent partial
//! resolution and the upgrade backfill.

mod support;

use df_commerce::dispute::DisputeOutcome;
use df_commerce::external_refund::{ExternalRefundRequest, plan_external_refund};
use df_commerce::finance_ids::{EntryId, EventId, LotId, OperationKey};
use df_commerce::hold_back::{AccountReviewRow, ReviewResolutionRequest, plan_review_resolution};
use df_finance::fakes::{FakeFence, FakeMedia, FakeMembers, SeededIds, SystemClock};
use df_finance::ports::{FenceVerdict, MediaVerdict};
use df_finance::refunds::{ReviewResolution, ReviewResolutionOutcome};
use df_finance::service::{FinanceConfig, FinanceService};
use df_finance::settlement::{DisputeFact, DisputeStage, PaymentFacts, RefundFact};
use df_finance::wire::{event_json, parse_dispute_snapshot};
use serde_json::{Value, json};
use support::attack::run_event;
use support::world::{World, operation, payer, purchase};

const SPENDABLE_AFTER_HOLD_BACK: i64 = 8_000_000;

fn refund_facts(refunds: &[RefundFact]) -> PaymentFacts<'_> {
    PaymentFacts {
        processors: &["fake"],
        payment_ref: "pay_1",
        disputes: &[],
        refunds,
    }
}

fn refund(id: &str, micro_dollars: u64) -> RefundFact {
    RefundFact {
        id: id.to_owned(),
        micro_dollars,
    }
}

fn resolution(tag: u8, covered: u64, release: u64) -> ReviewResolution {
    ReviewResolution {
        operation: OperationKey::from_array([tag; 16]),
        covered_micro_dollars: covered,
        release_micro_dollars: release,
        actor_id: [3; 16],
        case_ref: "case-1974".to_owned(),
        approver_id: None,
    }
}

/// $20 bought and $15 on the table: $5 is available.
async fn funded_world() -> Option<(World, support::world::Service)> {
    let world = World::open().await?;
    let mut service = world.service().await;
    service
        .apply_purchase(purchase(payer(1), "pay_1", 20_000_000))
        .await
        .expect("purchase");
    service
        .allocate(
            payer(1),
            world.session,
            operation(1),
            15_000_000,
            world.consent(),
        )
        .await
        .expect("allocate");
    Some((world, service))
}

/// Then a $12 refund: $5 available is taken, $7 is absorbed and owed as hold-back. The table
/// still holds its $15.
async fn refunded_world() -> Option<(World, support::world::Service, LotId)> {
    let (world, mut service) = funded_world().await?;
    service
        .settle_payment(None, &refund_facts(&[refund("re_1", 12_000_000)]))
        .await
        .expect("refund");
    let lot = world.lots_of(payer(1)).await[0];
    assert_eq!(world.natural(2120, None, None, None).await, 15_000_000);
    assert_eq!(world.owed().await, 7_000_000);
    Some((world, service, lot))
}

impl World {
    async fn owed(&self) -> i64 {
        self.admin
            .query_one(
                "SELECT held_back_owed_micro_dollars FROM finance.funding_lot",
                &[],
            )
            .await
            .expect("owed")
            .get(0)
    }

    async fn entries_of(&self, kind: &str) -> i64 {
        self.admin
            .query_one(
                "SELECT count(*) FROM finance.journal_entry WHERE kind = $1",
                &[&kind],
            )
            .await
            .expect("entries")
            .get(0)
    }

    /// `(refund_ref, shortfall, resolved, status)` of every review row, by key.
    async fn reviews(&self) -> Vec<(String, i64, i64, String)> {
        self.admin
            .query(
                "SELECT refund_ref, shortfall_micro_dollars, resolved_micro_dollars, status \
                   FROM finance.account_review ORDER BY refund_ref",
                &[],
            )
            .await
            .expect("reviews")
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3)))
            .collect()
    }

    /// A service whose connection acts as the operator role, the only one that may resolve.
    async fn operator_service(&self) -> support::world::Service {
        let client = self.scratch.connect().await;
        client
            .batch_execute(
                "SET ROLE df_finance_operator; SET lock_timeout = '2s'; \
                 SET statement_timeout = '30s'",
            )
            .await
            .expect("operator role");
        FinanceService::new(
            client,
            FakeFence::new(FenceVerdict::Current),
            FakeMedia::new(MediaVerdict::Admitted),
            FakeMembers::new((1..=6).map(payer)),
            Box::new(SystemClock),
            Box::new(SeededIds::new(7_000)),
            FinanceConfig::default(),
        )
    }
}

async fn open_review(service: &support::world::Service) -> AccountReviewRow {
    let mut reviews = service
        .open_account_reviews(payer(1))
        .await
        .expect("reviews");
    assert_eq!(reviews.len(), 1);
    reviews.remove(0)
}

#[test]
fn credit_a_dispute_win_thaws_after_a_refund_is_held_back_too() {
    support::run(async {
        let Some((world, mut service, lot)) = refunded_world().await else {
            return;
        };
        service
            .open_dispute(lot, "fake", "dp_1", 5_000_000, 0)
            .await
            .expect("open");
        assert_eq!(world.natural(2140, None, None, None).await, 15_000_000);
        service
            .close_dispute(lot, "fake", "dp_1", DisputeOutcome::Won)
            .await
            .expect("won");
        // The frozen $15 thaws: $7 of it is kept back, the other $8 is spendable.
        assert_eq!(world.natural(2140, None, None, None).await, 0);
        assert_eq!(
            world.natural(2160, Some(payer(1)), None, None).await,
            7_000_000
        );
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            SPENDABLE_AFTER_HOLD_BACK
        );
        assert_eq!(world.owed().await, 0);
        world.finish().await;
    });
}

#[test]
fn a_dispute_loss_extinguishes_held_back_credit_in_the_same_posting() {
    support::run(async {
        let Some((world, mut service, lot)) = refunded_world().await else {
            return;
        };
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        assert_eq!(
            world.natural(2160, Some(payer(1)), None, None).await,
            7_000_000
        );
        service
            .open_dispute(lot, "fake", "dp_1", 15_000_000, 0)
            .await
            .expect("open");
        service
            .close_dispute(
                lot,
                "fake",
                "dp_1",
                DisputeOutcome::Lost {
                    disputed_micro_dollars: 15_000_000,
                },
            )
            .await
            .expect("lost");
        // The $8 frozen and the $7 held back are both consumed; nothing is booked as loss.
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 0);
        assert_eq!(world.natural(2140, None, None, None).await, 0);
        assert_eq!(world.natural(2110, None, Some(lot), None).await, 0);
        assert_eq!(world.line_sum(5500).await, 0);
        let state: String = world
            .admin
            .query_one("SELECT state FROM finance.funding_lot", &[])
            .await
            .expect("state")
            .get(0);
        assert_eq!(state, "charged_back");
        world.finish().await;
    });
}

#[test]
fn a_corrected_loss_gives_frozen_credit_back_to_the_wallet_and_held_back_credit_to_held_back() {
    support::run(async {
        let Some((world, mut service, lot)) = refunded_world().await else {
            return;
        };
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        let refunds = [refund("re_1", 12_000_000)];
        let facts = |stage| {
            [DisputeFact {
                id: "dp_1".to_owned(),
                micro_dollars: 15_000_000,
                stage,
            }]
        };
        let lost = facts(DisputeStage::Lost);
        service
            .settle_payment(
                None,
                &PaymentFacts {
                    processors: &["fake"],
                    payment_ref: "pay_1",
                    disputes: &lost,
                    refunds: &refunds,
                },
            )
            .await
            .expect("lost");
        // The $15 loss took the $8 that was spendable and the $7 held back.
        assert_eq!(world.natural(2110, None, Some(lot), None).await, 0);
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 0);
        assert_eq!(world.line_sum(5500).await, 0);
        let released = facts(DisputeStage::Released);
        for _ in 0..2 {
            service
                .settle_payment(
                    None,
                    &PaymentFacts {
                        processors: &["fake"],
                        payment_ref: "pay_1",
                        disputes: &released,
                        refunds: &refunds,
                    },
                )
                .await
                .expect("corrected");
        }
        // Both parts come back where they were, once: $8 spendable, $7 held back, no loss.
        assert_eq!(
            world.natural(2110, None, Some(lot), None).await,
            SPENDABLE_AFTER_HOLD_BACK
        );
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 7_000_000);
        assert_eq!(world.line_sum(5500).await, 0);
        assert_eq!(world.entries_of("dispute_correction").await, 1);
        let row = world
            .admin
            .query_one(
                "SELECT state, charged_back_micro_dollars, extinguished_micro_dollars \
                   FROM finance.funding_lot",
                &[],
            )
            .await
            .expect("lot");
        assert_eq!(row.get::<_, String>(0), "active");
        assert_eq!(row.get::<_, i64>(1), 0);
        assert_eq!(row.get::<_, i64>(2), 0);
        world.finish().await;
    });
}

#[test]
fn an_operator_resolves_a_review_by_releasing_held_back_credit_with_a_journaled_reason() {
    support::run(async {
        let Some((world, mut service, _lot)) = refunded_world().await else {
            return;
        };
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        let mut operator = world.operator_service().await;
        let review = open_review(&operator).await;
        assert_eq!(review.refund_ref, "pay_1:re_1");
        assert_eq!(review.shortfall_micro_dollars, 7_000_000);
        let decision = resolution(40, 7_000_000, 7_000_000);
        let outcome = operator
            .resolve_account_review(&review, decision.clone())
            .await
            .expect("resolve");
        assert!(matches!(outcome, ReviewResolutionOutcome::Applied(_)));
        assert_eq!(world.natural(2160, None, None, None).await, 0);
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            15_000_000
        );
        let row = world
            .admin
            .query_one(
                "SELECT e.actor_kind, e.case_ref, e.reason FROM finance.journal_entry e \
                  WHERE e.kind = 'held_back_release'",
                &[],
            )
            .await
            .expect("release entry");
        assert_eq!(row.get::<_, String>(0), "operator");
        assert_eq!(row.get::<_, String>(1), "case-1974");
        assert_eq!(row.get::<_, String>(2), "held_back_released");
        let recorded = world
            .admin
            .query_one(
                "SELECT actor_id, case_ref, covered_micro_dollars, released_micro_dollars \
                   FROM finance.account_review_resolution",
                &[],
            )
            .await
            .expect("resolution row");
        assert_eq!(recorded.get::<_, Vec<u8>>(0), vec![3; 16]);
        assert_eq!(recorded.get::<_, String>(1), "case-1974");
        assert_eq!(recorded.get::<_, i64>(2), 7_000_000);
        assert_eq!(recorded.get::<_, i64>(3), 7_000_000);
        assert!(
            operator
                .open_account_reviews(payer(1))
                .await
                .expect("open")
                .is_empty()
        );
        // The same operation again is a replay; another operation finds the review resolved.
        assert_eq!(
            operator
                .resolve_account_review(&review, decision)
                .await
                .expect("again"),
            ReviewResolutionOutcome::Replayed
        );
        assert_eq!(
            operator
                .resolve_account_review(&review, resolution(41, 7_000_000, 0))
                .await
                .expect("another"),
            ReviewResolutionOutcome::AlreadyResolved
        );
        assert_eq!(world.entries_of("held_back_release").await, 1);
        world.finish().await;
    });
}

#[test]
fn resolving_a_review_before_the_table_frees_stops_the_hold_back() {
    support::run(async {
        let Some((world, mut service, _lot)) = refunded_world().await else {
            return;
        };
        let mut operator = world.operator_service().await;
        let review = open_review(&operator).await;
        operator
            .resolve_account_review(&review, resolution(40, 7_000_000, 0))
            .await
            .expect("resolve");
        assert_eq!(world.owed().await, 0);
        // The zero-dollar resolution still names its operator and case.
        assert_eq!(world.count("account_review_resolution").await, 1);
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        assert_eq!(world.natural(2160, None, None, None).await, 0);
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            15_000_000
        );
        assert_eq!(world.entries_of("held_back").await, 0);
        world.finish().await;
    });
}

#[test]
fn a_release_larger_than_what_is_held_back_is_refused() {
    support::run(async {
        let Some((world, _service, _lot)) = refunded_world().await else {
            return;
        };
        let mut operator = world.operator_service().await;
        let review = open_review(&operator).await;
        // Nothing is held back yet: only the owed amount can be resolved, not released.
        let refused = operator
            .resolve_account_review(&review, resolution(40, 7_000_000, 1))
            .await;
        assert!(refused.is_err());
        assert_eq!(world.owed().await, 7_000_000);
        world.finish().await;
    });
}

#[test]
fn the_service_role_can_neither_call_the_operator_resolution_nor_forge_one() {
    support::run(async {
        let Some((world, mut service, lot)) = refunded_world().await else {
            return;
        };
        let review = open_review(&service).await;
        // The regular finance role may not execute the operator's function.
        let denied = service
            .resolve_account_review(&review, resolution(40, 7_000_000, 0))
            .await
            .expect_err("the service role is not an operator");
        assert_eq!(denied.sqlstate(), Some("42501"), "{denied:?}");
        // Nor post a resolution through commit_event itself: a zero-dollar one that would cancel
        // the owed $7, the same without the resolution row naming an operator and a case, and
        // (once the table freed the $7) a release.
        for (withdraw_first, release, strip_resolution) in [
            (false, 0, false),
            (false, 0, true),
            (true, 7_000_000, false),
        ] {
            if withdraw_first {
                service
                    .withdraw_allocation(payer(1), world.session, operation(2))
                    .await
                    .expect("withdraw");
            }
            let refused = run_event(
                &world,
                Some((
                    "dispute_open",
                    json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:re_1"}),
                )),
                |snapshot| {
                    let snapshot = parse_dispute_snapshot(snapshot)
                        .expect("snapshot")
                        .expect("lot");
                    let request = ReviewResolutionRequest {
                        event_id: EventId::from_array([0xe1; 16]),
                        entry_id: EntryId::from_array([0xe2; 16]),
                        operation_id: OperationKey::from_array([0xe3; 16]),
                        processor: "fake".to_owned(),
                        refund_ref: "pay_1:re_1".to_owned(),
                        covered_micro_dollars: 7_000_000,
                        release_micro_dollars: release,
                        actor_id: [3; 16],
                        case_ref: "case-forged".to_owned(),
                        approver_id: None,
                        now_ms: support::attack::now_ms(),
                    };
                    let plan = plan_review_resolution(&snapshot, &request)
                        .expect("plan")
                        .expect("open");
                    let mut event = event_json(&plan);
                    if strip_resolution {
                        strip_changes(&mut event, "account_review_resolution_insert");
                    }
                    event
                },
            )
            .await
            .expect_err("the boundary refuses a resolution outside the operator function");
            assert!(format!("{refused:?}").contains("HB9"), "{refused:?}");
        }
        assert_eq!(
            world.natural(2160, Some(payer(1)), None, None).await,
            7_000_000
        );
        assert_eq!(world.count("account_review_resolution").await, 0);
        world.finish().await;
    });
}

#[test]
fn a_partial_resolution_whose_acknowledgement_was_lost_applies_once() {
    support::run(async {
        let Some((world, _service, lot)) = refunded_world().await else {
            return;
        };
        let review = open_review(&world.operator_service().await).await;
        let partial = resolution(50, 3_000_000, 0);
        // The first attempt commits on its own operator connection and its reply is dropped.
        let document = {
            let mut client = world.scratch.connect().await;
            client
                .batch_execute("SET ROLE df_finance_operator")
                .await
                .expect("operator role");
            let transaction = client.transaction().await.expect("begin");
            let snapshot: String = transaction
                .query_one(
                    "SELECT finance.lock_flow('dispute_open', $1::text::jsonb)::text",
                    &[&json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:re_1"})
                        .to_string()],
                )
                .await
                .expect("lock")
                .get(0);
            let snapshot = parse_dispute_snapshot(&serde_json::from_str(&snapshot).expect("json"))
                .expect("snapshot")
                .expect("lot");
            let plan = plan_review_resolution(
                &snapshot,
                &ReviewResolutionRequest {
                    event_id: EventId::from_array([0xa1; 16]),
                    entry_id: EntryId::from_array([0xa2; 16]),
                    operation_id: partial.operation,
                    processor: review.processor.clone(),
                    refund_ref: review.refund_ref.clone(),
                    covered_micro_dollars: partial.covered_micro_dollars,
                    release_micro_dollars: partial.release_micro_dollars,
                    actor_id: partial.actor_id,
                    case_ref: partial.case_ref.clone(),
                    approver_id: None,
                    now_ms: support::attack::now_ms(),
                },
            )
            .expect("plan")
            .expect("open");
            let document = event_json(&plan).to_string();
            let _lost_reply = transaction
                .query_one(
                    "SELECT finance.resolve_account_review($1::text::jsonb)::text",
                    &[&document],
                )
                .await
                .expect("first attempt");
            transaction.commit().await.expect("commit");
            document
        };
        assert_eq!(world.owed().await, 4_000_000);
        // The caller never saw the answer and retries the same operation on a fresh connection.
        let mut retry = world.operator_service().await;
        assert_eq!(
            retry
                .resolve_account_review(&review, partial.clone())
                .await
                .expect("retry"),
            ReviewResolutionOutcome::Replayed
        );
        // The database's own check answers a replay of the very same document the same way.
        let client = world.scratch.connect().await;
        client
            .batch_execute("SET ROLE df_finance_operator")
            .await
            .expect("operator role");
        let answer: String = client
            .query_one(
                "SELECT finance.resolve_account_review($1::text::jsonb)::text",
                &[&document],
            )
            .await
            .expect("database replay")
            .get(0);
        assert_eq!(
            serde_json::from_str::<Value>(&answer).expect("json"),
            json!({"replayed": true})
        );
        assert_eq!(
            world.reviews().await,
            vec![(
                "pay_1:re_1".to_owned(),
                7_000_000,
                3_000_000,
                "open".to_owned()
            )]
        );
        assert_eq!(world.owed().await, 4_000_000);
        assert_eq!(world.count("account_review_resolution").await, 1);
        // The same operation with another decision is refused; a new operation finishes it.
        let conflict = retry
            .resolve_account_review(&review, resolution(50, 4_000_000, 0))
            .await
            .expect_err("another decision under the same operation");
        assert!(format!("{conflict:?}").contains("ResolutionConflict"));
        assert!(matches!(
            retry
                .resolve_account_review(&review, resolution(51, 4_000_000, 0))
                .await
                .expect("rest"),
            ReviewResolutionOutcome::Applied(_)
        ));
        assert_eq!(world.owed().await, 0);
        assert_eq!(world.reviews().await[0].3, "resolved");
        world.finish().await;
    });
}

#[test]
fn each_processor_refund_has_its_own_review_row() {
    support::run(async {
        let Some((world, mut service)) = funded_world().await else {
            return;
        };
        // Two refunds seen in one observation: $6 (the $5 available, $1 absorbed), then $4
        // absorbed.
        let both = [refund("re_a", 6_000_000), refund("re_b", 4_000_000)];
        for _ in 0..2 {
            service
                .settle_payment(None, &refund_facts(&both))
                .await
                .expect("refunds");
        }
        assert_eq!(
            world.reviews().await,
            vec![
                ("pay_1:re_a".to_owned(), 1_000_000, 0, "open".to_owned()),
                ("pay_1:re_b".to_owned(), 4_000_000, 0, "open".to_owned()),
            ]
        );
        assert_eq!(world.owed().await, 5_000_000);
        world.finish().await;
    });
}

#[test]
fn cumulative_refunds_on_two_ids_raise_each_refund_s_own_row_and_book_each_growth_once() {
    support::run(async {
        let Some((world, mut service)) = funded_world().await else {
            return;
        };
        service
            .settle_payment(
                None,
                &refund_facts(&[refund("re_a", 6_000_000), refund("re_b", 4_000_000)]),
            )
            .await
            .expect("first amounts");
        // The operator settles re_a's $1 before it grows.
        let mut operator = world.operator_service().await;
        let reviews = operator
            .open_account_reviews(payer(1))
            .await
            .expect("reviews");
        let review_a = reviews
            .iter()
            .find(|review| review.refund_ref == "pay_1:re_a")
            .expect("re_a");
        operator
            .resolve_account_review(review_a, resolution(60, 1_000_000, 0))
            .await
            .expect("resolve re_a");
        // Both refunds grow (cumulative amounts): re_a to $9, re_b to $6. Seen twice.
        let grown = [refund("re_a", 9_000_000), refund("re_b", 6_000_000)];
        for _ in 0..2 {
            service
                .settle_payment(None, &refund_facts(&grown))
                .await
                .expect("grown amounts");
        }
        assert_eq!(
            world.reviews().await,
            vec![
                // re_a: $1 + $3 absorbed, the resolved $1 stays resolved, the row is open again.
                (
                    "pay_1:re_a".to_owned(),
                    4_000_000,
                    1_000_000,
                    "open".to_owned()
                ),
                ("pay_1:re_b".to_owned(), 6_000_000, 0, "open".to_owned()),
            ]
        );
        assert_eq!(world.entries_of("external_refund").await, 4);
        // The processor returned $15 in all, and the journal holds exactly that.
        assert_eq!(world.line_sum(1100).await, -15_000_000 + 20_000_000);
        assert_eq!(world.line_sum(4190).await, 10_000_000);
        assert_eq!(world.owed().await, 9_000_000);
        world.finish().await;
    });
}

/// Removes every change of `kind` from a hand-made event document.
fn strip_changes(event: &mut Value, kind: &str) {
    if let Some(changes) = event.get_mut("changes").and_then(Value::as_array_mut) {
        changes.retain(|change| change["kind"] != kind);
    }
}

#[test]
fn an_external_refund_that_absorbs_cash_without_its_debt_and_review_is_refused() {
    support::run(async {
        let Some((world, _service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        // $12 against $5 available: $7 absorbed. Strip the review row, then the owed amount too.
        for (strip_owed, equation) in [(false, "HB8"), (true, "HB7")] {
            let refused = run_event(
                &world,
                Some((
                    "dispute_open",
                    json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:re_x"}),
                )),
                |snapshot| {
                    let snapshot = parse_dispute_snapshot(snapshot)
                        .expect("snapshot")
                        .expect("lot");
                    let plan = plan_external_refund(
                        &snapshot,
                        &ExternalRefundRequest {
                            event_id: EventId::from_array([0xd1; 16]),
                            entry_id: EntryId::from_array([0xd2; 16]),
                            processor: "fake".to_owned(),
                            refund_ref: "pay_1:re_x".to_owned(),
                            booked_before_micro_dollars: 0,
                            amount_micro_dollars: 12_000_000,
                            now_ms: support::attack::now_ms(),
                        },
                    )
                    .expect("plan")
                    .expect("refund");
                    let mut event = event_json(&plan);
                    strip_changes(&mut event, "account_review_insert");
                    if strip_owed {
                        for change in event["changes"].as_array_mut().expect("changes") {
                            if let Some(row) = change["row"].as_object_mut() {
                                row.remove("held_back_owed_micro_dollars");
                            }
                        }
                    }
                    event
                },
            )
            .await
            .expect_err("an absorbed refund without its debt is refused");
            assert!(format!("{refused:?}").contains(equation), "{refused:?}");
        }
        assert_eq!(world.owed().await, 0);
        assert_eq!(world.entries_of("external_refund").await, 0);
        assert_eq!(world.count("account_review").await, 0);
        world.finish().await;
    });
}

#[test]
fn a_retry_on_a_fresh_connection_after_a_lost_acknowledgement_posts_nothing_again() {
    support::run(async {
        let Some((world, service, _lot)) = refunded_world().await else {
            return;
        };
        let mut first = service;
        first
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        drop(first);
        // The acknowledgement never arrived: the caller retries both calls on a new connection.
        let mut retry = world.service().await;
        retry
            .settle_payment(None, &refund_facts(&[refund("re_1", 12_000_000)]))
            .await
            .expect("refund again");
        retry
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw again");
        assert_eq!(world.entries_of("held_back").await, 1);
        assert_eq!(world.entries_of("external_refund").await, 1);
        assert_eq!(world.count("account_review").await, 1);
        assert_eq!(world.owed().await, 0);
        assert_eq!(
            world.natural(2160, Some(payer(1)), None, None).await,
            7_000_000
        );
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            SPENDABLE_AFTER_HOLD_BACK
        );
        world.finish().await;
    });
}

#[test]
fn a_release_and_an_external_refund_racing_on_one_lot_never_wait_on_each_other() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        for round in 1..=6_u8 {
            let account = payer(round);
            let payment = format!("pay_race_{round}");
            let mut setup = world.service().await;
            setup
                .apply_purchase(purchase(account, &payment, 20_000_000))
                .await
                .expect("purchase");
            setup
                .allocate(
                    account,
                    world.session,
                    operation(round),
                    15_000_000,
                    world.consent(),
                )
                .await
                .expect("allocate");
            drop(setup);
            let mut releasing = world.service().await;
            let mut refunding = world.service().await;
            let session = world.session;
            let withdraw = tokio::spawn(async move {
                releasing
                    .withdraw_allocation(account, session, operation(100 + round))
                    .await
            });
            let refunds = [refund(&format!("re_race_{round}"), 12_000_000)];
            let reference = payment.clone();
            let refunded = tokio::spawn(async move {
                refunding
                    .settle_payment(
                        None,
                        &PaymentFacts {
                            processors: &["fake"],
                            payment_ref: &reference,
                            disputes: &[],
                            refunds: &refunds,
                        },
                    )
                    .await
            });
            withdraw.await.expect("join").expect("withdraw");
            refunded.await.expect("join").expect("refund");
            // Whichever came first, the $8 that was never refunded is the only spendable credit.
            assert_eq!(
                world.natural(2110, Some(account), None, None).await,
                SPENDABLE_AFTER_HOLD_BACK,
                "round {round}"
            );
        }
        world.finish().await;
    });
}

/// The conflicting order, forced step by step: a settlement-shaped transaction holds the table's
/// allocation (rank 5) and has not yet taken the lot (rank 6); the external refund then starts on
/// the same lot. In the global order the refund waits at the allocation without holding the lot,
/// so the settlement takes the lot at once and both finish. Taking the lot before the allocation
/// (the round-2 order) would leave each waiting on the other here.
#[test]
fn a_refund_waits_behind_a_settlement_holding_the_allocation_and_never_holds_the_lot_first() {
    support::run(async {
        let Some((world, _service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        let allocation = world.allocation_of(payer(1)).await.expect("allocation");
        let mut holder = world.scratch.connect().await;
        let settlement = holder.transaction().await.expect("begin");
        settlement
            .batch_execute("SET LOCAL lock_timeout = '3s'")
            .await
            .expect("timeout");
        settlement
            .query(
                "SELECT 1 FROM finance.allocation WHERE allocation_id = $1 FOR UPDATE",
                &[&&allocation.as_bytes()[..]],
            )
            .await
            .expect("the settlement holds the allocation");
        let mut refunding = world.service().await;
        let pid: i32 = refunding
            .client()
            .query_one("SELECT pg_backend_pid()", &[])
            .await
            .expect("pid")
            .get(0);
        let refunded = tokio::spawn(async move {
            refunding
                .settle_payment(None, &refund_facts(&[refund("re_1", 12_000_000)]))
                .await
        });
        let mut waiting = false;
        for _ in 0..500 {
            waiting = world
                .admin
                .query_one(
                    "SELECT coalesce(bool_or(wait_event_type = 'Lock'), false) \
                       FROM pg_stat_activity WHERE pid = $1",
                    &[&pid],
                )
                .await
                .expect("activity")
                .get(0);
            if waiting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(waiting, "the refund waits on the settlement's allocation");
        settlement
            .query(
                "SELECT 1 FROM finance.funding_lot WHERE lot_id = $1 FOR UPDATE",
                &[&&lot.as_bytes()[..]],
            )
            .await
            .expect("the lot is free: the refund waits before taking it");
        settlement.commit().await.expect("settlement commits");
        refunded
            .await
            .expect("join")
            .expect("the refund finishes after the settlement");
        assert_eq!(world.owed().await, 7_000_000);
        world.finish().await;
    });
}

#[test]
fn credit_returned_to_a_lot_outside_the_lot_s_lock_is_refused() {
    support::run(async {
        let Some((world, _service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        let payer_hex = payer(1).hex();
        let line = |code: i64, amount: i64, processor: Option<&str>| {
            json!({"code": code, "currency": "USD",
                "payer": if code == 2110 { json!(payer_hex) } else { Value::Null },
                "lot": if code == 2110 { json!(lot.hex()) } else { Value::Null },
                "allocation": null, "provider": null, "processor": processor, "loss_class": null,
                "jurisdiction": null, "promo_source": null, "amount": amount})
        };
        let refused = run_event(&world, None, |_| {
            json!({
                "event_id": "c1".repeat(16), "event_kind": "dispute_corrected", "payload_schema": 1,
                "entries": [{
                    "entry_id": "c2".repeat(16), "kind": "dispute_correction",
                    "business_key": "c3".repeat(32),
                    "external_ref_kind": "processor_dispute", "external_ref": "fake|rogue",
                    "stream_kind": "payer", "stream_id": payer_hex,
                    "effective_at_ms": support::attack::now_ms(), "reason": "dispute_resolved",
                    "actor_kind": "system", "actor_id": null, "approver_id": null, "case_ref": null,
                    "campaign_id": null, "session_id": null, "attempt_id": null,
                    "reservation_id": null, "price_version_id": null,
                    "lines": [line(1100, 1_000_000, Some("fake")), line(2110, -1_000_000, None)],
                }],
                "changes": [],
            })
        })
        .await
        .expect_err("the boundary refuses it");
        assert!(
            format!("{refused:?}").contains("outside the lot's lock"),
            "{refused:?}"
        );
        world.finish().await;
    });
}

/// Puts the lot back as an older build left it: the refund journaled as the company's cost,
/// nothing owed and no review row.
async fn as_before_the_upgrade(world: &World) {
    world
        .seed("UPDATE finance.funding_lot SET held_back_owed_micro_dollars = 0")
        .await;
    world.seed("DELETE FROM finance.account_review").await;
}

async fn backfill(world: &World) -> i64 {
    world
        .admin
        .query_one("SELECT finance.backfill_held_back()", &[])
        .await
        .expect("backfill")
        .get(0)
}

#[test]
fn the_upgrade_moves_credit_a_table_returned_before_it_to_held_back_as_a_journaled_event() {
    support::run(async {
        let Some((world, mut service, lot)) = refunded_world().await else {
            return;
        };
        as_before_the_upgrade(&world).await;
        // The older build let the table return all $15 to the wallet.
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        assert_eq!(world.natural(2110, None, Some(lot), None).await, 15_000_000);
        assert_eq!(backfill(&world).await, 1);
        assert_eq!(
            world.natural(2110, None, Some(lot), None).await,
            SPENDABLE_AFTER_HOLD_BACK
        );
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 7_000_000);
        assert_eq!(world.owed().await, 0);
        assert_eq!(world.entries_of("held_back_backfill").await, 1);
        let journaled: i64 = world
            .admin
            .query_one(
                "SELECT count(*) FROM finance.pending_event \
                  WHERE event_kind = 'held_back_backfilled'",
                &[],
            )
            .await
            .expect("journal copy")
            .get(0);
        assert_eq!(journaled, 1, "a replay of the journal sees the backfill");
        let reviews = world.reviews().await;
        assert_eq!(reviews.len(), 1);
        assert!(reviews[0].0.starts_with("legacy:"), "{reviews:?}");
        assert_eq!(reviews[0].1, 7_000_000);
        // A second run finds the lot already reviewed and changes nothing.
        assert_eq!(backfill(&world).await, 0);
        assert_eq!(world.entries_of("held_back_backfill").await, 1);
        world.finish().await;
    });
}

#[test]
fn the_upgrade_leaves_what_a_table_still_holds_owed_so_its_release_is_held_back() {
    support::run(async {
        let Some((world, mut service, lot)) = refunded_world().await else {
            return;
        };
        as_before_the_upgrade(&world).await;
        assert_eq!(backfill(&world).await, 1);
        assert_eq!(world.owed().await, 7_000_000);
        assert_eq!(world.entries_of("held_back_backfill").await, 0);
        let journaled: i64 = world
            .admin
            .query_one(
                "SELECT count(*) FROM finance.pending_event \
                  WHERE event_kind = 'held_back_owed_backfilled'",
                &[],
            )
            .await
            .expect("journal copy")
            .get(0);
        assert_eq!(journaled, 1);
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 7_000_000);
        assert_eq!(
            world.natural(2110, None, Some(lot), None).await,
            SPENDABLE_AFTER_HOLD_BACK
        );
        world.finish().await;
    });
}

#[test]
fn a_backfill_event_outside_the_upgrade_is_refused() {
    support::run(async {
        let Some((world, _service, lot)) = refunded_world().await else {
            return;
        };
        let refused = run_event(
            &world,
            Some((
                "dispute_open",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "rogue"}),
            )),
            |snapshot| {
                let revision = snapshot["lot"]["revision"].as_i64().expect("revision");
                json!({
                    "event_id": "f1".repeat(16), "event_kind": "held_back_owed_backfilled",
                    "payload_schema": 1, "entries": [],
                    "changes": [{"kind": "funding_lot_refund_update", "expected_revision": revision,
                        "row": {"lot_id": format!("\\x{}", lot.hex()),
                            "held_back_owed_micro_dollars": 0}}],
                })
            },
        )
        .await
        .expect_err("refused");
        assert!(format!("{refused:?}").contains("HB10"), "{refused:?}");
        assert_eq!(world.owed().await, 7_000_000);
        world.finish().await;
    });
}

fn lot_json(owed: Value, reviews: Value) -> Value {
    let mut lot = json!({
        "lot_id": "\\x01010101010101010101010101010101",
        "payer_account_id": "\\x02020202020202020202020202020202",
        "class": "purchased", "promo_source": null, "processor": "fake", "tax_jurisdiction": null,
        "currency": "USD", "state": "active", "original_micro_dollars": 1,
        "consumed_micro_dollars": 0, "extinguished_micro_dollars": 0,
        "created_at_ms": 1, "revision": 1,
    });
    if !owed.is_null() {
        lot["held_back_owed_micro_dollars"] = owed;
    }
    json!({
        "lot": lot, "available": 0, "frozen": 0, "held_back": 0, "reviews": reviews,
        "allocations": [], "refund_lots": [], "dispute": null, "payment_state": null,
    })
}

#[test]
fn a_snapshot_with_an_absent_negative_or_malformed_owed_amount_is_refused() {
    let valid = parse_dispute_snapshot(&lot_json(json!(7), json!([]))).expect("valid");
    assert_eq!(
        valid.expect("lot").lot.held_back_owed_micro_dollars,
        7,
        "a well-formed amount is read"
    );
    for owed in [json!(null), json!(-1), json!("7"), json!(1.5)] {
        assert!(
            parse_dispute_snapshot(&lot_json(owed.clone(), json!([]))).is_err(),
            "{owed} must be refused"
        );
    }
}

#[test]
fn a_snapshot_with_a_review_resolved_beyond_its_shortfall_is_refused() {
    let review = |resolved: i64| {
        json!([{
            "processor": "fake", "refund_ref": "pay_1:re_1",
            "payer_account_id": "\\x02020202020202020202020202020202",
            "lot_id": "\\x01010101010101010101010101010101",
            "reason": "external_refund_over_available",
            "shortfall_micro_dollars": 7, "resolved_micro_dollars": resolved,
            "status": "open", "raised_at_ms": 1, "resolved_at_ms": null, "revision": 1,
        }])
    };
    assert!(parse_dispute_snapshot(&lot_json(json!(7), review(7))).is_ok());
    assert!(parse_dispute_snapshot(&lot_json(json!(7), review(8))).is_err());
}

#[test]
fn a_held_back_posting_that_no_release_freed_is_refused_by_the_database() {
    support::run(async {
        let Some((world, _service)) = funded_world().await else {
            return;
        };
        // $5 is available and the lot is made to owe $3, but nothing freed credit in the
        // transaction that posts: a hand-made held_back event must not move the $3.
        world
            .seed("UPDATE finance.funding_lot SET held_back_owed_micro_dollars = 3000000")
            .await;
        let lot = world.lots_of(payer(1)).await[0];
        let payer_hex = payer(1).hex();
        let lot_hex = lot.hex();
        let line = |code: i64, amount: i64| {
            json!({"code": code, "currency": "USD", "payer": payer_hex, "lot": lot_hex,
                "allocation": null, "provider": null, "processor": null, "loss_class": null,
                "jurisdiction": null, "promo_source": null, "amount": amount})
        };
        let refused = run_event(
            &world,
            Some((
                "dispute_open",
                json!({"lot": lot_hex, "processor": "fake", "dispute_ref": "rogue"}),
            )),
            |snapshot| {
                let revision = snapshot["lot"]["revision"].as_i64().expect("revision");
                json!({
                    "event_id": "aa".repeat(16), "event_kind": "held_back_applied",
                    "payload_schema": 1,
                    "entries": [{
                        "entry_id": "bb".repeat(16), "kind": "held_back",
                        "business_key": "cc".repeat(32),
                        "external_ref_kind": "none", "external_ref": null,
                        "stream_kind": "payer", "stream_id": payer_hex,
                        "effective_at_ms": support::attack::now_ms(), "reason": "held_back",
                        "actor_kind": "system", "actor_id": null, "approver_id": null,
                        "case_ref": null,
                        "campaign_id": null, "session_id": null, "attempt_id": null,
                        "reservation_id": null, "price_version_id": null,
                        "lines": [line(2110, 3_000_000), line(2160, -3_000_000)],
                    }],
                    "changes": [
                        {"kind": "key_create", "row": {"code": 2160, "currency": "USD",
                            "payer": format!("\\x{payer_hex}"), "lot": format!("\\x{lot_hex}"),
                            "allocation": null, "provider": null, "processor": null,
                            "loss_class": null, "jurisdiction": null, "promo_source": null}},
                        {"kind": "funding_lot_refund_update", "expected_revision": revision,
                            "row": {"lot_id": format!("\\x{lot_hex}"),
                                "held_back_owed_micro_dollars": 0}},
                    ],
                })
            },
        )
        .await;
        let error = refused.expect_err("the database refuses it");
        assert!(
            error.to_string().contains("equation HB3") || format!("{error:?}").contains("HB3"),
            "{error:?}"
        );
        assert_eq!(world.natural(2160, None, None, None).await, 0);
        world.finish().await;
    });
}

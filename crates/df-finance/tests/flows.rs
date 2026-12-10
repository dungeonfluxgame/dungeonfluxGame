#![cfg(not(target_arch = "wasm32"))]

//! The flows end to end on a scratch PostgreSQL: trial, purchase, allocation, admission, send,
//! settlement, release and credit, with the numbers of planning/finance-ledger-research.md 16.
//! Every service runs as `df_finance`, which holds no write privilege.

mod support;

#[path = "flows/protocol_guard.rs"]
mod protocol_guard;

use df_commerce::finance_ids::{AllocationId, AttemptId, LotId, UsageEventId};
use df_commerce::lifecycle::Deadlines;
use df_commerce::settlement::{ReleaseReason, UsageSource};
use df_finance::admit::AdmissionOutcome;
use df_finance::held::QuoteCommand;
use df_finance::ports::{FenceVerdict, MediaVerdict};
use df_finance::service::FinanceError;

use support::world::{CURRENCY, World, credit_command, operation, payer, purchase};

const TRIAL: u64 = 10_000_000;

fn key(tag: u8) -> [u8; 32] {
    [tag; 32]
}

async fn usage_event_of(world: &World, attempt: AttemptId) -> UsageEventId {
    let row = world
        .admin
        .query_one(
            "SELECT usage_event_id FROM finance.usage_event WHERE attempt_id = $1",
            &[&attempt.as_bytes().to_vec()],
        )
        .await
        .expect("usage event");
    UsageEventId::from_slice(&row.get::<_, Vec<u8>>(0)).expect("id")
}

async fn admit_prepare_send(
    world: &World,
    service: &mut support::world::Service,
    tag: u8,
    input: u64,
    output: u64,
) -> AttemptId {
    let command = world.admit_command(tag, input, output);
    let outcome = service.admit(&command).await.expect("admitted");
    assert!(matches!(outcome, AdmissionOutcome::Admitted { .. }));
    service
        .prepare_dispatch(command.attempt, Deadlines::default())
        .await
        .expect("prepared");
    service
        .mark_attempt_sent(command.attempt, [9; 16], Deadlines::default())
        .await
        .expect("sent");
    command.attempt
}

#[test]
fn the_trial_is_granted_once_per_account_and_once_per_email_key() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        assert!(
            service
                .grant_trial_to_account(payer(1), key(1), CURRENCY)
                .await
                .expect("trial")
                .is_some()
        );
        assert_eq!(
            world.natural(2210, Some(payer(1)), None, None).await,
            TRIAL as i64
        );
        assert_eq!(world.line_sum(3910).await, TRIAL as i64);
        assert!(
            service
                .grant_trial_to_account(payer(1), key(2), CURRENCY)
                .await
                .expect("again")
                .is_none(),
            "one per account"
        );
        assert!(
            service
                .grant_trial_to_account(payer(2), key(1), CURRENCY)
                .await
                .expect("email")
                .is_none(),
            "one per email key"
        );
        assert_eq!(world.count("funding_lot").await, 1);
        assert_eq!(world.count("journal_entry").await, 1);
        world.finish().await;
    });
}

#[test]
fn the_same_payment_applied_twice_posts_one_purchase() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        assert!(
            service
                .apply_purchase(purchase(payer(1), "pay_1", 20_000_000))
                .await
                .expect("purchase")
                .is_some()
        );
        assert!(
            service
                .apply_purchase(purchase(payer(1), "pay_1", 20_000_000))
                .await
                .expect("again")
                .is_none()
        );
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            20_000_000
        );
        assert_eq!(world.line_sum(1100).await, 20_000_000);
        assert_eq!(world.count("funding_lot").await, 1);
        world.finish().await;
    });
}

#[test]
fn a_refund_the_processor_paid_takes_only_available_credit_and_leaves_a_funded_table_alone() {
    use df_finance::settlement::{PaymentFacts, RefundFact};
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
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
        let refund = |micro| {
            vec![RefundFact {
                id: "re_1".to_owned(),
                micro_dollars: micro,
            }]
        };
        // A $5 refund takes the $5 available and nothing from the table's $15.
        let settled = service
            .settle_payment(
                None,
                &PaymentFacts {
                    processors: &["fake"],
                    payment_ref: "pay_1",
                    disputes: &[],
                    refunds: &refund(5_000_000),
                },
            )
            .await
            .expect("settle");
        assert_eq!(settled.remaining_micro_dollars, 15_000_000);
        assert_eq!(world.natural(2110, Some(payer(1)), None, None).await, 0);
        assert_eq!(world.natural(2120, None, None, None).await, 15_000_000);
        // A larger refund total finds no available credit: the table's credit is not swept, and
        // the rest stays pending until it returns to the wallet.
        service
            .settle_payment(
                None,
                &PaymentFacts {
                    processors: &["fake"],
                    payment_ref: "pay_1",
                    disputes: &[],
                    refunds: &refund(10_000_000),
                },
            )
            .await
            .expect("settle again");
        assert_eq!(world.natural(2120, None, None, None).await, 15_000_000);
        assert_eq!(world.natural(2140, None, None, None).await, 0);
        // The journal says what happened: the $5 available was taken, and the $5 more the
        // processor returned for credit that is on a table is the company's cost, recorded once;
        // no dispute entry, and the same facts again book nothing.
        service
            .settle_payment(
                None,
                &PaymentFacts {
                    processors: &["fake"],
                    payment_ref: "pay_1",
                    disputes: &[],
                    refunds: &refund(10_000_000),
                },
            )
            .await
            .expect("settle a third time");
        assert_eq!(world.count("dispute").await, 0);
        let booked: i64 = world
            .admin
            .query_one(
                "SELECT count(*) FROM finance.journal_entry WHERE kind = 'external_refund'",
                &[],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(booked, 2);
        let cost: i64 = world
            .admin
            .query_one(
                concat!(
                    "SELECT coalesce(sum(abs(l.amount_micro_dollars)), 0)::bigint ",
                    "FROM finance.journal_line l ",
                    "JOIN finance.account_key k ON k.key_id = l.key_id ",
                    "JOIN finance.journal_entry e ON e.entry_id = l.entry_id ",
                    "WHERE e.kind = 'external_refund' AND k.code = 4190",
                ),
                &[],
            )
            .await
            .expect("cost")
            .get(0);
        assert_eq!(cost, 5_000_000);
        assert_eq!(world.line_sum(1100).await, 20_000_000 - 10_000_000);
        // A distinct later $3 refund, again with no available credit, is journaled on its own: it
        // never shares the key of the earlier refund that left the lot unchanged.
        let both = [
            RefundFact {
                id: "re_1".to_owned(),
                micro_dollars: 10_000_000,
            },
            RefundFact {
                id: "re_2".to_owned(),
                micro_dollars: 3_000_000,
            },
        ];
        for _ in 0..2 {
            service
                .settle_payment(
                    None,
                    &PaymentFacts {
                        processors: &["fake"],
                        payment_ref: "pay_1",
                        disputes: &[],
                        refunds: &both,
                    },
                )
                .await
                .expect("a second refund");
        }
        assert_eq!(world.line_sum(1100).await, 20_000_000 - 13_000_000);
        assert_eq!(world.natural(2120, None, None, None).await, 15_000_000);
        world.finish().await;
    });
}

#[test]
fn credit_a_table_frees_after_a_refund_larger_than_available_credit_is_kept_back_and_flagged() {
    use df_finance::settlement::{PaymentFacts, RefundFact};
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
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
        // A $12 refund: the $5 available is taken, and the company absorbs the other $7.
        let refunds = [RefundFact {
            id: "re_1".to_owned(),
            micro_dollars: 12_000_000,
        }];
        let facts = PaymentFacts {
            processors: &["fake"],
            payment_ref: "pay_1",
            disputes: &[],
            refunds: &refunds,
        };
        for _ in 0..2 {
            service.settle_payment(None, &facts).await.expect("refund");
            // The table in play keeps its whole funded pot, and the account is flagged once.
            assert_eq!(world.natural(2120, None, None, None).await, 15_000_000);
            assert_eq!(world.natural(2110, Some(payer(1)), None, None).await, 0);
            assert_eq!(world.count("account_review").await, 1);
            assert_eq!(world.line_sum(4190).await, 7_000_000);
        }
        let review: (i64, String) = {
            let row = world
                .admin
                .query_one(
                    "SELECT shortfall_micro_dollars, reason FROM finance.account_review",
                    &[],
                )
                .await
                .expect("review");
            (row.get(0), row.get(1))
        };
        assert_eq!(
            review,
            (7_000_000, "external_refund_over_available".to_owned())
        );
        // The table frees its credit: $7 of it is kept back, the other $8 is spendable. The same
        // withdrawal again changes nothing.
        for _ in 0..2 {
            service
                .withdraw_allocation(payer(1), world.session, operation(2))
                .await
                .expect("withdraw");
            assert_eq!(world.natural(2120, None, None, None).await, 0);
            assert_eq!(
                world.natural(2160, Some(payer(1)), None, None).await,
                7_000_000
            );
            assert_eq!(
                world.natural(2110, Some(payer(1)), None, None).await,
                8_000_000
            );
        }
        let overview = service.account_overview(payer(1)).await.expect("overview");
        assert_eq!(overview.purchased_available_micro_dollars, 8_000_000);
        let owed: i64 = world
            .admin
            .query_one(
                "SELECT held_back_owed_micro_dollars FROM finance.funding_lot",
                &[],
            )
            .await
            .expect("owed")
            .get(0);
        assert_eq!(owed, 0, "the whole absorbed amount is held back");
        let kinds: i64 = world
            .admin
            .query_one(
                "SELECT count(*) FROM finance.journal_entry WHERE kind = 'held_back'",
                &[],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(kinds, 1);
        world.finish().await;
    });
}

#[test]
fn a_refund_paid_during_an_open_dispute_is_never_spendable_and_is_booked_when_it_ends() {
    use df_finance::settlement::{DisputeFact, DisputeStage, PaymentFacts, RefundFact};
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 20_000_000))
            .await
            .expect("purchase");
        let disputes = [DisputeFact {
            id: "dp_1".to_owned(),
            micro_dollars: 5_000_000,
            stage: DisputeStage::Open,
        }];
        let refunds = [RefundFact {
            id: "re_1".to_owned(),
            micro_dollars: 8_000_000,
        }];
        let held = PaymentFacts {
            processors: &["fake"],
            payment_ref: "pay_1",
            disputes: &disputes,
            refunds: &[],
        };
        let refunded = PaymentFacts {
            refunds: &refunds,
            ..held
        };
        service.settle_payment(None, &held).await.expect("hold");
        // The $8 refund during the dispute waits: the hold freezes the whole lot, so nothing of
        // it can be spent meanwhile.
        service
            .settle_payment(None, &refunded)
            .await
            .expect("refund during the hold");
        assert_eq!(world.natural(2110, Some(payer(1)), None, None).await, 0);
        assert_eq!(world.natural(2140, None, None, None).await, 20_000_000);
        // The dispute is decided for the seller: the refund is booked once as the hold ends.
        let released = [DisputeFact {
            stage: DisputeStage::Released,
            ..disputes[0].clone()
        }];
        let ended = PaymentFacts {
            disputes: &released,
            ..refunded
        };
        for _ in 0..2 {
            service
                .settle_payment(None, &ended)
                .await
                .expect("dispute ends");
            assert_eq!(
                world.natural(2110, Some(payer(1)), None, None).await,
                12_000_000
            );
            assert_eq!(world.natural(2140, None, None, None).await, 0);
            assert_eq!(world.line_sum(1100).await, 20_000_000 - 8_000_000);
        }
        world.finish().await;
    });
}

fn corrected_facts(
    disputes: &[df_finance::settlement::DisputeFact],
) -> df_finance::settlement::PaymentFacts<'_> {
    df_finance::settlement::PaymentFacts {
        processors: &["fake"],
        payment_ref: "pay_1",
        disputes,
        refunds: &[],
    }
}

async fn lot_totals(world: &World) -> (i64, i64) {
    let row = world
        .admin
        .query_one(
            "SELECT charged_back_micro_dollars, extinguished_micro_dollars \
             FROM finance.funding_lot WHERE payment_ref = 'pay_1'",
            &[],
        )
        .await
        .expect("lot");
    (row.get::<_, i64>(0), row.get::<_, i64>(1))
}

#[test]
fn a_corrected_dispute_outcome_gives_back_what_the_loss_took_and_books_a_revised_loss() {
    use df_finance::settlement::{DisputeFact, DisputeStage};
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 20_000_000))
            .await
            .expect("purchase");
        let dispute = |micro, stage| {
            vec![DisputeFact {
                id: "dp_1".to_owned(),
                micro_dollars: micro,
                stage,
            }]
        };
        // A $5 loss takes $5 of the available credit.
        let lost = dispute(5_000_000, DisputeStage::Lost);
        service
            .settle_payment(None, &corrected_facts(&lost))
            .await
            .expect("loss");
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            15_000_000
        );
        assert_eq!(lot_totals(&world).await, (5_000_000, 5_000_000));
        // The loss is revised down to $3: $2 is given back, and the same facts again
        // change nothing.
        let revised = dispute(3_000_000, DisputeStage::Lost);
        service
            .settle_payment(None, &corrected_facts(&revised))
            .await
            .expect("revise");
        service
            .settle_payment(None, &corrected_facts(&revised))
            .await
            .expect("replay");
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            17_000_000
        );
        assert_eq!(lot_totals(&world).await, (3_000_000, 3_000_000));
        // The loss is revised up to $4: the difference is booked once.
        let larger = dispute(4_000_000, DisputeStage::Lost);
        service
            .settle_payment(None, &corrected_facts(&larger))
            .await
            .expect("raise");
        service
            .settle_payment(None, &corrected_facts(&larger))
            .await
            .expect("replay");
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            16_000_000
        );
        // The dispute is then released altogether: everything it took comes back.
        let released = dispute(4_000_000, DisputeStage::Released);
        service
            .settle_payment(None, &corrected_facts(&released))
            .await
            .expect("release");
        service
            .settle_payment(None, &corrected_facts(&released))
            .await
            .expect("replay");
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            20_000_000
        );
        assert_eq!(lot_totals(&world).await, (0, 0));
        world.finish().await;
    });
}

#[test]
fn releasing_one_dispute_gives_back_only_what_that_dispute_took() {
    use df_finance::settlement::{DisputeFact, DisputeStage};
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 20_000_000))
            .await
            .expect("purchase");
        let fact = |id: &str, micro, stage| DisputeFact {
            id: id.to_owned(),
            micro_dollars: micro,
            stage,
        };
        let both = [
            fact("dp_a", 5_000_000, DisputeStage::Lost),
            fact("dp_b", 3_000_000, DisputeStage::Lost),
        ];
        service
            .settle_payment(None, &corrected_facts(&both))
            .await
            .expect("two losses");
        assert_eq!(lot_totals(&world).await, (8_000_000, 8_000_000));
        // The second dispute is decided for the seller: only its $3 comes back, never the first's.
        let one = [
            fact("dp_a", 5_000_000, DisputeStage::Lost),
            fact("dp_b", 3_000_000, DisputeStage::Released),
        ];
        service
            .settle_payment(None, &corrected_facts(&one))
            .await
            .expect("release one");
        service
            .settle_payment(None, &corrected_facts(&one))
            .await
            .expect("replay");
        assert_eq!(lot_totals(&world).await, (5_000_000, 5_000_000));
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            15_000_000
        );
        world.finish().await;
    });
}

#[test]
fn an_allocation_draws_the_trial_credit_before_purchased_credit() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .grant_trial_to_account(payer(1), key(1), CURRENCY)
            .await
            .expect("trial");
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
        assert_eq!(
            world.natural(2220, None, None, None).await,
            10_000_000,
            "all the trial credit first"
        );
        assert_eq!(
            world.natural(2120, None, None, None).await,
            5_000_000,
            "then purchased"
        );
        assert_eq!(world.natural(2210, Some(payer(1)), None, None).await, 0);
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            15_000_000
        );
        // The allocation is not revenue and creates no liability change in total.
        assert_eq!(world.line_sum(4110).await, 0);
        world.finish().await;
    });
}

#[test]
fn an_admission_holds_the_maximum_and_a_repeat_returns_the_stored_outcome() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .grant_trial_to_account(payer(1), key(1), CURRENCY)
            .await
            .expect("trial");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                TRIAL,
                world.consent(),
            )
            .await
            .expect("allocate");
        let command = world.admit_command(1, 2_000_000, 1_000_000);
        let first = service.admit(&command).await.expect("admitted");
        // 2,000,000 input at 0.1 and 1,000,000 output at 0.5: supplier 700,000, retail 1,050,000.
        let AdmissionOutcome::Admitted {
            retail_maximum_micro_dollars,
            ..
        } = first
        else {
            panic!("expected a fresh admission, got {first:?}");
        };
        assert_eq!(retail_maximum_micro_dollars, 1_050_000);
        let supplier_maximum: i64 = world
            .admin
            .query_one(
                "SELECT supplier_maximum_micro_dollars FROM finance.provider_attempt",
                &[],
            )
            .await
            .expect("attempt")
            .get(0);
        assert_eq!(
            supplier_maximum, 700_000,
            "the supplier side stays in the attempt row"
        );
        assert_eq!(world.natural(2230, None, None, None).await, 1_050_000);
        assert_eq!(
            world.natural(2220, None, None, None).await,
            TRIAL as i64 - 1_050_000
        );
        assert_eq!(world.line_sum(9100).await, 700_000);
        let entries = world.count("journal_entry").await;
        let repeat = service.admit(&command).await.expect("repeat");
        assert!(matches!(
            repeat,
            AdmissionOutcome::AlreadyAdmitted {
                retail_maximum_micro_dollars: 1_050_000,
                ..
            }
        ));
        assert_eq!(
            world.count("journal_entry").await,
            entries,
            "a repeat posts nothing"
        );
        assert_eq!(world.count("reservation").await, 1);
        // The same operation id with another request is a conflict, not a second admission.
        let mut changed = command.clone();
        changed.maximum_units = vec![("text_input".into(), 9), ("text_output".into(), 9)];
        let error = service.admit(&changed).await.expect_err("conflict");
        assert!(
            matches!(
                error,
                FinanceError::Admission(df_commerce::admission::AdmissionRefusal::Conflict)
            ),
            "{error:?}"
        );
        world.finish().await;
    });
}

#[test]
fn a_refused_admission_holds_nothing_and_writes_nothing() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .grant_trial_to_account(payer(1), key(1), CURRENCY)
            .await
            .expect("trial");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                1_000_000,
                world.consent(),
            )
            .await
            .expect("allocate");
        let baseline = (
            world.count("journal_entry").await,
            world.count("reservation").await,
            world.natural(2220, None, None, None).await,
        );
        use df_commerce::admission::AdmissionRefusal as Refusal;
        // More than the pot can hold: input 10,000,000 tokens is a retail maximum of 1,500,000.
        let too_big = world.admit_command(2, 10_000_000, 0);
        assert!(matches!(
            service.admit(&too_big).await,
            Err(FinanceError::Admission(Refusal::FundingRequired))
        ));
        // A category with no tariff row is refused, not priced at zero.
        let mut unpriced = world.admit_command(3, 1, 1);
        unpriced
            .route
            .declared_categories
            .push("image_input".into());
        unpriced.maximum_units.push(("image_input".into(), 4));
        assert!(matches!(
            service.admit(&unpriced).await,
            Err(FinanceError::Admission(Refusal::CategoryUnpriced(category)))
                if category == "image_input"
        ));
        // Maximum units that leave out a declared category.
        let mut incomplete = world.admit_command(4, 1, 1);
        incomplete.maximum_units.pop();
        assert!(matches!(
            service.admit(&incomplete).await,
            Err(FinanceError::Admission(Refusal::MaximumUnitsIncomplete(category)))
                if category == "text_output"
        ));
        // A pending route is refused in hosted paid mode.
        let mut pending = world.admit_command(5, 1, 1);
        pending.route.metering = df_commerce::admission::Metering::Pending;
        assert!(matches!(
            service.admit(&pending).await,
            Err(FinanceError::Admission(Refusal::RouteUnmetered))
        ));
        // The unchanged, small request is admitted: the refusals above are about the requests.
        let small = world.admit_command(6, 100, 100);
        assert!(service.admit(&small).await.is_ok());
        let after = (
            world.count("journal_entry").await,
            world.count("reservation").await,
        );
        assert_eq!(
            after,
            (baseline.0 + 1, baseline.1 + 1),
            "only the admissible request wrote anything"
        );
        world.finish().await;
    });
}

#[test]
fn the_fence_and_the_media_catalog_are_asked_after_the_entry_and_a_refusal_rolls_it_back() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .grant_trial_to_account(payer(1), key(1), CURRENCY)
            .await
            .expect("trial");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                TRIAL,
                world.consent(),
            )
            .await
            .expect("allocate");
        let before = (
            world.count("journal_entry").await,
            world.natural(2230, None, None, None).await,
        );

        let fence_refused = world.admit_command(1, 1000, 1000);
        for verdict in [
            FenceVerdict::Stale,
            FenceVerdict::PaidWorkFrozen,
            FenceVerdict::ServiceHalting,
        ] {
            let mut refusing = world.service_with(verdict, MediaVerdict::Admitted).await;
            let error = refusing
                .admit(&fence_refused)
                .await
                .expect_err("fence refusal");
            assert!(
                matches!(error, FinanceError::Fence(seen) if seen == verdict),
                "{error:?}"
            );
        }
        let mut media_refusing = world
            .service_with(FenceVerdict::Current, MediaVerdict::QuotaFull)
            .await;
        let mut with_media = world.admit_command(2, 1000, 1000);
        with_media.media = Some(df_finance::ports::MediaRequest {
            attempt: with_media.attempt,
            asset: [7; 16],
        });
        let error = media_refusing
            .admit(&with_media)
            .await
            .expect_err("media refusal");
        assert!(
            matches!(error, FinanceError::Media(MediaVerdict::QuotaFull)),
            "{error:?}"
        );
        assert_eq!(
            (
                world.count("journal_entry").await,
                world.natural(2230, None, None, None).await
            ),
            before
        );
        assert_eq!(world.count("reservation").await, 0);
        // The posted entry took its balance locks before the fence was asked, and rolled back
        // with it.
        assert_eq!(world.count("provider_attempt").await, 0);
        world.finish().await;
    });
}

#[test]
fn settlement_charges_the_actual_units_spends_trial_credit_first_and_releases_the_surplus() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .grant_trial_to_account(payer(1), key(1), CURRENCY)
            .await
            .expect("trial");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                TRIAL,
                world.consent(),
            )
            .await
            .expect("allocate");
        let attempt = admit_prepare_send(&world, &mut service, 1, 2_000_000, 1_000_000).await;
        // Actual 1,000,000 input and 500,000 output: supplier 350,000, retail 525,000.
        let committed = service
            .settle(
                attempt,
                vec![
                    ("text_input".into(), 1_000_000),
                    ("text_output".into(), 500_000),
                ],
                UsageSource::Reported,
            )
            .await
            .expect("settled")
            .expect("a settlement");
        assert_eq!(committed.entries.len(), 1);
        assert_eq!(
            world.natural(2230, None, None, None).await,
            0,
            "nothing is held any more"
        );
        assert_eq!(
            world.natural(2220, None, None, None).await,
            TRIAL as i64 - 525_000,
            "the surplus went back to the allocation"
        );
        assert_eq!(
            world.line_sum(3910).await,
            TRIAL as i64 - 525_000,
            "promotional consumption is not revenue"
        );
        assert_eq!(world.line_sum(4110).await, 0);
        assert_eq!(
            world.line_sum(5110).await,
            350_000,
            "the supplier cost of promotional usage"
        );
        assert_eq!(world.line_sum(5100).await, 0);
        assert_eq!(world.line_sum(2300).await, -350_000);
        assert_eq!(world.line_sum(9100).await + world.line_sum(9190).await, 0);
        assert_eq!(
            world.line_sum(9100).await,
            0,
            "the exposure closed with the settlement"
        );
        let lot = world.lots_of(payer(1)).await[0];
        let consumed: i64 = world
            .admin
            .query_one(
                "SELECT consumed_micro_dollars FROM finance.funding_lot WHERE lot_id = $1",
                &[&lot.as_bytes().to_vec()],
            )
            .await
            .expect("lot")
            .get(0);
        assert_eq!(consumed, 525_000);
        // A second settlement of the same attempt changes nothing (JOB-02).
        let entries = world.count("journal_entry").await;
        assert!(
            service
                .settle(
                    attempt,
                    vec![("text_input".into(), 1)],
                    UsageSource::Reported
                )
                .await
                .expect("again")
                .is_none()
        );
        assert_eq!(world.count("journal_entry").await, entries);
        world.finish().await;
    });
}

#[test]
fn two_payers_share_a_charge_by_their_held_amounts_and_purchased_credit_is_revenue() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 20_000_000))
            .await
            .expect("purchase 1");
        service
            .apply_purchase(purchase(payer(2), "pay_2", 10_000_000))
            .await
            .expect("purchase 2");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                20_000_000,
                world.consent(),
            )
            .await
            .expect("allocate 1");
        service
            .allocate(
                payer(2),
                world.session,
                operation(2),
                10_000_000,
                world.consent(),
            )
            .await
            .expect("allocate 2");
        let attempt = admit_prepare_send(&world, &mut service, 1, 3_000_000, 0).await;
        // Retail maximum 450,000 split 2:1.
        let a1 = world.allocation_of(payer(1)).await.expect("allocation 1");
        let a2 = world.allocation_of(payer(2)).await.expect("allocation 2");
        assert_eq!(world.natural(2130, None, None, Some(a1)).await, 300_000);
        assert_eq!(world.natural(2130, None, None, Some(a2)).await, 150_000);
        service
            .settle(
                attempt,
                vec![("text_input".into(), 3_000_000)],
                UsageSource::Reported,
            )
            .await
            .expect("settled");
        assert_eq!(
            world.line_sum(4110).await,
            -450_000,
            "purchased credit is recognized as revenue"
        );
        assert_eq!(
            world.line_sum(5100).await,
            300_000,
            "the supplier cost of purchased usage"
        );
        let lots1 = world.lots_of(payer(1)).await;
        let consumed = |lot: LotId| {
            let admin = &world.admin;
            async move {
                admin
                    .query_one(
                        "SELECT consumed_micro_dollars FROM finance.funding_lot WHERE lot_id = $1",
                        &[&lot.as_bytes().to_vec()],
                    )
                    .await
                    .expect("lot")
                    .get::<_, i64>(0)
            }
        };
        assert_eq!(consumed(lots1[0]).await, 300_000);
        assert_eq!(consumed(world.lots_of(payer(2)).await[0]).await, 150_000);
        world.finish().await;
    });
}

#[test]
fn cancel_before_dispatch_releases_hold_and_exposure_and_sent_attempt_cannot_be_cancelled() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .grant_trial_to_account(payer(1), key(1), CURRENCY)
            .await
            .expect("trial");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                TRIAL,
                world.consent(),
            )
            .await
            .expect("allocate");
        let command = world.admit_command(1, 2_000_000, 1_000_000);
        service.admit(&command).await.expect("admitted");
        assert!(
            service
                .release(command.attempt, ReleaseReason::NotDispatched)
                .await
                .expect("released")
                .is_some()
        );
        assert_eq!(world.natural(2230, None, None, None).await, 0);
        assert_eq!(world.natural(2220, None, None, None).await, TRIAL as i64);
        assert_eq!(
            world.line_sum(9100).await,
            0,
            "the exposure closed with the hold"
        );
        let state: String = world
            .admin
            .query_one("SELECT dispatch_state FROM finance.provider_attempt", &[])
            .await
            .expect("attempt")
            .get(0);
        assert_eq!(state, "cancelled_unsent");
        assert!(
            service
                .release(command.attempt, ReleaseReason::NotDispatched)
                .await
                .expect("again")
                .is_none()
        );

        let sent = admit_prepare_send(&world, &mut service, 2, 1_000_000, 0).await;
        let error = service
            .release(sent, ReleaseReason::NotDispatched)
            .await
            .expect_err("sent");
        assert!(
            matches!(
                error,
                FinanceError::Settle(df_commerce::settlement::SettleRefusal::CannotReleaseSent)
            ),
            "{error:?}"
        );
        // At the customer-hold deadline the hold is released but the supplier exposure stays.
        assert!(
            service
                .release(sent, ReleaseReason::HoldDeadline)
                .await
                .expect("deadline")
                .is_some()
        );
        assert_eq!(world.natural(2230, None, None, None).await, 0);
        assert_eq!(
            world.line_sum(9100).await,
            100_000,
            "the exposure of a sent attempt stays open"
        );
        world.finish().await;
    });
}

#[test]
fn a_credit_returns_to_the_original_lot_never_exceeds_the_charge_and_races_do_not_over_credit() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 5_000_000))
            .await
            .expect("purchase");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                5_000_000,
                world.consent(),
            )
            .await
            .expect("allocate");
        let attempt = admit_prepare_send(&world, &mut service, 1, 3_000_000, 0).await;
        service
            .settle(
                attempt,
                vec![("text_input".into(), 3_000_000)],
                UsageSource::Reported,
            )
            .await
            .expect("settled");
        let usage = usage_event_of(&world, attempt).await;
        service
            .credit(credit_command(usage, operation(10), 100_000, "case-1"))
            .await
            .expect("credit");
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            100_000,
            "back to the payer's available key"
        );
        assert_eq!(world.line_sum(4110).await, -450_000 + 100_000);
        let over = service
            .credit(credit_command(usage, operation(11), 400_000, "case-2"))
            .await
            .expect_err("over");
        assert!(
            matches!(
                over,
                FinanceError::Settle(df_commerce::settlement::SettleRefusal::OverReversal {
                    remaining: 350_000,
                    ..
                })
            ),
            "{over:?}"
        );
        // Two operators credit the remaining 350,000 at once: exactly one gets it.
        let mut other = world.service().await;
        let (first, second) = tokio::join!(
            service.credit(credit_command(usage, operation(12), 350_000, "case-3")),
            other.credit(credit_command(usage, operation(13), 350_000, "case-4"))
        );
        assert_eq!(
            first.is_ok() as u8 + second.is_ok() as u8,
            1,
            "{first:?} {second:?}"
        );
        let reversed: i64 = world
            .admin
            .query_one(
                "SELECT reversed_micro_dollars FROM finance.usage_event",
                &[],
            )
            .await
            .expect("usage")
            .get(0);
        assert_eq!(reversed, 450_000, "never more than the charge");
        world.finish().await;
    });
}

#[test]
fn a_release_into_a_withdrawn_allocation_lands_in_available_not_allocated() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 5_000_000))
            .await
            .expect("purchase");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                5_000_000,
                world.consent(),
            )
            .await
            .expect("allocate");
        let attempt = admit_prepare_send(&world, &mut service, 1, 2_000_000, 0).await;
        // The payer withdraws while the job is in flight (the withdrawal flow is round 5; the state
        // is seeded with triggers off).
        world
            .seed("UPDATE finance.allocation SET status = 'withdrawn'")
            .await;
        service
            .settle(
                attempt,
                vec![("text_input".into(), 1_000_000)],
                UsageSource::Reported,
            )
            .await
            .expect("settled");
        // Held 300,000; charged 150,000; the surplus 150,000 returns to available, not allocated.
        assert_eq!(
            world.natural(2110, Some(payer(1)), None, None).await,
            150_000
        );
        assert_eq!(
            world.natural(2120, None, None, None).await,
            5_000_000 - 300_000
        );
        world.finish().await;
    });
}

#[test]
fn a_release_into_a_frozen_lot_posts_to_purchased_frozen() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 5_000_000))
            .await
            .expect("purchase");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                5_000_000,
                world.consent(),
            )
            .await
            .expect("allocate");
        let command = world.admit_command(1, 2_000_000, 0);
        service.admit(&command).await.expect("admitted");
        let lot = world.lots_of(payer(1)).await[0];
        // A dispute opened (round 5 builds the flow): the lot is frozen and its frozen key exists.
        world
            .seed(&format!(
                "UPDATE finance.funding_lot SET state = 'frozen'; \
                 WITH k AS (INSERT INTO finance.account_key \
                            (code, currency, lot_id, dimension_key) \
                            VALUES (2140, 'USD', '\\x{lot}', finance.dimension_key(2140, 'USD', \
                            NULL, '\\x{lot}', NULL, NULL, NULL, NULL, NULL, NULL)) \
                            RETURNING key_id) \
                 INSERT INTO finance.account_balance (key_id, natural_micro_dollars) \
                 SELECT key_id, 0 FROM k",
                lot = lot.hex()
            ))
            .await;
        service
            .release(command.attempt, ReleaseReason::NotDispatched)
            .await
            .expect("released");
        assert_eq!(
            world.natural(2140, None, Some(lot), None).await,
            300_000,
            "the hold went to the frozen key"
        );
        assert_eq!(
            world.natural(2120, None, None, None).await,
            5_000_000 - 300_000,
            "not back to allocated"
        );
        world.finish().await;
    });
}

#[test]
fn a_quote_funds_one_admission_and_the_second_is_refused() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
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
                20_000_000,
                world.consent(),
            )
            .await
            .expect("allocate");
        // 40,000,000 input tokens: supplier 4,000,000, retail 6,000,000, above the
        // 5,000,000 threshold.
        let mut big = world.admit_command(1, 40_000_000, 0);
        use df_commerce::admission::AdmissionRefusal as Refusal;
        assert!(matches!(
            service.admit(&big).await,
            Err(FinanceError::Admission(Refusal::QuoteRequired))
        ));
        let quote = service
            .create_quote(
                &world.version,
                QuoteCommand {
                    session: world.session,
                    route: big.route.clone(),
                    work_class: big.work_class,
                    maximum_units: big.maximum_units.clone(),
                    estimate_units: big.estimate_units.clone(),
                    request_digest: big.request_digest,
                    lifetime_ms: 600_000,
                },
            )
            .await
            .expect("quote");
        big.quote = Some(quote);
        assert!(
            matches!(
                service.admit(&big).await,
                Err(FinanceError::Admission(Refusal::QuoteNotApproved))
            ),
            "an open quote is not approved"
        );
        service
            .decide_quote(world.session, quote, true)
            .await
            .expect("approved");
        assert!(matches!(
            service.admit(&big).await,
            Ok(AdmissionOutcome::Admitted { .. })
        ));
        let mut second = world.admit_command(2, 40_000_000, 0);
        second.quote = Some(quote);
        second.request_digest = big.request_digest;
        assert!(matches!(
            service.admit(&second).await,
            Err(FinanceError::Admission(Refusal::QuoteAlreadyUsed))
        ));
        assert_eq!(world.count("reservation").await, 1);
        world.finish().await;
    });
}

#[test]
fn a_payer_whose_membership_is_revoked_is_excluded_from_the_shares() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 5_000_000))
            .await
            .expect("purchase 1");
        service
            .apply_purchase(purchase(payer(2), "pay_2", 5_000_000))
            .await
            .expect("purchase 2");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                5_000_000,
                world.consent(),
            )
            .await
            .expect("allocate 1");
        service
            .allocate(
                payer(2),
                world.session,
                operation(2),
                5_000_000,
                world.consent(),
            )
            .await
            .expect("allocate 2");
        let mut only_first = world.service_with_members(vec![payer(1)]).await;
        let command = world.admit_command(1, 2_000_000, 0);
        only_first.admit(&command).await.expect("admitted");
        let a2 = world.allocation_of(payer(2)).await.expect("allocation 2");
        assert_eq!(
            world.natural(2130, None, None, Some(a2)).await,
            0,
            "the removed contributor holds nothing"
        );
        assert_eq!(
            world
                .natural(2130, None, None, world.allocation_of(payer(1)).await)
                .await,
            300_000
        );
        world.finish().await;
    });
}

#[test]
fn allocation_ids_are_per_session_and_a_raised_allocation_keeps_its_id() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 5_000_000))
            .await
            .expect("purchase");
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                1_000_000,
                world.consent(),
            )
            .await
            .expect("first");
        let first: Option<AllocationId> = world.allocation_of(payer(1)).await;
        service
            .allocate(
                payer(1),
                world.session,
                operation(2),
                2_000_000,
                world.consent(),
            )
            .await
            .expect("raised");
        assert_eq!(world.allocation_of(payer(1)).await, first);
        assert_eq!(world.natural(2120, None, None, first).await, 3_000_000);
        assert_eq!(
            world.count("funding_epoch").await,
            3,
            "the opening epoch and one per change"
        );
        world.finish().await;
    });
}

#[test]
fn finance_only_schema_keeps_ordinary_attempt_protocol_and_record_event_cas() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        assert!(
            !world
                .admin
                .query_one(
                    "SELECT to_regclass('imagery.image_finance_admission_binding') IS NOT NULL",
                    &[],
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        assert!(
            world
                .admin
                .query_one(
                    "SELECT ('4294967297'::xid8)::xid='1'::xid \
                     AND ('8589934591'::xid8)::xid='4294967295'::xid",
                    &[],
                )
                .await
                .unwrap()
                .get::<_, bool>(0),
            "own-row xid comparison must retain low32 bits across xid epochs"
        );
        let mut service = world.service().await;
        service
            .grant_trial_to_account(payer(1), key(1), CURRENCY)
            .await
            .unwrap();
        service
            .allocate(
                payer(1),
                world.session,
                operation(1),
                TRIAL,
                world.consent(),
            )
            .await
            .unwrap();
        let command = world.admit_command(1, 2_000_000, 1_000_000);
        service.admit(&command).await.unwrap();
        assert!(
            !service
                .client()
                .query_one(
                    "SELECT finance.image_stage_protocol_required($1)",
                    &[&command.attempt.as_bytes().as_slice()],
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        let document: String = service
            .client()
            .query_one(
                "SELECT finance.lock_flow('attempt',jsonb_build_object('attempt',$1::text))::text",
                &[&command.attempt.hex()],
            )
            .await
            .unwrap()
            .get(0);
        let document: serde_json::Value = serde_json::from_str(&document).unwrap();
        let row = df_finance::wire::parse_attempt_row(&document["attempt"]).unwrap();
        let plan = df_commerce::lifecycle::plan_prepare_dispatch(
            df_commerce::finance_ids::EventId::from_array([0xe1; 16]),
            &row,
            Deadlines::default(),
            service.now_ms(),
        )
        .unwrap();
        service.record_event(&plan).await.unwrap();
        let events = world.count("event_marker").await;
        let stale = service
            .record_event(&plan)
            .await
            .expect_err("raw plans preserve their revision CAS");
        assert_eq!(stale.sqlstate(), Some("FN001"));
        assert_eq!(world.count("event_marker").await, events);
        service
            .mark_attempt_sent(command.attempt, [9; 16], Deadlines::default())
            .await
            .unwrap();
        assert!(
            service
                .settle_unusable(
                    command.attempt,
                    vec![("text_input".into(), 100), ("text_output".into(), 100)],
                    UsageSource::Reported,
                    df_commerce::settlement::UnusableOutcome::FailedNoOutput,
                )
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(world.natural(2230, None, None, None).await, 0);
        assert_eq!(world.line_sum(9100).await, 0);
        assert_eq!(
            world.count("usage_event").await,
            0,
            "unusable output never creates a customer charge"
        );
        world.finish().await;
    });
}

#[test]
fn apply_purchase_enforces_account_cap_including_frozen_reserved_and_held_back_liabilities() {
    use df_commerce::funding_flows::FundingRefusal;
    use df_commerce::margin::{
        DEFAULT_PILOT_BALANCE_CAP_MICRO_USD, FINCEN_CLOSED_LOOP_MAX_MICRO_USD, MICRO_USD_PER_DOLLAR,
    };
    use df_finance::service::FinanceConfig;

    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;

        // Fill payer 1 to $490, then freeze $490 into 2140 (disputed/frozen).
        service
            .apply_purchase(purchase(payer(1), "pay_cap_1", 490 * MICRO_USD_PER_DOLLAR))
            .await
            .expect("initial $490 purchase");
        let lot_bytes: Vec<u8> = world
            .admin
            .query_one(
                "SELECT lot_id FROM finance.funding_lot WHERE payment_ref = 'pay_cap_1'",
                &[],
            )
            .await
            .expect("lot row")
            .get(0);
        let lot = LotId::from_slice(&lot_bytes).expect("lot id");
        service
            .open_dispute(lot, "fake", "dp_cap_1", 490 * MICRO_USD_PER_DOLLAR, 0)
            .await
            .expect("freeze lot into 2140");
        assert_eq!(
            world.natural(2140, None, Some(lot), None).await,
            i64::try_from(490 * MICRO_USD_PER_DOLLAR).unwrap()
        );

        // Even with $0 in 2110 available, the $490 in 2140 counts against the $500 pilot cap:
        // $15 pushes total liability to $505 > $500 -> refused; $10 brings it to $500 -> admitted.
        assert!(matches!(
            service
                .apply_purchase(purchase(
                    payer(1),
                    "pay_cap_over",
                    15 * MICRO_USD_PER_DOLLAR
                ))
                .await,
            Err(FinanceError::Funding(FundingRefusal::BalanceCapExceeded))
        ));
        service
            .apply_purchase(purchase(
                payer(1),
                "pay_cap_exact",
                10 * MICRO_USD_PER_DOLLAR,
            ))
            .await
            .expect("exact $500 cap succeeds");
        assert!(matches!(
            service
                .apply_purchase(purchase(payer(1), "pay_cap_plus1", 1))
                .await,
            Err(FinanceError::Funding(FundingRefusal::BalanceCapExceeded))
        ));

        // Even when configured above $1,999, the hard FinCEN ceiling (< $2,000) is enforced.
        let mut raised = world
            .service_with_config(FinanceConfig {
                account_balance_cap_micro_dollars: 5_000 * MICRO_USD_PER_DOLLAR,
                ..FinanceConfig::default()
            })
            .await;
        raised
            .apply_purchase(purchase(
                payer(2),
                "pay_hard_1",
                FINCEN_CLOSED_LOOP_MAX_MICRO_USD,
            ))
            .await
            .expect("exact $1,999 FinCEN ceiling succeeds");
        assert!(matches!(
            raised
                .apply_purchase(purchase(payer(2), "pay_hard_over", MICRO_USD_PER_DOLLAR))
                .await,
            Err(FinanceError::Funding(FundingRefusal::BalanceCapExceeded))
        ));
        assert_eq!(
            DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
            500 * MICRO_USD_PER_DOLLAR
        );
        world.finish().await;
    });
}

#[test]
fn five_members_cannot_pool_above_pilot_or_fincen_session_pool_ceiling() {
    use df_commerce::finance_ids::SessionKey;
    use df_commerce::funding_flows::{FundingRefusal, SessionPolicy};
    use df_commerce::margin::{
        DEFAULT_PILOT_BALANCE_CAP_MICRO_USD, FINCEN_CLOSED_LOOP_MAX_MICRO_USD, MICRO_USD_PER_DOLLAR,
    };
    use df_finance::service::FinanceConfig;

    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;

        // Give each of 5 members $500 (at their individual pilot cap).
        for tag in 1_u8..=5 {
            service
                .apply_purchase(purchase(
                    payer(tag),
                    &format!("pool_pay_{tag}"),
                    DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
                ))
                .await
                .expect("member $500 purchase");
        }

        // Under default $500 pilot session-pool cap: member 1 pools $500, members 2..=5 refused.
        service
            .allocate(
                payer(1),
                world.session,
                operation(101),
                DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
                world.consent(),
            )
            .await
            .expect("first member fills $500 pilot session pool");
        for tag in 2_u8..=5 {
            let err = service
                .allocate(
                    payer(tag),
                    world.session,
                    operation(100 + tag),
                    DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
                    world.consent(),
                )
                .await
                .expect_err("second member cannot exceed $500 session pool cap");
            assert!(matches!(
                err,
                FinanceError::Funding(FundingRefusal::SessionPoolCapExceeded)
            ));
        }

        // Even with a misconfigured $5,000 pool cap on a second session, the hard $1,999 FinCEN
        // ceiling blocks 5 members from pooling $2,500 ($500 * 3 = $1,500 succeeds; 4th member's
        // $500 -> $2,000 is refused; $499 fills to $1,999; $1 more is refused).
        let second_session = SessionKey::from_array([0x99; 16]);
        let mut raised = world
            .service_with_config(FinanceConfig {
                session_pool_cap_micro_dollars: 5_000 * MICRO_USD_PER_DOLLAR,
                ..FinanceConfig::default()
            })
            .await;
        world
            .open_session(
                &mut raised,
                second_session,
                SessionPolicy {
                    hourly_ceiling_micro_dollars: 20_000_000,
                    session_ceiling_micro_dollars: None,
                    per_request_threshold_micro_dollars: 5_000_000,
                },
            )
            .await;
        // Members 2, 3, 4 each put $500 -> $1,500 total in second_session.
        for tag in 2_u8..=4 {
            raised
                .allocate(
                    payer(tag),
                    second_session,
                    operation(120 + tag),
                    500 * MICRO_USD_PER_DOLLAR,
                    world.consent(),
                )
                .await
                .expect("pool up to $1,500 succeeds");
        }
        // Member 5 trying $500 ($2,000 total) is refused at the hard $1,999 FinCEN ceiling.
        let over_hard = raised
            .allocate(
                payer(5),
                second_session,
                operation(125),
                500 * MICRO_USD_PER_DOLLAR,
                world.consent(),
            )
            .await
            .expect_err("$2,000 session pool must be refused");
        assert!(matches!(
            over_hard,
            FinanceError::Funding(FundingRefusal::SessionPoolCapExceeded)
        ));
        // Member 5 putting $499 reaches the exact $1,999 ceiling; $1 more is refused.
        raised
            .allocate(
                payer(5),
                second_session,
                operation(126),
                499 * MICRO_USD_PER_DOLLAR,
                world.consent(),
            )
            .await
            .expect("exact $1,999 hard ceiling succeeds");
        assert_eq!(
            world.natural(2120, None, None, None).await,
            i64::try_from(DEFAULT_PILOT_BALANCE_CAP_MICRO_USD + FINCEN_CLOSED_LOOP_MAX_MICRO_USD)
                .unwrap()
        );
        let over_by_one = raised
            .allocate(
                payer(5),
                second_session,
                operation(127),
                MICRO_USD_PER_DOLLAR,
                world.consent(),
            )
            .await
            .expect_err("exceeding $1,999 by $1 must be refused");
        assert!(matches!(
            over_by_one,
            FinanceError::Funding(FundingRefusal::SessionPoolCapExceeded)
        ));
        world.finish().await;
    });
}

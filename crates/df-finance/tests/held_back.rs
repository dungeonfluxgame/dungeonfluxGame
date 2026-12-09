#![cfg(not(target_arch = "wasm32"))]

//! Credit kept back after an external refund larger than the available credit (#1974;
//! planning/finance-ledger-research.md 14.4 and 16.14): every path that returns credit to the
//! lot's available key holds it back, an operator (only through the operator role) or a dispute
//! loss ends it, a corrected loss gives it back, and the database refuses an absorbed refund
//! without its debt or bound to another refund. Also the lot balance of reviews (HB13), the
//! system's settlement of reviews on a loss and their reopening on a correction, corrections that
//! never block a payment, an older build's posting completed by the database, the operator's list,
//! the lock order, the cumulative refund keys, the idempotent partial resolution against a really
//! lost acknowledgement, and the upgrade backfill.

mod support;

use serde_json::{Value, json};

use df_commerce::dispute::DisputeOutcome;
use df_commerce::external_refund::{ExternalRefundRequest, plan_external_refund};
use df_commerce::finance_ids::{EntryId, EventId, LotId, OperationKey};
use df_commerce::hold_back::{
    AccountReviewRow, ReviewReason, ReviewResolutionRequest, plan_review_resolution,
};
use df_finance::fakes::{FakeFence, FakeMedia, FakeMembers, SeededIds, SystemClock};
use df_finance::ports::{FenceVerdict, MediaVerdict};
use df_finance::refunds::{ReviewQuery, ReviewResolution, ReviewResolutionOutcome};
use df_finance::service::{FinanceConfig, FinanceService};
use df_finance::settlement::{DisputeFact, DisputeStage, PaymentFacts, RefundFact};
use df_finance::wire::{event_json, parse_dispute_snapshot};

use support::attack::run_event;
use support::world::{CURRENCY, World, operation, payer, purchase};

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
        service_on(self.scratch.connect().await, "df_finance_operator").await
    }

    /// A service acting as `role` whose connection goes through a proxy that drops the
    /// acknowledgement of its first COMMIT after the server committed it, and closes.
    async fn lossy_service(
        &self,
        role: &str,
    ) -> (
        support::world::Service,
        tokio::task::JoinHandle<std::io::Result<()>>,
    ) {
        let backend: u16 = std::env::var("DUNGEONFLUX_FINANCE_PG_PORT")
            .expect("scratch port")
            .parse()
            .expect("port");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("listener");
        let port = listener.local_addr().expect("address").port();
        let proxy = tokio::spawn(support::lost_ack::lose_commit_ack(listener, backend));
        let scratch = self.scratch.config();
        let mut config = tokio_postgres::Config::new();
        config
            .host("127.0.0.1")
            .port(port)
            .user(scratch.get_user().expect("user"))
            .dbname(scratch.get_dbname().expect("database"))
            .ssl_mode(tokio_postgres::config::SslMode::Disable);
        let (client, connection) = config
            .connect(tokio_postgres::NoTls)
            .await
            .expect("through the proxy");
        tokio::spawn(async move {
            let _ended = connection.await;
        });
        (service_on(client, role).await, proxy)
    }
}

/// A service on `client`, acting as `role`, with ids no other service of the test shares.
async fn service_on(client: tokio_postgres::Client, role: &str) -> support::world::Service {
    static SEEDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(7_000);
    client
        .batch_execute(&format!(
            "SET ROLE {role}; SET lock_timeout = '2s'; SET statement_timeout = '30s'"
        ))
        .await
        .expect("role");
    FinanceService::new(
        client,
        FakeFence::new(FenceVerdict::Current),
        FakeMedia::new(MediaVerdict::Admitted),
        FakeMembers::new((1..=6).map(payer)),
        Box::new(SystemClock),
        Box::new(SeededIds::new(
            SEEDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        )),
        FinanceConfig::default(),
    )
}

impl World {
    /// What the lot counts as charged back.
    async fn charged_back(&self) -> i64 {
        self.admin
            .query_one(
                "SELECT charged_back_micro_dollars FROM finance.funding_lot",
                &[],
            )
            .await
            .expect("charged back")
            .get(0)
    }

    /// How many events of `kind` the journal copy holds.
    async fn events_of(&self, kind: &str) -> i64 {
        self.admin
            .query_one(
                "SELECT count(*) FROM finance.pending_event WHERE event_kind = $1",
                &[&kind],
            )
            .await
            .expect("events")
            .get(0)
    }

    /// `(dispute, covered)` of what each dispute settled on `refund_ref` and its corrections have
    /// not reopened, by dispute; disputes with nothing left are not listed.
    async fn settlements(&self, refund_ref: &str) -> Vec<(String, i64)> {
        self.admin
            .query(
                "SELECT dispute_ref, finance.review_settled_by(processor, refund_ref, dispute_ref) \
                   FROM (SELECT DISTINCT processor, refund_ref, dispute_ref \
                           FROM finance.account_review_resolution \
                          WHERE refund_ref = $1 AND dispute_ref IS NOT NULL) d \
                  WHERE finance.review_settled_by(processor, refund_ref, dispute_ref) > 0 \
                  ORDER BY dispute_ref",
                &[&refund_ref],
            )
            .await
            .expect("settlements")
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect()
    }

    /// `(actor_kind, reason, covered)` of every resolution row of `refund_ref`, oldest first.
    async fn resolutions(&self, refund_ref: &str) -> Vec<(String, String, i64)> {
        self.admin
            .query(
                "SELECT actor_kind, reason, covered_micro_dollars \
                   FROM finance.account_review_resolution WHERE refund_ref = $1 \
                  ORDER BY resolved_at_ms, operation_id",
                &[&refund_ref],
            )
            .await
            .expect("resolutions")
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect()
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
        // The review the $7 stood for is settled in the same posting, by the system.
        assert_eq!(
            world.reviews().await,
            vec![(
                "pay_1:re_1".to_owned(),
                7_000_000,
                7_000_000,
                "resolved".to_owned()
            )]
        );
        assert_eq!(
            world.resolutions("pay_1:re_1").await,
            vec![("system".to_owned(), "dispute_lost".to_owned(), 7_000_000)]
        );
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
        // The review the loss settled is open again for the $7 held back once more.
        assert_eq!(
            world.reviews().await,
            vec![("pay_1:re_1".to_owned(), 7_000_000, 0, "open".to_owned())]
        );
        assert_eq!(
            world.resolutions("pay_1:re_1").await,
            vec![
                ("system".to_owned(), "dispute_lost".to_owned(), 7_000_000),
                (
                    "system".to_owned(),
                    "dispute_corrected".to_owned(),
                    7_000_000
                ),
            ]
        );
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
        let Some((world, _service, _lot)) = refunded_world().await else {
            return;
        };
        let review = open_review(&world.operator_service().await).await;
        let partial = resolution(50, 3_000_000, 0);
        // The server commits the first attempt; the proxy drops its COMMIT reply and closes.
        let (mut lossy, proxy) = world.lossy_service("df_finance_operator").await;
        let lost = lossy
            .resolve_account_review(&review, partial.clone())
            .await
            .expect_err("the caller never reads the commit's reply");
        assert!(
            !matches!(lost, df_finance::refunds::ReviewError::Refused(_)),
            "{lost:?}"
        );
        drop(lossy);
        proxy
            .await
            .expect("proxy")
            .expect("proxy dropped the reply");
        assert_eq!(world.owed().await, 4_000_000, "the server committed it");
        // The caller retries the same operation on a fresh connection: applied once.
        let mut retry = world.operator_service().await;
        assert_eq!(
            retry
                .resolve_account_review(&review, partial.clone())
                .await
                .expect("retry"),
            ReviewResolutionOutcome::Replayed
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
fn a_replay_with_another_actor_case_or_approver_is_a_conflict_in_rust_and_in_the_database() {
    support::run(async {
        let Some((world, _service, lot)) = refunded_world().await else {
            return;
        };
        let mut operator = world.operator_service().await;
        let review = open_review(&operator).await;
        let decision = resolution(70, 3_000_000, 0);
        assert!(matches!(
            operator
                .resolve_account_review(&review, decision.clone())
                .await
                .expect("applied"),
            ReviewResolutionOutcome::Applied(_)
        ));
        let mut other_actor = decision.clone();
        other_actor.actor_id = [4; 16];
        let mut other_case = decision.clone();
        other_case.case_ref = "case-other".to_owned();
        let mut other_approver = decision.clone();
        other_approver.approver_id = Some([5; 16]);
        for changed in [other_actor, other_case, other_approver.clone()] {
            let conflict = operator
                .resolve_account_review(&review, changed)
                .await
                .expect_err("the same operation with another decision");
            assert!(
                format!("{conflict:?}").contains("ResolutionConflict"),
                "{conflict:?}"
            );
        }
        // The database's own replay check refuses the other approver too.
        let client = world.scratch.connect().await;
        client
            .batch_execute("SET ROLE df_finance_operator")
            .await
            .expect("operator role");
        let snapshot: String = client
            .query_one(
                "SELECT finance.lock_flow('dispute_open', $1::text::jsonb)::text",
                &[
                    &json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:re_1"})
                        .to_string(),
                ],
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
                event_id: EventId::from_array([0xa3; 16]),
                entry_id: EntryId::from_array([0xa4; 16]),
                operation_id: decision.operation,
                processor: review.processor.clone(),
                refund_ref: review.refund_ref.clone(),
                covered_micro_dollars: decision.covered_micro_dollars,
                release_micro_dollars: 0,
                actor_id: decision.actor_id,
                case_ref: decision.case_ref.clone(),
                approver_id: other_approver.approver_id,
                now_ms: support::attack::now_ms(),
            },
        )
        .expect("plan")
        .expect("open");
        let refused = client
            .query_one(
                "SELECT finance.resolve_account_review($1::text::jsonb)::text",
                &[&event_json(&plan).to_string()],
            )
            .await
            .expect_err("another approver under the same operation");
        assert!(
            refused.to_string().contains("another decision")
                || format!("{refused:?}").contains("another decision"),
            "{refused:?}"
        );
        assert_eq!(world.count("account_review_resolution").await, 1);
        assert_eq!(world.owed().await, 4_000_000);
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
fn an_external_refund_that_absorbs_cash_without_its_debt_or_for_another_refund_is_refused() {
    support::run(async {
        let Some((world, _service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        // $12 against $5 available: $7 absorbed. Keep the owed amount but drop the review row;
        // keep the review row but drop the owed amount; or raise the row of another refund id.
        for (case, equation) in [
            ("no review", "HB8"),
            ("no owed", "HB7"),
            ("other id", "HB8"),
        ] {
            let refused = run_event(
                &world,
                Some((
                    "dispute_open",
                    json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:re_x"}),
                )),
                |snapshot| {
                    let mut event = absorbed_refund(snapshot, "pay_1:re_x");
                    for change in event["changes"].as_array_mut().expect("changes") {
                        let row = change["row"].as_object_mut().expect("row");
                        match case {
                            "no owed" => {
                                row.remove("held_back_owed_micro_dollars");
                            }
                            "other id" if change["kind"] == "account_review_insert" => {
                                change["row"]["refund_ref"] = json!("pay_1:re_other");
                            }
                            _ => {}
                        }
                    }
                    if case == "no review" {
                        strip_changes(&mut event, "account_review_insert");
                    }
                    event
                },
            )
            .await
            .expect_err("refused");
            assert!(
                format!("{refused:?}").contains(equation),
                "{case}: {refused:?}"
            );
        }
        assert_eq!(world.owed().await, 0);
        assert_eq!(world.entries_of("external_refund").await, 0);
        assert_eq!(world.count("account_review").await, 0);
        world.finish().await;
    });
}

/// The current planner's posting of a $12 refund of `refund_ref` against the lot's snapshot.
fn absorbed_refund(snapshot: &Value, refund_ref: &str) -> Value {
    let snapshot = parse_dispute_snapshot(snapshot)
        .expect("snapshot")
        .expect("lot");
    let plan = plan_external_refund(
        &snapshot,
        &ExternalRefundRequest {
            event_id: EventId::from_array([0xd1; 16]),
            entry_id: EntryId::from_array([0xd2; 16]),
            processor: "fake".to_owned(),
            refund_ref: refund_ref.to_owned(),
            booked_before_micro_dollars: 0,
            amount_micro_dollars: 12_000_000,
            now_ms: support::attack::now_ms(),
        },
    )
    .expect("plan")
    .expect("refund");
    event_json(&plan)
}

#[test]
fn an_older_build_s_absorbed_refund_is_accepted_and_completed_by_the_database() {
    support::run(async {
        let Some((world, mut service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        // The previous binary posts the refund without the owed amount and without a review row.
        run_event(
            &world,
            Some((
                "dispute_open",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:old"}),
            )),
            |snapshot| {
                let mut event = absorbed_refund(snapshot, "pay_1:old");
                strip_changes(&mut event, "account_review_insert");
                for change in event["changes"].as_array_mut().expect("changes") {
                    change["row"]
                        .as_object_mut()
                        .expect("row")
                        .remove("held_back_owed_micro_dollars");
                }
                event
            },
        )
        .await
        .expect("an older build's posting is accepted during a rollback window");
        // The database raised the owed amount and the payment's legacy review row itself.
        assert_eq!(world.owed().await, 7_000_000);
        assert_eq!(
            world.reviews().await,
            vec![("legacy:pay_1".to_owned(), 7_000_000, 0, "open".to_owned())]
        );
        assert_eq!(world.entries_of("external_refund").await, 1);
        // And the hold-back applies to it as to any other.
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
fn a_withdrawal_whose_commit_acknowledgement_was_lost_holds_back_once_on_retry() {
    support::run(async {
        let Some((world, _service, _lot)) = refunded_world().await else {
            return;
        };
        // The server commits the withdrawal (and its hold-back); the reply never arrives.
        let (mut lossy, proxy) = world.lossy_service("df_finance").await;
        lossy
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect_err("the caller never reads the commit's reply");
        drop(lossy);
        proxy
            .await
            .expect("proxy")
            .expect("proxy dropped the reply");
        assert_eq!(
            world.entries_of("held_back").await,
            1,
            "the server committed it"
        );
        // The caller retries both calls on a fresh connection.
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
fn a_corrected_loss_that_cancelled_a_pending_refund_gives_it_back_as_credit() {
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
            .request_refund(payer(1), operation(9), 5_000_000, CURRENCY)
            .await
            .expect("refund request");
        assert_eq!(world.natural(2500, None, None, None).await, 5_000_000);
        let lot = world.lots_of(payer(1)).await[0];
        let facts = |stage| {
            [DisputeFact {
                id: "dp_1".to_owned(),
                micro_dollars: 20_000_000,
                stage,
            }]
        };
        let lost = facts(DisputeStage::Lost);
        service
            .settle_payment(None, &dispute_facts(&lost))
            .await
            .expect("lost");
        // The $20 loss took the $15 spendable and the $5 pending refund.
        assert_eq!(world.natural(2110, None, Some(lot), None).await, 0);
        assert_eq!(world.natural(2500, None, None, None).await, 0);
        let released = facts(DisputeStage::Released);
        for _ in 0..2 {
            service
                .settle_payment(None, &dispute_facts(&released))
                .await
                .expect("a corrected loss settles, never blocks the payment");
        }
        // Both parts come back to the wallet, once; nothing is left as loss.
        assert_eq!(world.natural(2110, None, Some(lot), None).await, 20_000_000);
        assert_eq!(world.line_sum(5500).await, 0);
        assert_eq!(world.entries_of("dispute_correction").await, 1);
        assert_eq!(world.count("account_review").await, 0);
        world.finish().await;
    });
}

fn facts_with<'a>(disputes: &'a [DisputeFact], refunds: &'a [RefundFact]) -> PaymentFacts<'a> {
    PaymentFacts {
        processors: &["fake"],
        payment_ref: "pay_1",
        disputes,
        refunds,
    }
}

fn dispute_facts(disputes: &[DisputeFact]) -> PaymentFacts<'_> {
    PaymentFacts {
        processors: &["fake"],
        payment_ref: "pay_1",
        disputes,
        refunds: &[],
    }
}

#[test]
fn a_correction_its_loss_cannot_account_for_is_booked_apart_and_reviewed_never_blocked() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "pay_1", 20_000_000))
            .await
            .expect("purchase");
        let lot = world.lots_of(payer(1)).await[0];
        let facts = |first: DisputeStage| {
            [
                DisputeFact {
                    id: "dp_1".to_owned(),
                    micro_dollars: 15_000_000,
                    stage: first,
                },
                DisputeFact {
                    id: "dp_2".to_owned(),
                    micro_dollars: 3_000_000,
                    stage: DisputeStage::Lost,
                },
            ]
        };
        service
            .settle_payment(None, &dispute_facts(&facts(DisputeStage::Lost)))
            .await
            .expect("lost");
        assert_eq!(world.charged_back().await, 18_000_000);
        // The ledger's row of dp_1 says $2 more than its loss posting took (a record the loss's own
        // parts cannot account for).
        world
            .seed(
                "UPDATE finance.dispute \
                    SET disputed_micro_dollars = disputed_micro_dollars + 2000000 \
                  WHERE dispute_ref = 'loss:pay_1:dp_1'",
            )
            .await;
        let released = facts(DisputeStage::Released);
        for _ in 0..2 {
            service
                .settle_payment(None, &dispute_facts(&released))
                .await
                .expect("the payment settles");
        }
        // dp_1's $15 comes back as credit; the $2 is a recovered loss in its own entry, reviewed.
        assert_eq!(world.natural(2110, None, Some(lot), None).await, 17_000_000);
        assert_eq!(world.line_sum(5500).await, -2_000_000);
        assert_eq!(world.entries_of("dispute_correction").await, 1);
        assert_eq!(world.entries_of("dispute_recovery").await, 1);
        // dp_2's $3 is still what the lot counts as charged back: the $2 reduced nothing.
        assert_eq!(world.charged_back().await, 3_000_000);
        assert_eq!(
            world.reviews().await,
            vec![(
                "loss:pay_1:dp_1".to_owned(),
                2_000_000,
                0,
                "open".to_owned()
            )]
        );
        // An operator resolves it; it owes and releases nothing.
        let mut operator = world.operator_service().await;
        let review = open_review(&operator).await;
        assert_eq!(review.reason, ReviewReason::DisputeCorrectionUnbooked);
        assert!(
            operator
                .resolve_account_review(&review, resolution(80, 2_000_000, 1))
                .await
                .is_err(),
            "a correction review releases nothing"
        );
        assert!(matches!(
            operator
                .resolve_account_review(&review, resolution(81, 2_000_000, 0))
                .await
                .expect("resolve"),
            ReviewResolutionOutcome::Applied(_)
        ));
        assert_eq!(world.reviews().await[0].3, "resolved");
        assert_eq!(world.owed().await, 0);
        world.finish().await;
    });
}

#[test]
fn a_correction_reopens_only_what_its_own_dispute_settled_never_an_operator_resolution() {
    support::run(async {
        let Some((world, mut service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        // re_a absorbs $1 (review A), re_b absorbs $4 (review B); the table frees $15: $5
        // held back.
        let refunds = [refund("re_a", 6_000_000), refund("re_b", 4_000_000)];
        service
            .settle_payment(None, &refund_facts(&refunds))
            .await
            .expect("refunds");
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        // An operator resolves B, releasing its $4: $1 stays held back, for A.
        let mut operator = world.operator_service().await;
        let reviews = operator
            .open_account_reviews(payer(1))
            .await
            .expect("reviews");
        let review_b = reviews
            .iter()
            .find(|review| review.refund_ref == "pay_1:re_b")
            .expect("B");
        operator
            .resolve_account_review(review_b, resolution(91, 4_000_000, 4_000_000))
            .await
            .expect("resolve B");
        let facts = |stage| {
            [DisputeFact {
                id: "dp_1".to_owned(),
                micro_dollars: 15_000_000,
                stage,
            }]
        };
        // A $15 loss takes the $14 spendable and the $1 held back: it settles A, the only open one.
        let lost = facts(DisputeStage::Lost);
        service
            .settle_payment(None, &facts_with(&lost, &refunds))
            .await
            .expect("lost");
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 0);
        assert_eq!(
            world.reviews().await,
            vec![
                (
                    "pay_1:re_a".to_owned(),
                    1_000_000,
                    1_000_000,
                    "resolved".to_owned()
                ),
                (
                    "pay_1:re_b".to_owned(),
                    4_000_000,
                    4_000_000,
                    "resolved".to_owned()
                ),
            ]
        );
        // The correction gives the $1 back to held-back and reopens A; the operator's B stays.
        let released = facts(DisputeStage::Released);
        service
            .settle_payment(None, &facts_with(&released, &refunds))
            .await
            .expect("corrected");
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 1_000_000);
        assert_eq!(
            world.reviews().await,
            vec![
                ("pay_1:re_a".to_owned(), 1_000_000, 0, "open".to_owned()),
                (
                    "pay_1:re_b".to_owned(),
                    4_000_000,
                    4_000_000,
                    "resolved".to_owned()
                ),
            ]
        );
        assert_eq!(
            world.resolutions("pay_1:re_b").await,
            vec![(
                "operator".to_owned(),
                "operator_decision".to_owned(),
                4_000_000
            )]
        );
        world.finish().await;
    });
}

#[test]
fn an_older_build_s_dispute_loss_that_consumed_held_back_credit_is_repaired_in_its_transaction() {
    support::run(async {
        let Some((world, mut service, lot)) = refunded_world().await else {
            return;
        };
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        service
            .open_dispute(lot, "fake", "dp_old", 15_000_000, 0)
            .await
            .expect("open");
        // The previous binary closes the loss consuming the $7 held back without moving the review.
        run_event(
            &world,
            Some((
                "dispute_close",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "dp_old"}),
            )),
            |snapshot| {
                let snapshot = parse_dispute_snapshot(snapshot)
                    .expect("snapshot")
                    .expect("lot");
                let plan = df_commerce::dispute::plan_dispute_close(
                    &snapshot,
                    &df_commerce::dispute::DisputeCloseRequest {
                        event_id: EventId::from_array([0xb5; 16]),
                        entry_id: EntryId::from_array([0xb6; 16]),
                        processor: "fake".to_owned(),
                        dispute_ref: "dp_old".to_owned(),
                        outcome: DisputeOutcome::Lost {
                            disputed_micro_dollars: 15_000_000,
                        },
                        now_ms: support::attack::now_ms(),
                    },
                )
                .expect("plan")
                .expect("open dispute");
                let mut event = event_json(&plan);
                strip_changes(&mut event, "account_review_update");
                strip_changes(&mut event, "account_review_resolution_insert");
                event
            },
        )
        .await
        .expect("an older build's loss is accepted during a rollback window");
        // The database settled the review by the dispute's name in the same transaction.
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 0);
        assert_eq!(world.reviews().await[0].3, "resolved");
        assert_eq!(
            world.resolutions("pay_1:re_1").await,
            vec![("system".to_owned(), "dispute_lost".to_owned(), 7_000_000)]
        );
        assert_eq!(world.events_of("held_back_reviews_repaired").await, 1);
        world.finish().await;
    });
}

/// The dispute lock flow's document as a build before 0085 read it: no `dispute_settlements`.
fn before_0085(snapshot: &Value) -> Value {
    let mut snapshot = snapshot.clone();
    if snapshot.get("dispute_settlements").is_none() {
        snapshot["dispute_settlements"] = json!([]);
    }
    snapshot
}

/// A lost dispute of `amount` as an older build posted it: opened, then closed consuming what it
/// takes (held-back credit included). A 0077-era build (`round_4` false) moves no review; a
/// round-4 build settles reviews with system rows that name no dispute. Ids from `tag`.
async fn older_build_loss(
    world: &World,
    lot: LotId,
    dispute_ref: &str,
    amount: u64,
    tag: u8,
    round_4: bool,
) {
    let flow = |name| {
        Some((
            name,
            json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": dispute_ref}),
        ))
    };
    run_event(world, flow("dispute_open"), |snapshot| {
        let snapshot = parse_dispute_snapshot(&before_0085(snapshot))
            .expect("snapshot")
            .expect("lot");
        let plan = df_commerce::dispute::plan_dispute_open(
            &snapshot,
            &df_commerce::dispute::DisputeOpenRequest {
                event_id: EventId::from_array([tag; 16]),
                freeze_entry_id: EntryId::from_array([tag + 1; 16]),
                withheld_entry_id: EntryId::from_array([tag + 2; 16]),
                processor: "fake".to_owned(),
                dispute_ref: dispute_ref.to_owned(),
                disputed_micro_dollars: amount,
                fee_micro_dollars: 0,
                now_ms: support::attack::now_ms(),
            },
        )
        .expect("plan")
        .expect("open");
        event_json(&plan)
    })
    .await
    .expect("an older build's dispute open");
    run_event(world, flow("dispute_close"), |snapshot| {
        let snapshot = parse_dispute_snapshot(&before_0085(snapshot))
            .expect("snapshot")
            .expect("lot");
        let plan = df_commerce::dispute::plan_dispute_close(
            &snapshot,
            &df_commerce::dispute::DisputeCloseRequest {
                event_id: EventId::from_array([tag + 3; 16]),
                entry_id: EntryId::from_array([tag + 4; 16]),
                processor: "fake".to_owned(),
                dispute_ref: dispute_ref.to_owned(),
                outcome: DisputeOutcome::Lost {
                    disputed_micro_dollars: amount,
                },
                now_ms: support::attack::now_ms(),
            },
        )
        .expect("plan")
        .expect("open dispute");
        let mut event = event_json(&plan);
        if round_4 {
            as_round_4(&mut event);
        } else {
            strip_changes(&mut event, "account_review_update");
            strip_changes(&mut event, "account_review_resolution_insert");
        }
        event
    })
    .await
    .expect("an older build's loss");
}

/// A database that ran 0077 and none of the later hold-back migrations: a $20 purchase with $15 on
/// the table, then a $12 refund ($5 available, $7 absorbed into the refund's own review).
async fn world_before_0080() -> Option<(World, support::world::Service, LotId)> {
    let world = World::open_without(&["0080", "0085"]).await?;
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
    let lot = world.lots_of(payer(1)).await[0];
    run_event(
        &world,
        Some((
            "dispute_open",
            json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:re_1"}),
        )),
        |snapshot| absorbed_refund(&before_0085(snapshot), "pay_1:re_1"),
    )
    .await
    .expect("the 0077-era refund");
    assert_eq!(world.owed().await, 7_000_000);
    Some((world, service, lot))
}

#[test]
fn the_upgrade_from_round_4_settles_two_losses_on_one_review_with_one_update() {
    support::run(async {
        let Some((world, mut service, lot)) = world_before_0080().await else {
            return;
        };
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 7_000_000);
        // Two losses consume the $7 held back, $2 then $5; the review stays open at $7.
        older_build_loss(&world, lot, "dp_1", 10_000_000, 0x60, false).await;
        older_build_loss(&world, lot, "dp_2", 5_000_000, 0x70, false).await;
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 0);
        assert_eq!(
            world.reviews().await,
            vec![("pay_1:re_1".to_owned(), 7_000_000, 0, "open".to_owned())]
        );
        // The upgrade: 0080 as round 4 shipped it, then 0085.
        world
            .scratch
            .apply(&["0080", "0085"])
            .await
            .expect("the upgrade applies");
        assert_eq!(
            world.reviews().await,
            vec![(
                "pay_1:re_1".to_owned(),
                7_000_000,
                7_000_000,
                "resolved".to_owned()
            )]
        );
        assert_eq!(
            world.settlements("pay_1:re_1").await,
            vec![
                ("dp_1".to_owned(), 2_000_000),
                ("dp_2".to_owned(), 5_000_000)
            ]
        );
        assert_eq!(world.events_of("held_back_reviews_repaired").await, 1);
        // The lot balances: a later posting on it passes HB13.
        service
            .settle_payment(None, &refund_facts(&[refund("re_1", 12_000_000)]))
            .await
            .expect("a settlement after the upgrade");
        world.finish().await;
    });
}

#[test]
fn the_upgrade_from_round_4_merges_per_booking_legacy_reviews_into_the_payment_s_one_review() {
    support::run(async {
        let Some((world, _service, lot)) = world_before_0080().await else {
            return;
        };
        // 0077 as databases first ran it raised one `legacy:<entry>` row per older-build booking.
        world
            .seed(&format!(
                "UPDATE finance.account_review SET refund_ref = 'legacy:' || repeat('ab', 16), \
                        shortfall_micro_dollars = 3000000; \
                 INSERT INTO finance.account_review (processor, refund_ref, payer_account_id, \
                        lot_id, reason, shortfall_micro_dollars, raised_at_ms) \
                 SELECT processor, 'legacy:' || repeat('cd', 16), payer_account_id, lot_id, \
                        reason, \
                        4000000, raised_at_ms FROM finance.account_review WHERE lot_id = '\\x{}'",
                lot.hex()
            ))
            .await;
        world
            .scratch
            .apply(&["0080", "0085"])
            .await
            .expect("the upgrade applies");
        assert_eq!(
            world.reviews().await,
            vec![
                (
                    "legacy:".to_owned() + &"ab".repeat(16),
                    3_000_000,
                    3_000_000,
                    "resolved".to_owned()
                ),
                (
                    "legacy:".to_owned() + &"cd".repeat(16),
                    4_000_000,
                    4_000_000,
                    "resolved".to_owned()
                ),
                ("legacy:pay_1".to_owned(), 7_000_000, 0, "open".to_owned()),
            ]
        );
        assert_eq!(
            world
                .resolutions(&("legacy:".to_owned() + &"ab".repeat(16)))
                .await,
            vec![("system".to_owned(), "review_merged".to_owned(), 3_000_000)]
        );
        assert_eq!(world.events_of("held_back_reviews_repaired").await, 1);
        world.finish().await;
    });
}

/// Removes `dispute_ref` from every resolution row of `event`, as a round-4 build wrote them.
fn as_round_4(event: &mut Value) {
    for change in event["changes"].as_array_mut().expect("changes") {
        if change["kind"] == "account_review_resolution_insert" {
            change["row"]
                .as_object_mut()
                .expect("row")
                .remove("dispute_ref");
        }
    }
}

#[test]
fn a_round_4_build_s_loss_and_correction_are_adapted_and_move_reviews_by_the_dispute_s_name() {
    support::run(async {
        let Some((world, mut service, lot)) = refunded_world().await else {
            return;
        };
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        service
            .open_dispute(lot, "fake", "dp_1", 15_000_000, 0)
            .await
            .expect("open");
        let flow = || {
            Some((
                "dispute_close",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "dp_1"}),
            ))
        };
        // A round-4 build loses dp_1: it settles the review with a system row naming no dispute.
        run_event(&world, flow(), |snapshot| {
            let snapshot = parse_dispute_snapshot(snapshot)
                .expect("snapshot")
                .expect("lot");
            let plan = df_commerce::dispute::plan_dispute_close(
                &snapshot,
                &df_commerce::dispute::DisputeCloseRequest {
                    event_id: EventId::from_array([0xa1; 16]),
                    entry_id: EntryId::from_array([0xa2; 16]),
                    processor: "fake".to_owned(),
                    dispute_ref: "dp_1".to_owned(),
                    outcome: DisputeOutcome::Lost {
                        disputed_micro_dollars: 15_000_000,
                    },
                    now_ms: support::attack::now_ms(),
                },
            )
            .expect("plan")
            .expect("open dispute");
            let mut event = event_json(&plan);
            as_round_4(&mut event);
            event
        })
        .await
        .expect("a round-4 loss is accepted");
        assert_eq!(
            world.reviews().await,
            vec![(
                "pay_1:re_1".to_owned(),
                7_000_000,
                7_000_000,
                "resolved".to_owned()
            )]
        );
        assert_eq!(
            world.settlements("pay_1:re_1").await,
            vec![("dp_1".to_owned(), 7_000_000)]
        );
        // The same build corrects the loss: the $7 goes back to held-back and the review reopens,
        // again with rows naming no dispute.
        run_event(&world, flow(), |snapshot| {
            let snapshot = parse_dispute_snapshot(snapshot)
                .expect("snapshot")
                .expect("lot");
            let plan = df_commerce::dispute_correction::plan_dispute_correction(
                &snapshot,
                &df_commerce::dispute_correction::DisputeCorrectionRequest {
                    event_id: EventId::from_array([0xa3; 16]),
                    entry_id: EntryId::from_array([0xa4; 16]),
                    processor: "fake".to_owned(),
                    dispute_ref: "dp_1".to_owned(),
                    correction_key: "0:0:0".to_owned(),
                    restore_credit_micro_dollars: 8_000_000,
                    restore_held_back_micro_dollars: 7_000_000,
                    restore_loss_micro_dollars: 0,
                    unbooked_micro_dollars: 0,
                    unbooked_entry_id: EntryId::from_array([0xa5; 16]),
                    now_ms: support::attack::now_ms(),
                },
            )
            .expect("plan")
            .expect("correction");
            let mut event = event_json(&plan);
            as_round_4(&mut event);
            event
        })
        .await
        .expect("a round-4 correction is accepted");
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 7_000_000);
        assert_eq!(
            world.reviews().await,
            vec![("pay_1:re_1".to_owned(), 7_000_000, 0, "open".to_owned())]
        );
        assert_eq!(world.settlements("pay_1:re_1").await, Vec::new());
        assert_eq!(world.events_of("held_back_reviews_repaired").await, 2);
        world.finish().await;
    });
}

/// A database that recorded round 4's 0080 and not 0085: a $12 refund absorbed $7, the table
/// was withdrawn ($7 held back), and the round-4 build lost dp_1 for $15 (frozen $8, then the $7
/// held back), settling the review with a system row that names no dispute.
async fn round_4_world_after_a_loss() -> Option<(World, LotId)> {
    let world = World::open_without(&["0085"]).await?;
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
    let lot = world.lots_of(payer(1)).await[0];
    let flow = |name, dispute_ref| {
        Some((
            name,
            json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": dispute_ref}),
        ))
    };
    run_event(&world, flow("dispute_open", "pay_1:re_1"), |snapshot| {
        absorbed_refund(&before_0085(snapshot), "pay_1:re_1")
    })
    .await
    .expect("refund");
    service
        .withdraw_allocation(payer(1), world.session, operation(2))
        .await
        .expect("withdraw");
    // The round-4 build loses dp_1 for $15: frozen $8, then the $7 held back, settling the
    // review with a system row that names no dispute.
    run_event(&world, flow("dispute_open", "dp_1"), |snapshot| {
        let snapshot = parse_dispute_snapshot(&before_0085(snapshot))
            .expect("snapshot")
            .expect("lot");
        let plan = df_commerce::dispute::plan_dispute_open(
            &snapshot,
            &df_commerce::dispute::DisputeOpenRequest {
                event_id: EventId::from_array([0x41; 16]),
                freeze_entry_id: EntryId::from_array([0x42; 16]),
                withheld_entry_id: EntryId::from_array([0x43; 16]),
                processor: "fake".to_owned(),
                dispute_ref: "dp_1".to_owned(),
                disputed_micro_dollars: 15_000_000,
                fee_micro_dollars: 0,
                now_ms: support::attack::now_ms(),
            },
        )
        .expect("plan")
        .expect("open");
        event_json(&plan)
    })
    .await
    .expect("open");
    run_event(&world, flow("dispute_close", "dp_1"), |snapshot| {
        let snapshot = parse_dispute_snapshot(&before_0085(snapshot))
            .expect("snapshot")
            .expect("lot");
        let plan = df_commerce::dispute::plan_dispute_close(
            &snapshot,
            &df_commerce::dispute::DisputeCloseRequest {
                event_id: EventId::from_array([0x44; 16]),
                entry_id: EntryId::from_array([0x45; 16]),
                processor: "fake".to_owned(),
                dispute_ref: "dp_1".to_owned(),
                outcome: DisputeOutcome::Lost {
                    disputed_micro_dollars: 15_000_000,
                },
                now_ms: support::attack::now_ms(),
            },
        )
        .expect("plan")
        .expect("open dispute");
        let mut event = event_json(&plan);
        as_round_4(&mut event);
        event
    })
    .await
    .expect("the round-4 loss");
    Some((world, lot))
}

#[test]
fn a_database_that_recorded_round_4_s_0080_names_its_settlements_dispute_on_upgrade() {
    support::run(async {
        let Some((world, lot)) = round_4_world_after_a_loss().await else {
            return;
        };
        let flow = |name, dispute_ref| {
            Some((
                name,
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": dispute_ref}),
            ))
        };
        world
            .scratch
            .apply(&["0085"])
            .await
            .expect("the upgrade applies");
        // The row takes dp_1 from its event in the journal, so the current build's correction of
        // dp_1 reopens what dp_1 settled.
        assert_eq!(
            world.settlements("pay_1:re_1").await,
            vec![("dp_1".to_owned(), 7_000_000)]
        );
        run_event(&world, flow("dispute_close", "dp_1"), |snapshot| {
            let snapshot = parse_dispute_snapshot(snapshot)
                .expect("snapshot")
                .expect("lot");
            let plan = df_commerce::dispute_correction::plan_dispute_correction(
                &snapshot,
                &df_commerce::dispute_correction::DisputeCorrectionRequest {
                    event_id: EventId::from_array([0x46; 16]),
                    entry_id: EntryId::from_array([0x47; 16]),
                    processor: "fake".to_owned(),
                    dispute_ref: "dp_1".to_owned(),
                    correction_key: "0:0:0".to_owned(),
                    restore_credit_micro_dollars: 8_000_000,
                    restore_held_back_micro_dollars: 7_000_000,
                    restore_loss_micro_dollars: 0,
                    unbooked_micro_dollars: 0,
                    unbooked_entry_id: EntryId::from_array([0x48; 16]),
                    now_ms: support::attack::now_ms(),
                },
            )
            .expect("plan")
            .expect("correction");
            event_json(&plan)
        })
        .await
        .expect("the current build's correction");
        assert_eq!(
            world.reviews().await,
            vec![("pay_1:re_1".to_owned(), 7_000_000, 0, "open".to_owned())]
        );
        world.finish().await;
    });
}

#[test]
fn a_round_4_settlement_whose_event_is_not_in_the_journal_stops_the_upgrade_by_name() {
    support::run(async {
        let Some((world, _lot)) = round_4_world_after_a_loss().await else {
            return;
        };
        let operation: String = world
            .admin
            .query_one(
                "SELECT encode(operation_id, 'hex') FROM finance.account_review_resolution",
                &[],
            )
            .await
            .expect("the round-4 row")
            .get(0);
        world
            .seed("DELETE FROM finance.pending_event WHERE event_kind = 'dispute_closed'")
            .await;
        let refused = world
            .scratch
            .apply(&["0085"])
            .await
            .expect_err("the upgrade stops");
        assert_eq!(support::sqlstate(&refused).as_deref(), Some("FN003"));
        let message = refused
            .as_db_error()
            .map(|db| db.message().to_owned())
            .unwrap_or_default();
        assert!(
            message.contains("name no dispute and their event is not in finance.pending_event")
                && message.contains(&format!("(first operation {operation})")),
            "{message}"
        );
        // Nothing of 0085 was applied: the row is still the round-4 one, and HB13 still holds.
        assert_eq!(world.count("account_review_resolution").await, 1);
        world.finish().await;
    });
}

#[test]
fn the_upgrade_settles_only_the_held_back_credit_each_loss_still_holds_after_its_corrections() {
    support::run(async {
        let Some((world, mut service, lot)) = world_before_0080().await else {
            return;
        };
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        // D1 takes $2 of the $7 held back, D2 the other $5; then an older build corrects D2 and
        // gives its $5 back to held-back, without moving the review.
        older_build_loss(&world, lot, "dp_1", 10_000_000, 0x60, false).await;
        older_build_loss(&world, lot, "dp_2", 5_000_000, 0x70, false).await;
        run_event(
            &world,
            Some((
                "dispute_close",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "dp_2"}),
            )),
            |snapshot| {
                let snapshot = parse_dispute_snapshot(&before_0085(snapshot))
                    .expect("snapshot")
                    .expect("lot");
                let plan = df_commerce::dispute_correction::plan_dispute_correction(
                    &snapshot,
                    &df_commerce::dispute_correction::DisputeCorrectionRequest {
                        event_id: EventId::from_array([0x80; 16]),
                        entry_id: EntryId::from_array([0x81; 16]),
                        processor: "fake".to_owned(),
                        dispute_ref: "dp_2".to_owned(),
                        correction_key: "0:0:0".to_owned(),
                        restore_credit_micro_dollars: 0,
                        restore_held_back_micro_dollars: 5_000_000,
                        restore_loss_micro_dollars: 0,
                        unbooked_micro_dollars: 0,
                        unbooked_entry_id: EntryId::from_array([0x82; 16]),
                        now_ms: support::attack::now_ms(),
                    },
                )
                .expect("plan")
                .expect("correction");
                let mut event = event_json(&plan);
                strip_changes(&mut event, "account_review_insert");
                strip_changes(&mut event, "account_review_update");
                strip_changes(&mut event, "account_review_resolution_insert");
                event
            },
        )
        .await
        .expect("the older build's correction of dp_2");
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 5_000_000);
        world
            .scratch
            .apply(&["0080", "0085"])
            .await
            .expect("the upgrade applies");
        // Only D1's $2 is still taken: it is settled under D1, never under the corrected D2.
        assert_eq!(
            world.reviews().await,
            vec![(
                "pay_1:re_1".to_owned(),
                7_000_000,
                2_000_000,
                "open".to_owned()
            )]
        );
        assert_eq!(
            world.settlements("pay_1:re_1").await,
            vec![("dp_1".to_owned(), 2_000_000)]
        );
        world.finish().await;
    });
}

#[test]
fn a_refund_after_the_cutover_never_inherits_an_unrelated_booking_of_an_older_build() {
    support::run(async {
        let Some((world, mut service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        // Before the cutover an older build booked re_z's $12 under the payment alone (its key
        // `pay_1:0`, the cash journaled before it): `legacy:pay_1` holds the $7 it absorbed.
        run_event(
            &world,
            Some((
                "dispute_open",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:0"}),
            )),
            |snapshot| {
                let mut event = absorbed_refund(snapshot, "pay_1:0");
                strip_changes(&mut event, "account_review_insert");
                for change in event["changes"].as_array_mut().expect("changes") {
                    change["row"]
                        .as_object_mut()
                        .expect("row")
                        .remove("held_back_owed_micro_dollars");
                }
                event
            },
        )
        .await
        .expect("older build's posting");
        // After it, re_a ($3) arrives; it sorts before re_z, and still gets its own review.
        service
            .settle_payment(
                None,
                &refund_facts(&[refund("re_a", 3_000_000), refund("re_z", 12_000_000)]),
            )
            .await
            .expect("refund");
        assert_eq!(
            world.reviews().await,
            vec![
                ("legacy:pay_1".to_owned(), 7_000_000, 0, "open".to_owned()),
                ("pay_1:re_a".to_owned(), 3_000_000, 0, "open".to_owned()),
            ]
        );
        assert_eq!(world.entries_of("external_refund").await, 2);
        // A refund the older booking could be either of stays on the legacy review: two $12 refunds
        // and one $12 older booking leave $12 unattributed, booked once on `legacy:pay_1`.
        service
            .settle_payment(
                None,
                &refund_facts(&[
                    refund("re_a", 3_000_000),
                    refund("re_y", 12_000_000),
                    refund("re_z", 12_000_000),
                ]),
            )
            .await
            .expect("an ambiguous refund");
        assert_eq!(
            world.reviews().await,
            vec![
                ("legacy:pay_1".to_owned(), 19_000_000, 0, "open".to_owned()),
                ("pay_1:re_a".to_owned(), 3_000_000, 0, "open".to_owned()),
            ]
        );
        assert_eq!(world.entries_of("external_refund").await, 3);
        world.finish().await;
    });
}

/// A refund of `amount` of `refund_ref`, posted by the current planner against `snapshot` (a
/// build before 0085's document is accepted), with event and entry ids from `tag`.
fn refund_posting(snapshot: &Value, refund_ref: &str, amount: u64, tag: u8) -> Value {
    let snapshot = parse_dispute_snapshot(&before_0085(snapshot))
        .expect("snapshot")
        .expect("lot");
    let plan = plan_external_refund(
        &snapshot,
        &ExternalRefundRequest {
            event_id: EventId::from_array([tag; 16]),
            entry_id: EntryId::from_array([tag + 1; 16]),
            processor: "fake".to_owned(),
            refund_ref: refund_ref.to_owned(),
            booked_before_micro_dollars: 0,
            amount_micro_dollars: amount,
            now_ms: support::attack::now_ms(),
        },
    )
    .expect("plan")
    .expect("refund");
    event_json(&plan)
}

#[test]
fn the_upgrade_moves_a_round_4_correction_to_the_review_its_own_dispute_settled() {
    support::run(async {
        let Some(world) = World::open_without(&["0085"]).await else {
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
        let lot = world.lots_of(payer(1)).await[0];
        let flow = |name, dispute_ref| {
            Some((
                name,
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": dispute_ref}),
            ))
        };
        // Review A ($3 of re_a's $8) and review B (all of re_b's $3); the table frees $15, $6 held.
        run_event(&world, flow("dispute_open", "pay_1:re_a"), |snapshot| {
            refund_posting(snapshot, "pay_1:re_a", 8_000_000, 0x20)
        })
        .await
        .expect("re_a");
        run_event(&world, flow("dispute_open", "pay_1:re_b"), |snapshot| {
            refund_posting(snapshot, "pay_1:re_b", 3_000_000, 0x22)
        })
        .await
        .expect("re_b");
        service
            .withdraw_allocation(payer(1), world.session, operation(2))
            .await
            .expect("withdraw");
        assert_eq!(world.natural(2160, None, Some(lot), None).await, 6_000_000);
        // A round-4 build: D1 ($9 frozen, $3 held) settles B, D2 ($3 held) settles A.
        older_build_loss(&world, lot, "dp_1", 12_000_000, 0x60, true).await;
        older_build_loss(&world, lot, "dp_2", 3_000_000, 0x70, true).await;
        // Its correction of D1 gives the $3 back and reopens A, the first resolved review it met,
        // though D2 settled A and D1 settled B.
        run_event(&world, flow("dispute_close", "dp_1"), |snapshot| {
            let mut document = before_0085(snapshot);
            document["dispute_settlements"] = json!([{
                "processor": "fake",
                "refund_ref": "pay_1:re_a",
                "micro_dollars": 3_000_000,
            }]);
            let snapshot = parse_dispute_snapshot(&document)
                .expect("snapshot")
                .expect("lot");
            let plan = df_commerce::dispute_correction::plan_dispute_correction(
                &snapshot,
                &df_commerce::dispute_correction::DisputeCorrectionRequest {
                    event_id: EventId::from_array([0x80; 16]),
                    entry_id: EntryId::from_array([0x81; 16]),
                    processor: "fake".to_owned(),
                    dispute_ref: "dp_1".to_owned(),
                    correction_key: "0:0:0".to_owned(),
                    restore_credit_micro_dollars: 0,
                    restore_held_back_micro_dollars: 3_000_000,
                    restore_loss_micro_dollars: 0,
                    unbooked_micro_dollars: 0,
                    unbooked_entry_id: EntryId::from_array([0x82; 16]),
                    now_ms: support::attack::now_ms(),
                },
            )
            .expect("plan")
            .expect("correction");
            let mut event = event_json(&plan);
            as_round_4(&mut event);
            event
        })
        .await
        .expect("the round-4 correction");
        assert_eq!(
            world.reviews().await,
            vec![
                ("pay_1:re_a".to_owned(), 3_000_000, 0, "open".to_owned()),
                (
                    "pay_1:re_b".to_owned(),
                    3_000_000,
                    3_000_000,
                    "resolved".to_owned()
                ),
            ]
        );
        world
            .scratch
            .apply(&["0085"])
            .await
            .expect("the upgrade applies");
        // D1's correction now reopens B, the review D1 settled; A is D2's settlement again.
        assert_eq!(
            world.reviews().await,
            vec![
                (
                    "pay_1:re_a".to_owned(),
                    3_000_000,
                    3_000_000,
                    "resolved".to_owned()
                ),
                ("pay_1:re_b".to_owned(), 3_000_000, 0, "open".to_owned()),
            ]
        );
        assert_eq!(
            world.settlements("pay_1:re_a").await,
            vec![("dp_2".to_owned(), 3_000_000)]
        );
        assert_eq!(world.settlements("pay_1:re_b").await, Vec::new());
        // So the current build's correction of D2 reopens A, and raises no separate review.
        run_event(&world, flow("dispute_close", "dp_2"), |snapshot| {
            let snapshot = parse_dispute_snapshot(snapshot)
                .expect("snapshot")
                .expect("lot");
            let plan = df_commerce::dispute_correction::plan_dispute_correction(
                &snapshot,
                &df_commerce::dispute_correction::DisputeCorrectionRequest {
                    event_id: EventId::from_array([0x83; 16]),
                    entry_id: EntryId::from_array([0x84; 16]),
                    processor: "fake".to_owned(),
                    dispute_ref: "dp_2".to_owned(),
                    correction_key: "0:0:0".to_owned(),
                    restore_credit_micro_dollars: 0,
                    restore_held_back_micro_dollars: 3_000_000,
                    restore_loss_micro_dollars: 0,
                    unbooked_micro_dollars: 0,
                    unbooked_entry_id: EntryId::from_array([0x85; 16]),
                    now_ms: support::attack::now_ms(),
                },
            )
            .expect("plan")
            .expect("correction");
            event_json(&plan)
        })
        .await
        .expect("the current build's correction of D2");
        assert_eq!(
            world.reviews().await,
            vec![
                ("pay_1:re_a".to_owned(), 3_000_000, 0, "open".to_owned()),
                ("pay_1:re_b".to_owned(), 3_000_000, 0, "open".to_owned()),
            ]
        );
        world.finish().await;
    });
}

#[test]
fn an_older_refund_that_grew_and_a_new_one_of_its_old_size_stay_on_the_legacy_review() {
    support::run(async {
        let Some((world, mut service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        // Before the cutover an older build booked re_z's $12 under the payment alone.
        run_event(
            &world,
            Some((
                "dispute_open",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:0"}),
            )),
            |snapshot| {
                let mut event = absorbed_refund(snapshot, "pay_1:0");
                strip_changes(&mut event, "account_review_insert");
                for change in event["changes"].as_array_mut().expect("changes") {
                    change["row"]
                        .as_object_mut()
                        .expect("row")
                        .remove("held_back_owed_micro_dollars");
                }
                event
            },
        )
        .await
        .expect("older build's posting");
        // re_z grows to $14 and re_a arrives at $12: the $12 booking could be either, so nothing
        // is guessed: what is unbooked ($14) goes on the legacy review, no refund gets a row.
        service
            .settle_payment(
                None,
                &refund_facts(&[refund("re_a", 12_000_000), refund("re_z", 14_000_000)]),
            )
            .await
            .expect("refunds");
        assert_eq!(
            world.reviews().await,
            vec![("legacy:pay_1".to_owned(), 21_000_000, 0, "open".to_owned())]
        );
        assert_eq!(world.entries_of("external_refund").await, 2);
        // A second settlement of the same facts books nothing again.
        service
            .settle_payment(
                None,
                &refund_facts(&[refund("re_a", 12_000_000), refund("re_z", 14_000_000)]),
            )
            .await
            .expect("the same facts again");
        assert_eq!(world.entries_of("external_refund").await, 2);
        world.finish().await;
    });
}

#[test]
fn a_new_refund_with_its_own_id_gets_its_own_review_beside_the_payment_s_legacy_one() {
    support::run(async {
        let Some((world, mut service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        // The previous binary booked $12 of re_1 under the payment alone: `legacy:pay_1`, $7.
        run_event(
            &world,
            Some((
                "dispute_open",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:old"}),
            )),
            |snapshot| {
                let mut event = absorbed_refund(snapshot, "pay_1:old");
                strip_changes(&mut event, "account_review_insert");
                for change in event["changes"].as_array_mut().expect("changes") {
                    change["row"]
                        .as_object_mut()
                        .expect("row")
                        .remove("held_back_owed_micro_dollars");
                }
                event
            },
        )
        .await
        .expect("older build's posting");
        // Then the processor reports a second refund, re_2, of $3: its own row, not the legacy one.
        service
            .settle_payment(
                None,
                &refund_facts(&[refund("re_1", 12_000_000), refund("re_2", 3_000_000)]),
            )
            .await
            .expect("refund");
        assert_eq!(
            world.reviews().await,
            vec![
                ("legacy:pay_1".to_owned(), 7_000_000, 0, "open".to_owned()),
                ("pay_1:re_2".to_owned(), 3_000_000, 0, "open".to_owned()),
            ]
        );
        // A posting that books another refund's cash into the legacy review is refused (HB8).
        let refused = run_event(
            &world,
            Some((
                "dispute_open",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:re_9"}),
            )),
            |snapshot| {
                let mut event = absorbed_refund(snapshot, "legacy:pay_1");
                event["event_id"] = json!(df_commerce::finance_ids::hex(&[0xe1; 16]));
                event["entries"][0]["entry_id"] = json!(df_commerce::finance_ids::hex(&[0xe2; 16]));
                event["entries"][0]["business_key"] = json!(df_commerce::finance_ids::hex(
                    &df_commerce::external_refund::booking_key("fake", "pay_1:re_9", 0)
                ));
                event
            },
        )
        .await
        .expect_err("refused");
        assert!(format!("{refused:?}").contains("HB8"), "{refused:?}");
        world.finish().await;
    });
}

#[test]
fn a_refund_that_grows_after_an_older_build_booked_it_keeps_the_payment_s_one_review() {
    support::run(async {
        let Some((world, mut service)) = funded_world().await else {
            return;
        };
        let lot = world.lots_of(payer(1)).await[0];
        // The previous binary booked $12 of re_1 (its journal names only the payment).
        run_event(
            &world,
            Some((
                "dispute_open",
                json!({"lot": lot.hex(), "processor": "fake", "dispute_ref": "pay_1:old"}),
            )),
            |snapshot| {
                let mut event = absorbed_refund(snapshot, "pay_1:old");
                strip_changes(&mut event, "account_review_insert");
                for change in event["changes"].as_array_mut().expect("changes") {
                    change["row"]
                        .as_object_mut()
                        .expect("row")
                        .remove("held_back_owed_micro_dollars");
                }
                event
            },
        )
        .await
        .expect("older build's posting");
        // After the rollout the same refund is seen at $12, then grown to $14.
        for amount in [12_000_000, 14_000_000] {
            service
                .settle_payment(None, &refund_facts(&[refund("re_1", amount)]))
                .await
                .expect("refund");
        }
        assert_eq!(
            world.reviews().await,
            vec![("legacy:pay_1".to_owned(), 9_000_000, 0, "open".to_owned())]
        );
        assert_eq!(world.owed().await, 9_000_000);
        assert_eq!(world.entries_of("external_refund").await, 2);
        world.finish().await;
    });
}

#[test]
fn the_operator_lists_and_searches_reviews_across_every_account() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        let mut service = world.service().await;
        for tag in 1..=2_u8 {
            let payment = format!("pay_{tag}");
            service
                .apply_purchase(purchase(payer(tag), &payment, 20_000_000))
                .await
                .expect("purchase");
            service
                .allocate(
                    payer(tag),
                    world.session,
                    operation(tag),
                    15_000_000,
                    world.consent(),
                )
                .await
                .expect("allocate");
            let refunds = [refund("re_1", 12_000_000)];
            service
                .settle_payment(
                    None,
                    &PaymentFacts {
                        processors: &["fake"],
                        payment_ref: &payment,
                        disputes: &[],
                        refunds: &refunds,
                    },
                )
                .await
                .expect("refund");
        }
        let all = ReviewQuery {
            limit: 10,
            ..ReviewQuery::default()
        };
        let every = service.account_reviews(&all).await.expect("list");
        assert_eq!(every.len(), 2);
        let mine = service
            .account_reviews(&ReviewQuery {
                payer: Some(payer(2)),
                ..all.clone()
            })
            .await
            .expect("by payer");
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].refund_ref, "pay_2:re_1");
        let found = service
            .account_reviews(&ReviewQuery {
                refund_ref: Some("pay_1:re_1".to_owned()),
                ..all.clone()
            })
            .await
            .expect("by refund");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payer, payer(1));
        let first = service
            .account_reviews(&ReviewQuery {
                limit: 1,
                ..all.clone()
            })
            .await
            .expect("page");
        let next = service
            .account_reviews(&ReviewQuery {
                limit: 1,
                after: Some((
                    first[0].raised_at_ms,
                    first[0].processor.clone(),
                    first[0].refund_ref.clone(),
                )),
                ..all.clone()
            })
            .await
            .expect("next page");
        assert_eq!(next.len(), 1);
        assert_ne!(next[0].refund_ref, first[0].refund_ref);
        // A resolved review leaves the open list and stays findable.
        let mut operator = world.operator_service().await;
        operator
            .resolve_account_review(&first[0], resolution(90, 7_000_000, 0))
            .await
            .expect("resolve");
        assert_eq!(service.account_reviews(&all).await.expect("open").len(), 1);
        assert_eq!(
            service
                .account_reviews(&ReviewQuery {
                    include_resolved: true,
                    ..all
                })
                .await
                .expect("all")
                .len(),
            2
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
        "dispute_settlements": [],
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

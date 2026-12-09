#![cfg(not(target_arch = "wasm32"))]

//! The customer statement, pot and allocation over a real ledger (account pages).

mod support;

use df_commerce::finance_ids::{OperationKey, SessionKey};
use df_commerce::lifecycle::Deadlines;
use df_commerce::settlement::UsageSource;
use df_finance::customer_reads::{
    AllocateError, AllocateOutcome, PinnedPace, StatementCategory, StatementCursor,
    StatementDirection, StatementFilter, StatementStatus,
};
use df_finance::settlement::{PaymentFacts, RefundFact};

use support::world::{World, operation, payer, purchase};

/// The campaign owner's tables as far as the allocation's membership check reads them: the table's
/// campaign, active, with `members` (payer tags) as its active members.
async fn seed_campaign(world: &World, members: &[u8]) {
    world
        .seed(
            "CREATE SCHEMA campaigns; \
             CREATE TABLE campaigns.campaign (campaign_id bytea PRIMARY KEY, \
                 status text NOT NULL); \
             CREATE TABLE campaigns.campaign_member (member_id bytea PRIMARY KEY, \
                 campaign_id bytea NOT NULL, account_id bytea NOT NULL, status text NOT NULL)",
        )
        .await;
    world
        .admin
        .execute(
            "INSERT INTO campaigns.campaign VALUES ($1, 'active')",
            &[&world.campaign.as_bytes().as_slice()],
        )
        .await
        .expect("campaign");
    for tag in members {
        world
            .admin
            .execute(
                "INSERT INTO campaigns.campaign_member VALUES ($1, $2, $3, 'active')",
                &[
                    &payer(*tag).as_bytes().to_vec(),
                    &world.campaign.as_bytes().as_slice(),
                    &payer(*tag).as_bytes().as_slice(),
                ],
            )
            .await
            .expect("member");
    }
}

async fn set_member_status(world: &World, tag: u8, status: &str) {
    world
        .admin
        .execute(
            "UPDATE campaigns.campaign_member SET status = $2 WHERE account_id = $1",
            &[&payer(tag).as_bytes().as_slice(), &status],
        )
        .await
        .expect("status");
}

#[test]
fn the_statement_shows_money_as_it_really_moved_and_pages_by_cursor() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        seed_campaign(&world, &[1]).await;
        let mut service = world.service().await;
        service
            .apply_purchase(purchase(payer(1), "customer_reads", 5_000_000))
            .await
            .expect("purchase");
        service
            .allocate_at_session_policy(payer(1), world.session, operation(1), 3_000_000)
            .await
            .expect("allocate on the session's own policy");

        // The pot and the pinned policy of the open table: the session's hourly maximum, and no
        // preset of the (empty) pinned price version matches it.
        let pots = service
            .session_pots(
                &[world.session, SessionKey::from_array([0x77; 16])],
                payer(1),
            )
            .await
            .expect("pots");
        assert_eq!(pots.len(), 1, "only the open funding has a pot");
        let pot = pots[0].1;
        assert_eq!(pots[0].0, world.session);
        assert_eq!(pot.pot_available_micro_dollars, 3_000_000);
        assert_eq!(pot.own_allocation_micro_dollars, 3_000_000);
        assert_eq!(pot.own_remaining_micro_dollars, 3_000_000);
        assert_eq!(pot.hourly_ceiling_micro_dollars, 20_000_000);
        assert_eq!(pot.pace, PinnedPace::Custom);
        assert_eq!(pot.spent_micro_dollars, 0);
        world
            .seed(concat!(
                "UPDATE finance.price_version SET presets = '",
                r#"{"story":{"hourly_ceiling_micro_dollars":3000000},"#,
                r#""immersive":{"hourly_ceiling_micro_dollars":20000000},"#,
                r#""cinematic":{"hourly_ceiling_micro_dollars":30000000}}'"#,
            ))
            .await;
        let pinned = service
            .session_pots(&[world.session], payer(2))
            .await
            .expect("another payer's read");
        assert_eq!(pinned[0].1.pace, PinnedPace::Immersive);
        assert_eq!(pinned[0].1.own_allocation_micro_dollars, 0);

        // An admitted request is an open hold: a pending charge, not yet a settled one.
        let admitted = world.admit_command(7, 400_000, 100_000);
        service.admit(&admitted).await.expect("admit");
        let held = service
            .statement_page(payer(1), StatementFilter::All, &[], None, 50)
            .await
            .expect("statement with a hold");
        let hold = held
            .rows
            .iter()
            .find(|row| row.status == StatementStatus::Pending)
            .expect("the open hold");
        assert_eq!(hold.direction, StatementDirection::Charge);
        assert!(hold.amount_micro_dollars > 0);
        assert!(
            held.sums
                .iter()
                .all(|sum| sum.direction != StatementDirection::Charge),
            "a hold is not spend yet"
        );
        service
            .prepare_dispatch(admitted.attempt, Deadlines::default())
            .await
            .expect("prepare");
        service
            .mark_attempt_sent(admitted.attempt, [9; 16], Deadlines::default())
            .await
            .expect("send");
        service
            .settle(
                admitted.attempt,
                vec![
                    ("text_input".into(), 400_000),
                    ("text_output".into(), 100_000),
                ],
                UsageSource::Reported,
            )
            .await
            .expect("settle")
            .expect("settlement");

        // The processor refunds 4,000,000: 2,000,000 is the payer's available credit and 2,000,000
        // was on the table, the company's cost. The statement says the whole 4,000,000.
        service
            .settle_payment(
                None,
                &PaymentFacts {
                    processors: &["fake"],
                    payment_ref: "customer_reads",
                    disputes: &[],
                    refunds: &[RefundFact {
                        id: "re_1".to_owned(),
                        micro_dollars: 4_000_000,
                    }],
                },
            )
            .await
            .expect("external refund");
        // The customer asked for two refunds: one the processor paid and one still waiting.
        world
            .seed(&format!(
                "INSERT INTO finance.refund (refund_id, payer_account_id, operation_id, \
                    requested_micro_dollars, state, requested_at_ms) VALUES \
                    ('\\x{r1}', '\\x{p}', '\\x{o1}', 700000, 'paid', 5), \
                    ('\\x{r2}', '\\x{p}', '\\x{o2}', 300000, 'pending', 6); \
                 INSERT INTO finance.refund_lot (refund_lot_id, refund_id, lot_id, \
                    principal_micro_dollars, tax_micro_dollars, payout_method, state, \
                    updated_at_ms) \
                    SELECT '\\x{l1}', '\\x{r1}', lot_id, 600000, 100000, 'processor', 'paid', 900 \
                      FROM finance.funding_lot LIMIT 1; \
                 INSERT INTO finance.refund_lot (refund_lot_id, refund_id, lot_id, \
                    principal_micro_dollars, tax_micro_dollars, payout_method, state, \
                    updated_at_ms) \
                    SELECT '\\x{l2}', '\\x{r2}', lot_id, 300000, 0, 'processor', 'pending', 6 \
                      FROM finance.funding_lot LIMIT 1; \
                 INSERT INTO finance.reservation (reservation_id, account_id, payer_kind, kind, \
                    operation_id, price_version_id, retail_maximum_micro_dollars, admitted_at_ms, \
                    state) \
                    SELECT '\\x{h1}', '\\x{p}', 'account', 'provider', '\\x{o3}', \
                           price_version_id, 400000, 77, 'held' \
                      FROM finance.price_version LIMIT 1; \
                 INSERT INTO finance.account_reservation_share (reservation_id, lot_id, \
                    account_id, held_micro_dollars) \
                    SELECT '\\x{h1}', lot_id, '\\x{p}', 400000 FROM finance.funding_lot LIMIT 1",
                r1 = "11".repeat(16),
                r2 = "12".repeat(16),
                l1 = "21".repeat(16),
                l2 = "22".repeat(16),
                o1 = "31".repeat(16),
                o2 = "32".repeat(16),
                o3 = "33".repeat(16),
                h1 = "41".repeat(16),
                p = df_commerce::finance_ids::hex(payer(1).as_bytes()),
            ))
            .await;

        let all = service
            .statement_page(payer(1), StatementFilter::All, &[], None, 50)
            .await
            .expect("statement");
        assert_eq!(all.next, None);
        let kinds: Vec<(StatementCategory, StatementStatus, u64)> = all
            .rows
            .iter()
            .map(|row| (row.category, row.status, row.amount_micro_dollars))
            .collect();
        assert_eq!(all.rows.len(), 6, "{kinds:?}");
        // A hold on the account itself (a draft portrait) is a pending charge too.
        assert!(kinds.contains(&(
            StatementCategory::Portrait,
            StatementStatus::Pending,
            400_000
        )));
        // A paid refund is dated by its payment (900), a waiting one by its request (6).
        let dated = |amount| {
            all.rows
                .iter()
                .find(|row| {
                    row.category == StatementCategory::Refund && row.amount_micro_dollars == amount
                })
                .map(|row| row.at_ms)
        };
        assert_eq!(dated(700_000), Some(900));
        assert_eq!(dated(300_000), Some(6));
        let has = |expected: (StatementCategory, StatementStatus, u64)| kinds.contains(&expected);
        assert!(has((
            StatementCategory::Narration,
            StatementStatus::Settled,
            135_000
        )));
        assert!(has((
            StatementCategory::Purchase,
            StatementStatus::Settled,
            5_000_000
        )));
        assert!(
            has((
                StatementCategory::Refund,
                StatementStatus::Refunded,
                4_000_000
            )),
            "the whole refund, the company's part included: {kinds:?}"
        );
        assert!(has((
            StatementCategory::Refund,
            StatementStatus::Refunded,
            700_000
        )));
        assert!(has((
            StatementCategory::Refund,
            StatementStatus::Pending,
            300_000
        )));
        assert!(
            all.rows
                .iter()
                .all(|row| row.status != StatementStatus::Pending
                    || matches!(
                        row.category,
                        StatementCategory::Refund | StatementCategory::Portrait
                    )),
            "the settled hold is gone"
        );
        let summed = |category, direction| {
            all.sums
                .iter()
                .filter(|sum| sum.category == category && sum.direction == direction)
                .map(|sum| sum.micro_dollars)
                .sum::<u64>()
        };
        assert_eq!(
            summed(StatementCategory::Narration, StatementDirection::Charge),
            135_000
        );
        assert_eq!(
            summed(StatementCategory::Refund, StatementDirection::Credit),
            4_700_000,
            "a pending refund is not a refund yet"
        );
        let spend = all
            .rows
            .iter()
            .find(|row| row.category == StatementCategory::Narration)
            .expect("spend line");
        assert_eq!(spend.campaign, Some(*world.campaign.as_bytes()));

        // Refunds are in All only.
        let top_ups = service
            .statement_page(payer(1), StatementFilter::TopUps, &[], None, 50)
            .await
            .expect("top-ups");
        assert_eq!(top_ups.rows.len(), 1);
        assert_eq!(top_ups.rows[0].category, StatementCategory::Purchase);
        assert!(
            top_ups
                .sums
                .iter()
                .all(|sum| sum.category != StatementCategory::Refund)
        );
        let spend_only = service
            .statement_page(payer(1), StatementFilter::Spend, &[], None, 50)
            .await
            .expect("spend");
        // The settled narration charge and the portrait hold that is still open.
        assert_eq!(spend_only.rows.len(), 2);
        assert!(
            service
                .statement_page(payer(1), StatementFilter::All, &[(1, 2)], None, 50)
                .await
                .expect("empty range")
                .rows
                .is_empty()
        );

        // One line a page: the cursor continues strictly after the line before it, and the sums
        // are the same on every page.
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let page = service
                .statement_page(payer(1), StatementFilter::All, &[], cursor, 2)
                .await
                .expect("page");
            assert_eq!(page.sums, all.sums);
            seen.extend(page.rows.iter().map(|row| row.entry));
            match page.next {
                Some(next) => {
                    assert_eq!(StatementCursor::parse(&next.render()), Some(next));
                    cursor = Some(next);
                }
                None => break,
            }
        }
        let expected: Vec<[u8; 16]> = all.rows.iter().map(|row| row.entry).collect();
        assert_eq!(seen, expected, "pages cover the statement once, in order");
        assert_eq!(StatementCursor::parse("not.a-cursor"), None);
        assert_eq!(StatementCursor::parse("5.abcd"), None);

        // Another payer's statement holds none of it.
        assert!(
            service
                .statement_page(payer(3), StatementFilter::All, &[], None, 50)
                .await
                .expect("other payer")
                .rows
                .is_empty()
        );
        assert!(
            !service
                .has_open_dispute(payer(1))
                .await
                .expect("dispute read")
        );
        world.finish().await;
    });
}

#[test]
fn an_allocation_is_decided_in_its_transaction_and_a_replay_never_changes_its_answer() {
    support::run(async {
        let Some(world) = World::open().await else {
            return;
        };
        seed_campaign(&world, &[1]).await;
        let mut service = world.service().await;
        for (tag, reference) in [(1, "alloc_1"), (2, "alloc_2")] {
            service
                .apply_purchase(purchase(payer(tag), reference, 5_000_000))
                .await
                .expect("purchase");
        }
        let natural = |tag| world.natural(2110, Some(payer(tag)), None, None);

        // Not a member of the table's campaign: refused, nothing moves.
        assert_eq!(
            service
                .allocate_at_session_policy(payer(2), world.session, operation(2), 1_000_000)
                .await,
            Err(AllocateError::NotMember)
        );
        assert_eq!(natural(2).await, 5_000_000);

        // A member's allocation applies once; the same request again is the original answer,
        // even though it used the last credit.
        let all_of_it = 5_000_000;
        assert_eq!(
            service
                .allocate_at_session_policy(payer(1), world.session, operation(1), all_of_it)
                .await,
            Ok(AllocateOutcome::Applied)
        );
        assert_eq!(natural(1).await, 0);
        assert_eq!(
            service
                .allocate_at_session_policy(payer(1), world.session, operation(1), all_of_it)
                .await,
            Ok(AllocateOutcome::Replayed)
        );
        assert_eq!(world.count("allocation").await, 1);

        // The same operation for another amount or another table is a conflict, never a success.
        assert_eq!(
            service
                .allocate_at_session_policy(payer(1), world.session, operation(1), 1_000_000)
                .await,
            Err(AllocateError::RequestConflict)
        );
        let other = SessionKey::from_array([0x61; 16]);
        let mut opener = world.service().await;
        world
            .open_session(
                &mut opener,
                other,
                df_commerce::funding_flows::SessionPolicy {
                    hourly_ceiling_micro_dollars: 20_000_000,
                    session_ceiling_micro_dollars: None,
                    per_request_threshold_micro_dollars: 5_000_000,
                },
            )
            .await;
        assert_eq!(
            service
                .allocate_at_session_policy(payer(1), other, operation(1), all_of_it)
                .await,
            Err(AllocateError::RequestConflict)
        );

        // A member who left is refused a new allocation, and a replay of an applied one still
        // answers as it did.
        set_member_status(&world, 1, "left").await;
        assert_eq!(
            service
                .allocate_at_session_policy(payer(1), world.session, operation(3), 1)
                .await,
            Err(AllocateError::NotMember)
        );
        assert_eq!(
            service
                .allocate_at_session_policy(payer(1), world.session, operation(1), all_of_it)
                .await,
            Ok(AllocateOutcome::Replayed)
        );
        assert_eq!(world.count("allocation").await, 1);

        // Credit that is not there, and a table whose funding closed.
        set_member_status(&world, 1, "active").await;
        assert!(matches!(
            service
                .allocate_at_session_policy(payer(1), world.session, operation(4), 1_000_000)
                .await,
            Err(AllocateError::Refused(_))
        ));
        world
            .seed("UPDATE finance.session_funding SET status = 'closed', closed_at_ms = 1")
            .await;
        assert_eq!(
            service
                .allocate_at_session_policy(
                    payer(1),
                    world.session,
                    OperationKey::from_array([0x99; 16]),
                    1
                )
                .await,
            Err(AllocateError::SessionNotOpen)
        );
        world.finish().await;
    });
}

//! Fences, holds, the delivery filter and held work (F1, R-order, finding 8).

use std::num::NonZeroU128;

use df_table::identity::{OperationId, SceneId, SeatId};

use super::fence::{
    ClaimError, DeliveryFilter, Departure, FenceClaim, FenceKey, FenceState, FenceUpdate,
    FenceVerdict, HoldKey, Recipient, StepRef, WithholdReason,
};
use super::limits::{MAXIMUM_CLAIM_HOLDS, MAXIMUM_CLAIM_KEYS};

fn operation(number: u128) -> OperationId {
    OperationId::from_nonzero_u128(NonZeroU128::new(number).expect("nonzero"))
}

fn seat(number: u64) -> SeatId {
    SeatId::new(number)
}

fn claim(expect: Vec<(FenceKey, u64)>, holds: Vec<HoldKey>, step: Option<StepRef>) -> FenceClaim {
    FenceClaim::new(expect, holds, step).expect("a claim within its bounds")
}

#[test]
fn a_claim_is_bounded_in_keys_and_in_holds() {
    let keys = vec![(FenceKey::Host, 0); MAXIMUM_CLAIM_KEYS + 1];
    assert_eq!(
        FenceClaim::new(keys, Vec::new(), None),
        Err(ClaimError::TooManyKeys)
    );
    let holds = vec![HoldKey::Paused; MAXIMUM_CLAIM_HOLDS + 1];
    assert_eq!(
        FenceClaim::new(Vec::new(), holds, None),
        Err(ClaimError::TooManyHolds)
    );
}

#[test]
fn the_verdict_has_a_fixed_precedence() {
    let mut state = FenceState::default();
    let step = StepRef {
        seat: seat(2),
        operation: operation(9),
        index: 3,
    };
    let work = claim(
        vec![
            (FenceKey::SafetyProfile, 0),
            (
                FenceKey::Scene {
                    scene: SceneId::new(1),
                },
                0,
            ),
        ],
        vec![HoldKey::Paused, HoldKey::SeatHeld { seat: seat(2) }],
        Some(step),
    );
    assert_eq!(state.check(&work), FenceVerdict::Pass);

    state
        .apply(FenceUpdate::Set {
            key: FenceKey::SafetyProfile,
        })
        .expect("room");
    assert_eq!(
        state.check(&work),
        FenceVerdict::Restamp {
            expected: 0,
            found: 1
        },
        "the safety profile moved: rebuild at once"
    );

    state
        .apply(FenceUpdate::Hold {
            hold: HoldKey::SeatHeld { seat: seat(2) },
        })
        .expect("room");
    state
        .apply(FenceUpdate::Hold {
            hold: HoldKey::Paused,
        })
        .expect("room");
    assert_eq!(
        state.check(&work),
        FenceVerdict::Held {
            keys: vec![HoldKey::Paused, HoldKey::SeatHeld { seat: seat(2) }]
        },
        "all set holds of the claim"
    );

    state
        .apply(FenceUpdate::Depart {
            departure: Departure {
                seat: seat(2),
                operation: operation(9),
                after_index: 2,
            },
        })
        .expect("room");
    assert_eq!(
        state.check(&work),
        FenceVerdict::Departed {
            seat: seat(2),
            operation: operation(9)
        },
        "a departure beats a hold"
    );

    state
        .apply(FenceUpdate::Set {
            key: FenceKey::Scene {
                scene: SceneId::new(1),
            },
        })
        .expect("room");
    assert_eq!(
        state.check(&work),
        FenceVerdict::Invalidated {
            key: FenceKey::Scene {
                scene: SceneId::new(1)
            },
            expected: 0,
            found: 1
        },
        "an invalidated key beats everything"
    );
}

#[test]
fn a_departure_ends_only_that_operations_later_steps() {
    let mut state = FenceState::default();
    state
        .apply(FenceUpdate::Depart {
            departure: Departure {
                seat: seat(2),
                operation: operation(9),
                after_index: 2,
            },
        })
        .expect("room");
    let step = |seat_number, op, index| {
        Some(StepRef {
            seat: seat(seat_number),
            operation: operation(op),
            index,
        })
    };
    for (step, ends) in [
        (step(2, 9, 2), false),
        (step(2, 9, 3), true),
        (step(2, 10, 3), false),
        (step(1, 9, 3), false),
    ] {
        let verdict = state.check(&claim(Vec::new(), Vec::new(), step));
        assert_eq!(matches!(verdict, FenceVerdict::Departed { .. }), ends);
    }
}

#[test]
fn revoking_a_seat_raises_its_membership_and_withholds_it() {
    let mut state = FenceState::default();
    let raised = state
        .apply(FenceUpdate::Revoke { seat: seat(2) })
        .expect("room");
    assert_eq!(raised, Some(1));
    assert_eq!(state.counter(FenceKey::Membership { seat: seat(2) }), 1);
    assert_eq!(
        DeliveryFilter::admits(Recipient::Seat(seat(2)), &state),
        Err(WithholdReason::Revoked)
    );
    assert_eq!(
        DeliveryFilter::admits(Recipient::Seat(seat(1)), &state),
        Ok(())
    );
    assert_eq!(DeliveryFilter::admits(Recipient::Tv, &state), Ok(()));
}

#[test]
fn the_delivery_filter_withholds_by_the_rules_of_f1() {
    let mut state = FenceState::default();
    state
        .apply(FenceUpdate::Hold {
            hold: HoldKey::SeatHeld { seat: seat(3) },
        })
        .expect("room");
    assert_eq!(
        DeliveryFilter::admits(Recipient::Seat(seat(3)), &state),
        Err(WithholdReason::SeatHeld)
    );
    assert_eq!(
        DeliveryFilter::admits(Recipient::Seat(seat(1)), &state),
        Ok(())
    );
    state
        .apply(FenceUpdate::Hold {
            hold: HoldKey::Paused,
        })
        .expect("room");
    for recipient in [
        Recipient::Tv,
        Recipient::Seat(seat(1)),
        Recipient::Seat(seat(3)),
    ] {
        assert_eq!(
            DeliveryFilter::admits(recipient, &state),
            Err(WithholdReason::Paused)
        );
    }
    state
        .apply(FenceUpdate::Clear {
            hold: HoldKey::Paused,
        })
        .expect("room");
    assert_eq!(DeliveryFilter::admits(Recipient::Tv, &state), Ok(()));
}

#[test]
fn an_update_reads_back_as_the_json_the_fence_route_takes() {
    let update = FenceUpdate::Hold {
        hold: HoldKey::SeatHeld { seat: seat(2) },
    };
    let written = serde_json::to_value(update).expect("writes");
    assert_eq!(
        written,
        serde_json::json!({"update": "hold", "hold": {"hold": "seat_held", "seat": 2}})
    );
    let read: FenceUpdate = serde_json::from_value(written).expect("reads back");
    assert_eq!(read, update);
}

#[test]
fn the_fence_state_is_bounded_by_exactly_the_entries_an_update_adds() {
    let mut state = FenceState::default();
    let capacity = crate::engine::limits::MAXIMUM_FENCE_ENTRIES;
    for index in 0..capacity as u64 - 1 {
        state
            .apply(FenceUpdate::Set {
                key: FenceKey::Scene {
                    scene: SceneId::new(index),
                },
            })
            .expect("room");
    }
    assert_eq!(state.entries(), capacity - 1);
    // One slot is left: a one-entry update fits, a two-entry revocation does not.
    assert!(state.has_room_for(FenceUpdate::Hold {
        hold: HoldKey::Paused
    }));
    assert!(!state.has_room_for(FenceUpdate::Revoke { seat: seat(9) }));
    assert!(state.apply(FenceUpdate::Revoke { seat: seat(9) }).is_err());
    state
        .apply(FenceUpdate::Hold {
            hold: HoldKey::Paused,
        })
        .expect("the one slot");
    assert!(
        state
            .apply(FenceUpdate::Hold {
                hold: HoldKey::SeatHeld { seat: seat(1) }
            })
            .is_err(),
        "the public apply is bounded too"
    );
    assert_eq!(state.entries(), capacity);
}

#[test]
fn an_update_with_an_unknown_field_is_refused() {
    for body in [
        serde_json::json!({"update": "hold", "hold": {"hold": "paused"}, "extra": 1}),
        serde_json::json!({"update": "hold", "hold": {"hold": "paused", "extra": 1}}),
        serde_json::json!({"update": "revoke", "seat": 2, "extra": true}),
    ] {
        assert!(
            serde_json::from_value::<super::request::FenceRequest>(body.clone()).is_err(),
            "{body}"
        );
    }
    // A key given twice, the first copy with the unknown field: a value tree would drop it.
    let twice = r#"{"update":"hold","hold":{"hold":"paused","extra":1},"hold":{"hold":"paused"}}"#;
    assert!(serde_json::from_str::<super::request::FenceRequest>(twice).is_err());
    let once = r#"{"update":"hold","hold":{"hold":"paused"}}"#;
    assert!(serde_json::from_str::<super::request::FenceRequest>(once).is_ok());
}

// ---- Held work on the owner ----

#[cfg(feature = "dev-surfaces")]
mod on_the_owner {
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use df_table::pipeline::PipelineTable;

    use super::*;
    use crate::engine::fence::{HeldWork, Rebuilt, WorkEnd};
    use crate::engine::limits::{MAXIMUM_PARKED, MAXIMUM_PARKED_BYTES};

    use crate::engine::commit::{CommitOutcome, ScriptedCommit};
    use crate::engine::fixtures::{RigOptions, rig, rig_with, tap};
    use crate::engine::report::EngineError;
    use crate::engine::request::AudienceSpec;

    type Ends = Arc<Mutex<Vec<(u128, WorkEnd)>>>;

    /// What the fake saw of the table it was rebuilt from.
    type Digests = Arc<Mutex<Vec<String>>>;

    struct FakeWork {
        operation: u128,
        claim: FenceClaim,
        /// The claim a rebuild after the first is built on, when the work follows the safety
        /// profile.
        restamped: Option<FenceClaim>,
        rebuilds: u32,
        bytes: usize,
        ends: Ends,
        digests: Digests,
    }

    impl HeldWork for FakeWork {
        fn operation(&self) -> OperationId {
            operation(self.operation)
        }

        fn claim(&self) -> &FenceClaim {
            &self.claim
        }

        fn retained_bytes(&self) -> usize {
            self.bytes
        }

        fn rebuild(&mut self, published: &PipelineTable) -> Result<Rebuilt, FenceVerdict> {
            self.rebuilds += 1;
            self.digests
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(format!("{:016x}", published.state_hash()));
            let claim = match (&self.restamped, self.rebuilds) {
                (Some(restamped), 2..) => restamped.clone(),
                _ => self.claim.clone(),
            };
            Ok(Rebuilt {
                table: published.checkpoint(),
                claim,
            })
        }

        fn finish(self: Box<Self>, end: WorkEnd) {
            self.ends
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((self.operation, end));
        }
    }

    fn work(number: u128, claim: FenceClaim, ends: &Ends, digests: &Digests) -> Box<FakeWork> {
        Box::new(FakeWork {
            operation: number,
            claim,
            restamped: None,
            rebuilds: 0,
            bytes: 10,
            ends: Arc::clone(ends),
            digests: Arc::clone(digests),
        })
    }

    fn ends_of(ends: &Ends) -> Vec<(u128, WorkEnd)> {
        ends.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    async fn eventually(what: &str, mut ready: impl FnMut() -> bool) {
        for _ in 0..400 {
            if ready() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}");
    }

    #[tokio::test]
    async fn work_held_on_two_keys_stays_until_both_clear_and_is_rebuilt_on_the_newer_head() {
        let rig = rig();
        let (ends, digests) = (Ends::default(), Digests::default());
        rig.handle
            .fence(FenceUpdate::Hold {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");
        rig.handle
            .fence(FenceUpdate::Hold {
                hold: HoldKey::SeatHeld { seat: seat(1) },
            })
            .await
            .expect("applied");
        let held = claim(
            Vec::new(),
            vec![HoldKey::Paused, HoldKey::SeatHeld { seat: seat(1) }],
            None,
        );
        rig.handle
            .offer_work(work(1, held, &ends, &digests))
            .await
            .expect("taken");

        let cleared = rig
            .handle
            .fence(FenceUpdate::Clear {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");
        assert_eq!(cleared.parked, 1, "one hold remains, so the work stays");
        assert!(ends_of(&ends).is_empty());

        // A commit lands while the work waits.
        rig.handle.submit(tap(3, "join")).await.expect("answered");
        let after = rig.handle.dump().await.expect("dump");
        assert_eq!(after.revision, 1);
        rig.handle
            .fence(FenceUpdate::Clear {
                hold: HoldKey::SeatHeld { seat: seat(1) },
            })
            .await
            .expect("applied");

        eventually("the work ran", || !ends_of(&ends).is_empty()).await;
        assert_eq!(ends_of(&ends), [(1, WorkEnd::Published)]);
        assert_eq!(
            *digests.lock().unwrap_or_else(PoisonError::into_inner),
            std::slice::from_ref(&after.table.digest),
            "rebuilt once, on the head that landed while it waited"
        );
    }

    #[tokio::test]
    async fn work_invalidated_or_departed_while_parked_is_superseded() {
        let rig = rig();
        let (ends, digests) = (Ends::default(), Digests::default());
        rig.handle
            .fence(FenceUpdate::Hold {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");
        let by_the_run = claim(
            vec![(FenceKey::RunGeneration, 0)],
            vec![HoldKey::Paused],
            None,
        );
        let step = StepRef {
            seat: seat(2),
            operation: operation(30),
            index: 4,
        };
        let by_a_departure = claim(Vec::new(), vec![HoldKey::Paused], Some(step));
        for (number, held) in [(1, by_the_run), (2, by_a_departure)] {
            rig.handle
                .offer_work(work(number, held, &ends, &digests))
                .await
                .expect("taken");
        }

        rig.handle
            .fence(FenceUpdate::Set {
                key: FenceKey::RunGeneration,
            })
            .await
            .expect("applied");
        rig.handle
            .fence(FenceUpdate::Depart {
                departure: Departure {
                    seat: seat(2),
                    operation: operation(30),
                    after_index: 1,
                },
            })
            .await
            .expect("applied");

        eventually("both ended", || ends_of(&ends).len() == 2).await;
        let ended = ends_of(&ends);
        assert!(matches!(
            ended[0],
            (
                1,
                WorkEnd::Superseded {
                    verdict: FenceVerdict::Invalidated { .. }
                }
            )
        ));
        assert!(matches!(
            ended[1],
            (
                2,
                WorkEnd::Superseded {
                    verdict: FenceVerdict::Departed { .. }
                }
            )
        ));
        assert!(
            digests
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
        );
    }

    #[tokio::test]
    async fn the_parking_bounds_end_work_that_does_not_fit_park_full() {
        let rig = rig();
        let (ends, digests) = (Ends::default(), Digests::default());
        rig.handle
            .fence(FenceUpdate::Hold {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");
        let held = claim(Vec::new(), vec![HoldKey::Paused], None);
        for number in 1..=(MAXIMUM_PARKED as u128 + 1) {
            rig.handle
                .offer_work(work(number, held.clone(), &ends, &digests))
                .await
                .expect("taken");
        }
        assert_eq!(
            ends_of(&ends),
            [(MAXIMUM_PARKED as u128 + 1, WorkEnd::ParkFull)],
            "the 257th does not fit"
        );

        let rig = self::rig();
        rig.handle
            .fence(FenceUpdate::Hold {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");
        let mut heavy = work(1, held, &ends, &digests);
        heavy.bytes = MAXIMUM_PARKED_BYTES + 1;
        let before = ends_of(&ends).len();
        rig.handle.offer_work(heavy).await.expect("taken");
        assert_eq!(ends_of(&ends)[before..], [(1, WorkEnd::ParkFull)]);
    }

    #[tokio::test]
    async fn a_moved_safety_profile_rebuilds_the_work_against_it() {
        let rig = rig();
        let (ends, digests) = (Ends::default(), Digests::default());
        rig.handle
            .fence(FenceUpdate::Set {
                key: FenceKey::SafetyProfile,
            })
            .await
            .expect("applied");
        let stale = claim(vec![(FenceKey::SafetyProfile, 0)], Vec::new(), None);
        let fresh = claim(vec![(FenceKey::SafetyProfile, 1)], Vec::new(), None);
        let mut following = work(1, stale, &ends, &digests);
        following.restamped = Some(fresh);

        rig.handle.offer_work(following).await.expect("taken");

        eventually("the work ended", || !ends_of(&ends).is_empty()).await;
        assert_eq!(ends_of(&ends), [(1, WorkEnd::Published)]);
        assert_eq!(
            digests.lock().unwrap_or_else(PoisonError::into_inner).len(),
            2
        );

        let (ends, digests) = (Ends::default(), Digests::default());
        let never = claim(vec![(FenceKey::SafetyProfile, 0)], Vec::new(), None);
        rig.handle
            .offer_work(work(2, never, &ends, &digests))
            .await
            .expect("taken");
        eventually("the work gave up", || !ends_of(&ends).is_empty()).await;
        assert!(matches!(
            ends_of(&ends)[0],
            (
                2,
                WorkEnd::Superseded {
                    verdict: FenceVerdict::Restamp { .. }
                }
            )
        ));
    }

    #[tokio::test]
    async fn a_fault_finishes_every_parked_item_fault() {
        let rig = rig_with(RigOptions {
            script: vec![ScriptedCommit::Outcome(CommitOutcome::AuthorityLost {
                found: None,
            })],
            ..RigOptions::default()
        });
        let (ends, digests) = (Ends::default(), Digests::default());
        rig.handle
            .fence(FenceUpdate::Hold {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");
        rig.handle
            .offer_work(work(
                1,
                claim(Vec::new(), vec![HoldKey::Paused], None),
                &ends,
                &digests,
            ))
            .await
            .expect("taken");

        let faulted = rig.handle.submit(tap(1, "join")).await;

        assert!(matches!(faulted, Err(EngineError::StoreFault { .. })));
        assert_eq!(ends_of(&ends), [(1, WorkEnd::Fault)]);
        assert!(matches!(
            rig.handle.projection(AudienceSpec::Tv).await,
            Err(EngineError::StoreFault { .. })
        ));
    }

    #[tokio::test]
    async fn parked_work_runs_in_arrival_order_and_is_finished_when_the_owner_stops() {
        let rig = rig();
        let (ends, digests) = (Ends::default(), Digests::default());
        rig.handle
            .fence(FenceUpdate::Hold {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");
        let held = claim(Vec::new(), vec![HoldKey::Paused], None);
        for number in 1..=3 {
            rig.handle
                .offer_work(work(number, held.clone(), &ends, &digests))
                .await
                .expect("taken");
        }

        rig.handle
            .fence(FenceUpdate::Clear {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");

        eventually("all three ran", || ends_of(&ends).len() == 3).await;
        let order: Vec<u128> = ends_of(&ends).iter().map(|(number, _)| *number).collect();
        assert_eq!(
            order,
            [1, 2, 3],
            "arrival order, whatever order they cleared in"
        );

        // Work still parked when the owner stops is finished, not dropped.
        rig.handle
            .fence(FenceUpdate::Hold {
                hold: HoldKey::Paused,
            })
            .await
            .expect("applied");
        rig.handle
            .offer_work(work(4, held, &ends, &digests))
            .await
            .expect("taken");
        rig.handle.stop(Duration::from_secs(5)).await;
        eventually("the parked item was finished", || {
            ends_of(&ends).contains(&(4, WorkEnd::Stopped))
        })
        .await;
    }
}

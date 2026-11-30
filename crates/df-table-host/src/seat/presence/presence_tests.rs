//! A change of presence is consumed only together with the effect that did it.

use super::{Change, Presence};

const SEEN_NOW: u64 = 1_000_000;

#[test]
fn a_seat_that_went_away_and_could_not_be_dealt_with_goes_away_again_at_the_next_look() {
    let mut presence = Presence::default();
    let last_seen = [(1, 0)];
    let (gone, _) = presence.update(&last_seen, SEEN_NOW);
    assert_eq!(gone, vec![1]);
    assert!(
        presence.update(&last_seen, SEEN_NOW).0.is_empty(),
        "consumed"
    );

    presence.give_back(Change::Gone, 1);
    assert_eq!(presence.update(&last_seen, SEEN_NOW).0, vec![1]);
}

#[test]
fn a_seat_that_came_back_and_could_not_be_dealt_with_comes_back_again_at_the_next_look() {
    let mut presence = Presence::default();
    presence.update(&[(1, 0)], SEEN_NOW);
    let (_, back) = presence.update(&[(1, SEEN_NOW)], SEEN_NOW);
    assert_eq!(back, vec![1]);

    presence.give_back(Change::Back, 1);
    assert_eq!(presence.update(&[(1, SEEN_NOW)], SEEN_NOW).1, vec![1]);
}

#[test]
fn a_seat_that_left_play_and_could_not_be_dealt_with_leaves_again_and_one_that_returned_returns() {
    let mut presence = Presence::default();
    let (left, _) = presence.update_left(&[(1, 0)], SEEN_NOW);
    assert_eq!(left, vec![1]);
    presence.give_back(Change::Left, 1);
    assert_eq!(presence.update_left(&[(1, 0)], SEEN_NOW).0, vec![1]);

    let (_, returned) = presence.update_left(&[(1, SEEN_NOW)], SEEN_NOW);
    assert_eq!(returned, vec![1]);
    presence.give_back(Change::Returned, 1);
    assert_eq!(presence.update_left(&[(1, SEEN_NOW)], SEEN_NOW).1, vec![1]);
}

#[test]
fn a_tap_to_leave_that_was_not_done_is_a_new_tap_next_time() {
    let mut presence = Presence::default();
    assert!(presence.tap_leave(1));
    presence.give_back(Change::Tap, 1);
    assert!(!presence.has_left(1));
    assert!(presence.tap_leave(1), "the next tap is the one that leaves");
}

/// The sweep at the table, over the dev host the test support starts.
#[cfg(feature = "dev-surfaces")]
mod at_the_table {
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::SEEN_NOW;
    use crate::engine::EngineHandle;
    use crate::seat::key::KeyHash;
    use crate::seat::presence::sweep;
    use crate::state::AppState;
    use crate::test_support::{STARTER_FILES, start};

    /// The table's engine, once the host has installed it.
    async fn engine_of(state: &AppState) -> &EngineHandle {
        for _ in 0..1_000 {
            if let Ok(engine) = state.engine() {
                return engine;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        panic!("the dev engine never started");
    }

    /// F1: the player listener drops a request's future at its deadline. A sweep dropped after it
    /// took a seat's change from the presence book and before that change's effect ran gives the
    /// change back, so the next look takes the away seat out of the lobby: it is never left seated
    /// and unready for good, which would keep the party from starting.
    #[tokio::test]
    async fn a_sweep_cut_off_before_its_effects_gives_its_changes_back_and_the_next_look_does_them()
    {
        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        let engine = engine_of(state).await;
        for (seat, name) in [(1_u64, "Mara"), (2, "Wren")] {
            crate::seat::table::sit_down(engine, seat)
                .await
                .expect("seated");
            let key = KeyHash::of(&format!("{seat:02x}").repeat(32));
            let mut open = state.seats().open().await.expect("opens");
            open.books()
                .seat(&key, seat, crate::seat::book::Holder::Guest, name, SEEN_NOW);
        }
        // Seat 2's phone was last seen long ago: it is away.
        {
            let mut open = state.seats().open().await.expect("opens");
            open.books().touch(&KeyHash::of(&"02".repeat(32)), 1_000);
        }

        // One step of the sweep: it takes seat 2's change and stops at its first `.await` on the
        // table; the request's deadline then drops it.
        {
            let mut cut = pin!(sweep(state, SEEN_NOW));
            let mut context = Context::from_waker(Waker::noop());
            if cut.as_mut().poll(&mut context) == Poll::Pending {
                assert!(
                    state.seats().presence().away.contains(&2),
                    "the change was taken before the effect ran"
                );
            }
        }

        sweep(state, SEEN_NOW).await.expect("the next look");
        let view = crate::seat::table::authoritative(engine, 2)
            .await
            .expect("seat 2 reads");
        assert!(
            !crate::seat::table::is_seated(&view),
            "the away seat left the lobby at the next look"
        );
    }
}

//! The generated explore scripts obey the dispositions, and the seeded list is the same every time.

use super::{J3_SEED, SEEDED, scripts};
use crate::fixture_host::rows::Handler;
use crate::fixture_host::script::{Disposition, Input};

#[test]
fn every_script_is_numbered_ends_in_its_one_done_and_pairs_its_hostile_acts() {
    for script in scripts() {
        script
            .check()
            .unwrap_or_else(|error| panic!("{}: {error}", script.id));
        let last = script.actions.last().expect("an action");
        assert_eq!(last.intends, Handler::Done, "{}", script.id);
        assert_eq!(last.disposition, Disposition::TerminalDone, "{}", script.id);
        assert!(
            last.follow_ups
                .iter()
                .any(|input| matches!(input, Input::Confirm { yes: true })),
            "{}: the Done is confirmed",
            script.id
        );
    }
}

#[test]
fn the_seeded_list_has_a_hundred_actions_the_same_each_time_and_a_hostile_act_among_them() {
    let first = scripts()
        .into_iter()
        .find(|script| script.id == "J3")
        .expect("J3");
    let again = scripts()
        .into_iter()
        .find(|script| script.id == "J3")
        .expect("J3");
    assert_eq!(first, again);
    assert_eq!(first.seed, J3_SEED);
    first.check_count(SEEDED).expect("a hundred");
    assert!(first.actions.iter().any(|action| action.hostile));
    assert!(
        first
            .actions
            .iter()
            .any(|action| action.intends == Handler::Trade)
    );
}

#[test]
fn every_judge_a_move_needs_is_answered_in_its_row() {
    for script in scripts() {
        for action in script.actions.iter().filter(|action| {
            action.intends == Handler::Move && action.judges.contains_key("scene_design")
        }) {
            for kind in ["player_intent", "scene_design", "scan"] {
                assert!(
                    action.judges.contains_key(kind),
                    "{} row {}: {kind}",
                    script.id,
                    action.n
                );
            }
        }
    }
}

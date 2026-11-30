//! The operation ids of a seat's lobby requests: one per request, never shared by two.

use df_table::lobby::LobbyAction;

use super::{Operations, REMEMBERED_REQUESTS, Request};
use crate::seat::key::KeyHash;

fn request(holder: u8, seat: u64, action: LobbyAction, said: u64) -> Request {
    Request {
        holder: KeyHash::of(&format!("{holder:02x}").repeat(32)),
        seat,
        action: action.key(),
        said,
    }
}

#[test]
fn the_same_request_is_the_same_operation_and_any_other_is_another() {
    let mut operations = Operations::default();
    let ready = operations.of(request(1, 1, LobbyAction::Ready, 7));
    assert_eq!(operations.of(request(1, 1, LobbyAction::Ready, 7)), ready);
    for other in [
        request(2, 1, LobbyAction::Ready, 7),
        request(1, 2, LobbyAction::Ready, 7),
        request(1, 1, LobbyAction::Unready, 7),
        request(1, 1, LobbyAction::Ready, 8),
    ] {
        assert_ne!(
            operations.of(other.clone()),
            ready,
            "{other:?} must not find the receipt of the first"
        );
    }
}

#[test]
fn a_request_forgotten_never_gets_the_id_of_another() {
    let mut operations = Operations::default();
    let first = operations.of(request(1, 1, LobbyAction::Ready, 0));
    let mut ids = std::collections::HashSet::from([first]);
    for said in 1..=REMEMBERED_REQUESTS as u64 {
        assert!(
            ids.insert(operations.of(request(1, 1, LobbyAction::Ready, said))),
            "no id is handed out twice"
        );
    }
    // The first request was forgotten; asked again it is a new operation, never an old one's.
    assert!(ids.insert(operations.of(request(1, 1, LobbyAction::Ready, 0))));
}

#[test]
fn an_action_with_no_said_gets_an_id_of_its_own_each_time() {
    let mut operations = Operations::default();
    assert_ne!(operations.fresh(), operations.fresh());
}

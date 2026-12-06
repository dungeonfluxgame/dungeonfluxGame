//! A host with no world owner (the production host until the runner composes one) refuses every
//! change of the world and keeps nothing in memory.

use super::{WorldBook, WorldCommitError};
use crate::control::Readiness;
use crate::world::document::WorldDelta;

#[test]
fn a_host_with_no_world_owner_is_not_ready_and_refuses_a_write_without_keeping_it() {
    assert!(
        !Readiness::AwaitingRunner.engine(),
        "no engine, so no play is admitted"
    );
    let book = WorldBook::new();
    let before = book.snapshot();

    let refused = book.commit(WorldDelta::name("Mara"));

    assert_eq!(refused, Err(WorldCommitError::Unavailable));
    assert_eq!(
        refused.expect_err("refused").status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        book.snapshot().names,
        before.names,
        "nothing is acknowledged from memory"
    );
    assert!(book.snapshot().names.is_empty());
}

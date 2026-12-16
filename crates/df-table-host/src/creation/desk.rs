//! The host's creation machine: the `CreationTable` kept in its saved record (`store`), each seat's
//! hero read from the hero library the look studio fills, the lobby's Ready tied to the build, and
//! one `CREATION` line per step through the host's event log.
//!
//! It owns the steps between the routes and the record; the machine owns every rule of the
//! states and the rules port every number. A step reads the books first (an await), then changes
//! the record on the blocking pool. A build belongs to its hero: a seat always reads and changes
//! the build of the hero it plays now, a new hero's build begins from its look-studio species and
//! class as a quick hero (every slot random unless chosen), a finished build is kept by its hero
//! when the seat leaves or changes hero, and creation opens again for the next start once the
//! lobby gathers after play. Lines carry seats, hero ids, states, slots and counts, never a name.

mod backstory;
mod lifecycle;
mod reconcile;
mod sheets;
mod steps;

#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) use self::backstory::MAX_BACKSTORY_PROMPT_CHARS;
pub(crate) use self::backstory::{
    generate_backstory, link_account, promote_backstory, reset_backstory, reset_hero_to_base,
    save_backstory,
};
#[cfg(all(test, feature = "dev-surfaces"))]
pub(super) use self::lifecycle::claim_start_with;
pub(crate) use self::lifecycle::{
    StartClaim, claim_start, end_launch, intent_party, mark_committed, party_matches, ready_bound,
    ready_waits, release_seat, release_start, reopen, reopen_after_unready, start, start_claimed,
    start_committed, start_intent_stale, start_play, submit,
};
#[cfg(all(test, feature = "dev-surfaces"))]
pub(super) use self::reconcile::apply_choose;
#[cfg(all(test, feature = "dev-surfaces"))]
pub(super) use self::sheets::summary_of;
pub use self::sheets::{HeroSheetSummary, hero_summaries, hero_summary};
pub(crate) use self::sheets::{hero_sheet, sheet_file, table};
#[cfg(all(test, feature = "dev-surfaces"))]
pub(super) use self::steps::ensure;
#[cfg(feature = "dev-surfaces")]
pub(crate) use self::steps::seed_starter_build;
#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) use self::steps::{CLAIM_LEASE_MS, transition_line};
pub(crate) use self::steps::{choose, picker, reconcile_lobby, seat_error, surprise, view};

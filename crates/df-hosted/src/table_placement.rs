//! The hosted placement directory (slice D0, `planning/hosted-placement.md` 1.3, 1.4, 2.4, 2.5;
//! `planning/placement-slices/D0-directory.md`): a typed client of the `df_runtime.table_*` definer
//! functions of migration 0084. It owns no rule. The database owns the queue, the slots, the owner
//! fence, the Start decisions and the funding command list; this module only calls one function
//! per method, in one short transaction, and turns the answer into closed Rust types.
//!
//! Every method that changes state takes the caller's [`PlacerEpoch`] (from [`takeover`]); the
//! database refuses a stale one with [`DirectoryError::StalePlacer`], so a placer that lost its
//! lease cannot write. The connection should log in as a member of `df_table_placer`, the only role
//! that may execute these functions; the module never uses any other table or function.
//!
//! [`takeover`]: TablePlacementDirectory::takeover

#[cfg(test)]
use df_types::AccountId;

#[cfg(test)]
use crate::database::Connection;

type Result<T> = std::result::Result<T, DirectoryError>;

/// A closed list of keys shared with the SQL: one enum, `key` and `from_key`.
macro_rules! keyed {
    (
        $(#[$meta:meta])*
        $name:ident {
            $($(#[$vmeta:meta])* $variant:ident => $key:literal),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vmeta])* $variant),+ }

        impl $name {
            /// The key the database stores.
            pub const fn key(self) -> &'static str {
                match self { $(Self::$variant => $key),+ }
            }
        }

        impl TryFrom<&str> for $name {
            type Error = DirectoryError;

            fn try_from(key: &str) -> Result<Self> {
                match key { $($key => Ok(Self::$variant),)+ _ => Err(DirectoryError::Unexpected) }
            }
        }
    };
}

mod client;
mod placement;
mod session;
mod types;

#[path = "table_placement_operator.rs"]
mod operator;

use client::{get, id16, millis, placement_of, session_of};

pub use client::{DirectoryError, DirectoryTarget, PlacerEpoch, TablePlacementDirectory};
pub use operator::{
    CommandState, MachineSlots, OperatorCommand, OperatorDecision, OperatorFleet,
    OperatorFundingPending, OperatorPlacement, OperatorQueue, OperatorTableRow, PlacerLease,
    QueueBlock, SessionPhase,
};
pub use types::{
    AbortReason, Activation, Claimed, DecisionState, DesiredProcess, Due, DueKind, EndAnswer,
    EndRefusal, EndedOutcome, EndedRecord, EnterRefusal, Entry, Expired, FundingAnswer,
    FundingCommand, FundingOp, FundingRecord, FundingState, Intent, IntentOutcome, LinkKind,
    PartyCheck, PlaceRequest, Placed, PlacementRecord, QueueLimits, ReleaseCause, Replacement,
    SessionEnd, StartAnswer, StartRefusal, StartRequest, TableState, TableView,
};

#[cfg(test)]
#[path = "table_placement_tests.rs"]
mod tests;

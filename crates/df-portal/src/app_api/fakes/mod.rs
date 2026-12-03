//! In-memory fakes of the five ports, faithful enough to drive the whole account app: operation
//! ids make a repeated request return the first result, balances never go below zero, a foreign
//! id is `not_found`, and credit appears only when the fake processor's webhook marks a checkout
//! paid. Compiled for tests and the `test-fakes` feature only; each fake carries the owner whose
//! real implementation replaces it.

mod assets;
mod campaigns;
mod campaigns_join;
mod campaigns_rules;
mod checkout;
mod extras;
mod finance;
mod finance_operator;
mod operator_tables;
mod operators;
mod placement;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use df_customer::{Clock, SecretToken};
use df_types::{AccountId, OperationId, SessionId};

pub use assets::FakeAssets;
pub use campaigns::FakeCampaigns;
pub use checkout::FakeCheckout;
pub use extras::{EntryAudience, FakeExtras, SeededCampaign, SeededEntry};
pub use finance::FakeFinance;
pub use operator_tables::{FakeOperatorTables, SeededTable};
pub use operators::{FakeOperators, FakeReview};
pub use placement::{
    Advance, FakePlacement, LossPoint, PlacementReport, PlacementScenario, SessionReport,
};

use super::{ports::Ports, table_origin::TableOrigin};

/// Locks a fake's state; a panic in another test thread never hides this one's failure.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 32 random lowercase hexadecimal digits: an id of the shape every opaque id has.
fn fresh_hex() -> String {
    // The random source cannot fail in tests; an all-zero id would be refused on parse anyway.
    SecretToken::generate().map_or_else(|_| "1".repeat(32), |token| token.text()[..32].to_owned())
}

/// A short unique name for scratch directories in tests.
pub fn unique_name() -> String {
    fresh_hex()[..16].to_owned()
}

/// The first result of each (account, operation) pair, replayed on a repeat.
struct Receipts<T>(HashMap<(AccountId, OperationId), T>);

impl<T: Clone> Receipts<T> {
    fn replay(&self, account: AccountId, operation: OperationId) -> Option<T> {
        self.0.get(&(account, operation)).cloned()
    }

    fn record(&mut self, account: AccountId, operation: OperationId, result: T) {
        self.0.insert((account, operation), result);
    }
}

impl<T> Default for Receipts<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

/// The lobbies the campaign fake opened and the sessions the finance fake ended, shared by both so
/// the one cancellation path (the finance port) is also what removes the fake's lobby.
#[derive(Default)]
pub(super) struct SessionLedger {
    pub opened: Vec<(AccountId, SessionId)>,
    /// Sessions ended since the campaign fake last looked; it takes them all, so this stays short.
    pub ended: Vec<SessionId>,
}

pub(super) type Ledger = Arc<Mutex<SessionLedger>>;

/// All five fakes, wired together: the checkout fake's webhook credits the finance fake.
pub struct FakePorts {
    pub finance: FakeFinance,
    pub checkout: FakeCheckout,
    pub campaigns: Arc<FakeCampaigns>,
    pub operators: FakeOperators,
    pub review: FakeReview,
    pub assets: FakeAssets,
    pub extras: FakeExtras,
    pub placement: FakePlacement,
    pub operator_tables: FakeOperatorTables,
}

impl FakePorts {
    /// `origin` is the configured public origin: checkout and invitation links are built on it.
    /// `table_origin` is where the fake's tables live; the router's `AppApiState` must be given
    /// the same one (`with_table_origin`) or no table link validates.
    pub fn new(origin: &str, clock: Arc<dyn Clock>, table_origin: TableOrigin) -> Self {
        let finance = FakeFinance::new(Arc::clone(&clock));
        let campaigns = Arc::new(FakeCampaigns::new(origin, Arc::clone(&clock)));
        campaigns.share_ledger(finance.ledger());
        Self {
            placement: FakePlacement::new(
                Arc::clone(&campaigns),
                finance.clone(),
                table_origin,
                Arc::clone(&clock),
            ),
            operator_tables: FakeOperatorTables::new(Arc::clone(&clock)),
            checkout: FakeCheckout::new(finance.clone()),
            campaigns,
            operators: FakeOperators::new(Arc::clone(&clock)),
            review: FakeReview::new(Arc::clone(&clock)),
            assets: FakeAssets::new(Arc::clone(&clock)),
            extras: FakeExtras::new(clock),
            finance,
        }
    }
}

impl Ports for FakePorts {
    type Finance = FakeFinance;
    type Checkout = FakeCheckout;
    type Campaigns = FakeCampaigns;
    type Operators = FakeOperators;
    type Review = FakeReview;
    type Assets = FakeAssets;
    type Extras = FakeExtras;
    type Placement = FakePlacement;
    type OperatorTables = FakeOperatorTables;

    fn finance(&self) -> &FakeFinance {
        &self.finance
    }

    fn checkout(&self) -> &FakeCheckout {
        &self.checkout
    }

    fn campaigns(&self) -> &FakeCampaigns {
        &self.campaigns
    }

    fn operators(&self) -> &FakeOperators {
        &self.operators
    }

    fn review(&self) -> &FakeReview {
        &self.review
    }

    fn assets(&self) -> &FakeAssets {
        &self.assets
    }

    fn extras(&self) -> &FakeExtras {
        &self.extras
    }

    fn placement(&self) -> &FakePlacement {
        &self.placement
    }

    fn operator_tables(&self) -> &FakeOperatorTables {
        &self.operator_tables
    }
}

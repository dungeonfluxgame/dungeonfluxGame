//! The legacy dice hook: before F3 the check kit draws directly (`persona/check/flow.rs`), so a
//! fixture host gives it an entropy source that notes each number against its row.
//!
//! In record mode a number is drawn from a generator seeded by the row and the number's place in
//! it, and kept; in replay mode the kept number is handed back. The dice above it
//! (`adapters::dice::RecordedDice`) map a number to a face the same way both times, so a roll and
//! the check that follows from it reproduce. A number the baseline never drew is `u64::MAX`,
//! which the dice refuse: the check fails visibly and the replay reports the miss.

use std::sync::Arc;

use super::FixtureHost;
use crate::adapters::{EntropySource, RecordedDice, SeededEntropy};

/// The seed all fixture rolls are drawn from.
const ROLL_SEED: u64 = 0x4446_5F46_3030_0001;

/// The check kit's entropy over one fixture host.
#[derive(Debug)]
pub struct FixtureEntropy {
    host: Arc<FixtureHost>,
}

impl FixtureEntropy {
    pub fn new(host: Arc<FixtureHost>) -> Self {
        Self { host }
    }
}

impl EntropySource for FixtureEntropy {
    fn next_u64(&mut self) -> u64 {
        self.host
            .draw(|row, occurrence| {
                let place = row
                    .wrapping_mul(0x1_0000_0001)
                    .wrapping_add(u64::from(occurrence));
                SeededEntropy::new(ROLL_SEED ^ place).next_u64()
            })
            .unwrap_or(u64::MAX)
    }
}

/// The dice of the check kit: the fixture host's when this process runs one, else the system's.
pub fn check_dice() -> RecordedDice {
    match super::installed() {
        Some(host) => RecordedDice::new(Box::new(FixtureEntropy::new(host))),
        None => RecordedDice::from_system_entropy(),
    }
}

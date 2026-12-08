//! Seeded dice for the draws the rules ask for. The rules own no random source: each call that
//! needs a die answers `RuleError::MissingDraw`, and the caller supplies the face and calls again.
use df_model::checkpoint::{ActualDraw, ResolutionId, RuleReference, WindowId};
use df_rules::tactical::{DrawBinding, Resolution, RuleError};
use df_types::{OperationId, RevisionLabel};

/// A SplitMix64 stream of die faces with the draw ordinals the rules expect. The same seed gives
/// the same fight.
pub struct SeededDice {
    state: u64,
    ordinal: u32,
    source: RuleReference,
}

impl SeededDice {
    pub fn new(seed: u64) -> Self {
        let label = |text| RevisionLabel::new(Some(text)).expect("fixed label is valid");
        Self {
            state: seed,
            ordinal: 0,
            source: RuleReference {
                catalog: label("dev-battlefield"),
                source: label("srd-5.2.1"),
                entry: label("tactical"),
                clause: label("seeded-dev-battle"),
            },
        }
    }

    fn ids() -> (OperationId, ResolutionId, WindowId) {
        (
            OperationId::from_bytes(&[1; 16]).expect("fixed id is valid"),
            ResolutionId::from_bytes(&[2; 16]).expect("fixed id is valid"),
            WindowId::from_bytes(&[3; 16]).expect("fixed id is valid"),
        )
    }

    fn binding(&self) -> DrawBinding<'_> {
        let (operation, resolution, window) = Self::ids();
        DrawBinding {
            operation,
            resolution,
            window,
            source: &self.source,
            next_ordinal: self.ordinal,
        }
    }

    fn draw(&mut self, sides: u32, ordinal: u32) -> ActualDraw {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^= value >> 31;
        let (operation, resolution, window) = Self::ids();
        ActualDraw {
            operation,
            resolution,
            window,
            ordinal,
            sides,
            // The remainder is below `sides`, a u32.
            value: (value % u64::from(sides)) as u32 + 1,
            source: self.source.clone(),
        }
    }

    /// Calls the rules, supplying one more seeded draw each time they report a missing one.
    pub fn settle(
        &mut self,
        call: impl Fn(DrawBinding<'_>, &[ActualDraw]) -> Result<Resolution, RuleError>,
    ) -> Result<Resolution, RuleError> {
        let mut supplied = Vec::new();
        loop {
            match call(self.binding(), &supplied) {
                Err(RuleError::MissingDraw { sides }) => {
                    let ordinal = self.ordinal + supplied.len() as u32;
                    let draw = self.draw(sides, ordinal);
                    supplied.push(draw);
                }
                Ok(resolution) => {
                    self.ordinal += supplied.len() as u32;
                    return Ok(resolution);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

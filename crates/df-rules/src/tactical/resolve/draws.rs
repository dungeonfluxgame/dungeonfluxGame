use df_model::checkpoint::ActualDraw;

use crate::tactical::{CombatantSpec, RuleError};

use super::types::{D20Reroll, D20Test, DrawBinding};

pub(crate) struct Draws<'a> {
    binding: DrawBinding<'a>,
    records: &'a [ActualDraw],
    consumed: usize,
}

impl<'a> Draws<'a> {
    pub(crate) fn new(
        binding: DrawBinding<'a>,
        records: &'a [ActualDraw],
    ) -> Result<Self, RuleError> {
        if records.len() > 128 {
            return Err(RuleError::Capacity);
        }
        for (index, record) in records.iter().enumerate() {
            let ordinal = binding
                .next_ordinal
                .checked_add(u32::try_from(index).map_err(|_| RuleError::Capacity)?)
                .ok_or(RuleError::StaleDraw)?;
            if record.operation != binding.operation
                || record.resolution != binding.resolution
                || record.window != binding.window
                || record.source != *binding.source
                || record.ordinal != ordinal
            {
                return Err(RuleError::StaleDraw);
            }
            if record.sides == 0 || record.value == 0 || record.value > record.sides {
                return Err(RuleError::InvalidDraw);
            }
        }
        Ok(Self {
            binding,
            records,
            consumed: 0,
        })
    }

    pub(crate) fn take(&mut self, sides: u32) -> Result<u32, RuleError> {
        let record = self
            .records
            .get(self.consumed)
            .ok_or(RuleError::MissingDraw { sides })?;
        if record.sides != sides {
            return Err(RuleError::InvalidDraw);
        }
        self.binding
            .next_ordinal
            .checked_add(u32::try_from(self.consumed + 1).map_err(|_| RuleError::Capacity)?)
            .ok_or(RuleError::StaleDraw)?;
        self.consumed += 1;
        Ok(record.value)
    }

    /// Draw `count` dice of `sides`, appending each face and die size to the summary logs and
    /// returning their sum.
    pub(super) fn roll_recorded(
        &mut self,
        count: usize,
        sides: u32,
        faces: &mut Vec<u32>,
        recorded_sides: &mut Vec<u32>,
    ) -> Result<u16, RuleError> {
        let mut total = 0_u16;
        for _ in 0..count {
            let face = self.take(sides)?;
            faces.push(face);
            recorded_sides.push(sides);
            total += face as u16;
        }
        Ok(total)
    }

    pub(crate) fn finish(self) -> Result<Vec<ActualDraw>, RuleError> {
        if self.consumed != self.records.len() {
            return Err(RuleError::UnusedDraws);
        }
        Ok(self.records.to_vec())
    }
}

pub(crate) fn take_d20(
    spec: &CombatantSpec,
    actor: u32,
    test: D20Test,
    draws: &mut Draws<'_>,
    rerolls: &mut Vec<D20Reroll>,
) -> Result<u32, RuleError> {
    let original = draws.take(20)?;
    // SRD 5.2.1 p. 86: "When you roll a 1 on the d20 of a D20 Test, you can reroll the die, and you
    // must use the new roll."
    if original == 1
        && spec
            .species
            .is_some_and(|species| species.combat_traits().reroll_natural_ones)
    {
        let replacement = draws.take(20)?;
        rerolls.push(D20Reroll {
            actor,
            test,
            original,
            replacement,
        });
        Ok(replacement)
    } else {
        Ok(original)
    }
}

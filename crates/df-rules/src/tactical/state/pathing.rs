use std::collections::{BTreeMap, BTreeSet};

use crate::local_journey::HeroSpecies;
use crate::tactical::{Cell, RuleError};

use super::{Battle, Combatant, Size};

impl Battle {
    pub(crate) fn step_cost(
        &self,
        actor: &Combatant,
        from: Cell,
        to: Cell,
    ) -> Result<u16, RuleError> {
        if actor
            .spec
            .space_cells_iter(to)
            .any(|cell| !self.map.contains(cell))
        {
            return Err(RuleError::OutOfBounds);
        }
        if actor
            .spec
            .space_cells_iter(from)
            .zip(actor.spec.space_cells_iter(to))
            .any(|(from_cell, to_cell)| !self.map.step_clear(from_cell, to_cell))
        {
            return Err(RuleError::Blocked);
        }
        let mut difficult = actor
            .spec
            .space_cells_iter(to)
            .any(|cell| self.map.is_difficult(cell));
        for other in &self.actors {
            if other.id() != actor.id() && self.overlaps(actor, to, other) && !other.health.dead {
                let size_rank = |size| -> u8 {
                    match size {
                        Size::Small => 0,
                        Size::Medium => 1,
                        Size::Large => 2,
                        Size::Huge => 3,
                    }
                };
                let size_difference =
                    size_rank(actor.spec.size).abs_diff(size_rank(other.spec.size));
                if other.side() != actor.side()
                    && !other.health.incapacitated()
                    && size_difference < 2
                    // SRD p.86 Halfling Nimbleness: pass through any larger creature,
                    // while validate_path still forbids ending in its space.
                    && !(actor.spec.species == Some(HeroSpecies::Halfling)
                        && size_rank(other.spec.size) > size_rank(actor.spec.size))
                {
                    return Err(RuleError::Occupied);
                }
                difficult |= other.side() != actor.side();
            }
        }
        // SRD 5.2.1 p. 14: a dead body no longer occupies creature space; whether
        // its remains are Difficult Terrain needs a DM ruling. This flat-grid
        // policy leaves the cell passable (tactical.dead-space-passable).
        // Crawling and difficult terrain each add one extra foot, rather than multiply.
        Ok(5 * (1 + u16::from(difficult) + u16::from(actor.health.prone)))
    }

    /// Geometry/occupancy cost independent of current movement budget; useful for approach policy.
    pub fn path_cost(&self, id: u32, path: &[Cell]) -> Result<u32, RuleError> {
        let actor = self.actor(id)?;
        if path.len() > 16384 {
            return Err(RuleError::Capacity);
        }
        let mut from = actor.cell();
        let mut movement_cost_ft = 0_u32;
        for &cell in path {
            movement_cost_ft = movement_cost_ft
                .checked_add(u32::from(self.step_cost(actor, from, cell)?))
                .ok_or(RuleError::Capacity)?;
            from = cell;
        }
        Ok(movement_cost_ft)
    }

    /// Checks a movement path for the combatant and returns its cost in feet.
    pub fn validate_path(&self, id: u32, path: &[Cell]) -> Result<u16, RuleError> {
        let actor = self.actor(id)?;
        if actor.health.incapacitated() {
            return Err(RuleError::Incapacitated);
        }
        if path.is_empty() || path.len() > 1024 {
            return Err(RuleError::InvalidPath);
        }
        let mut from = actor.cell();
        let mut movement_cost_ft = 0_u16;
        for &to in path {
            movement_cost_ft = movement_cost_ft
                .checked_add(self.step_cost(actor, from, to)?)
                .ok_or(RuleError::MovementSpent)?;
            from = to;
        }
        if self.actors.iter().any(|other| {
            other.id() != id && self.overlaps(actor, from, other) && !other.health.dead
        }) {
            return Err(RuleError::Occupied);
        }
        if movement_cost_ft > actor.movement_remaining_ft() {
            return Err(RuleError::MovementSpent);
        }
        Ok(movement_cost_ft)
    }

    /// Dijkstra with deterministic cell ordering; includes no destination already occupied.
    /// If max_cost is None, searches the whole bounded map; otherwise caps total path cost.
    pub fn shortest_path(
        &self,
        id: u32,
        goal: Cell,
        max_cost: Option<u16>,
    ) -> Result<Vec<Cell>, RuleError> {
        let actor = self.actor(id)?;
        if !self.map.contains(goal) {
            return Err(RuleError::OutOfBounds);
        }
        if actor.health.incapacitated() {
            return Err(RuleError::Incapacitated);
        }
        if self.actors.iter().any(|other| {
            other.id() != id && self.overlaps(actor, goal, other) && !other.health.dead
        }) {
            return Err(RuleError::Occupied);
        }
        let mut frontier = BTreeSet::from([(0_u32, actor.cell())]);
        let mut movement_costs_ft = BTreeMap::from([(actor.cell(), 0_u32)]);
        let mut parents = BTreeMap::new();
        while let Some((movement_cost_ft, cell)) = frontier.pop_first() {
            if cell == goal {
                let mut path = Vec::new();
                let mut current = goal;
                while current != actor.cell() {
                    path.push(current);
                    current = *parents.get(&current).ok_or(RuleError::NoPath)?;
                }
                path.reverse();
                return Ok(path);
            }
            for next in self.map.neighbors(cell) {
                let Ok(step_cost_ft) = self.step_cost(actor, cell, next) else {
                    continue;
                };
                let Some(next_cost_ft) = movement_cost_ft.checked_add(u32::from(step_cost_ft))
                else {
                    continue;
                };
                if max_cost.is_some_and(|maximum_cost_ft| next_cost_ft > u32::from(maximum_cost_ft))
                {
                    continue;
                }
                if movement_costs_ft
                    .get(&next)
                    .is_none_or(|old_cost_ft| next_cost_ft < *old_cost_ft)
                {
                    if let Some(old_cost_ft) = movement_costs_ft.insert(next, next_cost_ft) {
                        frontier.remove(&(old_cost_ft, next));
                    }
                    parents.insert(next, cell);
                    frontier.insert((next_cost_ft, next));
                }
            }
        }
        Err(RuleError::NoPath)
    }

    /// Every cell the combatant can end a move in with its remaining movement.
    pub fn reachable_cells(&self, id: u32) -> Result<Vec<Cell>, RuleError> {
        let actor = self.actor(id)?;
        if actor.health.incapacitated() {
            return Err(RuleError::Incapacitated);
        }
        let mut frontier = BTreeSet::from([(0_u16, actor.cell())]);
        let mut movement_costs_ft = BTreeMap::from([(actor.cell(), 0_u16)]);
        while let Some((movement_cost_ft, cell)) = frontier.pop_first() {
            for next in self.map.neighbors(cell) {
                let Ok(step_cost_ft) = self.step_cost(actor, cell, next) else {
                    continue;
                };
                let Some(next_cost_ft) = movement_cost_ft.checked_add(step_cost_ft) else {
                    continue;
                };
                if next_cost_ft > actor.movement_remaining_ft() {
                    continue;
                }
                if movement_costs_ft
                    .get(&next)
                    .is_none_or(|old_cost_ft| next_cost_ft < *old_cost_ft)
                {
                    if let Some(old_cost_ft) = movement_costs_ft.insert(next, next_cost_ft) {
                        frontier.remove(&(old_cost_ft, next));
                    }
                    frontier.insert((next_cost_ft, next));
                }
            }
        }
        Ok(movement_costs_ft
            .into_keys()
            .filter(|cell| {
                !self.actors.iter().any(|other| {
                    other.id() != id && self.overlaps(actor, *cell, other) && !other.health.dead
                })
            })
            .collect())
    }
}

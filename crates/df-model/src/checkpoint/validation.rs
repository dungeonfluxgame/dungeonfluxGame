use std::collections::{BTreeMap, BTreeSet};

use df_types::{MemberId, OperationId, RevisionLabel, SessionRevision};

use super::core::{
    AudienceScope, Basis, CheckpointError, CheckpointLimits, CheckpointPins, ContentReference,
    EffectId, EntityId, FactId, LogicalTime, RecordId, ReferenceInventory, RuleReference, TimerId,
};
use super::media::AssetReference;
use super::validation_continuity::validate_continuity;
use super::validation_world::validate_world;
use super::world::{AcceptedChoice, AcceptedDecision, GameFact, GameState, ScopedRuling};

pub(crate) struct Validator<'a> {
    pub(crate) basis: Basis,
    pub(crate) pins: &'a CheckpointPins,
    pub(crate) inventory: ReferenceInventory<'a>,
    limits: CheckpointLimits,
    records: usize,
    text_bytes: usize,
    members: BTreeSet<MemberId>,
    entities: BTreeSet<EntityId>,
    fact_index: BTreeMap<FactId, (OperationId, SessionRevision)>,
    intent_operations: BTreeMap<EffectId, OperationId>,
    timers: BTreeSet<TimerId>,
    claims: BTreeSet<RecordId>,
    episodes: BTreeSet<RecordId>,
    schedules: BTreeSet<RecordId>,
}

impl<'a> Validator<'a> {
    fn new(
        state: &GameState,
        basis: Basis,
        pins: &'a CheckpointPins,
        inventory: ReferenceInventory<'a>,
        limits: CheckpointLimits,
    ) -> Result<Self, CheckpointError> {
        if limits.maximum_records == 0
            || limits.maximum_text_bytes == 0
            || limits.maximum_total_text_bytes == 0
            || limits.maximum_retained_bytes == 0
        {
            return Err(CheckpointError::Capacity);
        }
        let mut records = 0usize;
        for count in [
            state.members.len(),
            state.entities.len(),
            state.characters.len(),
            state.resources.len(),
            state.inventory.len(),
            state.facts.len(),
            state.draws.len(),
            state.decisions.len(),
            state.pending.len(),
            state.intents.len(),
            state.timers.len(),
            state.active_effects.len(),
            state.knowledge.len(),
            state.beliefs.len(),
            state.memories.len(),
            state.schedules.len(),
            state.threats.len(),
            state.relationships.len(),
            state.conversations.len(),
            state.obligations.len(),
            state.encounters.len(),
            state.activity.len(),
            state.presentation.len(),
        ] {
            count_records(&mut records, count, limits.maximum_records)?;
        }
        let members = unique(state.members.iter().map(|x| x.member))?;
        let entities = unique(state.entities.iter().map(|x| x.id))?;
        let mut fact_index = BTreeMap::new();
        for fact in &state.facts {
            if fact_index
                .insert(fact.id, (fact.operation, fact.revision))
                .is_some()
            {
                return Err(CheckpointError::DuplicateIdentity);
            }
        }
        let mut intent_operations = BTreeMap::new();
        for intent in &state.intents {
            if intent_operations
                .insert(intent.id, intent.operation)
                .is_some()
            {
                return Err(CheckpointError::DuplicateIdentity);
            }
        }
        unique(state.pending.iter().map(|x| x.id))?;
        let timers = unique(state.timers.iter().map(|x| x.id))?;
        unique(state.pending.iter().map(|x| x.window.id))?;
        unique(state.active_effects.iter().map(|x| x.id))?;
        let claims = unique(state.beliefs.iter().map(|x| x.id))?;
        let episodes = unique(state.memories.iter().map(|x| x.id))?;
        let schedules = unique(state.schedules.iter().map(|x| x.id))?;
        unique(state.threats.iter().map(|x| x.id))?;
        unique(state.conversations.iter().map(|x| x.id))?;
        unique(state.obligations.iter().map(|x| x.id))?;
        unique(state.relationships.iter().map(|x| (x.subject, x.object)))?;
        unique(state.encounters.iter().map(|x| x.id))?;
        unique(state.presentation.iter().map(|x| x.id))?;
        unique(state.inventory.iter().map(|x| x.item))?;
        unique(state.characters.iter().map(|x| x.entity))?;
        unique(
            state
                .resources
                .iter()
                .map(|x| (x.owner, x.resource.as_str())),
        )?;
        Ok(Self {
            basis,
            pins,
            inventory,
            limits,
            records,
            text_bytes: 0,
            members,
            entities,
            fact_index,
            intent_operations,
            timers,
            claims,
            episodes,
            schedules,
        })
    }

    pub(crate) fn count_slice<T>(&mut self, items: &[T]) -> Result<(), CheckpointError> {
        count_records(&mut self.records, items.len(), self.limits.maximum_records)
    }

    pub(crate) fn check_text(&mut self, value: &str) -> Result<(), CheckpointError> {
        require(
            value.len() <= self.limits.maximum_text_bytes,
            CheckpointError::Capacity,
        )?;
        self.text_bytes = self
            .text_bytes
            .checked_add(value.len())
            .ok_or(CheckpointError::Capacity)?;
        require(
            self.text_bytes <= self.limits.maximum_total_text_bytes,
            CheckpointError::Capacity,
        )
    }

    pub(crate) fn check_content(
        &self,
        reference: &ContentReference,
    ) -> Result<(), CheckpointError> {
        require(
            reference.package == self.pins.content.package
                && self.inventory.content.contains(reference),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_rule(&self, reference: &RuleReference) -> Result<(), CheckpointError> {
        require(
            reference.catalog == self.pins.rules.catalog
                && self.inventory.rules.contains(reference),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_asset(&self, reference: &AssetReference) -> Result<(), CheckpointError> {
        require(
            reference.byte_length > 0 && self.inventory.assets.contains(reference),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_entity(&self, id: EntityId) -> Result<(), CheckpointError> {
        require(
            self.entities.contains(&id),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_member(&self, id: MemberId) -> Result<(), CheckpointError> {
        require(
            self.members.contains(&id),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_fact(&self, id: FactId) -> Result<(), CheckpointError> {
        require(
            self.fact_index.contains_key(&id),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_decision_fact(
        &self,
        id: FactId,
        operation: OperationId,
        revision: SessionRevision,
    ) -> Result<(), CheckpointError> {
        require(
            self.fact_index.get(&id) == Some(&(operation, revision)),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_decision_effect(
        &self,
        id: EffectId,
        operation: OperationId,
    ) -> Result<(), CheckpointError> {
        require(
            self.intent_operations.get(&id) == Some(&operation),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn has_timer(&self, id: TimerId) -> bool {
        self.timers.contains(&id)
    }

    pub(crate) fn check_claim(&self, id: RecordId) -> Result<(), CheckpointError> {
        require(self.claims.contains(&id), CheckpointError::InvalidReference)
    }

    pub(crate) fn check_episode(&self, id: RecordId) -> Result<(), CheckpointError> {
        require(
            self.episodes.contains(&id),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_schedule(&self, id: RecordId) -> Result<(), CheckpointError> {
        require(
            self.schedules.contains(&id),
            CheckpointError::InvalidReference,
        )
    }

    pub(crate) fn check_audience(&mut self, scope: &AudienceScope) -> Result<(), CheckpointError> {
        if let AudienceScope::Members(ids) = scope {
            self.count_slice(ids)?;
            unique(ids.iter().copied())?;
            for id in ids {
                self.check_member(*id)?;
            }
        }
        Ok(())
    }

    pub(crate) fn check_choice(&self, choice: &AcceptedChoice) -> Result<(), CheckpointError> {
        self.check_member(choice.participant)?;
        self.check_rule(&choice.source)
    }

    pub(crate) fn check_ruling(&mut self, ruling: &ScopedRuling) -> Result<(), CheckpointError> {
        self.check_member(ruling.adjudicator)?;
        self.check_rule(&ruling.source)?;
        self.check_audience(&ruling.audience)
    }

    pub(crate) fn check_same_epoch_basis(&self, candidate: Basis) -> Result<(), CheckpointError> {
        require(
            candidate.session == self.basis.session
                && candidate.run == self.basis.run
                && candidate.revision.epoch() == self.basis.revision.epoch()
                && candidate.revision <= self.basis.revision,
            CheckpointError::StaleBasis,
        )
    }

    pub(crate) fn check_current_basis(&self, candidate: Basis) -> Result<(), CheckpointError> {
        require(
            candidate.session == self.basis.session
                && candidate.run == self.basis.run
                && candidate.revision <= self.basis.revision,
            CheckpointError::StaleBasis,
        )
    }

    pub(crate) fn check_unique_content(
        &self,
        values: &[ContentReference],
    ) -> Result<(), CheckpointError> {
        for (index, value) in values.iter().enumerate() {
            self.check_content(value)?;
            require(
                !values[..index].contains(value),
                CheckpointError::DuplicateIdentity,
            )?;
        }
        Ok(())
    }
}

pub(crate) fn validate_state(
    state: &GameState,
    basis: Basis,
    pins: &CheckpointPins,
    inventory: ReferenceInventory<'_>,
    limits: CheckpointLimits,
) -> Result<(), CheckpointError> {
    let mut validator = Validator::new(state, basis, pins, inventory, limits)?;
    validate_world(&mut validator, state)?;
    validate_continuity(&mut validator, state)
}

pub(crate) fn committed_fact(
    state: &GameState,
    id: FactId,
) -> Option<(&GameFact, &AcceptedDecision)> {
    let record = state.facts.iter().find(|record| record.id == id)?;
    let decision = state.decisions.iter().find(|decision| {
        decision.operation == record.operation
            && decision.revision == record.revision
            && decision.facts.contains(&id)
    })?;
    Some((record, decision))
}

pub(crate) fn accepted_fact<'a>(
    state: &'a GameState,
    id: FactId,
    source_policy: &RevisionLabel,
) -> Result<&'a GameFact, CheckpointError> {
    let (record, decision) = committed_fact(state, id).ok_or(CheckpointError::InvalidReference)?;
    require(
        decision.source_policy == *source_policy,
        CheckpointError::InvalidReference,
    )?;
    Ok(record)
}

pub(crate) fn unique<T: Ord>(
    values: impl Iterator<Item = T>,
) -> Result<BTreeSet<T>, CheckpointError> {
    let mut seen = BTreeSet::new();
    for value in values {
        if !seen.insert(value) {
            return Err(CheckpointError::DuplicateIdentity);
        }
    }
    Ok(seen)
}

pub(crate) fn require(condition: bool, error: CheckpointError) -> Result<(), CheckpointError> {
    if condition { Ok(()) } else { Err(error) }
}

pub(crate) fn valid_time(time: LogicalTime) -> Result<(), CheckpointError> {
    require(time.ticks_per_second > 0, CheckpointError::InvalidTime)
}

pub(crate) fn check_time_range(
    from: LogicalTime,
    through: LogicalTime,
) -> Result<(), CheckpointError> {
    valid_time(from)?;
    valid_time(through)?;
    require(
        from.ticks_per_second == through.ticks_per_second && from.ticks <= through.ticks,
        CheckpointError::InvalidTime,
    )
}

fn count_records(records: &mut usize, count: usize, maximum: usize) -> Result<(), CheckpointError> {
    *records = records
        .checked_add(count)
        .ok_or(CheckpointError::Capacity)?;
    require(*records <= maximum, CheckpointError::Capacity)
}

pub(crate) fn ordered<T: Ord>(
    last: &mut BTreeMap<T, u32>,
    key: T,
    ordinal: u32,
) -> Result<(), CheckpointError> {
    if let Some(previous) = last.insert(key, ordinal) {
        require(
            previous.checked_add(1) == Some(ordinal),
            CheckpointError::InvalidOrder,
        )
    } else {
        require(ordinal == 0, CheckpointError::InvalidOrder)
    }
}

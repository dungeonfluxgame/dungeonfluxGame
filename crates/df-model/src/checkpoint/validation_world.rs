use std::collections::{BTreeMap, BTreeSet};

use df_types::RevisionLabel;

use super::core::{CheckpointError, ContentReference, EntityId, FactId};
use super::validation::{
    Validator, accepted_fact, check_time_range, ordered, require, unique, valid_time,
};
use super::world::{
    EffectKind, FactValue, GameState, ObligationAction, ObligationStatus, PendingInput,
    RelationshipAxisProvenance,
};

const MAX_TACTICAL_BLOB_BYTES: usize = 1024 * 1024;

pub(crate) fn validate_world(
    v: &mut Validator<'_>,
    state: &GameState,
) -> Result<(), CheckpointError> {
    validate_entities_and_inventory(v, state)?;
    validate_draws_facts_decisions(v, state)?;
    validate_pending_and_effects(v, state)?;
    validate_social_and_narrative(v, state)?;
    validate_encounters_and_presentation(v, state)?;
    Ok(())
}

fn validate_entities_and_inventory(
    v: &mut Validator<'_>,
    state: &GameState,
) -> Result<(), CheckpointError> {
    valid_time(state.logical_time)?;
    for x in &state.members {
        if let Some(id) = x.character {
            v.check_entity(id)?;
        }
    }
    for x in &state.entities {
        v.check_content(&x.definition)?;
        if let Some(id) = x.location {
            v.check_entity(id)?;
        }
    }
    for x in &state.characters {
        v.check_entity(x.entity)?;
        v.check_member(x.owner)?;
        v.check_content(&x.build)?;
        v.count_slice(&x.choices)?;
        for selected in &x.choices {
            v.check_choice(selected)?;
        }
        require(
            state
                .members
                .iter()
                .any(|link| link.member == x.owner && link.character == Some(x.entity)),
            CheckpointError::InvalidReference,
        )?;
    }
    for x in &state.resources {
        v.check_entity(x.owner)?;
        v.check_rule(&x.source)?;
        let trusted = v
            .inventory
            .resources
            .iter()
            .find(|admitted| {
                admitted.owner == x.owner
                    && admitted.resource == x.resource
                    && admitted.source == x.source
            })
            .ok_or(CheckpointError::InvalidResource)?;
        require(
            trusted.minimum <= trusted.maximum
                && x.minimum == trusted.minimum
                && x.maximum == trusted.maximum
                && x.value >= trusted.minimum
                && x.value <= trusted.maximum,
            CheckpointError::InvalidResource,
        )?;
    }
    for x in &state.inventory {
        v.check_entity(x.item)?;
        v.check_entity(x.owner)?;
        v.check_rule(&x.source)?;
        v.check_content(&x.origin)?;
        require(x.quantity > 0, CheckpointError::InvalidResource)?;
        if let Some(id) = x.attunement_owner {
            v.check_entity(id)?;
        }
    }
    Ok(())
}

fn validate_draws_facts_decisions(
    v: &mut Validator<'_>,
    state: &GameState,
) -> Result<(), CheckpointError> {
    let draws = unique(state.draws.iter().map(|x| (x.operation, x.ordinal)))?;
    let mut last_draw = BTreeMap::new();
    for x in &state.draws {
        v.check_rule(&x.source)?;
        require(
            x.sides > 0 && x.value > 0 && x.value <= x.sides,
            CheckpointError::InvalidDraw,
        )?;
        ordered(&mut last_draw, x.operation, x.ordinal)?;
    }
    let mut seen_facts = BTreeSet::new();
    let mut last_fact = BTreeMap::new();
    let mut last_revision = None;
    for x in &state.facts {
        require(x.revision <= v.basis.revision, CheckpointError::StaleBasis)?;
        if let Some(previous) = last_revision {
            require(previous <= x.revision, CheckpointError::InvalidOrder)?;
        }
        last_revision = Some(x.revision);
        ordered(&mut last_fact, x.operation, x.ordinal)?;
        if let Some(cause) = x.cause {
            require(
                seen_facts.contains(&cause),
                CheckpointError::InvalidReference,
            )?;
        }
        seen_facts.insert(x.id);
        v.check_audience(&x.audience)?;
        match &x.value {
            FactValue::EntityCreated {
                entity: id,
                definition,
            } => {
                v.check_entity(*id)?;
                v.check_content(definition)?;
            }
            FactValue::EntityMoved {
                entity: id,
                destination,
                ..
            } => {
                v.check_entity(*id)?;
                v.check_entity(*destination)?;
            }
            FactValue::ResourceChanged {
                entity: id, source, ..
            } => {
                v.check_entity(*id)?;
                v.check_rule(source)?;
            }
            FactValue::DrawAccepted { operation, ordinal } => {
                require(
                    *operation == x.operation && draws.contains(&(*operation, *ordinal)),
                    CheckpointError::InvalidReference,
                )?;
            }
            FactValue::ChoiceAccepted {
                choice: selected, ..
            } => v.check_choice(selected)?,
            FactValue::RulingAccepted {
                ruling: selected, ..
            } => v.check_ruling(selected)?,
            FactValue::TimeAdvanced { before, after } => check_time_range(*before, *after)?,
            FactValue::ContentEvent {
                definition,
                subjects,
            } => {
                v.check_content(definition)?;
                v.count_slice(subjects)?;
                for id in subjects {
                    v.check_entity(*id)?;
                }
            }
        }
    }
    unique(state.decisions.iter().map(|x| x.operation))?;
    for x in &state.decisions {
        require(x.revision <= v.basis.revision, CheckpointError::StaleBasis)?;
        v.count_slice(&x.facts)?;
        v.count_slice(&x.draws)?;
        v.count_slice(&x.effects)?;
        unique(x.facts.iter().copied())?;
        unique(x.draws.iter().copied())?;
        unique(x.effects.iter().copied())?;
        for id in &x.facts {
            v.check_decision_fact(*id, x.operation, x.revision)?;
        }
        for ordinal in &x.draws {
            require(
                draws.contains(&(x.operation, *ordinal)),
                CheckpointError::InvalidReference,
            )?;
        }
        for id in &x.effects {
            v.check_decision_effect(*id, x.operation)?;
        }
        if let Some(output) = &x.semantic_output {
            v.check_text(output)?;
        }
    }
    Ok(())
}

fn validate_pending_and_effects(
    v: &mut Validator<'_>,
    state: &GameState,
) -> Result<(), CheckpointError> {
    for x in &state.pending {
        require(x.basis == v.basis, CheckpointError::StaleBasis)?;
        v.check_fact(x.window.causal_fact)?;
        v.check_rule(&x.window.source)?;
        if let Some(id) = x.window.timer {
            require(v.has_timer(id), CheckpointError::InvalidReference)?;
        }
        v.count_slice(&x.choices)?;
        v.count_slice(&x.draw_ordinals)?;
        v.count_slice(&x.spent)?;
        v.count_slice(&x.rulings)?;
        for selected in &x.choices {
            v.check_choice(selected)?;
        }
        for id in &x.draw_ordinals {
            require(
                state
                    .draws
                    .iter()
                    .any(|draw| (draw.operation, draw.ordinal) == *id && draw.resolution == x.id),
                CheckpointError::InvalidReference,
            )?;
        }
        for spent in &x.spent {
            v.check_entity(spent.owner)?;
            v.check_rule(&spent.source)?;
            require(
                state.resources.iter().any(|resource| {
                    resource.owner == spent.owner && resource.resource == spent.resource
                }),
                CheckpointError::InvalidReference,
            )?;
        }
        for selected in &x.rulings {
            v.check_ruling(selected)?;
        }
        match &x.next {
            PendingInput::Choice { remaining }
            | PendingInput::Reaction { remaining }
            | PendingInput::Ruling {
                permitted: remaining,
                ..
            } => {
                require(!remaining.is_empty(), CheckpointError::InvalidContinuation)?;
                v.count_slice(remaining)?;
                for offer in remaining {
                    v.check_member(offer.participant)?;
                    v.check_rule(&offer.source)?;
                    require(
                        !offer.options.is_empty(),
                        CheckpointError::InvalidContinuation,
                    )?;
                    v.count_slice(&offer.options)?;
                    unique(offer.options.iter().map(RevisionLabel::as_str))?;
                }
                if let PendingInput::Ruling { source, .. } = &x.next {
                    v.check_rule(source)?;
                }
            }
            PendingInput::Roll {
                participant,
                sides,
                source,
            } => {
                v.check_member(*participant)?;
                v.check_rule(source)?;
                v.count_slice(sides)?;
                require(
                    !sides.is_empty() && sides.iter().all(|value| *value > 0),
                    CheckpointError::InvalidDraw,
                )?;
            }
        }
    }
    for x in &state.intents {
        v.check_same_epoch_basis(x.basis)?;
        require(x.generation > 0, CheckpointError::InvalidIntent)?;
        v.check_content(&x.definition)?;
        match x.kind {
            EffectKind::RunAi
            | EffectKind::RunMedia
            | EffectKind::LoadMemoryCandidates
            | EffectKind::CancelJob => {
                require(
                    x.job.is_some() && x.timer.is_none(),
                    CheckpointError::InvalidIntent,
                )?;
            }
            EffectKind::ArmTimer | EffectKind::CancelTimer => {
                require(
                    x.job.is_none() && x.timer.is_some_and(|id| v.has_timer(id)),
                    CheckpointError::InvalidIntent,
                )?;
            }
            EffectKind::PublishPresentation => {
                require(
                    x.job.is_none() && x.timer.is_none(),
                    CheckpointError::InvalidIntent,
                )?;
            }
        }
    }
    unique(state.intents.iter().map(|x| (x.operation, x.slot)))?;
    for x in &state.timers {
        v.check_same_epoch_basis(x.basis)?;
        require(x.generation > 0, CheckpointError::InvalidIntent)?;
        valid_time(x.due)?;
        v.check_rule(&x.source)?;
    }
    for x in &state.active_effects {
        v.check_rule(&x.source)?;
        v.check_fact(x.origin)?;
        valid_time(x.starts)?;
        if let Some(id) = x.source_entity {
            v.check_entity(id)?;
        }
        if let Some(id) = x.concentration_owner {
            v.check_entity(id)?;
        }
        if let Some(expires) = x.expires {
            check_time_range(x.starts, expires)?;
        }
        v.count_slice(&x.targets)?;
        v.count_slice(&x.choices)?;
        for id in &x.targets {
            v.check_entity(*id)?;
        }
        for selected in &x.choices {
            v.check_choice(selected)?;
        }
    }
    Ok(())
}

fn validate_social_and_narrative(
    v: &mut Validator<'_>,
    state: &GameState,
) -> Result<(), CheckpointError> {
    for x in &state.knowledge {
        v.check_member(x.observer)?;
        v.check_fact(x.fact)?;
        v.check_fact(x.source)?;
    }
    for x in &state.beliefs {
        v.check_entity(x.holder)?;
        v.check_entity(x.subject)?;
        v.check_content(&x.source)?;
        v.check_audience(&x.audience)?;
        v.count_slice(&x.evidence)?;
        for id in &x.evidence {
            v.check_fact(*id)?;
        }
        v.check_text(&x.claim)?;
    }
    for x in &state.memories {
        v.check_entity(x.holder)?;
        v.check_audience(&x.audience)?;
        v.count_slice(&x.source_facts)?;
        for id in &x.source_facts {
            v.check_fact(*id)?;
        }
        v.check_text(&x.retained_text)?;
        require(
            x.source_revision <= v.basis.revision,
            CheckpointError::StaleBasis,
        )?;
    }
    for x in &state.schedules {
        v.check_entity(x.entity)?;
        v.check_content(&x.definition)?;
        valid_time(x.due)?;
    }
    for x in &state.threats {
        v.check_content(&x.definition)?;
        require(
            x.capacity > 0 && x.progress <= x.capacity,
            CheckpointError::InvalidResource,
        )?;
    }
    for x in &state.relationships {
        v.check_entity(x.subject)?;
        v.check_entity(x.object)?;
        v.check_content(&x.policy)?;
        for axis in [
            &x.trust,
            &x.affection,
            &x.respect,
            &x.fear,
            &x.suspicion,
            &x.debt,
            &x.familiarity,
        ] {
            match &axis.provenance {
                RelationshipAxisProvenance::AuthoredBaseline { source } => {
                    v.check_content(source)?;
                }
                RelationshipAxisProvenance::AcceptedFact {
                    source,
                    fact,
                    source_policy,
                    witness,
                } => {
                    v.check_content(source)?;
                    accepted_fact(state, *fact, source_policy)?;
                    if let Some(witness_id) = witness {
                        let witness = state
                            .continuity
                            .witnesses
                            .iter()
                            .find(|witness| witness.id == *witness_id)
                            .ok_or(CheckpointError::InvalidReference)?;
                        require(
                            witness.fact == *fact && witness.observer == x.subject,
                            CheckpointError::InvalidReference,
                        )?;
                    }
                }
            }
        }
    }
    for x in &state.conversations {
        v.check_content(&x.topic)?;
        v.count_slice(&x.participants)?;
        v.count_slice(&x.accepted_facts)?;
        for id in &x.participants {
            v.check_entity(*id)?;
        }
        for id in &x.accepted_facts {
            v.check_fact(*id)?;
        }
    }
    for x in &state.obligations {
        v.check_entity(x.obligor)?;
        v.check_entity(x.beneficiary)?;
        v.check_content(&x.definition)?;
        v.check_content(&x.terms)?;
        v.check_content(&x.agreement.source)?;
        valid_time(x.agreement.at)?;
        require(
            x.agreement.at.ticks_per_second == state.logical_time.ticks_per_second
                && x.agreement.at.ticks <= state.logical_time.ticks,
            CheckpointError::InvalidTime,
        )?;
        if let Some(due) = x.due {
            require(
                due.ticks_per_second == x.agreement.at.ticks_per_second
                    && due.ticks >= x.agreement.at.ticks,
                CheckpointError::InvalidTime,
            )?;
        }
        check_obligation_event(
            state,
            x.obligor,
            x.beneficiary,
            &x.agreement.source,
            x.agreement.fact,
            &x.agreement.source_policy,
        )?;
        if let Some(due) = x.due {
            valid_time(due)?;
        }
        match (&x.status, &x.transition) {
            (ObligationStatus::Active, None) => {}
            (ObligationStatus::Active, Some(_)) | (_, None) => {
                return Err(CheckpointError::InvalidReference);
            }
            (status, Some(transition)) => {
                v.check_content(&transition.source)?;
                require(
                    transition.fact != x.agreement.fact,
                    CheckpointError::InvalidReference,
                )?;
                valid_time(transition.at)?;
                require(
                    transition.at.ticks_per_second == state.logical_time.ticks_per_second
                        && transition.at.ticks <= state.logical_time.ticks
                        && transition.at.ticks >= x.agreement.at.ticks,
                    CheckpointError::InvalidTime,
                )?;
                if transition.action == ObligationAction::Expire {
                    let due = x.due.ok_or(CheckpointError::InvalidTime)?;
                    require(
                        due.ticks_per_second == transition.at.ticks_per_second
                            && transition.at.ticks >= due.ticks,
                        CheckpointError::InvalidTime,
                    )?;
                }
                check_obligation_event(
                    state,
                    x.obligor,
                    x.beneficiary,
                    &transition.source,
                    transition.fact,
                    &transition.source_policy,
                )?;
                let matching_action = matches!(
                    (*status, transition.action),
                    (ObligationStatus::Fulfilled, ObligationAction::Fulfill)
                        | (ObligationStatus::Broken, ObligationAction::Break)
                        | (ObligationStatus::Expired, ObligationAction::Expire)
                        | (ObligationStatus::Cancelled, ObligationAction::Cancel)
                );
                require(matching_action, CheckpointError::InvalidReference)?;
            }
        }
    }
    v.check_content(&state.narrative.definition)?;
    v.count_slice(&state.narrative.active_beats)?;
    v.count_slice(&state.narrative.completed_beats)?;
    v.count_slice(&state.narrative.open_threads)?;
    v.count_slice(&state.narrative.accepted_facts)?;
    for x in state
        .narrative
        .active_beats
        .iter()
        .chain(&state.narrative.completed_beats)
        .chain(&state.narrative.open_threads)
    {
        v.check_content(x)?;
    }
    for id in &state.narrative.accepted_facts {
        v.check_fact(*id)?;
    }
    Ok(())
}

fn validate_encounters_and_presentation(
    v: &mut Validator<'_>,
    state: &GameState,
) -> Result<(), CheckpointError> {
    for x in &state.encounters {
        if let Some(tactical) = &x.tactical {
            require(tactical.schema == 1, CheckpointError::UnsupportedSchema)?;
            v.count_slice(&tactical.actors)?;
            require(
                !tactical.scene.is_empty()
                    && tactical.scene.len() <= MAX_TACTICAL_BLOB_BYTES
                    && !tactical.rules_state().is_empty()
                    && tactical.state.len() <= MAX_TACTICAL_BLOB_BYTES
                    && tactical.actors.len() == x.participants.len(),
                CheckpointError::Capacity,
            )?;
            if let Some(window) = tactical.reaction_window()? {
                require(
                    [window.reactor, window.provoker]
                        .iter()
                        .all(|actor| tactical.actors.iter().any(|(id, _)| id == actor)),
                    CheckpointError::InvalidReference,
                )?;
            }
            unique(tactical.actors.iter().map(|(id, _)| *id))?;
            unique(tactical.actors.iter().map(|(_, entity)| *entity))?;
            require(
                tactical
                    .actors
                    .iter()
                    .all(|(id, entity)| *id != 0 && x.participants.contains(entity)),
                CheckpointError::InvalidReference,
            )?;
        }
        v.check_content(&x.definition)?;
        v.check_content(&x.combat_policy)?;
        v.count_slice(&x.participants)?;
        v.count_slice(&x.turn_order)?;
        v.count_slice(&x.objectives)?;
        let participants = unique(x.participants.iter().copied())?;
        unique(x.turn_order.iter().copied())?;
        for id in &x.participants {
            v.check_entity(*id)?;
        }
        for id in &x.turn_order {
            require(participants.contains(id), CheckpointError::InvalidReference)?;
        }
        if let Some(id) = x.active_turn {
            require(
                x.turn_order.contains(&id),
                CheckpointError::InvalidReference,
            )?;
        }
        for definition in &x.objectives {
            v.check_content(definition)?;
        }
    }
    for x in &state.activity {
        v.check_member(x.member)?;
        valid_time(x.started)?;
        valid_time(x.ends)?;
        v.count_slice(&x.observed_facts)?;
        require(
            x.started.ticks_per_second == x.ends.ticks_per_second
                && x.started.ticks <= x.ends.ticks,
            CheckpointError::InvalidTime,
        )?;
        for id in &x.observed_facts {
            v.check_fact(*id)?;
        }
    }
    v.check_content(&state.tempo.policy)?;
    v.count_slice(&state.tempo.fatigue)?;
    for (definition, _) in &state.tempo.fatigue {
        v.check_content(definition)?;
    }
    for x in &state.presentation {
        v.check_content(&x.definition)?;
        v.check_audience(&x.audience)?;
        v.count_slice(&x.causal_facts)?;
        require(
            x.source_revision <= v.basis.revision,
            CheckpointError::StaleBasis,
        )?;
        for id in &x.causal_facts {
            v.check_fact(*id)?;
        }
    }
    Ok(())
}

fn check_obligation_event(
    state: &GameState,
    obligor: EntityId,
    beneficiary: EntityId,
    source: &ContentReference,
    fact: FactId,
    source_policy: &RevisionLabel,
) -> Result<(), CheckpointError> {
    let accepted = accepted_fact(state, fact, source_policy)?;
    require(
        matches!(
            &accepted.value,
            FactValue::ContentEvent { definition, subjects }
                if definition == source && subjects.as_slice() == [obligor, beneficiary]
        ),
        CheckpointError::InvalidReference,
    )
}

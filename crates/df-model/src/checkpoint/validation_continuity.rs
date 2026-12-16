use std::collections::BTreeSet;

use super::continuity::{AudioDestination, ContinuityState};
use super::core::{AudienceScope, CheckpointError, RecordId};
use super::validation::{Validator, check_time_range, require, unique, valid_time};
use super::validation_media::{
    validate_assets_and_cinematics, validate_bookends_and_generated, validate_recovery,
};
use super::world::GameState;

struct ContinuityIndices {
    summaries: BTreeSet<RecordId>,
    moments: BTreeSet<RecordId>,
    demands: BTreeSet<RecordId>,
    hooks: BTreeSet<RecordId>,
    candidates: BTreeSet<RecordId>,
    bookends: BTreeSet<RecordId>,
}

pub(crate) fn validate_continuity(
    v: &mut Validator<'_>,
    state: &GameState,
) -> Result<(), CheckpointError> {
    let all = &state.continuity;
    count_continuity_records(v, all)?;
    let indices = build_continuity_indices(all)?;
    validate_world_continuity(v, all)?;
    validate_memory_and_knowledge(v, all, &indices.summaries)?;
    validate_npcs_and_narrative(v, all, &indices.hooks)?;
    validate_remote_and_audio(v, all, state)?;
    validate_assets_and_cinematics(v, all, &indices.moments, &indices.demands)?;
    validate_bookends_and_generated(
        v,
        all,
        &indices.moments,
        &indices.bookends,
        &indices.candidates,
    )?;
    validate_recovery(v, all)?;
    Ok(())
}

fn count_continuity_records(
    v: &mut Validator<'_>,
    all: &ContinuityState,
) -> Result<(), CheckpointError> {
    macro_rules! top {
        ($($field:ident),+ $(,)?) => {
            $(v.count_slice(&all.$field)?;)+
        };
    }
    top!(
        creation,
        simulation,
        environment,
        travel,
        witnesses,
        rumors,
        journal,
        summaries,
        retrieval,
        retrieved,
        consolidation,
        npcs,
        hooks,
        arcs,
        presence,
        private_offers,
        knowledge_cues,
        moments,
        demands,
        asset_jobs,
        asset_dependencies,
        canonical_packs,
        shots,
        scenes,
        item_origins,
        bookends,
        exports,
        critical_cues,
        content_candidates,
        content_admissions
    );
    Ok(())
}

fn build_continuity_indices(all: &ContinuityState) -> Result<ContinuityIndices, CheckpointError> {
    let summaries = unique(all.summaries.iter().map(|summary| summary.id))?;
    unique(all.retrieval.iter().map(|request| request.id))?;
    let moments = unique(all.moments.iter().map(|moment| moment.id))?;
    let demands = unique(all.demands.iter().map(|demand| demand.id))?;
    let hooks = unique(all.hooks.iter().map(|hook| hook.id))?;
    let candidates = unique(all.content_candidates.iter().map(|candidate| candidate.id))?;
    let bookends = unique(all.bookends.iter().map(|bookend| bookend.spec.id))?;
    unique(all.creation.iter().map(|x| x.entity))?;
    unique(all.simulation.iter().map(|x| x.entity))?;
    unique(all.travel.iter().map(|x| x.id))?;
    unique(all.witnesses.iter().map(|x| x.id))?;
    unique(all.rumors.iter().map(|x| x.id))?;
    unique(all.journal.iter().map(|x| x.id))?;
    unique(all.consolidation.iter().map(|x| x.id))?;
    unique(all.npcs.iter().map(|x| x.entity))?;
    unique(all.arcs.iter().map(|x| x.id))?;
    unique(all.presence.iter().map(|x| x.member))?;
    unique(all.private_offers.iter().map(|x| x.id))?;
    unique(all.knowledge_cues.iter().map(|x| x.id))?;
    unique(all.asset_jobs.iter().map(|x| x.job))?;
    unique(all.shots.iter().map(|x| x.id))?;
    unique(all.exports.iter().map(|x| x.id))?;
    unique(all.critical_cues.iter().map(|x| x.id))?;
    unique(all.asset_dependencies.iter().map(|x| x.asset.key.as_str()))?;
    Ok(ContinuityIndices {
        summaries,
        moments,
        demands,
        hooks,
        candidates,
        bookends,
    })
}

fn validate_world_continuity(
    v: &mut Validator<'_>,
    all: &ContinuityState,
) -> Result<(), CheckpointError> {
    for x in &all.creation {
        v.check_entity(x.entity)?;
        v.check_member(x.member)?;
        if let Some(value) = &x.ancestry {
            v.check_content(value)?;
        }
        if let Some(value) = &x.background {
            v.check_content(value)?;
        }
        v.count_slice(&x.classes)?;
        v.count_slice(&x.choices)?;
        for value in &x.classes {
            v.check_content(value)?;
        }
        for value in &x.choices {
            v.check_choice(value)?;
        }
    }
    for x in &all.simulation {
        v.check_entity(x.entity)?;
        v.check_content(&x.policy)?;
        valid_time(x.last_advanced)?;
    }
    if let Some(x) = &all.catch_up {
        v.check_content(&x.policy)?;
        valid_time(x.time)?;
        v.count_slice(&x.pending_events)?;
        unique(x.pending_events.iter().copied())?;
        for id in &x.pending_events {
            v.check_schedule(*id)?;
        }
    }
    for x in &all.environment {
        v.check_entity(x.location)?;
        v.check_content(&x.definition)?;
        v.count_slice(&x.change_facts)?;
        for id in &x.change_facts {
            v.check_fact(*id)?;
        }
    }
    for x in &all.travel {
        v.check_entity(x.from)?;
        v.check_entity(x.destination)?;
        v.check_content(&x.route)?;
        v.check_rule(&x.source)?;
        v.count_slice(&x.travelers)?;
        for id in &x.travelers {
            v.check_entity(*id)?;
        }
        check_time_range(x.starts, x.arrives)?;
    }
    Ok(())
}

fn validate_memory_and_knowledge(
    v: &mut Validator<'_>,
    all: &ContinuityState,
    summaries: &BTreeSet<RecordId>,
) -> Result<(), CheckpointError> {
    for x in &all.witnesses {
        v.check_entity(x.observer)?;
        v.check_fact(x.fact)?;
        valid_time(x.perceived_at)?;
        v.check_content(&x.source)?;
    }
    for x in &all.rumors {
        v.check_claim(x.claim)?;
        v.check_entity(x.sender)?;
        v.check_entity(x.recipient)?;
        v.check_content(&x.policy)?;
        v.check_audience(&x.audience)?;
        v.count_slice(&x.evidence)?;
        for id in &x.evidence {
            v.check_fact(*id)?;
        }
    }
    for x in &all.journal {
        v.check_audience(&x.audience)?;
        v.count_slice(&x.source_facts)?;
        v.count_slice(&x.attributed_claims)?;
        for id in &x.source_facts {
            v.check_fact(*id)?;
        }
        for id in &x.attributed_claims {
            v.check_claim(*id)?;
        }
        v.check_text(&x.text)?;
    }
    for x in &all.summaries {
        require(
            x.source_revision <= v.basis.revision,
            CheckpointError::StaleBasis,
        )?;
        require(
            x.source_digest == v.pins.content.content_digest,
            CheckpointError::ContentMismatch,
        )?;
        v.check_content(&x.policy)?;
        v.check_audience(&x.audience)?;
        v.count_slice(&x.episodes)?;
        v.count_slice(&x.derived_claims)?;
        for id in &x.episodes {
            v.check_episode(*id)?;
        }
        for id in &x.derived_claims {
            v.check_claim(*id)?;
        }
        v.check_text(&x.text)?;
    }
    for x in &all.retrieval {
        v.check_current_basis(x.basis)?;
        v.check_member(x.observer)?;
        v.check_content(&x.policy)?;
        check_time_range(x.from, x.through)?;
        require(
            x.maximum_items > 0
                && x.maximum_bytes > 0
                && x.maximum_tokens > 0
                && x.access_generation > 0,
            CheckpointError::Capacity,
        )?;
        require(
            x.source_digest == v.pins.content.content_digest,
            CheckpointError::ContentMismatch,
        )?;
        v.count_slice(&x.topics)?;
        v.count_slice(&x.entities)?;
        for value in &x.topics {
            v.check_content(value)?;
        }
        for id in &x.entities {
            v.check_entity(*id)?;
        }
    }
    for x in &all.retrieved {
        let request = all
            .retrieval
            .iter()
            .find(|request| request.id == x.request)
            .ok_or(CheckpointError::InvalidReference)?;
        require(
            x.source_revision == request.basis.revision,
            CheckpointError::StaleBasis,
        )?;
        require(
            x.access_generation == request.access_generation
                && x.index_generation == request.index_generation,
            CheckpointError::InvalidReference,
        )?;
        let items = x
            .episodes
            .len()
            .checked_add(x.facts.len())
            .and_then(|count| count.checked_add(x.attributed_claims.len()))
            .and_then(|count| count.checked_add(x.snippets.len()))
            .ok_or(CheckpointError::Capacity)?;
        require(
            u64::try_from(items).map_err(|_| CheckpointError::Capacity)?
                <= u64::from(request.maximum_items),
            CheckpointError::Capacity,
        )?;
        let bytes = x.snippets.iter().try_fold(0u64, |sum, text| {
            let length = u64::try_from(text.len()).map_err(|_| CheckpointError::Capacity)?;
            sum.checked_add(length).ok_or(CheckpointError::Capacity)
        })?;
        require(bytes <= request.maximum_bytes, CheckpointError::Capacity)?;
        v.count_slice(&x.episodes)?;
        v.count_slice(&x.facts)?;
        v.count_slice(&x.attributed_claims)?;
        v.count_slice(&x.snippets)?;
        for id in &x.episodes {
            v.check_episode(*id)?;
        }
        for id in &x.facts {
            v.check_fact(*id)?;
        }
        for id in &x.attributed_claims {
            v.check_claim(*id)?;
        }
        for value in &x.snippets {
            v.check_text(value)?;
        }
    }
    for x in &all.consolidation {
        v.check_current_basis(x.basis)?;
        require(
            x.source_revision <= v.basis.revision,
            CheckpointError::StaleBasis,
        )?;
        require(
            x.source_digest == v.pins.content.content_digest,
            CheckpointError::ContentMismatch,
        )?;
        v.count_slice(&x.episodes)?;
        v.count_slice(&x.summaries)?;
        for id in &x.episodes {
            v.check_episode(*id)?;
        }
        for id in &x.summaries {
            require(summaries.contains(id), CheckpointError::InvalidReference)?;
        }
    }
    Ok(())
}

fn validate_npcs_and_narrative(
    v: &mut Validator<'_>,
    all: &ContinuityState,
    hooks: &BTreeSet<RecordId>,
) -> Result<(), CheckpointError> {
    for x in &all.npcs {
        v.check_entity(x.entity)?;
        v.check_content(&x.role)?;
        v.check_content(&x.personality)?;
        v.count_slice(&x.motivations)?;
        v.count_slice(&x.goals)?;
        v.count_slice(&x.needs)?;
        v.count_slice(&x.fears)?;
        v.count_slice(&x.known_facts)?;
        v.count_slice(&x.beliefs)?;
        v.count_slice(&x.secrets)?;
        v.check_unique_content(&x.motivations)?;
        v.check_unique_content(&x.goals)?;
        v.check_unique_content(&x.needs)?;
        v.check_unique_content(&x.fears)?;
        for id in &x.known_facts {
            v.check_fact(*id)?;
        }
        for id in &x.beliefs {
            v.check_claim(*id)?;
        }
        for secret in &x.secrets {
            v.check_entity(secret.holder)?;
            v.check_content(&secret.policy)?;
            v.check_audience(&secret.permitted_audience)?;
            v.count_slice(&secret.claims)?;
            for id in &secret.claims {
                v.check_claim(*id)?;
            }
        }
    }
    for x in &all.hooks {
        v.check_member(x.member)?;
        v.check_content(&x.definition)?;
        v.check_audience(&x.audience)?;
        require(x.consent_generation > 0, CheckpointError::InvalidReference)?;
        v.count_slice(&x.source_facts)?;
        for id in &x.source_facts {
            v.check_fact(*id)?;
        }
    }
    for x in &all.arcs {
        v.check_content(&x.definition)?;
        v.check_content(&x.phase)?;
        v.count_slice(&x.source_facts)?;
        v.count_slice(&x.active_hooks)?;
        for id in &x.source_facts {
            v.check_fact(*id)?;
        }
        for id in &x.active_hooks {
            require(hooks.contains(id), CheckpointError::InvalidReference)?;
        }
    }
    Ok(())
}

fn validate_remote_and_audio(
    v: &mut Validator<'_>,
    all: &ContinuityState,
    state: &GameState,
) -> Result<(), CheckpointError> {
    if let Some(x) = &all.remote {
        v.check_content(&x.definition)?;
        require(
            x.maximum_participants > 0
                && x.maximum_connections > 0
                && state.members.len() <= x.maximum_participants as usize,
            CheckpointError::Capacity,
        )?;
    }
    let bindings = unique(all.presence.iter().flat_map(|x| x.bindings.iter().copied()))?;
    for x in &all.presence {
        v.check_member(x.member)?;
        v.check_content(&x.policy)?;
        v.count_slice(&x.bindings)?;
    }
    if let Some(x) = &all.audio {
        v.check_content(&x.policy)?;
        v.count_slice(&x.outputs)?;
        v.count_slice(&x.captures)?;
        unique(x.outputs.iter().map(|x| x.id))?;
        unique(x.captures.iter().map(|x| x.id))?;
        for output in &x.outputs {
            require(output.generation > 0, CheckpointError::InvalidIntent)?;
            v.check_audience(&output.audience)?;
            match output.destination {
                AudioDestination::PublicRoom(id) => {
                    require(
                        bindings.contains(&id) && output.audience == AudienceScope::Shared,
                        CheckpointError::InvalidReference,
                    )?;
                }
                AudioDestination::PrivateListener {
                    member: id,
                    binding,
                } => {
                    v.check_member(id)?;
                    require(
                        all.presence.iter().any(|presence| {
                            presence.member == id && presence.bindings.contains(&binding)
                        }) && output.device_unlocked
                            && matches!(
                                &output.audience,
                                AudienceScope::Members(ids) if ids.contains(&id) && ids.len() == 1
                            ),
                        CheckpointError::InvalidReference,
                    )?;
                }
            }
        }
        for capture in &x.captures {
            v.check_member(capture.member)?;
            require(
                capture.generation > 0
                    && all.presence.iter().any(|presence| {
                        presence.member == capture.member
                            && presence.bindings.contains(&capture.binding)
                    }),
                CheckpointError::InvalidIntent,
            )?;
            if let Some(id) = capture.permitted_offer {
                require(
                    state.pending.iter().any(|pending| pending.window.id == id),
                    CheckpointError::InvalidReference,
                )?;
            }
        }
    }
    for x in &all.private_offers {
        v.check_member(x.member)?;
        v.check_content(&x.policy)?;
        v.count_slice(&x.facts)?;
        for id in &x.facts {
            v.check_fact(*id)?;
        }
        require(
            x.access_generation > 0
                && state
                    .pending
                    .iter()
                    .any(|pending| pending.id == x.resolution && pending.window.id == x.window),
            CheckpointError::InvalidReference,
        )?;
    }
    for x in &all.knowledge_cues {
        v.check_audience(&x.audience)?;
        v.check_content(&x.definition)?;
        v.count_slice(&x.source_facts)?;
        for id in &x.source_facts {
            v.check_fact(*id)?;
        }
    }
    Ok(())
}

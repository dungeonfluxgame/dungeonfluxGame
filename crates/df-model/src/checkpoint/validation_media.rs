use std::collections::BTreeSet;

use super::continuity::ContinuityState;
use super::core::{CHECKPOINT_SCHEMA, CheckpointError, RecordId};
use super::media::{
    AssetLifecycle, AssetRequestKey, ContentValidation, FactSelection, RestoreKind, ShotPlan,
};
use super::validation::{Validator, require, unique, valid_time};

fn validate_request_key(
    v: &mut Validator<'_>,
    moments: &BTreeSet<RecordId>,
    key: &AssetRequestKey,
) -> Result<(), CheckpointError> {
    require(
        key.schema == CHECKPOINT_SCHEMA && moments.contains(&key.moment),
        CheckpointError::InvalidReference,
    )?;
    require(
        key.source == v.pins.content.content_digest,
        CheckpointError::ContentMismatch,
    )?;
    v.check_audience(&key.audience)?;
    for reference in &key.references {
        v.check_asset(reference)?;
    }
    Ok(())
}

fn validate_shot(
    v: &mut Validator<'_>,
    moments: &BTreeSet<RecordId>,
    shot: &ShotPlan,
) -> Result<(), CheckpointError> {
    require(
        moments.contains(&shot.moment) && shot.duration_ticks > 0,
        CheckpointError::InvalidReference,
    )?;
    v.check_audience(&shot.audience)?;
    v.check_content(&shot.definition)?;
    v.check_content(&shot.performance.definition)?;
    for id in &shot.subjects {
        v.check_entity(*id)?;
    }
    for value in &shot.references {
        v.check_asset(value)?;
    }
    for id in &shot.performance.emphasis_facts {
        v.check_fact(*id)?;
    }
    if let Some(value) = &shot.performance.voice {
        v.check_asset(value)?;
    }
    Ok(())
}

fn count_shot_records(v: &mut Validator<'_>, shot: &ShotPlan) -> Result<(), CheckpointError> {
    v.count_slice(&shot.subjects)?;
    v.count_slice(&shot.references)?;
    v.count_slice(&shot.performance.emphasis_facts)
}

fn validate_fact_selection(
    v: &mut Validator<'_>,
    selection: &FactSelection,
) -> Result<(), CheckpointError> {
    v.check_audience(&selection.audience)?;
    for id in &selection.facts {
        v.check_fact(*id)?;
    }
    for id in &selection.attributed_claims {
        v.check_claim(*id)?;
    }
    Ok(())
}

pub(crate) fn validate_assets_and_cinematics(
    v: &mut Validator<'_>,
    all: &ContinuityState,
    moments: &BTreeSet<RecordId>,
    demands: &BTreeSet<RecordId>,
) -> Result<(), CheckpointError> {
    for x in &all.moments {
        v.check_entity(x.location)?;
        v.check_content(&x.semantic_focus)?;
        v.check_audience(&x.audience)?;
        v.count_slice(&x.characters)?;
        v.count_slice(&x.facts)?;
        v.count_slice(&x.attributed_claims)?;
        for id in &x.characters {
            v.check_entity(*id)?;
        }
        for id in &x.facts {
            v.check_fact(*id)?;
        }
        for id in &x.attributed_claims {
            v.check_claim(*id)?;
        }
    }
    for x in &all.demands {
        v.check_current_basis(x.basis)?;
        validate_request_key(v, moments, &x.key)?;
        v.check_content(&x.policy)?;
        valid_time(x.expires)?;
        // Retained demand mode is its admission policy; the default applies to new jobs.
        require(x.maximum_bytes > 0, CheckpointError::Capacity)?;
        v.count_slice(&x.key.references)?;
    }
    for x in &all.asset_jobs {
        require(
            demands.contains(&x.demand) && x.generation > 0,
            CheckpointError::InvalidIntent,
        )?;
        if let Some(value) = &x.published {
            v.check_asset(value)?;
        }
        require(
            !matches!(x.state, AssetLifecycle::Ready) || x.published.is_some(),
            CheckpointError::InvalidIntent,
        )?;
    }
    for x in &all.asset_dependencies {
        v.check_asset(&x.asset)?;
        v.count_slice(&x.prerequisites)?;
        for value in &x.prerequisites {
            v.check_asset(value)?;
        }
    }
    // Dependencies are immutable references; any cycle is rejected before canonical admission.
    let mut pending = Vec::new();
    let mut visited = Vec::new();
    for start in &all.asset_dependencies {
        pending.clear();
        visited.clear();
        pending.push(&start.asset);
        while let Some(current) = pending.pop() {
            if visited.contains(&current) {
                continue;
            }
            visited.push(current);
            if let Some(record) = all.asset_dependencies.iter().find(|x| &x.asset == current) {
                for next in &record.prerequisites {
                    require(next != &start.asset, CheckpointError::InvalidReference)?;
                    pending.push(next);
                }
            }
        }
    }
    for x in &all.canonical_packs {
        v.check_content(&x.bible.definition)?;
        v.count_slice(&x.bible.palette)?;
        v.count_slice(&x.bible.references)?;
        v.count_slice(&x.identities)?;
        v.check_text(&x.bible.style)?;
        for value in &x.bible.references {
            v.check_asset(value)?;
        }
        for identity in &x.identities {
            v.check_entity(identity.entity)?;
            v.count_slice(&identity.source_facts)?;
            v.count_slice(&identity.appearances)?;
            v.count_slice(&identity.sound)?;
            if let Some(appearance) = &identity.character_appearance {
                require(
                    !appearance.features.trim().is_empty() && !appearance.outfit.trim().is_empty(),
                    CheckpointError::InvalidReference,
                )?;
                v.check_text(&appearance.features)?;
                v.check_text(&appearance.outfit)?;
            }
            for id in &identity.source_facts {
                v.check_fact(*id)?;
            }
            for value in identity.appearances.iter().chain(&identity.sound) {
                v.check_asset(value)?;
            }
            if let Some(value) = &identity.voice {
                v.check_asset(value)?;
            }
        }
    }
    for x in &all.shots {
        validate_shot(v, moments, x)?;
        count_shot_records(v, x)?;
    }
    if let Some(x) = &all.prefetch {
        v.check_content(&x.definition)?;
        require(
            x.maximum_candidates > 0
                && x.maximum_branches > 0
                && x.maximum_bytes > 0
                && x.maximum_duration_ticks > 0,
            CheckpointError::Capacity,
        )?;
    }
    for x in &all.scenes {
        v.check_entity(x.scene)?;
        v.check_asset(&x.geometry)?;
        v.count_slice(&x.source_facts)?;
        require(
            all.canonical_packs
                .iter()
                .any(|pack| pack.revision == x.canonical_pack),
            CheckpointError::InvalidReference,
        )?;
        for id in &x.source_facts {
            v.check_fact(*id)?;
        }
    }
    for x in &all.item_origins {
        v.check_entity(x.item)?;
        v.check_fact(x.source_fact)?;
        v.check_content(&x.definition)?;
    }
    Ok(())
}

pub(crate) fn validate_bookends_and_generated(
    v: &mut Validator<'_>,
    all: &ContinuityState,
    moments: &BTreeSet<RecordId>,
    bookends: &BTreeSet<RecordId>,
    candidates: &BTreeSet<RecordId>,
) -> Result<(), CheckpointError> {
    for x in &all.bookends {
        v.check_current_basis(x.spec.basis)?;
        v.check_content(&x.spec.policy)?;
        v.check_audience(&x.spec.audience)?;
        valid_time(x.spec.expires)?;
        validate_fact_selection(v, &x.selection)?;
        v.check_asset(&x.fallback)?;
        require(
            x.spec.from <= x.spec.through
                && x.spec.through <= v.basis.revision
                && x.spec.maximum_shots > 0
                && x.spec.maximum_duration_ticks > 0
                && x.spec.maximum_text_bytes > 0
                && x.spec.maximum_asset_bytes > 0
                && x.spec.audience == x.selection.audience,
            CheckpointError::InvalidReference,
        )?;
        require(
            x.shots.len() <= x.spec.maximum_shots as usize,
            CheckpointError::Capacity,
        )?;
        v.count_slice(&x.selection.facts)?;
        v.count_slice(&x.selection.attributed_claims)?;
        v.count_slice(&x.shots)?;
        v.count_slice(&x.captions)?;
        for value in &x.shots {
            validate_shot(v, moments, value)?;
            require(
                value.audience == x.spec.audience,
                CheckpointError::InvalidReference,
            )?;
            count_shot_records(v, value)?;
        }
        for value in &x.captions {
            v.check_text(value)?;
        }
    }
    for x in &all.exports {
        require(
            bookends.contains(&x.bookend)
                && x.access_generation > 0
                && x.source_revision <= v.basis.revision
                && !x.downloaded_copy_retraction_supported,
            CheckpointError::InvalidReference,
        )?;
        validate_fact_selection(v, &x.selection)?;
        valid_time(x.expires)?;
        v.count_slice(&x.recipients)?;
        v.count_slice(&x.assets)?;
        v.count_slice(&x.rights)?;
        v.count_slice(&x.selection.facts)?;
        v.count_slice(&x.selection.attributed_claims)?;
        require(
            !x.recipients.is_empty() && !x.rights.is_empty(),
            CheckpointError::InvalidReference,
        )?;
        for id in &x.recipients {
            v.check_member(*id)?;
        }
        for value in &x.assets {
            v.check_asset(value)?;
        }
    }
    for x in &all.critical_cues {
        v.check_fact(x.fact)?;
        v.check_audience(&x.audience)?;
        v.check_content(&x.policy)?;
        v.count_slice(&x.ready_assets)?;
        require(x.maximum_duration_ticks > 0, CheckpointError::Capacity)?;
        for value in &x.ready_assets {
            v.check_asset(value)?;
        }
    }
    for x in &all.content_candidates {
        v.check_current_basis(x.basis)?;
        v.check_content(&x.policy)?;
        v.check_content(&x.template)?;
        v.check_rule(&x.source)?;
        v.check_fact(x.origin)?;
        v.check_audience(&x.audience)?;
        v.count_slice(&x.bounded_parameters)?;
    }
    for x in &all.content_admissions {
        require(
            candidates.contains(&x.candidate),
            CheckpointError::InvalidReference,
        )?;
        v.check_rule(&x.source)?;
        v.count_slice(&x.disclosed_to)?;
        for id in &x.disclosed_to {
            v.check_member(*id)?;
        }
        if let Some(id) = x.approval {
            v.check_member(id)?;
        }
        if x.result == ContentValidation::StandardCompatible {
            v.check_content(&x.definition)?;
            require(
                x.handler == v.pins.rules.handler && x.ruleset == v.pins.rules.ruleset,
                CheckpointError::RulesMismatch,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn validate_recovery(
    v: &mut Validator<'_>,
    all: &ContinuityState,
) -> Result<(), CheckpointError> {
    v.count_slice(&all.recovery.retired_epochs)?;
    v.count_slice(&all.recovery.lost_ranges)?;
    v.count_slice(&all.recovery.redacted_records)?;
    v.count_slice(&all.recovery.unavailable_sources)?;
    unique(all.recovery.retired_epochs.iter().copied())?;
    for epoch in &all.recovery.retired_epochs {
        require(
            *epoch < v.basis.revision.epoch(),
            CheckpointError::StaleBasis,
        )?;
    }
    for range in &all.recovery.lost_ranges {
        require(
            range.from <= range.through && range.through < v.basis.revision,
            CheckpointError::StaleBasis,
        )?;
    }
    if let Some(origin) = &all.recovery.origin {
        require(
            origin.process_generation > 0,
            CheckpointError::InvalidIntent,
        )?;
        match origin.kind {
            RestoreKind::DebugFork => {
                require(origin.origin.run != v.basis.run, CheckpointError::WrongRun)?;
            }
            RestoreKind::Disaster => require(
                origin.origin.revision.epoch() < v.basis.revision.epoch()
                    && all
                        .recovery
                        .retired_epochs
                        .contains(&origin.origin.revision.epoch()),
                CheckpointError::StaleBasis,
            )?,
        }
    }
    Ok(())
}

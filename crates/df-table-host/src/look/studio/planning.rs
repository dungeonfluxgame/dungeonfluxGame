//! Pure look-version planning, record transitions, moderation fallback, and media naming helpers.

use tokio::sync::oneshot;

use df_imagery::CreatorCategory;
use df_playground::look::wire::{
    BodyFrame, ControlValue, LockState, LookDraft, LookLock, LookVersion, PackItem, PictureFailure,
    VersionState,
};

use super::failure_of;
use crate::imagegen::{
    GenerateError, GenerateRequestError, ImageRequest, JobState, JobView, Purpose, ThingReference,
};
use crate::look::catalog::{PublicHero, Studio, merge_look_style_avoid};
use crate::look::jev::{LookJudgement, judge_look};
use crate::look::request::{DraftCause, LookError, PoseView};
use crate::look::store::StudioRecord;
use crate::state::AppState;
use crate::text::TextRuntime;

/// Lead instruction giving a player's custom description top visual priority over defaults.
const CUSTOM_FIRST_LEAD: &str = concat!(
    "Priority player appearance instructions (depict every requested trait, hairstyle, facial ",
    "hair, expression, scar, clothing, and aesthetic faithfully and visibly, overriding any ",
    "conflicting baseline default): "
);

/// Reinforcing suffix on tune-up edits so requested changes visibly override unchanged boilerplate.
pub(in crate::look::studio) const CUSTOM_EDIT_TAIL: &str = concat!(
    " Make the requested visual change clearly and unmistakably visible in the edited picture; ",
    "keep the hero's identity, pose, head-to-feet framing, plain studio background, and light ",
    "only where they do not conflict with the requested change."
);

/// How a new version is asked for: by a refine (`locking` false), or by the lock-in of a design
/// with no kept version; with `wait`, the answer comes when its picture ended.
#[derive(Debug, Clone, Copy)]
pub(in crate::look::studio) struct VersionCall {
    pub(in crate::look::studio) seat: u64,
    pub(in crate::look::studio) kept: Option<u64>,
    pub(in crate::look::studio) locking: bool,
    pub(in crate::look::studio) wait: bool,
}

/// What a new version is made from: the version it edits, if any, and the draft.
pub(in crate::look) struct VersionPlan {
    pub(in crate::look) parent: Option<LookVersion>,
    pub(in crate::look) draft: LookDraft,
    pub(in crate::look) changes: Vec<String>,
    pub(in crate::look) prompt: String,
    pub(in crate::look) base: String,
    pub(in crate::look) things: Vec<ThingReference>,
    pub(in crate::look) avoid: Vec<String>,
}

impl VersionPlan {
    pub(in crate::look) fn request(
        &self,
        studio: &Studio,
        name: &str,
    ) -> Result<ImageRequest, LookError> {
        let avoid = merge_look_style_avoid(&self.avoid);
        ImageRequest::new(
            &self.prompt,
            name,
            Some(Purpose::Figure),
            Some(studio.prompts.pose_aspect),
        )
        .and_then(|request| request.editing(&self.base))
        .and_then(|request| request.showing(&self.things))
        .map(|request| request.avoiding(&avoid))
        .map_err(invalid_request)
    }
}

pub(in crate::look::studio) fn invalid_request(error: GenerateRequestError) -> LookError {
    LookError::Generate {
        cause: GenerateError::InvalidRequest(error),
    }
}

/// The stored picture of a job's end, or why there is none.
pub(in crate::look::studio) fn picture_of(
    end: Result<Result<JobView, GenerateError>, oneshot::error::RecvError>,
) -> Result<String, PictureFailure> {
    match end {
        Ok(Ok(JobView {
            state: JobState::Stored { provenance, .. },
            ..
        })) => Ok(provenance.media_file),
        Ok(Ok(JobView {
            state: JobState::Failed { error, .. },
            ..
        })) => Err(failure_of(&error)),
        Ok(Err(error)) => Err(failure_of(&error)),
        Ok(Ok(JobView {
            state: JobState::Running,
            ..
        }))
        | Err(_) => Err(PictureFailure::Stopped),
    }
}

/// Rejects an operation when `record` is already locked in or has a lock-in in progress.
pub(in crate::look::studio) fn check_not_locked(record: &StudioRecord) -> Result<(), LookError> {
    if let Some(lock) = &record.view.lock {
        return Err(match lock.state {
            LockState::Locked { .. } => LookError::Locked { hero: lock.hero },
            LockState::Portrait | LockState::Sheet { .. } => LookError::LockBusy,
        });
    }
    Ok(())
}

/// Refuses a refine the record does not take: the look is locked in or being locked, or the
/// phone's kept version is not the studio's.
pub(in crate::look::studio) fn check_refinable(
    record: &StudioRecord,
    kept: Option<u64>,
    locking: bool,
) -> Result<(), LookError> {
    match &record.view.lock {
        Some(LookLock {
            hero,
            state: LockState::Locked { .. },
        }) => return Err(LookError::Locked { hero: *hero }),
        Some(_) if !locking => return Err(LookError::LockBusy),
        _ => {}
    }
    // No kept version renders a new person from the base pose, whatever the studio keeps.
    if kept.is_some() && record.view.kept != kept {
        return Err(LookError::KeptChanged {
            kept: record.view.kept,
        });
    }
    Ok(())
}

pub(in crate::look::studio) fn version_mut(
    record: &mut StudioRecord,
    version: u64,
) -> Result<&mut LookVersion, LookError> {
    record
        .view
        .versions
        .iter_mut()
        .find(|known| known.id == version)
        .ok_or(LookError::UnknownVersion { version })
}

/// Records how version `id` ended: its picture, ready, or stale when a newer version was asked
/// for meanwhile (REF-032); or failed.
pub(in crate::look) fn arrive(
    record: &mut StudioRecord,
    id: u64,
    end: Result<String, VersionState>,
    took_ms: u64,
) -> Result<LookVersion, LookError> {
    let newer = record.view.versions.iter().any(|known| known.id > id);
    let found = version_mut(record, id)?;
    found.took_ms = Some(took_ms);
    match end {
        Ok(picture) => {
            found.picture = Some(picture);
            found.state = if newer {
                VersionState::Stale
            } else {
                VersionState::Ready
            };
        }
        Err(failed) => found.state = failed,
    }
    Ok(found.clone())
}

/// Makes `version` the kept one, when it may be kept; answers the version kept before.
pub(in crate::look) fn keep_in(
    record: &mut StudioRecord,
    version: u64,
) -> Result<Option<u64>, LookError> {
    let state = version_mut(record, version)?.state;
    if !state.keepable() {
        return Err(LookError::NotKeepable { version, state });
    }
    Ok(record.view.kept.replace(version))
}

/// Refuses a draft with a detail that is neither one Jev read for this seat's hero nor one of the
/// studio's rolled details: the words of every detail reach the image prompt.
pub(in crate::look) fn check_details(
    studio: &Studio,
    record: &StudioRecord,
    draft: &LookDraft,
) -> Result<(), LookError> {
    let unread = draft
        .details
        .iter()
        .any(|detail| !record.read_details.contains(detail) && !studio.rolls(detail));
    if unread {
        return Err(LookError::InvalidDraft {
            cause: DraftCause::UnreadDetail,
        });
    }
    Ok(())
}

/// The kept version of `record` when it is `kept`, checked as one a new version can edit.
pub(in crate::look::studio) fn parent_of(
    record: &StudioRecord,
    kept: Option<u64>,
) -> Result<Option<LookVersion>, LookError> {
    let Some(kept) = kept else {
        return Ok(None);
    };
    let parent = record
        .view
        .versions
        .iter()
        .find(|known| known.id == kept)
        .ok_or(LookError::UnknownVersion { version: kept })?;
    if parent.picture.is_none() || !parent.state.keepable() {
        return Err(LookError::NotKeepable {
            version: kept,
            state: parent.state,
        });
    }
    Ok(Some(parent.clone()))
}

/// Formats the mandatory visual trait constraints suffix appended to initial/fresh portrait
/// descriptions when non-empty.
pub(in crate::look::studio) fn trait_constraints_clause(positive_constraints: &[String]) -> String {
    if positive_constraints.is_empty() {
        String::new()
    } else {
        format!(
            " Mandatory visual trait constraints (never let species tropes override these): {}.",
            positive_constraints.join("; ")
        )
    }
}

/// Runs Jev's moderation and visual-translation judgement, falling back to `General` with an audit
/// line whenever the text service is unavailable or refuses to answer.
pub(in crate::look::studio) async fn judge_look_or_fallback(
    text: &TextRuntime,
    app: &AppState,
    scope: (&str, u64),
    description: &str,
    custom_prompt: Option<&str>,
) -> Result<LookJudgement, LookError> {
    match judge_look(text, description, custom_prompt).await {
        Ok(judgement) => Ok(judgement),
        Err(
            error @ (LookError::TextServiceMissing { .. }
            | LookError::TextService { .. }
            | LookError::AnswerRefused { .. }
            | LookError::InvalidModel { .. }),
        ) => {
            app.record_line_and_echo(format!(
                "LOOK judge_fallback {}={} cause={} action=proceed_direct",
                scope.0,
                scope.1,
                error.audit_key()
            ));
            Ok(LookJudgement {
                category: CreatorCategory::General,
                safe_visual_prompt: None,
            })
        }
        Err(error) => Err(error),
    }
}

/// What a new version of `hero` with the settled `draft` is made from: a first render of the
/// whole description on `base_pose`, or an edit of `parent` asking only for what changed (plus
/// any custom refinement prompt), with the base pose shown as a reference.
#[cfg(test)]
pub(in crate::look) fn plan_version(
    studio: &Studio,
    hero: &PublicHero,
    draft: LookDraft,
    parent: Option<LookVersion>,
    base_pose: &str,
    custom_prompt: Option<&str>,
) -> Result<VersionPlan, LookError> {
    plan_version_with_pose(studio, hero, draft, parent, base_pose, false, custom_prompt)
}

/// Plans a new version of `hero` with the settled `draft`, adding size-appropriate proportion
/// guidance on initial renders when a `Small` or `Tall` species reuses the `Medium` base pose
/// mannequin.
pub(in crate::look) fn plan_version_with_pose(
    studio: &Studio,
    hero: &PublicHero,
    draft: LookDraft,
    parent: Option<LookVersion>,
    base_pose: &str,
    reused_medium: bool,
    custom_prompt: Option<&str>,
) -> Result<VersionPlan, LookError> {
    let custom = custom_prompt
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let (positive_constraints, avoid) = studio.trait_constraints(hero, &draft);
    let constraints_clause = trait_constraints_clause(&positive_constraints);
    let Some(parent) = parent else {
        let base_description = studio.description(hero, &draft)?;
        // When the player supplied custom appearance instructions, omit strict baseline trait
        // constraints and negative bans so randomly rolled defaults (such as `facial_hair = none`
        // or `hair_length = shaved`) never fight what the player explicitly asked for (`BL-17`).
        let (description, first_avoid) = match &custom {
            Some(extra) => (
                format!(
                    "{CUSTOM_FIRST_LEAD}{extra}. Hero context and baseline traits: \
                     {base_description}"
                ),
                Vec::new(),
            ),
            None => (format!("{base_description}{constraints_clause}"), avoid),
        };
        let frame = studio.frame_of(&hero.species)?;
        let prompt = studio.first_prompt_for_frame(&description, frame, reused_medium);
        return Ok(VersionPlan {
            parent: None,
            draft,
            changes: custom.into_iter().collect(),
            prompt,
            base: base_pose.to_owned(),
            things: Vec::new(),
            avoid: first_avoid,
        });
    };
    let control_changes = studio.changes(&hero.species, &parent.draft, &draft)?;
    let mut changes = Vec::with_capacity(control_changes.len() + usize::from(custom.is_some()));
    if let Some(extra) = &custom {
        changes.push(extra.clone());
    }
    changes.extend(control_changes.iter().cloned());
    if changes.is_empty() {
        return Err(LookError::NothingChanged);
    }
    let facial_hair_is_none = matches!(
        draft.values.get("facial_hair"),
        Some(ControlValue::Choice(fh)) if fh == "none"
    );
    let facial_hair_changed =
        parent.draft.values.get("facial_hair") != draft.values.get("facial_hair");
    let clean_shaven_note = if facial_hair_is_none && (custom.is_none() || facial_hair_changed) {
        " STRICT: clean-shaven face, completely smooth chin, cheeks, and upper lip — NO beard, \
         NO mustache, NO stubble, NO braided beard, NO facial hair whatsoever, even for gnomes \
         or dwarves."
    } else {
        ""
    };
    let edit_avoid = if custom.is_some() {
        let changed_values = draft
            .values
            .iter()
            .filter(|(id, value)| parent.draft.values.get(*id) != Some(*value))
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect();
        studio.trait_avoid_terms(&LookDraft {
            values: changed_values,
            details: Vec::new(),
        })
    } else {
        avoid
    };
    let prompt = match &custom {
        Some(extra) => {
            let mut prompt_changes = Vec::with_capacity(control_changes.len() + 1);
            prompt_changes.push(format!(
                "Apply this requested visual change prominently and visibly: {extra}"
            ));
            prompt_changes.extend(control_changes);
            format!(
                "{}{CUSTOM_EDIT_TAIL}{clean_shaven_note}",
                studio.edit_prompt(&prompt_changes)
            )
        }
        None => format!("{}{clean_shaven_note}", studio.edit_prompt(&changes)),
    };
    let base = parent.picture.clone().ok_or(LookError::NotKeepable {
        version: parent.id,
        state: parent.state,
    })?;
    Ok(VersionPlan {
        prompt,
        draft,
        changes,
        parent: Some(parent),
        base,
        things: vec![ThingReference {
            picture: base_pose.to_owned(),
            shows: studio.prompts.pose_shows.clone(),
        }],
        avoid: edit_avoid,
    })
}

/// The media library name of `item` of `hero`'s pack: the sheet is `ref-<hero id>`, as every
/// character's sheet is `ref-<id>`.
pub(in crate::look::studio) fn item_name(item: PackItem, hero: u64) -> String {
    match item {
        PackItem::Sheet => format!("ref-{hero}"),
        PackItem::Headshot => format!("head-{hero}"),
        PackItem::Portrait => format!("portrait-{hero}"),
        PackItem::Ready => format!("ready-{hero}"),
    }
}

pub(in crate::look::studio) fn version_name(seat: u64, version: u64) -> String {
    format!("look-{seat}-v{version}")
}

pub(in crate::look::studio) fn candidate_name(
    frame: BodyFrame,
    view: PoseView,
    number: u64,
) -> String {
    match view {
        PoseView::Base => format!("pose-{}-{number}", frame.key()),
        PoseView::Sheet => format!("pose-{}-sheet-{number}", frame.key()),
    }
}

pub(in crate::look::studio) fn parent_key(parent: Option<u64>) -> String {
    parent.map_or_else(|| "none".to_owned(), |parent| parent.to_string())
}

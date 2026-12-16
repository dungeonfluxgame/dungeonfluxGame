//! SRD 5.2.1 p. 184 social Influence resolution and 24-hour per-target retry lockouts.

use std::collections::BTreeMap;

use df_rules::influence::{
    Attitude, InfluenceInput, InfluenceOutcome, InfluenceResult, InfluenceSkill, ModeSource,
    RETRY_WAIT_HOURS, Willingness, WordQuality, WordTilt, resolve as resolve_influence,
};
use df_rules::roll::{Ability, Skill};

use super::super::request::{AnswerField, CheckError, CheckSheet, CheckVerdict, Feasibility};

/// 24 in-game hours between repeated Influence attempts on the same target and request
/// (SRD 5.2.1 p. 184).
pub(in crate::persona::check) const INFLUENCE_LOCKOUT_SECS: u64 = (RETRY_WAIT_HOURS as u64) * 3_600;

/// Per-`(character, target, topic)` Influence retry lockout table enforcing the SRD 5.2.1 p. 184
/// 24-hour wait after a failed social Influence check.
#[derive(Debug, Clone, Default)]
pub(in crate::persona::check) struct InfluenceLockouts {
    failed_at: BTreeMap<(String, String, String), u64>,
}

impl InfluenceLockouts {
    pub(super) fn remaining_secs(
        &self,
        character: &str,
        target: &str,
        topic: &str,
        now_game_secs: u64,
    ) -> Option<u64> {
        let key = (character.to_owned(), target.to_owned(), topic.to_owned());
        let last = self.failed_at.get(&key).copied()?;
        let elapsed = now_game_secs.saturating_sub(last);
        if elapsed < INFLUENCE_LOCKOUT_SECS {
            Some(INFLUENCE_LOCKOUT_SECS - elapsed)
        } else {
            None
        }
    }

    pub(super) fn record_failure(
        &mut self,
        character: &str,
        target: &str,
        topic: &str,
        now_game_secs: u64,
    ) {
        self.failed_at.insert(
            (character.to_owned(), target.to_owned(), topic.to_owned()),
            now_game_secs,
        );
    }
}

/// Context needed to resolve a `SociallyUnwilling` or `SociallyHesitant` verdict through
/// `df_rules::influence::resolve` (SRD 5.2.1 p. 184).
pub(in crate::persona::check) struct SocialInfluenceContext<'a> {
    pub(in crate::persona::check) character: &'a str,
    pub(in crate::persona::check) target_id: &'a str,
    pub(in crate::persona::check) topic: &'a str,
    pub(in crate::persona::check) attitude: Attitude,
    pub(in crate::persona::check) target_intelligence: u8,
    pub(in crate::persona::check) now_game_secs: u64,
    pub(in crate::persona::check) extra_sources: &'a [ModeSource],
}

pub(super) fn parse_attitude(raw: Option<&str>) -> Attitude {
    match raw.map(str::to_ascii_lowercase).as_deref() {
        Some("friendly") => Attitude::Friendly,
        Some("hostile") => Attitude::Hostile,
        _ => Attitude::Indifferent,
    }
}

/// Resolves a Layer 3 social check verdict (`SociallyUnwilling` or `SociallyHesitant`) directly
/// through `df_rules::influence::resolve`:
/// - `SociallyUnwilling` auto-fails with `NoRoll(NoRollCause::Unwilling)` regardless of any roll.
/// - `SociallyHesitant` enforces `DC = max(15, target_intelligence)`, attitude Adv/Disadv, and the
///   24-hour retry lockout per `(character, target_id, topic)`.
pub(in crate::persona::check) fn resolve_social_influence(
    verdict: &CheckVerdict,
    sheet: &CheckSheet,
    context: &SocialInfluenceContext<'_>,
    lockouts: &mut InfluenceLockouts,
    faces: &[u8],
) -> Result<InfluenceResult, CheckError> {
    if let Some(remaining_secs) = lockouts.remaining_secs(
        context.character,
        context.target_id,
        context.topic,
        context.now_game_secs,
    ) {
        return Err(CheckError::InfluenceLockedOut {
            target: context.target_id.to_owned(),
            remaining_secs,
        });
    }
    let willingness = match verdict.feasibility {
        Feasibility::SociallyUnwilling => Willingness::Unwilling,
        Feasibility::SociallyHesitant => Willingness::Hesitant,
        other => {
            return Err(CheckError::FeasibilityMismatch {
                feasibility: other,
                reason: verdict.reason,
            });
        }
    };
    let (skill, ability, proficiency_bonus) = if willingness == Willingness::Unwilling {
        (InfluenceSkill::Persuasion, Ability::Charisma, 0)
    } else {
        let call = verdict.call.as_ref().ok_or(CheckError::MissingField {
            field: AnswerField::Skill,
        })?;
        let raw_skill = call.skill.ok_or(CheckError::MissingField {
            field: AnswerField::Skill,
        })?;
        let skill = match raw_skill {
            Skill::Persuasion => InfluenceSkill::Persuasion,
            Skill::Deception => InfluenceSkill::Deception,
            Skill::Intimidation => InfluenceSkill::Intimidation,
            Skill::Performance => InfluenceSkill::Performance,
            Skill::AnimalHandling => InfluenceSkill::AnimalHandling,
            other => return Err(CheckError::UnsupportedSkill { skill: other }),
        };
        let bonus = if sheet.skill_expertise.contains(&raw_skill) {
            sheet.proficiency_bonus.saturating_mul(2)
        } else if sheet.skill_proficiencies.contains(&raw_skill) {
            sheet.proficiency_bonus
        } else {
            0
        };
        (skill, raw_skill.ability(), bonus)
    };
    let ability_modifier = sheet.modifier(ability)?;
    let resolved = resolve_influence(InfluenceInput {
        ability_modifier,
        proficiency_bonus,
        skill,
        attitude: context.attitude,
        monster_intelligence: context.target_intelligence,
        willingness,
        words: WordQuality {
            tilt: WordTilt::Neutral,
            reason: "standard tabletop influence",
        },
        extra_sources: context.extra_sources,
        faces,
    })
    .map_err(|error| CheckError::MalformedAnswer {
        reason: format!("influence resolution failed: {error:?}"),
    })?;
    if resolved.outcome == InfluenceOutcome::Failure {
        lockouts.record_failure(
            context.character,
            context.target_id,
            context.topic,
            context.now_game_secs,
        );
    }
    Ok(resolved)
}

pub(super) struct SocialRunPlan {
    pub(super) target_id: String,
    pub(super) topic: String,
    pub(super) attitude: Attitude,
    pub(super) target_intelligence: u8,
    pub(super) now_game_secs: u64,
    pub(super) extra_sources: Vec<ModeSource>,
    pub(super) dc: u8,
}

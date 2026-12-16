//! Layer 4 post-narration authority verifier and stand verdict validation.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::prompts::AUTHORITY_INSTRUCTION;
use super::types::{Moment, NarrateRequest, Told};
use crate::persona::story::{Question, StoryError, StoryRouteError, flag_of, malformed};
use crate::persona::story_next::judge;
use crate::text::TextRoute;

/// Closed-schema category of a Layer 4 post-narration authority violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::persona) enum AuthorityViolationKind {
    None,
    UncommittedKill,
    UncommittedSpell,
    UncommittedItemOrGold,
    UncommittedTeleport,
    IgnoredFailureOrImpossibility,
}

impl AuthorityViolationKind {
    pub(in crate::persona) const ALL: [Self; 6] = [
        Self::None,
        Self::UncommittedKill,
        Self::UncommittedSpell,
        Self::UncommittedItemOrGold,
        Self::UncommittedTeleport,
        Self::IgnoredFailureOrImpossibility,
    ];

    pub(in crate::persona) fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::UncommittedKill => "uncommitted_kill",
            Self::UncommittedSpell => "uncommitted_spell",
            Self::UncommittedItemOrGold => "uncommitted_item_or_gold",
            Self::UncommittedTeleport => "uncommitted_teleport",
            Self::IgnoredFailureOrImpossibility => "ignored_failure_or_impossibility",
        }
    }

    pub(in crate::persona) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// Validated verdict of the Layer 4 post-narration authority verifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::persona) struct AuthorityVerdict {
    pub(in crate::persona) violated: bool,
    pub(in crate::persona) kind: AuthorityViolationKind,
}

/// Server-committed outcome context audited by the Layer 4 authority verifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AuthorityContext {
    pub(super) moment: Moment,
    pub(super) deed: Option<String>,
    pub(super) outcome: Option<String>,
    pub(super) impossible: bool,
    pub(super) stays: bool,
    pub(super) nothing_happens: bool,
}

impl AuthorityContext {
    pub(super) fn from_request(request: &NarrateRequest) -> Self {
        Self {
            moment: request.moment,
            deed: request.told.deed.clone(),
            outcome: request.told.outcome.clone(),
            impossible: request.told.impossible,
            stays: request.told.stays,
            nothing_happens: matches!(request.moment, Moment::Look | Moment::Answer),
        }
    }

    fn as_json(&self) -> Value {
        json!({
            "moment": self.moment.key(),
            "deed": self.deed,
            "outcome": self.outcome,
            "impossible": self.impossible,
            "stays": self.stays,
            "nothing_happens": self.nothing_happens,
        })
    }
}

/// Server-authoritative verdict required before [`Moment::Stand`] may narrate how a hero's deed
/// affected the danger of a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::persona) enum StandVerdict {
    CommittedOutcome(String),
    Impossible,
}

/// Verifies that a [`Moment::Stand`] request carries both a deed and a server-produced verdict
/// (`outcome` or `impossible = true`) so free-form narration can never resolve a danger without
/// deterministic rules authority.
pub(in crate::persona) fn validate_stand_verdict(told: &Told) -> Result<StandVerdict, StoryError> {
    let has_deed = told
        .deed
        .as_deref()
        .map(str::trim)
        .is_some_and(|text| !text.is_empty());
    if !has_deed {
        return Err(malformed("a stand needs deed="));
    }
    if told.impossible {
        return Ok(StandVerdict::Impossible);
    }
    match told
        .outcome
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        Some(outcome) => Ok(StandVerdict::CommittedOutcome(outcome.to_owned())),
        None => Err(malformed(
            "a stand needs a server-committed outcome= or impossible=true",
        )),
    }
}

/// Closed JSON schema for the Layer 4 post-narration authority verifier.
pub(in crate::persona) fn authority_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["violated", "kind"],
        "properties": {
            "violated": {"type": "boolean"},
            "kind": {
                "type": "string",
                "enum": AuthorityViolationKind::ALL.map(AuthorityViolationKind::key)
            }
        }
    })
}

/// Parses and validates a closed-schema Layer 4 authority verifier answer.
pub(in crate::persona) fn read_authority_verdict(
    answer: &Value,
) -> Result<AuthorityVerdict, StoryError> {
    let violated = flag_of(answer, "violated")?;
    let kind = match answer.get("kind").and_then(Value::as_str) {
        Some(raw) => AuthorityViolationKind::from_key(raw)
            .ok_or_else(|| malformed(format!("unknown authority violation kind '{raw}'")))?,
        None => return Err(malformed("authority verdict needs kind")),
    };
    if violated && kind == AuthorityViolationKind::None {
        return Err(malformed(
            "violated=true requires a specific authority violation kind",
        ));
    }
    if !violated && kind != AuthorityViolationKind::None {
        return Err(malformed("violated=false requires kind=none"));
    }
    Ok(AuthorityVerdict { violated, kind })
}

/// Whether `line` breaches server rules authority against `context`. Fail-closed: an unreadable
/// verdict is treated as a violation so unverified mechanical claims are never spoken.
pub(super) async fn authority_violated(
    route: &TextRoute,
    line: &str,
    context: &AuthorityContext,
) -> Result<AuthorityVerdict, StoryRouteError> {
    let question = Question {
        operation: "story_narrate_authority",
        instruction: AUTHORITY_INSTRUCTION,
        schema: authority_schema(),
    };
    let facts = json!({
        "line": line,
        "authority": context.as_json(),
    });
    let verdict = judge(route, &question, facts, read_authority_verdict).await?;
    Ok(verdict.unwrap_or(AuthorityVerdict {
        violated: true,
        kind: AuthorityViolationKind::IgnoredFailureOrImpossibility,
    }))
}

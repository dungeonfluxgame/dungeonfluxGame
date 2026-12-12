//! Fail-closed deterministic Canon Gate and zero-leak Pass-2 NPC fallback.
//!
//! Runs in pure Rust (0 ms, no I/O, no model calls, no keyword matching on prose) on EVERY turn
//! attempt — including retries — to block dead-NPC resurrections, unauthorized status regressions,
//! illegal teleports, filled-clock stalls, and unresolved mechanical claims.

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use df_knowledge::memory::{
    Attitude, EmotionalTone, EntityCard, EntityId, EntityStatus, FactDelta, FactId, FactKind,
    FactVisibility, InMemoryFactGraph, contains_entity_id, normalize_entity_id,
};

use super::runtime::StoryRuntimeState;

/// Structured NPC beat intent emitted by Pass 1 so Pass 2 realizes dialogue without contradictions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcBeatIntent {
    pub speaker_id: EntityId,
    #[serde(default)]
    pub addressee_id: Option<EntityId>,
    pub communicative_goal: String,
    pub emotional_beat: String,
    #[serde(default)]
    pub granted_new_info: Vec<String>,
}

/// Candidate Pass-1 Director turn proposal evaluated by [`CanonGate::validate`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DirectorProposal {
    pub narration: String,
    pub scene_npc_ids: Vec<EntityId>,
    pub occupant_npc_ids: Vec<EntityId>,
    pub npc_beat_intent: Option<NpcBeatIntent>,
    pub target_place_id: Option<EntityId>,
    pub allowed_exit_ids: Vec<EntityId>,
    pub fact_deltas: Vec<FactDelta>,
    pub clock_deltas: Vec<(String, i8)>,
    pub transition_reasons: Vec<(String, String)>,
    pub failed_roll_occurred: bool,
    pub claimed_mechanical_outcomes: Vec<String>,
    pub resolved_mechanical_outcomes: Vec<String>,
}

/// Closed classification of deterministic canon violations caught by [`CanonGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateViolationKind {
    DeadNpcResurrection,
    ForbiddenStatusRegression,
    IllegalExit,
    FilledClockStall,
    UnresolvedMechanicalClaim,
    EmptyNarration,
}

impl GateViolationKind {
    pub const ALL: [Self; 6] = [
        Self::DeadNpcResurrection,
        Self::ForbiddenStatusRegression,
        Self::IllegalExit,
        Self::FilledClockStall,
        Self::UnresolvedMechanicalClaim,
        Self::EmptyNarration,
    ];

    /// Closed schema key matching the serde wire name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::DeadNpcResurrection => "dead_npc_resurrection",
            Self::ForbiddenStatusRegression => "forbidden_status_regression",
            Self::IllegalExit => "illegal_exit",
            Self::FilledClockStall => "filled_clock_stall",
            Self::UnresolvedMechanicalClaim => "unresolved_mechanical_claim",
            Self::EmptyNarration => "empty_narration",
        }
    }

    /// Parses a [`GateViolationKind`] from its closed schema key.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        let normalized = key.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|variant| variant.key() == normalized)
    }
}

/// One deterministic canon violation with optional offending entity id and diagnostic detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateViolation {
    pub kind: GateViolationKind,
    #[serde(default)]
    pub entity_id: Option<EntityId>,
    pub detail: String,
}

/// Complete verdict emitted by [`CanonGate::validate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateVerdict {
    pub passed: bool,
    pub violations: Vec<GateViolation>,
    pub needs_semantic_verifier: bool,
    pub touched_secret_ids: Vec<FactId>,
}

/// Pure, deterministic fail-closed canon invariant validator.
pub struct CanonGate;

impl CanonGate {
    /// Validates `proposal` against `graph` and `runtime` on every attempt (including retries).
    #[must_use]
    pub fn validate(
        graph: &InMemoryFactGraph,
        runtime: &StoryRuntimeState,
        proposal: &DirectorProposal,
    ) -> GateVerdict {
        let mut violations = Vec::new();

        if proposal.narration.trim().is_empty() {
            violations.push(GateViolation {
                kind: GateViolationKind::EmptyNarration,
                entity_id: None,
                detail: "proposal narration must not be empty".to_owned(),
            });
        }

        validate_npc_presence_and_status(graph, proposal, &mut violations);
        validate_exit(graph, runtime, proposal, &mut violations);
        validate_clocks(runtime, proposal, &mut violations);
        validate_mechanical_outcomes(proposal, &mut violations);

        let (touched_secret_ids, asserts_hidden_fact) = detect_touched_secrets(graph, proposal);
        let needs_semantic_verifier =
            proposal.failed_roll_occurred || !touched_secret_ids.is_empty() || asserts_hidden_fact;

        GateVerdict {
            passed: violations.is_empty(),
            violations,
            needs_semantic_verifier,
            touched_secret_ids,
        }
    }
}

fn validate_npc_presence_and_status(
    graph: &InMemoryFactGraph,
    proposal: &DirectorProposal,
    violations: &mut Vec<GateViolation>,
) {
    let mut surfaces: Vec<(&str, &str)> = Vec::new();
    for id in &proposal.scene_npc_ids {
        surfaces.push(("scene_npc_ids", id.as_str()));
    }
    for id in &proposal.occupant_npc_ids {
        surfaces.push(("occupant_npc_ids", id.as_str()));
    }
    if let Some(intent) = &proposal.npc_beat_intent {
        surfaces.push(("npc_beat_intent.speaker_id", intent.speaker_id.as_str()));
    }

    let mut seen_surface_errors: HashSet<(GateViolationKind, String, &str)> = HashSet::new();
    for (surface, raw_id) in surfaces {
        let Some(card) = graph.entity(raw_id) else {
            continue;
        };
        let norm_id = normalize_entity_id(&card.id);
        match card.status {
            EntityStatus::Dead => {
                if !has_causal_revival(graph, proposal, &norm_id)
                    && seen_surface_errors.insert((
                        GateViolationKind::DeadNpcResurrection,
                        norm_id,
                        surface,
                    ))
                {
                    violations.push(GateViolation {
                        kind: GateViolationKind::DeadNpcResurrection,
                        entity_id: Some(card.id.clone()),
                        detail: format!(
                            "dead entity '{}' appeared in {surface} without causal revival",
                            card.id
                        ),
                    });
                }
            }
            EntityStatus::Captured
            | EntityStatus::Missing
            | EntityStatus::Fled
            | EntityStatus::Destroyed => {
                if !has_transition_reason(graph, proposal, &norm_id)
                    && seen_surface_errors.insert((
                        GateViolationKind::ForbiddenStatusRegression,
                        norm_id,
                        surface,
                    ))
                {
                    violations.push(GateViolation {
                        kind: GateViolationKind::ForbiddenStatusRegression,
                        entity_id: Some(card.id.clone()),
                        detail: format!(
                            "entity '{}' with status '{}' appeared in {surface} without a \
                             transition reason",
                            card.id,
                            card.status.key()
                        ),
                    });
                }
            }
            EntityStatus::Alive
            | EntityStatus::Active
            | EntityStatus::Rescued
            | EntityStatus::Resolved => {}
        }
    }

    for delta in &proposal.fact_deltas {
        if let FactDelta::SetEntityStatus {
            entity_id,
            status,
            reason,
            ..
        } = delta
            && let Some(card) = graph.entity(entity_id)
        {
            let norm_id = normalize_entity_id(&card.id);
            let reason_present =
                !reason.trim().is_empty() || has_transition_reason(graph, proposal, &norm_id);
            if card.status == EntityStatus::Dead && *status != EntityStatus::Dead && !reason_present
            {
                violations.push(GateViolation {
                    kind: GateViolationKind::DeadNpcResurrection,
                    entity_id: Some(card.id.clone()),
                    detail: format!(
                        "attempted to change dead entity '{}' to '{}' without reason",
                        card.id,
                        status.key()
                    ),
                });
            } else if matches!(
                card.status,
                EntityStatus::Captured
                    | EntityStatus::Missing
                    | EntityStatus::Destroyed
                    | EntityStatus::Resolved
            ) && matches!(status, EntityStatus::Alive | EntityStatus::Active)
                && !reason_present
            {
                violations.push(GateViolation {
                    kind: GateViolationKind::ForbiddenStatusRegression,
                    entity_id: Some(card.id.clone()),
                    detail: format!(
                        "attempted to regress '{}' from '{}' to '{}' without reason",
                        card.id,
                        card.status.key(),
                        status.key()
                    ),
                });
            }
        }
    }
}

fn has_transition_reason(
    graph: &InMemoryFactGraph,
    proposal: &DirectorProposal,
    target_norm: &str,
) -> bool {
    proposal
        .transition_reasons
        .iter()
        .any(|(id, reason)| !reason.trim().is_empty() && resolve_norm(graph, id) == target_norm)
}

fn has_causal_revival(
    graph: &InMemoryFactGraph,
    proposal: &DirectorProposal,
    target_norm: &str,
) -> bool {
    if !has_transition_reason(graph, proposal, target_norm) {
        return false;
    }
    proposal.fact_deltas.iter().any(|delta| match delta {
        FactDelta::SetEntityStatus {
            entity_id,
            status,
            reason,
            ..
        } => {
            *status != EntityStatus::Dead
                && !reason.trim().is_empty()
                && resolve_norm(graph, entity_id) == target_norm
        }
        _ => false,
    })
}

fn validate_exit(
    graph: &InMemoryFactGraph,
    runtime: &StoryRuntimeState,
    proposal: &DirectorProposal,
    violations: &mut Vec<GateViolation>,
) {
    let Some(raw_target) = proposal.target_place_id.as_deref() else {
        return;
    };
    let trimmed = raw_target.trim();
    if trimmed.is_empty() {
        return;
    }
    let target_norm = resolve_norm(graph, trimmed);
    let current_norm = resolve_norm(graph, &runtime.current_place_id);
    if !current_norm.is_empty() && target_norm == current_norm {
        return;
    }
    let exit_allowed = proposal
        .allowed_exit_ids
        .iter()
        .any(|exit_id| resolve_norm(graph, exit_id) == target_norm);
    if !exit_allowed {
        violations.push(GateViolation {
            kind: GateViolationKind::IllegalExit,
            entity_id: Some(trimmed.to_owned()),
            detail: format!(
                "target place '{trimmed}' is not among allowed exits from '{}'",
                runtime.current_place_id
            ),
        });
    }
}

fn validate_clocks(
    runtime: &StoryRuntimeState,
    proposal: &DirectorProposal,
    violations: &mut Vec<GateViolation>,
) {
    for (clock_id, delta) in &proposal.clock_deltas {
        if *delta <= 0 {
            continue;
        }
        let target_norm = normalize_entity_id(clock_id);
        if let Some(clock) = runtime
            .clocks
            .iter()
            .find(|item| normalize_entity_id(&item.id) == target_norm)
            && clock.is_filled()
        {
            violations.push(GateViolation {
                kind: GateViolationKind::FilledClockStall,
                entity_id: Some(clock.id.clone()),
                detail: format!(
                    "clock '{}' is already filled ({}/{}) and must trigger its consequence",
                    clock.id, clock.filled, clock.segments
                ),
            });
        }
    }

    // Also block stalling when an active clock already reached its segment cap without resolution.
    for clock in &runtime.clocks {
        if !clock.completed && clock.segments > 0 && clock.filled >= clock.segments {
            let clock_norm = normalize_entity_id(&clock.id);
            let addressed_by_delta = proposal.fact_deltas.iter().any(|delta| match delta {
                FactDelta::AssertFact(new_fact) => {
                    normalize_entity_id(&new_fact.subject_id) == clock_norm
                        || new_fact
                            .related_ids
                            .iter()
                            .any(|rel| normalize_entity_id(rel) == clock_norm)
                }
                FactDelta::SetEntityStatus { entity_id, .. } => {
                    normalize_entity_id(entity_id) == clock_norm
                }
                _ => false,
            });
            let left_room = proposal.target_place_id.as_deref().is_some_and(|dest| {
                let norm = normalize_entity_id(dest);
                !norm.is_empty() && norm != normalize_entity_id(&runtime.current_place_id)
            });
            if !addressed_by_delta && !left_room {
                violations.push(GateViolation {
                    kind: GateViolationKind::FilledClockStall,
                    entity_id: Some(clock.id.clone()),
                    detail: format!(
                        "filled clock '{}' ({}/{}) has an unexecuted consequence: {}",
                        clock.id, clock.filled, clock.segments, clock.on_fill_consequence
                    ),
                });
            }
        }
    }
}

fn validate_mechanical_outcomes(proposal: &DirectorProposal, violations: &mut Vec<GateViolation>) {
    if proposal.claimed_mechanical_outcomes.is_empty() {
        return;
    }
    let resolved: HashSet<String> = proposal
        .resolved_mechanical_outcomes
        .iter()
        .map(|item| normalize_entity_id(item))
        .filter(|item| !item.is_empty())
        .collect();
    for claim in &proposal.claimed_mechanical_outcomes {
        let norm = normalize_entity_id(claim);
        if norm.is_empty() {
            continue;
        }
        if !resolved.contains(&norm) {
            violations.push(GateViolation {
                kind: GateViolationKind::UnresolvedMechanicalClaim,
                entity_id: None,
                detail: format!(
                    "claimed mechanical outcome '{}' has no matching resolved rule outcome",
                    claim.trim()
                ),
            });
        }
    }
}

fn detect_touched_secrets(
    graph: &InMemoryFactGraph,
    proposal: &DirectorProposal,
) -> (Vec<FactId>, bool) {
    let mut touched = BTreeSet::new();
    let mut asserts_hidden_fact = false;

    for delta in &proposal.fact_deltas {
        match delta {
            FactDelta::RevealSecret { fact_id, .. } => {
                touched.insert(fact_id.clone());
            }
            FactDelta::ResolveFact { fact_id, .. }
            | FactDelta::SupersedeFact {
                old_fact_id: fact_id,
                ..
            } => {
                if let Some(fact) = graph.fact(fact_id)
                    && is_hidden_or_secret(fact.kind, &fact.visibility)
                {
                    touched.insert(fact.id.clone());
                }
            }
            FactDelta::AssertFact(new_fact) => {
                if is_hidden_or_secret(new_fact.kind, &new_fact.visibility) {
                    asserts_hidden_fact = true;
                    if let Some(id) = &new_fact.id {
                        touched.insert(id.clone());
                    }
                }
                for rel in &new_fact.related_ids {
                    if let Some(fact) = graph.fact(rel)
                        && is_hidden_or_secret(fact.kind, &fact.visibility)
                    {
                        touched.insert(fact.id.clone());
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(intent) = &proposal.npc_beat_intent
        && !intent.granted_new_info.is_empty()
    {
        let speaker_norm = resolve_norm(graph, &intent.speaker_id);
        for fact in graph.facts() {
            if !fact.is_active() || fact.kind != FactKind::Secret {
                continue;
            }
            let speaker_holds_secret = contains_entity_id(&fact.witness_ids, &speaker_norm)
                || resolve_norm(graph, &fact.subject_id) == speaker_norm
                || matches!(
                    &fact.visibility,
                    FactVisibility::PrivateTo(holders)
                        if contains_entity_id(holders, &speaker_norm)
                );
            if speaker_holds_secret {
                touched.insert(fact.id.clone());
            }
        }
    }

    (touched.into_iter().collect(), asserts_hidden_fact)
}

fn is_hidden_or_secret(kind: FactKind, visibility: &FactVisibility) -> bool {
    kind == FactKind::Secret || matches!(visibility, FactVisibility::DmOnly)
}

fn resolve_norm(graph: &InMemoryFactGraph, raw: &str) -> String {
    graph
        .resolve_entity_id(raw)
        .map(normalize_entity_id)
        .unwrap_or_else(|| normalize_entity_id(raw))
}

/// Builds a guaranteed zero-leak in-character fallback line when Pass 2 fails or times out.
///
/// Never echoes raw `emotional_beat` text, backstory, motivations, or Pass-1 omniscient context;
/// selects strictly from closed attitude and [`EmotionalTone`] templates keyed by
/// `card.display_name`.
#[must_use]
pub fn build_safe_npc_fallback(card: &EntityCard, emotional_beat: &str) -> String {
    let trimmed_name = card.display_name.trim();
    let speaker = if trimmed_name.is_empty() {
        "They"
    } else {
        trimmed_name
    };

    let suffix = if let Some(tone) = EmotionalTone::from_key(emotional_beat) {
        closed_fallback_for_emotion(tone)
    } else {
        let mood_key = emotional_beat.trim().to_ascii_lowercase();
        match mood_key.as_str() {
            "friendly" | "relieved" | "grateful" => {
                closed_fallback_for_emotion(EmotionalTone::Warm)
            }
            "wary" | "suspicious" | "tense" | "cautious" => {
                closed_fallback_for_emotion(EmotionalTone::Guarded)
            }
            "hostile" => closed_fallback_for_emotion(EmotionalTone::Angry),
            "startled" | "fearful" | "alarmed" | "nervous" => {
                closed_fallback_for_emotion(EmotionalTone::Frightened)
            }
            "somber" | "sad" | "solemn" => closed_fallback_for_emotion(EmotionalTone::Grieving),
            "playful" | "dry" => closed_fallback_for_emotion(EmotionalTone::Amused),
            "curious" | "inquisitive" | "thoughtful" => {
                "tilts their head, studying the room. \"Tell me what you make of all this first.\""
            }
            _ if card.emotional_state.primary_emotion != EmotionalTone::Calm => {
                closed_fallback_for_emotion(card.emotional_state.primary_emotion)
            }
            _ => match card.attitude {
                Attitude::Friendly | Attitude::Warm => {
                    closed_fallback_for_emotion(EmotionalTone::Warm)
                }
                Attitude::Guarded => closed_fallback_for_emotion(EmotionalTone::Guarded),
                Attitude::Hostile => closed_fallback_for_emotion(EmotionalTone::Angry),
                Attitude::Neutral => closed_fallback_for_emotion(EmotionalTone::Calm),
            },
        }
    };
    format!("{speaker} {suffix}")
}

const fn closed_fallback_for_emotion(tone: EmotionalTone) -> &'static str {
    match tone {
        EmotionalTone::Calm => {
            "pauses, weighing the moment. \"Let us take this one step at a time.\""
        }
        EmotionalTone::Warm | EmotionalTone::Hopeful => {
            "offers a steady nod. \"Give me a breath to collect myself, then we can talk.\""
        }
        EmotionalTone::Amused => {
            "lets out a brief, dry chuckle. \"Let us wait and see how this plays out.\""
        }
        EmotionalTone::Guarded | EmotionalTone::Conflicted => {
            "keeps their expression measured. \"Not right now. Let us see what happens next.\""
        }
        EmotionalTone::Weary => {
            "exhales slowly and rubs a hand over their face. \"Give me a moment; it has been a long watch.\""
        }
        EmotionalTone::Anxious | EmotionalTone::Frightened => {
            "draws a sharp breath and glances around. \"Hold on. Keep your voice down.\""
        }
        EmotionalTone::Grieving | EmotionalTone::Remorseful => {
            "lowers their gaze for a beat. \"Give me a moment. That is not easy to speak of.\""
        }
        EmotionalTone::Bitter => {
            "gives a tight, humorless smirk. \"Spare me the pleasantries. Let us see what you actually want.\""
        }
        EmotionalTone::Angry | EmotionalTone::Defiant | EmotionalTone::Furious => {
            "folds their arms and glares. \"Save your breath. I have nothing more to say.\""
        }
        EmotionalTone::Awestruck => {
            "goes quiet, staring for a beat. \"Give me a second to take that in.\""
        }
    }
}

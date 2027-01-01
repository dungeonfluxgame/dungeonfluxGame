//! Epistemically isolated Pass-2 NPC dialogue schema, parsing, fact assembly, grounded asks,
//! clue reconciliation, and fail-closed fallback helpers.

use crate::narrative::engine_v2::{Pass2NpcContextInput, build_safe_fallback_for_npc};
use crate::narrative::story_spine::{
    MAXIMUM_NPC_MEMORY_ACTIONS, StorySpineState, select_npc_participated_actions,
};
use crate::seat::live_state::WitnessedBeat;
use crate::speech::{Speech, VoiceDelivery};
use crate::state::AppState;
use crate::text::{TEXT_DEADLINE, TextRuntime};
use crate::world::atlas::{PartyStaging, RoomBlueprint, RoomState};
use df_ai::text::{TextPurpose, TextRequest};
use df_knowledge::memory::FactKind;
use df_narrative::engine::NpcBeatIntent;
use df_playground::limits::MAXIMUM_SUGGESTED_CHOICES;
use df_playground::seat::wire::SuggestedLine;
use df_providers::{has_v3_audio_tags, strip_v3_audio_tags};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::card_history::attach_previous_suggested_labels;
use super::clues::{MAXIMUM_NPC_KNOWS, MAXIMUM_NPC_WITNESSED_BEATS};
use super::facts::PartyHeroSnapshot;
use super::inventory_spells::attach_timed_spell_facts;
use super::lua_policy::npc_dialogue_instructions_with_lua_policy;
use super::prompts::{DEFAULT_SPEAKER, NPC_DIALOGUE_OUTPUT_NAME, TURN_SCOPE};
use super::schema::{
    NpcEmotionShiftDraft, NpcSpeech, SceneNpc, SeatAskDraft, StoryLeadUpdate, StorytellerTurn,
    TurnParseError, emotion_shift_schema, suggested_actions_schema,
};
use super::v2_bridge::enrich_pass2_facts_from_v2;
use super::{DmLoopState, NEXT_TURN_OPERATION};

/// Closed-schema classification emitted by Pass 2 indicating whether `current_action` requires
/// authoritative Storyteller (Pass 1) adjudication rather than a pure NPC fast-path reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum GmAdjudicationNeeded {
    #[default]
    None,
    PhysicalAttackOrViolence,
    UnverifiedItemOrWorldClaim,
    ContestedCheckOrSpell,
    MovementOrSceneChange,
}

impl GmAdjudicationNeeded {
    pub(in crate::narrative) const fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PhysicalAttackOrViolence => "physical_attack_or_violence",
            Self::UnverifiedItemOrWorldClaim => "unverified_item_or_world_claim",
            Self::ContestedCheckOrSpell => "contested_check_or_spell",
            Self::MovementOrSceneChange => "movement_or_scene_change",
        }
    }
}

/// Structured Pass-2 epistemic NPC dialogue reply (`ALPHA-069`, `ALPHA-114`, `ALPHA-139`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct NpcDialogueReply {
    pub(in crate::narrative) line: String,
    #[serde(default)]
    pub(in crate::narrative) delivery: VoiceDelivery,
    #[serde(default)]
    pub(in crate::narrative) spoken_performance: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) emotion_shift: Option<NpcEmotionShiftDraft>,
    #[serde(default)]
    pub(in crate::narrative) addressed_npc: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) follow_up_prompt: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) suggested_replies: Vec<SuggestedLine>,
    #[serde(default)]
    pub(in crate::narrative) private_to_acting_hero: bool,
    #[serde(default)]
    pub(in crate::narrative) gm_adjudication_needed: GmAdjudicationNeeded,
    #[serde(default)]
    pub(in crate::narrative) clue_actually_disclosed: bool,
    #[serde(default)]
    pub(in crate::narrative) disclosed_clue_detail: Option<String>,
}

static NPC_DIALOGUE_SCHEMA: LazyLock<Value> = LazyLock::new(build_npc_dialogue_schema);

/// Strict closed JSON schema for the dedicated epistemic NPC dialogue pass (`ALPHA-069`,
/// `ALPHA-114`, `ALPHA-139`).
pub(in crate::narrative) fn npc_dialogue_schema() -> Value {
    NPC_DIALOGUE_SCHEMA.clone()
}

fn build_npc_dialogue_schema() -> Value {
    let deliveries: Vec<&str> = VoiceDelivery::ALL.iter().map(|d| d.as_str()).collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "line",
            "delivery",
            "spoken_performance",
            "emotion_shift",
            "addressed_npc",
            "follow_up_prompt",
            "suggested_replies",
            "private_to_acting_hero",
            "gm_adjudication_needed",
            "clue_actually_disclosed",
            "disclosed_clue_detail"
        ],
        "properties": {
            "line": { "type": "string" },
            "delivery": { "type": "string", "enum": deliveries },
            "spoken_performance": {
                "anyOf": [{ "type": "null" }, { "type": "string" }]
            },
            "emotion_shift": emotion_shift_schema(),
            "addressed_npc": {
                "anyOf": [{ "type": "null" }, { "type": "string" }]
            },
            "follow_up_prompt": {
                "anyOf": [{ "type": "null" }, { "type": "string" }]
            },
            "suggested_replies": suggested_actions_schema(),
            "private_to_acting_hero": { "type": "boolean" },
            "gm_adjudication_needed": {
                "type": "string",
                "enum": [
                    "none",
                    "physical_attack_or_violence",
                    "unverified_item_or_world_claim",
                    "contested_check_or_spell",
                    "movement_or_scene_change"
                ]
            },
            "clue_actually_disclosed": { "type": "boolean" },
            "disclosed_clue_detail": {
                "anyOf": [{ "type": "null" }, { "type": "string" }]
            }
        }
    })
}

pub(in crate::narrative) fn parse_npc_dialogue_reply(
    value: &Value,
) -> Result<NpcDialogueReply, TurnParseError> {
    let mut parsed: NpcDialogueReply = serde_json::from_value(value.clone())
        .map_err(|error| TurnParseError::MalformedJson(error.to_string()))?;
    parsed.spoken_performance = parsed
        .spoken_performance
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let raw_line = parsed.line.trim();
    if parsed.spoken_performance.is_none() && has_v3_audio_tags(raw_line) {
        parsed.spoken_performance = Some(raw_line.to_owned());
    }
    let clean_line = strip_v3_audio_tags(raw_line);
    parsed.line = if clean_line.is_empty() {
        parsed
            .spoken_performance
            .as_deref()
            .map(strip_v3_audio_tags)
            .unwrap_or_default()
    } else {
        clean_line
    };
    if parsed.line.is_empty() {
        return Err(TurnParseError::EmptyField("line"));
    }
    parsed.addressed_npc = parsed
        .addressed_npc
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    parsed.follow_up_prompt = parsed
        .follow_up_prompt
        .as_deref()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .map(str::to_owned);
    parsed.disclosed_clue_detail = parsed
        .disclosed_clue_detail
        .as_deref()
        .map(str::trim)
        .filter(|detail| !detail.is_empty())
        .map(str::to_owned);
    parsed.suggested_replies = parsed
        .suggested_replies
        .into_iter()
        .filter_map(|mut card| {
            card.label = card.label.trim().to_owned();
            card.line = card.line.trim().to_owned();
            card.thing = None;
            (!card.label.is_empty() && !card.line.is_empty()).then_some(card)
        })
        .take(MAXIMUM_SUGGESTED_CHOICES)
        .collect();
    Ok(parsed)
}

/// Forwards Pass 1's proposed `lead_update` (or legacy `story_lead_update`) into Pass 2's facts
/// as `proposed_clue_from_pass1` so Pass 2 can verify via closed schema whether the NPC actually
/// disclosed it aloud (`V-DM03`, `V-DM05`, `H02`).
fn attach_proposed_clue_from_pass1(
    npc_facts: &mut Value,
    lead_update: Option<&StoryLeadUpdate>,
    legacy_lead: Option<&str>,
) {
    let Some(obj) = npc_facts.as_object_mut() else {
        return;
    };
    if let Some(update) = lead_update {
        obj.insert(
            "proposed_clue_from_pass1".to_owned(),
            json!({
                "lead_key": update.lead_key,
                "title": update.title,
                "summary": update.summary,
            }),
        );
    } else if let Some(text) = legacy_lead.map(str::trim).filter(|t| !t.is_empty()) {
        obj.insert(
            "proposed_clue_from_pass1".to_owned(),
            json!({
                "summary": text,
            }),
        );
    }
}

/// Validates Pass 1's proposed clue against Pass 2's closed-schema disclosure flag (`V-DM03`,
/// `V-DM05`, `H02`): suppresses unspoken clues (and omniscient non-room `fact_deltas` when Pass 1
/// stayed silent) or tightens `lead_update.summary` to the actually-disclosed detail.
fn reconcile_pass1_clue_with_pass2_reply(
    app: &AppState,
    turn: &mut StorytellerTurn,
    speaker: &str,
    reply: &NpcDialogueReply,
) {
    let has_proposed_clue = turn.lead_update.is_some()
        || turn
            .story_lead_update
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
    if !has_proposed_clue {
        return;
    }
    let lead_key = turn
        .lead_update
        .as_ref()
        .map(|u| u.lead_key.as_str())
        .unwrap_or("legacy")
        .to_owned();
    if !reply.clue_actually_disclosed {
        turn.lead_update = None;
        turn.story_lead_update = None;
        if turn.narration.trim().is_empty() {
            turn.fact_deltas
                .retain(|delta| delta.kind == Some(FactKind::RoomFeature));
        }
        app.record_line_and_echo(format!(
            "NARRATIVE clue_suppressed_not_disclosed_by_npc speaker={speaker:?} lead_key={lead_key:?}"
        ));
        return;
    }
    if let Some(detail) = reply
        .disclosed_clue_detail
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        if let Some(update) = turn.lead_update.as_mut() {
            update.summary = detail.to_owned();
        } else if turn.story_lead_update.is_some() {
            turn.story_lead_update = Some(detail.to_owned());
        }
        app.record_line(format!(
            "NARRATIVE clue_grounded_in_npc_speech speaker={speaker:?} lead_key={lead_key:?}"
        ));
    }
}

/// Fail-closed suppression when Pass 2 falls back to a generic safe line: never commit Pass 1's
/// proposed clue as if the NPC spoke it (`V-DM03`).
fn suppress_pass1_clue_on_pass2_fallback(
    app: &AppState,
    turn: &mut StorytellerTurn,
    speaker: &str,
) {
    let has_proposed_clue = turn.lead_update.is_some()
        || turn
            .story_lead_update
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
    if !has_proposed_clue {
        return;
    }
    let lead_key = turn
        .lead_update
        .as_ref()
        .map(|u| u.lead_key.as_str())
        .unwrap_or("legacy")
        .to_owned();
    turn.lead_update = None;
    turn.story_lead_update = None;
    if turn.narration.trim().is_empty() {
        turn.fact_deltas
            .retain(|delta| delta.kind == Some(FactKind::RoomFeature));
    }
    app.record_line_and_echo(format!(
        "NARRATIVE clue_suppressed_not_disclosed_by_npc speaker={speaker:?} lead_key={lead_key:?} reason=pass2_fallback"
    ));
}

/// Replaces Pass 1's speculative prompt and suggested choices with Pass 2's epistemically grounded
/// `follow_up_prompt` and `suggested_replies` whenever Pass 2 supplied them (`DM-01`, `V-SCRIPT01`,
/// `V-DM02`), preventing premature leaks of clues/names the NPC actually withheld in `line`.
///
/// In multiplayer (`party.len() > 1`), Pass 2's first-person replies are scoped STRICTLY to
/// `acting_seat`; other seated heroes retain their tailored Pass-1 `seat_asks` or receive a clean
/// third-person witness prompt so a teammate never receives first-person choices claiming they
/// said what another player said.
pub(in crate::narrative) fn apply_pass2_grounded_asks(
    turn: &mut StorytellerTurn,
    reply: &NpcDialogueReply,
    party: &[PartyHeroSnapshot],
    acting_seat: u64,
    acting_hero_name: &str,
    npc_name: &str,
) {
    let grounded_prompt = reply
        .follow_up_prompt
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let has_grounded_replies = !reply.suggested_replies.is_empty();

    if party.len() <= 1 {
        if let Some(prompt) = grounded_prompt {
            turn.prompt_for_party = prompt.to_owned();
            for draft in &mut turn.seat_asks {
                draft.prompt.clear();
            }
        }
        if has_grounded_replies {
            turn.suggested_actions = reply.suggested_replies.clone();
            for draft in &mut turn.seat_asks {
                draft.suggested_actions.clear();
            }
        }
        turn.seat_asks
            .retain(|draft| !draft.prompt.is_empty() || !draft.suggested_actions.is_empty());
        return;
    }

    if grounded_prompt.is_none() && !has_grounded_replies && !turn.seat_asks.is_empty() {
        return;
    }

    let acting_label = {
        let trimmed = acting_hero_name.trim();
        if trimmed.is_empty() {
            "your companion"
        } else {
            trimmed
        }
    };
    let npc_label = {
        let trimmed = npc_name.trim();
        if trimmed.is_empty() { "them" } else { trimmed }
    };

    if grounded_prompt.is_some() || has_grounded_replies {
        if let Some(draft) = turn
            .seat_asks
            .iter_mut()
            .find(|entry| entry.seat == acting_seat)
        {
            if let Some(prompt) = grounded_prompt {
                draft.prompt = prompt.to_owned();
            }
            if has_grounded_replies {
                draft.suggested_actions = reply.suggested_replies.clone();
            }
        } else {
            turn.seat_asks.push(SeatAskDraft {
                seat: acting_seat,
                prompt: grounded_prompt
                    .map(str::to_owned)
                    .unwrap_or_else(|| turn.prompt_for_party.clone()),
                suggested_actions: if has_grounded_replies {
                    reply.suggested_replies.clone()
                } else {
                    turn.suggested_actions.clone()
                },
            });
        }
    }

    let witness_prompt = format!("How do you play off {acting_label}'s move?");
    let acting_first = acting_label
        .split_whitespace()
        .next()
        .unwrap_or("your ally");
    let npc_first = npc_label.split_whitespace().next().unwrap_or("them");
    let witness_cards = vec![
        SuggestedLine {
            label: format!("Back {acting_first}'s play"),
            line: format!(
                "I step up beside {acting_label}, backing their play and daring {npc_label} to push back."
            ),
            thing: None,
        },
        SuggestedLine {
            label: format!("Corner {npc_first} now"),
            line: format!(
                "I cut in before {npc_label} can recover and press the weakest part of their story."
            ),
            thing: None,
        },
        SuggestedLine {
            label: "Flank for leverage".to_owned(),
            line: format!(
                "While {npc_label} focuses on {acting_label}, I shift to a sharper angle to watch their hands, hidden tells, and the nearest exit."
            ),
            thing: None,
        },
    ];

    for hero in party {
        if hero.seat == acting_seat {
            continue;
        }
        if let Some(draft) = turn
            .seat_asks
            .iter_mut()
            .find(|entry| entry.seat == hero.seat)
        {
            if draft.prompt.trim().is_empty() {
                draft.prompt = witness_prompt.clone();
            }
            if draft.suggested_actions.is_empty() {
                draft.suggested_actions = witness_cards.clone();
            }
        } else {
            turn.seat_asks.push(SeatAskDraft {
                seat: hero.seat,
                prompt: witness_prompt.clone(),
                suggested_actions: witness_cards.clone(),
            });
        }
    }
}

/// Validates an NPC-to-NPC exchange target against the currently present `scene_npcs`
/// (`ALPHA-114`). Rejects empty names, beat-cap exhaustion, self-addressing, player heroes, and
/// absent/unknown names; matches present NPCs case-insensitively by exact name.
pub(in crate::narrative) fn resolve_exchange_target<'a>(
    candidate: Option<&str>,
    current_speaker: &str,
    scene_npcs: &'a [SceneNpc],
    party: &[PartyHeroSnapshot],
    beats_remaining: usize,
) -> Option<&'a SceneNpc> {
    if beats_remaining == 0 {
        return None;
    }
    let target = candidate.map(str::trim).filter(|name| !name.is_empty())?;
    let speaker = current_speaker.trim();
    let speaker_slug = Speech::npc_voice_slug(speaker);
    let target_slug = Speech::npc_voice_slug(target);
    if target.eq_ignore_ascii_case(speaker)
        || speaker_slug
            .as_deref()
            .zip(target_slug.as_deref())
            .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right))
    {
        return None;
    }
    if party.iter().any(|hero| {
        hero.name.eq_ignore_ascii_case(target)
            || target_slug.as_deref().is_some_and(|slug| {
                Speech::npc_voice_slug(&hero.name)
                    .as_deref()
                    .is_some_and(|hero_slug| hero_slug.eq_ignore_ascii_case(slug))
            })
    }) {
        return None;
    }
    scene_npcs.iter().find(|npc| {
        npc.name.eq_ignore_ascii_case(target) && !npc.name.eq_ignore_ascii_case(speaker)
    })
}

/// Formats the system-injected action context passed to the automatic post-roll resolution pass
/// (`ALPHA-115`).
#[cfg(test)]
pub(in crate::narrative) fn build_post_roll_action_text(roll_summary: &str) -> String {
    build_post_roll_action_text_with_breakthrough(roll_summary, false)
}

/// Formats the post-roll resolution action context, injecting an explicit Decisive Breakthrough
/// directive on a Natural 20 or beating DC by 5+ (`ALPHA-156`) so obstacles resolve in 1 check
/// with full payoff and zero nested sub-obstacles.
pub(in crate::narrative) fn build_post_roll_action_text_with_breakthrough(
    roll_summary: &str,
    decisive_breakthrough: bool,
) -> String {
    if decisive_breakthrough {
        format!(
            "[Resolved mechanical roll outcome (DECISIVE BREAKTHROUGH — Nat 20 or beat DC by 5+): \
             {roll_summary}. Resolve the entire obstacle cleanly in this single beat with full \
             payoff, set active_obstacle_key to null, and NEVER spawn a nested sub-obstacle on \
             the same lock, latch, or step. Keep narration brief or empty if an NPC reacts \
             directly, have any affected NPC respond immediately in 1st-person npc_speech, set \
             roll_request to null, and set render_scene_plate to false unless the scene \
             physically transforms.]"
        )
    } else {
        format!(
            "[Resolved mechanical roll outcome: {roll_summary}. Narrate ONLY the immediate \
             consequence of this outcome — keep narration brief or empty if an NPC reacts \
             directly — and have any affected NPC respond immediately in 1st-person npc_speech. \
             Set roll_request to null and render_scene_plate to false unless the scene physically \
             transforms.]"
        )
    }
}

/// Hard-guards a post-roll reaction turn so it can NEVER trigger a recursive chain of rolls
/// (`ALPHA-115`).
pub(in crate::narrative) fn sanitize_post_roll_turn(mut turn: StorytellerTurn) -> StorytellerTurn {
    turn.roll_request = None;
    turn
}

/// Pure inputs to [`build_npc_epistemic_facts`] guaranteeing an NPC only ever sees current-room
/// state, visible party appearances, and beats witnessed in `current_place_id` (`ALPHA-069`).
pub(in crate::narrative) struct NpcEpistemicContext<'a> {
    pub(in crate::narrative) npc: &'a NpcSpeech,
    pub(in crate::narrative) current_place_id: &'a str,
    pub(in crate::narrative) place_name: &'a str,
    pub(in crate::narrative) room_blueprint: Option<&'a RoomBlueprint>,
    pub(in crate::narrative) room_state: Option<&'a RoomState>,
    pub(in crate::narrative) scene_npcs: &'a [SceneNpc],
    pub(in crate::narrative) party: &'a [PartyHeroSnapshot],
    pub(in crate::narrative) witnessed_beats: &'a [WitnessedBeat],
    pub(in crate::narrative) current_action_actor: &'a str,
    pub(in crate::narrative) current_action_kind: &'a str,
    pub(in crate::narrative) current_action_text: &'a str,
    pub(in crate::narrative) current_action_target: Option<&'a str>,
}

fn format_visible_staging(
    room_state: Option<&RoomState>,
    blueprint: Option<&RoomBlueprint>,
) -> String {
    let Some(state) = room_state else {
        return "in the room".to_owned();
    };
    match &state.party_staging {
        PartyStaging::Threshold { entrance } => format!("at the entrance ({})", entrance.trim()),
        PartyStaging::InZone { zone_id, posture } => {
            let zone_name = blueprint
                .and_then(|bp| bp.zones.iter().find(|zone| zone.id == *zone_id))
                .map_or(zone_id.as_str(), |zone| zone.name.as_str());
            if posture.trim().is_empty() {
                format!("at {zone_name}")
            } else {
                format!("at {zone_name} ({})", posture.trim())
            }
        }
        PartyStaging::ForcedEvent { description } => description.trim().to_owned(),
    }
}

/// Builds the epistemically isolated `facts` JSON for one speaking NPC (`ALPHA-069`).
///
/// Structurally excludes global transcripts, beats from any other `place_id`, hero backstories,
/// private inventory/pocketed items, and hidden Campaign Spine secrets. Returns
/// `(facts_json, witnessed_beat_count)`.
#[cfg(test)]
pub(in crate::narrative) fn build_npc_epistemic_facts(
    context: &NpcEpistemicContext<'_>,
) -> (Value, usize) {
    build_npc_epistemic_facts_with_spine(context, None)
}

/// Variant of [`build_npc_epistemic_facts`] that attaches ONLY public `world_time` and up to
/// [`MAXIMUM_NPC_MEMORY_ACTIONS`] past `ActionRecord`s where this speaking NPC explicitly
/// participated (`ALPHA-069`, `ALPHA-156`). NEVER exposes hidden Campaign Spine DM secrets.
pub(in crate::narrative) fn build_npc_epistemic_facts_with_spine(
    context: &NpcEpistemicContext<'_>,
    spine: Option<&StorySpineState>,
) -> (Value, usize) {
    let npc_slug = Speech::npc_voice_slug(&context.npc.speaker);
    let occupant = context.room_state.and_then(|rs| {
        rs.occupants.iter().find(|occ| {
            occ.name.eq_ignore_ascii_case(&context.npc.speaker)
                || npc_slug.as_deref().is_some_and(|slug| {
                    Speech::npc_voice_slug(&occ.name)
                        .as_deref()
                        .is_some_and(|occ_slug| occ_slug.eq_ignore_ascii_case(slug))
                })
        })
    });
    let fallback_look = context
        .scene_npcs
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(&context.npc.speaker))
        .map(|entry| entry.look.as_str())
        .unwrap_or("");
    let npc_look = occupant
        .map(|occ| occ.look.as_str())
        .filter(|look| !look.trim().is_empty())
        .unwrap_or(fallback_look);
    let npc_zone = occupant.map(|occ| {
        context
            .room_blueprint
            .and_then(|bp| bp.zones.iter().find(|zone| zone.id == occ.zone_id))
            .map_or_else(|| occ.zone_id.clone(), |zone| zone.name.clone())
    });
    let npc_activity = occupant.map(|occ| occ.activity.as_str()).unwrap_or("");

    let zones_json: Vec<Value> = context
        .room_blueprint
        .map(|bp| {
            bp.zones
                .iter()
                .map(|zone| {
                    json!({
                        "id": zone.id,
                        "name": zone.name,
                        "screen_position": zone.screen_position.key(),
                        "description": zone.description,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let staging = format_visible_staging(context.room_state, context.room_blueprint);
    let visible_party: Vec<Value> = context
        .party
        .iter()
        .map(|hero| {
            json!({
                "name": hero.name,
                "species": hero.species,
                "class": hero.class,
                "presentation": hero.presentation,
                "pronouns": hero.effective_pronouns(),
                "staging": staging,
            })
        })
        .collect();
    let present_heroes: Vec<Value> = context
        .party
        .iter()
        .map(|hero| {
            json!({
                "name": hero.name,
                "presentation": hero.presentation,
                "pronouns": hero.effective_pronouns(),
            })
        })
        .collect();

    let matching_beats: Vec<&WitnessedBeat> = context
        .witnessed_beats
        .iter()
        .filter(|beat| {
            beat.place_id == context.current_place_id
                && (beat.present_npcs.is_empty()
                    || beat.present_npcs.iter().any(|present| {
                        present.eq_ignore_ascii_case(&context.npc.speaker)
                            || npc_slug.as_deref().is_some_and(|slug| {
                                Speech::npc_voice_slug(present)
                                    .as_deref()
                                    .is_some_and(|p_slug| p_slug.eq_ignore_ascii_case(slug))
                            })
                    }))
        })
        .collect();
    let start = matching_beats
        .len()
        .saturating_sub(MAXIMUM_NPC_WITNESSED_BEATS);
    let room_beats = &matching_beats[start..];
    let witnessed_json: Vec<Value> = room_beats
        .iter()
        .map(|beat| {
            json!({
                "turn": beat.turn,
                "speaker": beat.speaker.as_deref().unwrap_or(DEFAULT_SPEAKER),
                "text": beat.text,
            })
        })
        .collect();
    let witnessed_count = witnessed_json.len();

    let npc_legitimate_knowledge: Vec<&str> = context
        .npc
        .npc_knows
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|fact| !fact.is_empty())
        .take(MAXIMUM_NPC_KNOWS)
        .collect();

    let is_self_npc = |candidate: &str| {
        candidate.eq_ignore_ascii_case(&context.npc.speaker)
            || npc_slug.as_deref().is_some_and(|slug| {
                Speech::npc_voice_slug(candidate)
                    .as_deref()
                    .is_some_and(|cand_slug| cand_slug.eq_ignore_ascii_case(slug))
            })
    };
    let mut other_present_npcs: Vec<Value> = Vec::new();
    let mut seen_other_names: Vec<String> = Vec::new();
    if let Some(rs) = context.room_state {
        for occ in &rs.occupants {
            if is_self_npc(&occ.name)
                || seen_other_names
                    .iter()
                    .any(|seen| seen.eq_ignore_ascii_case(&occ.name))
            {
                continue;
            }
            seen_other_names.push(occ.name.clone());
            other_present_npcs.push(json!({
                "name": occ.name,
                "look": occ.look,
                "activity": occ.activity,
            }));
        }
    }
    for entry in context.scene_npcs {
        if is_self_npc(&entry.name)
            || seen_other_names
                .iter()
                .any(|seen| seen.eq_ignore_ascii_case(&entry.name))
        {
            continue;
        }
        seen_other_names.push(entry.name.clone());
        other_present_npcs.push(json!({
            "name": entry.name,
            "look": entry.look,
            "activity": "",
        }));
    }

    let recent_lines_by_this_npc: Vec<&str> = context
        .witnessed_beats
        .iter()
        .filter(|beat| beat.speaker.as_deref().is_some_and(&is_self_npc))
        .rev()
        .take(3)
        .map(|beat| beat.text.as_str())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let recent_opening_phrases: Vec<String> = context
        .witnessed_beats
        .iter()
        .filter(|beat| beat.speaker.as_deref().is_some_and(&is_self_npc))
        .rev()
        .take(5)
        .filter_map(|beat| {
            let prefix: Vec<&str> = beat.text.split_whitespace().take(4).collect();
            if prefix.is_empty() {
                None
            } else {
                Some(prefix.join(" "))
            }
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    let mut facts = json!({
        "npc": {
            "name": context.npc.speaker,
            "look": npc_look,
            "voice_gender": context.npc.voice_gender.key(),
            "voice_age": context.npc.voice_age.key(),
            "zone": npc_zone,
            "activity": npc_activity,
        },
        "npc_legitimate_knowledge": npc_legitimate_knowledge,
        "recent_lines_by_this_npc": recent_lines_by_this_npc,
        "recent_opening_phrases": recent_opening_phrases,
        "other_present_npcs": other_present_npcs,
        "room": {
            "place_name": context.place_name,
            "architecture": context
                .room_blueprint
                .map(|bp| bp.architecture.as_str())
                .unwrap_or(""),
            "zones": zones_json,
            "state_changes": context
                .room_state
                .map(|rs| rs.state_changes.as_slice())
                .unwrap_or(&[]),
        },
        "visible_party": visible_party,
        "present_heroes": present_heroes,
        "witnessed_beats": witnessed_json,
        "current_action": {
            "actor": context.current_action_actor,
            "kind": context.current_action_kind,
            "text": context.current_action_text,
            "target": context.current_action_target,
        }
    });
    if let Some(spine_state) = spine
        && let Some(obj) = facts.as_object_mut()
    {
        // Epistemic firewall: ONLY public WorldClock and actions this exact NPC participated in.
        obj.insert(
            "world_time".to_owned(),
            spine_state.world_clock.to_public_json(),
        );
        let participated: Vec<String> = select_npc_participated_actions(
            &spine_state.action_chronicle,
            &context.npc.speaker,
            MAXIMUM_NPC_MEMORY_ACTIONS,
        )
        .into_iter()
        .map(crate::narrative::story_spine::ActionRecord::format_prompt_line)
        .collect();
        if !participated.is_empty() {
            obj.insert("npc_remembered_history".to_owned(), json!(participated));
        }
    }
    (facts, witnessed_count)
}

/// Inputs for [`build_enriched_pass2_npc_facts`], unifying Pass-2 epistemic fact construction,
/// prior card history, active timed spells, Narrative Engine v2 context enrichment, and optional
/// Pass-1 clue forwarding across fast-path, normal turns, post-roll beats, and NPC exchanges.
pub(super) struct EnrichedPass2FactsInput<'a> {
    pub(super) state: &'a DmLoopState,
    pub(super) npc: &'a NpcSpeech,
    pub(super) place_id: &'a str,
    pub(super) room_blueprint: Option<&'a RoomBlueprint>,
    pub(super) room_state: Option<&'a RoomState>,
    pub(super) party: &'a [PartyHeroSnapshot],
    pub(super) spine: Option<&'a StorySpineState>,
    pub(super) action_actor: &'a str,
    pub(super) action_kind: &'a str,
    pub(super) action_text: &'a str,
    pub(super) action_target: Option<&'a str>,
    pub(super) pass1_narration: &'a str,
    pub(super) beat_intent: Option<&'a NpcBeatIntent>,
    pub(super) lead_update: Option<&'a StoryLeadUpdate>,
    pub(super) story_lead_update: Option<&'a str>,
}

/// Builds the full epistemically isolated Pass-2 NPC `facts` payload (base room/witnessed facts,
/// recent suggested card labels, active timed spells, v2 `EntityCard`/beliefs/dossiers, and
/// optional Pass-1 proposed clue). Returns `(npc_facts, witnessed_count)`.
pub(super) fn build_enriched_pass2_npc_facts(
    app: &AppState,
    input: &EnrichedPass2FactsInput<'_>,
) -> (Value, usize) {
    let (mut npc_facts, witnessed_count) = build_npc_epistemic_facts_with_spine(
        &NpcEpistemicContext {
            npc: input.npc,
            current_place_id: input.place_id,
            place_name: &input.state.current_location,
            room_blueprint: input.room_blueprint,
            room_state: input.room_state,
            scene_npcs: &input.state.scene_npcs,
            party: input.party,
            witnessed_beats: &input.state.witnessed_beats,
            current_action_actor: input.action_actor,
            current_action_kind: input.action_kind,
            current_action_text: input.action_text,
            current_action_target: input.action_target,
        },
        input.spine,
    );
    attach_previous_suggested_labels(&mut npc_facts, &input.state.adventure_title, input.place_id);
    attach_timed_spell_facts(
        &mut npc_facts,
        &input.state.active_timed_spells,
        input.spine.map(|s| s.world_clock.total_minutes()),
    );
    enrich_pass2_facts_from_v2(
        app,
        &mut npc_facts,
        &Pass2NpcContextInput {
            speaker_id_or_name: &input.npc.speaker,
            place_id: input.place_id,
            place_name: &input.state.current_location,
            pass1_narration: input.pass1_narration,
            beat_intent: input.beat_intent,
            room_blueprint: input.room_blueprint,
            room_state: input.room_state,
            current_action_actor: input.action_actor,
            current_action_kind: input.action_kind,
            current_action_text: input.action_text,
            extra_legitimate_knowledge: &input.npc.npc_knows,
        },
    );
    attach_proposed_clue_from_pass1(&mut npc_facts, input.lead_update, input.story_lead_update);
    (npc_facts, witnessed_count)
}

/// Runs a bounded, epistemically isolated NPC-only dialogue request through `TextRuntime::ask`
/// (`ALPHA-069`, `ALPHA-114`), honoring `NarrativeEngineConfig::pass2_timeout_ms`.
pub(super) async fn generate_npc_dialogue_bounded(
    app: &AppState,
    facts: Value,
) -> Option<NpcDialogueReply> {
    let text = app.text()?;
    let route = text.persona_route(None).ok()?;
    let ordinal = NEXT_TURN_OPERATION.fetch_add(1, Ordering::Relaxed);
    let key = TextRuntime::key(TURN_SCOPE, &format!("npc:{ordinal}"))?;
    let configured_ms = app.narrative().v2_config().pass2_timeout_ms;
    let timeout = Duration::from_millis(configured_ms.max(20_000)).min(TEXT_DEADLINE);
    let instructions = npc_dialogue_instructions_with_lua_policy(app, &facts);
    let request = TextRequest {
        purpose: TextPurpose::Storyteller,
        profile: route.profile().clone(),
        instructions,
        facts,
        output_name: NPC_DIALOGUE_OUTPUT_NAME.to_owned(),
        output_schema: npc_dialogue_schema(),
        deadline: timeout,
        images: Vec::new(),
    };
    tokio::time::timeout(timeout, route.ask(&key, &request, parse_npc_dialogue_reply))
        .await
        .ok()
        .and_then(Result::ok)
        .map(|asked| asked.value)
}
/// Telemetry metrics returned after applying a Pass-2 [`NpcDialogueReply`] to [`NpcSpeech`].
pub(super) struct NpcReplyMetrics {
    pub(super) chars: usize,
    pub(super) has_v3_tags: bool,
    pub(super) perf_chars: usize,
}

/// Copies the spoken line, optional v3 performance, emotion shift, expressive delivery,
/// addressed NPC, and privacy flag from a Pass-2 reply onto the speaking [`NpcSpeech`].
pub(super) fn apply_npc_dialogue_reply_fields(
    npc: &mut NpcSpeech,
    reply: NpcDialogueReply,
) -> NpcReplyMetrics {
    let chars = reply.line.chars().count();
    npc.line = reply.line;
    if reply.spoken_performance.is_some() {
        npc.spoken_performance = reply.spoken_performance;
    }
    if reply.emotion_shift.is_some() {
        npc.emotion_shift = reply.emotion_shift;
    }
    if reply.delivery.is_expressive() || !npc.delivery.is_expressive() {
        npc.delivery = reply.delivery;
    }
    npc.addressed_npc = reply.addressed_npc;
    npc.private_to_acting_hero |= reply.private_to_acting_hero;
    let perf_text = npc.spoken_performance.as_deref().unwrap_or("");
    let has_v3_tags = has_v3_audio_tags(perf_text);
    let perf_chars = perf_text.chars().count();
    NpcReplyMetrics {
        chars,
        has_v3_tags,
        perf_chars,
    }
}

/// Canonical Pass-2 reply application shared by Pass-1 turns and post-roll resolution beats:
/// reconciles Pass-1 clues, grounds phone asks in the NPC's actual line, updates [`NpcSpeech`],
/// and records the structured `NARRATIVE npc_epistemic_reply` telemetry line.
#[allow(
    clippy::too_many_arguments,
    reason = "shared Pass-2 reply commit boundary for Pass-1 and post-roll turns"
)]
pub(super) fn apply_pass2_reply_to_turn(
    app: &AppState,
    turn: &mut StorytellerTurn,
    npc: &mut NpcSpeech,
    reply: NpcDialogueReply,
    party: &[PartyHeroSnapshot],
    action_seat: u64,
    actor_name: &str,
    place_id: &str,
    witnessed_count: usize,
) {
    reconcile_pass1_clue_with_pass2_reply(app, turn, &npc.speaker, &reply);
    apply_pass2_grounded_asks(turn, &reply, party, action_seat, actor_name, &npc.speaker);
    let metrics = apply_npc_dialogue_reply_fields(npc, reply);
    app.record_line_and_echo(format!(
        "NARRATIVE npc_epistemic_reply speaker={:?} place_id={place_id} \
         witnessed_count={witnessed_count} delivery={} chars={} \
         has_v3_tags={} perf_chars={}",
        npc.speaker,
        npc.delivery.as_str(),
        metrics.chars,
        metrics.has_v3_tags,
        metrics.perf_chars,
    ));
}

/// Fail-closed zero-leak fallback shared by Pass-1 turns and post-roll resolution beats when
/// Pass-2 NPC generation times out or fails.
pub(super) fn apply_pass2_fallback_to_turn(
    app: &AppState,
    turn: &mut StorytellerTurn,
    npc: &mut NpcSpeech,
    log_place_and_witnessed: Option<(&str, usize)>,
) {
    suppress_pass1_clue_on_pass2_fallback(app, turn, &npc.speaker);
    let emotional_beat = turn
        .npc_beat_intent
        .as_ref()
        .map(|intent| intent.emotional_beat.as_str())
        .unwrap_or_else(|| npc.delivery.as_str());
    npc.line = app.narrative().with_v2_ref(app, |v2| {
        build_safe_fallback_for_npc(v2.graph(), &npc.speaker, emotional_beat)
    });
    npc.spoken_performance = None;
    npc.emotion_shift = None;
    if let Some((place_id, witnessed_count)) = log_place_and_witnessed {
        app.record_line_and_echo(format!(
            "NARRATIVE npc_epistemic_fallback speaker={:?} place_id={place_id} \
             witnessed_count={witnessed_count}",
            npc.speaker
        ));
    }
}

/// Preserves inline ElevenLabs v3 tags into `spoken_performance`, strips tags from visible
/// subtitle text, and guarantees a non-empty fail-safe line if the stripped line is blank.
pub(super) fn finalize_npc_speech_line(
    app: &AppState,
    npc: &mut NpcSpeech,
    beat_intent: Option<&NpcBeatIntent>,
) {
    if npc.spoken_performance.is_none() && has_v3_audio_tags(&npc.line) {
        npc.spoken_performance = Some(npc.line.trim().to_owned());
    }
    npc.line = strip_v3_audio_tags(&npc.line);
    if npc.line.trim().is_empty() {
        let emotional_beat = beat_intent
            .map(|intent| intent.emotional_beat.as_str())
            .unwrap_or_else(|| npc.delivery.as_str());
        npc.line = app.narrative().with_v2_ref(app, |v2| {
            build_safe_fallback_for_npc(v2.graph(), &npc.speaker, emotional_beat)
        });
    }
}

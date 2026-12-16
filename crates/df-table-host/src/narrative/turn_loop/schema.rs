//! Closed JSON schema definitions, contract types, and strict parser for Storyteller turns.

mod parser;
mod spatial_schema;
mod turn_schema;
mod types;

pub(super) use self::parser::parse_damage_dice_expression;
pub(in crate::narrative) use self::parser::parse_turn_response;
pub(in crate::narrative) use self::turn_schema::storyteller_turn_schema;
pub(super) use self::turn_schema::{emotion_shift_schema, suggested_actions_schema};
pub(in crate::narrative) use self::types::{
    ArrivalMode, DamageState, LeadAction, LeadScope, NarrativeInventoryChange,
    NpcEmotionShiftDraft, NpcSpeech, SceneNpc, SeatAskDraft, SpeakerKind, StageLayer,
    StoryLeadUpdate, StorytellerTurn, TurnParseError, TurnRollKind, TurnSceneNpc,
    VisualConditionTarget, VisualConditionUpdate,
};
#[cfg(test)]
pub(in crate::narrative) use self::types::{BattlePreset, BattleScene, TurnRollRequest};

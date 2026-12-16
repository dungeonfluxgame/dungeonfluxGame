//! Server-only sandboxed Lua 5.4 director engine for DungeonFlux roleplay scenes.
//!
//! Runs strictly on the server with memory and instruction-count limits, a root-jailed `require`
//! loader, fail-closed hot-reload that keeps the last-good VM alive when a saved edit fails to
//! compile or load, and dev-mode root-jailed script CRUD with atomic rollback.

#![forbid(unsafe_code)]

mod engine;
mod host_api;
mod sandbox;
mod script_crud;
mod types;
mod ui_api;
pub mod ui_types;
mod watch;

#[cfg(test)]
mod tests;

pub use engine::RoleplayLuaEngine;
pub use types::{
    BattleViewInput, BattleViewSpec, DialogueRoutingDecision, DialogueRoutingInput,
    DirectorHookInput, DirectorHookKind, DirectorHookOutput, EncounterRouteInput,
    EncounterRouteOutput, ExpressionSchedulePlan, ExpressionSlotPlan, JournalPolicyOutput,
    LuaScriptDocument, LuaScriptMutationResult, LuaScriptSummary, PacingDecision, PacingInput,
    PresentationTimingPolicy, PromptPolicyInput, PromptPolicyOutput, RoleplayActorView,
    RoleplayClockView, RoleplayCommand, RoleplayDispatchResult, RoleplayEvent,
    RoleplayHostSnapshot, RoleplayLocationView, RoleplayLuaError, RoleplayLuaStatus,
    ScheduleActorInput, ScheduleDecision, ScheduleInput, ScheduleLocationInput,
    SocialVoicePolicyInput, SocialVoicePolicyOutput, StageActorInput, StageComposeInput,
    StageComposeOutput, StageFigureOutput, TurnPolicyInput, TurnPolicyOutput,
    VisualStrategyDecision, VisualStrategyInput, WorldClockPolicyInput, WorldClockPolicyOutput,
};
pub use ui_types::{
    UiBlockKind, UiContextInput, UiCustomBlock, UiMountSlot, UiNodeOverride, UiPatchDocument,
    UiStyleRule, UiSurface,
};
pub use watch::{DEFAULT_RELOAD_THROTTLE, ScriptWatch};

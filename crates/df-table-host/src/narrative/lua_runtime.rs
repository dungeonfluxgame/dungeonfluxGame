//! Host wrapper around `df_roleplay_script::RoleplayLuaEngine` for `df-table-host`.
//!
//! Because `mlua::Lua` is not `Send` in this workspace, the sandboxed Lua 5.4 VM lives on a
//! single dedicated owner thread (`df-roleplay-lua`). Callers on async Tokio tasks or Axum routes
//! send typed requests over a bounded synchronous channel and wait for the bounded reply.
//!
//! Hot-reload is fail-closed: saved edits to `assets/roleplay/scripts/*.lua` atomically swap in a
//! fresh VM on success and keep the last-good VM alive on error, logging every reload event.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use serde::Deserialize;

use df_roleplay_script::{
    BattleViewInput, BattleViewSpec, DialogueRoutingDecision, DialogueRoutingInput,
    DirectorHookInput, DirectorHookKind, DirectorHookOutput, EncounterRouteInput,
    EncounterRouteOutput, ExpressionSchedulePlan, JournalPolicyOutput, LuaScriptDocument,
    LuaScriptMutationResult, LuaScriptSummary, PacingDecision, PacingInput,
    PresentationTimingPolicy, PromptPolicyInput, PromptPolicyOutput, RoleplayCommand,
    RoleplayDispatchResult, RoleplayEvent, RoleplayHostSnapshot, RoleplayLuaEngine,
    RoleplayLuaError, RoleplayLuaStatus, ScheduleDecision, ScheduleInput, SocialVoicePolicyInput,
    SocialVoicePolicyOutput, StageComposeInput, StageComposeOutput, TurnPolicyInput,
    TurnPolicyOutput, UiContextInput, UiCustomBlock, UiNodeOverride, UiPatchDocument, UiStyleRule,
    VisualStrategyDecision, VisualStrategyInput, WorldClockPolicyInput, WorldClockPolicyOutput,
};

use crate::state::AppState;

/// Environment variable toggling the server-side roleplay Lua director (`true`/`false`,
/// default `true`).
pub(crate) const ROLEPLAY_LUA_ENABLED_VARIABLE: &str = "DF_ROLEPLAY_LUA";

/// Environment variable overriding the roleplay Lua scripts directory
/// (default `"assets/roleplay/scripts"`).
pub(crate) const ROLEPLAY_SCRIPTS_DIR_VARIABLE: &str = "DF_ROLEPLAY_SCRIPTS_DIR";

const DEFAULT_ROLEPLAY_SCRIPTS_DIR: &str = "assets/roleplay/scripts";
const DEFAULT_RELOAD_FILE_LABEL: &str = "director.lua";
const COMMAND_QUEUE_CAPACITY: usize = 32;
#[allow(dead_code, reason = "UI CRUD overlay")]
const MAX_OVERLAY_ITEMS: usize = 128;

/// Runtime UI CRUD mutation accepted by `POST /dev/roleplay/lua/ui/crud`.
#[allow(dead_code, reason = "UI CRUD overlay")]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum UiCrudRequest {
    CreateBlock(UiCustomBlock),
    UpdateBlock { id: String, block: UiCustomBlock },
    DeleteBlock { id: String },
    CreateOverride(UiNodeOverride),
    DeleteOverride { id: String },
    SetCssVar { name: String, value: String },
    DeleteCssVar { name: String },
    CreateStyle(UiStyleRule),
    DeleteStyle { id: String },
    DeleteSelector { selector: String },
    ClearAll,
}

#[derive(Debug, Default)]
struct UiRuntimeOverlay {
    overlay_revision: u64,
    next_auto_id: u64,
    css_vars: BTreeMap<String, String>,
    deleted_css_vars: BTreeSet<String>,
    style_rules: Vec<UiStyleRule>,
    deleted_style_ids: BTreeSet<String>,
    overrides: Vec<UiNodeOverride>,
    deleted_override_ids: BTreeSet<String>,
    custom_blocks: Vec<UiCustomBlock>,
    deleted_block_ids: BTreeSet<String>,
    deleted_selectors: Vec<String>,
}

impl UiRuntimeOverlay {
    #[allow(dead_code, reason = "UI CRUD overlay")]
    fn next_id(&mut self, prefix: &str) -> String {
        self.next_auto_id = self.next_auto_id.saturating_add(1);
        format!("{prefix}_{}", self.next_auto_id)
    }

    #[allow(dead_code, reason = "UI CRUD overlay")]
    fn apply(&mut self, op: UiCrudRequest) {
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        match op {
            UiCrudRequest::CreateBlock(mut block) => {
                if block.id.trim().is_empty() {
                    block.id = self.next_id("overlay_block");
                }
                self.deleted_block_ids.remove(&block.id);
                if let Some(existing) = self.custom_blocks.iter_mut().find(|b| b.id == block.id) {
                    *existing = block;
                } else if self.custom_blocks.len() < MAX_OVERLAY_ITEMS {
                    self.custom_blocks.push(block);
                }
            }
            UiCrudRequest::UpdateBlock { id, mut block } => {
                let id = id.trim().to_owned();
                if id.is_empty() {
                    return;
                }
                block.id.clone_from(&id);
                self.deleted_block_ids.remove(&id);
                if let Some(existing) = self.custom_blocks.iter_mut().find(|b| b.id == id) {
                    *existing = block;
                } else if self.custom_blocks.len() < MAX_OVERLAY_ITEMS {
                    self.custom_blocks.push(block);
                }
            }
            UiCrudRequest::DeleteBlock { id } => {
                let id = id.trim().to_owned();
                if id.is_empty() {
                    return;
                }
                self.custom_blocks.retain(|b| b.id != id);
                self.deleted_block_ids.insert(id);
            }
            UiCrudRequest::CreateOverride(mut node_override) => {
                if node_override.id.trim().is_empty() {
                    node_override.id = self.next_id("overlay_override");
                }
                self.deleted_override_ids.remove(&node_override.id);
                if let Some(existing) = self.overrides.iter_mut().find(|o| o.id == node_override.id)
                {
                    *existing = node_override;
                } else if self.overrides.len() < MAX_OVERLAY_ITEMS {
                    self.overrides.push(node_override);
                }
            }
            UiCrudRequest::DeleteOverride { id } => {
                let id = id.trim().to_owned();
                if id.is_empty() {
                    return;
                }
                self.overrides.retain(|o| o.id != id);
                self.deleted_override_ids.insert(id);
            }
            UiCrudRequest::SetCssVar { name, value } => {
                let Some(key) = normalize_css_var_name(&name) else {
                    return;
                };
                self.deleted_css_vars.remove(&key);
                if self.css_vars.contains_key(&key) || self.css_vars.len() < MAX_OVERLAY_ITEMS {
                    self.css_vars.insert(key, value.trim().to_owned());
                }
            }
            UiCrudRequest::DeleteCssVar { name } => {
                let Some(key) = normalize_css_var_name(&name) else {
                    return;
                };
                self.css_vars.remove(&key);
                self.deleted_css_vars.insert(key);
            }
            UiCrudRequest::CreateStyle(mut rule) => {
                if rule.id.trim().is_empty() {
                    rule.id = self.next_id("overlay_style");
                }
                self.deleted_style_ids.remove(&rule.id);
                if let Some(existing) = self.style_rules.iter_mut().find(|r| r.id == rule.id) {
                    *existing = rule;
                } else if self.style_rules.len() < MAX_OVERLAY_ITEMS {
                    self.style_rules.push(rule);
                }
            }
            UiCrudRequest::DeleteStyle { id } => {
                let id = id.trim().to_owned();
                if id.is_empty() {
                    return;
                }
                self.style_rules.retain(|r| r.id != id);
                self.deleted_style_ids.insert(id);
            }
            UiCrudRequest::DeleteSelector { selector } => {
                let cleaned = selector.trim();
                if !cleaned.is_empty()
                    && !self.deleted_selectors.iter().any(|s| s == cleaned)
                    && self.deleted_selectors.len() < MAX_OVERLAY_ITEMS
                {
                    self.deleted_selectors.push(cleaned.to_owned());
                }
            }
            UiCrudRequest::ClearAll => {
                self.css_vars.clear();
                self.deleted_css_vars.clear();
                self.style_rules.clear();
                self.deleted_style_ids.clear();
                self.overrides.clear();
                self.deleted_override_ids.clear();
                self.custom_blocks.clear();
                self.deleted_block_ids.clear();
                self.deleted_selectors.clear();
            }
        }
    }

    fn merge_into(&self, mut doc: UiPatchDocument) -> UiPatchDocument {
        doc.revision = doc.revision.saturating_add(self.overlay_revision);

        for name in &self.deleted_css_vars {
            doc.css_vars.remove(name);
        }
        for (name, value) in &self.css_vars {
            doc.css_vars.insert(name.clone(), value.clone());
        }

        if !self.deleted_style_ids.is_empty() {
            doc.style_rules
                .retain(|rule| !self.deleted_style_ids.contains(&rule.id));
        }
        for rule in &self.style_rules {
            if let Some(existing) = doc.style_rules.iter_mut().find(|r| r.id == rule.id) {
                *existing = rule.clone();
            } else {
                doc.style_rules.push(rule.clone());
            }
        }

        if !self.deleted_override_ids.is_empty() {
            doc.overrides
                .retain(|ov| !self.deleted_override_ids.contains(&ov.id));
        }
        for ov in &self.overrides {
            if let Some(existing) = doc.overrides.iter_mut().find(|o| o.id == ov.id) {
                *existing = ov.clone();
            } else {
                doc.overrides.push(ov.clone());
            }
        }

        if !self.deleted_block_ids.is_empty() {
            doc.custom_blocks
                .retain(|block| !self.deleted_block_ids.contains(&block.id));
        }
        for block in &self.custom_blocks {
            if let Some(existing) = doc.custom_blocks.iter_mut().find(|b| b.id == block.id) {
                *existing = block.clone();
            } else {
                doc.custom_blocks.push(block.clone());
            }
        }

        for selector in &self.deleted_selectors {
            if !doc.deleted_selectors.iter().any(|s| s == selector) {
                doc.deleted_selectors.push(selector.clone());
            }
        }

        doc
    }
}

#[allow(dead_code, reason = "UI CRUD overlay")]
fn normalize_css_var_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("--") {
        Some(trimmed.to_owned())
    } else {
        Some(format!("--{trimmed}"))
    }
}

struct ReloadEvent {
    file: String,
    ok: bool,
    reload_count: u64,
    error: Option<String>,
}

struct CallOutcome<T> {
    result: Result<T, RoleplayLuaError>,
    reload_event: Option<ReloadEvent>,
}

enum Command {
    Status(Sender<RoleplayLuaStatus>),
    ForceReload(Sender<(RoleplayLuaStatus, ReloadEvent)>),
    DecideVisualStrategy(
        VisualStrategyInput,
        Sender<CallOutcome<VisualStrategyDecision>>,
    ),
    ComposeStorybookStage(StageComposeInput, Sender<CallOutcome<StageComposeOutput>>),
    EvaluatePacing(PacingInput, Sender<CallOutcome<PacingDecision>>),
    EvaluateCastSchedule(ScheduleInput, Sender<CallOutcome<ScheduleDecision>>),
    RunDirectorHook(
        DirectorHookKind,
        DirectorHookInput,
        Sender<CallOutcome<DirectorHookOutput>>,
    ),
    DispatchEvent {
        event: RoleplayEvent,
        snapshot: RoleplayHostSnapshot,
        reply: Sender<CallOutcome<RoleplayDispatchResult>>,
    },
    ComposeUi(UiContextInput, Sender<CallOutcome<UiPatchDocument>>),
    PlanExpressions(Sender<CallOutcome<ExpressionSchedulePlan>>),
    EvalPromptPolicy(PromptPolicyInput, Sender<CallOutcome<PromptPolicyOutput>>),
    EvalTurnPolicy(TurnPolicyInput, Sender<CallOutcome<TurnPolicyOutput>>),
    EvalJournalPolicy(Sender<CallOutcome<JournalPolicyOutput>>),
    ShowStageNameplates(Sender<CallOutcome<bool>>),
    EvalWorldClockPolicy(
        WorldClockPolicyInput,
        Sender<CallOutcome<WorldClockPolicyOutput>>,
    ),
    DecideDialogueRouting(
        DialogueRoutingInput,
        Sender<CallOutcome<DialogueRoutingDecision>>,
    ),
    EvalSocialVoicePolicy(
        SocialVoicePolicyInput,
        Sender<CallOutcome<SocialVoicePolicyOutput>>,
    ),
    EvalPresentationTiming(Sender<CallOutcome<PresentationTimingPolicy>>),
    ResolveEncounterRoute(
        EncounterRouteInput,
        Sender<CallOutcome<EncounterRouteOutput>>,
    ),
    ResolveBattleView(BattleViewInput, Sender<CallOutcome<BattleViewSpec>>),
    ListScripts(Sender<Result<Vec<LuaScriptSummary>, RoleplayLuaError>>),
    ReadScript(String, Sender<Result<LuaScriptDocument, RoleplayLuaError>>),
    WriteScriptAndReload {
        name: String,
        content: String,
        reply: Sender<Result<LuaScriptMutationResult, RoleplayLuaError>>,
    },
    DeleteScriptAndReload {
        name: String,
        reply: Sender<Result<LuaScriptMutationResult, RoleplayLuaError>>,
    },
    #[cfg(test)]
    SetReloadThrottle(std::time::Duration, Sender<()>),
}

struct RoleplayLuaWorker {
    tx: Option<SyncSender<Command>>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for RoleplayLuaWorker {
    fn drop(&mut self) {
        // Drop the sender first so the worker thread exits its `recv()` loop cleanly.
        drop(self.tx.take());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Thread-safe host facade around [`RoleplayLuaEngine`] with fail-closed hot-reload and
/// graceful degradation when disabled or when the scripts directory is absent.
pub(crate) struct RoleplayLuaRuntime {
    worker: Mutex<Option<RoleplayLuaWorker>>,
    runtime_enabled: Arc<AtomicBool>,
    disabled_status: RoleplayLuaStatus,
    ui_overlay: Mutex<UiRuntimeOverlay>,
}

impl fmt::Debug for RoleplayLuaRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        formatter
            .debug_struct("RoleplayLuaRuntime")
            .field("active", &active)
            .field("runtime_enabled", &self.is_runtime_enabled())
            .field("scripts_dir", &self.disabled_status.scripts_dir)
            .finish()
    }
}

impl RoleplayLuaRuntime {
    /// Loads a [`RoleplayLuaEngine`] from `scripts_dir` on a dedicated owner thread.
    ///
    /// If `scripts_dir` does not exist or fails to load, stores `None` with a descriptive
    /// `disabled_status` so isolated tests and stripped deployments never panic.
    #[must_use]
    pub(crate) fn load(scripts_dir: PathBuf) -> Self {
        let scripts_dir_text = scripts_dir.display().to_string();
        if !scripts_dir.is_dir() {
            return Self::disabled(
                scripts_dir_text.clone(),
                Some(format!(
                    "roleplay scripts directory not found: {scripts_dir_text}"
                )),
            );
        }

        let (tx, rx) = mpsc::sync_channel::<Command>(COMMAND_QUEUE_CAPACITY);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let thread_dir = scripts_dir.clone();

        let spawned = thread::Builder::new()
            .name("df-roleplay-lua".to_owned())
            .spawn(move || match RoleplayLuaEngine::load(thread_dir) {
                Ok(mut engine) => {
                    let _ = ready_tx.send(Ok(()));
                    while let Ok(command) = rx.recv() {
                        handle_command(&mut engine, command);
                    }
                }
                Err(err) => {
                    let _ = ready_tx.send(Err(err.to_string()));
                }
            });

        let handle = match spawned {
            Ok(handle) => handle,
            Err(err) => {
                return Self::disabled(
                    scripts_dir_text,
                    Some(format!("failed to spawn roleplay Lua thread: {err}")),
                );
            }
        };

        match ready_rx.recv() {
            Ok(Ok(())) => Self {
                worker: Mutex::new(Some(RoleplayLuaWorker {
                    tx: Some(tx),
                    handle: Some(handle),
                })),
                runtime_enabled: Arc::new(AtomicBool::new(true)),
                disabled_status: RoleplayLuaStatus {
                    enabled: false,
                    scripts_dir: scripts_dir_text,
                    loaded_files: Vec::new(),
                    reload_count: 0,
                    last_reload_ok: false,
                    last_error: Some("roleplay Lua worker stopped".to_owned()),
                    last_changed_file: None,
                },
                ui_overlay: Mutex::new(UiRuntimeOverlay::default()),
            },
            Ok(Err(err)) => {
                let _ = handle.join();
                Self::disabled(scripts_dir_text, Some(err))
            }
            Err(_) => {
                let _ = handle.join();
                Self::disabled(
                    scripts_dir_text,
                    Some("roleplay Lua worker exited during startup".to_owned()),
                )
            }
        }
    }

    /// Creates a [`RoleplayLuaRuntime`] from `DF_ROLEPLAY_LUA` (default `true`) and
    /// `DF_ROLEPLAY_SCRIPTS_DIR` (default `"assets/roleplay/scripts"`, falling back to
    /// `CARGO_MANIFEST_DIR/../..` when running from a crate subdirectory).
    #[must_use]
    pub(crate) fn from_environment() -> Self {
        let enabled = super::scene_plate::parse_bool_env(
            crate::environment::text(ROLEPLAY_LUA_ENABLED_VARIABLE).as_deref(),
            true,
        );
        let scripts_dir = resolve_scripts_dir_from_env();
        if !enabled {
            return Self::disabled(scripts_dir.display().to_string(), None);
        }
        Self::load(scripts_dir)
    }

    /// Enables or pauses live Lua script evaluation without restarting the worker thread.
    pub(crate) fn set_runtime_enabled(&self, enabled: bool) {
        self.runtime_enabled.store(enabled, Ordering::Relaxed);
    }

    /// Returns `true` when live Lua script evaluation is permitted by the runtime toggle.
    #[must_use]
    pub(crate) fn is_runtime_enabled(&self) -> bool {
        self.runtime_enabled.load(Ordering::Relaxed)
    }

    /// Returns the live status of the roleplay Lua engine, or `disabled_status` when inactive.
    #[must_use]
    pub(crate) fn status(&self) -> RoleplayLuaStatus {
        let Some(tx) = self.sender() else {
            return self.disabled_status.clone();
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx.send(Command::Status(reply_tx)).is_err() {
            return self.disabled_status.clone();
        }
        let mut status = reply_rx
            .recv()
            .unwrap_or_else(|_| self.disabled_status.clone());
        if !self.is_runtime_enabled() {
            status.enabled = false;
        }
        status
    }

    /// Forces an immediate hot-reload of `director.lua` and its required modules, logging the
    /// result via `app.record_line_and_echo(...)` when `app` is `Some`.
    pub(crate) fn force_reload(&self, app: Option<&AppState>) -> RoleplayLuaStatus {
        let Some(tx) = self.sender() else {
            return self.disabled_status.clone();
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx.send(Command::ForceReload(reply_tx)).is_err() {
            return self.disabled_status.clone();
        }
        match reply_rx.recv() {
            Ok((status, event)) => {
                log_reload_event(app, &event);
                status
            }
            Err(_) => self.disabled_status.clone(),
        }
    }

    /// Calls `director.decide_visual_strategy`, auto-reloading modified scripts first.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn decide_visual_strategy(
        &self,
        app: Option<&AppState>,
        input: &VisualStrategyInput,
    ) -> Option<VisualStrategyDecision> {
        self.call(app, "decide_visual_strategy", |reply| {
            Command::DecideVisualStrategy(input.clone(), reply)
        })
    }

    /// Calls `director.compose_storybook_stage`, auto-reloading modified scripts first.
    #[must_use]
    pub(crate) fn compose_storybook_stage(
        &self,
        app: Option<&AppState>,
        input: &StageComposeInput,
    ) -> Option<StageComposeOutput> {
        self.call(app, "compose_storybook_stage", |reply| {
            Command::ComposeStorybookStage(input.clone(), reply)
        })
    }

    /// Calls `director.evaluate_pacing`, auto-reloading modified scripts first.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn evaluate_pacing(
        &self,
        app: Option<&AppState>,
        input: &PacingInput,
    ) -> Option<PacingDecision> {
        self.call(app, "evaluate_pacing", |reply| {
            Command::EvaluatePacing(input.clone(), reply)
        })
    }

    /// Calls `director.evaluate_cast_schedule`, auto-reloading modified scripts first.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn evaluate_cast_schedule(
        &self,
        app: Option<&AppState>,
        input: &ScheduleInput,
    ) -> Option<ScheduleDecision> {
        self.call(app, "evaluate_cast_schedule", |reply| {
            Command::EvaluateCastSchedule(input.clone(), reply)
        })
    }

    /// Calls `director.plan_expressions()`, auto-reloading modified scripts first.
    #[must_use]
    pub(crate) fn plan_expressions(
        &self,
        app: Option<&AppState>,
    ) -> Option<ExpressionSchedulePlan> {
        self.call(app, "plan_expressions", Command::PlanExpressions)
    }

    /// Evaluates `prompts.lua` via `RoleplayLuaEngine::eval_prompt_policy`, auto-reloading
    /// modified scripts first. Returns `None` when Lua is disabled or errors (fail-closed).
    #[must_use]
    pub(crate) fn eval_prompt_policy(
        &self,
        app: Option<&AppState>,
        input: &PromptPolicyInput,
    ) -> Option<PromptPolicyOutput> {
        self.call(app, "eval_prompt_policy", |reply| {
            Command::EvalPromptPolicy(input.clone(), reply)
        })
    }

    /// Evaluates `turn_policy.lua` via `RoleplayLuaEngine::eval_turn_policy`, auto-reloading
    /// modified scripts first. Returns `None` when Lua is disabled or errors (fail-closed).
    #[must_use]
    pub(crate) fn eval_turn_policy(
        &self,
        app: Option<&AppState>,
        input: &TurnPolicyInput,
    ) -> Option<TurnPolicyOutput> {
        self.call(app, "eval_turn_policy", |reply| {
            Command::EvalTurnPolicy(input.clone(), reply)
        })
    }

    /// Evaluates `journal_policy.lua` via `RoleplayLuaEngine::eval_journal_policy`, auto-reloading
    /// modified scripts first. Returns `None` when Lua is disabled or errors (fail-closed).
    #[must_use]
    pub(crate) fn eval_journal_policy(
        &self,
        app: Option<&AppState>,
    ) -> Option<JournalPolicyOutput> {
        self.call(app, "eval_journal_policy", Command::EvalJournalPolicy)
    }

    /// Evaluates `config.show_stage_nameplates` via `RoleplayLuaEngine::show_stage_nameplates`,
    /// auto-reloading modified scripts first. Returns `None` when Lua is disabled or stopped.
    #[must_use]
    pub(crate) fn show_stage_nameplates(&self, app: Option<&AppState>) -> Option<bool> {
        self.call(app, "show_stage_nameplates", Command::ShowStageNameplates)
    }

    /// Evaluates `clock_policy.lua` via `director.eval_world_clock_policy`, returning `None`
    /// gracefully when Lua is disabled or errors.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn eval_world_clock_policy(
        &self,
        input: &WorldClockPolicyInput,
    ) -> Option<WorldClockPolicyOutput> {
        self.call(None, "eval_world_clock_policy", |reply| {
            Command::EvalWorldClockPolicy(input.clone(), reply)
        })
    }

    /// Evaluates `director.decide_dialogue_routing`, returning `None` gracefully when Lua is
    /// disabled or errors.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn decide_dialogue_routing(
        &self,
        input: &DialogueRoutingInput,
    ) -> Option<DialogueRoutingDecision> {
        self.call(None, "decide_dialogue_routing", |reply| {
            Command::DecideDialogueRouting(input.clone(), reply)
        })
    }

    /// Evaluates `social_voice.lua` via `director.eval_social_voice_policy`, returning `None`
    /// gracefully when Lua is disabled or errors.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn eval_social_voice_policy(
        &self,
        input: &SocialVoicePolicyInput,
    ) -> Option<SocialVoicePolicyOutput> {
        self.call(None, "eval_social_voice_policy", |reply| {
            Command::EvalSocialVoicePolicy(input.clone(), reply)
        })
    }

    /// Evaluates `director.eval_presentation_timing`, returning `None` gracefully when Lua is
    /// disabled or errors.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn eval_presentation_timing(&self) -> Option<PresentationTimingPolicy> {
        self.call(
            None,
            "eval_presentation_timing",
            Command::EvalPresentationTiming,
        )
    }

    /// Evaluates `director.resolve_encounter_route`, returning `None` gracefully when Lua is
    /// disabled or errors.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn resolve_encounter_route(
        &self,
        input: &EncounterRouteInput,
    ) -> Option<EncounterRouteOutput> {
        self.call(None, "resolve_encounter_route", |reply| {
            Command::ResolveEncounterRoute(input.clone(), reply)
        })
    }

    /// Evaluates `director.resolve_battle_view`, returning `None` gracefully when Lua is
    /// disabled or errors.
    #[must_use]
    pub(crate) fn resolve_battle_view(&self, input: &BattleViewInput) -> Option<BattleViewSpec> {
        self.call(None, "resolve_battle_view", |reply| {
            Command::ResolveBattleView(input.clone(), reply)
        })
    }

    /// Lists all top-level `.lua` scripts inside the root-jailed roleplay scripts directory.
    #[allow(dead_code, reason = "dev-mode script CRUD API")]
    pub(crate) fn list_scripts(&self) -> Result<Vec<LuaScriptSummary>, RoleplayLuaError> {
        let Some(tx) = self.sender() else {
            let err = self.disabled_crud_error();
            record_lua_audit(None, format!("script_list ok=false error={err}"));
            return Err(err);
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx.send(Command::ListScripts(reply_tx)).is_err() {
            let err = self.disabled_crud_error();
            record_lua_audit(None, format!("script_list ok=false error={err}"));
            return Err(err);
        }
        let result = reply_rx
            .recv()
            .unwrap_or_else(|_| Err(self.disabled_crud_error()));
        match &result {
            Ok(scripts) => {
                record_lua_audit(None, format!("script_list ok=true count={}", scripts.len()))
            }
            Err(err) => record_lua_audit(None, format!("script_list ok=false error={err}")),
        }
        result
    }

    /// Reads one validated top-level `.lua` script inside the roleplay scripts directory.
    #[allow(dead_code, reason = "dev-mode script CRUD API")]
    pub(crate) fn read_script(&self, name: &str) -> Result<LuaScriptDocument, RoleplayLuaError> {
        let Some(tx) = self.sender() else {
            let err = self.disabled_crud_error();
            record_lua_audit(
                None,
                format!("script_read name={name} ok=false error={err}"),
            );
            return Err(err);
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx
            .send(Command::ReadScript(name.to_owned(), reply_tx))
            .is_err()
        {
            let err = self.disabled_crud_error();
            record_lua_audit(
                None,
                format!("script_read name={name} ok=false error={err}"),
            );
            return Err(err);
        }
        let result = reply_rx
            .recv()
            .unwrap_or_else(|_| Err(self.disabled_crud_error()));
        match &result {
            Ok(doc) => record_lua_audit(
                None,
                format!("script_read name={} ok=true bytes={}", doc.name, doc.bytes),
            ),
            Err(err) => {
                record_lua_audit(
                    None,
                    format!("script_read name={name} ok=false error={err}"),
                );
            }
        }
        result
    }

    /// Validates, atomically writes `name`, and immediately reloads the Lua VM with fail-closed
    /// rollback on error.
    #[allow(dead_code, reason = "dev-mode script CRUD API")]
    pub(crate) fn write_script_and_reload(
        &self,
        name: &str,
        content: &str,
        app: Option<&AppState>,
    ) -> Result<LuaScriptMutationResult, RoleplayLuaError> {
        let Some(tx) = self.sender() else {
            let err = self.disabled_crud_error();
            record_lua_audit(
                app,
                format!("script_write name={name} ok=false error={err}"),
            );
            return Err(err);
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx
            .send(Command::WriteScriptAndReload {
                name: name.to_owned(),
                content: content.to_owned(),
                reply: reply_tx,
            })
            .is_err()
        {
            let err = self.disabled_crud_error();
            record_lua_audit(
                app,
                format!("script_write name={name} ok=false error={err}"),
            );
            return Err(err);
        }
        let result = reply_rx
            .recv()
            .unwrap_or_else(|_| Err(self.disabled_crud_error()));
        match &result {
            Ok(res) => record_lua_audit(
                app,
                format!(
                    "script_write name={} ok=true bytes={} reload_count={}",
                    res.name, res.bytes, res.status.reload_count
                ),
            ),
            Err(RoleplayLuaError::ScriptReloadRejected {
                name: rejected_name,
                error,
                rolled_back,
            }) => record_lua_audit(
                app,
                format!(
                    "script_rollback action=write name={rejected_name} rolled_back={rolled_back} error={error}"
                ),
            ),
            Err(err) => record_lua_audit(
                app,
                format!("script_write name={name} ok=false error={err}"),
            ),
        }
        result
    }

    /// Validates and deletes `name` (refusing `director.lua`) and immediately reloads the Lua VM
    /// with fail-closed rollback on error.
    #[allow(dead_code, reason = "dev-mode script CRUD API")]
    pub(crate) fn delete_script_and_reload(
        &self,
        name: &str,
        app: Option<&AppState>,
    ) -> Result<LuaScriptMutationResult, RoleplayLuaError> {
        let Some(tx) = self.sender() else {
            let err = self.disabled_crud_error();
            record_lua_audit(
                app,
                format!("script_delete name={name} ok=false error={err}"),
            );
            return Err(err);
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx
            .send(Command::DeleteScriptAndReload {
                name: name.to_owned(),
                reply: reply_tx,
            })
            .is_err()
        {
            let err = self.disabled_crud_error();
            record_lua_audit(
                app,
                format!("script_delete name={name} ok=false error={err}"),
            );
            return Err(err);
        }
        let result = reply_rx
            .recv()
            .unwrap_or_else(|_| Err(self.disabled_crud_error()));
        match &result {
            Ok(res) => record_lua_audit(
                app,
                format!(
                    "script_delete name={} ok=true reload_count={}",
                    res.name, res.status.reload_count
                ),
            ),
            Err(RoleplayLuaError::ScriptReloadRejected {
                name: rejected_name,
                error,
                rolled_back,
            }) => record_lua_audit(
                app,
                format!(
                    "script_rollback action=delete name={rejected_name} rolled_back={rolled_back} error={error}"
                ),
            ),
            Err(err) => record_lua_audit(
                app,
                format!("script_delete name={name} ok=false error={err}"),
            ),
        }
        result
    }

    /// Configures the automatic filesystem stat throttle interval for deterministic hot-reload
    /// unit tests.
    #[cfg(test)]
    pub(crate) fn set_reload_throttle(&self, interval: std::time::Duration) {
        let Some(tx) = self.sender() else {
            return;
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx
            .send(Command::SetReloadThrottle(interval, reply_tx))
            .is_ok()
        {
            let _ = reply_rx.recv();
        }
    }

    /// Calls `director.run_director_hook`, auto-reloading modified scripts first.
    #[must_use]
    pub(crate) fn run_director_hook(
        &self,
        app: Option<&AppState>,
        hook: DirectorHookKind,
        input: &DirectorHookInput,
    ) -> Option<DirectorHookOutput> {
        self.call(app, "run_director_hook", |reply| {
            Command::RunDirectorHook(hook, input.clone(), reply)
        })
    }

    /// Calls `director.handle_event(event)` with a read-only [`RoleplayHostSnapshot`] exposed via
    /// `rp.*`, auto-reloading modified scripts first and echoing any `rp.log(...)` directives.
    #[must_use]
    pub(crate) fn dispatch_event(
        &self,
        app: Option<&AppState>,
        event: &RoleplayEvent,
        snapshot: RoleplayHostSnapshot,
    ) -> Option<RoleplayDispatchResult> {
        let dispatch = self.call(app, "dispatch_event", |reply| Command::DispatchEvent {
            event: event.clone(),
            snapshot,
            reply,
        })?;
        if let Some(app) = app {
            for command in &dispatch.commands {
                if let RoleplayCommand::Log { level, message } = command {
                    app.record_line_and_echo(format!("ROLEPLAY lua level={level} msg={message}"));
                }
            }
        }
        Some(dispatch)
    }

    /// Calls `director.compose_ui(context)` (auto-reloading modified scripts first) and merges
    /// any runtime CRUD overlay items on top. Falls back cleanly to the overlay-only document
    /// when Lua is disabled or returns an error.
    #[must_use]
    pub(crate) fn compose_ui(
        &self,
        app: Option<&AppState>,
        input: &UiContextInput,
    ) -> UiPatchDocument {
        let base = self
            .call(app, "compose_ui", |reply| {
                Command::ComposeUi(input.clone(), reply)
            })
            .unwrap_or_default();
        let overlay = self
            .ui_overlay
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        overlay.merge_into(base)
    }

    /// Applies a live runtime UI CRUD mutation to the in-memory overlay and returns the updated
    /// merged [`UiPatchDocument`].
    #[allow(dead_code, reason = "UI CRUD overlay")]
    #[must_use]
    pub(crate) fn apply_ui_crud(&self, op: UiCrudRequest) -> UiPatchDocument {
        {
            let mut overlay = self
                .ui_overlay
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            overlay.apply(op);
        }
        self.compose_ui(None, &UiContextInput::default())
    }

    /// Applies a batch of live runtime UI CRUD mutations under a single `ui_overlay` lock without
    /// invoking `compose_ui` on the Lua VM thread.
    #[allow(dead_code, reason = "UI CRUD overlay")]
    pub(crate) fn apply_ui_crud_batch(&self, ops: Vec<UiCrudRequest>) {
        if ops.is_empty() {
            return;
        }
        let mut overlay = self
            .ui_overlay
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for op in ops {
            overlay.apply(op);
        }
    }

    fn disabled_crud_error(&self) -> RoleplayLuaError {
        RoleplayLuaError::Sandbox(
            self.disabled_status
                .last_error
                .clone()
                .unwrap_or_else(|| "roleplay Lua runtime is disabled".to_owned()),
        )
    }

    fn disabled(scripts_dir: String, last_error: Option<String>) -> Self {
        Self {
            worker: Mutex::new(None),
            runtime_enabled: Arc::new(AtomicBool::new(false)),
            disabled_status: RoleplayLuaStatus {
                enabled: false,
                scripts_dir,
                loaded_files: Vec::new(),
                reload_count: 0,
                last_reload_ok: false,
                last_error,
                last_changed_file: None,
            },
            ui_overlay: Mutex::new(UiRuntimeOverlay::default()),
        }
    }

    fn call<T>(
        &self,
        app: Option<&AppState>,
        fn_name: &str,
        build: impl FnOnce(Sender<CallOutcome<T>>) -> Command,
    ) -> Option<T> {
        if !self.is_runtime_enabled() {
            return None;
        }
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(build(reply_tx)).ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, fn_name, outcome)
    }

    fn sender(&self) -> Option<SyncSender<Command>> {
        let guard = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().and_then(|worker| worker.tx.clone())
    }
}

fn resolve_scripts_dir_from_env() -> PathBuf {
    if let Some(configured) = crate::environment::path(ROLEPLAY_SCRIPTS_DIR_VARIABLE) {
        return configured;
    }
    let relative = PathBuf::from(DEFAULT_ROLEPLAY_SCRIPTS_DIR);
    if relative.is_dir() {
        return relative;
    }
    let workspace_fallback = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(DEFAULT_ROLEPLAY_SCRIPTS_DIR);
    if workspace_fallback.is_dir() {
        return workspace_fallback;
    }
    relative
}

fn poll_reload_event(engine: &mut RoleplayLuaEngine) -> Option<ReloadEvent> {
    let reload = engine.reload_if_changed()?;
    let status = engine.status();
    let fallback_file = status
        .last_changed_file
        .clone()
        .unwrap_or_else(|| DEFAULT_RELOAD_FILE_LABEL.to_owned());
    match reload {
        Ok(changed_file) => Some(ReloadEvent {
            file: changed_file,
            ok: true,
            reload_count: status.reload_count,
            error: None,
        }),
        Err(err) => Some(ReloadEvent {
            file: fallback_file,
            ok: false,
            reload_count: status.reload_count,
            error: Some(err),
        }),
    }
}

fn reply_with_reload<T>(
    engine: &mut RoleplayLuaEngine,
    reply: Sender<CallOutcome<T>>,
    invoke: impl FnOnce(&mut RoleplayLuaEngine) -> Result<T, RoleplayLuaError>,
) {
    let reload_event = poll_reload_event(engine);
    let result = invoke(engine);
    let _ = reply.send(CallOutcome {
        result,
        reload_event,
    });
}

fn handle_command(engine: &mut RoleplayLuaEngine, command: Command) {
    match command {
        Command::Status(reply) => {
            let _ = reply.send(engine.status().clone());
        }
        Command::ForceReload(reply) => {
            let reload_res = engine.force_reload();
            let status = engine.status().clone();
            let file = status
                .last_changed_file
                .clone()
                .unwrap_or_else(|| DEFAULT_RELOAD_FILE_LABEL.to_owned());
            let event = match reload_res {
                Ok(()) => ReloadEvent {
                    file,
                    ok: true,
                    reload_count: status.reload_count,
                    error: None,
                },
                Err(err) => ReloadEvent {
                    file,
                    ok: false,
                    reload_count: status.reload_count,
                    error: Some(err.to_string()),
                },
            };
            let _ = reply.send((status, event));
        }
        Command::DecideVisualStrategy(input, reply) => {
            reply_with_reload(engine, reply, |e| e.decide_visual_strategy(&input));
        }
        Command::ComposeStorybookStage(input, reply) => {
            reply_with_reload(engine, reply, |e| e.compose_storybook_stage(&input));
        }
        Command::EvaluatePacing(input, reply) => {
            reply_with_reload(engine, reply, |e| e.evaluate_pacing(&input));
        }
        Command::EvaluateCastSchedule(input, reply) => {
            reply_with_reload(engine, reply, |e| e.evaluate_cast_schedule(&input));
        }
        Command::RunDirectorHook(hook, input, reply) => {
            reply_with_reload(engine, reply, |e| e.run_director_hook(hook, &input));
        }
        Command::DispatchEvent {
            event,
            snapshot,
            reply,
        } => {
            reply_with_reload(engine, reply, |e| e.dispatch_event(&event, snapshot));
        }
        Command::ComposeUi(input, reply) => {
            reply_with_reload(engine, reply, |e| e.compose_ui(&input));
        }
        Command::PlanExpressions(reply) => {
            reply_with_reload(engine, reply, RoleplayLuaEngine::plan_expressions);
        }
        Command::EvalPromptPolicy(input, reply) => {
            reply_with_reload(engine, reply, |e| e.eval_prompt_policy(&input));
        }
        Command::EvalTurnPolicy(input, reply) => {
            reply_with_reload(engine, reply, |e| e.eval_turn_policy(&input));
        }
        Command::EvalJournalPolicy(reply) => {
            reply_with_reload(engine, reply, |e| e.eval_journal_policy());
        }
        Command::ShowStageNameplates(reply) => {
            reply_with_reload(engine, reply, |e| Ok(e.show_stage_nameplates()));
        }
        Command::EvalWorldClockPolicy(input, reply) => {
            reply_with_reload(engine, reply, |e| e.eval_world_clock_policy(&input));
        }
        Command::DecideDialogueRouting(input, reply) => {
            reply_with_reload(engine, reply, |e| e.decide_dialogue_routing(&input));
        }
        Command::EvalSocialVoicePolicy(input, reply) => {
            reply_with_reload(engine, reply, |e| e.eval_social_voice_policy(&input));
        }
        Command::EvalPresentationTiming(reply) => {
            reply_with_reload(engine, reply, RoleplayLuaEngine::eval_presentation_timing);
        }
        Command::ResolveEncounterRoute(input, reply) => {
            reply_with_reload(engine, reply, |e| e.resolve_encounter_route(&input));
        }
        Command::ResolveBattleView(input, reply) => {
            reply_with_reload(engine, reply, |e| e.resolve_battle_view(&input));
        }
        Command::ListScripts(reply) => {
            let _ = reply.send(engine.list_scripts());
        }
        Command::ReadScript(name, reply) => {
            let _ = reply.send(engine.read_script(&name));
        }
        Command::WriteScriptAndReload {
            name,
            content,
            reply,
        } => {
            let _ = reply.send(engine.write_script_and_reload(&name, &content));
        }
        Command::DeleteScriptAndReload { name, reply } => {
            let _ = reply.send(engine.delete_script_and_reload(&name));
        }
        #[cfg(test)]
        Command::SetReloadThrottle(interval, reply) => {
            engine.set_reload_throttle(interval);
            let _ = reply.send(());
        }
    }
}

fn record_lua_audit(app: Option<&AppState>, detail: String) {
    let line = format!("ROLEPLAY_LUA {detail}");
    if let Some(app) = app {
        app.record_line_and_echo(line);
    } else {
        df_observe::record_audit_line("ROLEPLAY_LUA", line);
    }
}

fn log_reload_event(app: Option<&AppState>, event: &ReloadEvent) {
    let error = event.error.as_deref().unwrap_or("none");
    record_lua_audit(
        app,
        format!(
            "script_reload file={} ok={} reload_count={} error={error}",
            event.file, event.ok, event.reload_count
        ),
    );
}

fn finish_call<T>(app: Option<&AppState>, fn_name: &str, outcome: CallOutcome<T>) -> Option<T> {
    if let Some(event) = outcome.reload_event {
        log_reload_event(app, &event);
    }
    match outcome.result {
        Ok(value) => Some(value),
        Err(err) => {
            record_lua_audit(app, format!("call_error fn={fn_name} error={err}"));
            None
        }
    }
}

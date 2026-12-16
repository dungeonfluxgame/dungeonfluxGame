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
use std::sync::mpsc::{self, Sender, SyncSender};
use std::sync::{Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use serde::Deserialize;

use df_roleplay_script::{
    DirectorHookInput, DirectorHookKind, DirectorHookOutput, ExpressionSchedulePlan,
    JournalPolicyOutput, PacingDecision, PacingInput, PromptPolicyInput, PromptPolicyOutput,
    RoleplayCommand, RoleplayDispatchResult, RoleplayEvent, RoleplayHostSnapshot,
    RoleplayLuaEngine, RoleplayLuaError, RoleplayLuaStatus, ScheduleDecision, ScheduleInput,
    StageComposeInput, StageComposeOutput, TurnPolicyInput, TurnPolicyOutput, UiContextInput,
    UiCustomBlock, UiNodeOverride, UiPatchDocument, UiStyleRule, VisualStrategyDecision,
    VisualStrategyInput,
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
        reply_rx
            .recv()
            .unwrap_or_else(|_| self.disabled_status.clone())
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
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::DecideVisualStrategy(input.clone(), reply_tx))
            .ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "decide_visual_strategy", outcome)
    }

    /// Calls `director.compose_storybook_stage`, auto-reloading modified scripts first.
    #[must_use]
    pub(crate) fn compose_storybook_stage(
        &self,
        app: Option<&AppState>,
        input: &StageComposeInput,
    ) -> Option<StageComposeOutput> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::ComposeStorybookStage(input.clone(), reply_tx))
            .ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "compose_storybook_stage", outcome)
    }

    /// Calls `director.evaluate_pacing`, auto-reloading modified scripts first.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn evaluate_pacing(
        &self,
        app: Option<&AppState>,
        input: &PacingInput,
    ) -> Option<PacingDecision> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::EvaluatePacing(input.clone(), reply_tx))
            .ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "evaluate_pacing", outcome)
    }

    /// Calls `director.evaluate_cast_schedule`, auto-reloading modified scripts first.
    #[allow(dead_code, reason = "Lua director host API")]
    #[must_use]
    pub(crate) fn evaluate_cast_schedule(
        &self,
        app: Option<&AppState>,
        input: &ScheduleInput,
    ) -> Option<ScheduleDecision> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::EvaluateCastSchedule(input.clone(), reply_tx))
            .ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "evaluate_cast_schedule", outcome)
    }

    /// Calls `director.plan_expressions()`, auto-reloading modified scripts first.
    #[must_use]
    pub(crate) fn plan_expressions(
        &self,
        app: Option<&AppState>,
    ) -> Option<ExpressionSchedulePlan> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::PlanExpressions(reply_tx)).ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "plan_expressions", outcome)
    }

    /// Evaluates `prompts.lua` via `RoleplayLuaEngine::eval_prompt_policy`, auto-reloading
    /// modified scripts first. Returns `None` when Lua is disabled or errors (fail-closed).
    #[must_use]
    pub(crate) fn eval_prompt_policy(
        &self,
        app: Option<&AppState>,
        input: &PromptPolicyInput,
    ) -> Option<PromptPolicyOutput> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::EvalPromptPolicy(input.clone(), reply_tx))
            .ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "eval_prompt_policy", outcome)
    }

    /// Evaluates `turn_policy.lua` via `RoleplayLuaEngine::eval_turn_policy`, auto-reloading
    /// modified scripts first. Returns `None` when Lua is disabled or errors (fail-closed).
    #[must_use]
    pub(crate) fn eval_turn_policy(
        &self,
        app: Option<&AppState>,
        input: &TurnPolicyInput,
    ) -> Option<TurnPolicyOutput> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::EvalTurnPolicy(input.clone(), reply_tx))
            .ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "eval_turn_policy", outcome)
    }

    /// Evaluates `journal_policy.lua` via `RoleplayLuaEngine::eval_journal_policy`, auto-reloading
    /// modified scripts first. Returns `None` when Lua is disabled or errors (fail-closed).
    #[must_use]
    pub(crate) fn eval_journal_policy(
        &self,
        app: Option<&AppState>,
    ) -> Option<JournalPolicyOutput> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::EvalJournalPolicy(reply_tx)).ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "eval_journal_policy", outcome)
    }

    /// Evaluates `config.show_stage_nameplates` via `RoleplayLuaEngine::show_stage_nameplates`,
    /// auto-reloading modified scripts first. Returns `None` when Lua is disabled or stopped.
    #[must_use]
    pub(crate) fn show_stage_nameplates(&self, app: Option<&AppState>) -> Option<bool> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::ShowStageNameplates(reply_tx)).ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "show_stage_nameplates", outcome)
    }

    /// Calls `director.run_director_hook`, auto-reloading modified scripts first.
    #[must_use]
    pub(crate) fn run_director_hook(
        &self,
        app: Option<&AppState>,
        hook: DirectorHookKind,
        input: &DirectorHookInput,
    ) -> Option<DirectorHookOutput> {
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::RunDirectorHook(hook, input.clone(), reply_tx))
            .ok()?;
        let outcome = reply_rx.recv().ok()?;
        finish_call(app, "run_director_hook", outcome)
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
        let tx = self.sender()?;
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Command::DispatchEvent {
            event: event.clone(),
            snapshot,
            reply: reply_tx,
        })
        .ok()?;
        let outcome = reply_rx.recv().ok()?;
        let dispatch = finish_call(app, "dispatch_event", outcome)?;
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
        let lua_doc = self.sender().and_then(|tx| {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send(Command::ComposeUi(input.clone(), reply_tx)).ok()?;
            let outcome = reply_rx.recv().ok()?;
            finish_call(app, "compose_ui", outcome)
        });
        let base = lua_doc.unwrap_or_default();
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

    fn disabled(scripts_dir: String, last_error: Option<String>) -> Self {
        Self {
            worker: Mutex::new(None),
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
            let reload_event = poll_reload_event(engine);
            let result = engine.decide_visual_strategy(&input);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::ComposeStorybookStage(input, reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.compose_storybook_stage(&input);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::EvaluatePacing(input, reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.evaluate_pacing(&input);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::EvaluateCastSchedule(input, reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.evaluate_cast_schedule(&input);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::RunDirectorHook(hook, input, reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.run_director_hook(hook, &input);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::DispatchEvent {
            event,
            snapshot,
            reply,
        } => {
            let reload_event = poll_reload_event(engine);
            let result = engine.dispatch_event(&event, snapshot);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::ComposeUi(input, reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.compose_ui(&input);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::PlanExpressions(reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.plan_expressions();
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::EvalPromptPolicy(input, reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.eval_prompt_policy(&input);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::EvalTurnPolicy(input, reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.eval_turn_policy(&input);
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::EvalJournalPolicy(reply) => {
            let reload_event = poll_reload_event(engine);
            let result = engine.eval_journal_policy();
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
        Command::ShowStageNameplates(reply) => {
            let reload_event = poll_reload_event(engine);
            let result = Ok(engine.show_stage_nameplates());
            let _ = reply.send(CallOutcome {
                result,
                reload_event,
            });
        }
    }
}

fn log_reload_event(app: Option<&AppState>, event: &ReloadEvent) {
    let Some(app) = app else {
        return;
    };
    let error = event.error.as_deref().unwrap_or("none");
    app.record_line_and_echo(format!(
        "ROLEPLAY script reloaded file={} ok={} reload_count={} error={error}",
        event.file, event.ok, event.reload_count
    ));
}

fn finish_call<T>(app: Option<&AppState>, fn_name: &str, outcome: CallOutcome<T>) -> Option<T> {
    if let Some(event) = outcome.reload_event {
        log_reload_event(app, &event);
    }
    match outcome.result {
        Ok(value) => Some(value),
        Err(err) => {
            if let Some(app) = app {
                app.record_line(format!("ROLEPLAY lua_call_error fn={fn_name} error={err}"));
            }
            None
        }
    }
}

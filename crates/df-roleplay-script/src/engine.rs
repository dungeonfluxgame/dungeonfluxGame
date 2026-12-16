//! Hot-reloading roleplay Lua director engine with atomic VM swap and fail-closed rollback.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use mlua::{Function, LuaSerdeExt, SerializeOptions, Table, Value};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    host_api::{install_rp_api, uninstall_rp_api},
    sandbox::{SandboxedVm, map_lua_error},
    types::{
        DirectorHookInput, DirectorHookKind, DirectorHookOutput, ExpressionSchedulePlan,
        JournalPolicyOutput, PacingDecision, PacingInput, PromptPolicyInput, PromptPolicyOutput,
        RoleplayCommand, RoleplayDispatchResult, RoleplayEvent, RoleplayHostSnapshot,
        RoleplayLuaError, RoleplayLuaStatus, ScheduleDecision, ScheduleInput, StageComposeInput,
        StageComposeOutput, TurnPolicyInput, TurnPolicyOutput, VisualStrategyDecision,
        VisualStrategyInput,
    },
    ui_api::{UiCrudState, install_ui_api, uninstall_ui_api},
    ui_types::{UiContextInput, UiPatchDocument},
    watch::ScriptWatch,
};

const DIRECTOR_ENTRYPOINT: &str = "director";

/// Serialize Rust `Option::None` as Lua `nil` rather than `mlua.null` lightuserdata so Lua
/// scripts can branch naturally with `if input.field then`.
const LUA_SER_OPTIONS: SerializeOptions = SerializeOptions::new().serialize_none_to_null(false);

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ScenePlateDirectionRaw {
    direction: String,
    avoid_terms: Vec<String>,
}

struct LoadedVm {
    vm: SandboxedVm,
    director: Table,
}

impl LoadedVm {
    fn load(scripts_dir: &Path) -> Result<Self, RoleplayLuaError> {
        let vm = SandboxedVm::new(scripts_dir)?;
        let value = vm.require_module(DIRECTOR_ENTRYPOINT)?;
        let director = match value {
            Value::Table(table) => table,
            other => {
                return Err(RoleplayLuaError::InvalidOutput(format!(
                    "director entrypoint must return a table, got {}",
                    other.type_name()
                )));
            }
        };
        Ok(Self { vm, director })
    }
}

/// Owns a sandboxed Lua 5.4 VM loaded from `director.lua`, watches `scripts_dir` for edits, and
/// atomically swaps in a fresh VM on reload while keeping the last-good VM alive on error.
pub struct RoleplayLuaEngine {
    scripts_dir: PathBuf,
    watch: ScriptWatch,
    active: LoadedVm,
    status: RoleplayLuaStatus,
}

impl RoleplayLuaEngine {
    /// Creates a new sandboxed engine and loads `director.lua` from `scripts_dir`.
    pub fn load(scripts_dir: impl Into<PathBuf>) -> Result<Self, RoleplayLuaError> {
        let scripts_dir = scripts_dir.into();
        let watch = ScriptWatch::new(&scripts_dir);
        let active = LoadedVm::load(&scripts_dir)?;
        let status = RoleplayLuaStatus {
            enabled: true,
            scripts_dir: scripts_dir.display().to_string(),
            loaded_files: active.vm.loaded_files(),
            reload_count: 0,
            last_reload_ok: true,
            last_error: None,
            last_changed_file: None,
        };
        Ok(Self {
            scripts_dir,
            watch,
            active,
            status,
        })
    }

    /// Returns the current health and hot-reload status of the engine.
    pub fn status(&self) -> &RoleplayLuaStatus {
        &self.status
    }

    /// Returns the configured scripts root directory.
    pub fn scripts_dir(&self) -> &Path {
        &self.scripts_dir
    }

    /// Polls `ScriptWatch` for any `.lua` changes under `scripts_dir`.
    ///
    /// When a change is detected, builds a brand-new sandboxed VM and loads `director.lua`.
    /// On success, atomically swaps the new VM into place. On failure, keeps the last-good VM
    /// untouched, records `last_reload_ok = false` and `last_error`, and returns `Some(Err(...))`.
    pub fn reload_if_changed(&mut self) -> Option<Result<String, String>> {
        let changed = self.watch.poll_changed()?;
        self.status.last_changed_file = Some(changed.clone());
        match LoadedVm::load(&self.scripts_dir) {
            Ok(new_vm) => {
                self.active = new_vm;
                self.status.loaded_files = self.active.vm.loaded_files();
                self.status.reload_count = self.status.reload_count.saturating_add(1);
                self.status.last_reload_ok = true;
                self.status.last_error = None;
                Some(Ok(changed))
            }
            Err(err) => {
                let message = err.to_string();
                self.status.last_reload_ok = false;
                self.status.last_error = Some(message.clone());
                Some(Err(message))
            }
        }
    }

    /// Unconditionally builds a fresh sandboxed VM from `scripts_dir` using the same atomic swap
    /// and fail-closed rollback semantics as [`Self::reload_if_changed`].
    pub fn force_reload(&mut self) -> Result<(), RoleplayLuaError> {
        if let Some(changed) = self.watch.poll_changed() {
            self.status.last_changed_file = Some(changed);
        }
        match LoadedVm::load(&self.scripts_dir) {
            Ok(new_vm) => {
                self.active = new_vm;
                self.status.loaded_files = self.active.vm.loaded_files();
                self.status.reload_count = self.status.reload_count.saturating_add(1);
                self.status.last_reload_ok = true;
                self.status.last_error = None;
                Ok(())
            }
            Err(err) => {
                self.status.last_reload_ok = false;
                self.status.last_error = Some(err.to_string());
                Err(err)
            }
        }
    }

    /// Calls `director.decide_visual_strategy(input)` after checking for live script edits.
    pub fn decide_visual_strategy(
        &mut self,
        input: &VisualStrategyInput,
    ) -> Result<VisualStrategyDecision, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary("decide_visual_strategy", input)
    }

    /// Calls `director.compose_storybook_stage(input)` after checking for live script edits.
    pub fn compose_storybook_stage(
        &mut self,
        input: &StageComposeInput,
    ) -> Result<StageComposeOutput, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary("compose_storybook_stage", input)
    }

    /// Calls `director.evaluate_pacing(input)` after checking for live script edits.
    pub fn evaluate_pacing(
        &mut self,
        input: &PacingInput,
    ) -> Result<PacingDecision, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary("evaluate_pacing", input)
    }

    /// Calls `director.evaluate_cast_schedule(input)` after checking for live script edits.
    pub fn evaluate_cast_schedule(
        &mut self,
        input: &ScheduleInput,
    ) -> Result<ScheduleDecision, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary("evaluate_cast_schedule", input)
    }

    /// Calls `director.plan_expressions()` after checking for live script edits.
    pub fn plan_expressions(&mut self) -> Result<ExpressionSchedulePlan, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.active.vm.reset_budget();
        let func = self.lookup_director_fn("plan_expressions")?;
        let lua = self.active.vm.lua();
        let result = func.call::<Value>(()).map_err(map_lua_error)?;
        lua.from_value::<ExpressionSchedulePlan>(result)
            .map_err(|err| {
                RoleplayLuaError::InvalidOutput(format!(
                    "director.plan_expressions returned invalid output: {err}"
                ))
            })
    }

    /// Calls `director.run_director_hook(hook_name, input)` after checking for live script edits.
    pub fn run_director_hook(
        &mut self,
        hook: DirectorHookKind,
        input: &DirectorHookInput,
    ) -> Result<DirectorHookOutput, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.active.vm.reset_budget();
        let func = self.lookup_director_fn("run_director_hook")?;
        let lua = self.active.vm.lua();
        let lua_input = lua
            .to_value_with(input, LUA_SER_OPTIONS)
            .map_err(|err| RoleplayLuaError::Lua(format!("failed to encode input: {err}")))?;
        let result = func
            .call::<Value>((hook.as_str(), lua_input))
            .map_err(map_lua_error)?;
        lua.from_value::<DirectorHookOutput>(result).map_err(|err| {
            RoleplayLuaError::InvalidOutput(format!(
                "director.run_director_hook returned invalid output: {err}"
            ))
        })
    }

    /// Dispatches a roleplay event to `director.handle_event(event)` with the read-only `rp.*`
    /// host query API and `rp.cmd.*` command buffer installed for the duration of the call.
    pub fn dispatch_event(
        &mut self,
        event: &RoleplayEvent,
        snapshot: RoleplayHostSnapshot,
    ) -> Result<RoleplayDispatchResult, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.active.vm.reset_budget();
        let func = self.lookup_director_fn("handle_event")?;
        let lua = self.active.vm.lua();
        let snapshot = Arc::new(snapshot);
        let commands = Arc::new(Mutex::new(Vec::new()));

        install_rp_api(lua, Arc::clone(&snapshot), Arc::clone(&commands))?;

        let call_result = (|| -> Result<(), RoleplayLuaError> {
            let lua_event = lua
                .to_value_with(event, LUA_SER_OPTIONS)
                .map_err(|err| RoleplayLuaError::Lua(format!("failed to encode event: {err}")))?;
            func.call::<Value>(lua_event).map_err(map_lua_error)?;
            Ok(())
        })();

        uninstall_rp_api(lua);
        call_result?;

        let commands = commands
            .lock()
            .map_err(|_| RoleplayLuaError::Lua("roleplay command buffer lock poisoned".to_owned()))?
            .drain(..)
            .collect::<Vec<_>>();
        let logs = commands
            .iter()
            .filter_map(|cmd| match cmd {
                RoleplayCommand::Log { level, message } => Some((level.clone(), message.clone())),
                _ => None,
            })
            .collect();

        Ok(RoleplayDispatchResult { commands, logs })
    }

    /// Calls `director.compose_ui(context)` with the full CRUD `rp_ui` API installed for the
    /// duration of the call, after checking for live script edits.
    ///
    /// If `director.compose_ui` is not defined (`nil`), returns an empty [`UiPatchDocument`]
    /// stamped with the current revision.
    pub fn compose_ui(
        &mut self,
        context: &UiContextInput,
    ) -> Result<UiPatchDocument, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        let revision = self.status.reload_count.saturating_add(1);

        let func = match self.active.director.get::<Value>("compose_ui") {
            Ok(Value::Function(func)) => func,
            Ok(Value::Nil) => {
                return Ok(UiPatchDocument {
                    revision,
                    ..UiPatchDocument::default()
                });
            }
            Ok(other) => {
                return Err(RoleplayLuaError::MissingEntrypoint(format!(
                    "director.compose_ui must be a function, got {}",
                    other.type_name()
                )));
            }
            Err(err) => {
                return Err(RoleplayLuaError::MissingEntrypoint(format!(
                    "director.compose_ui lookup failed: {err}"
                )));
            }
        };

        self.active.vm.reset_budget();
        let lua = self.active.vm.lua();
        let state = Arc::new(Mutex::new(UiCrudState::default()));

        install_ui_api(lua, Arc::clone(&state))?;

        let call_result = (|| -> Result<(), RoleplayLuaError> {
            let lua_ctx = lua
                .to_value_with(context, LUA_SER_OPTIONS)
                .map_err(|err| RoleplayLuaError::Lua(format!("failed to encode context: {err}")))?;
            func.call::<Value>(lua_ctx).map_err(map_lua_error)?;
            Ok(())
        })();

        uninstall_ui_api(lua);
        call_result?;

        let mut guard = state.lock().map_err(|_| {
            RoleplayLuaError::Lua("roleplay ui crud state lock poisoned".to_owned())
        })?;
        Ok(std::mem::take(&mut *guard).into_patch_document(revision))
    }

    /// Evaluates narrative craft, NPC dialogue, scene-plate, and combat escalation directives
    /// from `assets/roleplay/scripts/prompts.lua`.
    pub fn eval_prompt_policy(
        &self,
        input: &PromptPolicyInput,
    ) -> Result<PromptPolicyOutput, RoleplayLuaError> {
        let table = self.require_table("prompts")?;
        self.active.vm.reset_budget();
        let lua = self.active.vm.lua();
        let lua_input = lua.to_value_with(input, LUA_SER_OPTIONS).map_err(|err| {
            RoleplayLuaError::Lua(format!("failed to encode prompt policy input: {err}"))
        })?;

        let storyteller_fn =
            Self::lookup_table_fn(&table, "prompts", "storyteller_craft_addendum")?;
        let storyteller_val = storyteller_fn
            .call::<Value>(lua_input.clone())
            .map_err(map_lua_error)?;
        let storyteller_addendum = lua.from_value::<String>(storyteller_val).map_err(|err| {
            RoleplayLuaError::InvalidOutput(format!(
                "prompts.storyteller_craft_addendum returned invalid output: {err}"
            ))
        })?;

        let npc_fn = Self::lookup_table_fn(&table, "prompts", "npc_dialogue_craft_addendum")?;
        let npc_val = npc_fn
            .call::<Value>(lua_input.clone())
            .map_err(map_lua_error)?;
        let npc_dialogue_addendum = lua.from_value::<String>(npc_val).map_err(|err| {
            RoleplayLuaError::InvalidOutput(format!(
                "prompts.npc_dialogue_craft_addendum returned invalid output: {err}"
            ))
        })?;

        let plate_fn = Self::lookup_table_fn(&table, "prompts", "scene_plate_direction")?;
        let plate_val = plate_fn
            .call::<Value>(lua_input.clone())
            .map_err(map_lua_error)?;
        let plate_raw = lua
            .from_value::<ScenePlateDirectionRaw>(plate_val)
            .map_err(|err| {
                RoleplayLuaError::InvalidOutput(format!(
                    "prompts.scene_plate_direction returned invalid output: {err}"
                ))
            })?;

        let escalation_fn =
            Self::lookup_table_fn(&table, "prompts", "exchange_escalation_directive")?;
        let escalation_val = escalation_fn
            .call::<Value>(lua_input)
            .map_err(map_lua_error)?;
        let exchange_escalation_directive =
            lua.from_value::<String>(escalation_val).map_err(|err| {
                RoleplayLuaError::InvalidOutput(format!(
                    "prompts.exchange_escalation_directive returned invalid output: {err}"
                ))
            })?;

        Ok(PromptPolicyOutput {
            storyteller_addendum,
            npc_dialogue_addendum,
            scene_plate_direction: plate_raw.direction,
            scene_plate_avoid_terms: plate_raw.avoid_terms,
            exchange_escalation_directive,
        })
    }

    /// Evaluates turn-loop, exchange pacing, settle-delay, and roll-UX policies from
    /// `assets/roleplay/scripts/turn_policy.lua`.
    pub fn eval_turn_policy(
        &self,
        input: &TurnPolicyInput,
    ) -> Result<TurnPolicyOutput, RoleplayLuaError> {
        let table = self.require_table("turn_policy")?;
        self.active.vm.reset_budget();
        let func = Self::lookup_table_fn(&table, "turn_policy", "evaluate_turn_policy")?;
        let lua = self.active.vm.lua();
        let lua_input = lua.to_value_with(input, LUA_SER_OPTIONS).map_err(|err| {
            RoleplayLuaError::Lua(format!("failed to encode turn policy input: {err}"))
        })?;
        let result = func.call::<Value>(lua_input).map_err(map_lua_error)?;
        lua.from_value::<TurnPolicyOutput>(result).map_err(|err| {
            RoleplayLuaError::InvalidOutput(format!(
                "turn_policy.evaluate_turn_policy returned invalid output: {err}"
            ))
        })
    }

    /// Evaluates clue normalization, deduplication, and lead-bridging policy from
    /// `assets/roleplay/scripts/journal_policy.lua`.
    pub fn eval_journal_policy(&self) -> Result<JournalPolicyOutput, RoleplayLuaError> {
        let table = self.require_table("journal_policy")?;
        self.active.vm.reset_budget();
        let func = Self::lookup_table_fn(&table, "journal_policy", "clue_policy")?;
        let lua = self.active.vm.lua();
        let result = func.call::<Value>(()).map_err(map_lua_error)?;
        lua.from_value::<JournalPolicyOutput>(result).map_err(|err| {
            RoleplayLuaError::InvalidOutput(format!(
                "journal_policy.clue_policy returned invalid output: {err}"
            ))
        })
    }

    /// Reads `config.show_stage_nameplates` from `assets/roleplay/scripts/config.lua`,
    /// defaulting to `false` (permanent owner rule: never show persistent stage nameplates).
    pub fn show_stage_nameplates(&self) -> bool {
        let Ok(table) = self.require_table("config") else {
            return false;
        };
        table
            .get::<Option<bool>>("show_stage_nameplates")
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    fn require_table(&self, module_name: &str) -> Result<Table, RoleplayLuaError> {
        match self.active.vm.require_module(module_name)? {
            Value::Table(table) => Ok(table),
            other => Err(RoleplayLuaError::InvalidOutput(format!(
                "module '{module_name}' must return a table, got {}",
                other.type_name()
            ))),
        }
    }

    fn lookup_table_fn(
        table: &Table,
        module_name: &str,
        fn_name: &str,
    ) -> Result<Function, RoleplayLuaError> {
        table.get::<Function>(fn_name).map_err(|err| {
            RoleplayLuaError::MissingEntrypoint(format!(
                "{module_name}.{fn_name} missing or not a function: {err}"
            ))
        })
    }

    fn lookup_director_fn(&self, fn_name: &str) -> Result<Function, RoleplayLuaError> {
        self.active
            .director
            .get::<Function>(fn_name)
            .map_err(|err| {
                RoleplayLuaError::MissingEntrypoint(format!(
                    "director.{fn_name} missing or not a function: {err}"
                ))
            })
    }

    fn call_unary<In, Out>(&self, fn_name: &str, input: &In) -> Result<Out, RoleplayLuaError>
    where
        In: Serialize,
        Out: DeserializeOwned,
    {
        self.active.vm.reset_budget();
        let func = self.lookup_director_fn(fn_name)?;
        let lua = self.active.vm.lua();
        let lua_input = lua
            .to_value_with(input, LUA_SER_OPTIONS)
            .map_err(|err| RoleplayLuaError::Lua(format!("failed to encode input: {err}")))?;
        let result = func.call::<Value>(lua_input).map_err(map_lua_error)?;
        lua.from_value::<Out>(result).map_err(|err| {
            RoleplayLuaError::InvalidOutput(format!(
                "director.{fn_name} returned invalid output: {err}"
            ))
        })
    }
}

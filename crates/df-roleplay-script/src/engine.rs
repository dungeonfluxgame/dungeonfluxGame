//! Hot-reloading roleplay Lua director engine with atomic VM swap, fail-closed rollback,
//! 250ms stat throttle, uniform OTEL/audit logging, and dev-mode root-jailed script CRUD.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use mlua::{Function, LuaSerdeExt, SerializeOptions, Table, Value};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    host_api::{install_rp_api, uninstall_rp_api},
    sandbox::{SandboxedVm, map_lua_error},
    script_crud,
    types::{
        BattleViewInput, BattleViewSpec, DialogueRoutingDecision, DialogueRoutingInput,
        DirectorHookInput, DirectorHookKind, DirectorHookOutput, EncounterRouteInput,
        EncounterRouteOutput, ExpressionSchedulePlan, JournalPolicyOutput, LuaScriptDocument,
        LuaScriptMutationResult, LuaScriptSummary, PacingDecision, PacingInput,
        PresentationTimingPolicy, PromptPolicyInput, PromptPolicyOutput, RoleplayCommand,
        RoleplayDispatchResult, RoleplayEvent, RoleplayHostSnapshot, RoleplayLuaError,
        RoleplayLuaStatus, ScheduleDecision, ScheduleInput, SocialVoicePolicyInput,
        SocialVoicePolicyOutput, StageComposeInput, StageComposeOutput, TurnPolicyInput,
        TurnPolicyOutput, VisualStrategyDecision, VisualStrategyInput, WorldClockPolicyInput,
        WorldClockPolicyOutput,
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
        let started = Instant::now();
        let scripts_dir = scripts_dir.into();
        let watch = ScriptWatch::new(&scripts_dir);
        let active = LoadedVm::load(&scripts_dir)?;
        let loaded_files = active.vm.loaded_files();
        let file_count = loaded_files.len();
        let status = RoleplayLuaStatus {
            enabled: true,
            scripts_dir: scripts_dir.display().to_string(),
            loaded_files,
            reload_count: 0,
            last_reload_ok: true,
            last_error: None,
            last_changed_file: None,
        };
        df_observe::record_audit_line(
            "ROLEPLAY",
            format!(
                "lua_engine_loaded scripts_dir={} files={} elapsed_ms={}",
                status.scripts_dir,
                file_count,
                started.elapsed().as_millis()
            ),
        );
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

    /// Configures the minimum interval between automatic [`Self::reload_if_changed`] filesystem
    /// stat checks (defaults to 250ms; [`Self::force_reload`] always bypasses this throttle).
    pub fn set_reload_throttle(&mut self, interval: Duration) {
        self.watch.set_min_interval(interval);
    }

    /// Polls `ScriptWatch` (throttled to 250ms by default) for any `.lua` changes under
    /// `scripts_dir`.
    ///
    /// When a change is detected, builds a brand-new sandboxed VM and loads `director.lua`.
    /// On success, atomically swaps the new VM into place. On failure, keeps the last-good VM
    /// untouched, records `last_reload_ok = false` and `last_error`, and returns `Some(Err(...))`.
    pub fn reload_if_changed(&mut self) -> Option<Result<String, String>> {
        let changed = self.watch.poll_changed()?;
        let started = Instant::now();
        self.status.last_changed_file = Some(changed.clone());
        match LoadedVm::load(&self.scripts_dir) {
            Ok(new_vm) => {
                self.active = new_vm;
                self.status.loaded_files = self.active.vm.loaded_files();
                self.status.reload_count = self.status.reload_count.saturating_add(1);
                self.status.last_reload_ok = true;
                self.status.last_error = None;
                df_observe::record_audit_line(
                    "ROLEPLAY",
                    format!(
                        "lua_reload mode=watch file={changed} ok=true reload_count={} elapsed_ms={}",
                        self.status.reload_count,
                        started.elapsed().as_millis()
                    ),
                );
                Some(Ok(changed))
            }
            Err(err) => {
                let message = err.to_string();
                self.status.last_reload_ok = false;
                self.status.last_error = Some(message.clone());
                df_observe::record_audit_line(
                    "ROLEPLAY",
                    format!(
                        "lua_reload mode=watch file={changed} ok=false reload_count={} elapsed_ms={} error={message}",
                        self.status.reload_count,
                        started.elapsed().as_millis()
                    ),
                );
                Some(Err(message))
            }
        }
    }

    /// Unconditionally builds a fresh sandboxed VM from `scripts_dir` immediately (bypassing the
    /// 250ms watch throttle), using the same atomic swap and fail-closed rollback semantics as
    /// [`Self::reload_if_changed`].
    pub fn force_reload(&mut self) -> Result<(), RoleplayLuaError> {
        let started = Instant::now();
        if let Some(changed) = self.watch.poll_changed_now() {
            self.status.last_changed_file = Some(changed);
        }
        let file_label = self
            .status
            .last_changed_file
            .as_deref()
            .unwrap_or("director.lua");
        match LoadedVm::load(&self.scripts_dir) {
            Ok(new_vm) => {
                self.active = new_vm;
                self.status.loaded_files = self.active.vm.loaded_files();
                self.status.reload_count = self.status.reload_count.saturating_add(1);
                self.status.last_reload_ok = true;
                self.status.last_error = None;
                df_observe::record_audit_line(
                    "ROLEPLAY",
                    format!(
                        "lua_reload mode=force file={file_label} ok=true reload_count={} elapsed_ms={}",
                        self.status.reload_count,
                        started.elapsed().as_millis()
                    ),
                );
                Ok(())
            }
            Err(err) => {
                let message = err.to_string();
                self.status.last_reload_ok = false;
                self.status.last_error = Some(message.clone());
                df_observe::record_audit_line(
                    "ROLEPLAY",
                    format!(
                        "lua_reload mode=force file={file_label} ok=false reload_count={} elapsed_ms={} error={message}",
                        self.status.reload_count,
                        started.elapsed().as_millis()
                    ),
                );
                Err(err)
            }
        }
    }

    /// Lists all top-level `.lua` scripts inside the root-jailed `scripts_dir`.
    pub fn list_scripts(&self) -> Result<Vec<LuaScriptSummary>, RoleplayLuaError> {
        script_crud::list_scripts(&self.scripts_dir)
    }

    /// Reads one validated top-level `.lua` script inside `scripts_dir`.
    pub fn read_script(&self, name: &str) -> Result<LuaScriptDocument, RoleplayLuaError> {
        script_crud::read_script(&self.scripts_dir, name)
    }

    /// Validates, atomically writes `name` inside `scripts_dir`, and immediately reloads the VM.
    ///
    /// If `force_reload()` fails (e.g., syntax error or runtime error during module load),
    /// atomically rolls the file back to its previous bytes (or deletes it if newly created),
    /// calls `force_reload()` again to restore clean VM status, and returns
    /// [`RoleplayLuaError::ScriptReloadRejected`] carrying the exact Lua error.
    pub fn write_script_and_reload(
        &mut self,
        name: &str,
        content: &str,
    ) -> Result<LuaScriptMutationResult, RoleplayLuaError> {
        let backup = script_crud::write_script_with_backup(&self.scripts_dir, name, content)?;
        let syntax_res = self.active.vm.check_syntax(name, content);
        let reload_res = match syntax_res {
            Ok(()) => self.force_reload(),
            Err(err) => Err(err),
        };
        if reload_res.is_err() || !self.status.last_reload_ok {
            let lua_error = reload_res
                .err()
                .map(|err| err.to_string())
                .or_else(|| self.status.last_error.clone())
                .unwrap_or_else(|| "Lua reload failed".to_owned());
            let rolled_back = backup.rollback().is_ok() && self.force_reload().is_ok();
            df_observe::record_audit_line(
                "ROLEPLAY",
                format!(
                    "lua_script_crud action=write name={name} ok=false rolled_back={rolled_back} error={lua_error}"
                ),
            );
            return Err(RoleplayLuaError::ScriptReloadRejected {
                name: name.to_owned(),
                error: lua_error,
                rolled_back,
            });
        }

        let bytes = content.len() as u64;
        df_observe::record_audit_line(
            "ROLEPLAY",
            format!(
                "lua_script_crud action=write name={name} ok=true bytes={bytes} reload_count={}",
                self.status.reload_count
            ),
        );
        Ok(LuaScriptMutationResult {
            name: name.to_owned(),
            action: "write".to_owned(),
            bytes,
            status: self.status.clone(),
        })
    }

    /// Validates and deletes `name` inside `scripts_dir` (refusing to delete `director.lua`) and
    /// immediately reloads the VM, atomically restoring the deleted file if reload fails.
    pub fn delete_script_and_reload(
        &mut self,
        name: &str,
    ) -> Result<LuaScriptMutationResult, RoleplayLuaError> {
        let backup = script_crud::delete_script_with_backup(&self.scripts_dir, name)?;
        let reload_res = self.force_reload();
        if reload_res.is_err() || !self.status.last_reload_ok {
            let lua_error = reload_res
                .err()
                .map(|err| err.to_string())
                .or_else(|| self.status.last_error.clone())
                .unwrap_or_else(|| "Lua reload failed".to_owned());
            let rolled_back = backup.rollback().is_ok() && self.force_reload().is_ok();
            df_observe::record_audit_line(
                "ROLEPLAY",
                format!(
                    "lua_script_crud action=delete name={name} ok=false rolled_back={rolled_back} error={lua_error}"
                ),
            );
            return Err(RoleplayLuaError::ScriptReloadRejected {
                name: name.to_owned(),
                error: lua_error,
                rolled_back,
            });
        }

        df_observe::record_audit_line(
            "ROLEPLAY",
            format!(
                "lua_script_crud action=delete name={name} ok=true reload_count={}",
                self.status.reload_count
            ),
        );
        Ok(LuaScriptMutationResult {
            name: name.to_owned(),
            action: "delete".to_owned(),
            bytes: 0,
            status: self.status.clone(),
        })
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

    /// Calls `director.eval_world_clock_policy(input)` after checking for live script edits,
    /// returning [`WorldClockPolicyOutput::default`] if the entrypoint is absent.
    pub fn eval_world_clock_policy(
        &mut self,
        input: &WorldClockPolicyInput,
    ) -> Result<WorldClockPolicyOutput, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary_or_default("eval_world_clock_policy", input)
    }

    /// Calls `director.decide_dialogue_routing(input)` after checking for live script edits,
    /// returning [`DialogueRoutingDecision::default`] if the entrypoint is absent.
    pub fn decide_dialogue_routing(
        &mut self,
        input: &DialogueRoutingInput,
    ) -> Result<DialogueRoutingDecision, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary_or_default("decide_dialogue_routing", input)
    }

    /// Calls `director.eval_social_voice_policy(input)` after checking for live script edits,
    /// returning [`SocialVoicePolicyOutput::default`] if the entrypoint is absent.
    pub fn eval_social_voice_policy(
        &mut self,
        input: &SocialVoicePolicyInput,
    ) -> Result<SocialVoicePolicyOutput, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary_or_default("eval_social_voice_policy", input)
    }

    /// Calls `director.eval_presentation_timing()` after checking for live script edits,
    /// returning [`PresentationTimingPolicy::default`] if the entrypoint is absent.
    pub fn eval_presentation_timing(
        &mut self,
    ) -> Result<PresentationTimingPolicy, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_nullary_or_default("eval_presentation_timing")
    }

    /// Calls `director.resolve_encounter_route(input)` after checking for live script edits,
    /// returning [`EncounterRouteOutput::default`] if the entrypoint is absent.
    pub fn resolve_encounter_route(
        &mut self,
        input: &EncounterRouteInput,
    ) -> Result<EncounterRouteOutput, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary_or_default("resolve_encounter_route", input)
    }

    /// Calls `director.resolve_battle_view(input)` after checking for live script edits,
    /// returning [`BattleViewSpec::default`] if the entrypoint is absent.
    pub fn resolve_battle_view(
        &mut self,
        input: &BattleViewInput,
    ) -> Result<BattleViewSpec, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.call_unary_or_default("resolve_battle_view", input)
    }

    /// Calls `director.plan_expressions()` after checking for live script edits.
    pub fn plan_expressions(&mut self) -> Result<ExpressionSchedulePlan, RoleplayLuaError> {
        let _ = self.reload_if_changed();
        self.active.vm.reset_budget();
        let func = self.lookup_director_fn("plan_expressions")?;
        let lua = self.active.vm.lua();
        let result = func
            .call::<Value>(())
            .map_err(|err| log_call_err("plan_expressions", map_lua_error(err)))?;
        lua.from_value::<ExpressionSchedulePlan>(result)
            .map_err(|err| {
                log_call_err(
                    "plan_expressions",
                    RoleplayLuaError::InvalidOutput(format!(
                        "director.plan_expressions returned invalid output: {err}"
                    )),
                )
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
            .map_err(|err| log_call_err("run_director_hook", map_lua_error(err)))?;
        lua.from_value::<DirectorHookOutput>(result).map_err(|err| {
            log_call_err(
                "run_director_hook",
                RoleplayLuaError::InvalidOutput(format!(
                    "director.run_director_hook returned invalid output: {err}"
                )),
            )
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
            func.call::<Value>(lua_event)
                .map_err(|err| log_call_err("handle_event", map_lua_error(err)))?;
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
            func.call::<Value>(lua_ctx)
                .map_err(|err| log_call_err("compose_ui", map_lua_error(err)))?;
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
            .map_err(|err| {
                log_call_err("prompts.storyteller_craft_addendum", map_lua_error(err))
            })?;
        let storyteller_addendum = lua.from_value::<String>(storyteller_val).map_err(|err| {
            RoleplayLuaError::InvalidOutput(format!(
                "prompts.storyteller_craft_addendum returned invalid output: {err}"
            ))
        })?;

        let npc_fn = Self::lookup_table_fn(&table, "prompts", "npc_dialogue_craft_addendum")?;
        let npc_val = npc_fn.call::<Value>(lua_input.clone()).map_err(|err| {
            log_call_err("prompts.npc_dialogue_craft_addendum", map_lua_error(err))
        })?;
        let npc_dialogue_addendum = lua.from_value::<String>(npc_val).map_err(|err| {
            RoleplayLuaError::InvalidOutput(format!(
                "prompts.npc_dialogue_craft_addendum returned invalid output: {err}"
            ))
        })?;

        let plate_fn = Self::lookup_table_fn(&table, "prompts", "scene_plate_direction")?;
        let plate_val = plate_fn
            .call::<Value>(lua_input.clone())
            .map_err(|err| log_call_err("prompts.scene_plate_direction", map_lua_error(err)))?;
        let plate_raw = lua
            .from_value::<ScenePlateDirectionRaw>(plate_val)
            .map_err(|err| {
                RoleplayLuaError::InvalidOutput(format!(
                    "prompts.scene_plate_direction returned invalid output: {err}"
                ))
            })?;

        let escalation_fn =
            Self::lookup_table_fn(&table, "prompts", "exchange_escalation_directive")?;
        let escalation_val = escalation_fn.call::<Value>(lua_input).map_err(|err| {
            log_call_err("prompts.exchange_escalation_directive", map_lua_error(err))
        })?;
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
        let result = func
            .call::<Value>(lua_input)
            .map_err(|err| log_call_err("turn_policy.evaluate_turn_policy", map_lua_error(err)))?;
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
        let result = func
            .call::<Value>(())
            .map_err(|err| log_call_err("journal_policy.clue_policy", map_lua_error(err)))?;
        lua.from_value::<JournalPolicyOutput>(result)
            .map_err(|err| {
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

    fn lookup_optional_director_fn(
        &self,
        fn_name: &str,
    ) -> Result<Option<Function>, RoleplayLuaError> {
        match self.active.director.get::<Value>(fn_name) {
            Ok(Value::Function(func)) => Ok(Some(func)),
            Ok(Value::Nil) => Ok(None),
            Ok(other) => Err(RoleplayLuaError::MissingEntrypoint(format!(
                "director.{fn_name} must be a function, got {}",
                other.type_name()
            ))),
            Err(err) => Err(RoleplayLuaError::MissingEntrypoint(format!(
                "director.{fn_name} lookup failed: {err}"
            ))),
        }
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
        let result = func
            .call::<Value>(lua_input)
            .map_err(|err| log_call_err(fn_name, map_lua_error(err)))?;
        lua.from_value::<Out>(result).map_err(|err| {
            log_call_err(
                fn_name,
                RoleplayLuaError::InvalidOutput(format!(
                    "director.{fn_name} returned invalid output: {err}"
                )),
            )
        })
    }

    fn call_unary_or_default<In, Out>(
        &self,
        fn_name: &str,
        input: &In,
    ) -> Result<Out, RoleplayLuaError>
    where
        In: Serialize,
        Out: DeserializeOwned + Default,
    {
        let Some(func) = self.lookup_optional_director_fn(fn_name)? else {
            return Ok(Out::default());
        };
        self.active.vm.reset_budget();
        let lua = self.active.vm.lua();
        let lua_input = lua
            .to_value_with(input, LUA_SER_OPTIONS)
            .map_err(|err| RoleplayLuaError::Lua(format!("failed to encode input: {err}")))?;
        let result = func
            .call::<Value>(lua_input)
            .map_err(|err| log_call_err(fn_name, map_lua_error(err)))?;
        if result.is_nil() {
            return Ok(Out::default());
        }
        lua.from_value::<Out>(result).map_err(|err| {
            log_call_err(
                fn_name,
                RoleplayLuaError::InvalidOutput(format!(
                    "director.{fn_name} returned invalid output: {err}"
                )),
            )
        })
    }

    fn call_nullary_or_default<Out>(&self, fn_name: &str) -> Result<Out, RoleplayLuaError>
    where
        Out: DeserializeOwned + Default,
    {
        let Some(func) = self.lookup_optional_director_fn(fn_name)? else {
            return Ok(Out::default());
        };
        self.active.vm.reset_budget();
        let lua = self.active.vm.lua();
        let result = func
            .call::<Value>(())
            .map_err(|err| log_call_err(fn_name, map_lua_error(err)))?;
        if result.is_nil() {
            return Ok(Out::default());
        }
        lua.from_value::<Out>(result).map_err(|err| {
            log_call_err(
                fn_name,
                RoleplayLuaError::InvalidOutput(format!(
                    "director.{fn_name} returned invalid output: {err}"
                )),
            )
        })
    }
}

fn log_call_err(fn_name: &str, err: RoleplayLuaError) -> RoleplayLuaError {
    df_observe::record_audit_line(
        "ROLEPLAY",
        format!("lua_call_error fn={fn_name} error={err}"),
    );
    err
}

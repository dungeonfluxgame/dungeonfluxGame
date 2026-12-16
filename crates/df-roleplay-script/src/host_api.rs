//! Host capability API (`rp.*`) and validated command buffer (`rp.cmd.*`) exposed to sandboxed
//! roleplay Lua scripts during `director.handle_event(event)`.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use mlua::{Lua, LuaSerdeExt, SerializeOptions, Table, Value};

use crate::types::{
    BattleViewSpec, RoleplayActorView, RoleplayCommand, RoleplayHostSnapshot, RoleplayLuaError,
};

/// Maximum number of host commands a single Lua event dispatch may enqueue.
pub(crate) const MAX_COMMANDS_PER_DISPATCH: usize = 128;

const MAX_LOG_MESSAGE_BYTES: usize = 512;
const MAX_STRING_FIELD_BYTES: usize = 256;
const MAX_LIST_ITEMS: usize = 64;
const MAX_CLOCK_ADVANCE_MINUTES: u16 = 480;

/// Serialize Rust `Option::None` as Lua `nil` so scripts can branch naturally with `if x then`.
const LUA_SER_OPTIONS: SerializeOptions = SerializeOptions::new().serialize_none_to_null(false);

/// Installs the global `rp` table (read-only host queries + typed `rp.cmd.*` emitters) on `lua`
/// for the duration of a single `director.handle_event(event)` dispatch.
pub(crate) fn install_rp_api(
    lua: &Lua,
    snapshot: Arc<RoleplayHostSnapshot>,
    commands: Arc<Mutex<Vec<RoleplayCommand>>>,
) -> Result<(), RoleplayLuaError> {
    let rp = lua
        .create_table()
        .map_err(|err| RoleplayLuaError::Sandbox(format!("failed to create rp table: {err}")))?;

    install_query_api(lua, &rp, Arc::clone(&snapshot), Arc::clone(&commands))?;
    install_command_api(lua, &rp, commands)?;

    lua.globals()
        .set("rp", rp)
        .map_err(|err| RoleplayLuaError::Sandbox(format!("failed to install rp global: {err}")))?;
    Ok(())
}

/// Removes the transient `rp` global after a dispatch completes or fails.
pub(crate) fn uninstall_rp_api(lua: &Lua) {
    let _ = lua.globals().set("rp", Value::Nil);
}

fn install_query_api(
    lua: &Lua,
    rp: &Table,
    snapshot: Arc<RoleplayHostSnapshot>,
    commands: Arc<Mutex<Vec<RoleplayCommand>>>,
) -> Result<(), RoleplayLuaError> {
    let cached_pov_set: Arc<HashSet<String>> = Arc::new(
        snapshot
            .cached_povs
            .iter()
            .cloned()
            .collect::<HashSet<String>>(),
    );

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(move |lua, ()| lua.to_value_with(&snap.clock, LUA_SER_OPTIONS))
            .map_err(|err| sandbox_err("rp.clock", err))?;
        rp.set("clock", f)
            .map_err(|err| sandbox_err("rp.clock", err))?;
    }

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(move |lua, ()| {
                lua.to_value_with(&snap.current_location, LUA_SER_OPTIONS)
            })
            .map_err(|err| sandbox_err("rp.location", err))?;
        rp.set("location", f)
            .map_err(|err| sandbox_err("rp.location", err))?;
    }

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(move |lua, ()| lua.to_value_with(&snap.locations, LUA_SER_OPTIONS))
            .map_err(|err| sandbox_err("rp.locations", err))?;
        rp.set("locations", f)
            .map_err(|err| sandbox_err("rp.locations", err))?;
    }

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(move |lua, ()| lua.to_value_with(&snap.party, LUA_SER_OPTIONS))
            .map_err(|err| sandbox_err("rp.party", err))?;
        rp.set("party", f)
            .map_err(|err| sandbox_err("rp.party", err))?;
    }

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(move |lua, ()| lua.to_value_with(&snap.npcs, LUA_SER_OPTIONS))
            .map_err(|err| sandbox_err("rp.npcs", err))?;
        rp.set("npcs", f)
            .map_err(|err| sandbox_err("rp.npcs", err))?;
    }

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(
                move |lua, actor_key: String| match find_actor(&snap, &actor_key) {
                    Some(actor) => lua.to_value_with(actor, LUA_SER_OPTIONS),
                    None => Ok(Value::Nil),
                },
            )
            .map_err(|err| sandbox_err("rp.actor", err))?;
        rp.set("actor", f)
            .map_err(|err| sandbox_err("rp.actor", err))?;
    }

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(
                move |lua,
                      (actor_key, mood_key, speaking, beat): (
                    String,
                    Option<String>,
                    Option<bool>,
                    Option<i64>,
                )| {
                    let Some(actor) = find_actor(&snap, &actor_key) else {
                        return Ok(Value::Nil);
                    };
                    let beat_idx = beat
                        .and_then(|b| usize::try_from(b.max(0)).ok())
                        .unwrap_or(0);
                    let resolved = resolve_actor_pose(
                        actor,
                        mood_key.as_deref(),
                        speaking.unwrap_or(false),
                        beat_idx,
                    );
                    match resolved {
                        Some(path) => Ok(Value::String(lua.create_string(path)?)),
                        None => Ok(Value::Nil),
                    }
                },
            )
            .map_err(|err| sandbox_err("rp.pose", err))?;
        rp.set("pose", f)
            .map_err(|err| sandbox_err("rp.pose", err))?;
    }

    {
        let povs = Arc::clone(&cached_pov_set);
        let f = lua
            .create_function(
                move |_, (location_id, pov_id, lighting_band): (String, String, String)| {
                    let key = format!("{location_id}:{pov_id}:{lighting_band}");
                    Ok(povs.contains(&key))
                },
            )
            .map_err(|err| sandbox_err("rp.cached_pov", err))?;
        rp.set("cached_pov", f)
            .map_err(|err| sandbox_err("rp.cached_pov", err))?;
    }

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(move |_, ()| Ok(snap.configured_strategy.clone()))
            .map_err(|err| sandbox_err("rp.strategy_override", err))?;
        rp.set("strategy_override", f)
            .map_err(|err| sandbox_err("rp.strategy_override", err))?;
    }

    {
        let snap = Arc::clone(&snapshot);
        let f = lua
            .create_function(move |lua, ()| {
                let tbl = lua.create_table()?;
                tbl.set("turns_in_room", snap.turns_in_room)?;
                tbl.set("obstacle_checks", snap.obstacle_checks)?;
                tbl.set("obstacle_turns", snap.obstacle_turns)?;
                tbl.set("turns_since_world_move", snap.turns_since_world_move)?;
                tbl.set("turns_since_emotion_shift", snap.turns_since_emotion_shift)?;
                Ok(tbl)
            })
            .map_err(|err| sandbox_err("rp.pacing_state", err))?;
        rp.set("pacing_state", f)
            .map_err(|err| sandbox_err("rp.pacing_state", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, (level, msg): (String, String)| {
                let level = normalize_log_level(&level);
                let message = truncate_utf8(msg.trim(), MAX_LOG_MESSAGE_BYTES);
                df_observe::record_audit_line(
                    "ROLEPLAY",
                    format!("lua_script_log level={level} msg={message}"),
                );
                push_command(&cmds, RoleplayCommand::Log { level, message })
            })
            .map_err(|err| sandbox_err("rp.log", err))?;
        rp.set("log", f).map_err(|err| sandbox_err("rp.log", err))?;
    }

    Ok(())
}

fn install_command_api(
    lua: &Lua,
    rp: &Table,
    commands: Arc<Mutex<Vec<RoleplayCommand>>>,
) -> Result<(), RoleplayLuaError> {
    let cmd = lua
        .create_table()
        .map_err(|err| sandbox_err("rp.cmd", err))?;

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let actor_key = required_string(&tbl, "actor_key", MAX_STRING_FIELD_BYTES)?;
                let display_name = optional_string(&tbl, "display_name", MAX_STRING_FIELD_BYTES)?
                    .unwrap_or_else(|| actor_key.clone());
                let picture = optional_string(&tbl, "picture", MAX_STRING_FIELD_BYTES)?;
                let mood = optional_string(&tbl, "mood", MAX_STRING_FIELD_BYTES)?
                    .unwrap_or_else(|| "neutral".to_owned());
                let speaking = tbl.get::<Option<bool>>("speaking")?.unwrap_or(false);
                let facing = normalize_facing(
                    optional_string(&tbl, "facing", 16)?
                        .as_deref()
                        .unwrap_or("right"),
                );
                let x_percent = clamped_f32(&tbl, "x_percent", 50.0, 0.0, 100.0)?;
                let y_percent = clamped_f32(&tbl, "y_percent", 80.0, 0.0, 100.0)?;
                let scale = clamped_f32(&tbl, "scale", 1.0, 0.1, 3.0)?;
                let z_index = clamped_u16(&tbl, "z_index", 1, 0, 1000)?;
                let layer = match optional_string(&tbl, "layer", 16)?.as_deref() {
                    Some(raw) if raw.eq_ignore_ascii_case("background") => "background".to_owned(),
                    _ => "foreground".to_owned(),
                };

                push_command(
                    &cmds,
                    RoleplayCommand::StageFigure {
                        actor_key,
                        display_name,
                        picture,
                        mood,
                        speaking,
                        facing,
                        x_percent,
                        y_percent,
                        scale,
                        z_index,
                        layer,
                    },
                )
            })
            .map_err(|err| sandbox_err("rp.cmd.stage_figure", err))?;
        cmd.set("stage_figure", f)
            .map_err(|err| sandbox_err("rp.cmd.stage_figure", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, list: Option<Table>| {
                let keep_actor_keys = match list {
                    None => Vec::new(),
                    Some(tbl) => {
                        if tbl.raw_len() == 0 {
                            match tbl.get::<Option<Table>>("keep_actor_keys")? {
                                Some(inner) => read_string_list(
                                    &inner,
                                    MAX_LIST_ITEMS,
                                    MAX_STRING_FIELD_BYTES,
                                )?,
                                None => Vec::new(),
                            }
                        } else {
                            read_string_list(&tbl, MAX_LIST_ITEMS, MAX_STRING_FIELD_BYTES)?
                        }
                    }
                };
                push_command(
                    &cmds,
                    RoleplayCommand::ClearStaleFigures { keep_actor_keys },
                )
            })
            .map_err(|err| sandbox_err("rp.cmd.clear_stale_figures", err))?;
        cmd.set("clear_stale_figures", f)
            .map_err(|err| sandbox_err("rp.cmd.clear_stale_figures", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let location_id = required_string(&tbl, "location_id", MAX_STRING_FIELD_BYTES)?;
                let pov_id = optional_string(&tbl, "pov_id", MAX_STRING_FIELD_BYTES)?
                    .unwrap_or_else(|| "default".to_owned());
                let lighting_band = optional_string(&tbl, "lighting_band", MAX_STRING_FIELD_BYTES)?
                    .unwrap_or_else(|| "day".to_owned());
                let render_if_missing = tbl
                    .get::<Option<bool>>("render_if_missing")?
                    .unwrap_or(false);
                let strategy = optional_string(&tbl, "strategy", MAX_STRING_FIELD_BYTES)?
                    .unwrap_or_else(|| "storybook_stage".to_owned());

                push_command(
                    &cmds,
                    RoleplayCommand::SetBackdrop {
                        location_id,
                        pov_id,
                        lighting_band,
                        render_if_missing,
                        strategy,
                    },
                )
            })
            .map_err(|err| sandbox_err("rp.cmd.set_backdrop", err))?;
        cmd.set("set_backdrop", f)
            .map_err(|err| sandbox_err("rp.cmd.set_backdrop", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let locations = optional_string_list(&tbl, "locations")?;
                let actors = optional_string_list(&tbl, "actors")?;
                let bosses = optional_string_list(&tbl, "bosses")?;
                push_command(
                    &cmds,
                    RoleplayCommand::Prewarm {
                        locations,
                        actors,
                        bosses,
                    },
                )
            })
            .map_err(|err| sandbox_err("rp.cmd.prewarm", err))?;
        cmd.set("prewarm", f)
            .map_err(|err| sandbox_err("rp.cmd.prewarm", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, minutes: f64| {
                let clamped = if !minutes.is_finite() || minutes <= 0.0 {
                    0
                } else {
                    let rounded = minutes.round() as u64;
                    rounded.min(u64::from(MAX_CLOCK_ADVANCE_MINUTES)) as u16
                };
                push_command(&cmds, RoleplayCommand::AdvanceClock { minutes: clamped })
            })
            .map_err(|err| sandbox_err("rp.cmd.advance_clock", err))?;
        cmd.set("advance_clock", f)
            .map_err(|err| sandbox_err("rp.cmd.advance_clock", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let actor_key = required_string(&tbl, "actor_key", MAX_STRING_FIELD_BYTES)?;
                let emotion = required_string(&tbl, "emotion", MAX_STRING_FIELD_BYTES)?;
                let reason =
                    optional_string(&tbl, "reason", MAX_STRING_FIELD_BYTES)?.unwrap_or_default();
                push_command(
                    &cmds,
                    RoleplayCommand::SetEmotion {
                        actor_key,
                        emotion,
                        reason,
                    },
                )
            })
            .map_err(|err| sandbox_err("rp.cmd.set_emotion", err))?;
        cmd.set("set_emotion", f)
            .map_err(|err| sandbox_err("rp.cmd.set_emotion", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let force_obstacle_resolution = tbl
                    .get::<Option<bool>>("force_obstacle_resolution")?
                    .unwrap_or(false);
                let inject_world_move = tbl
                    .get::<Option<bool>>("inject_world_move")?
                    .unwrap_or(false);
                let settle_emotions = tbl.get::<Option<bool>>("settle_emotions")?.unwrap_or(false);
                push_command(
                    &cmds,
                    RoleplayCommand::EmitPacing {
                        force_obstacle_resolution,
                        inject_world_move,
                        settle_emotions,
                    },
                )
            })
            .map_err(|err| sandbox_err("rp.cmd.emit_pacing", err))?;
        cmd.set("emit_pacing", f)
            .map_err(|err| sandbox_err("rp.cmd.emit_pacing", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let intensity_hint =
                    optional_string(&tbl, "intensity_hint", MAX_STRING_FIELD_BYTES)?;
                let lighting_hint = optional_string(&tbl, "lighting_hint", MAX_STRING_FIELD_BYTES)?;
                let note = optional_string(&tbl, "note", MAX_LOG_MESSAGE_BYTES)?;
                push_command(
                    &cmds,
                    RoleplayCommand::CueTempo {
                        intensity_hint,
                        lighting_hint,
                        note,
                    },
                )
            })
            .map_err(|err| sandbox_err("rp.cmd.cue_tempo", err))?;
        cmd.set("cue_tempo", f)
            .map_err(|err| sandbox_err("rp.cmd.cue_tempo", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let spec = read_battle_view_spec(&tbl)?;
                push_command(&cmds, RoleplayCommand::SpawnBattleView(spec))
            })
            .map_err(|err| sandbox_err("rp.cmd.spawn_battle_view", err))?;
        cmd.set("spawn_battle_view", f)
            .map_err(|err| sandbox_err("rp.cmd.spawn_battle_view", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let to = match optional_string(&tbl, "to", 32)?
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("tabletop") => "tabletop".to_owned(),
                    _ => "battle".to_owned(),
                };
                let spec = read_battle_view_spec(&tbl)?;
                push_command(&cmds, RoleplayCommand::TransitionBattleView { to, spec })
            })
            .map_err(|err| sandbox_err("rp.cmd.transition_battle_view", err))?;
        cmd.set("transition_battle_view", f)
            .map_err(|err| sandbox_err("rp.cmd.transition_battle_view", err))?;
    }

    {
        let cmds = Arc::clone(&commands);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let spec = read_battle_view_spec(&tbl)?;
                push_command(&cmds, RoleplayCommand::ConfigureBattleView(spec))
            })
            .map_err(|err| sandbox_err("rp.cmd.configure_battle_view", err))?;
        cmd.set("configure_battle_view", f)
            .map_err(|err| sandbox_err("rp.cmd.configure_battle_view", err))?;
    }

    rp.set("cmd", cmd)
        .map_err(|err| sandbox_err("rp.cmd", err))?;
    Ok(())
}

fn read_battle_view_spec(tbl: &Table) -> mlua::Result<BattleViewSpec> {
    let defaults = BattleViewSpec::default();
    let level = optional_string(tbl, "level", MAX_STRING_FIELD_BYTES)?.unwrap_or(defaults.level);
    let title = optional_string(tbl, "title", MAX_STRING_FIELD_BYTES)?.unwrap_or(defaults.title);
    let replay_id = match tbl.get::<Value>("replay_id")? {
        Value::Nil | Value::Boolean(false) => None,
        Value::String(s) => {
            let trimmed = s.to_str()?.trim().to_owned();
            (!trimmed.is_empty()).then(|| truncate_utf8(&trimmed, MAX_STRING_FIELD_BYTES))
        }
        _ => defaults.replay_id,
    };
    let preset = optional_string(tbl, "preset", MAX_STRING_FIELD_BYTES)?.unwrap_or(defaults.preset);
    let actor_id = optional_string(tbl, "actor_id", MAX_STRING_FIELD_BYTES)?;
    let encounter_id = optional_string(tbl, "encounter_id", MAX_STRING_FIELD_BYTES)?;
    let fixture =
        optional_string(tbl, "fixture", MAX_STRING_FIELD_BYTES)?.unwrap_or(defaults.fixture);
    let dev_tools = tbl
        .get::<Option<bool>>("dev_tools")?
        .unwrap_or(defaults.dev_tools);
    let paused = tbl.get::<Option<bool>>("paused")?;
    let seek_step = tbl
        .get::<Option<i64>>("seek_step")?
        .and_then(|v| u32::try_from(v).ok());
    let review_only = tbl.get::<Option<bool>>("review_only")?.unwrap_or(false);
    let resume_live = tbl
        .get::<Option<bool>>("resume_live")?
        .unwrap_or(!review_only && paused != Some(true));
    let round_cap = tbl
        .get::<Option<i64>>("round_cap")?
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v >= 1);
    let transition_style = match optional_string(tbl, "transition_style", 16)?
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("cut") => "cut".to_owned(),
        Some("wipe") => "wipe".to_owned(),
        _ => "fade".to_owned(),
    };
    let transition_ms = tbl
        .get::<Option<i64>>("transition_ms")?
        .and_then(|v| u64::try_from(v.clamp(0, 10_000)).ok())
        .unwrap_or(defaults.transition_ms);
    let aspect_16_9 = tbl.get::<Option<bool>>("aspect_16_9")?;
    let resolution = optional_string(tbl, "resolution", 16)?;

    Ok(BattleViewSpec {
        level,
        title,
        replay_id,
        preset,
        actor_id,
        encounter_id,
        fixture,
        dev_tools,
        paused,
        seek_step,
        resume_live,
        review_only,
        round_cap,
        transition_style,
        transition_ms,
        aspect_16_9,
        resolution,
    })
}

fn find_actor<'a>(
    snapshot: &'a RoleplayHostSnapshot,
    actor_key: &str,
) -> Option<&'a RoleplayActorView> {
    snapshot
        .party
        .iter()
        .chain(snapshot.npcs.iter())
        .find(|actor| actor.actor_key == actor_key)
}

fn resolve_actor_pose<'a>(
    actor: &'a RoleplayActorView,
    mood_key: Option<&str>,
    speaking: bool,
    beat: usize,
) -> Option<&'a str> {
    if speaking
        && let Some(frames) = actor.pose_map.get("talking")
        && let Some(frame) = pick_frame(frames, beat)
    {
        return Some(frame);
    }

    if let Some(mood) = mood_key.map(str::trim).filter(|m| !m.is_empty())
        && let Some(frames) = actor.pose_map.get(mood)
        && let Some(frame) = pick_frame(frames, beat)
    {
        return Some(frame);
    }

    actor
        .fallback_picture
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

fn pick_frame(frames: &[String], beat: usize) -> Option<&str> {
    if frames.is_empty() {
        return None;
    }
    frames
        .get(beat % frames.len())
        .map(String::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

fn push_command(
    commands: &Arc<Mutex<Vec<RoleplayCommand>>>,
    command: RoleplayCommand,
) -> mlua::Result<()> {
    let mut guard = commands
        .lock()
        .map_err(|_| mlua::Error::runtime("roleplay command buffer lock poisoned"))?;
    if guard.len() >= MAX_COMMANDS_PER_DISPATCH {
        return Err(mlua::Error::runtime(format!(
            "roleplay command limit exceeded ({MAX_COMMANDS_PER_DISPATCH})"
        )));
    }
    guard.push(command);
    Ok(())
}

fn required_string(table: &Table, field: &str, max_bytes: usize) -> mlua::Result<String> {
    optional_string(table, field, max_bytes)?.ok_or_else(|| {
        mlua::Error::runtime(format!("rp.cmd requires non-empty string field '{field}'"))
    })
}

fn optional_string(table: &Table, field: &str, max_bytes: usize) -> mlua::Result<Option<String>> {
    let raw = table.get::<Option<String>>(field)?;
    Ok(raw.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(truncate_utf8(trimmed, max_bytes))
        }
    }))
}

fn optional_string_list(table: &Table, field: &str) -> mlua::Result<Vec<String>> {
    match table.get::<Option<Table>>(field)? {
        Some(list) => read_string_list(&list, MAX_LIST_ITEMS, MAX_STRING_FIELD_BYTES),
        None => Ok(Vec::new()),
    }
}

fn read_string_list(
    table: &Table,
    max_items: usize,
    max_bytes: usize,
) -> mlua::Result<Vec<String>> {
    let mut out = Vec::new();
    for item in table.sequence_values::<String>() {
        if out.len() >= max_items {
            break;
        }
        let raw = item?;
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            out.push(truncate_utf8(trimmed, max_bytes));
        }
    }
    Ok(out)
}

fn clamped_f32(table: &Table, field: &str, default: f32, min: f32, max: f32) -> mlua::Result<f32> {
    let value = table
        .get::<Option<f64>>(field)?
        .filter(|v| v.is_finite())
        .map(|v| v as f32)
        .unwrap_or(default);
    Ok(value.clamp(min, max))
}

fn clamped_u16(table: &Table, field: &str, default: u16, min: u16, max: u16) -> mlua::Result<u16> {
    let value = table
        .get::<Option<f64>>(field)?
        .filter(|v| v.is_finite())
        .map(|v| {
            if v <= f64::from(min) {
                min
            } else if v >= f64::from(max) {
                max
            } else {
                v.round() as u16
            }
        })
        .unwrap_or(default);
    Ok(value.clamp(min, max))
}

fn normalize_facing(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" => "left".to_owned(),
        "center" => "center".to_owned(),
        _ => "right".to_owned(),
    }
}

fn normalize_log_level(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "trace" => "trace".to_owned(),
        "debug" => "debug".to_owned(),
        "warn" | "warning" => "warn".to_owned(),
        "error" => "error".to_owned(),
        _ => "info".to_owned(),
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}

fn sandbox_err(name: &str, err: mlua::Error) -> RoleplayLuaError {
    RoleplayLuaError::Sandbox(format!("failed to install {name}: {err}"))
}

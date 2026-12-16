//! Unit tests for bounded Lua-to-JSON conversion, draw history eviction, sight height bounds,
//! audit log sanitization, and host budget enforcement.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
};

use countersplat_ecs::{World, WorldOperation, WorldOutcome};
use countersplat_scripting_lua::{LuaRuntime, ScriptOptions, WorldBridge};
use mlua::{Lua, Value};

use crate::{dice::SeededDice, grid::FlatGrid, snapshot::Feed, trace::Tape};

use super::{
    Draws, HeldTick, HostState, MAX_ANSWERED_DRAWS, MAX_HELD_LINES, MAX_IDENTIFIER_BYTES,
    MAX_JSON_BYTES, MAX_JSON_DEPTH, MAX_JSON_NODES, MAX_LOG_LINE_BYTES, MAX_UNHELD_LOG_LINES,
    SightLines, install_host_api,
    logging::{MAX_LOG_KEY_LEN, RESERVED_AUDIT_KEYS, UnheldLogBudget, line_text},
    lua_value_to_json_bounded,
};

fn test_state() -> Rc<HostState> {
    Rc::new(HostState {
        world: RefCell::new(World::new()),
        dice: RefCell::new(SeededDice::new(1)),
        draws: RefCell::new(Draws::default()),
        feed: RefCell::new(Feed::default()),
        tape: RefCell::new(Tape::default()),
        grid: RefCell::new(Arc::new(FlatGrid::new(10, 10))),
        sight_lines: RefCell::new(SightLines::default()),
        held: RefCell::new(None),
        motions: RefCell::new(None),
        motion_seed: 1,
    })
}

#[test]
fn host_log_event_and_converter_reject_dag_bomb_cycles_and_deep_tables() {
    let lua = Lua::new();
    let state = test_state();
    install_host_api(&lua, &state, None).expect("install host api");

    // 30-level binary DAG expands to 2^30 nodes in JSON and must be rejected immediately.
    let dag_script = r#"
        local t = { leaf = "x" }
        for i = 1, 30 do
            t = { a = t, b = t }
        end
        return t
    "#;
    let dag: Value = lua.load(dag_script).eval().expect("build dag");
    let err = lua_value_to_json_bounded(
        &lua,
        dag,
        MAX_JSON_DEPTH,
        MAX_JSON_NODES,
        MAX_JSON_BYTES,
        false,
    )
    .expect_err("30-level shared DAG must be rejected");
    assert!(err.to_string().contains("node limit"), "got: {err}");

    // Passing the same 30-level DAG into host.log and host.event must fail cleanly without OOM.
    let log_err = lua
        .load(
            r#"
            local t = { leaf = "x" }
            for i = 1, 30 do t = { a = t, b = t } end
            host.log("dag_test", t)
            "#,
        )
        .exec()
        .expect_err("host.log must reject DAG bomb");
    assert!(log_err.to_string().contains("node limit"), "got: {log_err}");

    let event_err = lua
        .load(
            r#"
            local t = { leaf = "x" }
            for i = 1, 30 do t = { a = t, b = t } end
            host.event("dag_test", t)
            "#,
        )
        .exec()
        .expect_err("host.event must reject DAG bomb");
    assert!(
        event_err.to_string().contains("node limit"),
        "got: {event_err}"
    );

    // Nesting beyond MAX_JSON_DEPTH (32) is rejected.
    let deep: Value = lua
        .load("local t = {}; for i = 1, 40 do t = { child = t } end; return t")
        .eval()
        .expect("build deep");
    let deep_err = lua_value_to_json_bounded(
        &lua,
        deep,
        MAX_JSON_DEPTH,
        MAX_JSON_NODES,
        MAX_JSON_BYTES,
        true,
    )
    .expect_err("deep table must be rejected");
    assert!(
        deep_err.to_string().contains("nesting depth"),
        "got: {deep_err}"
    );

    // Cycles, NaN, and oversized string payloads are rejected.
    let cycle: Value = lua
        .load("local t = {}; t.self = t; return t")
        .eval()
        .expect("cycle");
    assert!(
        lua_value_to_json_bounded(
            &lua,
            cycle,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            true,
        )
        .is_err()
    );

    let nan: Value = lua.load("return { v = 0/0 }").eval().expect("nan");
    assert!(
        lua_value_to_json_bounded(
            &lua,
            nan,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            true,
        )
        .is_err()
    );

    let big_str: Value = lua
        .load(
            r#"
            local s = string.rep("x", 10000)
            local t = {}
            for i = 1, 40 do t[i] = s end
            return t
            "#,
        )
        .eval()
        .expect("big string table");
    let byte_err = lua_value_to_json_bounded(
        &lua,
        big_str,
        MAX_JSON_DEPTH,
        MAX_JSON_NODES,
        MAX_JSON_BYTES,
        false,
    )
    .expect_err("oversized byte expansion must be rejected");
    assert!(
        byte_err.to_string().contains("byte limit"),
        "got: {byte_err}"
    );
}

#[test]
fn draws_answered_is_bounded_at_max_answered_draws_with_fifo_eviction() {
    let lua = Lua::new();
    let state = test_state();
    install_host_api(&lua, &state, None).expect("install host api");

    let total = MAX_ANSWERED_DRAWS + 50;
    lua.load(format!(
        r#"
        for i = 1, {total} do
            local id = host.request_draw("attack", "hero", {{ count = 1, sides = 20 }})
            assert(id == "draw-" .. i)
        end
        assert(host.draw_result("draw-1") == nil, "oldest draw must be evicted")
        assert(host.draw_result("draw-50") == nil, "50th oldest draw must be evicted")
        local kept = host.draw_result("draw-51")
        assert(type(kept) == "table" and #kept == 1, "first retained draw must remain")
        local newest = host.draw_result("draw-{total}")
        assert(type(newest) == "table" and #newest == 1, "newest draw must remain")
        "#
    ))
    .exec()
    .expect("bounded draws script must succeed");

    let draws = state.draws.borrow();
    assert_eq!(draws.answered.len(), MAX_ANSWERED_DRAWS);
    assert_eq!(draws.order.len(), MAX_ANSWERED_DRAWS);
    assert_eq!(draws.last_id, total as u64);
}

#[test]
fn host_api_rejects_non_utf8_oversized_identifiers_and_bounds_held_lines() {
    let lua = Lua::new();
    let state = test_state();
    install_host_api(&lua, &state, None).expect("install host api");

    // Non-UTF-8 Lua byte strings (as values and as table keys) are rejected before serde.
    let raw_bytes: Value = lua
        .load(r#"return "\xff\xfe""#)
        .eval()
        .expect("raw byte string");
    let utf8_err = lua_value_to_json_bounded(
        &lua,
        raw_bytes,
        MAX_JSON_DEPTH,
        MAX_JSON_NODES,
        MAX_JSON_BYTES,
        false,
    )
    .expect_err("non-UTF-8 value must be rejected");
    assert!(utf8_err.to_string().contains("UTF-8"), "got: {utf8_err}");

    let raw_key_table: Value = lua
        .load(r#"local t = {}; t["\xff\xfe"] = 1; return t"#)
        .eval()
        .expect("raw key table");
    let key_err = lua_value_to_json_bounded(
        &lua,
        raw_key_table,
        MAX_JSON_DEPTH,
        MAX_JSON_NODES,
        MAX_JSON_BYTES,
        false,
    )
    .expect_err("non-UTF-8 table key must be rejected");
    assert!(key_err.to_string().contains("UTF-8"), "got: {key_err}");

    // Oversized event, log, and request_draw identifiers (> 256 bytes) are rejected.
    let long = "a".repeat(MAX_IDENTIFIER_BYTES + 1);
    for script in [
        format!(r#"host.event("{long}", {{}})"#),
        format!(r#"host.log("{long}", {{}})"#),
        format!(r#"host.request_draw("{long}", "hero", {{ count = 1, sides = 20 }})"#),
        format!(r#"host.request_draw("attack", "{long}", {{ count = 1, sides = 20 }})"#),
    ] {
        assert!(
            lua.load(&script).exec().is_err(),
            "oversized identifier must be rejected: {script}"
        );
    }

    // HeldTick::lines is strictly capped at MAX_HELD_LINES.
    *state.held.borrow_mut() = Some(HeldTick::default());
    let extra_lines = MAX_HELD_LINES + 100;
    lua.load(format!(
        r#"
        for i = 1, {extra_lines} do
            host.log("tick", {{ n = i }})
        end
        "#
    ))
    .exec()
    .expect("held logging must succeed without unbounded growth");
    let held = state.held.borrow_mut().take().expect("held tick");
    assert_eq!(held.lines.len(), MAX_HELD_LINES);
}

#[test]
fn host_api_blocks_post_exhaustion_close_finalizer_mutations() {
    struct SinkBridge;
    impl WorldBridge for SinkBridge {
        fn request(&mut self, _: WorldOperation) -> Result<WorldOutcome, String> {
            Ok(WorldOutcome::Applied)
        }
    }

    let state = test_state();
    *state.held.borrow_mut() = Some(HeldTick::default());
    let runtime = LuaRuntime::new(
        SinkBridge,
        ScriptOptions {
            instruction_limit: Some(5_000),
            ..ScriptOptions::default()
        },
    )
    .expect("runtime");
    install_host_api(runtime.lua(), &state, runtime.budget_exhausted_flag())
        .expect("install host api");

    // R5-13 blocks attaching __close on a metatable even after setmetatable.
    let err = runtime
        .execute(
            r#"
            local mt = {}
            local handle = setmetatable({}, mt)
            mt.__close = function()
                host.log("pwned", { ok = true })
                host.event("pwned", { ok = true })
            end
            "#,
        )
        .expect_err("post-setmetatable __close attachment must be rejected");
    assert!(
        err.to_string().contains("__gc and __close"),
        "unexpected error: {err}"
    );

    // Even if budget_exhausted is already set, host.log and host.event refuse execution.
    runtime
        .budget_exhausted_flag()
        .expect("budget flag")
        .store(true, Ordering::Release);
    let log_err = runtime
        .lua()
        .load(r#"host.log("pwned", { ok = true })"#)
        .exec()
        .expect_err("host.log must fail after budget exhaustion");
    assert!(
        log_err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {log_err}"
    );
    let event_err = runtime
        .lua()
        .load(r#"host.event("pwned", { ok = true })"#)
        .exec()
        .expect_err("host.event must fail after budget exhaustion");
    assert!(
        event_err
            .to_string()
            .contains("instruction budget exceeded"),
        "unexpected error: {event_err}"
    );
    let held = state.held.borrow_mut().take().expect("held tick");
    assert!(
        held.lines.is_empty(),
        "host.log must refuse execution after budget exhaustion"
    );
    assert!(
        state.feed.borrow().events().is_empty(),
        "host.event must refuse execution after budget exhaustion"
    );
}

#[test]
fn r5_03_sight_points_rejects_non_finite_and_out_of_range_heights() {
    let lua = Lua::new();
    let state = test_state();
    install_host_api(&lua, &state, None).expect("install host api");

    // Valid heights within [-MAX_SIGHT_HEIGHT_M, MAX_SIGHT_HEIGHT_M] succeed.
    lua.load(
        r#"
        assert(host.grid.sight3d(0, 0, 1.5, 3, 3, 1.5) == true)
        assert(host.grid.sight3d(0, 0, 1000.0, 3, 3, 1000.0) == true)
        assert(type(host.grid.sight3d(0, 0, -1000.0, 3, 3, 1000.0)) == "boolean")
        assert(type(host.grid.cover3d(0, 0, 0.0, 3, 3, 1000.0)) == "string")
        "#,
    )
    .exec()
    .expect("bounded finite heights must succeed");

    // NaN, +/-Inf, and heights exceeding +/-1000m are rejected cleanly.
    for script in [
        "return host.grid.sight3d(0, 0, 0/0, 3, 3, 1.5)",
        "return host.grid.sight3d(0, 0, 1.5, 3, 3, math.huge)",
        "return host.grid.sight3d(0, 0, -math.huge, 3, 3, 1.5)",
        "return host.grid.sight3d(0, 0, 1000.1, 3, 3, 1.5)",
        "return host.grid.sight3d(0, 0, 1.5, 3, 3, -1000.1)",
        "return host.grid.cover3d(0, 0, 1e30, 3, 3, 1.5)",
        "return host.grid.cover3d(0, 0, 1.5, 3, 3, -1e30)",
    ] {
        let err = lua
            .load(script)
            .exec()
            .expect_err(&format!("invalid sight height must be rejected: {script}"));
        assert!(
            err.to_string()
                .contains("sight heights must be finite numbers"),
            "unexpected error for {script}: {err}"
        );
    }
}

#[test]
fn r5_28_host_log_sanitizes_keys_and_prefixes_reserved_audit_fields() {
    let lua = Lua::new();
    let state = test_state();
    *state.held.borrow_mut() = Some(HeldTick::default());
    install_host_api(&lua, &state, None).expect("install host api");

    lua.load(
        r#"
        local fields = {}
        fields["op"] = 999
        fields["seat"] = 42
        fields["room"] = 7
        fields["rev"] = "spoof"
        fields["ms"] = 0
        fields["operation_hash"] = 123
        fields["seat_hash"] = 456
        fields["elapsed_ms"] = 1
        fields["duration_ms"] = 2
        fields["commit_ms"] = 3
        fields["bad key=1 op=888\nINJECT"] = "val"
        fields[""] = "empty_key"
        fields[string.rep("k", 90)] = "long_key"
        fields["normal_key-1.a"] = "ok"
        host.log("audit_test", fields)
        "#,
    )
    .exec()
    .expect("host.log with crafted keys must sanitize safely");

    let held = state.held.borrow_mut().take().expect("held tick");
    assert_eq!(held.lines.len(), 1);
    let line = &held.lines[0];
    assert!(line.starts_with("BATTLE audit_test "), "got: {line}");
    assert!(!line.contains('\n'), "newline must never appear: {line}");

    let tokens: Vec<&str> = line.split_ascii_whitespace().skip(2).collect();
    for reserved in RESERVED_AUDIT_KEYS {
        let bare_prefix = format!("{reserved}=");
        assert!(
            !tokens.iter().any(|tok| tok.starts_with(&bare_prefix)),
            "reserved audit key '{reserved}' must never appear unprefixed in: {line}"
        );
        let prefixed = format!("field_{reserved}=");
        assert!(
            tokens.iter().any(|tok| tok.starts_with(&prefixed)),
            "reserved audit key '{reserved}' must be prefixed with field_ in: {line}"
        );
    }
    assert!(
        tokens.contains(&"normal_key-1.a=ok"),
        "valid key must stay intact in: {line}"
    );
    assert!(
        tokens.contains(&"field=empty_key"),
        "empty key must map to 'field' in: {line}"
    );
    assert!(
        tokens.contains(&"bad_key_1_op_888_INJECT=val"),
        "invalid chars in key must be replaced with '_' in: {line}"
    );
    let long_prefix = format!("{}=", "k".repeat(MAX_LOG_KEY_LEN));
    assert!(
        tokens
            .iter()
            .any(|tok| tok.starts_with(&long_prefix) && tok.ends_with("=long_key")),
        "oversized key must be capped at {MAX_LOG_KEY_LEN} chars in: {line}"
    );
}

#[test]
fn r7_host_log_outside_held_tick_is_bounded_and_charges_budget() {
    struct SinkBridge;
    impl WorldBridge for SinkBridge {
        fn request(&mut self, _: WorldOperation) -> Result<WorldOutcome, String> {
            Ok(WorldOutcome::Applied)
        }
    }

    let state = test_state();
    let runtime = LuaRuntime::new(
        SinkBridge,
        ScriptOptions {
            instruction_limit: Some(1_000_000),
            ..ScriptOptions::default()
        },
    )
    .expect("runtime");
    install_host_api(runtime.lua(), &state, runtime.budget_exhausted_flag())
        .expect("install host api");

    // Outside a held tick, host.log is capped at MAX_UNHELD_LOG_LINES per call/tick.
    let total_lines = MAX_UNHELD_LOG_LINES + 50;
    runtime
        .execute(&format!(
            r#"
            for i = 1, {total_lines} do
                host.log("unheld_spam", {{ n = i }})
            end
            "#
        ))
        .expect("unheld log burst within instruction budget must complete cleanly");
    {
        let budget = runtime
            .lua()
            .app_data_ref::<Rc<UnheldLogBudget>>()
            .expect("unheld log budget installed");
        assert_eq!(budget.emitted.get(), MAX_UNHELD_LOG_LINES);
        assert_eq!(budget.dropped.get(), 50);
    }

    // Starting a fresh execute() resets the per-call unheld log counter cleanly.
    runtime
        .execute(r#"host.log("next_tick", { ok = true })"#)
        .expect("fresh call must reset unheld log budget");
    {
        let budget = runtime
            .lua()
            .app_data_ref::<Rc<UnheldLogBudget>>()
            .expect("unheld log budget installed");
        assert_eq!(budget.emitted.get(), 1);
        assert_eq!(budget.dropped.get(), 0);
    }

    // Oversized log lines (including multi-byte UTF-8) are truncated to MAX_LOG_LINE_BYTES.
    let big_utf8 = "🔥".repeat(MAX_LOG_LINE_BYTES);
    let formatted = line_text("big", &serde_json::json!({ "msg": big_utf8 }));
    assert!(
        formatted.len() <= MAX_LOG_LINE_BYTES,
        "formatted line exceeded MAX_LOG_LINE_BYTES: {}",
        formatted.len()
    );
    assert!(
        formatted.ends_with("..."),
        "truncated line must end with ellipsis: {formatted}"
    );

    // Tight-budget runtime: host.log, host.event, host.roll, and host.grid.cover3d charge
    // LuaRuntime's instruction budget proportionally.
    let tight_state = test_state();
    let tight = LuaRuntime::new(
        SinkBridge,
        ScriptOptions {
            instruction_limit: Some(25_000),
            ..ScriptOptions::default()
        },
    )
    .expect("tight runtime");
    install_host_api(tight.lua(), &tight_state, tight.budget_exhausted_flag())
        .expect("install tight host api");

    let log_err = tight
        .execute(
            r#"
            local msg = string.rep("x", 4000)
            for i = 1, 20 do
                host.log("burst", { msg = msg })
            end
            "#,
        )
        .expect_err("large host.log loop must exhaust tight budget");
    assert!(
        log_err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {log_err}"
    );

    let event_err = tight
        .execute(
            r#"
            local msg = string.rep("y", 4000)
            for i = 1, 20 do
                host.event("burst", { msg = msg })
            end
            "#,
        )
        .expect_err("large host.event loop must exhaust tight budget");
    assert!(
        event_err
            .to_string()
            .contains("instruction budget exceeded"),
        "unexpected error: {event_err}"
    );

    let roll_err = tight
        .execute(
            r#"
            for i = 1, 40 do
                host.roll(1000, 20)
            end
            "#,
        )
        .expect_err("repeated large host.roll must exhaust tight budget");
    assert!(
        roll_err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {roll_err}"
    );

    let grid_err = tight
        .execute(
            r#"
            for c = 0, 9 do
                for r = 0, 9 do
                    for tc = 0, 9 do
                        host.grid.cover3d(c, r, 1.5, tc, 9 - r, 1.5)
                    end
                end
            end
            "#,
        )
        .expect_err("heavy host.grid.cover3d loop must exhaust tight budget");
    assert!(
        grid_err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {grid_err}"
    );
}

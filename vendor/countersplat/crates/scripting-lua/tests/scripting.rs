use countersplat_ecs::{Entity, World, WorldOperation, WorldOutcome, WorldReply};
use countersplat_scripting_lua::{
    ChannelBridge, LuaRuntime, ScriptOptions, ScriptWorker, WorldBridge, WorldRequest,
};
use serde_json::json;
use std::{
    str::FromStr,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

struct NoWorld;
impl WorldBridge for NoWorld {
    fn request(&mut self, _: WorldOperation) -> Result<WorldOutcome, String> {
        Err("no ECS available".into())
    }
}

fn finish<T>(reply: countersplat_scripting_lua::ScriptReply<T>) -> T {
    reply
        .recv_timeout(Duration::from_secs(5))
        .expect("script worker did not reply")
        .expect("script failed")
}

#[test]
fn scripting_worker_operates_on_a_separate_ecs_owner() {
    let (sender, receiver) = mpsc::sync_channel::<WorldRequest>(16);
    let ecs = thread::spawn(move || {
        let mut world = World::new();
        world.register_serde_component::<i32>("Health").unwrap();
        while let Ok(request) = receiver.recv() {
            let result = world.apply_command(request.command);
            let _ = request.reply.send(result);
        }
        world
    });
    let worker = ScriptWorker::spawn(ChannelBridge::new(sender), ScriptOptions::default()).unwrap();

    finish(
        worker
            .execute(
                r#"
        assert(io == nil and os == nil and package == nil and debug == nil)
        assert(require == nil and dofile == nil and loadfile == nil and coroutine == nil)
        assert(not pcall(function() ecs.set_resource("bad_number", 0/0) end))
        local cycle = {}; cycle.self = cycle
        assert(not pcall(function() ecs.set_resource("cycle", cycle) end))
        local graph = {leaf = true}
        for i = 1, 18 do graph = {graph, graph} end
        assert(not pcall(function() ecs.set_resource("graph", graph) end))
        root = ecs.spawn()
        child = ecs.spawn()
        assert(root ~= child and ecs.is_alive(root))
        ecs.set(root, "Health", 50)
        ecs.set(root, "Position", {x=1, y=2})
        ecs.set(child, "Position", {x=9, y=3})
        ecs.set_field(root, "Position", "y", 4)
        ecs.set_fields(root, "Position", {x=1, y=4})
        ecs.set_fields(root, "Position", {})
        assert(not pcall(function() ecs.set_fields(root, "Position", ecs.array()) end))
        assert(not pcall(function() ecs.set_fields(root, "Position", {x=0/0}) end))
        local patch_cycle = {}; patch_cycle.self = patch_cycle
        assert(not pcall(function() ecs.set_fields(root, "Position", patch_cycle) end))
        ecs.set_field(child, "Position", "marker", ecs.null)
        assert(ecs.get(root, "Position").y == 4 and ecs.get(child, "Position").marker == ecs.null)
        assert(ecs.get_field(root, "Position", "y") == 4)
        assert(ecs.get_field(child, "Position", "marker") == ecs.null)
        assert(ecs.get_field(root, "Position", "missing") == nil)
        assert(ecs.get_field(root, "Health", "missing") == nil)
        assert(not pcall(function() ecs.get_field("bad", "Position", "y") end))
        assert(not pcall(function() ecs.set_field(root, "Health", "x", 1) end))
        assert(not pcall(function() ecs.set_field(root, "Position", "x", 0/0) end))
        local field_cycle = {}; field_cycle.self = field_cycle
        assert(not pcall(function() ecs.set_field(root, "Position", "bad", field_cycle) end))
        ecs.set_parent(child, root)
        assert(ecs.parent(child) == root and ecs.children(root)[1] == child)
        assert(#ecs.entities() == 2 and #ecs.query({"Position"}) == 2)
        local hierarchy = ecs.hierarchy()
        assert(#hierarchy == 2 and hierarchy[1].id == root and hierarchy[1].parent == ecs.null)
        assert(hierarchy[2].id == child and hierarchy[2].parent == root)
        assert(#ecs.query({"Health", "Position"}) == 1)
        assert(ecs.has(root, "Health") and not ecs.has(child, "Health"))
        local changed = ecs.get_if_changed(root, "Health")
        assert(changed.present and changed.value == 50 and changed.revision == ecs.null)
        assert(ecs.get_if_changed(root, "Health", "untracked").value == 50)
        local missing = ecs.get_if_changed(child, "Health")
        assert(not missing.present and missing.value == ecs.null)
        -- Readers preserve false and null and distinguish a missing component.
        local read_flag = engine.component_reader(root, "Flag")
        assert(read_flag() == nil)
        ecs.set(root, "Flag", false); assert(read_flag() == false)
        ecs.set(root, "Flag", true); assert(read_flag() == true)
        ecs.set(root, "Flag", ecs.null); assert(read_flag() == ecs.null)
        ecs.remove(root, "Flag"); assert(read_flag() == nil)
        local read_position = engine.component_reader(root, "Position")
        local detached = ecs.get(root, "Position"); detached.x = 999
        assert(read_position().x == 1 and ecs.get(root, "Position").x == 1)
        ecs.set(root, "Nullable", ecs.null)
        assert(ecs.has(root, "Nullable"))
        local batch = ecs.get_many(root, {"Health", "Position", "Nullable", "Missing"})
        assert(batch.Health == 50 and batch.Position.x == 1 and batch.Nullable == ecs.null and batch.Missing == nil)
        assert(next(ecs.get_many(root, {})) == nil)
        assert(ecs.remove(root, "Nullable") == ecs.null and not ecs.has(root, "Nullable"))
        assert(#ecs.components(root) == 2)
        -- Scalar writes take the native fast path but retain Lua/JSON semantics.
        ecs.set_resource("int_min", math.mininteger)
        ecs.set_resource("int_max", math.maxinteger)
        ecs.set_resource("fraction", -1.25)
        ecs.set_resource("text", "héllo")
        ecs.set_resource("scalar_null", nil)
        ecs.set_resource("scalar_false", false)
        assert(ecs.get_resource("int_min") == math.mininteger)
        assert(ecs.get_resource("int_max") == math.maxinteger)
        assert(ecs.get_resource("fraction") == -1.25 and ecs.get_resource("text") == "héllo")
        assert(ecs.get_resource("scalar_null") == ecs.null and ecs.get_resource("scalar_false") == false)
        assert(not pcall(function() ecs.set_resource("fraction", math.huge) end))
        assert(ecs.get_resource("fraction") == -1.25)
        ecs.set_resource("Game", {score=2, items=ecs.array(), marker=ecs.null})
        local game = ecs.get_resource("Game")
        assert(game.score == 2 and #game.items == 0 and game.marker == ecs.null)
        assert(ecs.get_resource_field("Game", "score") == 2)
        assert(ecs.get_resource_field("Game", "marker") == ecs.null)
        assert(ecs.get_resource_field("Game", "missing") == nil)
        assert(ecs.get_resource_field("missing", "score") == nil)
        local snapshot = ecs.snapshot()
        assert(#snapshot.entities == 2 and snapshot.entities[1].id == root)
        assert(snapshot.entities[2].parent == root and snapshot.entities[1].components.Health == 50)
        assert(snapshot.resources.Game.score == 2)
        ecs.emit("hit", {damage=3})
        local events = ecs.drain("hit")
        assert(#events == 1 and events[1].damage == 3 and #ecs.drain("hit") == 0)
        ecs.system("move", function(dt)
            local position = ecs.get(root, "Position")
            position.x = position.x + dt
            ecs.set(root, "Position", position)
            ecs.set_resource("order", "move")
        end)
        ecs.system("finish", function(dt)
            assert(ecs.get_resource("order") == "move")
            ecs.set_resource("order", "done")
        end)
        ecs.on("heal", function(event)
            ecs.set(root, "Health", ecs.get(root, "Health") + event.amount)
        end)
        ecs.on("heal", function(event)
            ecs.set_resource("last_heal", event.amount)
        end)
    "#,
            )
            .unwrap(),
    );
    assert_eq!(finish(worker.systems().unwrap()), vec!["move", "finish"]);
    finish(worker.run_systems(0.5).unwrap());
    finish(worker.dispatch("heal", json!({"amount": 7})).unwrap());
    finish(
        worker
            .execute(
                r#"
        assert(ecs.get(root, "Position").x == 1.5)
        assert(ecs.get(root, "Health") == 57 and ecs.get_resource("last_heal") == 7)
        assert(ecs.get_resource("order") == "done")
        assert(ecs.remove(child, "Position").x == 9)
        assert(ecs.get(child, "Position") == nil)
        assert(ecs.despawn(child) == 1 and not ecs.is_alive(child))
        assert(not pcall(function() ecs.has(child, "Position") end))
        assert(not pcall(function() ecs.set(child, "Position", {x=1}) end))
        assert(not pcall(function() ecs.set_field(child, "Position", "x", 1) end))
        assert(not pcall(function() ecs.set_fields(child, "Position", {x=1}) end))
        ecs.set_resource("root_id", root)
        assert(ecs.remove_resource("order") == "done")
        ecs.off("heal")
        assert(ecs.remove_system("finish"))
    "#,
            )
            .unwrap(),
    );
    assert_eq!(finish(worker.systems().unwrap()), vec!["move"]);
    finish(worker.dispatch("heal", json!({"amount": 99})).unwrap());
    worker.shutdown().unwrap();
    let world = ecs.join().unwrap();
    let id = Entity::from_str(
        world
            .get_dynamic_resource("root_id")
            .unwrap()
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(world.get::<i32>(id), Some(&57));
    assert_eq!(
        world.get_dynamic(id, "Position"),
        Some(&json!({"x": 1.5, "y": 4}))
    );
    assert_eq!(
        world.get_dynamic_resource("Game").unwrap(),
        &json!({"score": 2, "items": [], "marker": null})
    );
}

#[test]
fn system_pass_uses_a_snapshot_while_registrations_change() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();
    runtime
        .execute(
            r#"
        trace, first = {}, true
        ecs.system("a", function()
            trace[#trace + 1] = "a"
            if first then
                first = false
                assert(ecs.remove_system("b"))
                assert(not ecs.remove_system("missing"))
                ecs.system("d", function() trace[#trace + 1] = "d" end)
                ecs.system("c", function() trace[#trace + 1] = "new-c" end)
            end
        end)
        ecs.system("b", function() trace[#trace + 1] = "b" end)
        ecs.system("c", function() trace[#trace + 1] = "old-c" end)
    "#,
        )
        .unwrap();
    runtime.run_systems(0.1).unwrap();
    assert_eq!(runtime.systems(), vec!["a", "c", "d"]);
    runtime
        .execute(r#"assert(table.concat(trace, ",") == "a,new-c")"#)
        .unwrap();
    runtime.run_systems(0.1).unwrap();
    runtime
        .execute(r#"assert(table.concat(trace, ",") == "a,new-c,a,new-c,d")"#)
        .unwrap();
}

#[test]
fn readded_system_runs_at_its_original_snapshot_position() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();
    runtime
        .execute(
            r#"
        seen, first = "", true
        ecs.system("before", function()
            seen = seen .. "a"
            if first then
                first = false
                assert(ecs.remove_system("target"))
                ecs.system("target", function() seen = seen .. "n" end)
            end
        end)
        ecs.system("target", function() seen = seen .. "o" end)
        ecs.system("after", function() seen = seen .. "z" end)
    "#,
        )
        .unwrap();
    runtime.run_systems(0.1).unwrap();
    runtime.execute(r#"assert(seen == "anz")"#).unwrap();
    assert_eq!(runtime.systems(), vec!["before", "after", "target"]);
    runtime.run_systems(0.1).unwrap();
    runtime.execute(r#"assert(seen == "anzazn")"#).unwrap();
}

#[test]
fn failed_system_pass_drops_its_snapshot_and_can_recover() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();
    runtime
        .execute(
            r#"
        seen = ""
        ecs.system("fail", function() seen = seen .. "a"; error("expected") end)
        ecs.system("after", function() seen = seen .. "b" end)
    "#,
        )
        .unwrap();
    assert!(
        runtime
            .run_systems(0.1)
            .unwrap_err()
            .to_string()
            .contains("expected")
    );
    runtime
        .execute(r#"assert(seen == "a"); assert(ecs.remove_system("fail"))"#)
        .unwrap();
    runtime.run_systems(0.1).unwrap();
    runtime.execute(r#"assert(seen == "ab")"#).unwrap();
    assert_eq!(runtime.systems(), vec!["after"]);
}

#[test]
fn lua_errors_and_limits_are_reported_and_reset() {
    let options = ScriptOptions {
        instruction_limit: Some(10_000),
        ..ScriptOptions::default()
    };
    let runtime = LuaRuntime::new(NoWorld, options).unwrap();
    assert!(
        runtime
            .execute("while true do end")
            .unwrap_err()
            .to_string()
            .contains("instruction budget")
    );
    runtime
        .execute("answer = 42; assert(answer == 42)")
        .unwrap();
    assert!(
        runtime
            .execute("ecs.spawn()")
            .unwrap_err()
            .to_string()
            .contains("no ECS available")
    );
    assert!(
        runtime
            .run_system("missing", 0.5)
            .unwrap_err()
            .to_string()
            .contains("unknown Lua system")
    );
    assert!(runtime.run_systems(f64::NAN).is_err());
    assert!(runtime.execute("ecs.system('', function() end)").is_err());
    assert!(
        runtime
            .execute("ecs.set_resource('bad', function() end)")
            .is_err()
    );
}

#[test]
fn channel_bridge_validates_correlation_and_reports_disconnect() {
    let (sender, receiver) = mpsc::sync_channel::<WorldRequest>(16);
    let responder = thread::spawn(move || {
        let request = receiver.recv().unwrap();
        request
            .reply
            .send(WorldReply {
                request_id: request.command.request_id + 1,
                outcome: Ok(WorldOutcome::Applied),
            })
            .unwrap();
    });
    let mut bridge = ChannelBridge::new(sender);
    assert!(
        bridge
            .request(WorldOperation::Spawn)
            .unwrap_err()
            .contains("mismatch")
    );
    responder.join().unwrap();
    assert!(
        bridge
            .request(WorldOperation::Spawn)
            .unwrap_err()
            .contains("unavailable")
    );
}

#[test]
fn worker_queue_reports_backpressure() {
    struct PausedBridge {
        started: mpsc::Sender<()>,
        proceed: mpsc::Receiver<()>,
    }
    impl WorldBridge for PausedBridge {
        fn request(&mut self, _: WorldOperation) -> Result<WorldOutcome, String> {
            self.started.send(()).unwrap();
            self.proceed
                .recv_timeout(Duration::from_secs(5))
                .map_err(|e| e.to_string())?;
            Ok(WorldOutcome::Spawned(Entity::from_str("1:0.0").unwrap()))
        }
    }
    let (started, start_signal) = mpsc::channel();
    let (continue_signal, proceed) = mpsc::channel();
    let options = ScriptOptions {
        worker_queue_capacity: 1,
        ..ScriptOptions::default()
    };
    let worker = ScriptWorker::spawn(PausedBridge { started, proceed }, options).unwrap();
    let running = worker.execute("ecs.spawn()").unwrap();
    start_signal.recv_timeout(Duration::from_secs(5)).unwrap();
    let queued = worker.execute("assert(true)").unwrap();
    assert!(
        worker
            .execute("assert(true)")
            .unwrap_err()
            .contains("queue is full")
    );
    continue_signal.send(()).unwrap();
    finish(running);
    finish(queued);
    worker.shutdown().unwrap();
}

#[test]
fn r6_table_unpack_and_pack_are_bounded_raw_and_budget_charged() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();

    // Legitimate unpack/pack semantics (slices, empty ranges, nil holes, n field) and raw access
    // that never invokes custom `__len` or `__index` metamethods.
    runtime
        .execute(
            r##"
            local a, b, c = table.unpack({ 10, 20, 30 })
            assert(a == 10 and b == 20 and c == 30)
            local x, y = table.unpack({ 10, 20, 30, 40 }, 2, 3)
            assert(x == 20 and y == 30)
            assert(select("#", table.unpack({ 1, 2 }, 3, 2)) == 0)
            assert(select("#", table.unpack({})) == 0)
            assert(select("#", table.unpack({}, math.maxinteger, math.maxinteger)) == 1)
            assert(table.unpack({}, math.maxinteger, math.maxinteger) == nil)

            local len_called = false
            local index_called = false
            local proxy = setmetatable({ 7, 8 }, {
                __len = function()
                    len_called = true
                    return 900000
                end,
                __index = function()
                    index_called = true
                    return 999
                end,
            })
            local p1, p2 = table.unpack(proxy)
            assert(p1 == 7 and p2 == 8)
            assert(not len_called, "table.unpack must not invoke custom __len")
            assert(not index_called, "table.unpack must use raw_get and not invoke __index")

            local empty_proxy = setmetatable({}, {
                __len = function()
                    len_called = true
                    return math.maxinteger
                end,
            })
            assert(select("#", table.unpack(empty_proxy)) == 0)
            assert(not len_called, "table.unpack on empty proxy must not invoke custom __len")

            local packed_empty = table.pack()
            assert(packed_empty.n == 0)
            local packed = table.pack("a", nil, "c", nil)
            assert(packed.n == 4 and packed[1] == "a" and packed[2] == nil)
            assert(packed[3] == "c" and packed[4] == nil)
            "##,
        )
        .unwrap();

    // Huge spans and integer-overflow bounds in table.unpack are rejected immediately.
    let start = Instant::now();
    for script in [
        "return table.unpack({}, 1, 900000)",
        "return table.unpack({}, 1, 1025)",
        "return table.unpack({}, -10, math.maxinteger)",
        "return table.unpack({}, math.mininteger, math.maxinteger)",
        "local t = {}; for i = 1, 1025 do t[i] = i end; return table.unpack(t)",
    ] {
        let err = runtime
            .execute(script)
            .expect_err(&format!("oversized table.unpack must fail: {script}"));
        assert!(
            err.to_string().contains("maximum"),
            "unexpected error for {script}: {err}"
        );
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "table.unpack rejections took too long: {:?}",
        start.elapsed()
    );

    // table.pack rejects argument counts above MAX_TABLE_PACK_ARGS (1024).
    let err = runtime
        .execute(
            r#"
            local t = {}
            for i = 1, 1024 do t[i] = i end
            return table.pack(1, table.unpack(t))
            "#,
        )
        .expect_err("oversized table.pack must fail");
    assert!(
        err.to_string().contains("table.pack exceeds maximum"),
        "unexpected error: {err}"
    );

    // Both table.unpack and table.pack charge instruction budget proportional to size.
    let tight = LuaRuntime::new(
        NoWorld,
        ScriptOptions {
            instruction_limit: Some(15_000),
            ..ScriptOptions::default()
        },
    )
    .unwrap();
    let err = tight
        .execute(
            r#"
            local t = {}
            for i = 1, 500 do t[i] = i end
            for i = 1, 40 do
                table.unpack(t)
            end
            "#,
        )
        .expect_err("repeated large table.unpack must exhaust budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );

    let err = tight
        .execute(
            r#"
            local function run(...)
                for i = 1, 40 do
                    table.pack(...)
                end
            end
            local t = {}
            for i = 1, 500 do t[i] = i end
            run(table.unpack(t))
            "#,
        )
        .expect_err("repeated large table.pack must exhaust budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );
}

#[test]
fn r6_huge_lua_strings_fail_fast_before_host_heap_copy() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();

    // Build a 2 MiB Lua string inside the VM (well within the 64 MiB Lua heap limit, far above
    // MAX_PATTERN_SUBJECT_BYTES = 65536).
    runtime
        .execute(
            r#"
            huge = ("a"):rep(65536)
            for i = 1, 5 do
                huge = huge .. huge
            end
            assert(#huge == 2097152)
            "#,
        )
        .unwrap();

    let start = Instant::now();
    for script in [
        r#"return string.find(huge, "a", 1, true)"#,
        r#"return string.find("abc", huge, 1, true)"#,
        r#"return string.find(huge, "a")"#,
        r#"return string.find("abc", huge)"#,
        r#"return string.match(huge, "a")"#,
        r#"return string.match("abc", huge)"#,
        r#"return string.gmatch(huge, "a")"#,
        r#"return string.gmatch("abc", huge)"#,
        r#"return string.gsub(huge, "a", "b")"#,
        r#"return string.gsub("abc", huge, "b")"#,
        r#"return string.gsub("abc", "a", huge)"#,
        r#"return string.rep(huge, 1)"#,
        r#"return string.rep("a", 2, huge)"#,
        r#"return string.format(huge)"#,
        r#"return string.format("%s", huge)"#,
        r#"return string.format("%d", huge)"#,
        r#"return string.reverse(huge)"#,
        r#"return string.upper(huge)"#,
        r#"return string.lower(huge)"#,
        r#"return string.sub(huge, 1, 2)"#,
        r#"return string.byte(huge, 1, 2)"#,
        r#"return utf8.len(huge)"#,
        r#"return utf8.offset(huge, 1)"#,
        r#"return utf8.codepoint(huge, 1, 2)"#,
        r#"return utf8.codes(huge)"#,
        r#"return table.concat({ huge })"#,
        r#"return table.concat({ "a", "b" }, huge)"#,
        r#"return tonumber(huge)"#,
    ] {
        let err = runtime
            .execute(script)
            .expect_err(&format!("oversized Lua string must fail fast: {script}"));
        let msg = err.to_string();
        assert!(
            msg.contains("maximum") || msg.contains("pattern"),
            "unexpected error for {script}: {msg}"
        );
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "huge-string rejections took too long: {:?}",
        start.elapsed()
    );
}

#[test]
fn r6_string_format_bounds_tostring_amplification_and_calls_metamethod_once() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();

    // Normal tables with small __tostring work, __tostring is invoked exactly once, and normal
    // format/tonumber edge cases keep working.
    runtime
        .execute(
            r#"
            local calls = 0
            local obj = setmetatable({}, {
                __tostring = function()
                    calls = calls + 1
                    return "hero-1"
                end,
            })
            assert(string.format("[%s] %.4s %s %s %d", obj, obj, nil, true, 42)
                == "[hero-1] hero nil true 42")
            assert(calls == 2, "each %s slot must invoke __tostring exactly once")
            assert(tonumber("42") == 42)
            assert(tonumber("ff", 16) == 255)
            "#,
        )
        .unwrap();

    // Single __tostring returning > 64 KiB and cumulative %s expansion are rejected cleanly.
    for script in [
        r#"
        local big = ("x"):rep(40000) .. ("y"):rep(40000)
        local t = setmetatable({}, { __tostring = function() return big end })
        return string.format("%s", t)
        "#,
        r#"
        local half = ("x"):rep(40000)
        local t = setmetatable({}, { __tostring = function() return half end })
        return string.format("%s%s", t, t)
        "#,
        r#"return string.format("%70000s", "a")"#,
        r#"return string.format("%.70000f", 1.0)"#,
        r#"return string.format("%35000d%35000d", 1, 2)"#,
    ] {
        let err = runtime
            .execute(script)
            .expect_err(&format!("string.format amplification must fail: {script}"));
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error for {script}: {err}"
        );
    }

    // Infinite loop inside __tostring called from string.format obeys instruction budget.
    let tight = LuaRuntime::new(
        NoWorld,
        ScriptOptions {
            instruction_limit: Some(5_000),
            ..ScriptOptions::default()
        },
    )
    .unwrap();
    let err = tight
        .execute(
            r#"
            local t = setmetatable({}, { __tostring = function() while true do end end })
            return string.format("%s", t)
            "#,
        )
        .expect_err("non-terminating __tostring in string.format must exhaust budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );
}

#[test]
fn r6_warn_is_nil_and_print_is_bounded_silent_noop() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();

    runtime
        .execute(
            r##"
            assert(warn == nil, "warn global must be disabled")
            assert(select("#", print("hello", 1, 2, 3)) == 0)

            local tostring_called = false
            local t = setmetatable({}, {
                __tostring = function()
                    tostring_called = true
                    return "should-not-run"
                end,
            })
            print(t)
            assert(not tostring_called, "sandbox print stub must not invoke __tostring")
            "##,
        )
        .unwrap();

    // Tight loop calling print charges instruction budget and terminates cleanly.
    let tight = LuaRuntime::new(
        NoWorld,
        ScriptOptions {
            instruction_limit: Some(5_000),
            ..ScriptOptions::default()
        },
    )
    .unwrap();
    let err = tight
        .execute(
            r#"
            while true do
                print("spam", "spam", "spam")
            end
            "#,
        )
        .expect_err("print loop must exhaust budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );
}

#[test]
fn r7_string_arithmetic_metamethods_reject_huge_strings_and_charge_budget() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();

    // Legitimate numeric-string arithmetic continues to work across all 8 metamethods.
    runtime
        .execute(
            r#"
            assert("42" + 1 == 43)
            assert(1 + "42" == 43)
            assert("10" - "3" == 7)
            assert("6" * "7" == 42)
            assert("9" / "2" == 4.5)
            assert("9" // "2" == 4)
            assert("10" % "3" == 1)
            assert("2" ^ "3" == 8)
            assert(-"5" == -5)
            "#,
        )
        .unwrap();

    // Oversized strings (> 64 bytes, including multi-MiB whitespace padding) are rejected
    // immediately across all 8 arithmetic metamethods.
    runtime
        .execute(
            r#"
            pad65 = (" "):rep(65) .. "1"
            huge_ws = (" "):rep(65536)
            for i = 1, 5 do
                huge_ws = huge_ws .. huge_ws
            end
            huge_ws = huge_ws .. "1"
            assert(#huge_ws > 2000000)
            "#,
        )
        .unwrap();

    let start = Instant::now();
    for script in [
        "return pad65 + 1",
        "return 1 + pad65",
        "return huge_ws + 1",
        "return huge_ws - 1",
        "return huge_ws * 2",
        "return huge_ws / 2",
        "return huge_ws // 2",
        "return huge_ws % 2",
        "return huge_ws ^ 2",
        "return -huge_ws",
    ] {
        let err = runtime
            .execute(script)
            .expect_err(&format!("oversized string arithmetic must fail: {script}"));
        assert!(
            err.to_string().contains("exceeds maximum size"),
            "unexpected error for {script}: {err}"
        );
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "oversized string arithmetic rejections took too long: {:?}",
        start.elapsed()
    );

    // Repeated valid 60-byte string arithmetic charges instruction budget.
    let tight = LuaRuntime::new(
        NoWorld,
        ScriptOptions {
            instruction_limit: Some(5_000),
            ..ScriptOptions::default()
        },
    )
    .unwrap();
    let err = tight
        .execute(
            r#"
            local s = (" "):rep(60) .. "1"
            local acc = 0
            for i = 1, 100 do
                acc = acc + (s + 0)
            end
            "#,
        )
        .expect_err("repeated 60-byte string arithmetic must exhaust tight budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );
}

#[test]
fn r7_table_sort_rejects_long_strings_and_charges_byte_work() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();

    // Legitimate sorting of short strings keeps working (default and custom comparators).
    runtime
        .execute(
            r#"
            local names = { "wolf", "archer", "goblin" }
            table.sort(names)
            assert(names[1] == "archer" and names[2] == "goblin" and names[3] == "wolf")
            table.sort(names, function(a, b) return a > b end)
            assert(names[1] == "wolf" and names[2] == "goblin" and names[3] == "archer")
            "#,
        )
        .unwrap();

    // Strings longer than 64 KiB are rejected immediately in table.sort (default and custom).
    let start = Instant::now();
    for script in [
        r#"
        local big = ("a"):rep(40000) .. ("b"):rep(40000)
        table.sort({ big .. "2", big .. "1" })
        "#,
        r#"
        local big = ("a"):rep(40000) .. ("b"):rep(40000)
        table.sort({ big .. "2", big .. "1" }, function(a, b) return a < b end)
        "#,
    ] {
        let err = runtime
            .execute(script)
            .expect_err(&format!("oversized string sort must fail: {script}"));
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error for {script}: {err}"
        );
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "oversized table.sort rejections took too long: {:?}",
        start.elapsed()
    );

    // Sorting many long common-prefix strings charges byte work * log2(n) BEFORE raw_sort runs.
    let tight = LuaRuntime::new(
        NoWorld,
        ScriptOptions {
            instruction_limit: Some(50_000),
            ..ScriptOptions::default()
        },
    )
    .unwrap();
    let err = tight
        .execute(
            r#"
            local prefix = ("a"):rep(2000)
            local list = {}
            for i = 1, 20 do
                list[i] = prefix .. tostring(21 - i)
            end
            table.sort(list)
            "#,
        )
        .expect_err("sorting long common-prefix strings must exhaust tight budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );
}

#[test]
fn r7_wall_clock_deadline_aborts_long_running_script() {
    let runtime = LuaRuntime::new(
        NoWorld,
        ScriptOptions {
            instruction_limit: None,
            wall_clock_limit: Some(Duration::from_millis(50)),
            ..ScriptOptions::default()
        },
    )
    .unwrap();

    // Zero wall-clock limit is rejected.
    assert!(runtime.set_wall_clock_limit(Some(Duration::ZERO)).is_err());

    // Infinite VM loop is terminated by wall-clock deadline even with no instruction limit.
    let start = Instant::now();
    let err = runtime
        .execute("while true do end")
        .expect_err("infinite loop must hit wall-clock deadline");
    assert!(
        err.to_string().contains("wall-clock deadline exceeded"),
        "unexpected error: {err}"
    );
    assert!(runtime.is_budget_exhausted());
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "wall-clock abort took too long: {:?}",
        start.elapsed()
    );

    // pcall cannot swallow wall-clock deadline exhaustion.
    let err = runtime
        .execute("while true do pcall(function() while true do end end) end")
        .expect_err("pcall loop must hit wall-clock deadline");
    assert!(
        err.to_string().contains("wall-clock deadline exceeded"),
        "unexpected error: {err}"
    );

    // After resetting via a fresh execute(), normal scripts succeed again.
    runtime
        .set_wall_clock_limit(Some(Duration::from_secs(5)))
        .unwrap();
    runtime
        .execute("local sum = 0; for i = 1, 100 do sum = sum + i end; assert(sum == 5050)")
        .unwrap();
    assert!(!runtime.is_budget_exhausted());

    // Wall-clock deadline also aborts slow host/ECS callback loops inside BudgetTracker::charge.
    struct SlowBridge;
    impl WorldBridge for SlowBridge {
        fn request(&mut self, _: WorldOperation) -> Result<WorldOutcome, String> {
            thread::sleep(Duration::from_millis(15));
            Ok(WorldOutcome::Bool(true))
        }
    }
    let slow_rt = LuaRuntime::new(
        SlowBridge,
        ScriptOptions {
            instruction_limit: None,
            wall_clock_limit: Some(Duration::from_millis(40)),
            ..ScriptOptions::default()
        },
    )
    .unwrap();
    let err = slow_rt
        .execute(
            r#"
            for i = 1, 50 do
                ecs.has("1:0.0", "Health")
            end
            "#,
        )
        .expect_err("slow ECS callback loop must hit wall-clock deadline");
    assert!(
        err.to_string().contains("wall-clock deadline exceeded"),
        "unexpected error: {err}"
    );
}

#[test]
fn r7_pattern_validation_accounts_for_bracket_and_frontier_scan_length() {
    let runtime = LuaRuntime::new(NoWorld, ScriptOptions::default()).unwrap();

    // Legitimate short bracket and frontier patterns keep working.
    runtime
        .execute(
            r#"
            assert(("hello world"):match("%f[%a]%a+") == "hello")
            assert(("abc123"):match("[a-z]+") == "abc")
            "#,
        )
        .unwrap();

    // Large bracket-class and frontier `%f[...]` patterns on large subjects are rejected before
    // Lua's C matcher runs (~252x-504x scan amplification blocked).
    let start = Instant::now();
    for script in [
        r#"local s = ("b"):rep(65536); local p = "[" .. ("a"):rep(254) .. "]"; return s:find(p)"#,
        r#"local s = ("b"):rep(65536); local p = "%f[" .. ("a"):rep(252) .. "]"; return s:find(p)"#,
        r#"local s = ("b"):rep(1000); local p = "%f[" .. ("a"):rep(252) .. "]"; return s:find(p)"#,
        r#"local s = ("b"):rep(600); local p = "%f[" .. ("a"):rep(252) .. "]"; return s:find(p)"#,
    ] {
        let err = runtime.execute(script).expect_err(&format!(
            "large bracket/frontier pattern must fail: {script}"
        ));
        assert!(
            err.to_string().contains("backtracking work budget"),
            "unexpected error for {script}: {err}"
        );
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "bracket/frontier rejections took too long: {:?}",
        start.elapsed()
    );

    // Same-length normal `[...]` on 600 bytes (~152k work) is permitted once, while `%f[...]`
    // (weighted 2x -> ~305k) was rejected above; repeating the allowed scan charges BudgetTracker.
    let tight = LuaRuntime::new(
        NoWorld,
        ScriptOptions {
            instruction_limit: Some(250_000),
            ..ScriptOptions::default()
        },
    )
    .unwrap();
    let err = tight
        .execute(
            r#"
            local s = ("b"):rep(400)
            local p = "%f[" .. ("a"):rep(252) .. "]"
            s:find(p)
            s:find(p)
            "#,
        )
        .expect_err("repeated frontier bracket scans must exhaust tight budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );
}

#[test]
fn r7_ecs_callbacks_charge_instruction_budget() {
    struct LocalWorldBridge {
        world: World,
    }
    impl WorldBridge for LocalWorldBridge {
        fn request(&mut self, operation: WorldOperation) -> Result<WorldOutcome, String> {
            self.world.apply_operation(operation)
        }
    }

    // Populate a world with entities and a sizable resource.
    let mut world = World::new();
    for i in 0..40 {
        let entity = world.spawn();
        let _ = world.set_dynamic(entity, "Tag", json!({ "idx": i, "label": "combatant" }));
    }
    world.set_dynamic_resource("blob", json!("x".repeat(8_192)));

    let runtime = LuaRuntime::new(
        LocalWorldBridge { world },
        ScriptOptions {
            instruction_limit: Some(40_000),
            ..ScriptOptions::default()
        },
    )
    .unwrap();

    // Repeated ecs.snapshot() charges entity/component/resource payload cost against budget.
    let err = runtime
        .execute(
            r#"
            for i = 1, 10 do
                ecs.snapshot()
            end
            "#,
        )
        .expect_err("repeated ecs.snapshot() must exhaust tight budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );

    // Repeated ecs.set_resource() with a large table charges JSON input byte/node cost.
    let err = runtime
        .execute(
            r#"
            local s = ("y"):rep(8000)
            for i = 1, 10 do
                ecs.set_resource("payload", { a = s, b = s })
            end
            "#,
        )
        .expect_err("repeated large ecs.set_resource() must exhaust tight budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );

    // Repeated ecs.query() charges result entity count against budget.
    let err = runtime
        .execute(
            r#"
            for i = 1, 100 do
                ecs.query({ "Tag" })
            end
            "#,
        )
        .expect_err("repeated ecs.query() must exhaust tight budget");
    assert!(
        err.to_string().contains("instruction budget exceeded"),
        "unexpected error: {err}"
    );
}

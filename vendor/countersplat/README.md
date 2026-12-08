# Vendored CounterSplat engine crates

Source: CounterSplat (the owner's repository, https://github.com/monstercameron/CounterSplat),
commit `1c88a0b`. License: CounterSplat's own code is MIT (`LICENSE`); code derived from
NeuralVisionRacer is Apache-2.0 (`third_party/neuralvisionracer/LICENSE`); the WGSL catalogue
under `crates/shaders/shaders` and the blue-noise texture under `crates/render/assets` come from the
PlayCanvas engine, commit `209ce5752527ab5050ec9632ca6dc1272542b70d`, MIT
(`third_party/playcanvas/LICENSE`). `crates/render/tests/fixtures/lod-meta.json` is metadata of
"Saburi alley - Yazd, Iran" by parsamahdavi48 (SuperSplat scene d56e46e4), CC BY 4.0, kept as a
test fixture only. Each crate's `license` is `Apache-2.0 AND MIT`, as upstream.

DungeonFlux uses these crates for the development battlefield (`crates/df-battlefield`,
`crates/df-battle-host`; planning/tactical-combat.md, "Development battlefield"). Their types stay
inside the DungeonFlux modules that wrap them.

## What was taken

| Crate | Path | Taken |
| --- | --- | --- |
| `countersplat-assets` | `crates/assets` | `src/` (SOG v2, LOD trees, sparse voxels, codebooks, camera hints, HDR) |
| `countersplat-shaders` | `crates/shaders` | `src/`, `shaders/` (the WGSL catalogue), `build.rs`, `chunk_map.json`, `NOTICE.md` |
| `countersplat-render` | `crates/render` | `src/`, `assets/` (blue noise), `tests/fixtures/lod-meta.json` (used by `src/stream/tests.rs`) |
| `countersplat-ecs` | `crates/ecs` | `src/`, `tests/`, `README.md` (the world, components, resources, events, owned commands) |
| `countersplat-scene` | `crates/scene` | `src/`, `tests/` (scene manifests and renderer-independent scene components) |
| `countersplat-scene-ecs` | `crates/scene-ecs` | `src/`, `tests/` (scene components as ECS adapters) |
| `countersplat-scripting-lua` | `crates/scripting-lua` | `src/` (with `engine_api.lua`), `tests/`, `README.md` (the native Lua 5.4 host and its `ecs.*` bridge) |

Not taken: the crates' `tests/`, `examples/` and benches (they need a GPU or local levels), and the
rest of the workspace (apps, the browser host and its JavaScript workers, audio, UI, physics).

## Local changes

- Each `Cargo.toml` names its version, edition (2021), license and `rust-version` (1.96) itself
  instead of inheriting CounterSplat's workspace, sets `publish = false`, and pins the new
  dependencies to CounterSplat's `Cargo.lock`: `wgpu`, `naga` (tests) `=30.0.1`, `pollster`
  `=0.4.0`, `zip` `=2.6.1`; the transitive `wgpu-*` and `naga-types` crates are locked at 30.0.1
  too. `serde_json`, `image` and `bytemuck` use the workspace's existing locked versions
  (1.0.151, 0.25.10 with webp/png/hdr, 1.25.2).
- Each `Cargo.toml` turns off Clippy lints that upstream's Rust 1.96 does not have or that would
  rewrite upstream code: `chunks_exact_to_as_chunks` in all three, `needless_range_loop` and `useless_vec` in
  `countersplat-assets` and `countersplat-render`, and `too_many_arguments` in `countersplat-render`.
- The Rust files are formatted with the workspace `rustfmt.toml` (layout only), so the workspace
  format check passes; no other source change.
- `ecs`, `scene`, `scene-ecs` and `scripting-lua` (taken for the Lua battle, `crates/df-battle-script`,
  planning/battle-lua.md) keep their `tests/` (they need no GPU) but not `examples/`. Their manifests
  are written the same way; `mlua` is pinned `=0.11.6` (Lua 5.4, vendored C sources, `serialize`),
  and its new transitive crates are locked at CounterSplat's versions (`mlua-sys` 0.10.0, `lua-src`
  550.0.0, `bstr` 1.13.1, `which` 8.0.6). Clippy lints turned off: `needless_lifetimes` (`ecs`);
  `chunks_exact_to_as_chunks`, `neg_cmp_op_on_partial_ord`, `redundant_guards`,
  `should_implement_trait` (`scene`); `field_reassign_with_default` (`scene-ecs` tests); `unit_arg`
  (`scripting-lua` tests). The browser's Wasmoon Lua path is not taken: Lua runs on the server only.
- `scripting-lua/src/runtime.rs` gains two methods, marked "DungeonFlux addition": `LuaRuntime::lua`
  (so the battle host can install `host`, `package` and `require` beside `ecs`) and
  `LuaRuntime::call` (a host call with a fresh instruction budget).

To update: copy the same paths from a newer CounterSplat commit, keep the manifests above, and
re-pin the dependencies to that commit's `Cargo.lock`.

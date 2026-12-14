# Character Creator + NeDO WebGPU Cloth + PBR — Continuation Guide

**Saved:** 2026-12-12
**Scope** — Creator-side observations from December 12. See [battle models](battle-models.md) for the subsequent combat review.

## 1. Checking a fresh build

Use `/creator?rev=latest` after updating the page package. The boot script gives
the generated JavaScript, WebAssembly and package styles a fresh URL on each
load. The earlier fixed URLs could reuse an hour-old browser cache entry.
For an elbow or garment regression, record the build, action and model along
with the frame. Keep the same seed when comparing two builds.

---

## 2. Implementation at the December 12 checkpoint

### A. Cloned NeDO & Converted PyTorch Model to WebGPU fp16
- To reproduce the weights, clone `https://github.com/zhojyu/nedo.git` into `vendor/nedo` at revision `50b39c715a5ccbe2599a58eaea6a425e58de780c` and run `python development/nedo-convert.py` from the project root. The runtime reads the converted weights directly. The upstream license ships alongside them.
- Upstream NeDO (Apache-2.0) cloned to `vendor/nedo/` (checkpoints `2026-12-08.pt` and `2026-12-05.pt`, 113,574 params, `width=96, depth=1, initial_scale=1e-4`).
- Pure-Python converter `development/nedo-convert.py` folds `blocks.0.norm2` into `mlp.0` and `output_norm` into `direction_head.0` / `scale_head.0` in fp64 and packs coalesced `(ceil(IN/2), OUT)` IEEE-754 fp16 pairs for `@workgroup_size(96)` execution.
- Outputs:
  - `assets/battle/cloth/nedo-2026-12-08.bin` (229,312 bytes, verified parity vs fp64 PyTorch: `max_dir_err = 0.00076`, `max_scale_err = 0.003631`).
  - `assets/battle/cloth/manifest.json`.

### B. Battle Engine Full PBR Upgrade
- `crates/df-rig/src/glb.rs`, `crates/df-rig/src/rig.rs`, `crates/df-rig/src/weapon_tests.rs`: extracts full glTF 2.0 PBR material fields (`metallic_factor`, `roughness_factor`, `normal_scale`, `occlusion_map`, `occlusion_strength`, `emissive_map`, `emissive_factor`). (`34/34` `df-rig` tests pass.)
- `crates/df-battlefield/src/pbr.rs`: shared Cook-Torrance GGX lighting + L2 9-band SH diffuse irradiance + **true Karis Hammersley GGX importance-sampled 5-mip prefiltered HDR IBL cubemap** (`radiance_cap = 8.0`).
- `crates/df-battlefield/src/splat.rs`: `SplatLevel::sync_pbr_environment(...)` feeds the level's HDR skybox cubemap into `PbrEnvironment`.
- `crates/df-battlefield/src/model.wgsl` & `crates/df-battlefield/src/model_stage.rs`:
  - Full Cook-Torrance GGX + Smith height-correlated visibility + energy-conserving `f_schlick_roughness` IBL + geometric horizon specular occlusion.
  - Skin glossiness fixed: strips Tripo3D's baked `0.02–0.07` metallic noise (`smoothstep(0.06, 0.16, raw_metal)`), lifts dielectric roughness into natural matte skin range (`F0 = 0.028`) while keeping metallic blades/jewelry crisp, and zeroes `look.rim` in `update_showcase`.
  - Visually verified: skin looks soft and natural; gold trim & steel blades still gleam.

### C. 100% GPU-Resident WebGPU NeDO Cloth Solver & Wardrobe
- `crates/df-battlefield/src/cloth_sim.wgsl`: 8 compute entry points (`cs_predict`, `cs_energy_and_reduce`, `cs_nedo_encode`, `cs_nedo_graph_update`, `cs_nedo_scale_head`, `cs_nedo_apply_update`, `cs_advance_substep`, `cs_finalize_normals`), <= 8 storage buffers, zero float atomics, zero CPU readbacks.
- `crates/df-battlefield/src/cloth_render.wgsl`: Cook-Torrance GGX + Estevez-Kulla Charlie microfiber sheen + Neubelt visibility + screen-space derivative anti-aliased (`dpdx`/`dpdy`) woven microstructure + gold hem trim + energy-conserving IBL.
- `crates/df-battlefield/src/cloth_mesh.rs`: `NedoWeights` parser, 5 procedural garments (`Cape`, `Scarf`, `Mantle`, `Tabard`, `Sash`), 6 PBR/physical fabric presets (`Velvet`, `Wool`, `Silk`, `Linen`, `Brocade`, `Leather`), exact NeDO rest geometry (`dm_inverse`, `area`, dihedral hinges, CSR graphs), separate upper-torso (`LeftUpperArm - RightUpperArm`) and hip (`LeftUpperLeg - RightUpperLeg`) pin bases, and 18-capsule anatomical body hull (twin chest, twin hip-belt, shoulder bar, pelvis/skirt bar, arms, hands, legs).
- `crates/df-battlefield/src/cloth_stage.rs`: GPU compute + render pipeline orchestrator.

### D. Character Creator Demo Webapp (No Gameplay)
- `crates/df-battlefield/src/creator.rs`, `crates/df-battlefield/static/creator.html`, `crates/df-battlefield/src/wire.rs`.
- `crates/df-battle-host/src/cloth.rs`, `crates/df-battle-host/src/routes.rs`: serves `/creator`, `/battle/creator/stage.json`, `/battle/cloth/{*file}` with no gameplay arena started.
- **Measured Performance:** **63–113 FPS (8.5–16.5 ms/frame)** at `2×5 = 10` NeDO iterations/frame with 4,999k Gaussian splats + HDR skybox + full PBR + cloth (`~0.48 ms` per NeDO iteration), far exceeding the 30 FPS target.

---

## 3. Cloth checks from the original review

Observed in side/back close-up frames (`Walk` & `Combat Idle` on Maren):
1. **Garment fit and clipping**
   - **Cape collar shelf & tail clipping**: verify the top row (`r=0`) and second row (`r=1`) of `build_cape` don't jump outward horizontally over the shoulder/chest capsules, and verify Maren's tiefling tail / boots / arms don't poke through during `Walk` and `Combat Idle`.
   - **Scarf collar & front/back tails**:
     - Earlier build showed a flat horizontal blue ring around the chest/shoulders and front tail cutting through arms/weapons.
     - Latest unverified build tightened the ring to an elliptical neck wrap (`rx=0.068*h, rz=0.064*h` around `rig.neck`) and reduced `depth_bias_m` from `30 mm` to `4 mm`. Verify frame-by-frame; if the collar still clips Maren's hair braids / purple shoulder cowl, consider measuring **actual per-character bind-pose mesh radii around every bone segment** directly inside `df-rig` / `model_stage.rs` (`character.model.mesh.positions` + skin weights) instead of uniform height-fraction capsule radii — especially since `wren` (Dwarf) is ~2× deeper front-to-back than `maren` and `bram` (Orc) is wider and flatter.
   - **Waist Sash**: earlier build twisted and floated off the hip due to using the 7 cm inner-clavicle `LeftShoulder - RightShoulder` vector for hip pins. Latest unverified build uses `LeftUpperLeg - RightUpperLeg` (`hip_right`, `hip_forward`) and adds hand spheres; verify frame-by-frame during `Walk` and `Combat Idle`.
   - **Actual mesh-based collision upgrade (recommended if capsule fitting still shows any clipping)**:
     - Compute tight 95th-percentile per-bone radii from each character's real `.glb` vertices on load (`model_stage.rs`), OR add a lightweight signed-distance / multi-capsule hull fitted per character.
     - Also check **cloth-vs-cloth repulsion** (e.g., spatial hash or simple cape-plane barrier for the scarf back tail) so the scarf back tail never intersects the hero cape during strong wind or spin animations.
   - **Check `cloth_sim.wgsl` step stability**: verify frame-by-frame that `cs_predict`'s `log_scale` decay (`-7.6`), `max_step_disp = 0.0045`, `damping_rate = 4.8`, and 2-pass `project_outside_body` + post-smooth re-projection eliminate all remaining vertex jitter and normal flicker.
2. Keep the external NeDO checkout local. The game uses the converted weights and license
   under `assets/battle/cloth/`.

---

## 4. Exact Local Build, Test & Run Commands (Windows PowerShell)

### Run Unit & Shader Validation Tests
```powershell
$env:CARGO_TARGET_DIR = "artifacts/build/battle"
cargo test -p df-rig
cargo test -p df-battle-host -- cloth
cargo test -p df-battlefield --lib -- cloth_mesh pbr shader_tests
```

### Rebuild WASM + Copy Static Files (Do NOT use `bash development/battle.sh` on Windows)
```powershell
$ErrorActionPreference = "Stop"
$env:CARGO_TARGET_DIR = "artifacts/build/battle"
$pkg = "artifacts/battle/pkg"
$wb = "artifacts/cache/wasm-bindgen-0.2.129/bin/wasm-bindgen.exe"
cargo build -p df-battlefield --lib --target wasm32-unknown-unknown --profile battle-wasm --locked
& $wb --target web --no-typescript --out-dir $pkg "$env:CARGO_TARGET_DIR/wasm32-unknown-unknown/battle-wasm/df_battlefield.wasm"
Copy-Item -Force crates/df-battlefield/static/* $pkg/
```

### Rebuild Native `df-battle.exe` (only needed if `df-battle-host` changes)
```powershell
$env:CARGO_TARGET_DIR = "artifacts/build/battle"
cargo build -p df-battle-host --bin df-battle --locked
```

### Start Local Character Creator Server
```powershell
$env:DF_BATTLE_ASSETS_DIR = (Resolve-Path assets/battle).Path
$env:DF_BATTLE_LEVELS_DIR = "$env:USERPROFILE\Desktop\CounterSplat\assets\levels"
& "artifacts\build\battle\debug\df-battle.exe" serve --package "artifacts\battle\pkg" --port 7890
```
Then open `http://localhost:7890/creator?rev=latest`.

---

## 5. Modified & Created Files Inventory

- **Created:**
  - `vendor/nedo/` (cloned upstream NeDO repo)
  - `development/nedo-convert.py`
  - `assets/battle/cloth/nedo-2026-12-08.bin`
  - `assets/battle/cloth/manifest.json`
  - `crates/df-battlefield/src/pbr.rs`
  - `crates/df-battlefield/src/cloth_sim.wgsl`
  - `crates/df-battlefield/src/cloth_render.wgsl`
  - `crates/df-battlefield/src/cloth_mesh.rs`
  - `crates/df-battlefield/src/cloth_stage.rs`
  - `crates/df-battlefield/src/creator.rs`
  - `crates/df-battlefield/static/creator.html`
  - `crates/df-battle-host/src/cloth.rs`
- **Modified:**
  - `crates/df-rig/src/glb.rs`, `crates/df-rig/src/rig.rs`, `crates/df-rig/src/weapon_tests.rs`
  - `crates/df-battlefield/Cargo.toml`, `crates/df-battlefield/src/lib.rs`, `crates/df-battlefield/src/app.rs`, `crates/df-battlefield/src/wire.rs`, `crates/df-battlefield/src/splat.rs`, `crates/df-battlefield/src/model.wgsl`, `crates/df-battlefield/src/model_stage.rs`, `crates/df-battlefield/src/shader_tests.rs`
  - `crates/df-battle-host/src/lib.rs`, `crates/df-battle-host/src/routes.rs`
